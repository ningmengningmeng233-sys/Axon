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
import type { AppearanceUpdatedPayload, BallMenuShortcut, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const $ = (id: string) => document.getElementById(id);

function fmtTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0 tok';
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B tok`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 100_000_000 ? 0 : 1)}M tok`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}K tok`;
  return `${Math.round(n)} tok`;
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
  if (ratePerMin >= 1_000_000) return `● ${(ratePerMin / 1_000_000).toFixed(1)}M/分`;
  if (ratePerMin >= 1_000) return `● ${(ratePerMin / 1_000).toFixed(1)}K/分`;
  return `● ${Math.round(ratePerMin)}/分`;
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

let skinPickerOpen = false;
let skinGridBuilt = false;
let lastSkinModeOpenedAt = 0;
let currentState: BallMenuState | null = null;
let currentSkin: OrbSkinId = 'prism';
let hoveredSkin: OrbSkinId | null = null;
let previewTier: OrbMeterTier = 'calm';
let previewOrb: OrbCanvasController | null = null;
let currentSize: 'sm' | 'md' | 'lg' = 'md';

function disposePreviewOrb(): void {
  if (!previewOrb) return;
  previewOrb.dispose();
  previewOrb = null;
  // 释放 WebGL 上下文后替换为全新 <canvas>，避免 WebView2 复用已 loseContext 的画布出现白圆哭脸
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
  if (!skinPickerOpen) {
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
  const wrap = (inner: string) =>
    `<svg class="bm-svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round">${inner}</svg>`;
  if (item.kind === 'url') {
    return wrap('<circle cx="8" cy="8" r="5.5"></circle><path d="M2.8 8h10.4"></path><path d="M8 2.5a8.5 8.5 0 0 1 0 11"></path><path d="M8 2.5a8.5 8.5 0 0 0 0 11"></path>');
  }
  if (item.kind === 'path') {
    return wrap('<path d="M2.2 4.2a1.3 1.3 0 0 1 1.3-1.3h2.8l1.3 1.5h4.9a1.3 1.3 0 0 1 1.3 1.3v6.1a1.3 1.3 0 0 1-1.3 1.3h-9a1.3 1.3 0 0 1-1.3-1.3z"></path>');
  }
  if (item.kind === 'snippet') {
    return wrap('<rect x="4.5" y="3" width="8.5" height="10.5" rx="1.4"></rect><path d="M3 5.2v7.3A1.4 1.4 0 0 0 4.4 14h6.2"></path>');
  }
  switch (item.target) {
    case 'open_dashboard':
      return wrap('<rect x="2" y="2.5" width="5" height="5" rx="1.1"></rect><rect x="9" y="2.5" width="5" height="3.5" rx="1.1"></rect><rect x="9" y="8" width="5" height="5.5" rx="1.1"></rect><rect x="2" y="9.5" width="5" height="4" rx="1.1"></rect>');
    case 'open_fingerprint_tab':
      return wrap('<path d="M8 2.1l4.8 2v3.4c0 3-2 5.3-4.8 6.4-2.8-1.1-4.8-3.4-4.8-6.4V4.1z"></path><path d="M6 8.1l1.4 1.4 2.8-2.8"></path>');
    case 'open_orb_skin':
      return wrap('<circle cx="8" cy="8" r="5.5"></circle><polygon points="8,4.6 5.2,9.8 8,8.4 10.8,9.8"></polygon><circle cx="8" cy="10.5" r="0.9"></circle>');
    case 'toggle_watchdog':
      return watchdogOn
        ? wrap('<path d="M11.8 6.3a3.8 3.8 0 0 0-7.6 0c0 3.2-1.2 4.3-1.2 4.3h10s-1.2-1.1-1.2-4.3"></path><path d="M6.8 12.6a1.3 1.3 0 0 0 2.4 0"></path>')
        : wrap('<path d="M11.6 6.3a3.6 3.6 0 0 0-6.2-2.5"></path><path d="M4.2 6.6c0 2.9-1.2 4-1.2 4h7.5"></path><line x1="2.3" y1="2.3" x2="13.7" y2="13.7"></line>');
    case 'toggle_panel':
      return wrap('<rect x="2.2" y="2.2" width="11.6" height="11.6" rx="2.1"></rect><line x1="6.2" y1="2.5" x2="6.2" y2="13.5"></line>');
    case 'open_workspace':
      return wrap('<path d="M2.2 4.2a1.3 1.3 0 0 1 1.3-1.3h2.8l1.3 1.5h4.9a1.3 1.3 0 0 1 1.3 1.3v6.1a1.3 1.3 0 0 1-1.3 1.3h-9a1.3 1.3 0 0 1-1.3-1.3z"></path>');
    case 'copy_today_report':
      return wrap('<rect x="4.5" y="2.5" width="8" height="10.5" rx="1.4"></rect><line x1="6.8" y1="6" x2="10.2" y2="6"></line><line x1="6.8" y1="8.8" x2="10.2" y2="8.8"></line>');
    case 'cycle_theme':
      return wrap('<circle cx="8" cy="8" r="5.4"></circle><path d="M8 2.6v10.8"></path><path d="M8 8l3.8-3.8"></path>');
    case 'toggle_currency':
      return wrap('<circle cx="8" cy="8" r="5.5"></circle><path d="M6 6l2 2.2L10 6"></path><path d="M8 8.2v3.3"></path><path d="M6.2 9.8h3.6"></path>');
    case 'refresh_stats':
      return wrap('<path d="M13.2 8a5.2 5.2 0 1 1-1.35-3.5"></path><polyline points="13.5 2.5 13.5 5.6 10.4 5.6"></polyline>');
    case 'toggle_tunnel':
      return wrap('<path d="M8.8 2L3.8 9h4l-.6 5 5-7h-4z"></path>');
    case 'copy_bridge':
      return wrap('<path d="M6.6 9.4l2.8-2.8"></path><path d="M5.2 10.8a2.6 2.6 0 0 1 0-3.7l1.2-1.2a2.6 2.6 0 0 1 3.7 0"></path><path d="M10.8 5.2a2.6 2.6 0 0 1 0 3.7l-1.2 1.2a2.6 2.6 0 0 1-3.7 0"></path>');
    default:
      return wrap('<circle cx="8" cy="8" r="4.8"></circle><circle cx="8" cy="8" r="1.4"></circle>');
  }
}

function setSkinPickerMode(open: boolean, notifyResize = true): void {
  const wasOpen = skinPickerOpen;
  skinPickerOpen = open;
  const glance = $('bmGlance');
  const previewStudio = $('bmPreviewStudio');
  const grid = $('bmShortcutsGrid');
  const skinGrid = $('bmSkinGrid');
  const sizeBar = $('bmSizeBar');
  const titleEl = $('bmSectionTitle');
  const actBtn = $('bmSectionAction');
  const body = $('bmBody');
  if (glance) glance.hidden = open;
  if (previewStudio) previewStudio.hidden = !open;
  if (grid) grid.hidden = open;
  if (skinGrid) skinGrid.hidden = !open;
  if (sizeBar) sizeBar.hidden = !open;
  if (body) body.scrollTop = 0;
  if (titleEl) titleEl.textContent = open ? '灵珠皮肤与大小' : '快捷动作';
  if (actBtn) {
    actBtn.textContent = open ? '← 返回' : '自定义';
    actBtn.title = open ? '返回快捷动作' : '打开控制中心管理右键快捷项';
  }
  if (open) {
    lastSkinModeOpenedAt = Date.now();
    hoveredSkin = null;
    ensureSkinGridBuilt();
    syncActiveSkinButtons();
    syncSizeButtons();
    syncTierButtons();
    syncPreviewOrb();
    if (notifyResize) void ipc.runBallMenuAction('menu_mode:skins');
  } else {
    hoveredSkin = null;
    disposePreviewOrb();
    if (notifyResize && wasOpen) void ipc.runBallMenuAction('menu_mode:home');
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
  imgBtn.innerHTML = `<span class="bm-skin-thumb-wrap is-upload"><svg class="bm-skin-upload-svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="3" width="11.6" height="10" rx="2"></rect><circle cx="5.8" cy="6.4" r="1.1"></circle><path d="M13.5 10.5l-3.1-3-3.5 3.5-1.5-1.4-2.8 2.6"></path></svg></span><span class="bm-skin-lb">选图</span>`;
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
    btn.className = `bm-tile${isWatchdog && !watchdogOn ? ' is-muted' : ''}${isTunnel && tunnelRunning ? ' is-bridge-on' : ''}`;
    btn.type = 'button';
    const labelText = isWatchdog
      ? (watchdogOn ? '完工提醒' : '提醒已静音')
      : isTunnel
        ? (tunnelRunning ? '停止桥接' : '开启桥接')
        : item.label;
    btn.title = item.kind === 'builtin' ? labelText : `${item.label}（${item.target}）`;
    btn.innerHTML = `${iconMarkupFor(item, watchdogOn)}<span class="bm-tile-lb"></span>`;
    const lb = btn.querySelector('.bm-tile-lb');
    if (lb) lb.textContent = labelText;
    btn.addEventListener('click', () => {
      if (item.kind === 'builtin' && item.target === 'open_orb_skin') {
        setSkinPickerMode(true);
        return;
      }
      void ipc.runBallMenuAction(`shortcut:${item.id}`);
    });
    grid.appendChild(btn);
  }
}

