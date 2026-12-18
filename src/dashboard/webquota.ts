import { formatRelativeTime } from '../shared/format.ts';
import {
  askConfirm,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type AccountRealQuotaDto,
  type BatchOutcomeStatus,
  type SlotSyncAlertDto,
  type WebQuotaBatchOutcome,
  type WebQuotaCheckItem,
  type WebQuotaHourlyPoint,
  type WebQuotaSnapshot,
  type WqAction,
} from '../shared/ipc.ts';
import { areaTrendChart, areaTrendChartSvg, escapeXml, type DailyChartEntry } from './charts.ts';

export interface DashboardWebQuotaController {
  refresh(silent?: boolean): Promise<void>;
  setActive(active: boolean): void;
  dispose(): void;
}

const b04Compiled =
  typeof __FUSION_ENABLE_B04__ === 'boolean'
    ? __FUSION_ENABLE_B04__
    : !import.meta.env ||
      (import.meta.env.VITE_ENABLE_B04 !== false &&
        import.meta.env.VITE_ENABLE_B04 !== '0' &&
        import.meta.env.VITE_FUSION_TIER !== 'L1');

const MODES: Record<string, string> = { managed: '托管', attached: '外部只读', legacy: '原版', unavailable: '未开启' };
const CHKS = '本体,配置,目录,端口,Go,转发,协议,附件,账号,清理,统计,隔离'.split(',');
const STS: Record<string, string> = { ok: '通过', fail: '需处理', disabled: '未启用', unverified: '未验证' };
const ACTS: Record<string, string> = { none: '正常', start_engine: '启引擎', check_proxy: '查代理', sync_extension: '同步', repair_client: '查接入', review_conflict: '看差异', retry_later: '稍后' };
const ACCS: Record<string, string> = { ready: '就绪', stopped: '停用', cooldown: '冷却', auth_required: '需登录', busy: '忙碌', error: '异常' };
const CLNS: Record<string, string> = { ok: '正常', partial_failed: '部分失败', none: '无', unknown: '不提供' };
const OUTS: Record<BatchOutcomeStatus, [string, string]> = {
  succeeded: ['ok', '成功'],
  stopped: ['muted', '已停止'],
  busy: ['warn', '忙'],
  failed: ['err', '失败'],
  unchanged: ['muted', '未改变'],
};
const TIERS: Record<string, string> = { ultra: 'Ultra', pro: 'Pro', free: '免费档', unknown: '待识别' };

function readDashDrift(a: SlotSyncAlertDto | null | undefined): { expected: string; observed: string } | null {
  if (!a || typeof a !== 'object') return null;
  if ('kind' in a && a.kind === 'IdentityOrTierDrift') return a;
  if ('IdentityOrTierDrift' in a && a.IdentityOrTierDrift) return a.IdentityOrTierDrift;
  return null;
}

export function renderDashRealQuotaHtml(q: AccountRealQuotaDto): string {
  const mkBar = (lbl: string, pct: number | null, txt: string) => {
    const w = typeof pct === 'number' && Number.isFinite(pct) ? Math.max(0, Math.min(100, Math.round(pct))) : 0;
    return `<small class="wq-r">${lbl} ${escapeXml(txt || `${w}%`)}<span class="fp-dk" style="width:42px"><span class="fp-df" style="width:${w}%"></span></span></small>`;
  };
  return `<span class="wq-r"><span class="fp-tg ${q.tier_group === 'free' ? 'warn' : 'info'}">${TIERS[q.tier_group] ?? '待识别'}</span>${mkBar('5h余', q.remain_5h_pct, q.remain_5h_text)}${mkBar('周余', q.remain_7d_pct, q.remain_7d_text)}${q.is_stale ? '<span class="fp-tg muted">缓存</span>' : ''}</span>`;
}

export function summarizeCheckCounts(items: readonly WebQuotaCheckItem[]) {
  const c = { ok: 0, fail: 0, disabled: 0, unverified: 0, total: items.length };
  for (const it of items) c[it.state]++;
  return c;
}

export function formatRolling5hText(r: WebQuotaSnapshot['rolling5h']): string {
  return r.unknownHistory
    ? r.totalSuccessRequests ? `成功${r.totalSuccessRequests}次(启用后)` : '未知(仅启用后)'
    : `${r.totalUnits}${r.unitLabel === 'units' ? '单位' : '次'}(${r.totalSuccessRequests}次)`;
}

