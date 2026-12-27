import '../shared/glisse.css';
import {
  formatCompactTokens,
  formatExactTokens,
  formatMoneyFromUsd,
  formatResetCountdown,
  getVendorColor,
} from '../shared/format.ts';
import {
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  tauriWin,
} from '../shared/ipc.ts';
import type {
  AppearanceUpdatedPayload,
  AppStateSnapshot,
  LimitProviderStatus,
  MonitorSnapshot,
  TunnelState,
} from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { initWindowLocale, syncConfigLocale } from '../shared/i18n/index.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';

const COLLAPSED_WIDTH = 32;
const COLLAPSED_HEIGHT = 224;
const EXPANDED_WIDTH = 300;
const EXPANDED_HEIGHT = 440;
const COLLAPSE_DELAY_MS = 180;

interface EdgeDockState {
  side: 'left' | 'right';
  expanded: boolean;
  workspaceLabel: string;
  workspaceTitle: string;
  tunnelState: TunnelState;
  snapshot: MonitorSnapshot;
}

const state: EdgeDockState = {
  side: 'right',
  expanded: false,
  workspaceLabel: '未选文件夹',
  workspaceTitle: '给 AI 的文件夹',
  tunnelState: { phase: 'Off' },
  snapshot: createEmptyMonitorSnapshot('CNY'),
};

let resizeSeq = 0;
let collapseTimer = 0;

function byId(id: string): HTMLElement | null {
  return document.getElementById(id);
}

function escapeHtml(text: string): string {
  return text.replace(/[<>&"']/g, (c) => {
    if (c === '<') return '&lt;';
    if (c === '>') return '&gt;';
    if (c === '&') return '&amp;';
    if (c === '"') return '&quot;';
    return '&#39;';
  });
}

