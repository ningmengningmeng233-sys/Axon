import { renderIconHtml } from '../shared/icons.ts';
import {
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

const esc = (v: string | number | null | undefined): string =>
  String(v ?? '').replace(/[&<>"']/g, (c) =>
    c === '&' ? '&amp;' : c === '<' ? '&lt;' : c === '>' ? '&gt;' : c === '"' ? '&quot;' : '&#39;',
  );

const clamp = (v: number | null | undefined): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? Math.max(0, Math.min(100, Math.round(v))) : null;

const pill = (tone: string, txt: string): string =>
  `<span class="wq-status-pill${tone ? ` is-${tone}` : ''}">${esc(txt)}</span>`;

const tierName = (raw: string): string => {
  const k = raw.trim().toLowerCase();
  return k === 'free' ? '免费档' : k === 'ultra' ? 'Ultra 档' : k === 'pro' ? 'Pro 档' : raw;
};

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
  const btn = (cls: string, attr: string, txt: string) =>
    `<button class="${cls}" type="button" ${attr}${dis}>${esc(txt)}</button>`;
  const inp = (field: string, ph: string, tp = 'text', sm = false) =>
    `<input class="es-in${sm ? ' es-in-sm' : ''}" type="${tp}" data-es-field="${field}" placeholder="${ph}">`;
  const step = (n: number, done: boolean, title: string, desc: string, body: string) =>
    `<div class="wq-step-item${done ? ' is-done' : ''}"><span class="wq-step-num">${n}</span><div class="wq-step-content"><div class="wq-step-title">${title}</div><div class="wq-step-desc">${desc}</div>${body}</div></div>`;

  const tone = snap.tripped_reason ? 'err' : snap.enabled && snap.protected_channels > 0 ? 'ok' : 'idle';
  const stTxt = snap.tripped_reason
    ? `出口变动已断流保护：${snap.tripped_reason}`
    : snap.enabled && snap.protected_channels > 0
      ? `${snap.protected_channels} 条专属通道受保护${snap.clash_bypass_active ? '（已绕过本机 Clash 套娃）' : ''}`
      : '按需开启（不抢系统代理 · 不改电脑时间）';

  const drifts = snap.slots
    .map((s) => ({ label: s.label, d: extractDriftAlert(s.active_alert) }))
    .filter((x): x is { label: string; d: { expected: string; observed: string } } => x.d !== null);

  const alertHtml = drifts.length
    ? `<div class="wq-error-banner" role="alert"><div class="wq-error-head">${renderIconHtml('warning', { size: 15, className: 'wq-inline-ico' })}<span class="wq-error-title">检测到账号串位或掉为免费档，已自动冻结防覆盖</span></div><p class="wq-error-desc">${drifts
        .map((x) => `${esc(x.label)}（原 ${esc(tierName(x.d.expected))} → 现 ${esc(tierName(x.d.observed))}）`)
        .join('；')}。已拒绝覆盖原有效凭证，请点对应账号「纯净浏览器」核对。</p></div>`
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
      ? `<div class="es-form">${inp('subUrl', '粘贴订阅链接（加密存储）', 'password')}${btn('ctrl-btn wq-btn-primary', 'data-es-act="save-sub"', '保存订阅')}${btn('ctrl-btn', 'data-es-act="close-form"', '收起')}</div>`
      : fm === 'add'
        ? `<div class="es-form">${inp('nodeName', '备注(如 美西住宅)')}<select class="es-sel" data-es-field="protocol"><option value="socks5">SOCKS5</option><option value="http">HTTP</option><option value="trojan">Trojan</option><option value="vmess">VMess</option></select>${inp('server', '服务器地址')}${inp('port', '端口', 'number', true)}${inp('country', '地区(US)', 'text', true)}${inp('username', '账号(选填)')}${inp('secret', '密码(加密)', 'password')}${btn('ctrl-btn wq-btn-primary', 'data-es-act="save-node"', '保存节点')}${btn('ctrl-btn', 'data-es-act="close-form"', '收起')}</div>`
        : '';

  const qMap = new Map<number, AccountRealQuotaDto>();
  for (const q of snap.real_quotas ?? []) qMap.set(q.account_id, q);

  const slotsHtml = snap.slots.length
    ? `<div class="wq-account-list">${snap.slots
        .map((s, idx) => {
          const d = extractDriftAlert(s.active_alert);
          const q = s.real_quota ?? qMap.get(idx);
          const meta = [s.region_label || s.country_code || `专属端口 ${s.dedicated_port}`, s.is_residential ? '住宅 IP' : '', s.capsule_tz || '']
            .filter(Boolean)
            .join(' · ');
          const sub = d
            ? `<span class="es-alert-inline">检测到掉为${esc(tierName(d.observed))}，已冻结防覆盖！</span>`
            : `<span class="wq-account-sub">${esc(meta)}</span>`;
          const sid = esc(s.slot_id);
          return `<div class="wq-account-row es-slot-row${d ? ' is-drift' : ''}"><div class="wq-account-info"><div class="wq-title-group"><span class="wq-account-name">${esc(s.label)}</span>${pill(d ? 'warn' : s.guard_state === 'protected' ? 'ok' : '', d ? '已冻结' : TIERS[s.last_known_tier] ?? '待识别')}</div>${sub}${q ? renderRealQuotaBarsHtml(q) : ''}</div><div class="wq-btn-row">${btn(d ? 'ctrl-btn wq-btn-primary' : 'ctrl-btn', `data-es-capsule="browser" data-slot="${sid}"`, d ? '纯净浏览器排查' : '纯净浏览器')}${btn('ctrl-btn', `data-es-capsule="terminal" data-slot="${sid}"`, '专属终端')}</div></div>`;
        })
        .join('')}</div>`
    : '<div class="empty-quiet">添加节点后即可为 Claude、Codex、Gemini 绑定固定 IP 与独立沙盒。</div>';

  const showChecks = Boolean(
    ui.showAllChecks || snap.host_checks?.some((i) => !i.passed) || snap.phone_checks?.some((i) => !i.passed),
  );

  return `<section class="subview-card wq-card es-card" aria-label="可信网络与账号环境"><div class="wq-card-head"><div class="wq-title-group">${renderIconHtml('shield', { size: 15, className: 'wq-brand-ico' })}<span class="wq-card-title">可信网络与账号环境</span>${pill(tone, stTxt)}</div></div>${alertHtml}<div class="wq-wizard-steps">${step(
    1,
    snap.nodes.length > 0,
    '第一步：节点与低延迟链',
    '高速节点带静态住宅 IP 降低延迟，直走物理网卡绕开本机 Clash 二次套娃。',
    `<div class="wq-btn-row">${btn('ctrl-btn', 'data-es-act="toggle-sub"', '导入订阅')}${btn('ctrl-btn', 'data-es-act="toggle-add"', '+ 静态住宅 IP')}</div>${formHtml}<div class="es-chain-row"><span class="wq-muted-meta">前置加速</span><select class="es-sel" aria-label="前置加速节点" data-es-role="front"${dis}>${optsOf(snap.active_front_node_id, '不挂前置（直连落地）', false)}</select><span class="wq-muted-meta">→ 落地</span><select class="es-sel" aria-label="落地住宅节点" data-es-role="landing"${dis}>${optsOf(snap.active_landing_node_id, '选择落地住宅节点', true)}</select>${btn('ctrl-btn wq-btn-primary', 'data-es-act="bind-chain"', '应用链路')}</div>`,
  )}${step(
    2,
    snap.protected_channels > 0 && !drifts.length,
    '第二步：我的 AI 账号沙盒',
    '一账号一固定 IP · 不改电脑北京时间（仅在专属窗口内对齐目标地区时区与语言）。',
    slotsHtml,
  )}${step(
    3,
    false,
    '第三步：防风控一键真体检',
    '实测出口一致性与防内网外泄；安卓手机仅做纯只读检查，绝不改手机设置。',
    `<div class="wq-btn-row">${btn('ctrl-btn', 'data-es-check="host"', chkLabel('体检本机环境', snap.host_checks, ui.busyKey === 'check-host'))}${btn('ctrl-btn', 'data-es-check="phone"', chkLabel('体检已连安卓手机', snap.phone_checks, ui.busyKey === 'check-phone'))}${btn('micro-btn', 'data-es-act="refresh-quota"', ui.busyKey === 'quota' ? '查询中…' : '刷新真实额度')}</div>${showChecks ? chkListHtml('本机体检结果', snap.host_checks) + chkListHtml('安卓手机只读体检结果', snap.phone_checks) : ''}`,
  )}</div></section>`;
}

export function createEnvShieldSection(
  host: HTMLElement,
  opts: { showToast?: (msg: string) => void; onQuotaUpdated?: (quotas: AccountRealQuotaDto[]) => void } = {},
): EnvShieldController {
  let disposed = false, formMode: EnvShieldFormMode = 'none', busyKey = '', showAllChecks = false;
  let snap = createEmptyEnvShieldSnapshot();
  const toast = (m: string) => opts.showToast?.(m);
  const render = () => {
    if (!disposed) host.innerHTML = renderEnvShieldThreeStepCard(snap, { formMode, busyKey, showAllChecks });
  };
  const val = (f: string) => host.querySelector<HTMLInputElement | HTMLSelectElement>(`[data-es-field="${f}"]`)?.value.trim() ?? '';

  const run = async (key: string, fn: () => Promise<void>) => {
    if (busyKey || disposed) return;
    if (!isTauriRuntime()) return toast('请在桌面端使用可信网络与沙盒功能');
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

  host.onclick = (ev) => {
    const el = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-es-act],[data-es-capsule],[data-es-check]') : null;
    if (!el || busyKey) return;
    const act = el.dataset.esAct;
    if (act === 'toggle-sub' || act === 'toggle-add' || act === 'close-form') {
      const next: EnvShieldFormMode = act === 'toggle-sub' ? 'sub' : act === 'toggle-add' ? 'add' : 'none';
      formMode = formMode === next ? 'none' : next;
      render();
      if (formMode !== 'none') {
        const formEl = host.querySelector<HTMLElement>('.es-form');
        formEl?.scrollIntoView?.({ block: 'nearest' });
        formEl?.querySelector<HTMLInputElement>('input')?.focus?.();
      }
      return;
    }
    if (act === 'bind-chain') {
      const front = host.querySelector<HTMLSelectElement>('[data-es-role="front"]')?.value || null;
      const landing = host.querySelector<HTMLSelectElement>('[data-es-role="landing"]')?.value || null;
      if (!landing) return toast('请先选择一个落地住宅节点');
      return void run('bind', async () => {
        snap = await ipc.envShieldSaveNodeOrChain({ action: 'bind_chain', front_node_id: front, landing_node_id: landing });
        toast(
          snap.tripped_reason
            ? `已熔断保护：${snap.tripped_reason}`
            : snap.protected_channels > 0
              ? `已启动 ${snap.protected_channels} 条专属通道`
              : '低延迟链式通道已生效',
        );
      });
    }
    if (act === 'save-sub') {
      const url = val('subUrl');
      if (!url) return toast('请先粘贴订阅链接');
      return void run('sub', async () => {
        snap = await ipc.envShieldSaveNodeOrChain({ action: 'import_subscription', subscription_url: url });
        formMode = 'none';
        toast(`订阅已加密导入（共 ${snap.nodes.length} 节点）`);
      });
    }
    if (act === 'save-node') {
      const server = val('server'), port = Number(val('port'));
      if (!server || !Number.isInteger(port) || port < 1 || port > 65535) return toast('请填写有效服务器地址与端口');
      const req: SaveNodeChainReq = {
        action: 'add_static_node',
        node_name: val('nodeName') || server,
        protocol: val('protocol') || 'socks5',
        server,
        port,
        expected_country: val('country') || null,
        username: val('username') || null,
        secret: val('secret') || null,
      };
      return void run('add', async () => {
        snap = await ipc.envShieldSaveNodeOrChain(req);
        formMode = 'none';
        toast('静态住宅节点已加密保存');
      });
    }
    if (act === 'refresh-quota') {
      return void run('quota', async () => {
        const qs = await ipc.webquotaRefreshRealQuota();
        snap = { ...snap, real_quotas: qs };
        opts.onQuotaUpdated?.(qs);
        toast(qs.length ? `已同步 ${qs.length} 个账号的真实 5h / 周剩余额度` : '暂无可查询的网页额度账号，请先启用网页额度并登录');
      });
    }
    const cap = el.dataset.esCapsule, sid = el.dataset.slot;
    if ((cap === 'browser' || cap === 'terminal') && sid) {
      return void run(`cap-${sid}`, async () => {
        const r = await ipc.envShieldOpenSlotCapsule(sid, cap);
        toast(r.message || `已打开隔离${cap === 'browser' ? '纯净浏览器' : '专属终端'}`);
      });
    }
    const chk = el.dataset.esCheck;
    if (chk === 'host' || chk === 'phone') {
      const cc = snap.nodes.find((n) => n.id === snap.active_landing_node_id)?.expected_country || 'US';
      void run(`check-${chk}`, async () => {
        const items = await ipc.envShieldRunCheck(chk, cc);
        showAllChecks = true;
        snap = chk === 'host' ? { ...snap, host_checks: items } : { ...snap, phone_checks: items };
        const ok = items.filter((i) => i.passed).length;
        toast(ok === items.length ? `体检通过（${ok}/${items.length} 绿灯）` : `发现 ${items.length - ok} 项防风控提醒`);
      });
    }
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
      host.replaceChildren();
    },
  };
}
