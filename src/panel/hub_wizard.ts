import {
  askConfirm,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type AppStateSnapshot,
  type AwayReadinessEnv,
  type GeminiBridgeStatus,
  type HubOneClickConnectResult,
  type HubServiceProfile,
  type HubSnapshot,
  type PinkyStatus,
  type RemoteConfigState,
  type TunnelState,
} from '../shared/ipc.ts';
import { renderIcon, type IconName } from '../shared/icons.ts';

// Never display a previous route while the next one is still being checked.
export function readyCloudEndpoint(
  state: Pick<AppStateSnapshot, 'tunnel_state' | 'kill_switched'> | null | undefined,
  snapshot: Pick<HubSnapshot, 'active_mcp_endpoint' | 'active_mcp_public_url'>,
): string | null {
  if (state?.kill_switched || state?.tunnel_state.phase !== 'Online') return null;
  const url = state.tunnel_state.public_url.replace(/\/+$/, '');
  if (!url || url !== snapshot.active_mcp_public_url?.replace(/\/+$/, '')) return null;
  const endpoint = snapshot.active_mcp_endpoint;
  return endpoint?.startsWith(`${url}/mcp/`) && endpoint.length > url.length + 5 ? endpoint : null;
}

export function isCloudEndpointPublic(
  mcpUrl: string,
  snap?: Pick<HubSnapshot, 'services'> | null,
): boolean {
  const trimmed = mcpUrl.trim();
  if (!trimmed || /^https?:\/\/(?:127\.0\.0\.1|localhost)(?::|\/|$)/i.test(trimmed)) {
    return false;
  }
  const mcpSvc = snap?.services?.find(
    (s) => s.profile.id === 'muse-mcp' || s.profile.kind === 'builtin_mcp',
  );
  if (mcpSvc?.tailscale_mode === 'serve') {
    if (trimmed.includes('.ts.net')) return false;
    const tsUrl = mcpSvc.tailscale_url?.replace(/\/+$/, '');
    if (tsUrl && trimmed.startsWith(tsUrl)) return false;
  }
  return true;
}

export type HubViewId = 'home' | 'cloud' | 'wechat' | 'gemini' | 'phone' | 'apps';
export type HubTabId = HubViewId | 'wizard' | 'services' | 'qr';

export interface HubWizardController {
  open: (view?: HubTabId, autoServiceId?: string) => void;
  close: () => void;
  refresh: (silent?: boolean, force?: boolean) => Promise<boolean>;
  onTunnelState: (st: TunnelState) => void;
  onRemoteConfigUpdated: () => void;
  onUnauthorized: () => void;
  isOpen: () => boolean;
}

export interface WechatReadinessItem {
  id: 'fixedUrl' | 'workspaceAccess' | 'autoReconnect' | 'acPowerAwake' | 'authAndConnection' | 'updateAndRedlineGuard';
  title: string;
  status: 'ok' | 'warn' | 'info';
  detail: string;
  actionId?: 'go_cloud' | 'enable_write' | 'trust_ws' | 'enable_reconnect' | 'copy_powercfg' | 'release_kill';
  actionLabel?: string;
}

export interface WechatReadinessReport {
  items: WechatReadinessItem[];
  readyCount: number;
  totalCount: number;
  allPassed: boolean;
}

export const WECHAT_MUSE_BRIDGE_PROMPT =
  '帮我用 wechat-ilink-muse-bridge 把微信接入你：https://github.com/gfydfhcf/wechat-ilink-muse-bridge';

const POWERCFG_NO_AC_SLEEP_CMD = 'powercfg /change standby-timeout-ac 0';

export function evaluateWechatAwayReadiness(
  appState: {
    kill_switched?: boolean;
    active_workspace_readonly?: boolean;
    workspace_trusted?: boolean;
    workspace_full_auto?: boolean;
    mcp_endpoint_url?: string | null;
    config?: {
      tunnel_kind?: string;
      auto_connect?: boolean;
      auto_reconnect_tunnel?: boolean;
      keep_awake_on_tunnel?: boolean;
      cf_named_tunnel?: boolean;
    };
  } | null | undefined,
  hubSnap: {
    active_mcp_endpoint?: string | null;
    active_mcp_public_url?: string | null;
  } | null | undefined,
  env: Partial<AwayReadinessEnv> | null | undefined,
): WechatReadinessReport {
  const endpoint = (hubSnap?.active_mcp_endpoint || appState?.mcp_endpoint_url || '').trim();
  const isQuickTunnel = /\.trycloudflare\.com\b/i.test(endpoint) && !appState?.config?.cf_named_tunnel;
  const hasPublicUrl = /^https?:\/\//i.test(endpoint) && !/127\.0\.0\.1|localhost/i.test(endpoint);

  const fixedUrlItem: WechatReadinessItem = !hasPublicUrl
    ? {
        id: 'fixedUrl',
        title: '1. 公网连接网址固定',
        status: 'warn',
        detail: '尚未开启公网稳连线路，出门后微信里的 Muse 无法连回家里电脑。',
        actionId: 'go_cloud',
        actionLabel: '去选稳连线路',
      }
    : isQuickTunnel
      ? {
          id: 'fixedUrl',
          title: '1. 公网连接网址固定',
          status: 'warn',
          detail: '当前是免注册临时网址，换线或重启后会变地址；出门前请切为 Tailscale 稳连或固定域名。',
          actionId: 'go_cloud',
          actionLabel: '换固定稳连',
        }
      : {
          id: 'fixedUrl',
          title: '1. 公网连接网址固定',
          status: 'ok',
          detail: '已使用固定稳连地址，重启或重连不会掉地址。',
        };

  const canWrite = !appState?.active_workspace_readonly;
  const isTrusted = Boolean(appState?.workspace_trusted || appState?.workspace_full_auto);
  const workspaceItem: WechatReadinessItem = !canWrite
    ? {
        id: 'workspaceAccess',
        title: '2. 文件夹允许改文件且已授权',
        status: 'warn',
        detail: '当前文件夹设为「只让 AI 看」，出门用微信让 Muse 改文件会被直接拦下。',
        actionId: 'enable_write',
        actionLabel: '设为允许 AI 改文件',
      }
    : !isTrusted
      ? {
          id: 'workspaceAccess',
          title: '2. 文件夹允许改文件且已授权',
          status: 'warn',
          detail: '当前开启了「改文件前先问我」，出门后电脑弹窗没人点会一直干等；建议开启「始终允许此文件夹」。',
          actionId: 'trust_ws',
          actionLabel: '始终允许此文件夹',
        }
      : {
          id: 'workspaceAccess',
          title: '2. 文件夹允许改文件且已授权',
          status: 'ok',
          detail: '已允许 AI 改文件并始终信任当前文件夹（高危红线仍受本机保护）。',
        };

  const autoReconnect = Boolean(appState?.config?.auto_reconnect_tunnel ?? true);
  const autoConnect = Boolean(appState?.config?.auto_connect ?? false);
  const reconnectItem: WechatReadinessItem =
    autoReconnect && autoConnect
      ? {
          id: 'autoReconnect',
          title: '3. 开机自连与断线自动重连',
          status: 'ok',
          detail: '已开启打开即连与掉线自动重连，网络波动会自动接回。',
        }
      : {
          id: 'autoReconnect',
          title: '3. 开机自连与断线自动重连',
          status: 'warn',
          detail: !autoReconnect
            ? '断线自动重连未开启，家里宽带闪断后不会自动重连。'
            : '「打开软件自动恢复连接」未开启，电脑意外重启后不会自动上线。',
          actionId: 'enable_reconnect',
          actionLabel: '一键全部开启',
        };

  const platform = (env?.platform ?? '').toLowerCase();
  const acMins = env?.ac_sleep_timeout_mins ?? null;
  const keepAwake = Boolean(appState?.config?.keep_awake_on_tunnel ?? true);
  const powerItem: WechatReadinessItem =
    platform === 'windows' && typeof acMins === 'number' && acMins > 0
      ? {
          id: 'acPowerAwake',
          title: '4. 电脑插电不自动睡眠',
          status: 'warn',
          detail: `当前电源计划（${env?.power_plan_name || '默认'}）插电 ${acMins} 分钟后会自动睡眠，睡着后必断联。建议改为「从不」或执行电源命令关闭。`,
          actionId: 'copy_powercfg',
          actionLabel: '复制关睡眠命令',
        }
      : platform === 'windows' && acMins === 0
        ? {
            id: 'acPowerAwake',
            title: '4. 电脑插电不自动睡眠',
            status: 'ok',
            detail: `Windows 插电睡眠已设为永不休眠（${env?.power_plan_name || '当前电源计划'}）${keepAwake ? '，且连接防休眠已开启' : ''}。`,
          }
        : keepAwake
          ? {
              id: 'acPowerAwake',
              title: '4. 电脑插电不自动睡眠',
              status: 'ok',
              detail: '已开启「连接期间防止系统休眠」，请同时保持电源插好不合盖。',
            }
          : {
              id: 'acPowerAwake',
              title: '4. 电脑插电不自动睡眠',
              status: 'warn',
              detail: '建议在系统电源设置中将接通电源后的自动睡眠改为「从不」。',
              actionId: 'copy_powercfg',
              actionLabel: '复制关睡眠命令',
            };

  const killSwitched = Boolean(appState?.kill_switched);
  const oauthDays = env?.oauth_min_remaining_days ?? null;
  const authItem: WechatReadinessItem = killSwitched
    ? {
        id: 'authAndConnection',
        title: '5. 未处于断开态且授权有效',
        status: 'warn',
        detail: '当前软件正处于「断开」状态，所有远程修改与执行均会被拦截。',
        actionId: 'release_kill',
        actionLabel: '立即恢复连接',
      }
    : typeof oauthDays === 'number' && oauthDays < 3
      ? {
          id: 'authAndConnection',
          title: '5. 未处于断开态且授权有效',
          status: 'warn',
          detail: `检测到网页授权配对客户端有效期仅剩 ${oauthDays} 天，出门前建议重新配对以免半途过期。`,
        }
      : {
          id: 'authAndConnection',
          title: '5. 未处于断开态且授权有效',
          status: 'ok',
          detail: '云端连接未被断开，授权状态正常。',
        };

  const guardItem: WechatReadinessItem = {
    id: 'updateAndRedlineGuard',
    title: '6. 系统更新与硬红线安全边界',
    status: 'info',
    detail:
      '出门前建议在系统「Windows 更新」里暂停自动更新 7 天；另外删系统目录、写敏感脚本、窗体截屏与手机敏感操作仍需本机确认，出门期间无法远程绕过。',
  };

  const actionable = [fixedUrlItem, workspaceItem, reconnectItem, powerItem, authItem];
  const readyCount = actionable.filter((i) => i.status === 'ok').length;
  const totalCount = actionable.length;
  return {
    items: [...actionable, guardItem],
    readyCount,
    totalCount,
    allPassed: readyCount === totalCount,
  };
}

