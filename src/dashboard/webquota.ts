import { formatRelativeTime, formatResetCountdown } from '../shared/format.ts';
import { askConfirm, formatIpcError, ipc, isTauriRuntime, type WebQuotaCheckItem, type WebQuotaSnapshot, type WqAction } from '../shared/ipc.ts';
import { escapeXml } from './charts.ts';

export interface DashboardWebQuotaController {
  refresh(silent?: boolean): Promise<void>;
  setActive(active: boolean): void;
  dispose(): void;
}

const MODES: Record<string, string> = { managed: '托管', attached: '外部只读', legacy: '原版', unavailable: '未开启' };
const CHKS = '本体,配置,目录,端口,Go,转发,协议,附件,账号,清理,统计,隔离'.split(',');
const STS: Record<string, string> = { ok: '通过', fail: '需处理', disabled: '未启用', unverified: '未验证' };
const ACTS: Record<string, string> = { none: '正常', start_engine: '启引擎', check_proxy: '查代理', sync_extension: '同步', repair_client: '查接入', review_conflict: '看差异', retry_later: '稍后' };
const ACCS: Record<string, string> = { ready: '就绪', stopped: '停用', cooldown: '冷却', auth_required: '需登录', busy: '忙碌', error: '异常' };
const CLNS: Record<string, string> = { ok: '正常', partial_failed: '部分失败', none: '无', unknown: '不提供' };

export function summarizeCheckCounts(items: readonly WebQuotaCheckItem[]) {
  const c = { ok: 0, fail: 0, disabled: 0, unverified: 0, total: items.length };
  for (const it of items) c[it.state]++;
  return c;
}

export function formatRolling5hText(r: WebQuotaSnapshot['rolling5h']): string {
  return r.unknownHistory
    ? (r.totalSuccessRequests ? `成功${r.totalSuccessRequests}次(启用后)` : '未知(仅启用后)')
    : `${r.totalUnits}${r.unitLabel === 'units' ? '单位' : '次'}(${r.totalSuccessRequests}次)`;
}