function extractBasename(path: string | null | undefined): string {
  const trimmed = String(path ?? '').trim().replace(/[\\/]+$/, '');
  if (!trimmed) return '';
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

function resolveWorkspaceDisplay(appState: AppStateSnapshot): { label: string; title: string } {
  const activePath = appState.config.active_workspace;
  if (activePath) {
    const name = extractBasename(activePath);
    if (name) return { label: name, title: activePath };
  }
  const matched = appState.config.recent_workspaces.find(
    (ws) => ws.workspace_id === appState.active_workspace_id,
  );
  if (matched?.path) {
    const name = extractBasename(matched.path);
    if (name) return { label: name, title: matched.path };
  }
  if (appState.active_workspace_id) {
    return {
      label: `文件夹 #${appState.active_workspace_id.slice(0, 6)}`,
      title: appState.active_workspace_id,
    };
  }
  return { label: '未选文件夹', title: '未选文件夹' };
}

function tunnelDotPhase(tunnel: TunnelState): 'online' | 'reconnecting' | 'error' | 'off' {
  if (tunnel.phase === 'Online') return 'online';
  if (tunnel.phase === 'Starting' || tunnel.phase === 'Probing' || tunnel.phase === 'DegradedReconnecting') {
    return 'reconnecting';
  }
  if (tunnel.phase === 'Error') return 'error';
  return 'off';
}

function tunnelStatusText(tunnel: TunnelState): string {
  switch (tunnel.phase) {
    case 'Online':
      return `云电脑已连接 · ${tunnel.latency_ms}ms`;
    case 'Probing':
      return '正在测速线路…';
    case 'Starting':
      return '正在开始连接…';
    case 'DegradedReconnecting':
      return `正在重连 (第 ${tunnel.attempt} 次)`;
    case 'Error':
      return '连接线路异常';
    case 'Off':
    default:
      return '云电脑：未连接';
  }
}

function pickTopThreeLimits(limits: readonly LimitProviderStatus[]): LimitProviderStatus[] {
  const configured = limits.filter((l) => l.windows.length > 0 || l.has_credential);
  const pool = configured.length > 0 ? configured : limits;
  return pool.slice(0, 3);
}

function primaryRemainingPercent(provider: LimitProviderStatus): number | null {
  if (!provider.windows.length) return null;
  let lowest = provider.windows[0].remaining_percent;
  for (const w of provider.windows) {
    if (w.remaining_percent < lowest) lowest = w.remaining_percent;
  }
  return Math.max(0, Math.min(100, Math.round(lowest)));
}

function renderDock(): void {
  const root = byId('edgeDockRoot');
  if (root) root.dataset.side = state.side;

  const shell = byId('edgeDockShell');
  if (shell) shell.classList.toggle('is-expanded', state.expanded);

  const phase = tunnelDotPhase(state.tunnelState);
  const railDot = byId('railBridgeDot');
  const cardDot = byId('cardBridgeDot');
  if (railDot) railDot.dataset.phase = phase;
  if (cardDot) cardDot.dataset.phase = phase;

  const bridgeLabel = byId('cardBridgeLabel');
  if (bridgeLabel) bridgeLabel.textContent = tunnelStatusText(state.tunnelState);

  const wsLabel = byId('cardWorkspaceLabel');
  if (wsLabel) {
    wsLabel.textContent = state.workspaceLabel || '未选文件夹';
    wsLabel.title = state.workspaceTitle || state.workspaceLabel || '未选文件夹';
  }

  const today = state.snapshot.periods.today;
  const tokensEl = byId('cardTodayTokens');
  const costEl = byId('cardTodayCost');
  const subEl = byId('cardTodayStatus');

  if (tokensEl) {
    tokensEl.textContent = formatCompactTokens(today.total_tokens);
    tokensEl.title = `${formatExactTokens(today.total_tokens)} 字数单位`;
  }
  if (costEl) {
    costEl.textContent = formatMoneyFromUsd(today.cost_usd, state.snapshot.currency, state.snapshot.usd_to_cny);
  }
  if (subEl) {
    if (state.snapshot.loading) {
      subEl.textContent = '正在扫描本机 AI 记录…';
    } else if (today.clients.length > 0) {
      subEl.textContent = `活跃工具 ${today.clients.length} 个 · ${today.message_count} 次调用`;
    } else {
      subEl.textContent = '今日尚无记录 · 点用量统计可触发扫描';
    }
  }

  const top3 = pickTopThreeLimits(state.snapshot.limits);
  const railMeters = byId('railMiniMeters');
  if (railMeters) {
    railMeters.innerHTML = top3
      .map((item) => {
        const pct = primaryRemainingPercent(item) ?? 0;
        const color = getVendorColor(item.id);
        return `<div class="edge-rail-mini-bar"><div class="edge-rail-mini-fill" style="height:${pct}%;background:${escapeHtml(color)}"></div></div>`;
      })
      .join('');
  }

  const listEl = byId('cardLimitsList');
  if (listEl) {
    if (!top3.length) {
      listEl.innerHTML = '<div class="edge-limit-empty">暂无套餐额度记录<br/>可在主面板或用量统计配置</div>';
    } else {
      listEl.innerHTML = top3
        .map((provider) => {
          const pct = primaryRemainingPercent(provider);
          const pctText = pct === null ? '--' : `${pct}%`;
          const severity = pct === null ? 'unknown' : pct <= 10 ? 'critical' : pct <= 25 ? 'low' : 'ok';
          const color = getVendorColor(provider.id);
          const barColor = severity === 'critical' ? 'var(--red)' : severity === 'low' ? 'var(--orange)' : color;
          const firstWin = provider.windows[0];
          const winLabel = firstWin ? firstWin.label : provider.plan_label || '待拉取';
          const resetText = firstWin
            ? formatResetCountdown(firstWin.reset_at_unix, firstWin.reset_text || '—')
            : provider.status === 'cached'
              ? '离线缓存'
              : '未配置';
          return (
            `<div class="edge-limit-item">`
            + `<div class="edge-limit-top">`
            + `<span class="edge-limit-name" title="${escapeHtml(provider.label)}"><span class="edge-limit-dot" style="background:${escapeHtml(color)}"></span><span>${escapeHtml(provider.label)}</span></span>`
            + `<span class="edge-limit-pct" data-severity="${severity}">${pctText}</span>`
            + `</div>`
            + `<div class="edge-limit-track"><div class="edge-limit-fill" style="width:${pct ?? 0}%;background:${escapeHtml(barColor)}"></div></div>`
            + `<div class="edge-limit-meta"><span>${escapeHtml(winLabel)}</span><span>${escapeHtml(resetText)}</span></div>`
            + `</div>`
          );
        })
        .join('');
    }
  }
}

async function syncDockWindowBounds(expanded: boolean): Promise<void> {
  if (!isTauriRuntime()) return;
  const seq = ++resizeSeq;
  try {
    const monitor = await tauriWin.currentMonitor();
    if (!monitor || seq !== resizeSeq) return;

    const scale = monitor.scaleFactor || 1;
    const workPos = tauriWin.toLogicalPos(monitor.workArea.position, scale);
    const workSize = tauriWin.toLogicalSize(monitor.workArea.size, scale);
    const curPos = tauriWin.toLogicalPos(await tauriWin.outerPosition(), scale);
    const curSize = tauriWin.toLogicalSize(await tauriWin.outerSize(), scale);
    if (seq !== resizeSeq) return;

    const targetW = expanded ? EXPANDED_WIDTH : COLLAPSED_WIDTH;
    const targetH = expanded ? EXPANDED_HEIGHT : COLLAPSED_HEIGHT;
    const centerY = curPos.y + curSize.height / 2;
    const minY = Math.round(workPos.y);
    const maxY = Math.max(minY, Math.round(workPos.y + workSize.height - targetH));
    const targetY = Math.max(minY, Math.min(maxY, Math.round(centerY - targetH / 2)));
    const targetX =
      state.side === 'left'
        ? Math.round(workPos.x)
        : Math.max(Math.round(workPos.x), Math.round(workPos.x + workSize.width - targetW));

    if (expanded) {
      await tauriWin.setLogicalPosition(targetX, targetY);
      if (seq !== resizeSeq) return;
      await tauriWin.setLogicalSize(targetW, targetH);
    } else {
      await tauriWin.setLogicalSize(targetW, targetH);
      if (seq !== resizeSeq) return;
      await tauriWin.setLogicalPosition(targetX, targetY);
    }
  } catch (err) {
    console.error('调整 Edge Dock 窗口尺寸失败:', formatIpcError(err));
  }
}

function expandDock(): void {
  window.clearTimeout(collapseTimer);
  collapseTimer = 0;
  if (state.expanded) return;
  state.expanded = true;
  renderDock();
  void syncDockWindowBounds(true);
}

function scheduleCollapseDock(): void {
  window.clearTimeout(collapseTimer);
  if (!state.expanded) return;
  state.expanded = false;
  renderDock();
  collapseTimer = window.setTimeout(() => {
    collapseTimer = 0;
    if (!state.expanded) {
      void syncDockWindowBounds(false);
    }
  }, COLLAPSE_DELAY_MS);
}

async function applyAppStateSnapshot(appState: AppStateSnapshot): Promise<void> {
  syncConfigLocale(appState.config.ui_locale);
  const prevSide = state.side;
  state.side = appState.config.edge_dock_side === 'left' ? 'left' : 'right';
  const resolved = resolveWorkspaceDisplay(appState);
  state.workspaceLabel = resolved.label;
  state.workspaceTitle = resolved.title;
  state.tunnelState = appState.tunnel_state;
  applyAppearanceToDocument(appState.config.appearance, appState.theme, document);
  renderDock();
  if (prevSide !== state.side) {
    await syncDockWindowBounds(state.expanded);
  }
}

async function refreshAppState(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    const appState = await ipc.getAppState();
    await applyAppStateSnapshot(appState);
  } catch (err) {
    console.error('同步 Edge Dock 状态失败:', formatIpcError(err));
  }
}