function isSafeDlUrl(raw?: string | null): raw is string {
  const s = (raw ?? '').trim();
  if (!s || /[\r\n\0]/.test(s)) return false;
  try {
    const u = new URL(s);
    return (
      (u.protocol === 'https:' ||
        (u.protocol === 'http:' && (u.hostname === '127.0.0.1' || u.hostname === 'localhost'))) &&
      !u.username &&
      !u.password
    );
  } catch {
    return false;
  }
}

const TOOL_ALIASES: Record<string, string[]> = {
  'cmdc-pak': ['cmdc-pak', 'pak'],
  'hark-gateway': ['hark-gateway', 'hark'],
  'cmdc-pool': ['cmdc-pool', 'cmdc'],
  'antigravity-usage-monitor': ['antigravity-usage-monitor', 'usage-monitor', 'aum'],
};

function resolveToolDownloadInfo(prof: HubServiceProfile, rc: RemoteConfigState | null): { url: string | null; desc: string } {
  let url = isSafeDlUrl(prof.guide_url) ? prof.guide_url : null;
  let desc = prof.description || '';
  const tools = rc?.tools;
  if (tools) {
    for (const key of TOOL_ALIASES[prof.id] ?? [prof.id]) {
      const meta = tools[key];
      if (!meta) continue;
      if (!url && isSafeDlUrl(meta.download_url)) url = meta.download_url;
      if (meta.desc && meta.desc.trim()) desc = meta.desc.trim();
      break;
    }
  }
  return { url, desc };
}

function appendTechError(parent: HTMLElement, rawErr: unknown, fallbackPrefix = ''): void {
  const parts = extractErrorParts(rawErr);
  const msg = fallbackPrefix ? `${fallbackPrefix}${parts.message}` : parts.message;
  parent.append(el('div', 'hub-probe-out', msg));
  if (parts.detail) {
    const det = el('details', 'tech-details');
    det.append(el('summary', undefined, '技术详情'));
    det.append(el('pre', undefined, parts.detail));
    parent.append(det);
  }
}

function buildMcpClientTemplate(kind: 'cursor' | 'claude' | 'cherry', url: string): string {
  if (kind === 'cursor') {
    return JSON.stringify({ mcpServers: { lingohub: { url } } }, null, 2);
  }
  if (kind === 'claude') {
    return `claude mcp add --transport http lingohub "${url}"`;
  }
  return JSON.stringify({ name: '智枢 LingoHub', type: 'streamableHttp', baseUrl: url }, null, 2);
}

const CA = 'ctrl-btn ctrl-accent', CB = 'ctrl-btn', MB = 'micro-btn', HR = 'hub-btn-row', HC = 'hub-card', HCH = 'hub-card-head', HCT = 'hub-card-title', HH = 'hub-hint', HMI = 'hub-mini-input', HTR = 'hub-title-row';
function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls = '',
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

function mkBtn(cls: string, text?: string, disabled = false): HTMLButtonElement {
  const b = el('button', cls, text);
  b.type = 'button';
  if (disabled) b.disabled = true;
  return b;
}
const onClick = (node: EventTarget | null, fn: (ev: MouseEvent) => void): void => {
  node?.addEventListener('click', fn as EventListener);
};

function iconBox(name: IconName, size = 15, cls = 'hub-inline-ico'): HTMLElement {
  const span = el('span', cls);
  span.append(renderIcon(name, { size }));
  return span;
}

function askTextInput(opts: {
  title: string;
  initialValue?: string;
  placeholder?: string;
  okLabel?: string;
}): Promise<string | null> {
  if (typeof document === 'undefined') return Promise.resolve(null);
  return new Promise((resolve) => {
    let settled = false;
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const ov = el('div', 'hub-modal-overlay');
    const box = el('div', 'hub-modal-box');
    box.setAttribute('role', 'dialog');
    box.setAttribute('aria-modal', 'true');

    const title = el('div', HCT, opts.title);
    const input = el('input', HMI);
    input.type = 'text';
    input.value = opts.initialValue ?? '';
    if (opts.placeholder) input.placeholder = opts.placeholder;

    const row = el('div', HR);
    row.style.justifyContent = 'flex-end';
    const btnCancel = mkBtn(MB, '取消');
    const btnOk = mkBtn(CA, opts.okLabel ?? '确定');

    const done = (val: string | null) => {
      if (settled) return;
      settled = true;
      document.removeEventListener('keydown', onKey);
      ov.remove();
      prevFocus?.focus();
      resolve(val);
    };

    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        done(null);
      } else if (e.key === 'Enter' && document.activeElement === input) {
        e.preventDefault();
        done(input.value);
      }
    };

    onClick(btnCancel, () => done(null));
    onClick(btnOk, () => done(input.value));
    onClick(ov, (ev) => {
      if (ev.target === ov) done(null);
    });

    document.addEventListener('keydown', onKey);
    row.append(btnCancel, btnOk);
    box.append(title, input, row);
    ov.append(box);
    document.body.append(ov);
    input.focus();
    input.select();
  });
}

function normalizeView(raw?: HubTabId): HubViewId {
  if (
    raw === 'cloud' ||
    raw === 'wechat' ||
    raw === 'gemini' ||
    raw === 'phone' ||
    raw === 'apps' ||
    raw === 'home'
  ) {
    return raw;
  }
  if (raw === 'services' || raw === 'qr') return 'apps';
  if (raw === 'wizard') return 'home';
  return 'home';
}

export const EXTRA_GATEWAY_PRESETS: readonly HubServiceProfile[] = [
  {
    id: 'c1-proxy',
    name: '绿 C1 代理网关',
    kind: 'local_http',
    port: 18080,
    launch_path: null,
    launch_args: [],
    exposure: 'none',
    tailscale_port: 0,
    description: '本机 StarTokenC1Connect 代理状态监控与一键启动（仅本机 18080）',
    guide_url: null,
    pinned_in_menu: false,
  },
  {
    id: 'magpie-codex',
    name: 'Magpie Codex 网关',
    kind: 'local_http',
    port: 3425,
    launch_path: null,
    launch_args: [],
    exposure: 'none',
    tailscale_port: 0,
    description: '本机 Magpie Codex 代理状态监控与一键启动（仅本机 3425）',
    guide_url: null,
    pinned_in_menu: false,
  },
  {
    id: 'antigravity-usage-monitor',
    name: 'Antigravity 用量监控',
    kind: 'local_http',
    port: 8788,
    launch_path: null,
    launch_args: [],
    exposure: 'none',
    tailscale_port: 0,
    description: 'Antigravity 实时速率/上下文/5h与周配额面板（仅本机 8788）',
    guide_url: 'https://github.com/yuhuan-dev/antigravity-usage-monitor',
    pinned_in_menu: false,
  },
];

export function mergeHubPresets(base: readonly HubServiceProfile[] = []): HubServiceProfile[] {
  const out = [...base];
  for (const p of EXTRA_GATEWAY_PRESETS) {
    if (!out.some((x) => x.id === p.id)) out.push(p);
  }
  return out;
}

