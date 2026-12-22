import { renderIconHtml } from '../shared/icons.ts';
import {
  askConfirm,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type AccountRealQuotaDto,
  type AccountTierGroup,
  type EnvCheckItemDto,
  type EnvShieldSnapshotDto,
  type SaveNodeChainReq,
  type SlotSyncAlertDto,
} from '../shared/ipc.ts';

export type EnvShieldFormMode = 'none' | 'sub' | 'add';

export interface EnvShieldController {
  refresh(silent?: boolean): Promise<void>;
  dispose(): void;
}

const TIERS: Record<AccountTierGroup, string> = {
  ultra: 'Ultra',
  pro: 'Pro',
  free: '免费档',
  unknown: '待识别',
};

const ESC: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (v: string | number | null | undefined): string =>
  String(v ?? '').replace(/[&<>"']/g, (c) => ESC[c]);

const clamp = (v: number | null | undefined): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? Math.max(0, Math.min(100, Math.round(v))) : null;

const pill = (tone: string, txt: string): string =>
  `<span class="wq-status-pill${tone ? ` is-${tone}` : ''}">${esc(txt)}</span>`;

const tierName = (r: string): string => TIERS[r.trim().toLowerCase() as AccountTierGroup] ?? r;

export function createEmptyEnvShieldSnapshot(): EnvShieldSnapshotDto {
  return {
    enabled: false,
    protected_channels: 0,
    clash_bypass_active: false,
    physical_iface: null,
    active_front_node_id: null,
    active_landing_node_id: null,
    nodes: [],
    slots: [],
  };
}

export function extractDriftAlert(
  a: SlotSyncAlertDto | null | undefined,
): { expected: string; observed: string } | null {
  if (!a || typeof a !== 'object') return null;
  if ('kind' in a && a.kind === 'IdentityOrTierDrift') return { expected: a.expected, observed: a.observed };
  if ('IdentityOrTierDrift' in a && a.IdentityOrTierDrift) return a.IdentityOrTierDrift;
  return null;
}

export function renderRealQuotaBarsHtml(q: AccountRealQuotaDto): string {
  const bar = (lbl: string, pct: number | null, txt: string) => {
    const p = clamp(pct);
    const label = txt || (p !== null ? `${p}%` : '—');
    return `<div class="es-qitem"><span class="es-qmeta">${lbl} ${esc(label)}</span><div class="es-qtrack"><div class="es-qfill${p !== null && p <= 20 ? ' is-low' : ''}" style="width:${p ?? 0}%"></div></div></div>`;
  };
  return `<div class="es-qbars">${bar('5h余', q.remain_5h_pct, q.remain_5h_text)}${bar('周余', q.remain_7d_pct, q.remain_7d_text)}${q.is_stale ? pill('', '缓存') : ''}</div>`;
}

function chkLabel(base: string, items: ReadonlyArray<EnvCheckItemDto> | undefined, busy: boolean): string {
  if (busy) return `${base}（检查中…）`;
  if (!items?.length) return base;
  const ok = items.filter((i) => i.passed).length;
  return ok === items.length ? `${base}（${ok}/${items.length} 绿灯）` : `${base}（需留意 ${items.length - ok} 项）`;
}

function chkListHtml(title: string, items: ReadonlyArray<EnvCheckItemDto> | undefined): string {
  if (!items?.length) return '';
  return `<div class="es-chk-group"><div class="wq-subhead">${esc(title)}</div>${items
    .map(
      (it) =>
        `<div class="wq-test-result ${it.passed ? 'is-ok' : 'is-warn'}"><div class="es-row-between"><span class="wq-step-title">${esc(it.title)}</span>${pill(it.passed ? 'ok' : it.severity === 'block' ? 'err' : 'warn', it.passed ? '绿灯' : it.severity === 'block' ? '阻断' : '提醒')}</div><span class="wq-test-meta">${esc(it.summary)}${it.fix_hint ? ` · 建议：${esc(it.fix_hint)}` : ''}</span></div>`,
    )
    .join('')}</div>`;
}

export function renderEnvShieldThreeStepCard(
  snap: EnvShieldSnapshotDto,
  ui: { formMode?: EnvShieldFormMode; busyKey?: string; showAllChecks?: boolean } = {},
): string {
  const fm = ui.formMode ?? 'none';
  const dis = ui.busyKey ? ' disabled' : '';
  const btn = (attr: string, txt: string, cls = 'ctrl-btn') =>
    `<button class="${cls}" type="button" ${attr}${dis}>${esc(txt)}</button>`;
  const inp = (field: string, ph: string, tp?: string, sm = false) =>
    `<input class="es-in${sm ? ' es-in-sm' : ''}"${tp ? ` type="${tp}"` : ''} data-ef="${field}" placeholder="${ph}">`;
  const step = (n: number, done: boolean, title: string, desc: string, body: string) =>
    `<div class="wq-step-item${done ? ' is-done' : ''}"><span class="wq-step-num">${n}</span><div class="wq-step-content"><div class="wq-step-title">${title}</div><div class="wq-step-desc">${desc}</div>${body}</div></div>`;

  const PRI = 'ctrl-btn wq-btn-primary', MIC = 'micro-btn';
  const tone = snap.tripped_reason ? 'err' : snap.enabled && snap.protected_channels > 0 ? 'ok' : 'idle';
  const stTxt = snap.tripped_reason
    ? `出口变动已断流：${snap.tripped_reason}`
    : snap.enabled && snap.protected_channels > 0
      ? `${snap.protected_channels} 条专属通道受保护${snap.clash_bypass_active ? '（已绕过本机 Clash 套娃）' : ''}`
      : '按需开启（不抢代理 · 不改时间）';

  const drifts = snap.slots
    .map((s) => ({ label: s.label, d: extractDriftAlert(s.active_alert) }))
    .filter((x): x is { label: string; d: { expected: string; observed: string } } => x.d !== null);

  const alertHtml = drifts.length
    ? `<div class="wq-error-banner" role="alert"><div class="wq-error-head">${renderIconHtml('warning', { size: 15, className: 'wq-inline-ico' })}<span class="wq-error-title">检测到掉档或身份变更，已冻结</span></div><p class="wq-error-desc">${drifts
        .map((x) => `${esc(x.label)}（原 ${esc(tierName(x.d.expected))} → 现 ${esc(tierName(x.d.observed))}）`)
        .join('；')}。已拒覆旧凭证，请点「纯净浏览器」核对。</p></div>`
    : '';

  const optsOf = (selId: string | null, emptyTxt: string, withCc: boolean) =>
    `<option value="">${emptyTxt}</option>` +
    snap.nodes
      .map(
        (n) =>
          `<option value="${esc(n.id)}"${selId === n.id ? ' selected' : ''}>${esc(n.name)}${withCc && n.expected_country ? ` (${esc(n.expected_country)})` : ''}</option>`,
      )
      .join('');

  const formHtml =
    fm === 'sub'
      ? `<div class="es-form">${inp('subUrl', '粘贴订阅链接(加密)', 'password')}${btn('data-ea="sub"', '保存订阅', PRI)}${btn('data-ea="x"', '收起')}</div>`
      : fm === 'add'
        ? `<div class="es-form">${inp('nodeName', '备注(如 美西住宅)')}<select class="es-sel" data-ef="protocol">${['socks5', 'http', 'trojan', 'vmess'].map((p) => `<option value="${p}">${p.toUpperCase()}</option>`).join('')}</select>${inp('server', '服务器地址')}${inp('port', '端口', 'number', true)}${inp('country', '地区(US)', undefined, true)}${inp('username', '账号(选填)')}${inp('secret', '密码(加密)', 'password')}${btn('data-ea="add"', '保存节点', PRI)}${btn('data-ea="x"', '收起')}</div>`
        : '';

  const qMap = new Map<number, AccountRealQuotaDto>();
  for (const q of snap.real_quotas ?? []) qMap.set(q.account_id, q);

  const slotsHtml = snap.slots.length
    ? `<div class="wq-account-list">${snap.slots
        .map((s, idx) => {
          const d = extractDriftAlert(s.active_alert);
          const q = s.real_quota ?? qMap.get(idx);
          const meta = [s.region_label || s.country_code || `端口 ${s.dedicated_port}`, s.is_residential ? '住宅 IP' : '', s.capsule_tz || '']
            .filter(Boolean)
            .join(' · ');
          const sub = d
            ? `<span class="es-alert-inline">掉为${esc(tierName(d.observed))}，已冻结！</span>`
            : `<span class="wq-account-sub">${esc(meta)}</span>`;
          const sid = esc(s.slot_id);
          const slotSel =
            snap.nodes.length > 0
              ? `<select class="es-sel" aria-label="${esc(s.label)}节点" data-en="${sid}"${dis}>${optsOf(s.bound_node_id, '未绑节点', true)}</select>`
              : '';
          const unfreezeBtn = d ? btn(`data-ea="uf" data-s="${sid}"`, '解冻', MIC) : '';
          const resetBtn =
            s.platform === 'gemini_web' ? '' : btn(`data-ea="rst" data-s="${sid}"`, '重置登录', MIC);
          return `<div class="wq-account-row es-slot-row${d ? ' is-drift' : ''}"><div class="wq-account-info"><div class="wq-title-group"><span class="wq-account-name">${esc(s.label)}</span>${pill(d ? 'warn' : s.guard_state === 'protected' ? 'ok' : '', d ? '已冻结' : TIERS[s.last_known_tier] ?? '待识别')}</div>${sub}${q ? renderRealQuotaBarsHtml(q) : ''}${slotSel}</div><div class="wq-btn-row">${btn(`data-ec="browser" data-s="${sid}"`, d ? '纯净浏览器排查' : '纯净浏览器', d ? PRI : 'ctrl-btn')}${btn(`data-ec="terminal" data-s="${sid}"`, '专属终端')}${unfreezeBtn}${resetBtn}</div></div>`;
        })
        .join('')}</div>`
    : '<div class="empty-quiet">添加节点后可绑固定 IP 与沙盒。</div>';

  const showChecks = Boolean(
    ui.showAllChecks || snap.host_checks?.some((i) => !i.passed) || snap.phone_checks?.some((i) => !i.passed),
  );
  const headBtns =
    (snap.nodes.length ? btn('data-ea="start"', '启动通道', PRI) : '') +
    (snap.protected_channels > 0 || snap.tripped_reason ? btn('data-ea="stop"', '停用通道', MIC) : '');
  const delBtn = snap.nodes.length ? btn('data-ea="del"', '删节点', MIC) : '';

  return `<section class="subview-card wq-card es-card" aria-label="可信网络与账号环境"><div class="wq-card-head"><div class="wq-title-group">${renderIconHtml('shield', { size: 15, className: 'wq-brand-ico' })}<span class="wq-card-title">可信网络与账号环境</span>${pill(tone, stTxt)}</div>${headBtns ? `<div class="wq-btn-row">${headBtns}</div>` : ''}</div>${alertHtml}<div class="wq-wizard-steps">${step(
    1,
    snap.nodes.length > 0,
    '第一步：节点与低延迟链',
    '前置带住宅 IP，直走网卡绕开 Clash 套娃。',
    `<div class="wq-btn-row">${btn('data-ea="ts"', '导入订阅')}${btn('data-ea="ta"', '+ 静态住宅 IP')}${delBtn}</div>${formHtml}<div class="es-chain-row"><span class="wq-muted-meta">前置加速</span><select class="es-sel" aria-label="前置" data-er="f"${dis}>${optsOf(snap.active_front_node_id, '不挂前置', false)}</select><span class="wq-muted-meta">→ 落地</span><select class="es-sel" aria-label="落地" data-er="l"${dis}>${optsOf(snap.active_landing_node_id, '选落地节点', true)}</select>${btn('data-ea="bind"', '保存链路')}</div>`,
  )}${step(
    2,
    snap.protected_channels > 0 && !drifts.length,
    '第二步：我的 AI 账号沙盒',
    '一账号一固定 IP · 不改电脑时间（专属终端锁目标时区，浏览器锁专属代理与语言）。',
    slotsHtml,
  )}${step(
    3,
    false,
    '第三步：防风控一键真体检',
    '实测出口与防外泄；安卓仅只读，不改设置。',
    `<div class="wq-btn-row">${btn('data-ek="host"', chkLabel('体检本机环境', snap.host_checks, ui.busyKey === 'check-host'))}${btn('data-ek="phone"', chkLabel('体检已连安卓手机', snap.phone_checks, ui.busyKey === 'check-phone'))}${btn('data-ea="rq"', ui.busyKey === 'quota' ? '查询中…' : '刷新真实额度', MIC)}</div>${showChecks ? chkListHtml('本机体检', snap.host_checks) + chkListHtml('安卓只读体检', snap.phone_checks) : ''}`,
  )}</div></section>`;
}

export function createEnvShieldSection(
  host: HTMLElement,
  opts: {
    showToast?: (msg: string) => void;
    onQuotaUpdated?: (quotas: AccountRealQuotaDto[]) => void;
    onSnapshotChange?: (snap: EnvShieldSnapshotDto) => void;
  } = {},
): EnvShieldController {
  let disposed = false, formMode: EnvShieldFormMode = 'none', busyKey = '', showAllChecks = false;
  let snap = createEmptyEnvShieldSnapshot();
  const toast = (m: string) => opts.showToast?.(m);
  const render = () => {
    if (!disposed) host.innerHTML = renderEnvShieldThreeStepCard(snap, { formMode, busyKey, showAllChecks });
  };
  const val = (f: string) => host.querySelector<HTMLInputElement | HTMLSelectElement>(`[data-ef="${f}"]`)?.value.trim() ?? '';
  const selVal = (r: string) => host.querySelector<HTMLSelectElement>(`[data-er="${r}"]`)?.value || null;

  const run = async (key: string, fn: () => Promise<void>) => {
    if (busyKey || disposed) return;
    if (!isTauriRuntime()) return toast('仅桌面端可用');
    busyKey = key;
    render();
    try {
      await fn();
    } catch (e) {
      toast(formatIpcError(e));
    } finally {
      busyKey = '';
      render();
    }
  };
  const mut = (k: string, req: SaveNodeChainReq, msg: string | (() => string), close?: boolean) =>
    void run(k, async () => {
      snap = await ipc.envShieldSaveNodeOrChain(req);
      opts.onSnapshotChange?.(snap);
      if (close) formMode = 'none';
      toast(typeof msg === 'function' ? msg() : msg);
    });

  host.onclick = async (ev) => {
    const el = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-ea],[data-ec],[data-ek]') : null;
    if (!el || busyKey) return;
    const act = el.dataset.ea, sid = el.dataset.s;
    if (act === 'ts' || act === 'ta' || act === 'x') {
      const next: EnvShieldFormMode = act === 'ts' ? 'sub' : act === 'ta' ? 'add' : 'none';
      formMode = formMode === next ? 'none' : next;
      render();
      if (formMode !== 'none') {
        const f = host.querySelector<HTMLElement>('.es-form');
        f?.scrollIntoView?.({ block: 'nearest' });
        f?.querySelector<HTMLInputElement>('input')?.focus?.();
      }
      return;
    }
    if (act === 'stop') return mut('stop', { action: 'stop_channels' }, '专属通道已停用');
    if (act === 'del') {
      const id = selVal('l');
      if (!id) return toast('请先选择要删除的落地节点');
      const nm = snap.nodes.find((n) => n.id === id)?.name || id;
      if (!(await askConfirm(`确定删除节点「${nm}」？已绑槽位将解除绑定。`, '删除'))) return;
      return mut('del', { action: 'delete_node', landing_node_id: id }, '已删除节点');
    }
    if (act === 'uf' && sid) return mut('uf', { action: 'unfreeze_slot', slot_id: sid }, '已解除冻结');
    if (act === 'rst' && sid) {
      if (!(await askConfirm('将先加密备份再仅清理该槽位专属终端登录凭证，保留历史与配置，不改动全局登录，继续？', '重置'))) return;
      return mut('rst', { action: 'reset_cli_preserve_assets', slot_id: sid }, '已备份并清理登录凭证');
    }
    if (act === 'bind') {
      const landing = selVal('l');
      if (!landing) return toast('请先选择落地节点');
      return mut('bind', { action: 'bind_chain', front_node_id: selVal('f'), landing_node_id: landing }, '链路已保存');
    }
    if (act === 'start') {
      const landing = selVal('l');
      return mut(
        'start',
        landing ? { action: 'start_channels', landing_node_id: landing } : { action: 'start_channels' },
        () =>
          snap.tripped_reason
            ? `已熔断保护：${snap.tripped_reason}`
            : snap.protected_channels > 0
              ? `已启动 ${snap.protected_channels} 条专属通道`
              : '暂无已绑节点的槽位，未启动通道',
      );
    }
    if (act === 'sub') {
      const url = val('subUrl');
      if (!url) return toast('请先粘贴订阅链接');
      return mut('sub', { action: 'import_subscription', subscription_url: url }, () => `已导入 ${snap.nodes.length} 节点`, true);
    }
    if (act === 'add') {
      const server = val('server'), port = Number(val('port'));
      if (!server || !Number.isInteger(port) || port < 1 || port > 65535) return toast('请填有效地址与端口');
      return mut(
        'add',
        {
          action: 'add_static_node',
          node_name: val('nodeName') || server,
          protocol: val('protocol') || 'socks5',
          server,
          port,
          expected_country: val('country') || null,
          username: val('username') || null,
          secret: val('secret') || null,
        },
        '节点已加密保存',
        true,
      );
    }
    if (act === 'rq') {
      return void run('quota', async () => {
        const qs = await ipc.webquotaRefreshRealQuota();
        snap = { ...snap, real_quotas: qs };
        opts.onQuotaUpdated?.(qs);
        toast(qs.length ? `已同步 ${qs.length} 个账号真实额度` : '暂无可查询的网页额度账号');
      });
    }
    const cap = el.dataset.ec;
    if ((cap === 'browser' || cap === 'terminal') && sid) {
      return void run(`cap-${sid}`, async () => {
        const r = await ipc.envShieldOpenSlotCapsule(sid, cap);
        toast(r.message || `已打开${cap === 'browser' ? '纯净浏览器' : '专属终端'}`);
      });
    }
    const chk = el.dataset.ek;
    if (chk === 'host' || chk === 'phone') {
      const cc = snap.nodes.find((n) => n.id === snap.active_landing_node_id)?.expected_country || 'US';
      void run(`check-${chk}`, async () => {
        const items = await ipc.envShieldRunCheck(chk, cc);
        showAllChecks = true;
        snap = chk === 'host' ? { ...snap, host_checks: items } : { ...snap, phone_checks: items };
        opts.onSnapshotChange?.(snap);
        const ok = items.filter((i) => i.passed).length;
        toast(ok === items.length ? `通过（${ok}/${items.length} 绿灯）` : `${items.length - ok} 项需留意`);
      });
    }
  };

  host.onchange = (ev) => {
    const sel = ev.target instanceof HTMLSelectElement ? ev.target : null;
    const sid = sel?.dataset.en;
    if (!sel || !sid || busyKey) return;
    mut(`slot-${sid}`, { action: 'bind_slot_node', slot_id: sid, landing_node_id: sel.value || null }, '专属节点已更新');
  };

  const isEditing = () => {
    const ae = typeof document !== 'undefined' ? document.activeElement : null;
    return Boolean(ae && host.contains(ae) && /^(INPUT|SELECT|TEXTAREA)$/.test(ae.tagName));
  };

  const refresh = async (silent = false) => {
    if (disposed || !isTauriRuntime()) return render();
    try {
      const next = await ipc.envShieldSnapshot();
      if (disposed) return;
      snap = {
        ...next,
        host_checks: next.host_checks ?? snap.host_checks,
        phone_checks: next.phone_checks ?? snap.phone_checks,
        real_quotas: next.real_quotas ?? snap.real_quotas,
      };
      opts.onSnapshotChange?.(snap);
      if (next.real_quotas?.length) opts.onQuotaUpdated?.([...next.real_quotas]);
    } catch (e) {
      if (!silent) toast(formatIpcError(e));
    }
    if (silent && (formMode !== 'none' || isEditing())) return;
    render();
  };

  render();
  return {
    refresh,
    dispose() {
      disposed = true;
      host.onclick = null;
      host.onchange = null;
      host.replaceChildren();
    },
  };
}