export function createDashboardWebQuotaSection(host: HTMLElement, opts: { showToast: (m: string) => void }): DashboardWebQuotaController {
  let snap: WebQuotaSnapshot | null = null, chks: WebQuotaCheckItem[] | null = null, busy = false, active = false, disposed = false, open = false, freshAt = 0, timer: number | null = null;
  const stop = () => { if (timer !== null) { clearInterval(timer); timer = null; } };
  const sync = () => {
    stop();
    if (active && !disposed && isTauriRuntime() && !document.hidden && snap?.mode !== 'unavailable' && snap) {
      timer = window.setInterval(() => (!active || disposed || document.hidden ? stop() : void refresh(true)), 5000);
    }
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
      opts.showToast('已生效');
      await refresh(true);
    }
  });
  const render = () => {
    if (disposed) return;
    const m = snap?.mode ?? 'unavailable', r = snap?.rolling5h, g = snap?.gatewayLoad, on = m === 'managed' || m === 'legacy', d = busy ? ' disabled' : '';
    const tg = (c: string, t: string) => `<span class="fp-tg ${c}">${t}</span>`;
    const bt = (a: string, t: string) => `<button class="dash-mini-btn" type="button" ${a}${d}>${t}</button>`;
    const kpi = (k: string, v: string) => `<div class="wq-chk"><small>${k}</small><b>${escapeXml(v)}</b></div>`;
    let body = '';
    if (snap) {
      const rel = r && r.countdownSource !== 'none' && r.nextReleaseSec !== null
        ? `${formatResetCountdown(Math.floor(snap.checkedAt / 1000) + r.nextReleaseSec)}${r.nextReleaseUnits != null ? `(释${r.nextReleaseUnits})` : ''}`
        : r?.totalSuccessRequests ? '最早移出窗' : '无';
      const ec = snap.effectiveConfig, cf = (e: boolean, a: boolean | null) => a === null ? (m === 'attached' ? '不提供' : '未生效') : a === e ? '生效' : '未生效';
      body += `<div class="wq-r">${tg('muted', `释放:${escapeXml(rel)}`)}${tg('muted', `web_channel:${cf(ec.expectedWebChannel, ec.actualWebChannel)}`)}${tg('muted', `auto_del:${cf(ec.expectedAutoDelete, ec.actualAutoDelete)}(${CLNS[ec.lastCleanupStatus] ?? '未知'})`)}</div>`
        + (snap.accounts.length ? snap.accounts.map((a) => `<div class="wq-chk wq-r"><b>${escapeXml(a.accountAlias)}</b>${tg(a.state === 'ready' ? 'ok' : 'warn', ACCS[a.state])}<small>${a.rolling5hUnits}/${a.rolling5hRequests}次</small>${snap?.capabilityFlags.canToggleAccount ? bt(`data-a="${escapeXml(a.accountAlias)}" data-e="${a.state === 'stopped' ? 1 : 0}"`, a.state === 'stopped' ? '启用' : '停用') : m === 'attached' ? '<small>只读</small>' : ''}</div>`).join('') : '<small>暂无账号</small>');
    }
    if (chks?.length === 12) {
      const c = summarizeCheckCounts(chks);
      body += `<small>体检:通过${c.ok} 需处理${c.fail} 未启用${c.disabled} 未验证${c.unverified}</small><div class="wq-kpis">${chks.map((it) => `<div class="wq-chk wq-r is-${it.state}"><span>${it.id < 10 ? 0 : ''}${it.id}${CHKS[it.id - 1] ?? ''}</span>${tg(it.state === 'ok' ? 'ok' : it.state === 'fail' ? 'err' : it.state === 'unverified' ? 'warn' : 'muted', STS[it.state])}<small>${ACTS[it.nextAction]}</small></div>`).join('')}</div>`;
    }
    const fresh = Boolean(snap?.stateFresh) && Date.now() - freshAt <= 15_000;
    host.innerHTML = `<section class="dash-panel-card fp-s"><div class="wq-r"><div class="wq-r"><span class="dash-section-title">网页额度</span>${tg(m === 'managed' || m === 'attached' ? 'ok' : 'muted', MODES[m])}${snap && m !== 'unavailable' ? tg(fresh ? 'ok' : 'warn', fresh ? '实时' : '待刷') : ''}</div><div class="wq-r">${bt('data-w="check"', busy ? '检查中' : '12项体检')}${bt('data-w="refresh"', '刷新')}${snap?.capabilityFlags.canStartStopEngine ? bt(`data-w="${on ? 'stop' : 'start'}"`, on ? '停用' : '开启') : ''}</div></div><div class="wq-kpis">${kpi('引擎', snap ? `${MODES[m]}·${snap.instanceId}` : '未开启')}${kpi('近5h', r ? formatRolling5hText(r) : '未知(仅启用后)')}${kpi('负载', g ? `RPH ${g.rph}/${g.rphLimit ?? '-'} RPM ${g.rpm}/${g.rpmLimit ?? '-'} 并发 ${g.inflight}/${g.inflightLimit ?? '-'}${g.localRejectedCount ? ` 拒${g.localRejectedCount}` : ''}` : '未启用')}${kpi('检查', snap?.checkedAt ? formatRelativeTime(snap.checkedAt) : '未检查')}</div><details class="fp-det"${open ? ' open' : ''}><summary>详情(倒计时/策略/12项体检/账号)</summary><div class="fp-s">${body}</div></details></section>`;
    const dEl = host.querySelector('details');
    if (dEl) dEl.ontoggle = () => { open = dEl.open; };
  };
  host.onclick = (ev) => {
    const t = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-w],[data-a]') : null;
    if (!t) return;
    const act = t.dataset.w;
    if (act === 'check') void run(async () => {
      open = true;
      chks = await ipc.wqCheck(snap ? { instanceId: snap.instanceId, epoch: snap.epoch } : { instanceId: 'default', epoch: 0 });
      const c = summarizeCheckCounts(chks);
      opts.showToast(c.fail + c.unverified ? `通过${c.ok} 需处理${c.fail} 未启用${c.disabled} 未验证${c.unverified}` : `已检查项均正常(${c.ok}/12)`);
    });
    else if (act === 'refresh') void refresh(false);
    else if (act === 'start' || act === 'stop') void plan(act, [], `确认${act === 'stop' ? '停用' : '开启'}引擎？`);
    else if (t.dataset.a) void plan(t.dataset.e === '1' ? 'enable' : 'disable', [t.dataset.a], `确认操作「${t.dataset.a}」？`);
  };
  const refresh = async (silent = false) => {
    if (disposed || !isTauriRuntime()) { if (!disposed) render(); return; }
    try { snap = await ipc.wqSnapshot({ instanceId: 'default', epoch: snap?.epoch ?? 0 }); freshAt = Date.now(); sync(); }
    catch (e) { if (!silent) opts.showToast(formatIpcError(e)); }
    if (!disposed) render();
  };
  render();
  return {
    refresh,
    setActive(next) { active = next; if (next) { void refresh(true); sync(); } else stop(); },
    dispose() { disposed = true; stop(); host.onclick = null; host.replaceChildren(); },
  };
}