export function initHubWizard(opts: {
  showToast: (msg: string) => void;
  onRefreshMainState: () => Promise<void>;
  onOpen?: () => void;
  onClose?: () => void;
  onSnapshot?: (snap: HubSnapshot) => void;
  getAppState?: () => AppStateSnapshot | null;
  isCloudBlocked?: () => boolean;
  getRemoteConfig?: () => RemoteConfigState | null;
  bindOpenTrigger?: boolean;
}): HubWizardController {
  const modal = document.getElementById('hub-wizard-modal');
  const body = document.getElementById('hub-wizard-body');
  const titleEl = document.getElementById('hub-modal-title');
  const backBtn = document.getElementById('btn-hub-back');

  let view: HubViewId = 'home';
  let latestSnap: HubSnapshot | null = null;
  let awayEnv: AwayReadinessEnv | null = null;
  let geminiStatus: GeminiBridgeStatus | null = null;
  let issuedGeminiUrl: string | null = null;
  let pinkyStatus: PinkyStatus | null = null;
  let selectedGemBrowser: 'chromium' | 'firefox' = 'chromium';
  let adbDetailsOpen = false;
  let busyKey = '';
  let refreshSequence = 0;
  let openSequence = 0;
  let routeRevision = 0;
  let snapshotFailed = false;
  let probeText = '';
  let cmdcOut = '';
  let activeQrName = '';
  let activeQrRes: HubOneClickConnectResult | null = null;
  let activeGatePin: string | null = null;
  let activeGateSvcId: string | null = null;
  let recent401Alert = false;
  let refreshInFlight: Promise<boolean> | null = null;
  let tunnelSyncTimer: number | null = null;
  let lastTriggerEl: HTMLElement | null = null;

  const syncHeader = () => {
    const map: Record<HubViewId, string> = {
      home: '你想做什么？',
      cloud: '连接云电脑',
      wechat: '用微信联系 Muse',
      gemini: '连接 Gemini',
      phone: '用云电脑操作手机',
      apps: '本机网关与常用工具',
    };
    if (titleEl) titleEl.textContent = map[view];
    if (backBtn) backBtn.hidden = view === 'home';
  };

  const runBusy = async (key: string, fn: () => Promise<void>, skipRefresh = false) => {
    if (busyKey) return;
    busyKey = key;
    renderBody();
    try {
      await fn();
    } catch (e) {
      opts.showToast(formatIpcError(e));
    } finally {
      busyKey = '';
      if (modal && !modal.hidden) renderBody();
      if (!skipRefresh) {
        void refresh(false, true);
      }
    }
  };

  const showDirectQr = async (name: string, url: string, isPublic: boolean, localUrl?: string | null) => {
    try {
      const qr_svg = await ipc.generateQrSvg(url);
      activeQrName = name;
      activeGatePin = null;
      activeGateSvcId = null;
      activeQrRes = {
        ok: true,
        step: 'ready',
        message: isPublic
          ? `「${name}」公网二维码已就绪，扫码或复制链接即可用。`
          : `「${name}」手机访问码已生成，用登了同一 Tailscale 的手机扫一下就能打开。`,
        url,
        local_url: localUrl ?? null,
        qr_svg,
        is_public: isPublic,
      };
      renderBody();
      window.setTimeout(() => {
        body?.querySelector('.hub-qr-card')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }, 40);
    } catch (e) {
      opts.showToast(`生成二维码失败：${formatIpcError(e)}`);
    }
  };

  const guardCloudConnect = (): boolean => {
    if (!opts.isCloudBlocked?.()) return false;
    opts.showToast('当前版本过旧，已暂停开启新的云电脑连接，请先在主面板顶部下载新版');
    return true;
  };

  const triggerOneClickService = async (svcId: string, svcName: string, preferPublic = false) => {
    if (svcId === 'muse-mcp' && guardCloudConnect()) return;
    await runBusy(`one-${svcId}`, async () => {
      const res = await ipc.hubOneClickConnect(svcId, preferPublic);
      activeQrName = svcName;
      activeGatePin = null;
      activeGateSvcId = null;
      activeQrRes = res;
      opts.showToast(res.message);
    });
  };

  const renderHomeView = (snap: HubSnapshot, root: HTMLElement) => {
    root.append(el('p', 'hub-lead', '选择要连接的设备或应用，按步骤完成设置。'));

    const tsReady = snap.tailscale.installed && snap.tailscale.logged_in;
    const bridgeOn = Boolean(readyCloudEndpoint(opts.getAppState?.(), snap));
    const gem = geminiStatus ?? snap.gemini_bridge;
    const pinky = pinkyStatus ?? snap.pinky;
    const onlinePhones = snap.phone.devices.filter((d) => d.state === 'device').length;
    const runningApps = snap.services.filter((s) => s.profile.kind !== 'builtin_mcp' && s.local_online);

    const mkTaskCard = (
      iconName: IconName,
      title: string,
      desc: string,
      badgeTxt: string,
      badgeCls: string,
      target: HubViewId,
    ) => {
      const card = mkBtn('hub-task-card');
      const top = el('div', 'hub-task-top');
      const ico = el('span', 'hub-task-ico');
      ico.append(renderIcon(iconName, { size: 17 }));
      top.append(
        ico,
        el('span', 'hub-task-title', title),
        el('span', `hub-badge ${badgeCls}`, badgeTxt),
      );
      const bot = el('div', 'hub-task-bot');
      bot.append(el('span', 'hub-task-desc', desc), el('span', 'hub-task-arrow', '进入 ›'));
      card.append(top, bot);
      onClick(card, () => {
        view = target;
        syncHeader();
        renderBody();
        if (target === 'wechat' || target === 'gemini' || target === 'phone') {
          void refresh(true, false);
        }
      });
      return card;
    };

    const wechatReady = evaluateWechatAwayReadiness(opts.getAppState?.(), snap, awayEnv);
    const gemConfigured = Boolean(
      gem?.has_token || gem?.native_host_registered_chromium || gem?.native_host_registered_firefox,
    );
    const phoneBadge = pinky?.bridge_enabled && pinky?.running_http
      ? 'Pinky 运行中'
      : pinky?.installed
        ? 'Pinky 已安装'
        : onlinePhones > 0
          ? `${onlinePhones} 台手机在线`
          : '去连手机';

    root.append(
      mkTaskCard(
        'cloud',
        '连接云电脑',
        '让 Muse 访问你选定的文件夹，按授权查看或修改文件。',
        bridgeOn ? '已连接' : '选线路连接',
        bridgeOn ? 'is-ok' : 'is-warn',
        'cloud',
      ),
      mkTaskCard(
        'wechat',
        '用微信联系 Muse',
        '通过微信 iLink 接入，出门前检查连接和审批状态。',
        wechatReady.allPassed ? '出门就绪' : `${wechatReady.readyCount}/${wechatReady.totalCount} 就绪`,
        wechatReady.allPassed ? 'is-ok' : 'is-warn',
        'wechat',
      ),
      mkTaskCard(
        'gemini',
        '连接 Gemini',
        '为网页版或桌面端设置连接地址和伴侣扩展。',
        gemConfigured ? '已配置' : '未配置',
        gemConfigured ? 'is-ok' : '',
        'gemini',
      ),
      mkTaskCard(
        'pinky',
        '用云电脑操作手机',
        '通过 Pinky 连接 iPhone 或安卓手机，安卓也可直连。',
        phoneBadge,
        pinky?.bridge_enabled || onlinePhones > 0 ? 'is-ok' : '',
        'phone',
      ),
      mkTaskCard(
        'apps',
        '本机网关与常用工具',
        '统一看 hark / pak / cmdc / C1 / Magpie 启停与手机访问。',
        runningApps.length > 0 ? `${runningApps.length} 项在线` : '一键管理',
        runningApps.length > 0 ? 'is-ok' : '',
        'apps',
      ),
    );

    const note = el('div', 'hub-soft-note');
    note.append(
      iconBox(
        tsReady ? 'check' : snap.tailscale.installed ? 'info' : 'lightbulb',
        14,
        `hub-inline-ico ${tsReady ? 'is-ok' : snap.tailscale.installed ? 'is-warn' : ''}`,
      ),
    );
    note.append(
      el(
        'span',
        undefined,
        tsReady
          ? 'Tailscale 客户端已在线。进入云电脑向导可查看当前线路。'
          : snap.tailscale.installed
            ? snap.tailscale.hint || 'Tailscale 尚未就绪，请打开客户端检查连接。'
            : '智枢安装包小巧轻便，需要什么工具时再按需下载，不往电脑塞多余软件。',
      ),
    );
    root.append(note);
  };

  const renderCloudView = (snap: HubSnapshot, root: HTMLElement) => {
    const ts = snap.tailscale;
    const tsReady = ts.installed && ts.logged_in;
    const mcpUrl = readyCloudEndpoint(opts.getAppState?.(), snap);
    const tsStopped = ts.backend_state === 'Stopped';
    const isTsBridge = Boolean(mcpUrl && mcpUrl.includes('.ts.net'));
    const isCfBridge = Boolean(mcpUrl && mcpUrl.includes('.trycloudflare.com'));

    root.append(
      el('p', 'hub-lead', '主推配合 Muse 云电脑使用：选一条连接线路，把生成的连接地址粘进 Muse 就行。'),
    );

    if (recent401Alert && mcpUrl) {
      const warnCard = el('section', HC);
      const wHead = el('div', HCH);
      const tRow = el('span', HTR);
      tRow.append(
        iconBox('warning', 14, 'hub-inline-ico is-warn'),
        el('span', HCT, '云电脑还在用旧连接密码重连'),
      );
      wHead.append(tRow, el('span', 'hub-badge is-warn', '需更新'));
      warnCard.append(wHead, el('p', HH, '智枢的连接密码换过以后，云电脑里的旧链接会被拒绝。点下面按钮复制最新地址去粘贴覆盖：'));
      const wRow = el('div', HR);
      const bFix401 = mkBtn(CA, '复制最新地址去替换');
      onClick(bFix401, () => {
        recent401Alert = false;
        void ipc.copyTextClipboard(mcpUrl).then((ok) => opts.showToast(ok ? '已复制最新地址，去 Muse 粘贴替换即可' : '复制失败'));
        renderBody();
      });
      wRow.append(bFix401);
      warnCard.append(wRow);
      root.append(warnCard);
    }

    const dualGrid = el('div', 'hub-dual-grid');

    // Card 1: Dynamic Tailscale title (never hardcode "装 Tailscale" when already installed)
    const tsCard = el('section', `hub-card hub-choice-card${isTsBridge ? ' is-active' : ''}`);
    const tsHead = el('div', HCH);
    const tsTitle = tsReady ? 'Tailscale 稳连' : tsStopped ? 'Tailscale 已关闭' : ts.installed ? '登录 Tailscale' : '装 Tailscale';
    tsHead.append(
      el('span', HCT, tsTitle),
      el('span', `hub-badge ${isTsBridge ? 'is-ok' : tsReady ? 'is-ok' : ''}`, isTsBridge ? '已连接' : tsReady ? '已就绪' : tsStopped ? '待开启' : '推荐'),
    );
    tsCard.append(
      tsHead,
      el('p', 'hub-choice-sub', '固定地址 · 需要账号'),
      el('p', HH, tsStopped ? '无需重新登录。请开启连接开关，再刷新状态。' : '适合经常从其他设备连接这台电脑。'),
    );
    const tsAct = el(
      'button',
      `hub-big-btn${isTsBridge ? '' : ' is-primary'}`,
      !ts.installed
        ? (busyKey === 'ts-win' ? '正在打开安装…' : '一键安装 Tailscale')
        : !tsReady
          ? busyKey === 'ts-gui' ? '正在打开…' : tsStopped ? '打开并连接 Tailscale' : '打开并登录 Tailscale'
          : isTsBridge
            ? '正在使用此线路'
            : (busyKey === 'ts-start' ? '正在切换…' : '开始连接（稳连）'),
    );
    tsAct.type = 'button';
    tsAct.disabled = Boolean(busyKey) || isTsBridge || (tsReady && Boolean(opts.isCloudBlocked?.()));
    onClick(tsAct, () => {
      if (!ts.installed) {
        void runBusy('ts-win', async () => {
          const r = await ipc.hubHelperAction('tailscale_winget');
          opts.showToast(r.message);
        });
      } else if (!tsReady) {
        void runBusy('ts-gui', async () => {
          const r = await ipc.hubHelperAction('tailscale_launch_gui');
          opts.showToast(r.message);
        });
      } else {
        if (guardCloudConnect()) return;
        void runBusy('ts-start', async () => {
          const r = await ipc.hubServiceAction('muse-mcp', 'start_local');
          opts.showToast(r.message);
          await opts.onRefreshMainState();
        });
      }
    });
    tsCard.append(tsAct);
    if (!ts.installed) {
      const bWeb = mkBtn(MB, '去官网下载');
      onClick(bWeb, () => void ipc.hubHelperAction('tailscale_open_download').then((r) => opts.showToast(r.message)));
      tsCard.append(bWeb);
    } else if (!tsReady) {
      const bRef = mkBtn(MB, '重新检查状态');
      onClick(bRef, () => void refresh(false, true).then((ok) => { if (ok) opts.showToast('已重新检查 Tailscale 状态'); }));
      tsCard.append(bRef);
    }

    // Card 2: No-registration line
    const cfCard = el('section', `hub-card hub-choice-card${isCfBridge ? ' is-active' : ''}`);
    const cfHead = el('div', HCH);
    cfHead.append(
      el('span', HCT, '免注册线路'),
      el('span', `hub-badge ${isCfBridge ? 'is-ok' : ''}`, isCfBridge ? '已连接' : '免账号'),
    );
    cfCard.append(
      cfHead,
      el('p', 'hub-choice-sub', '临时地址 · 无需账号'),
      el('p', HH, '适合临时连接。重连后地址可能变化。'),
    );
    const cfAct = el(
      'button',
      'hub-big-btn',
      isCfBridge ? '正在使用此线路' : (busyKey === 'cf-go' ? '正在连接…' : '连接免注册线路'),
    );
    cfAct.type = 'button';
    cfAct.disabled = Boolean(busyKey) || isCfBridge || Boolean(opts.isCloudBlocked?.());
    onClick(cfAct, () => {
      if (guardCloudConnect()) return;
      void runBusy('cf-go', async () => {
        const r = await ipc.hubServiceAction('muse-mcp', 'start_cloudflare');
        opts.showToast(r.message);
        await opts.onRefreshMainState();
      });
    });
    cfCard.append(cfAct);

    dualGrid.append(tsCard, cfCard);
    root.append(dualGrid);

    const curTunnel = opts.getAppState?.()?.tunnel_state;
    if (curTunnel && (curTunnel.phase === 'Starting' || curTunnel.phase === 'Probing' || curTunnel.phase === 'DegradedReconnecting' || curTunnel.phase === 'Error')) {
      const stCard = el('section', HC);
      const stHead = el('div', HCH);
      const isErr = curTunnel.phase === 'Error';
      const isRec = curTunnel.phase === 'DegradedReconnecting';
      const stTitle = isErr
        ? '当前线路连接失败'
        : isRec
          ? `连接中断，正在自动重连（第 ${curTunnel.attempt} 次）`
          : curTunnel.phase === 'Probing'
            ? '通道已打通，正在测速验证…'
            : '正在建立外网连接…';
      stHead.append(
        el('span', HCT, stTitle),
        el('span', `hub-badge ${isErr ? 'is-err' : 'is-warn'}`, isErr ? '失败' : '连接中'),
      );
      stCard.append(stHead);
      if (curTunnel.phase === 'Error') {
        const raw = curTunnel.suggestion ? `${curTunnel.message}（${curTunnel.suggestion}）` : curTunnel.message;
        appendTechError(stCard, raw);
      } else if (curTunnel.phase === 'DegradedReconnecting') {
        appendTechError(stCard, curTunnel.reason);
      } else {
        stCard.append(el('p', HH, '请稍等几秒，连通后下面会自动出现可一键复制的连接地址。'));
      }
      root.append(stCard);
    }

    if (mcpUrl) {
      const readyCard = el('section', HC);
      const head = el('div', HCH);
      head.append(
        el(
          'span',
          'hub-card-title',
          isTsBridge
            ? 'Muse 连接地址已就绪（Tailscale 稳连）'
            : isCfBridge
              ? 'Muse 连接地址已就绪（免注册线路）'
              : 'Muse 连接地址已就绪',
        ),
        el('span', 'hub-badge is-ok', '已连接'),
      );
      readyCard.append(head, el('div', 'hub-url-box', mcpUrl.replace(/\/mcp\/.+$/, '/mcp/••••••')));

      const bCopy = mkBtn('hub-big-btn', '一键复制连接地址给 Muse');
      onClick(bCopy, () =>
        void ipc.copyTextClipboard(mcpUrl).then((ok) => {
          if (ok) recent401Alert = false;
          opts.showToast(ok ? '已复制完整地址，请粘贴到 Muse 的连接设置中' : '复制失败，请重试');
        }).catch((e) => opts.showToast(formatIpcError(e))),
      );

      const subRow = el('div', HR);
      const bTest = mkBtn(CB, busyKey === 'probe' ? '测速中…' : '测一下通不通');
      onClick(bTest, () =>
        void runBusy('probe', async () => {
          const targetUrl = latestSnap?.active_mcp_endpoint || mcpUrl;
          const r = await ipc.hubProbeUrl(targetUrl);
          probeText = r.diagnosis;
          opts.showToast(formatIpcError(r.diagnosis));
        }),
      );
      const bQr = mkBtn(CB, '弹二维码手机扫');
      onClick(bQr, () =>
        void showDirectQr('Muse 云电脑连接', mcpUrl, isCloudEndpointPublic(mcpUrl, snap)),
      );
      subRow.append(bTest, bQr);

      readyCard.append(bCopy, subRow);
      if (probeText) appendTechError(readyCard, probeText);
      root.append(readyCard);
    }

    if (activeQrRes && view === 'cloud') {
      renderInlineQrBanner(root);
    }

    const otherDet = el('details', 'hub-more');
    otherDet.append(el('summary', 'hub-more-sum', '我用的是别的云电脑'));
    const otherLead = el(
      'p',
      'hub-hint',
      '不管是 Cursor、Claude Code、Cherry Studio 还是其他支持远程工具的云电脑，只要把连接地址粘到对方的工具配置里即可：',
    );
    otherDet.append(otherLead);
    if (mcpUrl) {
      const tplRow = el('div', HR);
      const tplItems: ReadonlyArray<readonly [string, () => string, string]> = [
        ['复制 Cursor 通用配置', () => buildMcpClientTemplate('cursor', mcpUrl), '已复制 Cursor 通用配置'],
        ['复制 Claude Code 命令', () => buildMcpClientTemplate('claude', mcpUrl), '已复制 Claude Code 配置命令'],
        ['复制 Cherry Studio 配置', () => buildMcpClientTemplate('cherry', mcpUrl), '已复制 Cherry Studio 配置'],
        ['复制测试是否连上指令', () => '请调用 workspace_info 确认你已连上我选好的文件夹', '已复制验证指令，直接发给云电脑 AI 即可'],
      ];
      for (const [label, gen, okMsg] of tplItems) {
        const bt = mkBtn(MB, label);
        onClick(bt, () => void ipc.copyTextClipboard(gen()).then((ok) => opts.showToast(ok ? okMsg : '复制失败')));
        tplRow.append(bt);
      }
      otherDet.append(tplRow);
    } else {
      otherDet.append(el('p', HH, '先在上面选一条线路点「开始连接」，连上后这里会自动出现可复制的通用配置。'));
    }
    root.append(otherDet);

    const det = el('details', 'hub-more');
    det.append(el('summary', 'hub-more-sum', '连不上或需要改设置？点此展开'));
    const mBody = el('div', HR);
    const bDns = mkBtn(MB, '去网页开固定域名');
    onClick(bDns, () => void ipc.hubHelperAction('tailscale_admin_dns').then((r) => opts.showToast(r.message)));
    const bAcl = mkBtn(MB, '去网页开公网权限');
    onClick(bAcl, () => void ipc.hubHelperAction('tailscale_admin_acls').then((r) => opts.showToast(r.message)));
    const bCf = mkBtn(MB, snap.cloudflared_installed ? '免注册备用组件已装' : '下载免注册备用组件', snap.cloudflared_installed);
    onClick(bCf, () =>
      void runBusy('cf-dl', async () => {
        const r = await ipc.hubHelperAction('cloudflared_download');
        opts.showToast(r.message);
      }),
    );
    const bStop = mkBtn(MB, '停止当前连接');
    onClick(bStop, () =>
      void runBusy('mcp-off', async () => {
        const r = await ipc.hubServiceAction('muse-mcp', 'unexpose');
        opts.showToast(r.message);
        await opts.onRefreshMainState();
      }),
    );
    mBody.append(bDns, bAcl, bCf, bStop);
    det.append(mBody);
    root.append(det);
  };

  const renderWechatView = (snap: HubSnapshot, root: HTMLElement) => {
    const appState = opts.getAppState?.() ?? null;
    const report = evaluateWechatAwayReadiness(appState, snap, awayEnv);

    root.append(
      el(
        'p',
        'hub-lead',
        '走「微信 → Muse → 智枢 → 家里电脑」单链路，只用腾讯官方 iLink 通道，不另建第二个微信机器人。',
      ),
    );

    // Card 1: 3-step guide + 1-click prompt copy
    const guideCard = el('section', 'hub-card hub-hero-card');
    const gHead = el('div', HCH);
    const gTitle = el('span', HTR);
    gTitle.append(iconBox('wechat', 15), el('span', HCT, '3 步把 Muse 接进微信'));
    gHead.append(gTitle, el('span', 'hub-badge is-ok', '腾讯官方通道'));

    const steps = el('div', 'hub-readiness-list');
    for (const [idx, txt] of [
      ['1', '不挂个人微信号、无封号风险，Muse 会申请一个独立的官方微信机器人。'],
      ['2', '点击下方按钮复制部署话术发给 Muse，按它的提示在电脑或手机扫一下码。'],
      ['3', '扫码成功后 10 分钟内，在微信里给新机器人发第一条消息即可完成绑定。'],
    ] as const) {
      const row = el('div', 'hub-soft-note');
      row.append(el('span', 'hub-badge', idx), el('span', undefined, txt));
      steps.append(row);
    }

    const promptBox = el('div', 'hub-url-box', WECHAT_MUSE_BRIDGE_PROMPT);
    promptBox.title = WECHAT_MUSE_BRIDGE_PROMPT;
    const bCopyPrompt = mkBtn('hub-big-btn', '一键复制发给 Muse');
    onClick(bCopyPrompt, () => {
      void ipc.copyTextClipboard(WECHAT_MUSE_BRIDGE_PROMPT).then((ok) => {
        opts.showToast(ok ? '已复制微信接入指令，直接发给 Muse 即可' : '复制失败');
      });
    });

    guideCard.append(gHead, steps, promptBox, bCopyPrompt);
    root.append(guideCard);

    // Card 2: 6-item away-from-home readiness checklist
    const checkCard = el('section', HC);
    const cHead = el('div', HCH);
    const cTitle = el('span', HTR);
    cTitle.append(iconBox('shield', 15), el('span', HCT, '出门用微信指挥电脑防卡住自检'));
    cHead.append(
      cTitle,
      el(
        'span',
        `hub-badge ${report.allPassed ? 'is-ok' : 'is-warn'}`,
        report.allPassed ? `已全部就绪 (${report.readyCount}/${report.totalCount})` : `待处理 (${report.readyCount}/${report.totalCount})`,
      ),
    );
    checkCard.append(cHead);

    const list = el('div', 'hub-readiness-list');
    for (const item of report.items) {
      const row = el('div', `hub-readiness-item is-${item.status}`);
      const icoName: IconName = item.status === 'ok' ? 'check' : item.status === 'warn' ? 'warning' : 'info';
      const icoCls = `hub-inline-ico ${item.status === 'ok' ? 'is-ok' : item.status === 'warn' ? 'is-warn' : ''}`;
      row.append(iconBox(icoName, 14, icoCls));
      const bodyCol = el('div', 'hub-readiness-body');
      bodyCol.append(el('div', 'hub-readiness-title', item.title), el('div', 'hub-readiness-desc', item.detail));

      if (item.actionId && item.actionLabel) {
        const actBtn = mkBtn(MB, item.actionLabel);
        actBtn.style.alignSelf = 'flex-start';
        onClick(actBtn, () => {
          if (item.actionId === 'go_cloud') {
            view = 'cloud';
            syncHeader();
            renderBody();
            return;
          }
          if (item.actionId === 'copy_powercfg') {
            void ipc.copyTextClipboard(POWERCFG_NO_AC_SLEEP_CMD).then((ok) => {
              opts.showToast(ok ? '已复制关闭插电睡眠命令，请以管理员身份在终端运行，或在系统电源设置改成「从不」' : '复制失败');
            });
            return;
          }
          void runBusy(`wx-${item.actionId}`, async () => {
            if (item.actionId === 'enable_write') {
              await ipc.toggleWorkspaceReadonly(false);
              opts.showToast('已设为「允许 AI 改文件」');
            } else if (item.actionId === 'trust_ws') {
              await ipc.setWorkspaceTrust(true);
              opts.showToast('已开启「始终允许此文件夹」');
            } else if (item.actionId === 'enable_reconnect') {
              await ipc.setAutoReconnectTunnel(true);
              await ipc.saveSettings({ auto_connect: true });
              opts.showToast('已开启开机自动重连与断线自动重连');
            } else if (item.actionId === 'release_kill') {
              await ipc.releaseKillSwitch();
              opts.showToast('已恢复云端连接');
            }
            await opts.onRefreshMainState();
          });
        });
        bodyCol.append(actBtn);
      }

      row.append(bodyCol);
      list.append(row);
    }
    checkCard.append(list);
    root.append(checkCard);
  };

  const renderGeminiView = (snap: HubSnapshot, root: HTMLElement) => {
    const gem = geminiStatus ?? snap.gemini_bridge;
    const hasToken = Boolean(gem?.has_token);
    const activeUrl = issuedGeminiUrl || gem?.gemini_mcp_url || null;

    root.append(
      el(
        'p',
        'hub-lead',
        '免装 Python、不打入主包：支持在 Gemini 网页版右上角浮出原生灵动岛与页内审批卡片，也支持 Gemini 官方桌面端直接调用本机文件夹。',
      ),
    );

    // Card 1: Independent revocable Gemini path token (NEVER touches existing 192-bit mcp_token)
    const tokCard = el('section', 'hub-card hub-hero-card');
    const tHead = el('div', HCH);
    const tTitle = el('span', HTR);
    tTitle.append(iconBox('gemini', 15), el('span', HCT, '1. Gemini 专属私密连接网址'));
    tHead.append(tTitle, el('span', `hub-badge ${hasToken ? 'is-ok' : ''}`, hasToken ? '已启用' : '未签发'));
    tokCard.append(
      tHead,
      el(
        'p',
        'hub-hint',
        '为 Gemini 单独签发一条可随时停用的私密入口，绝不会改动或轮换你原本连着 Muse / Cursor / Cherry 的旧连接密码。',
      ),
    );

    if (hasToken) {
      if (activeUrl) {
        tokCard.append(el('div', 'hub-url-box', activeUrl));
      } else if (gem?.token_masked) {
        tokCard.append(el('div', 'hub-soft-note', `当前私密钥匙：${gem.token_masked}（如需再次查看完整网址，请先开启公网连接或点下方重新签发）`));
      }
      const btnRow = el('div', HR);
      if (activeUrl) {
        const bCopy = mkBtn(CA, '复制 Gemini 专属网址');
        onClick(bCopy, () => {
          void ipc.copyTextClipboard(activeUrl).then((ok) => opts.showToast(ok ? '已复制 Gemini 专属网址' : '复制失败'));
        });
        btnRow.append(bCopy);
      }
      const bReissue = mkBtn(MB, busyKey === 'gem-issue' ? '签发中…' : '重发专属钥匙');
      onClick(bReissue, async () => {
        if (!(await askConfirm('重新签发仅会使旧的 Gemini 专属链接失效，不会影响 Muse / Cursor 的主连接地址。确定继续？', '确认重发'))) {
          return;
        }
        await runBusy('gem-issue', async () => {
          const res = await ipc.issueGeminiPathToken();
          issuedGeminiUrl = res.gemini_mcp_url;
          opts.showToast('已签发新的 Gemini 专属网址（主连接密码保持不变）');
        });
      });
      const bRevoke = mkBtn('micro-btn hub-card-danger-sub', '停用专属入口');
      onClick(bRevoke, async () => {
        if (!(await askConfirm('停用后仅 Gemini 无法再用该网址，Muse 等其他工具不受影响。确定停用？', '确认停用'))) {
          return;
        }
        await runBusy('gem-revoke', async () => {
          await ipc.revokeGeminiPathToken();
          issuedGeminiUrl = null;
          opts.showToast('已停用 Gemini 专属入口');
        });
      });
      btnRow.append(bReissue, bRevoke);
      tokCard.append(btnRow);
    } else {
      const bIssue = mkBtn('hub-big-btn', busyKey === 'gem-issue' ? '正在签发…' : '生成 Gemini 专属网址');
      onClick(bIssue, () => {
        void runBusy('gem-issue', async () => {
          const res = await ipc.issueGeminiPathToken();
          issuedGeminiUrl = res.gemini_mcp_url;
          if (res.gemini_mcp_url) {
            await ipc.copyTextClipboard(res.gemini_mcp_url).catch(() => false);
            opts.showToast('已生成并复制 Gemini 专属网址');
          } else {
            opts.showToast('已生成 Gemini 专属钥匙，开启公网连接后即可复制公网网址');
          }
        });
      });
      tokCard.append(bIssue);
    }
    root.append(tokCard);

    // Card 2: Companion browser extension & Native Host one-click registration
    const extCard = el('section', HC);
    const eHead = el('div', HCH);
    const eTitle = el('span', HTR);
    eTitle.append(iconBox('link', 15), el('span', HCT, '2. 网页伴侣扩展与本机通信注册'));
    const hostReady = Boolean(gem?.native_host_registered_chromium || gem?.native_host_registered_firefox);
    eHead.append(eTitle, el('span', `hub-badge ${hostReady ? 'is-ok' : ''}`, hostReady ? '已注册本机通信' : '待注册'));

    const statusGrid = el('div', 'hub-status-grid');
    const addCell = (lbl: string, val: string, ok: boolean) => {
      const cell = el('div', 'hub-status-cell');
      cell.append(el('span', undefined, lbl), el('span', `hub-badge ${ok ? 'is-ok' : ''}`, val));
      statusGrid.append(cell);
    };
    addCell(
      'Chrome / Edge',
      gem?.native_host_registered_chromium ? `已注册 (${gem.registered_chromium_ids.length})` : '未注册',
      Boolean(gem?.native_host_registered_chromium),
    );
    addCell(
      'Firefox',
      gem?.native_host_registered_firefox ? `已注册 (${gem.registered_firefox_ids.length})` : '未注册',
      Boolean(gem?.native_host_registered_firefox),
    );

    const extSteps = el('div', 'hub-readiness-list');
    extSteps.append(
      el(
        'p',
        'hub-hint',
        '第 1 步：打开浏览器扩展管理页开启「开发者模式」→ 加载「智枢-Gemini网页伴侣扩展」文件夹（轻量精简版用户可从开箱版或发布页单独下载扩展包）。',
      ),
    );

    const openRow = el('div', HR);
    const bOpenDir = mkBtn(CB, '打开扩展文件夹');
    onClick(bOpenDir, () => {
      void ipc.openGeminiExtensionFolder().then(
        () => opts.showToast('已打开 Gemini 伴侣扩展目录'),
        (e) => opts.showToast(formatIpcError(e)),
      );
    });
    openRow.append(bOpenDir);
    if (gem?.extension_dir) {
      openRow.append(el('span', 'hub-tip', '已在本机检测到扩展目录'));
    }

    const regRow = el('div', HR);
    const selBrowser = el('select', HMI);
    selBrowser.style.maxWidth = '130px';
    const optCr = el('option', undefined, 'Chrome / Edge');
    optCr.value = 'chromium';
    const optFf = el('option', undefined, 'Firefox');
    optFf.value = 'firefox';
    selBrowser.append(optCr, optFf);
    selBrowser.value = selectedGemBrowser;

    const idInput = el('input', HMI);
    idInput.type = 'text';
    const syncIdPlaceholder = () => {
      idInput.placeholder =
        selBrowser.value === 'firefox'
          ? '留空用默认 ID 或填 name@domain'
          : '粘贴 32 位扩展 ID（如 abcdef…）';
    };
    syncIdPlaceholder();
    selBrowser.addEventListener('change', () => {
      selectedGemBrowser = selBrowser.value === 'firefox' ? 'firefox' : 'chromium';
      syncIdPlaceholder();
    });

    const bReg = mkBtn(CA, busyKey === 'gem-reg' ? '注册中…' : '一键注册本机通信');
    onClick(bReg, () => {
      const br: 'chromium' | 'firefox' = selBrowser.value === 'firefox' ? 'firefox' : 'chromium';
      const idVal = idInput.value.trim();
      if (br === 'chromium' && !idVal) {
        opts.showToast('请先从浏览器扩展页面复制 32 位扩展 ID 填进来');
        idInput.focus();
        return;
      }
      void runBusy('gem-reg', async () => {
        const res = await ipc.registerGeminiExtensionHost(br, idVal);
        opts.showToast(res.message);
      });
    });

    regRow.append(selBrowser, idInput, bReg);
    extCard.append(eHead, statusGrid, extSteps, openRow, regRow);

    if ((gem?.registered_chromium_ids?.length ?? 0) > 0 || (gem?.registered_firefox_ids?.length ?? 0) > 0) {
      const ids = [...(gem?.registered_chromium_ids ?? []), ...(gem?.registered_firefox_ids ?? [])];
      extCard.append(el('div', 'hub-tip', `已绑定扩展 ID：${ids.join('、')}`));
    }
    root.append(extCard);
  };

  const renderPhoneView = (snap: HubSnapshot, root: HTMLElement) => {
    const pinky = pinkyStatus ?? snap.pinky ?? {
      installed: false,
      exe_path: null,
      running_http: false,
      http_port: 7465,
      has_token: false,
      bridge_enabled: false,
      remote_mcp_url: null,
    };

    // Main Card: Pinky (iPhone + Android pro control)
    const pinkyCard = el('section', 'hub-card hub-hero-card');
    const pHead = el('div', HCH);
    const pTitle = el('span', HTR);
    pTitle.append(iconBox('pinky', 15), el('span', HCT, 'Pinky 专业控手机（支持苹果 iPhone + 安卓）'));
    pHead.append(
      pTitle,
      el(
        'span',
        `hub-badge ${pinky.bridge_enabled && pinky.running_http ? 'is-ok' : pinky.installed ? 'is-warn' : ''}`,
        pinky.bridge_enabled && pinky.running_http ? '安全转发中' : pinky.installed ? '已安装' : '按需下载',
      ),
    );

    const pGrid = el('div', 'hub-status-grid');
    const addCell = (lbl: string, val: string, ok: boolean) => {
      const cell = el('div', 'hub-status-cell');
      cell.append(el('span', undefined, lbl), el('span', `hub-badge ${ok ? 'is-ok' : ''}`, val));
      pGrid.append(cell);
    };
    addCell('本机安装', pinky.installed ? '已检测到' : '未安装', pinky.installed);
    addCell('服务运行', pinky.running_http ? `端口 ${pinky.http_port} 就绪` : '未启动', pinky.running_http);
    addCell('配对密钥', pinky.has_token ? '已加密保存' : '未保存', pinky.has_token);
    addCell('云端转发', pinky.bridge_enabled ? '已开启' : '已关闭', pinky.bridge_enabled);

    pinkyCard.append(
      pHead,
      el(
        'p',
        'hub-hint',
        '由开源项目 Pinky 负责真实手机画面与触控（不把 20MB 程序塞进智枢安装包），智枢自动加锁转发给云端 AI；「断开」或当前文件夹「只让 AI 看」时会自动拦下手机写入。',
      ),
      pGrid,
    );

    const pActs = el('div', HR);
    if (!pinky.installed) {
      const bDlPinky = mkBtn('hub-big-btn', '去官方 Releases 下载安装 Pinky');
      onClick(bDlPinky, () => {
        void ipc.openExternalUrl('https://github.com/DIYgod/pinky/releases').catch((e) => opts.showToast(formatIpcError(e)));
      });
      const bRecheck = mkBtn(MB, '装好了，重新检测');
      onClick(bRecheck, () => void refresh(false, true).then(() => opts.showToast('已重新检查 Pinky 状态')));
      pActs.append(bDlPinky, bRecheck);
    } else if (!pinky.running_http) {
      const bLaunch = mkBtn('hub-big-btn', busyKey === 'pinky-launch' ? '正在启动 Pinky…' : '一键启动 Pinky');
      onClick(bLaunch, () => {
        void runBusy('pinky-launch', async () => {
          const r = await ipc.launchPinkyApp();
          opts.showToast(r.message);
        });
      });
      pActs.append(bLaunch);
    }
    pinkyCard.append(pActs);

    // Token save row (manual paste or CLI fetched)
    const tokRow = el('div', HR);
    const tokIn = el('input', HMI);
    tokIn.type = 'password';
    tokIn.placeholder = pinky.has_token ? '已存密钥（更换时粘贴新密钥）' : '粘贴 Pinky 手机配对密钥';
    const bSaveTok = mkBtn(CB, busyKey === 'pinky-tok' ? '保存中…' : '加密保存密钥');
    onClick(bSaveTok, () => {
      const raw = tokIn.value.trim();
      if (!raw) {
        opts.showToast('请先粘贴 Pinky 手机配对密钥');
        tokIn.focus();
        return;
      }
      void runBusy('pinky-tok', async () => {
        pinkyStatus = await ipc.savePinkyAgentToken(raw);
        tokIn.value = '';
        opts.showToast('Pinky 密钥已加密存入本机保险库');
      });
    });

    const bToggleBridge = el(
      'button',
      `ctrl-btn ${pinky.bridge_enabled ? '' : 'ctrl-accent'}`,
      pinky.bridge_enabled ? '关闭 Pinky 云端转发' : '开启 Pinky 云端转发',
    );
    bToggleBridge.type = 'button';
    onClick(bToggleBridge, () => {
      void runBusy('pinky-bridge', async () => {
        pinkyStatus = await ipc.setPinkyBridgeEnabled(!pinky.bridge_enabled);
        opts.showToast(pinkyStatus.bridge_enabled ? '已开启 Pinky 安全云端转发' : '已关闭 Pinky 云端转发');
        await opts.onRefreshMainState();
      });
    });

    tokRow.append(tokIn, bSaveTok, bToggleBridge);
    pinkyCard.append(tokRow);

    if (pinky.remote_mcp_url) {
      pinkyCard.append(el('div', 'hub-url-box', pinky.remote_mcp_url));
      const urlActs = el('div', HR);
      const bCopyPinky = mkBtn(CA, '复制 Pinky 专属接入地址');
      onClick(bCopyPinky, () => {
        void ipc.copyTextClipboard(pinky.remote_mcp_url!).then((ok) => opts.showToast(ok ? '已复制 Pinky 专属接入地址' : '复制失败'));
      });
      const bQrPinky = mkBtn(CB, '弹二维码手机扫');
      onClick(bQrPinky, () =>
        void showDirectQr(
          'Pinky 控手机连接',
          pinky.remote_mcp_url!,
          isCloudEndpointPublic(pinky.remote_mcp_url!, snap),
        ),
      );
      urlActs.append(bCopyPinky, bQrPinky);
      pinkyCard.append(urlActs);
    } else if (pinky.bridge_enabled) {
      pinkyCard.append(
        el('p', 'hub-tip', '提示：开启公网连接并保存 Pinky 密钥后，这里会自动生成受智枢安全口令保护的 Pinky 专属接入地址。'),
      );
    }

    root.append(pinkyCard);
    if (activeQrRes && view === 'phone') {
      renderInlineQrBanner(root);
    }

    // Bottom Collapsed Fallback: Legacy minimal ADB Android direct connection
    const ph = snap.phone;
    const readyList = ph.devices.filter((d) => d.state === 'device');
    const unauthList = ph.devices.filter((d) => d.state === 'unauthorized');

    const adbDet = el('details', 'hub-more');
    adbDet.open = adbDetailsOpen
      || readyList.length > 0
      || unauthList.length > 0
      || busyKey.startsWith('adb-')
      || busyKey === 'usb-wifi';
    adbDet.addEventListener('toggle', () => {
      adbDetailsOpen = adbDet.open;
    });
    adbDet.append(el('summary', 'hub-more-sum', '极简安卓直连（免装 Pinky，备用）'));

    const hero = el('section', HC);
    if (readyList.length > 0) {
      const hTitle = el('div', 'hub-hero-title');
      hTitle.append(iconBox('check', 14, 'hub-inline-ico is-ok'), el('span', undefined, ` 已连上 ${readyList.length} 台安卓手机`));
      hero.append(
        hTitle,
        el('p', HH, '手机已经就绪，只要云电脑连上了这台电脑，它就能直接操作这台安卓手机。'),
      );
      const list = el('div', 'hub-dev-list');
      for (const d of readyList) {
        const chip = el('div', 'hub-dev-chip is-ok');
        chip.append(iconBox('phone', 13, 'hub-inline-ico is-ok'), el('span', undefined, ` ${d.model}（在线就绪${d.serial.includes(':') ? ' · 无线' : ' · 有线'}）`));
        list.append(chip);
      }
      hero.append(list);
      if (readyList.some((d) => !d.serial.includes(':'))) {
        const bWifi = mkBtn(CA, busyKey === 'usb-wifi' ? '正在切换无线模式…' : '一键转无线（拔线不断）');
        onClick(bWifi, () =>
          void runBusy('usb-wifi', async () => {
            const r = await ipc.hubAdbUsbToWireless();
            opts.showToast(r.message);
          }),
        );
        hero.append(bWifi);
      }
    } else if (!ph.adb_installed) {
      hero.append(
        el('div', 'hub-hero-title', '第 1 步：下载安卓备用连接组件（约 6 MB）'),
        el('p', HH, '如果只想临时用数据线连安卓而不装 Pinky，点下面自动下好组件：'),
      );
      const bDl = mkBtn('hub-big-btn', busyKey === 'adb-dl' ? '正在自动下载装好…' : '一键自动下载安卓组件');
      onClick(bDl, () =>
        void runBusy('adb-dl', async () => {
          const r = await ipc.hubHelperAction('adb_download');
          opts.showToast(r.message);
        }),
      );
      const bManual = mkBtn(MB, '下载失败？去官网手动下');
      onClick(bManual, () =>
        void ipc.openExternalUrl('https://developer.android.com/tools/releases/platform-tools').catch((e) => opts.showToast(formatIpcError(e))),
      );
      hero.append(bDl, bManual);
    } else if (unauthList.length > 0) {
      const hTitle = el('div', 'hub-hero-title');
      hTitle.append(iconBox('phone', 14), el('span', undefined, ' 请看手机屏幕，点一下「允许调试」'));
      hero.append(
        hTitle,
        el('p', HH, '电脑已经插上手机了，但手机弹出的「允许调试」还没确认。点完允许再点下面检查。'),
      );
      const bChk = mkBtn('hub-big-btn', busyKey === 'adb-chk' ? '正在检测手机…' : '我点好了，重新检测');
      onClick(bChk, () =>
        void runBusy('adb-chk', async () => {
          await refresh(true, false);
          opts.showToast('已重新检测手机');
        }, true),
      );
      hero.append(bChk);
    } else {
      hero.append(
        el('div', 'hub-hero-title', '方式一：用数据线把安卓手机插电脑上'),
        el('p', HH, '1. 手机打开「设置 → 关于手机」，对着「版本号」连点 7 次'),
        el('p', HH, '2. 返回打开「开发者选项 → 调试开关」'),
        el('p', HH, '3. 手机插上电脑，弹出窗口点「允许」，然后点下面检查'),
      );
      const bChk = mkBtn('hub-big-btn', busyKey === 'adb-chk' ? '正在检测手机…' : '插好了，检测我的手机');
      onClick(bChk, () =>
        void runBusy('adb-chk', async () => {
          await refresh(true, false);
          opts.showToast('已重新检测手机');
        }, true),
      );
      hero.append(bChk);
    }
    adbDet.append(hero);

    if (ph.adb_installed) {
      const wCard = el('section', HC);
      wCard.append(
        el('span', HCT, '方式二：同 Wi-Fi 无线调试连接'),
        el('p', HH, '填入手机「无线调试」中的地址和端口：'),
      );
      const row = el('div', HR);
      const addrIn = el('input', HMI);
      addrIn.type = 'text';
      addrIn.placeholder = 'IP:端口 (如 192.168.1.8:5555)';
      const pairIn = el('input', HMI);
      pairIn.type = 'text';
      pairIn.maxLength = 6;
      pairIn.placeholder = '配对码（选填 6 位）';
      const bConn = mkBtn(CA, busyKey === 'adb-w' ? '连接中…' : '无线连上');
      onClick(bConn, () => {
        const a = addrIn.value.trim();
        if (!a) {
          opts.showToast('请先填入手机“无线调试”里的 IP:端口');
          return;
        }
        const code = pairIn.value.trim() || null;
        void runBusy('adb-w', async () => {
          const r = await ipc.hubAdbConnect(a, code);
          opts.showToast(r.message);
        });
      });
      row.append(addrIn, pairIn, bConn);
      wCard.append(row);
      const bScr = mkBtn(MB, '在电脑看安卓画面（scrcpy）');
      onClick(bScr, () => void ipc.hubHelperAction('scrcpy_open_download').then((r) => opts.showToast(r.message)));
      wCard.append(bScr);
      adbDet.append(wCard);
    }

    root.append(adbDet);
  };

  const renderInlineQrBanner = (root: HTMLElement) => {
    if (!activeQrRes) return;
    const res = activeQrRes;
    const box = el('section', 'hub-card hub-qr-card');
    const head = el('div', HCH);
    head.style.width = '100%';
    const hTitle = el('span', HTR);
    hTitle.append(
      iconBox('qr', 14),
      el('span', HCT, res.ok ? `「${activeQrName}」手机扫码直连` : `「${activeQrName}」就差一步`),
    );
    head.append(
      hTitle,
      (() => {
        const c = mkBtn(MB, '收起');
        onClick(c, () => {
          activeQrRes = null;
          activeGatePin = null;
          activeGateSvcId = null;
          renderBody();
        });
        return c;
      })(),
    );
    box.append(head);

    if (res.ok && res.qr_svg && res.url) {
      const stage = el('div', 'hub-qr-stage');
      stage.innerHTML = res.qr_svg;
      const badge = el('span', `hub-badge hub-title-row ${res.is_public ? 'is-warn' : 'is-ok'}`);
      badge.append(
        iconBox(res.is_public ? 'globe' : 'lock', 12),
        el(
          'span',
          undefined,
          activeGatePin
            ? '仅同 Wi-Fi 手机可扫 + 已自动加锁（免 Tailscale）'
            : res.is_public
              ? '公网可扫（切勿发给陌生人）'
              : '仅你自己的 Tailscale 手机可扫（安全）',
        ),
      );
      box.append(stage, badge, el('div', 'hub-url-box', res.url));
      if (activeGatePin) {
        const pinRow = el('div', HR);
        pinRow.append(el('span', 'hub-pin-badge', `访问口令：${activeGatePin}`));
        const bCopyPin = mkBtn(MB, '复制口令');
        onClick(bCopyPin, () =>
          void ipc.copyTextClipboard(activeGatePin!).then((ok) => opts.showToast(ok ? '已复制 6 位访问口令' : '复制失败')),
        );
        pinRow.append(bCopyPin);
        if (activeGateSvcId) {
          const sid = activeGateSvcId;
          const gateSvc = latestSnap?.services.find((s) => s.profile.id === sid);
          if (gateSvc && gateSvc.profile.kind === 'local_http' && !gateSvc.local_online && gateSvc.profile.port > 0) {
            box.append(
              el(
                'p',
                'hub-hint',
                `提示：本机端口 ${gateSvc.profile.port} 尚未启动，手机扫码访问前请先在本机启动「${gateSvc.profile.name}」。`,
              ),
            );
          }
          const bStopGate = mkBtn(MB, '停用安全入口');
          onClick(bStopGate, () =>
            void runBusy(`stop-gate-${sid}`, async () => {
              await ipc.hubStopLanGate(sid);
              activeQrRes = null;
              activeGatePin = null;
              activeGateSvcId = null;
              opts.showToast('已关闭手机扫码访问入口');
            }),
          );
          pinRow.append(bStopGate);
        }
        box.append(pinRow);
      }
      const acts = el('div', HR);
      const bCopy = mkBtn(CA, '复制网址');
      onClick(bCopy, () =>
        void ipc.copyTextClipboard(res.url!).then((ok) => opts.showToast(ok ? '已复制网址' : '复制失败')),
      );
      const bOpen = mkBtn(CB, '本机打开');
      onClick(bOpen, () =>
        void ipc.openExternalUrl(res.local_url || res.url!).catch((e) => opts.showToast(formatIpcError(e))),
      );
      acts.append(bCopy, bOpen);
      box.append(acts);
    } else {
      box.append(el('p', HH, res.message));
      const acts = el('div', HR);
      if (res.step === 'need_tailscale_install') {
        const b = mkBtn(CA, '一键安装 Tailscale');
        onClick(b, () =>
          void runBusy('ts-win', async () => {
            const r = await ipc.hubHelperAction('tailscale_winget');
            opts.showToast(r.message);
          }),
        );
        acts.append(b);
      } else if (res.step === 'need_tailscale_login') {
        const b = mkBtn(CA, '一键打开 Tailscale 登录');
        onClick(b, () =>
          void runBusy('ts-gui', async () => {
            const r = await ipc.hubHelperAction('tailscale_launch_gui');
            opts.showToast(r.message);
          }),
        );
        acts.append(b);
      }
      if (res.local_url) {
        const bLoc = mkBtn(CB, '先在本机浏览器打开');
        onClick(bLoc, () =>
          void ipc.openExternalUrl(res.local_url!).catch((e) => opts.showToast(formatIpcError(e))),
        );
        acts.append(bLoc);
      }
      box.append(acts);
    }
    root.append(box);
  };

  const renderAppsView = (snap: HubSnapshot, root: HTMLElement) => {
    root.append(
      el('p', 'hub-lead', '统一查看 hark、pak、cmdc、C1、Magpie 等本机端口红绿灯，支持一键启停或转发给手机访问。'),
    );

    if (activeQrRes) renderInlineQrBanner(root);

    const rc = opts.getRemoteConfig?.() ?? null;
    const list = snap.services.filter((s) => s.profile.kind !== 'builtin_mcp');
    const gates = snap.active_gates ?? [];
    if (list.length === 0) {
      root.append(el('div', 'hub-soft-note', '你已清空常用工具列表，随时可在下方自己添加电脑里的软件。'));
    }
    for (const svc of list) {
      const prof = svc.profile;
      const dlInfo = resolveToolDownloadInfo(prof, rc);
      const gate = gates.find((g) => g.service_id === prof.id);
      const card = el('section', HC);
      const head = el('div', HCH);
      const badgeCls = gate || svc.tailscale_exposed ? 'is-exposed' : svc.local_online ? 'is-ok' : '';
      const badgeTxt = gate
        ? `同Wi-Fi连接密码: ${gate.pin}`
        : svc.tailscale_exposed
          ? '手机可扫码'
          : svc.local_online
            ? (prof.kind === 'cli_tool' ? '已装好' : '本机运行中')
            : '未启动';
      head.append(el('span', HCT, prof.name), el('span', `hub-badge ${badgeCls}`, badgeTxt));
      card.append(head);
      if (dlInfo.desc) card.append(el('p', HH, dlInfo.desc));

      const row = el('div', HR);
      if (prof.kind === 'cli_tool') {
        const bCheck = mkBtn(CA, busyKey === 'cmdc-st' ? '查询中…' : '看看还剩几个可用账号');
        onClick(bCheck, () =>
          void runBusy('cmdc-st', async () => {
            const r = await ipc.hubServiceAction(prof.id, 'cmdc_status');
            cmdcOut = r.detail || r.message;
            opts.showToast(formatIpcError(r.message));
          }, true),
        );
        const bFix = mkBtn(CB, '卡住了？一键恢复');
        onClick(bFix, () =>
          void runBusy('cmdc-rs', async () => {
            const r = await ipc.hubServiceAction(prof.id, 'cmdc_reset');
            cmdcOut = r.detail || r.message;
            opts.showToast(formatIpcError(r.message));
          }, true),
        );
        const bTerm = mkBtn(MB, '开命令窗');
        onClick(bTerm, () =>
          void runBusy('cmdc-tm', async () => {
            const r = await ipc.hubServiceAction(prof.id, 'cmdc_terminal');
            opts.showToast(formatIpcError(r.message));
          }, true),
        );
        row.append(bCheck, bFix, bTerm);
      } else {
        if (svc.local_online && svc.local_url) {
          const bOpen = mkBtn(CA, '打开管理面板');
          onClick(bOpen, () =>
            void ipc.openExternalUrl(svc.local_url!).catch((e) => opts.showToast(formatIpcError(e))),
          );
          row.append(bOpen);
        } else {
          const bStart = mkBtn(CA, busyKey === `start-${prof.id}` ? '启动中…' : '启动并打开');
          onClick(bStart, () =>
            void runBusy(`start-${prof.id}`, async () => {
              const r = await ipc.hubServiceAction(prof.id, 'start_local');
              opts.showToast(r.message);
              const openUrl = r.url || (prof.port > 0 ? `http://127.0.0.1:${prof.port}` : null);
              if (r.ok && openUrl) {
                void ipc.openExternalUrl(openUrl).catch(() => {});
              }
            }),
          );
          row.append(bStart);
        }

        const bOne = mkBtn(
          CB,
          busyKey === `one-${prof.id}`
            ? '正在自动打开并出码…'
            : svc.tailscale_exposed
              ? '看手机二维码'
              : '一键出手机扫码',
        );
        onClick(bOne, () => {
          if (svc.tailscale_exposed && svc.tailscale_url) {
            void showDirectQr(prof.name, svc.tailscale_url, svc.tailscale_mode === 'funnel', svc.local_url);
          } else {
            void triggerOneClickService(prof.id, prof.name, false);
          }
        });
        row.append(bOne);

        const bLan = mkBtn(CB, busyKey === `lan-${prof.id}` ? '开启中…' : '同Wi-Fi直连');
        onClick(bLan, () =>
          void runBusy(`lan-${prof.id}`, async () => {
            const qr = await ipc.hubStartLanGate(prof.id);
            activeQrName = prof.name;
            activeGatePin = qr.info.pin;
            activeGateSvcId = prof.id;
            activeQrRes = {
              ok: true,
              step: 'ready',
              message: `已开启「${prof.name}」同 Wi-Fi 连接密码保护`,
              url: qr.primary_url,
              local_url: svc.local_url ?? null,
              qr_svg: qr.qr_svg,
              is_public: false,
            };
            opts.showToast(`同 Wi-Fi 安全码已生成（密码 ${qr.info.pin}）`);
            window.setTimeout(() => {
              body?.querySelector('.hub-qr-card')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
            }, 40);
          }),
        );
        row.append(bLan);

        if (gate) {
          const bStopGate = mkBtn(MB, '关闭同Wi-Fi密码');
          onClick(bStopGate, () =>
            void runBusy(`stop-gate-${prof.id}`, async () => {
              await ipc.hubStopLanGate(prof.id);
              if (activeGateSvcId === prof.id) {
                activeQrRes = null;
                activeGatePin = null;
                activeGateSvcId = null;
              }
              opts.showToast(`已停用「${prof.name}」同 Wi-Fi 扫码入口`);
            }),
          );
          row.append(bStopGate);
        }

        const bPick = mkBtn(MB, '选程序文件');
        if (svc.detected_path) bPick.title = `当前程序：${svc.detected_path}`;
        onClick(bPick, () =>
          void runBusy(`pick-${prof.id}`, async () => {
            const picked = await ipc.pickShortcutTarget('app');
            if (!picked?.path) return;
            const updated: HubServiceProfile[] = snap.services.map((s) =>
              s.profile.id === prof.id ? { ...s.profile, launch_path: picked.path } : s.profile,
            );
            await ipc.saveHubServices(updated);
            opts.showToast(`已记住「${prof.name}」的位置`);
          }),
        );
        row.append(bPick);

        if (svc.tailscale_exposed) {
          const bOff = mkBtn(MB, '关闭手机访问');
          onClick(bOff, () =>
            void runBusy(`off-${prof.id}`, async () => {
              const r = await ipc.hubServiceAction(prof.id, 'unexpose');
              activeQrRes = null;
              opts.showToast(r.message);
            }),
          );
          row.append(bOff);
        }
      }

      if (dlInfo.url) {
        const bDl = mkBtn(MB, '还没有？去下载');
        onClick(bDl, () => {
          void ipc.openExternalUrl(dlInfo.url!).catch((e) => opts.showToast(formatIpcError(e)));
        });
        row.append(bDl);
      }

      card.append(row);

      if (prof.id !== 'muse-mcp') {
        const secMore = el('details', 'hub-more');
        secMore.append(el('summary', 'hub-more-sum', '更多设置（改端口 / 移除）'));
        const mRow = el('div', HR);
        if (prof.kind !== 'cli_tool') {
          const bPort = mkBtn(MB, `修改端口 (${prof.port})`);
          onClick(bPort, async () => {
            const raw = await askTextInput({
              title: `修改「${prof.name}」端口号（1~65535）`,
              initialValue: String(prof.port),
              placeholder: '1~65535',
              okLabel: '保存端口',
            });
            if (raw === null) return;
            const pt = Number.parseInt(raw.trim(), 10);
            if (!Number.isFinite(pt) || pt < 1 || pt > 65535) {
              opts.showToast('请输入有效端口号（1~65535）');
              return;
            }
            void runBusy(`edit-${prof.id}`, async () => {
              const next = snap.services.map((s) =>
                s.profile.id === prof.id ? { ...s.profile, port: pt, tailscale_port: pt } : s.profile,
              );
              await ipc.saveHubServices(next);
              opts.showToast(`已更新「${prof.name}」端口为 ${pt}`);
            });
          });
          mRow.append(bPort);
        }
        const bDel = mkBtn('micro-btn hub-card-danger-sub', '从列表移除');
        onClick(bDel, async () => {
          if (!(await askConfirm(`确定要从列表中移除「${prof.name}」吗？（不会卸载你电脑里的软件）`, '确认移除'))) {
            return;
          }
          void runBusy(`del-${prof.id}`, async () => {
            const next = snap.services.map((s) => s.profile).filter((p) => p.id !== prof.id);
            await ipc.saveHubServices(next);
            opts.showToast(`已移除 ${prof.name}`);
          });
        });
        mRow.append(bDel);
        secMore.append(mRow);
        card.append(secMore);
      }

      if (prof.kind === 'cli_tool' && cmdcOut) {
        card.append(el('pre', 'hub-pre', cmdcOut));
      }
      root.append(card);
    }

    const addCard = el('section', HC);
    addCard.append(el('span', HCT, '+ 添一个我电脑里的其他软件'));
    const form = el('div', 'hub-add-grid');
    const nameIn = el('input', HMI);
    nameIn.type = 'text';
    nameIn.placeholder = '软件名（如 Ollama）';
    const portIn = el('input', HMI);
    portIn.type = 'number';
    portIn.placeholder = '端口（如 8000）';
    const bAdd = mkBtn(CA, '添加');
    onClick(bAdd, () => {
      const nm = nameIn.value.trim();
      const pt = Number.parseInt(portIn.value.trim(), 10);
      if (!nm || !Number.isFinite(pt) || pt < 1 || pt > 65535) {
        opts.showToast('请输入软件名和端口号（1~65535）');
        return;
      }
      void runBusy('add-svc', async () => {
        const next: HubServiceProfile[] = [
          ...snap.services.map((s) => s.profile),
          {
            id: `custom-${Date.now()}`,
            name: nm,
            kind: 'local_http',
            port: pt,
            launch_path: null,
            launch_args: [],
            exposure: 'serve',
            tailscale_port: pt,
            description: `本机端口 ${pt}`,
            guide_url: null,
            pinned_in_menu: false,
          },
        ];
        await ipc.saveHubServices(next);
        opts.showToast(`已添加「${nm}」`);
      });
    });
    form.append(nameIn, portIn, bAdd);
    addCard.append(form);
    const presets = mergeHubPresets(snap.presets);
    if (presets.length > 0) {
      const preRow = el('div', HR);
      for (const preset of presets) {
        const exists = snap.services.some((s) => s.profile.id === preset.id || s.profile.port === preset.port);
        const bp = mkBtn(MB, exists ? `已添 ${preset.name}` : `+ ${preset.name} (${preset.port})`, exists);
        bp.title = preset.description;
        onClick(bp, () =>
          void runBusy(`pre-${preset.id}`, async () => {
            const next = [...snap.services.map((s) => s.profile), preset];
            await ipc.saveHubServices(next);
            opts.showToast(`已快速添加「${preset.name}」`);
          }),
        );
        preRow.append(bp);
      }
      addCard.append(preRow);
    }
    root.append(addCard);
  };

  const renderBody = () => {
    if (!body) return;
    body.setAttribute('aria-busy', String(Boolean(busyKey)));
    body.replaceChildren();
    if (!latestSnap) {
      const preview = !isTauriRuntime();
      body.setAttribute('aria-busy', String(!preview && !snapshotFailed));
      const text = preview ? '当前是浏览器预览。请在桌面端打开连接向导，检查本机和手机状态。'
        : snapshotFailed ? '暂时读不到连接状态，请确认智枢正在运行后重试。'
        : '正在检查电脑和手机的连接状态…';
      const hint = el('p', HH, text);
      hint.setAttribute('role', 'status');
      body.append(hint);
      if (snapshotFailed && !preview) {
        const retry = mkBtn('hub-big-btn is-primary', '重新检查');
        onClick(retry, () => void refresh(false, true));
        body.append(retry);
      }
      return;
    }
    if (view === 'home') renderHomeView(latestSnap, body);
    else if (view === 'cloud') renderCloudView(latestSnap, body);
    else if (view === 'wechat') renderWechatView(latestSnap, body);
    else if (view === 'gemini') renderGeminiView(latestSnap, body);
    else if (view === 'phone') renderPhoneView(latestSnap, body);
    else renderAppsView(latestSnap, body);
  };

  const refresh = async (silent = false, force = false): Promise<boolean> => {
    if (!isTauriRuntime()) return false;
    if (refreshInFlight && !force) {
      return refreshInFlight;
    }
    const sequence = ++refreshSequence;
    const revision = routeRevision;
    snapshotFailed = false;
    if (!latestSnap && modal && !modal.hidden) renderBody();
    let run: Promise<boolean> | null = null;
    run = (async () => {
      try {
        const [snapRes, awayRes, gemRes, pinkyRes] = await Promise.allSettled([
          ipc.getHubSnapshot(force),
          ipc.getAwayReadinessEnv(),
          ipc.getGeminiBridgeStatus(),
          ipc.getPinkyStatus(),
        ]);
        if (sequence !== refreshSequence) return false;
        if (snapRes.status !== 'fulfilled') throw snapRes.reason;
        latestSnap = revision === routeRevision ? snapRes.value
          : { ...snapRes.value, active_mcp_public_url: null, active_mcp_endpoint: null };
        opts.onSnapshot?.(latestSnap);
        if (awayRes.status === 'fulfilled') awayEnv = awayRes.value;
        if (gemRes.status === 'fulfilled') geminiStatus = gemRes.value;
        if (pinkyRes.status === 'fulfilled') pinkyStatus = pinkyRes.value;
        if (modal && !modal.hidden) renderBody();
        return true;
      } catch (e) {
        if (sequence !== refreshSequence) return false;
        if (!latestSnap) {
          snapshotFailed = true;
          if (modal && !modal.hidden) renderBody();
        }
        if (!silent && latestSnap && modal && !modal.hidden) opts.showToast(`检查失败：${formatIpcError(e)}`);
        return false;
      } finally {
        if (refreshInFlight === run) refreshInFlight = null;
      }
    })();
    refreshInFlight = run;
    return run;
  };

  const onTunnelState = (st: TunnelState) => {
    // A latency sample must not destroy form edits, focus or an open disclosure.
    if (st.phase === 'Online' && latestSnap?.active_mcp_public_url === st.public_url
        && latestSnap.active_mcp_endpoint) return;
    // In-flight scans may still populate unrelated tabs, but never restore a stale address.
    routeRevision += 1;
    if (latestSnap) {
      latestSnap = { ...latestSnap, active_mcp_public_url: null, active_mcp_endpoint: null };
      probeText = '';
      if (view === 'cloud') activeQrRes = null;
    }
    if (!modal || modal.hidden) return;
    if (view === 'cloud' || view === 'home') renderBody();
    if (tunnelSyncTimer !== null) window.clearTimeout(tunnelSyncTimer);
    tunnelSyncTimer = window.setTimeout(() => {
      tunnelSyncTimer = null;
      if (!modal.hidden && (view === 'home' || view === 'cloud')) void refresh(true, true);
    }, 260);
  };

  const open = (target?: HubTabId, autoServiceId?: string) => {
    lastTriggerEl = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    opts.onOpen?.();
    view = normalizeView(target);
    activeQrRes = null;
    probeText = '';
    syncHeader();
    if (modal) {
      modal.hidden = false;
      document.getElementById('btn-close-hub-wizard')?.focus();
    }
    renderBody();
    const opened = ++openSequence;
    const initialView = view;
    void refresh(false).then((ok) => {
      if (ok && opened === openSequence && modal && !modal.hidden && view === initialView && autoServiceId && latestSnap) {
        const svc = latestSnap.services.find((s) => s.profile.id === autoServiceId);
        if (svc) void triggerOneClickService(svc.profile.id, svc.profile.name, false);
      }
    });
  };

  const close = () => {
    if (modal && !modal.hidden) {
      modal.hidden = true;
      openSequence += 1;
      if (tunnelSyncTimer !== null) window.clearTimeout(tunnelSyncTimer);
      tunnelSyncTimer = null;
      opts.onClose?.();
      lastTriggerEl?.focus();
      lastTriggerEl = null;
    }
  };

  onClick(backBtn, () => {
    view = 'home';
    activeQrRes = null;
    syncHeader();
    renderBody();
  });
  document.getElementById('btn-hub-refresh')?.addEventListener('click', () => {
    void refresh(false, true).then((ok) => {
      if (ok) opts.showToast('已刷新最新状态');
    });
  });
  document.getElementById('btn-close-hub-wizard')?.addEventListener('click', close);
  if (opts.bindOpenTrigger !== false) {
    document.getElementById('btn-open-hub-wizard')?.addEventListener('click', () => open('home'));
  }

  window.setTimeout(() => void refresh(true), 350);

  return {
    open,
    close,
    refresh,
    onTunnelState,
    onRemoteConfigUpdated: () => {
      if (modal && !modal.hidden) {
        void refresh(true, false);
        renderBody();
      }
    },
    onUnauthorized: () => {
      recent401Alert = true;
      if (modal && !modal.hidden && view === 'cloud') renderBody();
    },
    isOpen: () => Boolean(modal && !modal.hidden),
  };
}