async function openMainPanel(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await ipc.showMainPanel();
  } catch (err) {
    console.error('打开主面板失败:', formatIpcError(err));
  }
}

function bindEvents(): void {
  const shell = byId('edgeDockShell');
  shell?.addEventListener('mouseenter', expandDock);
  shell?.addEventListener('mouseleave', scheduleCollapseDock);
  shell?.addEventListener('focusin', expandDock);
  shell?.addEventListener('focusout', (ev) => {
    if (ev.relatedTarget instanceof Node && shell.contains(ev.relatedTarget)) return;
    scheduleCollapseDock();
  });

  byId('dockOpenPanelBtn')?.addEventListener('click', () => {
    void openMainPanel();
  });
  byId('dockOpenDashBtn')?.addEventListener('click', () => {
    if (isTauriRuntime()) void ipc.openDashboardWindow('overview');
  });
}

async function boot(): Promise<void> {
  void initWindowLocale();
  bindEvents();
  const disposeGlisse = initGlisseGlass(document, {
    rimSelector: '.edge-dock-shell, .edge-today-card, .edge-limit-item',
    pressSelector: '.edge-action-btn',
  });
  const unlisteners: Array<() => void> = [];
  window.addEventListener('beforeunload', () => {
    window.clearTimeout(collapseTimer);
    collapseTimer = 0;
    disposeGlisse();
    for (const u of unlisteners) {
      try { u(); } catch {}
    }
  });

  applyAppearanceToDocument(DEFAULT_APPEARANCE_CONFIG, 'obsidian', document);

  if (!isTauriRuntime()) {
    renderDock();
    return;
  }

  try {
    const [appState, snapshot] = await Promise.all([ipc.getAppState(), ipc.getMonitorSnapshot()]);
    state.snapshot = snapshot;
    await applyAppStateSnapshot(appState);
    await syncDockWindowBounds(false);
  } catch (err) {
    console.error('Edge Dock 初始化失败:', formatIpcError(err));
    renderDock();
  }

  const subs = await Promise.all([
    listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snapshot) => {
      state.snapshot = snapshot;
      renderDock();
    }),
    listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (tunnel) => {
      state.tunnelState = tunnel;
      renderDock();
    }),
    listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
      applyAppearanceToDocument(payload.appearance, payload.theme, document);
    }),
    listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, () => {
      void refreshAppState();
    }),
  ]);
  unlisteners.push(...subs);
}

installBrandGuard();
void boot();