function renderState(st: BallMenuState): void {
  currentState = st;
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

  if (!(skinPickerOpen && Date.now() - lastSkinModeOpenedAt < 450)) {
    setSkinPickerMode(false, false);
  }
  renderShortcuts(st.ball_menu_shortcuts ?? [], Boolean(st.task_watchdog_enabled), Boolean(st.tunnel_running));
}

function init(): void {
  const tierBar = $('bmTierBar');
  if (tierBar) {
    tierBar.replaceChildren();
    for (const tier of ORB_USAGE_TIERS) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `bm-tier-btn${tier.id === previewTier ? ' is-active' : ''}`;
      btn.dataset.tier = tier.id;
      btn.style.setProperty('--tier-dot', tier.dotColor);
      btn.title = `试看用量达到 ${tier.range} 时的灵珠变色`;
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
      skinPickerOpen = false;
      hoveredSkin = null;
      disposePreviewOrb();
    }
  });
  window.addEventListener('beforeunload', disposePreviewOrb);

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
    if (skinPickerOpen) {
      setSkinPickerMode(false);
      if (currentState) renderShortcuts(currentState.ball_menu_shortcuts ?? [], Boolean(currentState.task_watchdog_enabled), Boolean(currentState.tunnel_running));
    } else {
      void ipc.runBallMenuAction('open_menu_editor');
    }
  });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (skinPickerOpen) setSkinPickerMode(false);
      else void ipc.runBallMenuAction('__close__');
    }
  });
  window.addEventListener('contextmenu', (e) => e.preventDefault());

  void listenEvent<BallMenuState>(TAURI_EVENTS.BALL_MENU_OPEN, renderState);
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    applyAppearanceToDocument(p.appearance, p.theme, document);
  });

  void ipc.getBallMenuState().then(renderState).catch(() => {});
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', init);
} else {
  init();
}
