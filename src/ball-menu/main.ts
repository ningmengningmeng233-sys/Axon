import {
  createOrbCanvasController,
  normalizeOrbSkin,
  ORB_SKINS,
  ORB_USAGE_TIERS,
  renderOrbSkinSnapshots,
  type OrbCanvasController,
  type OrbMeterTier,
  type OrbSkinId,
} from '../ball/orb_canvas.ts';
import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import {
  IS_PUBLIC_DIST,
  formatBallQrTabLabel,
  hasActiveBallMenuApp,
} from '../shared/channel.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { initWindowLocale } from '../shared/i18n/index.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import { renderIcon, renderIconHtml, type IconName } from '../shared/icons.ts';
import type {
  AppearanceUpdatedPayload,
  BallMenuShortcut,
  BallMenuState,
  BallServiceLight,
  DroppedFileItem,
  HubSnapshot,
  UpdateStatusDto,
} from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const $ = (id: string) => document.getElementById(id);

function fmtTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0 字';
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B 字`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 100_000_000 ? 0 : 1)}M 字`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}K 字`;
  return `${Math.round(n)} 字`;
}

function fmtMoney(costUsd: number, rate: number, currency: string): string {
  const isCny = currency === 'CNY';
  const sym = isCny ? '¥' : '$';
  const v = Math.max(0, Number.isFinite(costUsd) ? (isCny ? costUsd * Math.max(1, rate || 7.2) : costUsd) : 0);
  if (v >= 1000) return `${sym}${Math.round(v).toLocaleString('en-US')}`;
  if (v >= 100) return `${sym}${v.toFixed(1)}`;
  return `${sym}${v.toFixed(2)}`;
}

function fmtRate(ratePerMin: number): string {
  if (!Number.isFinite(ratePerMin) || ratePerMin <= 0) return '待机';
  if (ratePerMin >= 1_000_000) return `· ${(ratePerMin / 1_000_000).toFixed(1)}M/分`;
  if (ratePerMin >= 1_000) return `· ${(ratePerMin / 1_000).toFixed(1)}K/分`;
  return `· ${Math.round(ratePerMin)}/分`;
}

const ORB_SKIN_ITEMS: ReadonlyArray<readonly [OrbSkinId, string, string]> = [
  ['prism', '图标', '黑曜光棱（项目图标款）'],
  ['bridge', '极光', '彗星极光环'],
  ['plasma', '离子', '特斯拉离子球'],
  ['galaxy', '星河', '球内微缩星河'],
  ['glass', '琉璃', '琉璃液珠球'],
  ['caustic', '焦散', '水波光学焦散'],
  ['light', '钛金', '量子钛金虹彩'],
];

type MenuViewMode = 'home' | 'skins' | 'qr' | 'drop';
let viewMode: MenuViewMode = 'home';
let skinGridBuilt = false;
let lastModeSwitchAt = 0;
let qrReqSeq = 0;
let currentState: BallMenuState | null = null;
let currentSkin: OrbSkinId = 'prism';
let hoveredSkin: OrbSkinId | null = null;
let previewTier: OrbMeterTier = 'calm';
let previewOrb: OrbCanvasController | null = null;
let currentSize: 'sm' | 'md' | 'lg' = 'md';
let activeQrTargetId = 'muse-mcp';
let activeQrUrl = '';
let activeDroppedFile: DroppedFileItem | null = null;

function setQrMeta(el: HTMLElement | null, icon: IconName | null, text: string): void {
  if (!el) return;
  if (!icon) {
    el.textContent = text;
    return;
  }
  const span = document.createElement('span');
  span.textContent = text;
  el.replaceChildren(renderIcon(icon, { size: 13 }), span);
}

function disposePreviewOrb(): void {
  if (!previewOrb) return;
  previewOrb.dispose();
  previewOrb = null;
  const oldCanvas = $('bmPreviewCanvas') as HTMLCanvasElement | null;
  if (oldCanvas?.parentElement) {
    const fresh = document.createElement('canvas');
    fresh.id = 'bmPreviewCanvas';
    fresh.className = oldCanvas.className;
    fresh.width = 256;
    fresh.height = 256;
    fresh.setAttribute('aria-hidden', 'true');
    oldCanvas.replaceWith(fresh);
  }
}

function syncSizeButtons(): void {
  document.querySelectorAll<HTMLButtonElement>('#bmSizeOpts .bm-size-btn').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.size === currentSize);
  });
}

function syncActiveSkinButtons(): void {
  document.querySelectorAll<HTMLButtonElement>('#bmSkinGrid .bm-skin-btn[data-skin]').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.skin === currentSkin);
  });
}

function syncTierButtons(): void {
  document.querySelectorAll<HTMLButtonElement>('#bmTierBar .bm-tier-btn').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.tier === previewTier);
  });
}

function syncPreviewOrb(): void {
  if (viewMode !== 'skins') {
    disposePreviewOrb();
    return;
  }
  const targetSkin = hoveredSkin ?? currentSkin;
  const meta = ORB_SKINS.find(([id]) => id === targetSkin) ?? ORB_SKINS[0];
  const tierMeta = ORB_USAGE_TIERS.find((t) => t.id === previewTier) ?? ORB_USAGE_TIERS[0];

  const nameEl = $('bmPreviewName');
  const tagEl = $('bmPreviewTag');
  const hintEl = $('bmPreviewHint');
  if (nameEl) nameEl.textContent = meta[1];
  if (tagEl) tagEl.textContent = targetSkin === 'prism' ? '图标款' : meta[2];
  if (hintEl) {
    hintEl.textContent = hoveredSkin && hoveredSkin !== currentSkin
      ? `点击切换为「${meta[1]}」`
      : `试色：${tierMeta.label} ${tierMeta.range} · 悬停换球`;
  }

  const canvas = $('bmPreviewCanvas') as HTMLCanvasElement | null;
  if (!canvas) return;
  if (!previewOrb) {
    previewOrb = createOrbCanvasController(canvas);
  }
  previewOrb.update('working', targetSkin, false);
  previewOrb.setUsageRatio(tierMeta.demoRatio);
  previewOrb.setTelemetry(42, Math.round(tierMeta.demoRatio * 340_000), 0.72);
}

function iconMarkupFor(item: BallMenuShortcut, watchdogOn: boolean): string {
  const icon = (name: IconName) => renderIconHtml(name, { size: 13, className: 'bm-svg' });
  if (item.kind === 'url') return icon('globe');
  if (item.kind === 'path') return icon('folder');
  if (item.kind === 'snippet') return icon('copy');
  switch (item.target) {
    case 'open_dashboard':
      return icon('chart');
    case 'open_fingerprint_tab':
      return icon('shield');
    case 'open_orb_skin':
      return icon('sparkle');
    case 'toggle_watchdog':
      return icon(watchdogOn ? 'info' : 'stop');
    case 'toggle_panel':
      return icon('apps');
    case 'open_workspace':
      return icon('folder');
    case 'copy_today_report':
      return icon('copy');
    case 'cycle_theme':
      return icon('lightbulb');
    case 'toggle_currency':
      return icon('refresh');
    case 'refresh_stats':
      return icon('refresh');
    case 'toggle_tunnel':
      return icon('bolt');
    case 'open_hub_wizard':
      return icon('tunnel');
    case 'open_qr_popup':
      return icon('qr');
    case 'toggle_kill_switch':
      return icon('disconnect');
    case 'copy_bridge':
      return icon('link');
    default:
      return icon('status');
  }
}

function fmtFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '';
  if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

function renderServiceLights(lights: BallServiceLight[]): void {
  const wrap = $('bmServiceLights');
  if (!wrap) return;
  wrap.replaceChildren();
  const phase = currentState?.tunnel_phase ?? '';
  const museLight = lights.find((l) => l.id === 'muse-mcp');
  const bridgeOn = museLight
    ? museLight.state === 'exposed' && Boolean(museLight.copy_url)
    : Boolean(currentState?.tunnel_running) && (!phase || phase === 'Online');
  const bridgeConnecting =
    !bridgeOn && (phase === 'Starting' || phase === 'Probing' || phase === 'DegradedReconnecting');
  const anyAppAlive = hasActiveBallMenuApp(lights);

  const wizardBtn = document.createElement('button');
  wizardBtn.type = 'button';
  wizardBtn.className = `bm-light-pill${bridgeOn ? ' is-exposed' : ''}`;
  wizardBtn.title = bridgeConnecting
    ? '云电脑连接中，请稍候（点此打开连接向导）'
    : '打开傻瓜式连接向导：连云电脑、连手机或本机软件';
  wizardBtn.innerHTML = `<span class="bm-light-dot"></span><span>${
    bridgeOn ? '云电脑已连' : bridgeConnecting ? '连接中…' : '连云电脑·手机'
  }</span>`;
  wizardBtn.addEventListener('click', () => {
    void ipc.runBallMenuAction('open_hub_wizard');
  });

  const qrBtn = document.createElement('button');
  qrBtn.type = 'button';
  qrBtn.className = `bm-light-pill ${anyAppAlive ? 'is-online' : ''}`;
  qrBtn.title = '一键生成手机扫码：打开本机常用软件或云电脑连接地址';
  qrBtn.innerHTML = `<span class="bm-light-dot"></span><span>手机扫码连软件</span>`;
  qrBtn.addEventListener('click', () => {
    setViewMode('qr', true);
  });

  wrap.append(wizardBtn, qrBtn);
}

function renderDropPanel(file: DroppedFileItem | null): void {
  activeDroppedFile = file;
  const nameEl = $('bmDropName');
  const sizeEl = $('bmDropSize');
  const skinBtn = $('bmDropSkinBtn');
  if (nameEl) nameEl.textContent = file ? file.name : '暂无拖放文件';
  if (sizeEl) sizeEl.textContent = file ? fmtFileSize(file.size_bytes) : '';
  if (skinBtn) skinBtn.hidden = !(file && file.is_image);
}

async function renderQrPanel(): Promise<void> {
  const reqSeq = ++qrReqSeq;
  const tabsEl = $('bmQrTabs');
  const boxEl = $('bmQrBox');
  const metaEl = $('bmQrMeta');
  const copyBtn = $('bmQrCopyBtn') as HTMLButtonElement | null;
  if (!tabsEl || !boxEl || !metaEl) return;

  boxEl.innerHTML = '<span class="bm-qr-empty">正在检测连接线路…</span>';
  activeQrUrl = '';
  if (copyBtn) copyBtn.disabled = true;

  let snap: HubSnapshot | null = null;
  try {
    snap = await ipc.getHubSnapshot();
  } catch {
    if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;
    boxEl.innerHTML = '<span class="bm-qr-empty">读取服务状态失败</span>';
    return;
  }
  if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;

  const candidates = snap.services.filter((s) => s.profile.kind !== 'cli_tool');
  if (!candidates.some((c) => c.profile.id === activeQrTargetId) && candidates.length > 0) {
    activeQrTargetId = candidates[0].profile.id;
  }

  tabsEl.replaceChildren();
  for (const svc of candidates.slice(0, 4)) {
    const tab = document.createElement('button');
    tab.type = 'button';
    tab.className = `bm-qr-tab${svc.profile.id === activeQrTargetId ? ' is-active' : ''}`;
    tab.textContent = svc.profile.id === 'muse-mcp'
      ? '云电脑'
      : formatBallQrTabLabel(svc.profile.id, svc.profile.name);
    tab.addEventListener('click', () => {
      activeQrTargetId = svc.profile.id;
      void renderQrPanel();
    });
    tabsEl.appendChild(tab);
  }

  const picked = candidates.find((c) => c.profile.id === activeQrTargetId);
  const url = picked?.tailscale_url
    || (picked?.profile.kind === 'builtin_mcp' ? snap.active_mcp_endpoint : null)
    || null;

  if (!url) {
    boxEl.replaceChildren();
    const wrap = document.createElement('div');
    wrap.className = 'bm-qr-empty';
    wrap.textContent = picked?.profile.kind === 'builtin_mcp'
      ? '云电脑还没开始连接'
      : `${picked?.profile.name ?? '该软件'} 还没开启手机访问`;
    if (picked && picked.profile.kind === 'local_http') {
      const goBtn = document.createElement('button');
      goBtn.type = 'button';
      goBtn.className = 'bm-qr-inline-go';
      goBtn.textContent = '一键启动并出码';
      goBtn.onclick = () => {
        goBtn.disabled = true;
        goBtn.textContent = '自动处理中…';
        void ipc.hubOneClickConnect(picked.profile.id, false).then((res) => {
          if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;
          if (res.ok && res.qr_svg && res.url) {
            activeQrUrl = res.url;
            if (copyBtn) copyBtn.disabled = false;
            boxEl.innerHTML = res.qr_svg;
            setQrMeta(metaEl, res.is_public ? 'globe' : 'lock', res.is_public ? '公网可扫（切勿外泄）' : '仅限你自己的专属加密线路手机可扫');
          } else {
            setQrMeta(metaEl, null, res.message);
            goBtn.disabled = false;
            goBtn.textContent = '去连接向导搞定';
            goBtn.onclick = () => void ipc.runBallMenuAction('open_hub_wizard');
          }
        }).catch(() => {
          if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;
          void ipc.runBallMenuAction('open_hub_wizard');
        });
      };
      wrap.append(document.createElement('br'), goBtn);
    }
    boxEl.appendChild(wrap);
    setQrMeta(
      metaEl,
      null,
      picked?.profile.kind === 'builtin_mcp'
        ? '点右下角「连接向导」2 步连好'
        : '点上面按钮可自动启动软件并生成二维码',
    );
    return;
  }

  activeQrUrl = url;
  if (copyBtn) copyBtn.disabled = false;
  setQrMeta(
    metaEl,
    picked?.tailscale_mode === 'serve' ? 'lock' : 'globe',
    picked?.tailscale_mode === 'serve'
      ? '仅限你自己的专属加密线路设备扫码'
      : '公网可扫（含连接密码，请勿外泄）',
  );
  try {
    const svg = await ipc.generateQrSvg(url);
    if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;
    boxEl.innerHTML = svg;
  } catch {
    if (reqSeq !== qrReqSeq || viewMode !== 'qr') return;
    boxEl.innerHTML = '<span class="bm-qr-empty">二维码生成失败</span>';
  }
}

function setViewMode(mode: MenuViewMode, notifyResize = true): void {
  const prev = viewMode;
  viewMode = mode;
  if (mode !== 'qr') qrReqSeq += 1;

  const glance = $('bmGlance');
  const lights = $('bmServiceLights');
  const previewStudio = $('bmPreviewStudio');
  const grid = $('bmShortcutsGrid');
  const skinGrid = $('bmSkinGrid');
  const sizeBar = $('bmSizeBar');
  const qrPanel = $('bmQrPanel');
  const dropPanel = $('bmDropPanel');
  const titleEl = $('bmSectionTitle');
  const actBtn = $('bmSectionAction');
  const body = $('bmBody');

  if (glance) glance.hidden = mode !== 'home';
  if (lights) lights.hidden = mode !== 'home';
  if (previewStudio) previewStudio.hidden = mode !== 'skins';
  if (grid) grid.hidden = mode !== 'home';
  if (skinGrid) skinGrid.hidden = mode !== 'skins';
  if (sizeBar) sizeBar.hidden = mode !== 'skins';
  if (qrPanel) qrPanel.hidden = mode !== 'qr';
  if (dropPanel) dropPanel.hidden = mode !== 'drop';
  if (body) body.scrollTop = 0;

  if (titleEl) {
    titleEl.textContent = mode === 'skins'
      ? '悬浮球皮肤与大小'
      : mode === 'qr'
        ? '手机扫码直连'
        : mode === 'drop'
          ? '已接住拖放文件'
          : '快捷动作';
  }
  if (actBtn) {
    actBtn.textContent = mode === 'home' ? '自定义' : '← 返回';
    actBtn.title = mode === 'home' ? '打开控制中心管理右键快捷项' : '返回快捷动作';
  }

  if (mode !== 'skins') {
    hoveredSkin = null;
    disposePreviewOrb();
  }

  if (mode === 'skins') {
    lastModeSwitchAt = Date.now();
    hoveredSkin = null;
    ensureSkinGridBuilt();
    syncActiveSkinButtons();
    syncSizeButtons();
    syncTierButtons();
    syncPreviewOrb();
    if (notifyResize) void ipc.runBallMenuAction('menu_mode:skins');
  } else if (mode === 'qr') {
    lastModeSwitchAt = Date.now();
    void renderQrPanel();
    if (notifyResize) void ipc.runBallMenuAction('menu_mode:qr');
  } else if (mode === 'drop') {
    lastModeSwitchAt = Date.now();
    renderDropPanel(currentState?.last_dropped_file ?? activeDroppedFile);
    if (notifyResize) void ipc.runBallMenuAction('menu_mode:drop');
  } else if (notifyResize && prev !== 'home') {
    void ipc.runBallMenuAction('menu_mode:home');
  }
}

function ensureSkinGridBuilt(): void {
  const skinGrid = $('bmSkinGrid');
  if (!skinGrid || skinGridBuilt) return;
  skinGridBuilt = true;
  skinGrid.replaceChildren();
  const snapshots = renderOrbSkinSnapshots(96);

  for (const [id, shortName, fullTitle] of ORB_SKIN_ITEMS) {
    const btn = document.createElement('button');
    btn.className = `bm-skin-btn${currentSkin === id ? ' is-active' : ''}`;
    btn.type = 'button';
    btn.dataset.skin = id;
    btn.title = `${fullTitle}（悬停放大预览）`;

    const thumbWrap = document.createElement('span');
    thumbWrap.className = 'bm-skin-thumb-wrap';
    const snapUrl = snapshots[id];
    if (snapUrl) {
      const img = document.createElement('img');
      img.className = 'bm-skin-thumb';
      img.src = snapUrl;
      img.alt = '';
      img.draggable = false;
      thumbWrap.appendChild(img);
    }

    const lb = document.createElement('span');
    lb.className = 'bm-skin-lb';
    lb.textContent = shortName;
    btn.append(thumbWrap, lb);

    btn.addEventListener('pointerenter', () => {
      hoveredSkin = id;
      syncPreviewOrb();
    });
    btn.addEventListener('focus', () => {
      hoveredSkin = id;
      syncPreviewOrb();
    });
    btn.addEventListener('click', () => {
      currentSkin = id;
      hoveredSkin = null;
      syncActiveSkinButtons();
      syncPreviewOrb();
      void ipc.runBallMenuAction(`skin_live:${id}`);
    });
    skinGrid.appendChild(btn);
  }

  skinGrid.addEventListener('pointerleave', () => {
    if (hoveredSkin !== null) {
      hoveredSkin = null;
      syncPreviewOrb();
    }
  });

  const imgBtn = document.createElement('button');
  imgBtn.className = 'bm-skin-btn is-upload';
  imgBtn.type = 'button';
  imgBtn.title = '选择电脑里的图片作为悬浮球皮肤';
  imgBtn.innerHTML = `<span class="bm-skin-thumb-wrap is-upload">${renderIconHtml('upload', { size: 13, className: 'bm-skin-upload-svg' })}</span><span class="bm-skin-lb">选图</span>`;
  imgBtn.addEventListener('click', () => {
    void ipc.runBallMenuAction('open_custom_skin_picker');
  });
  skinGrid.appendChild(imgBtn);
}

function renderShortcuts(items: BallMenuShortcut[], watchdogOn: boolean, tunnelRunning: boolean): void {
  const grid = $('bmShortcutsGrid');
  if (!grid) return;
  grid.replaceChildren();
  const list = items.slice(0, 6);
  for (const item of list) {
    const btn = document.createElement('button');
    const isWatchdog = item.kind === 'builtin' && item.target === 'toggle_watchdog';
    const isTunnel = item.kind === 'builtin' && item.target === 'toggle_tunnel';
    const isKill = item.kind === 'builtin' && item.target === 'toggle_kill_switch';
    btn.className = `bm-tile lg-interactive${isWatchdog && !watchdogOn ? ' is-muted' : ''}${isTunnel && tunnelRunning ? ' is-bridge-on' : ''}`;
    btn.type = 'button';
    const labelText = isWatchdog
      ? (watchdogOn ? '完工提醒' : '提醒已静音')
      : isTunnel
        ? (tunnelRunning ? '停止连接' : '开始连接')
        : isKill
          ? '一键断开'
          : item.label;
    btn.title = item.kind === 'builtin' ? labelText : `${item.label}（${item.target}）`;
    btn.innerHTML = `${iconMarkupFor(item, watchdogOn)}<span class="bm-tile-lb"></span>`;
    const lb = btn.querySelector('.bm-tile-lb');
    if (lb) lb.textContent = labelText;
    btn.addEventListener('click', () => {
      if (item.kind === 'builtin' && item.target === 'open_orb_skin') {
        setViewMode('skins', true);
        return;
      }
      if (item.kind === 'builtin' && item.target === 'open_qr_popup') {
        setViewMode('qr', true);
        return;
      }
      void ipc.runBallMenuAction(`shortcut:${item.id}`);
    });
    grid.appendChild(btn);
  }
}

function renderUpdatePill(ver?: string | null): void {
  const pill = $('bmUpdatePill');
  if (!pill) return;
  const clean = String(ver ?? '').trim().replace(/^[vV]/, '');
  if (!clean) {
    pill.hidden = true;
    pill.replaceChildren();
    return;
  }
  const dot = document.createElement('span');
  dot.className = 'bm-upd-dot';
  const txt = document.createElement('span');
  txt.textContent = `发现新版本 v${clean} · 查看`;
  pill.replaceChildren(dot, txt);
  pill.hidden = false;
}

function renderState(st: BallMenuState): void {
  currentState = st;
  renderUpdatePill(st.available_update_version);
  currentSkin = normalizeOrbSkin(st.skin);
  currentSize = st.ball_size === 'sm' || st.ball_size === 'lg' ? st.ball_size : 'md';
  syncSizeButtons();
  applyAppearanceToDocument(st.appearance, st.theme, document);

  const lblEl = $('bmGlanceLabel');
  if (lblEl) {
    if (st.daily_budget_amount > 0) {
      const fx = Math.max(1, st.usd_to_cny || 7.2);
      const spent = st.daily_budget_currency === 'CNY' ? st.today_cost_usd * fx : st.today_cost_usd;
      const pct = Math.min(999, Math.round((spent / st.daily_budget_amount) * 100));
      lblEl.textContent = `今日 · 日预算 ${pct}%`;
    } else if (st.avg_7d_tokens > 0) {
      const pct = Math.min(999, Math.round((st.today_tokens / st.avg_7d_tokens) * 100));
      lblEl.textContent = `今日 · 近7日均 ${pct}%`;
    } else {
      lblEl.textContent = '今日消耗';
    }
  }

  const costEl = $('bmTodayCost');
  if (costEl) costEl.textContent = fmtMoney(st.today_cost_usd, st.usd_to_cny, st.currency);

  const tokEl = $('bmTodayTok');
  if (tokEl) tokEl.textContent = fmtTokens(st.today_tokens);

  const rateEl = $('bmRateBadge');
  if (rateEl) {
    const live = Number.isFinite(st.live_rate_tok_per_min) && st.live_rate_tok_per_min > 0;
    rateEl.textContent = fmtRate(st.live_rate_tok_per_min);
    rateEl.classList.toggle('is-live', live);
  }

  renderServiceLights(st.service_lights ?? []);
  renderDropPanel(st.last_dropped_file ?? null);
  const desiredMode: MenuViewMode = st.mode_hint === 'drop' && st.last_dropped_file
    ? 'drop'
    : st.mode_hint === 'qr'
      ? 'qr'
      : 'home';
  if (desiredMode !== 'home') {
    setViewMode(desiredMode, false);
  } else if (!(viewMode !== 'home' && Date.now() - lastModeSwitchAt < 450)) {
    setViewMode('home', false);
  }
  const isConnectingPhase =
    st.tunnel_phase === 'Starting'
    || st.tunnel_phase === 'Probing'
    || st.tunnel_phase === 'DegradedReconnecting';
  renderShortcuts(
    st.ball_menu_shortcuts ?? [],
    Boolean(st.task_watchdog_enabled),
    Boolean(st.tunnel_running) || isConnectingPhase,
  );
}

function init(): void {
  const unlisteners: Array<() => void> = [];
  const disposeGlisse = initGlisseGlass(document);

  const tierBar = $('bmTierBar');
  if (tierBar) {
    tierBar.replaceChildren();
    for (const tier of ORB_USAGE_TIERS) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `bm-tier-btn${tier.id === previewTier ? ' is-active' : ''}`;
      btn.dataset.tier = tier.id;
      btn.style.setProperty('--tier-dot', tier.dotColor);
      btn.title = `试看用量达到 ${tier.range} 时的悬浮球变色`;
      const dot = document.createElement('span');
      dot.className = 'bm-tier-dot';
      const txt = document.createElement('span');
      txt.textContent = tier.label;
      btn.append(dot, txt);
      btn.addEventListener('click', () => {
        previewTier = tier.id;
        syncTierButtons();
        syncPreviewOrb();
      });
      tierBar.appendChild(btn);
    }
  }

  const stage = $('bmPreviewStage');
  stage?.addEventListener('pointermove', (e) => {
    if (!previewOrb) return;
    const r = stage.getBoundingClientRect();
    previewOrb.setPointer(
      ((e.clientX - r.left) / Math.max(1, r.width) - 0.5) * 2,
      ((e.clientY - r.top) / Math.max(1, r.height) - 0.5) * 2,
      true,
    );
  });
  stage?.addEventListener('pointerleave', () => {
    previewOrb?.setPointer(0, 0, false);
  });

  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      setViewMode('home', false);
    }
  });
  window.addEventListener('blur', () => {
    setViewMode('home', false);
  });

  $('bmQrCopyBtn')?.addEventListener('click', () => {
    if (!activeQrUrl) return;
    void ipc.copyTextClipboard(activeQrUrl).then((ok) => {
      const btn = $('bmQrCopyBtn');
      if (btn) {
        if (ok) {
          btn.replaceChildren(renderIcon('check', { size: 13 }), document.createTextNode('已复制'));
        } else {
          btn.textContent = '复制失败';
        }
      }
      window.setTimeout(() => {
        if (btn) btn.textContent = '复制链接';
      }, 1400);
    });
  });
  $('bmQrWizardBtn')?.addEventListener('click', () => {
    void ipc.runBallMenuAction('open_hub_wizard');
  });
  $('bmDropMuseBtn')?.addEventListener('click', () => {
    if (!activeDroppedFile) return;
    void ipc.runBallMenuAction(`drop_send_muse:${activeDroppedFile.path}`);
  });
  const dropCmdcBtn = $('bmDropCmdcBtn');
  if (IS_PUBLIC_DIST) {
    if (dropCmdcBtn) dropCmdcBtn.hidden = true;
  } else {
    dropCmdcBtn?.addEventListener('click', () => {
      if (!activeDroppedFile) return;
      void ipc.runBallMenuAction(`drop_send_cmdc:${activeDroppedFile.path}`);
    });
  }
  $('bmDropSkinBtn')?.addEventListener('click', () => {
    if (!activeDroppedFile) return;
    void ipc.runBallMenuAction(`drop_apply_skin:${activeDroppedFile.path}`);
  });

  document.querySelectorAll<HTMLButtonElement>('[data-action]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const act = btn.dataset.action;
      if (act) void ipc.runBallMenuAction(act);
    });
  });

  document.querySelectorAll<HTMLButtonElement>('#bmSizeOpts .bm-size-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const sz = btn.dataset.size === 'sm' || btn.dataset.size === 'lg' ? btn.dataset.size : 'md';
      currentSize = sz;
      syncSizeButtons();
      void ipc.runBallMenuAction(`size:${sz}`);
    });
  });

  $('bmSectionAction')?.addEventListener('click', () => {
    if (viewMode !== 'home') {
      setViewMode('home', true);
      if (currentState) {
        const isConn =
          currentState.tunnel_phase === 'Starting'
          || currentState.tunnel_phase === 'Probing'
          || currentState.tunnel_phase === 'DegradedReconnecting';
        renderShortcuts(
          currentState.ball_menu_shortcuts ?? [],
          Boolean(currentState.task_watchdog_enabled),
          Boolean(currentState.tunnel_running) || isConn,
        );
      }
    } else {
      void ipc.runBallMenuAction('open_menu_editor');
    }
  });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (viewMode !== 'home') setViewMode('home', true);
      else void ipc.runBallMenuAction('__close__');
    }
  });
  window.addEventListener('contextmenu', (e) => e.preventDefault());

  listenEvent<BallMenuState>(TAURI_EVENTS.BALL_MENU_OPEN, renderState)
    .then((u) => unlisteners.push(u))
    .catch(() => {});
  listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    applyAppearanceToDocument(p.appearance, p.theme, document);
  })
    .then((u) => unlisteners.push(u))
    .catch(() => {});
  listenEvent<UpdateStatusDto>(TAURI_EVENTS.UPDATE_STATUS, (u) => {
    renderUpdatePill(u?.state === 'available' ? u.latest_version : null);
  })
    .then((u) => unlisteners.push(u))
    .catch(() => {});

  window.addEventListener('beforeunload', () => {
    disposePreviewOrb();
    disposeGlisse();
    for (const u of unlisteners) {
      try { u(); } catch {}
    }
  });

  void ipc.getBallMenuState().then(renderState).catch(() => {});
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => {
    void initWindowLocale();
    installBrandGuard();
    init();
  });
} else {
  void initWindowLocale();
  installBrandGuard();
  init();
}
