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

const ORB_SKIN_ITEMS: ReadonlyArray<readonly [string, string, string]> = [
  ['prism', '图标', '黑曜光棱（项目图标款）'],
  ['bridge', '极光', '彗星极光环'],
  ['plasma', '离子', '特斯拉离子球'],
  ['galaxy', '星河', '球内微缩星河'],
  ['glass', '琉璃', '琉璃液珠球'],
  ['caustic', '焦散', '水波光学焦散'],
  ['light', '钛金', '量子钛金虹彩'],
];

const PRISM_MINI_SVG = `<svg class="bm-prism-svg" viewBox="0 0 32 32" aria-hidden="true"><circle cx="16" cy="16" r="15" fill="#0d1118" stroke="rgba(134,234,202,0.5)" stroke-width="1.4"></circle><polygon points="16,5.5 7,21 11.4,21 16,13.2" fill="#f5f9fe"></polygon><polygon points="16,5.5 25,21 20.6,21 16,13.2" fill="#9fb0c7"></polygon><polygon points="16,16.8 19.6,21.2 16,25.2 12.4,21.2" fill="#86eaca"></polygon></svg>`;

let skinPickerOpen = false;
let currentState: BallMenuState | null = null;
let currentSkin = 'prism';
let currentSize: 'sm' | 'md' | 'lg' = 'md';

function syncSizeButtons(): void {
  document.querySelectorAll<HTMLButtonElement>('#bmSizeOpts .bm-size-btn').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.size === currentSize);
  });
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
    case 'capture_screenshot':
      return wrap('<path d="M2.5 5.2V3.8A1.3 1.3 0 0 1 3.8 2.5h1.4"></path><path d="M10.8 2.5h1.4a1.3 1.3 0 0 1 1.3 1.3v1.4"></path><path d="M13.5 10.8v1.4a1.3 1.3 0 0 1-1.3 1.3h-1.4"></path><path d="M5.2 13.5H3.8a1.3 1.3 0 0 1-1.3-1.3v-1.4"></path><circle cx="8" cy="8" r="1.9"></circle>');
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

function setSkinPickerMode(open: boolean): void {
  skinPickerOpen = open;
  const grid = $('bmShortcutsGrid');
  const skinGrid = $('bmSkinGrid');
  const sizeBar = $('bmSizeBar');
  const titleEl = $('bmSectionTitle');
  const actBtn = $('bmSectionAction');
  if (grid) grid.hidden = open;
  if (skinGrid) skinGrid.hidden = !open;
  if (sizeBar) sizeBar.hidden = !open;
  if (titleEl) titleEl.textContent = open ? '灵珠皮肤与大小' : '快捷动作';
  if (actBtn) {
    actBtn.textContent = open ? '← 返回' : '自定义';
    actBtn.title = open ? '返回快捷动作' : '打开控制中心管理右键快捷项';
  }
  if (open) {
    renderSkinGrid();
    syncSizeButtons();
  }
}

function renderSkinGrid(): void {
  const skinGrid = $('bmSkinGrid');
  if (!skinGrid) return;
  skinGrid.replaceChildren();
  for (const [id, shortName, fullTitle] of ORB_SKIN_ITEMS) {
    const btn = document.createElement('button');
    btn.className = `bm-skin-btn${currentSkin === id ? ' is-active' : ''}`;
    btn.type = 'button';
    btn.title = fullTitle;
    const dot = id === 'prism'
      ? PRISM_MINI_SVG
      : `<span class="bm-skin-dot bm-orb-${id}"></span>`;
    btn.innerHTML = `${dot}<span class="bm-skin-lb"></span>`;
    const lb = btn.querySelector('.bm-skin-lb');
    if (lb) lb.textContent = shortName;
    btn.addEventListener('click', () => {
      currentSkin = id;
      renderSkinGrid();
      void ipc.runBallMenuAction(`skin_live:${id}`);
    });
    skinGrid.appendChild(btn);
  }
  const imgBtn = document.createElement('button');
  imgBtn.className = 'bm-skin-btn is-upload';
  imgBtn.type = 'button';
  imgBtn.title = '选择电脑里的图片作为悬浮球皮肤';
  imgBtn.innerHTML = `<svg class="bm-skin-upload-svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="3" width="11.6" height="10" rx="2"></rect><circle cx="5.8" cy="6.4" r="1.1"></circle><path d="M13.5 10.5l-3.1-3-3.5 3.5-1.5-1.4-2.8 2.6"></path></svg><span class="bm-skin-lb">选图</span>`;
  imgBtn.addEventListener('click', () => {
    void ipc.runBallMenuAction('open_custom_skin_picker');
  });
  skinGrid.appendChild(imgBtn);
}

function renderShortcuts(items: BallMenuShortcut[], watchdogOn: boolean): void {
  const grid = $('bmShortcutsGrid');
  if (!grid) return;
  grid.replaceChildren();
  const list = items.slice(0, 6);
  for (const item of list) {
    const btn = document.createElement('button');
    const isWatchdog = item.kind === 'builtin' && item.target === 'toggle_watchdog';
    btn.className = `bm-tile${isWatchdog && !watchdogOn ? ' is-muted' : ''}`;
    btn.type = 'button';
    const labelText = isWatchdog ? (watchdogOn ? '完工提醒' : '提醒已静音') : item.label;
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
  currentSkin = (st.skin || 'prism').trim() || 'prism';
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

  setSkinPickerMode(false);
  renderShortcuts(st.ball_menu_shortcuts ?? [], Boolean(st.task_watchdog_enabled));
}

function init(): void {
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
      if (currentState) renderShortcuts(currentState.ball_menu_shortcuts ?? [], Boolean(currentState.task_watchdog_enabled));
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