export function isWebQuotaFresh(snap: WebQuotaSnapshot | null, freshAtMs: number, nowMs = Date.now()): boolean {
  return Boolean(snap?.stateFresh) && freshAtMs > 0 && nowMs - freshAtMs <= 15_000;
}

export function computeLocalCountdownSec(snap: WebQuotaSnapshot | null, freshAtMs: number, nowMs = Date.now()): number | null {
  const r = snap?.rolling5h;
  if (!r || r.countdownSource === 'none' || r.nextReleaseSec === null) return null;
  return Math.max(0, r.nextReleaseSec - (freshAtMs > 0 ? Math.max(0, Math.floor((nowMs - freshAtMs) / 1000)) : 0));
}

export function build12hChartEntries(trend12h: readonly WebQuotaHourlyPoint[], useUnits: boolean): DailyChartEntry[] {
  return trend12h.map((b) => {
    const d = b.hourStartMs > 0 ? new Date(b.hourStartMs) : null;
    return {
      date: d && !Number.isNaN(d.getTime()) ? `${String(d.getHours()).padStart(2, '0')}:00` : b.label,
      tokens: Math.max(0, useUnits ? b.units : b.requests),
      cost: 0,
    };
  });
}

export function formatBatchOutcomeSummary(outcomes: readonly WebQuotaBatchOutcome[]): string {
  const c: Record<BatchOutcomeStatus, number> = { succeeded: 0, stopped: 0, busy: 0, failed: 0, unchanged: 0 };
  for (const o of outcomes) c[o.status]++;
  return (Object.keys(OUTS) as BatchOutcomeStatus[]).filter((k) => c[k]).map((k) => `${OUTS[k][1]}${c[k]}`).join('·') || '已生效';
}

export function createDashboardWebQuotaSection(
  host: HTMLElement,
  opts: { showToast: (m: string) => void; enableB04?: boolean },
): DashboardWebQuotaController {
  const b04On = b04Compiled && (opts.enableB04 ?? true);
  let snap: WebQuotaSnapshot | null = null, chks: WebQuotaCheckItem[] | null = null, rqs: AccountRealQuotaDto[] | null = null;
  let busy = false, active = false, disposed = false, open = false, bdOpen = false, inFlight = false, freshAt = 0, wasFresh = false;
  let tPoll: ReturnType<typeof setInterval> | null = null;
  let tTick: ReturnType<typeof setInterval> | null = null;
  const sel = new Set<string>();

  const stop = () => {
    if (tPoll !== null) { clearInterval(tPoll); tPoll = null; }
    if (tTick !== null) { clearInterval(tTick); tTick = null; }
  };

  const relText = (now = Date.now()) => {
    if (!snap) return '无';
    const sec = computeLocalCountdownSec(snap, freshAt, now);
    if (sec === null) return snap.rolling5h.totalSuccessRequests ? '最早移出窗' : '无';
    const t = sec <= 0 ? '即将释放' : sec >= 3600 ? `${(sec / 3600) | 0}h${((sec % 3600) / 60) | 0}m` : sec >= 60 ? `${(sec / 60) | 0}m${sec % 60}s` : `${sec}s`;
    return `${t}${snap.rolling5h.nextReleaseUnits != null ? `(释${snap.rolling5h.nextReleaseUnits})` : ''}`;
  };

  const sync = () => {
    stop();
    if (!active || disposed || document.hidden || !snap || snap.mode === 'unavailable') return;
    if (isTauriRuntime()) {
      tPoll = setInterval(() => (!active || disposed || document.hidden ? stop() : void refresh(true)), 5_000);
    }
    tTick = setInterval(() => {
      if (!active || disposed || document.hidden || !snap) return stop();
      const now = Date.now();
      if (isWebQuotaFresh(snap, freshAt, now) !== wasFresh) return render();
      const el = host.querySelector('#wqRelTag');
      if (el) el.textContent = `释放:${relText(now)}`;
    }, 1_000);
  };

  const run = async (fn: () => Promise<void>) => {
    if (busy || !isTauriRuntime()) return;
    busy = true; render();
    try { await fn(); } catch (e) { opts.showToast(formatIpcError(e)); }
    finally { busy = false; if (!disposed) render(); }
  };

  const plan = (a: WqAction, refs: string[], msg: string) => run(async () => {
    if (!snap) return;
    const p = await ipc.wqPlan({ instanceId: snap.instanceId, epoch: snap.epoch }, a, refs);
    if (p.planId && await askConfirm(msg, '审批')) {
      await ipc.wqApply(p.planId, await ipc.wqRequestApproval(p.planId));
      await refresh(true);
      const outs = snap?.lastBatchOutcomes;
      opts.showToast(outs?.length ? formatBatchOutcomeSummary(outs) : '已生效');
    }
  });

  const render = () => {
    if (disposed) return;
    const m = snap?.mode ?? 'unavailable', r = snap?.rolling5h, g = snap?.gatewayLoad;
    const on = m === 'managed' || m === 'legacy', d = busy ? ' disabled' : '', canToggle = Boolean(snap?.capabilityFlags.canToggleAccount);
    const tg = (c: string, t: string) => `<span class="fp-tg ${c}">${t}</span>`;
    const bt = (a: string, t: string, dis = busy) => `<button class="dash-mini-btn" type="button" ${a}${dis ? ' disabled' : ''}>${t}</button>`;
    const kpi = (k: string, v: string) => `<div class="wq-chk"><small>${k}</small><b>${escapeXml(v)}</b></div>`;
    let body = '';

    if (snap) {
      const cf = (e: boolean, a: boolean | null) => a === null ? (m === 'attached' ? '不提供' : '未生效') : a === e ? '生效' : '未生效';
      const ec = snap.effectiveConfig;
      body += `<div class="wq-r"><span id="wqRelTag" class="fp-tg muted">释放:${escapeXml(relText())}</span>${tg('muted', `web_channel:${cf(ec.expectedWebChannel, ec.actualWebChannel)}`)}${tg('muted', `auto_del:${cf(ec.expectedAutoDelete, ec.actualAutoDelete)}(${CLNS[ec.lastCleanupStatus] ?? '未知'})`)}</div>`;

      if (b04On) {
        const u = r?.unitLabel === 'units';
        const svg = areaTrendChartSvg(
          areaTrendChart(build12hChartEntries(snap.trend12h ?? [], u), { width: 520, height: 110, padTop: 10, padRight: 8, padBottom: 18, padLeft: 34, maWindow: 3 }),
          { yTicks: 3, gradientId: 'wq', seriesLabel: u ? '12h用量' : '12h请求', maLabel: '3h均线', withCrosshair: false, axisLabel: (p, i, arr) => (i % 3 === 0 || i === arr.length - 1 ? p.label : '') },
        );
        const bd = snap.breakdown ?? [];
        body += `<div class="wq-chart">${svg}</div><div class="wq-r">${bt('data-w="bd"', `${bdOpen ? '收起' : '展开'}分组明细(${bd.length})`)}</div>`;
        if (bdOpen) {
          body += bd.length
            ? `<div class="wq-bd">${bd.map((x) => `<div class="wq-chk wq-r"><span>${escapeXml(x.accountAlias)}·${escapeXml(x.modelKey)}</span><small>${x.amount}${x.unit === 'units' ? '单位' : '次'}(${x.requests}次)</small></div>`).join('')}</div>`
            : '<small>近5h无明细</small>';
        }
      }

      if (m === 'attached') {
        body += '<div class="wq-ro">外部只读连接模式：已禁用全部单账号与批量启停控制，仅可查看。</div>';
      } else if (b04On && canToggle && snap.accounts.length > 0) {
        const sc = snap.accounts.filter((a) => sel.has(a.accountAlias)).length;
        body += `<div class="wq-r wq-batch">${bt('data-w="all"', sc === snap.accounts.length ? '取消' : '全选')}${bt('data-w="b-en"', `批量启用(${sc})`, busy || !sc)}${bt('data-w="b-dis"', `批量停用(${sc})`, busy || !sc)}</div>`;
      }

      const quotas = rqs ?? snap.realQuotas ?? snap.real_quotas ?? [];
      body += snap.accounts.length
        ? snap.accounts.map((a, idx) => {
            const q = quotas.find((it) => it.label === a.accountAlias || it.account_id === idx);
            return `<div class="wq-chk wq-r"><span class="wq-r">${b04On && canToggle ? `<input type="checkbox" data-sel="${escapeXml(a.accountAlias)}"${sel.has(a.accountAlias) ? ' checked' : ''}${d}>` : ''}<b>${escapeXml(a.accountAlias)}</b>${tg(a.state === 'ready' ? 'ok' : a.state === 'stopped' ? 'muted' : 'warn', ACCS[a.state] ?? '异常')}${q ? renderDashRealQuotaHtml(q) : ''}</span><span class="wq-r"><small>${a.rolling5hUnits}/${a.rolling5hRequests}次</small>${canToggle ? bt(`data-a="${escapeXml(a.accountAlias)}" data-e="${a.state === 'stopped' ? 1 : 0}"`, a.state === 'stopped' ? '启用' : '停用') : m === 'attached' ? '<small>只读</small>' : ''}</span></div>`;
          }).join('')
        : '<small>暂无账号</small>';

      if (b04On && snap.lastBatchOutcomes?.length) {
        body += `<div class="wq-bd">${snap.lastBatchOutcomes.map((o) => `<div class="wq-chk wq-r"><span>${escapeXml(o.accountAlias)}</span>${tg(OUTS[o.status]?.[0] ?? 'muted', OUTS[o.status]?.[1] ?? escapeXml(o.status))}<small>${escapeXml(o.message)}</small></div>`).join('')}</div>`;
      }
    }

    if (chks?.length === 12) {
      const c = summarizeCheckCounts(chks);
      body += `<small>体检:通过${c.ok} 需处理${c.fail} 未启用${c.disabled} 未验证${c.unverified}</small><div class="wq-kpis">${chks.map((it) => `<div class="wq-chk wq-r is-${it.state}"><span>${it.id < 10 ? 0 : ''}${it.id}${CHKS[it.id - 1] ?? ''}</span>${tg(it.state === 'ok' ? 'ok' : it.state === 'fail' ? 'err' : it.state === 'unverified' ? 'warn' : 'muted', STS[it.state])}<small>${ACTS[it.nextAction]}</small></div>`).join('')}</div>`;
    }

    const drifts = (snap?.slotAlerts ?? [])
      .map((x) => ({ alias: x.accountAlias, d: readDashDrift(x.alert) }))
      .filter((x): x is { alias: string; d: { expected: string; observed: string } } => x.d !== null);
    const driftHtml = drifts.length
      ? `<div class="fp-vb is-warn" role="alert"><b>检测到账号串位或套餐掉档，已冻结防覆盖：</b><span>${drifts.map((x) => `${escapeXml(x.alias)}(${escapeXml(x.d.expected)}→${escapeXml(x.d.observed)})`).join('；')}</span></div>`
      : '';
    wasFresh = isWebQuotaFresh(snap, freshAt);
    host.innerHTML = `<section class="dash-panel-card fp-s"><div class="wq-r"><div class="wq-r"><span class="dash-section-title">网页额度</span>${tg(m === 'managed' || m === 'attached' ? 'ok' : 'muted', MODES[m])}${snap && m !== 'unavailable' ? tg(wasFresh ? 'ok' : 'warn', wasFresh ? '实时' : '待刷') : ''}</div><div class="wq-r">${bt('data-w="rq"', '真额度')}${bt('data-w="check"', busy ? '检查中' : '12项体检')}${bt('data-w="refresh"', '刷新')}${snap?.capabilityFlags.canStartStopEngine ? bt(`data-w="${on ? 'stop' : 'start'}"`, on ? '停用' : '开启') : ''}</div></div>${driftHtml}<div class="wq-kpis">${kpi('引擎', snap ? `${MODES[m]}·${snap.instanceId}` : '未开启')}${kpi('近5h', r ? formatRolling5hText(r) : '未知(仅启用后)')}${kpi('负载', g ? `RPH ${g.rph}/${g.rphLimit ?? '-'} RPM ${g.rpm}/${g.rpmLimit ?? '-'} 并发 ${g.inflight}/${g.inflightLimit ?? '-'}${g.localRejectedCount ? ` 拒${g.localRejectedCount}` : ''}` : '未启用')}${kpi('检查', snap?.checkedAt ? formatRelativeTime(snap.checkedAt) : '未检查')}</div><details class="fp-det"${open ? ' open' : ''}><summary>详情(${b04On ? '趋势/分组/' : ''}倒计时/12项体检/账号)</summary><div class="fp-s">${body}</div></details></section>`;
    const dEl = host.querySelector('details');
    if (dEl) dEl.ontoggle = () => { open = dEl.open; };
  };

  host.onchange = (ev) => {
    const t = ev.target;
    const alias = t instanceof Element ? t.getAttribute('data-sel') : null;
    if (!alias) return;
    if ((t as HTMLInputElement).checked) sel.add(alias);
    else sel.delete(alias);
    render();
  };

  host.onclick = (ev) => {
    const t = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-w],[data-a]') : null;
    if (!t) return;
    const act = t.dataset.w;
    if (act === 'rq') void run(async () => {
      if (document.hidden) return;
      open = true;
      rqs = await ipc.webquotaRefreshRealQuota();
      opts.showToast('已更新真实 5h / 周剩余额度');
    });
    else if (act === 'check') void run(async () => {
      open = true;
      chks = await ipc.wqCheck(snap ? { instanceId: snap.instanceId, epoch: snap.epoch } : { instanceId: 'default', epoch: 0 });
      const c = summarizeCheckCounts(chks);
      opts.showToast(c.fail + c.unverified ? `通过${c.ok} 需处理${c.fail} 未启用${c.disabled} 未验证${c.unverified}` : `已检查项均正常(${c.ok}/12)`);
    });
    else if (act === 'refresh') void refresh(false);
    else if (act === 'bd') { bdOpen = !bdOpen; render(); }
    else if (act === 'all' && snap) {
      const all = snap.accounts.map((a) => a.accountAlias);
      const full = all.length > 0 && all.every((a) => sel.has(a));
      sel.clear();
      if (!full) for (const a of all) sel.add(a);
      render();
    } else if ((act === 'b-en' || act === 'b-dis') && snap && b04On && snap.capabilityFlags.canToggleAccount) {
      const refs = snap.accounts.map((a) => a.accountAlias).filter((a) => sel.has(a));
      if (refs.length) void plan(act === 'b-en' ? 'enable' : 'disable', refs, `确认${act === 'b-en' ? '启用' : '停用'}${refs.length}个账号(不自动重试)：${refs.join('、')}？`);
    } else if (act === 'start' || act === 'stop') void plan(act, [], `确认${act === 'stop' ? '停用' : '开启'}引擎？`);
    else if (t.dataset.a && snap?.capabilityFlags.canToggleAccount) void plan(t.dataset.e === '1' ? 'enable' : 'disable', [t.dataset.a], `确认操作「${t.dataset.a}」？`);
  };

  const refresh = async (silent = false) => {
    if (disposed || inFlight || !isTauriRuntime()) { if (!disposed && !isTauriRuntime()) render(); return; }
    inFlight = true;
    try {
      const next = await ipc.wqSnapshot({ instanceId: 'default', epoch: snap?.epoch ?? 0 });
      if (disposed || (snap && next.epoch > 0 && snap.epoch > 0 && next.epoch < snap.epoch)) return;
      snap = next;
      freshAt = Date.now();
      const valid = new Set(next.accounts.map((a) => a.accountAlias));
      for (const s of [...sel]) if (!valid.has(s)) sel.delete(s);
      sync();
    } catch (e) { if (!silent) opts.showToast(formatIpcError(e)); }
    finally { inFlight = false; }
    if (!disposed) render();
  };

  const onVis = () => {
    if (disposed) return;
    if (document.hidden) return stop();
    if (active) {
      sync();
      if (isTauriRuntime() && b04On) void refresh(true);
      else render();
    }
  };
  document.addEventListener('visibilitychange', onVis);

  render();
  return {
    refresh,
    setActive(next) {
      active = next && !document.hidden;
      if (active) { void refresh(true); sync(); }
      else stop();
    },
    dispose() {
      disposed = true; stop();
      document.removeEventListener('visibilitychange', onVis);
      host.onclick = null; host.onchange = null; host.replaceChildren();
    },
  };
}
