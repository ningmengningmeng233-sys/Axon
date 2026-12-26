/* Lucian UX/UI Prompt #008,#013,#039,#046,#047,#435,#471,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import {
  computePeriodComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  resolveUsageViewState,
} from '../shared/analytics.ts';
import {
  askConfirm,
  classifyActionableError,
  DEFAULT_HOME_MODULE_PREFS,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type CheckpointSummary,
  type CurrencyCode,
  type CustomApiPlanAuthKind,
  type CustomApiPlanConfig,
  type CustomApiPlanMode,
  type CustomApiPlanUnit,
  type CustomApiPlanView,
  type CustomPlanDeleteSource,
  type CustomPlanTestResult,
  type HomeModulePref,
  type LimitProviderStatus,
  type MonitorSnapshot,
  type RecoveryActionKind,
} from '../shared/ipc.ts';
import { animateRollingText, attachHoldToConfirm } from '../shared/ui_moments.ts';
import {
  ACTIVITY_STATUS_LABELS,
  basenameOfPath,
  byId,
  createVerticalDragSnapshot,
  domBtn,
  domEl as mk,
  edgeScrollDelta,
  evOn,
  formatBurnEta,
  formatCompactTokens,
  formatLimitWindowLabel,
  formatMoneyFromUsd,
  formatReadableMoneyFromUsd,
  formatRelativeTime,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getRateHeatColor,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
  HOME_MODULE_META,
  localTodayKey,
  normalizeHomeModules,
  reorderHomeModules,
  resolveVerticalDrag,
  resolveWorkspaceLabel,
  setAttr,
  togglePressed,
} from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { disposeHomeTrendLite, renderHomeTrendLite } from './home_trend_lite.ts';
import {
  buildHeatmapModel,
  countCombinedUndoableCheckpoints,
  formatActivityTime,
  formatHeroTokens,
  groupActivitiesFallback,
  LIMIT_PROVIDER_CATALOG,
  parseUnifiedDiffLines,
  selectDiskFallbackCheckpoints,
} from './logic.ts';
import {
  buttonById,
  commit,
  confirmUndo,
  fail,
  failMsg,
  isStale,
  isUsagePeriodKey,
  mkBtn,
  mkBusyBtn,
  onClick,
  openHub,
  openSetGroup,
  openTrends,
  refresh,
  refreshAll,
  regHome,
  renderSub,
  renderTechErrorBox,
  renderToolboxes,
  runSnap,
  selectById,
  setTxt,
  toast,
  TOOL_LABELS,
  withAnalytics,
  type PanelCtx,
  appSnap,
  curCur,
  curPer,
  curView,
  monSnap,
  setCurCur,
  setCurPer,
  setMonSnap,
} from './ctx.ts';

const CP_PATHS = ['remaining_path', 'total_path', 'used_path', 'used_percent_path', 'reset_at_path', 'plan_name_path'] as const;
const LOCAL_CONSOLE_RE = /^http:\/\/(?:127\.0\.0\.1|localhost)(?::\d+)?(?:\/|$)/i;
export const OPENDESIGN_DASHBOARD_URL = 'https://open-design.ai/cloud/dashboard';
const normMode = (v: string): CustomApiPlanMode => (v === 'json' || v === 'browser_push' ? v : 'auto');
const normMethod = (v: string): 'GET' | 'POST' => (v === 'POST' ? 'POST' : 'GET');
const normAuth = (v: string): CustomApiPlanAuthKind => (v === 'header' || v === 'cookie' || v === 'none' ? v : 'bearer');
const normUnit = (v: string): CustomApiPlanUnit =>
  v === 'percent' || v === 'usd' || v === 'cny' || v === 'credits' || v === 'times' ? v : 'auto';

export function isSafeConsoleUrl(url: string | null | undefined): url is string {
  if (typeof url !== 'string') return false;
  const u = url.trim();
  if (!u || u.length > 512 || /[\s\u0000-\u001f\u007f]/.test(u)) return false;
  if (!/^https:\/\//i.test(u) && !LOCAL_CONSOLE_RE.test(u)) return false;
  try {
    const p = new URL(u);
    return Boolean(p.hostname) && !p.username && !p.password;
  } catch {
    return false;
  }
}

export type CustomPlanPresetId = 'siliconflow' | 'newapi';
export function applyCustomPlanPreset(preset: CustomPlanPresetId): {
  draft: CustomApiPlanConfig;
  urlPlaceholder: string;
  focus: 'secret' | 'url';
} {
  const draft = createEmptyCustomPlan();
  if (preset === 'siliconflow') {
    draft.label = '硅基流动';
    draft.endpoint_url = 'https://api.siliconflow.cn';
    draft.unit = 'cny';
    return { draft, urlPlaceholder: '', focus: 'secret' };
  }
  return { draft, urlPlaceholder: '填中转站网址（如 https://relay.example.com）', focus: 'url' };
}

export function createEmptyCustomPlan(): CustomApiPlanConfig {
  return {
    id: '', label: '', mode: 'auto', endpoint_url: '', http_method: 'GET', auth_kind: 'bearer',
    auth_header: null, extra_headers: {}, request_body: null, plan_name_path: null, used_path: null,
    remaining_path: null, total_path: null, used_percent_path: null, reset_at_path: null,
    window_label: null, unit: 'auto', scale_divisor: null, enabled: true,
  };
}

export function buildCustomPlanId(label: string, endpointUrl: string, existingIds?: ReadonlySet<string>): string {
  let host = '';
  try { if (endpointUrl.trim()) host = new URL(endpointUrl.trim()).hostname.replace(/^www\./, '').split('.')[0] ?? ''; } catch {}
  const raw = (label || host || 'custom').toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 34);
  const base = `plan-${raw || Date.now().toString(36)}`;
  if (!existingIds?.has(base)) return base;
  let i = 2;
  while (existingIds.has(`${base.slice(0, 44)}-${i}`)) i += 1;
  return `${base.slice(0, 44)}-${i}`;
}

export function applyTestResultToDraft(
  current: CustomApiPlanConfig,
  res: CustomPlanTestResult,
): { draft: CustomApiPlanConfig; autoSwitchedJson: boolean } {
  const next: CustomApiPlanConfig = { ...current, extra_headers: { ...current.extra_headers } };
  const d = res.parsed_draft;
  if (d) {
    if (!next.label.trim() && d.suggested_label) next.label = d.suggested_label;
    next.endpoint_url = d.endpoint_url;
    next.http_method = normMethod(d.http_method);
    next.auth_kind = normAuth(d.auth_kind);
    next.auth_header = d.auth_header;
    next.extra_headers = { ...d.extra_headers };
    next.request_body = d.request_body;
  }
  let autoSwitchedJson = false;
  const df = res.detected_fields;
  if (df) {
    for (const k of CP_PATHS) if (!next[k] && df[k]) next[k] = df[k];
    if (next.unit === 'auto' && df.unit && df.unit !== 'auto') next.unit = normUnit(df.unit);
    if (!res.ok && next.mode === 'auto' && (df.remaining_path || df.used_percent_path || (df.used_path && df.total_path))) {
      next.mode = 'json';
      autoSwitchedJson = true;
    }
  }
  return { draft: next, autoSwitchedJson };
}

export function initHomeCards(ctx: PanelCtx): void {
  const { modulesFlow, heroTokens, s } = ctx;
  const heatmapWrap = byId('heatmap-wrap');
  const heatmapTip = byId('heatmap-tip');
  const selCurrency = selectById('sel-currency');

  let monitorHydrated = false;
  let expandedClientId: string | null = null;
  let expandedSessionId: string | null = null;
  let expandedCredProviderId: string | null = null;
  let homeTrendDirty = false;
  let credsDirty = false;
  let credsWrapRef: HTMLElement | null = null;
  let credsCatalogSig = '';
  interface LimitCredRowNodes {
    box: HTMLElement;
    statusTag: HTMLElement;
    form: HTMLElement | null;
    secretInput: HTMLInputElement | null;
    baseUrlInput: HTMLInputElement | null;
  }
  const credsRows = new Map<string, LimitCredRowNodes>();
  let drawerObserver: MutationObserver | null = null;
  let dragActive = false;
  let currencyReqSeq = 0;
  let monitorScanInFlight = false;
  let sessionsStageHoldDisposers: Array<() => void> = [];

  const isSettingsDrawerHidden = (): boolean => {
    const drawer = byId('settings-drawer');
    return Boolean(drawer && drawer.hidden);
  };

  const isHeatmapHidden = (): boolean => {
    if (s.mods.some((m) => m.id === 'heatmap' && !m.visible)) return true;
    const card = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="heatmap"]');
    return Boolean(card?.hidden);
  };

  const disposeSessionsStageHolds = () => {
    for (const fn of sessionsStageHoldDisposers) {
      try { fn(); } catch {}
    }
    sessionsStageHoldDisposers = [];
  };

  const applyHomeModulesLayout = (prefs: ReadonlyArray<HomeModulePref>) => {
    s.mods = normalizeHomeModules(prefs);
    const visibleCount = s.mods.filter((m) => m.visible).length;
    setTxt('summary-modules', `${visibleCount}/${s.mods.length} 显示`);
    for (const pref of s.mods) {
      const card = modulesFlow.querySelector<HTMLElement>(`.home-card[data-module-id="${pref.id}"]`);
      if (!card) continue;
      card.hidden = !pref.visible;
      modulesFlow.append(card);
    }
    const webquotaCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="webquota"]');
    if (webquotaCard) {
      webquotaCard.hidden = false;
      const limitsCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="limits"]');
      if (limitsCard && limitsCard.nextSibling) modulesFlow.insertBefore(webquotaCard, limitsCard.nextSibling);
      else if (limitsCard) modulesFlow.append(webquotaCard);
      else modulesFlow.prepend(webquotaCard);
    }
    const toolboxCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="toolbox"]');
    if (toolboxCard) {
      toolboxCard.hidden = false;
      if (webquotaCard && webquotaCard.nextSibling) modulesFlow.insertBefore(toolboxCard, webquotaCard.nextSibling);
      else if (webquotaCard) modulesFlow.append(toolboxCard);
      else modulesFlow.prepend(toolboxCard);
    }
    if (homeTrendDirty && !isHeatmapHidden()) paintHomeTrend();
  };

  const persistModulePrefs = (next: HomeModulePref[]) => {
    applyHomeModulesLayout(next);
    renderModulePrefsList();
    if (!isTauriRuntime()) return;
    runSnap(ipc.updateMonitorConfig({ home_modules: next }), undefined, '保存模块布局失败');
  };

  const renderModulePrefsList = () => {
    const list = byId('module-pref-list');
    if (!list || dragActive) return;
    list.replaceChildren();
    s.mods.forEach((pref, idx) => {
      const meta = HOME_MODULE_META.find((m) => m.id === pref.id);
      const row = mk('div', `module-pref-row${pref.visible ? '' : ' is-hidden'}`);
      row.dataset.moduleId = pref.id;

      const handle = mk('span', 'module-drag-handle', '⋮⋮');
      handle.title = '按住上下拖拽排序';

      const cb = mk('input');
      cb.type = 'checkbox';
      cb.checked = pref.visible;
      cb.title = `显示或隐藏「${meta?.label ?? pref.id}」`;
      evOn(cb, 'change', () => {
        const next = s.mods.map((item) => (item.id === pref.id ? { ...item, visible: cb.checked } : item));
        if (next.every((item) => !item.visible)) {
          cb.checked = true;
          toast('至少保留 1 个首页模块可见');
          return;
        }
        persistModulePrefs(next);
      });

      const label = mk('span', 'module-pref-label', meta?.label ?? pref.id);
      label.title = meta?.desc ?? '';

      const upBtn = mkBtn('micro-btn', '↑', idx === 0);
      upBtn.title = '上移';
      evOn(upBtn, 'click', () => {
        const next = [...s.mods];
        const [item] = next.splice(idx, 1);
        next.splice(idx - 1, 0, item);
        persistModulePrefs(next);
      });

      const downBtn = mkBtn('micro-btn', '↓', idx === s.mods.length - 1);
      downBtn.title = '下移';
      evOn(downBtn, 'click', () => {
        const next = [...s.mods];
        const [item] = next.splice(idx, 1);
        next.splice(idx + 1, 0, item);
        persistModulePrefs(next);
      });

      evOn(handle, 'pointerdown', (ev) => {
        if (ev.button !== 0) return;
        ev.preventDefault();
        const rows = Array.from(list.querySelectorAll<HTMLElement>('.module-pref-row'));
        const metrics = rows.map((el) => {
          const rect = el.getBoundingClientRect();
          return { id: el.dataset.moduleId ?? '', top: rect.top, height: rect.height };
        });
        const snapshot = createVerticalDragSnapshot(metrics, pref.id, ev.clientY - row.getBoundingClientRect().top);
        if (snapshot.sourceIndex < 0) return;

        dragActive = true;
        list.classList.add('drag-active');
        row.classList.add('dragging');
        handle.setPointerCapture(ev.pointerId);
        const startY = ev.clientY;
        let lastOrder = snapshot.rows.map((r) => r.id);
        const scroller = byId('settings-drawer-body');

        const onMove = (moveEv: PointerEvent) => {
          const dy = moveEv.clientY - startY;
          row.style.setProperty('--drag-y', `${dy}px`);
          const res = resolveVerticalDrag(snapshot, dy);
          lastOrder = res.order;
          rows.forEach((el, rIdx) => {
            if (rIdx !== snapshot.sourceIndex) el.style.setProperty('--drag-shift', `${res.shifts[rIdx] ?? 0}px`);
          });
          if (scroller) {
            const box = scroller.getBoundingClientRect();
            const delta = edgeScrollDelta({ pointerY: moveEv.clientY, top: box.top, bottom: box.bottom });
            if (delta !== 0) scroller.scrollTop += delta;
          }
        };

        const cleanup = () => {
          dragActive = false;
          list.classList.remove('drag-active');
          row.classList.remove('dragging');
          rows.forEach((el) => {
            el.style.removeProperty('--drag-y');
            el.style.removeProperty('--drag-shift');
          });
          handle.removeEventListener('pointermove', onMove);
          handle.removeEventListener('pointerup', onUp);
          handle.removeEventListener('pointercancel', onUp);
          persistModulePrefs(reorderHomeModules(s.mods, lastOrder));
        };

        const onUp = () => cleanup();
        evOn(handle, 'pointermove', onMove);
        evOn(handle, 'pointerup', onUp);
        evOn(handle, 'pointercancel', onUp);
      });

      row.append(handle, cb, label, upBtn, downBtn);
      list.append(row);
    });
  };

  onClick('btn-reset-modules', () => {
    persistModulePrefs(DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m })));
    toast('已恢复默认模块排序');
  });

  const renderHeatmap = () => {
    if (!heatmapWrap) return;
    const cols = 22;
    const cell = 12;
    const gap = 3;
    const pitch = cell + gap;
    const width = cols * cell + (cols - 1) * gap;
    const gridH = 7 * cell + 6 * gap;
    const totalH = gridH + 17;
    const source = monSnap.daily_history.length > 0 ? monSnap.daily_history : (s.tok?.heatmap ?? []);
    const today = monSnap.periods.today;
    const model = buildHeatmapModel(source, cols, {
      date: localTodayKey(),
      tokens: today?.total_tokens ?? 0,
      costUsd: today?.cost_usd ?? 0,
      calls: today?.message_count ?? 0,
    });
    if (heatmapTip) heatmapTip.hidden = true;
    setTxt('heatmap-meta', model.activeDays > 0 ? `近 22 周 · ${model.activeDays} 天活跃` : '近 22 周 · 暂无活跃');

    const rects = model.cells
      .map(
        (c) =>
          `<rect class="heat lvl-${c.level}" x="${c.col * pitch}" y="${c.row * pitch}" width="${cell}" height="${cell}" rx="2.5" data-date="${c.date}" data-tok="${c.tokens}" data-cost="${c.costUsd}" data-calls="${c.calls}"></rect>`,
      )
      .join('');
    const labels = model.months
      .map((m) => `<text class="heat-month" x="${m.col * pitch}" y="${gridH + 14}">${m.label}</text>`)
      .join('');
    const defs =
      '<defs><filter id="homeHeatGlow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="2.2" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>';
    heatmapWrap.innerHTML = `<svg class="heatmap-svg" viewBox="0 0 ${width} ${totalH}" aria-label="22 周活跃热力图">${defs}${rects}${labels}</svg>`;
  };

  evOn(heatmapWrap, 'pointermove', (ev) => {
    if (!heatmapTip) return;
    const target = ev.target;
    if (!(target instanceof SVGElement) || !target.classList.contains('heat')) {
      heatmapTip.hidden = true;
      return;
    }
    const date = target.dataset.date ?? '';
    const tok = Number(target.dataset.tok || 0);
    const cost = Number(target.dataset.cost || 0);
    const calls = Number(target.dataset.calls || 0);
    const moneyText = cost > 0 ? ` · ${formatMoneyFromUsd(cost, curCur, monSnap.usd_to_cny)}` : '';
    heatmapTip.textContent =
      tok > 0 || calls > 0 || cost > 0 ? `${date} · ${formatCompactTokens(tok)} 字数${moneyText} · ${calls}次` : `${date} · 无用量`;
    heatmapTip.hidden = false;
    const { offsetWidth: w, offsetHeight: h } = heatmapTip;
    const x = Math.max(10, Math.min(window.innerWidth - w - 10, ev.clientX - w / 2));
    const y = ev.clientY > h + 18 ? ev.clientY - h - 8 : Math.max(8, Math.min(ev.clientY + 12, window.innerHeight - h - 8));
    heatmapTip.style.left = `${x}px`;
    heatmapTip.style.top = `${y}px`;
  });
  evOn(heatmapWrap, 'pointerleave', () => {
    if (heatmapTip) heatmapTip.hidden = true;
  });

  const executeRecoveryAction = async (kind: RecoveryActionKind, providerId?: string) => {
    if (!isTauriRuntime()) return toast('预览模式暂不支持该修复操作');
    const handlers: Partial<Record<RecoveryActionKind, () => Promise<void> | void>> = {
      fast_scan_30d: async () => {
        renderMonitorSnapshot(await ipc.setMonitorFastScanMode(true));
        toast('已开启极速近 30 天扫描模式');
      },
      clear_scan_cache: async () => {
        renderMonitorSnapshot(await ipc.clearTokscaleCache());
        toast('已清理扫描缓存并完成重扫');
      },
      retry_scan: () => triggerForceScan(),
      retry_request: () => triggerForceScan(),
      retry_limit: async () => {
        setMonSnap({ ...monSnap, limits: await ipc.refreshLimits(providerId ?? null) });
        renderLimitsCard();
        renderLimitCredsList();
        toast('已完成套餐额度重测');
      },
      mute_limit_provider: async () => {
        if (!providerId) return;
        const snap = await ipc.muteLimitProvider(providerId, true);
        if (appSnap?.config.monitor) {
          const prev = appSnap.config.monitor.muted_limit_providers ?? [];
          if (!prev.includes(providerId)) appSnap.config.monitor.muted_limit_providers = [...prev, providerId];
        }
        renderMonitorSnapshot(snap);
        toast('已暂不提醒该套餐额度告警');
      },
      open_hub_wizard: () => openHub('home'),
      open_limit_config: () => openSetGroup('monitor'),
      open_net_diag: () => openSetGroup('bridge'),
    };
    try {
      await handlers[kind]?.();
    } catch (err) {
      failMsg('执行修复操作失败')(err);
    }
  };

  const renderMonitorStatusBar = () => {
    const currentMonitor = monSnap;
    const bar = byId('monitor-status-bar');
    const retryBtn = buttonById('btn-monitor-retry');
    const actEl = byId('monitor-status-actions');
    const refreshBtn = buttonById('btn-refresh-monitor');
    const scanBadge = byId('title-scan-indicator');
    if (refreshBtn) refreshBtn.classList.toggle('is-refreshing', currentMonitor.loading);
    if (scanBadge) {
      scanBadge.hidden = !currentMonitor.loading;
      scanBadge.title = currentMonitor.tokscale_available
        ? '正在后台扫描本机 AI 工具与套餐额度…'
        : '正在自动下载并校验全机 AI 扫描引擎，完成后立即开扫…';
    }
    if (!bar) return;
    if (curView === 'webquota') {
      bar.hidden = true;
      return;
    }

    if (!isTauriRuntime()) {
      if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
      bar.hidden = false;
      bar.className = 'monitor-status-bar';
      setTxt('monitor-status-text', '静态浏览器预览模式（连接桌面内核后显示本机实扫数据）');
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    if (currentMonitor.loading) {
      if (!currentMonitor.last_error) {
        bar.hidden = true;
        bar.className = 'monitor-status-bar';
        if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
        if (retryBtn) retryBtn.hidden = true;
      }
      return;
    }
    if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
    const hasCachedTotals = Boolean(currentMonitor.periods?.today?.total_tokens || currentMonitor.daily_history?.length);
    const engineMissingAfterBoot = monitorHydrated && !currentMonitor.tokscale_available && !hasCachedTotals;
    if (currentMonitor.last_error || engineMissingAfterBoot) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-offline';
      const txtEl = byId('monitor-status-text');
      if (currentMonitor.last_error) {
        const hint = classifyActionableError(currentMonitor.last_error, 'scan');
        if (txtEl) renderTechErrorBox(txtEl, hint.title, hint.detail);
        if (actEl && hint.actions.length > 0) {
          actEl.hidden = false;
          for (const act of hint.actions) {
            actEl.append(mkBusyBtn(act.label, Boolean(act.primary), () => executeRecoveryAction(act.kind), actEl));
          }
        }
        if (retryBtn) retryBtn.hidden = true;
      } else {
        if (txtEl) txtEl.textContent = '本机 AI 扫描引擎尚未就绪，请点击右侧重试';
        if (retryBtn) retryBtn.hidden = false;
      }
      return;
    }
    if (currentMonitor.scan_fallback_note) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-fallback-note';
      setTxt('monitor-status-text', currentMonitor.scan_fallback_note);
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    bar.hidden = true;
  };

  const syncCurrencyToggle = () => {
    const wrap = byId('btn-toggle-currency');
    if (wrap) {
      wrap.querySelectorAll<HTMLButtonElement>('[data-currency]').forEach((btn) => {
        const on = btn.dataset.currency === curCur;
        btn.classList.toggle('active', on);
        setAttr(btn, 'aria-pressed', String(on));
      });
    }
    if (selCurrency) selCurrency.value = curCur;
  };

  const renderOverviewCard = () => {
    const viewState = resolveUsageViewState(monSnap, curPer);
    const stats = monSnap.periods[curPer] ?? monSnap.periods.today;
    const mcpScope = s.tok?.today;
    const totalTokens =
      viewState.kind === 'ready' || viewState.kind === 'error_with_snapshot' || viewState.kind === 'loading'
        ? (stats.total_tokens > 0 ? stats.total_tokens : (curPer === 'today' ? (mcpScope?.total_tokens ?? 0) : 0))
        : 0;
    const savedTokens = monSnap.kpis.lingoball_saved_tokens || (mcpScope?.saved_tokens ?? 0);
    const mcpCalls = monSnap.kpis.lingoball_calls || (mcpScope?.call_count ?? 0);
    const rate = Math.round(s.tok?.rate_tok_per_min ?? 0);

    const refreshBtn = buttonById('btn-refresh-monitor');
    if (refreshBtn) refreshBtn.disabled = monSnap.loading;

    const mainRow = byId('overview-main-row');
    const subMeta = byId('hero-sub-meta');
    const emptyBox = byId('overview-empty-state');
    const snapTimeEl = byId('hero-snapshot-time');

    if (snapTimeEl) {
      snapTimeEl.replaceChildren();
      if (viewState.kind === 'error_with_snapshot') {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-stale';
        const d = new Date(viewState.lastScanMs);
        const stamp = viewState.lastScanMs > 0
          ? `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`
          : '上次快照';
        snapTimeEl.append(mk('span', undefined, `上次采集于 ${stamp} · 本次刷新失败`));
        const rescanBtn = mkBtn('mini-link', '重新扫描');
        evOn(rescanBtn, 'click', () => triggerForceScan());
        snapTimeEl.append(rescanBtn);
      } else if (viewState.kind === 'loading' && viewState.hasSnapshot) {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-updating';
        snapTimeEl.textContent = '数据更新中…';
      } else {
        snapTimeEl.hidden = true;
      }
    }

    const showEmptyOnly =
      viewState.kind === 'uncollected' ||
      viewState.kind === 'error_no_snapshot' ||
      (viewState.kind === 'loading' && !viewState.hasSnapshot);

    if (mainRow) mainRow.hidden = showEmptyOnly;
    if (subMeta) subMeta.hidden = showEmptyOnly;

    if (emptyBox) {
      emptyBox.replaceChildren();
      emptyBox.hidden = !showEmptyOnly;
      if (viewState.kind === 'uncollected') {
        emptyBox.append(mk('span', 'overview-empty-msg', '尚未采集本机 AI 用量，首次扫描后将展示各应用用量与费用'));
        const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
        evOn(scanBtn, 'click', () => triggerForceScan());
        emptyBox.append(scanBtn);
      } else if (viewState.kind === 'loading' && !viewState.hasSnapshot) {
        emptyBox.append(mk('span', 'overview-empty-msg', '正在扫描本机 AI 工具与历史记录…'), mk('div', 'skeleton-line'));
      } else if (viewState.kind === 'error_no_snapshot') {
        const hint = classifyActionableError(monSnap.last_error ?? '', 'scan');
        emptyBox.append(mk('span', 'overview-empty-msg', hint.title || '暂时无法读取用量，且无历史快照'));
        const acts = mk('div', 'ctrl-actions');
        const retryBtn = mkBtn('ctrl-btn ctrl-accent', '重试');
        evOn(retryBtn, 'click', () => triggerForceScan());
        const detailBtn = mkBtn('mini-link', '查看详情');
        evOn(detailBtn, 'click', () => openSetGroup('monitor'));
        acts.append(retryBtn, detailBtn);
        emptyBox.append(acts);
      }
    }

    if (!showEmptyOnly) {
      const heroText = formatHeroTokens(totalTokens);
      animateRollingText(heroTokens, heroText);
      heroTokens.title = `${heroText} Tokens`;
      heroTokens.classList.toggle('is-long', heroText.length >= 10 && heroText.length < 13);
      heroTokens.classList.toggle('is-xl', heroText.length >= 13);
      animateRollingText(byId('hero-cost'), formatReadableMoneyFromUsd(stats.cost_usd, curCur, monSnap.usd_to_cny));

      const deltaBtn = buttonById('hero-delta-badge');
      if (deltaBtn) {
        const todayStats = monSnap.periods.today;
        const cmp = computePeriodComparison(
          monSnap.daily_history,
          curPer,
          todayStats?.total_tokens ?? 0,
          todayStats?.cost_usd ?? 0,
          localTodayKey(),
        );
        if (curPer === 'all') {
          deltaBtn.hidden = cmp.activeDays <= 0;
          deltaBtn.className = 'delta-badge is-neutral';
          deltaBtn.textContent = `日均 ${formatCompactTokens(cmp.dailyAvgTokens)}`;
          deltaBtn.title = `全量日均 ${formatMoneyFromUsd(cmp.dailyAvgCostUsd, curCur, monSnap.usd_to_cny)} · 点击进入趋势对比`;
        } else {
          const badge = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
          deltaBtn.hidden = !badge.text;
          deltaBtn.className = `delta-badge is-${badge.direction}`;
          deltaBtn.textContent = badge.text;
          deltaBtn.title = `${cmp.previousLabel}：${formatCompactTokens(cmp.previousTokens)} (${formatMoneyFromUsd(cmp.previousCostUsd, curCur, monSnap.usd_to_cny)}) · 点击查看详细对比`;
        }
      }
      const rateSourceText = monSnap.rate_source === 'live' ? '实时汇率' : monSnap.rate_source === 'cached' ? '缓存汇率' : '参考汇率';
      setTxt('hero-rate-badge', curCur === 'CNY' ? `${rateSourceText} 1$=${monSnap.usd_to_cny.toFixed(2)}¥` : 'USD 计价');
      const rateColor = getRateHeatColor(rate, document.documentElement.dataset.theme === 'light');
      const heroRateEl = byId('hero-rate');
      if (heroRateEl) {
        heroRateEl.textContent = `${formatCompactTokens(rate)} 字/分`;
        heroRateEl.style.color = rate > 0 ? rateColor : '';
      }
      const savedBadge = byId('etag-saved-badge');
      if (savedBadge) {
        savedBadge.hidden = savedTokens <= 0;
        savedBadge.textContent = savedTokens > 0 ? `${formatCompactTokens(savedTokens)} 字数` : '';
        savedBadge.title = savedTokens > 0 ? `智枢帮你省了 ${formatCompactTokens(savedTokens)} 字数` : '';
      }

      const hitPct = Math.round(Math.max(0, Math.min(1, stats.cache_hit_ratio)) * 100);
      setTxt(
        'hero-sub-meta',
        viewState.kind === 'empty_zero'
          ? `${getUsagePeriodLabel(curPer)} · 已完成采集，本周期暂无调用 · 可切换周期查看`
          : `${getUsagePeriodLabel(curPer)} · ${stats.message_count} 次调用 · 缓存命中 ${hitPct}% · 智枢 ${mcpCalls} 次`,
      );
    }

    const tr = byId('title-rate');
    if (tr) {
      tr.hidden = rate <= 0;
      tr.textContent = `${formatCompactTokens(rate)}/分`;
      tr.style.color = rate > 0 ? getRateHeatColor(rate, document.documentElement.dataset.theme === 'light') : '';
    }

    syncCurrencyToggle();
    togglePressed(document, '.period-pill[data-period]', (btn) => btn.dataset.period === curPer);
  };

  const renderLimitsCard = () => {
    const list = byId('limits-list');
    if (!list) return;
    list.replaceChildren();

    if (monSnap.loading && monSnap.limits.length === 0) {
      setTxt('limits-meta', '探测中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const cardEl = byId('card-limits');
    const mutedIds = new Set(appSnap?.config.monitor?.muted_limit_providers ?? []);
    const activeLimits = monSnap.limits.filter(
      (p) =>
        !(mutedIds.has(p.id) && p.status !== 'ok') &&
        (p.status !== 'unconfigured' || p.windows.length > 0 || Boolean(p.unavailable_reason)),
    );
    const limitsMetaEl = byId('limits-meta');
    if (limitsMetaEl) {
      limitsMetaEl.textContent = activeLimits.length > 0 ? `${activeLimits.length} 家已接入` : '未配置';
      limitsMetaEl.title = activeLimits.length > 0 ? `${activeLimits.length} 家已接入 · 按最快用完排序` : '';
    }
    if (cardEl) cardEl.classList.toggle('is-compact-empty', activeLimits.length === 0);

    if (activeLimits.length === 0) {
      const strip = mk('div', 'limits-empty-strip');
      const allowScan = appSnap?.config.monitor?.allow_third_party_cred_scan ?? true;
      strip.append(
        mk(
          'span',
          'limits-empty-txt',
          allowScan ? '暂未接入套餐额度 · 点击配置或自动探测' : '已关闭本机额度读取 · 只在自己电脑查余额，绝不上传或保存任何账号密码',
        ),
      );
      if (!allowScan && isTauriRuntime()) {
        const allowBtn = mkBtn('mini-link', '授权读取额度');
        evOn(allowBtn, 'click', () => {
          void ipc
            .updateMonitorConfig({ allow_third_party_cred_scan: true })
            .then(commit)
            .then(() => {
              toast('已授权扫描本机 AI 客户端额度');
              triggerForceScan();
            })
            .catch(fail);
        });
        strip.append(allowBtn);
      }
      const goBtn = mkBtn('mini-link', '探测 / 配置 ›');
      evOn(goBtn, 'click', () => openSetGroup('monitor'));
      strip.append(goBtn);
      list.append(strip);
      return;
    }

    for (const provider of activeLimits) {
      const card = mk('div', 'limit-provider-card');
      const head = mk('div', 'limit-provider-head');
      const left = mk('div', 'limit-provider-left');
      const icon = createBrandIconElement(provider.id, { label: provider.label, size: 18 });
      const name = mk('span', 'limit-provider-name', provider.label || getVendorLabel(provider.id));
      name.title = provider.label || provider.id;
      left.append(icon, name);
      if (provider.plan_label) left.append(mk('span', 'limit-plan-tag', provider.plan_label));
      const isPush = provider.credential_source === 'browser_push';
      if (isPush) left.append(mk('span', 'limit-plan-tag', '网页同步'));

      const isUnavail = provider.status === 'unavailable' || Boolean(provider.unavailable_reason);
      const pushTime = isPush && provider.updated_at_ms > 0 ? formatRelativeTime(provider.updated_at_ms) : '';
      const stalePush = Boolean(pushTime) && provider.status === 'ok' && Date.now() - provider.updated_at_ms > 1_800_000;
      const statusLabel = isUnavail
        ? '暂不可查'
        : stalePush
          ? '同步已过期'
          : provider.status === 'ok'
            ? '实时'
            : provider.status === 'cached'
              ? '离线缓存'
              : provider.status === 'error'
                ? '异常'
                : '未配置';
      const statusTag = mk('span', `limit-status-tag ${isUnavail || stalePush ? 'cached' : provider.status}`, statusLabel);
      const tipMsg = stalePush
        ? `同步已过期(${pushTime})，请用扩展重推`
        : provider.unavailable_reason || provider.error_message || (pushTime ? `同步于 ${pushTime}` : '');
      if (tipMsg) statusTag.title = tipMsg;
      head.append(left, statusTag);
      card.append(head);

      if (provider.windows.length === 0 && (isUnavail || provider.error_message)) {
        const rawErr = provider.error_message || provider.unavailable_reason || '这个渠道暂时查不到余额';
        const hint = classifyActionableError(rawErr, 'limits');
        const box = mk('div', 'small muted');
        if (isUnavail && !provider.error_message) {
          box.textContent = rawErr;
          box.title = rawErr;
        } else {
          renderTechErrorBox(box, hint.title, hint.detail);
        }
        card.append(box);
      } else {
        for (const win of provider.windows) {
          const item = mk('div', 'limit-window-item');
          const row = mk('div', 'limit-window-row');
          const resetInfo = win.reset_at_unix ? formatResetCountdown(win.reset_at_unix, win.reset_text) : win.reset_text;
          const shortLbl = formatLimitWindowLabel(win.label);
          const lbl = mk('span', 'limit-window-lbl', `${shortLbl} · ${resetInfo}`);
          lbl.title = `${win.label} (${resetInfo})`;
          const rem = Math.max(0, Math.min(100, Math.round(win.remaining_percent)));
          const valParts = [`余 ${rem}%`];
          if (win.balance_text) valParts.push(win.balance_text);
          const eta = formatBurnEta(win.burn_rate_per_hour, win.remaining_percent, 48, true);
          if (eta) valParts.push(eta);
          row.append(lbl, mk('span', 'limit-window-val', valParts.join(' · ')));

          const track = mk('div', 'limit-track');
          const fill = mk('div', `limit-fill ${rem <= 15 ? 'danger' : rem <= 35 ? 'warn' : 'good'}`);
          fill.style.width = `${rem}%`;
          fill.style.background = getQuotaRemainingGradient(rem, document.documentElement.dataset.theme === 'light');
          track.append(fill);
          item.append(row, track);
          card.append(item);
        }
      }
      const inlineActs = mk('div', 'limit-inline-actions');
      if (provider.windows.length === 0 && (isUnavail || provider.error_message) && isTauriRuntime()) {
        inlineActs.append(
          mkBusyBtn('重测', false, () => executeRecoveryAction('retry_limit', provider.id), inlineActs),
          mkBusyBtn('暂不提醒', false, () => executeRecoveryAction('mute_limit_provider', provider.id), inlineActs),
        );
      }
      const consoleUrl = isSafeConsoleUrl(provider.console_url) ? provider.console_url.trim() : null;
      if (consoleUrl) {
        const openBtn = mkBusyBtn('控制台', false, () => openExternalSafe(consoleUrl), inlineActs);
        openBtn.title = '打开原站控制台查看明细/充值';
        inlineActs.append(openBtn);
      }
      if (isPush) {
        const pushRevokeHint = '等待网页桥确认停采，旧扩展请在扩展内解绑';
        const rmBtn = mkBusyBtn('移除', false, async () => {
          try {
            const limits = await ipc.deleteCustomApiPlan(provider.id, { source: 'browser_push' });
            setMonSnap({ ...monSnap, limits });
            if (cpCache) cpCache = cpCache.filter((x) => !(x.plan.id === provider.id && x.plan.mode === 'browser_push'));
            renderLimitsCard();
            renderLimitCredsList();
            toast(`已移除「${provider.label || provider.id}」并停止本机接收（${pushRevokeHint}）`);
          } catch (err) { failMsg('移除失败')(err); }
        }, inlineActs);
        rmBtn.title = `停止本机接收并移除卡片（${pushRevokeHint}）`;
        inlineActs.append(rmBtn);
      }
      if (inlineActs.children.length > 0) card.append(inlineActs);
      list.append(card);
    }
  };

  const renderClientsCard = () => {
    const chipsWrap = byId('local-runtimes-chips');
    if (chipsWrap) {
      chipsWrap.replaceChildren();
      for (const rt of monSnap.local_runtimes) {
        const chip = mk('span', `runtime-chip${rt.running ? '' : ' off'}`, `${rt.label}${rt.running ? ` (${rt.loaded_models.length})` : ''}`);
        chip.title = rt.running ? `运行中模型：${rt.loaded_models.join(', ') || '已就绪'}` : `${rt.label} 未运行`;
        chipsWrap.append(chip);
      }
    }

    const list = byId('clients-list');
    if (!list) return;
    list.replaceChildren();

    if (monSnap.loading && monSnap.periods[curPer].clients.length === 0) {
      setTxt('clients-meta', '扫描中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const stats = monSnap.periods[curPer] ?? monSnap.periods.today;
    const clients = stats.clients;
    setTxt('clients-meta', `${clients.length} 个工具 · ${stats.models.length} 模型`);

    if (clients.length === 0) {
      const empty = mk('div', 'empty-card');
      empty.append(mk('span', undefined, '当前周期暂无 AI 工具调用记录'));
      const actions = mk('div', 'ctrl-actions');
      const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
      evOn(scanBtn, 'click', () => triggerForceScan());
      actions.append(scanBtn);
      empty.append(actions);
      list.append(empty);
      return;
    }

    const totalTok = Math.max(1, stats.total_tokens);
    const maxClientTok = Math.max(1, ...clients.map((c) => c.total_tokens));

    // Lucian #472 Hover-Swell Segmented Breakdown Meter
    const meterWrap = mk('div', 'cli-meter');
    const meterInfo = mk('div', 'cli-meter-info');
    const defaultMeterTxt = clients.length > 1 ? `共 ${clients.length} 款工具占比 · 悬停查看` : `${clients[0].label || getVendorLabel(clients[0].id)} · 100%`;
    meterInfo.textContent = defaultMeterTxt;
    const meterBar = mk('div', 'cli-meter-bar');
    setAttr(meterBar, 'aria-hidden', 'true');
    const segEls: HTMLElement[] = [];
    const rowEls: HTMLElement[] = [];
    const setMeterHighlight = (activeIdx: number) => {
      meterWrap.classList.toggle('is-hl', activeIdx >= 0);
      segEls.forEach((sg, k) => sg.classList.toggle('is-on', k === activeIdx));
      rowEls.forEach((rw, k) => rw.classList.toggle('is-meter-on', k === activeIdx));
      if (activeIdx < 0 || !clients[activeIdx]) {
        meterInfo.textContent = defaultMeterTxt;
        meterInfo.classList.remove('is-active');
        return;
      }
      const c = clients[activeIdx];
      const share = Math.round((c.total_tokens / totalTok) * 100);
      meterInfo.textContent = `${c.label || getVendorLabel(c.id)} · ${formatCompactTokens(c.total_tokens)} · ${formatReadableMoneyFromUsd(c.cost_usd, curCur, monSnap.usd_to_cny)} · ${share}%`;
      meterInfo.classList.add('is-active');
    };
    clients.forEach((c, idx) => {
      const seg = mk('span', 'cli-meter-seg');
      const pctRaw = (c.total_tokens / totalTok) * 100;
      seg.style.flexGrow = String(Math.max(2, pctRaw));
      seg.style.setProperty('--seg-c', getVendorColor(c.id));
      evOn(seg, 'pointerenter', () => setMeterHighlight(idx));
      segEls.push(seg);
      meterBar.append(seg);
    });
    evOn(meterBar, 'pointerleave', () => setMeterHighlight(-1));
    meterWrap.append(meterBar, meterInfo);
    list.append(meterWrap);

    clients.forEach((client, idx) => {
      const isExp = expandedClientId === client.id;
      const color = getVendorColor(client.id);
      const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
      rowEls.push(row);
      evOn(row, 'pointerenter', () => setMeterHighlight(idx));
      evOn(row, 'pointerleave', () => setMeterHighlight(-1));
      const head = mk('div', 'bd-head');
      const left = mk('div', 'bd-name');
      const icon = createBrandIconElement(client.id, { label: client.label, size: 20 });
      const labelEl = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
      labelEl.title = `${client.label} (${client.id}) · 来源: ${client.source}`;
      left.append(icon, labelEl);
      if (client.models.length > 0) left.append(mk('span', 'bd-raw', `${client.models.length}模型`));

      const pct = Math.round((client.total_tokens / totalTok) * 100);
      const metrics = mk('div', 'bd-metrics');
      metrics.append(
        mk('span', 'bd-val', formatCompactTokens(client.total_tokens)),
        mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(client.cost_usd, curCur, monSnap.usd_to_cny)} · ${pct}%`),
      );
      head.append(left, metrics);

      const bar = mk('div', 'bar');
      const fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.03, client.total_tokens / maxClientTok)));
      fill.style.background = getUsageIntensityGradient(
        client.total_tokens / totalTok,
        document.documentElement.dataset.theme === 'light',
        client.total_tokens,
        curPer,
      );
      bar.append(fill);

      const acc = mk('div', 'row-accordion');
      const inner = mk('div', 'row-accordion-inner');
      const content = mk('div', 'acc-content');

      if (isExp) {
        withAnalytics(({ appendTokenSplitRail, renderModelSubRows }) => {
          if (!content.isConnected) return;
          content.replaceChildren();
          appendTokenSplitRail(content, color, computeToolTokenSplit(client));
          renderModelSubRows(
            content,
            client.models,
            curCur,
            monSnap.usd_to_cny,
            8,
            (model) =>
              `${model.provider} / ${model.model} | 输入 ${formatHeroTokens(model.input_tokens)} · 输出 ${formatHeroTokens(model.output_tokens)} · 缓存 ${formatHeroTokens(model.cache_read_tokens)}`,
            true,
          );
        });
      }

      inner.append(content);
      acc.append(inner);
      row.append(head, bar, acc);
      evOn(row, 'click', () => {
        expandedClientId = expandedClientId === client.id ? null : client.id;
        renderClientsCard();
      });
      list.append(row);
    });
  };

  const executeTimedUndo = async (mins: 5 | 15, skipConfirm = false) => {
    const undo = countCombinedUndoableCheckpoints(appSnap?.recent_activities ?? [], s.cps);
    const cnt = mins === 5 ? undo.m5 : undo.m15;
    if (cnt <= 0) return toast(`最近 ${mins} 分钟内没有可恢复的改动`);
    if (
      !skipConfirm &&
      !(await askConfirm(`确定要撤回最近 ${mins} 分钟内的全部 AI 改动吗？当前文件里的新改动会被恢复为修改前版本。`, '确认撤回'))
    ) {
      return;
    }
    try {
      const restored = await ipc.undoCheckpoint(undefined, mins);
      toast(`已撤回 ${restored.length} 项改动`);
      await refreshAll();
    } catch (err) {
      fail(err);
    }
  };

  const mkSessionRow = (titleText: string, titleAttr: string, subText: string, subAttr: string, btnEl: HTMLElement | null, exp?: boolean) => {
    const card = mk('div', `session-card${exp ? ' expanded' : ''}`);
    const head = mk('div', 'session-head');
    const main = mk('div', 'session-main');
    const tEl = mk('span', 'session-title', titleText);
    if (titleAttr) tEl.title = titleAttr;
    const sEl = mk('span', 'session-sub', subText);
    if (subAttr) sEl.title = subAttr;
    main.append(tEl, sEl);
    const acts = mk('div', 'session-actions');
    if (btnEl) acts.append(btnEl);
    head.append(main, acts);
    card.append(head);
    return { card, head };
  };

  const refreshAllLimits = (okMsg: string, errMsg: string) => {
    const limSeq = ++s.lSeq;
    const reqWsId = appSnap?.active_workspace_id ?? '';
    void ipc.refreshLimits(null).then((limits) => {
      if (limSeq !== s.lSeq || isStale(reqWsId)) return;
      setMonSnap({ ...monSnap, limits });
      renderLimitsCard();
      renderLimitCredsList();
      toast(okMsg);
    }).catch(failMsg(errMsg));
  };

  const renderSessionsCard = () => {
    const rawEvents = appSnap?.recent_activities ?? [];
    const groups = s.sess.length > 0 ? s.sess : groupActivitiesFallback(rawEvents, appSnap?.active_workspace_id ?? '');

    const undoneIds = new Set(s.cps.filter((c) => c.undone).map((c) => c.id));
    const undo = countCombinedUndoableCheckpoints(rawEvents, s.cps);
    const coveredCpIds = new Set<string>();
    for (const g of groups) {
      for (const id of g.checkpoint_ids) coveredCpIds.add(id);
      for (const ev of g.events) {
        if (ev.checkpoint_id) coveredCpIds.add(ev.checkpoint_id);
      }
    }
    const diskFallback = selectDiskFallbackCheckpoints(s.cps, coveredCpIds);

    setTxt(
      'sessions-meta',
      groups.length > 0 ? `${groups.length} 组` : diskFallback.length > 0 ? `${diskFallback.length} 条可还原` : '0 组',
    );
    setTxt('btn-undo-5m', undo.m5 ? `撤回 5m (${undo.m5})` : '撤回 5m');
    setTxt('btn-undo-15m', undo.m15 ? `15m (${undo.m15})` : '15m');
    const b5 = buttonById('btn-undo-5m');
    const b15 = buttonById('btn-undo-15m');
    if (b5) b5.dataset.holdBypass = undo.m5 <= 0 ? '1' : '0';
    if (b15) b15.dataset.holdBypass = undo.m15 <= 0 ? '1' : '0';

    const populateSessionsList = (list: HTMLElement | null, maxGroups: number) => {
      if (!list) return;
      list.replaceChildren();
      if (groups.length === 0 && diskFallback.length === 0) {
        list.append(mk('div', 'empty-quiet', '暂无远端会话记录 · 连上 AI 后自动按任务归组'));
        return;
      }

      for (const group of groups.slice(0, maxGroups)) {
        const isExp = expandedSessionId === group.session_id;
        const activeCpIds = group.checkpoint_ids.filter((id) => !undoneIds.has(id));
        const rbBtn = group.checkpoint_ids.length > 0
          ? domBtn('micro-btn', activeCpIds.length > 0 ? `整段撤回 (${activeCpIds.length})` : '已整段撤回', (ev) =>
              void confirmUndo(
                ev,
                `确定要一次撤回这 ${activeCpIds.length} 处改动，把文件恢复到操作前的样子吗？`,
                '确认撤回',
                async () => {
                  const res = await ipc.rollbackSession(activeCpIds);
                  toast(res.errors.length > 0
                    ? `已撤回 ${res.restored} 处，${res.errors.length} 项失败：${formatIpcError(res.errors[0])}`
                    : `已整段撤回 ${res.restored} 处改动`);
                },
                '整段撤回失败',
              ), activeCpIds.length === 0)
          : null;
        const wsLabel = resolveWorkspaceLabel(group.workspace_id, appSnap);
        const timeRange = `${formatActivityTime(group.started_at_ms, true)}–${formatActivityTime(group.ended_at_ms, true)}`;
        const filesSummary = group.files_touched.length > 0 ? ` · ${group.files_touched.slice(0, 2).map(basenameOfPath).join(', ')}` : '';
        const { card, head } = mkSessionRow(
          `${wsLabel} · ${group.total_steps} 步${group.mutating_steps > 0 ? ` (${group.mutating_steps} 处改动)` : ''}`,
          [wsLabel, ...group.files_touched].join('\n'),
          `${timeRange}${filesSummary}${group.failed_steps > 0 ? ` · ${group.failed_steps} 失败` : ''}`,
          group.files_touched.join(', '),
          rbBtn,
          isExp,
        );
        evOn(head, 'click', () => {
          expandedSessionId = expandedSessionId === group.session_id ? null : group.session_id;
          renderSessionsCard();
        });

        const acc = mk('div', 'row-accordion');
        const inner = mk('div', 'row-accordion-inner');
        const content = mk('div', 'acc-content');

        for (const step of group.events) {
          const stepEl = mk('div', 'session-step');
          const stepHead = mk('div', 'session-step-head');
          stepHead.append(
            mk('span', undefined, `${TOOL_LABELS[step.tool] ?? step.tool} · ${ACTIVITY_STATUS_LABELS[step.status] ?? step.status} · ${formatActivityTime(step.ts_unix_ms)}`),
          );
          if (step.checkpoint_id) {
            const cid = step.checkpoint_id;
            const isUndone = undoneIds.has(cid);
            const undoStep = mkBtn('micro-btn', isUndone ? '已还原' : '撤销', isUndone);
            evOn(undoStep, 'click', (ev) =>
              void confirmUndo(
                ev,
                '确定要把这步改动恢复到修改前的样子吗？当前文件里的新改动会被覆盖。',
                '确认撤回',
                async () => {
                  const restored = await ipc.undoCheckpoint(cid);
                  toast(`已撤销 ${restored.length} 个文件改动`);
                },
                '撤销失败',
              ),
            );
            stepHead.append(undoStep);
          }
          const sumEl = mk('div', 'small', step.summary);
          sumEl.title = step.summary;
          stepEl.append(stepHead, sumEl);

          if (step.diff_preview) {
            const diffBox = mk('div', 'diff-box');
            for (const dl of parseUnifiedDiffLines(step.diff_preview).slice(0, 12)) {
              diffBox.append(mk('div', `diff-line diff-${dl.kind}`, dl.text));
            }
            stepEl.append(diffBox);
          }
          content.append(stepEl);
        }

        inner.append(content);
        acc.append(inner);
        card.append(head, acc);
        list.append(card);
      }

      if (diskFallback.length > 0) {
        if (groups.length > 0) list.append(mk('div', 'sessions-section-sep', '本机文件改前备份（可随时还原）'));
        for (const cp of diskFallback.slice(0, Math.max(5, maxGroups))) {
          const opLabel = cp.op === 'delete' ? '删掉的' : cp.op === 'move' ? '移动的' : '改过的';
          const { card } = mkSessionRow(
            `${opLabel} ${cp.target_name}`,
            cp.target_path,
            `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ' · 来自本机备份'}`,
            '',
            domBtn('micro-btn', cp.undone ? '已还原' : '还原', (ev) =>
              void confirmUndo(ev, `确定要把「${cp.target_name}」恢复到 AI 改之前的样子吗？当前文件里的新改动会被覆盖。`, '确认还原', async () => {
                await ipc.undoCheckpoint(cp.id);
                toast(`已还原「${cp.target_name}」`);
              }, '还原失败'), cp.undone),
          );
          list.append(card);
        }
      }
    };

    populateSessionsList(byId('sessions-list'), 6);

    const sessionsStage = byId('panel-sessions-view');
    if (sessionsStage) {
      disposeSessionsStageHolds();
    }
    if (sessionsStage && curView === 'sessions') {
      sessionsStage.replaceChildren();
      const tb = mk('div', 'subview-toolbar');
      const summaryText = groups.length > 0
        ? `远端会话与评估 · ${groups.length} 组`
        : diskFallback.length > 0
          ? `本机备份还原 · ${diskFallback.length} 条`
          : '远端会话与评估 · 0 组';
      const acts = mk('div', 'card-toolbar-actions');
      for (const mins of [5, 15] as const) {
        const count = mins === 5 ? undo.m5 : undo.m15;
        const b = mkBtn('micro-btn', count ? `撤回 ${mins}m (${count})` : `撤回 ${mins}m`);
        b.dataset.holdBypass = count <= 0 ? '1' : '0';
        sessionsStageHoldDisposers.push(
          attachHoldToConfirm(b, {
            durationMs: 700,
            holdLabel: '长按以撤回',
            onConfirm: () => executeTimedUndo(mins, true),
          }),
        );
        acts.append(b);
      }
      tb.append(mk('span', 'micro-label', summaryText), acts);
      const fullList = mk('div', 'sessions-list');
      populateSessionsList(fullList, 24);
      sessionsStage.append(tb, fullList);
    }
  };

  const getCredSourceLabel = (live: LimitProviderStatus | undefined): string =>
    live?.credential_source === 'local_auto'
      ? '本地探测'
      : live?.credential_source === 'imported'
        ? '已导入'
        : live?.credential_source === 'manual'
          ? '已配置'
          : '未配置';

  const closeCredForm = (nodes: LimitCredRowNodes) => {
    if (nodes.secretInput) nodes.secretInput.value = '';
    if (nodes.baseUrlInput) nodes.baseUrlInput.value = '';
    if (nodes.form) {
      nodes.form.remove();
      nodes.form = null;
    }
    nodes.secretInput = null;
    nodes.baseUrlInput = null;
  };

  const openCredForm = (item: (typeof LIMIT_PROVIDER_CATALOG)[number], nodes: LimitCredRowNodes) => {
    if (nodes.form) return;
    const form = mk('div', 'limit-cred-form');
    const secretInput = mk('input');
    secretInput.type = 'password';
    secretInput.placeholder = item.placeholder;
    const baseUrlStorageKey = `lingohub.v2.limitBaseUrl.${item.id}`;
    let baseUrlInput: HTMLInputElement | null = null;
    if (item.needsBaseUrl) {
      baseUrlInput = mk('input');
      baseUrlInput.type = 'text';
      baseUrlInput.placeholder = '接口网址（如 https://api.example.com）';
      try { baseUrlInput.value = localStorage.getItem(baseUrlStorageKey) ?? ''; } catch {}
      form.append(baseUrlInput);
    }
    form.append(secretInput);

    const updateCred = (secret: string, baseUrl: string | null, okMsg: string, errMsg: string) =>
      void ipc.setLimitCredential(item.id, secret, baseUrl).then((limits) => {
        if (nodes.secretInput) nodes.secretInput.value = '';
        setMonSnap({ ...monSnap, limits });
        renderLimitsCard();
        renderLimitCredsList();
        toast(okMsg);
      }).catch(failMsg(errMsg));
    const row = mk('div', 'row-actions');
    row.append(
      domBtn('btn-pri', '加密保存', () => {
        const secret = secretInput.value.trim();
        if (!secret) { toast('请先输入凭据密钥；如需删除请点击「清除」'); secretInput.focus(); return; }
        const baseUrl = baseUrlInput?.value.trim() || null;
        try { if (baseUrl) localStorage.setItem(baseUrlStorageKey, baseUrl); else localStorage.removeItem(baseUrlStorageKey); } catch {}
        updateCred(secret, baseUrl, `${item.label} 凭据已加密保存并刷新`, '保存凭据失败');
      }),
      domBtn('micro-btn', '清除', () => {
        try { localStorage.removeItem(baseUrlStorageKey); } catch {}
        updateCred('', null, `已清除 ${item.label} 手动凭据`, '清除凭据失败');
      }),
      domBtn('micro-btn', '取消', () => {
        expandedCredProviderId = null;
        closeCredForm(nodes);
      }),
    );
    form.append(row);
    nodes.form = form;
    nodes.secretInput = secretInput;
    nodes.baseUrlInput = baseUrlInput;
    nodes.box.append(form);
  };

  const syncCredExpandedForms = () => {
    for (const item of LIMIT_PROVIDER_CATALOG) {
      const nodes = credsRows.get(item.id);
      if (!nodes) continue;
      if (expandedCredProviderId === item.id) {
        if (!nodes.form) openCredForm(item, nodes);
      } else if (nodes.form) {
        closeCredForm(nodes);
      }
    }
  };

  const renderLimitCredsList = () => {
    const wrap = byId('limit-creds-list');
    if (!wrap) return;
    if (isSettingsDrawerHidden()) {
      credsDirty = true;
      return;
    }
    credsDirty = false;

    const statusById = new Map(monSnap.limits.map((l) => [l.id, l]));
    const nextSig = LIMIT_PROVIDER_CATALOG.map((item) => item.id).join('|');
    const needsBuild =
      credsWrapRef !== wrap ||
      credsCatalogSig !== nextSig ||
      credsRows.size !== LIMIT_PROVIDER_CATALOG.length ||
      wrap.children.length !== LIMIT_PROVIDER_CATALOG.length ||
      LIMIT_PROVIDER_CATALOG.some((item) => credsRows.get(item.id)?.box.parentNode !== wrap);

    if (needsBuild) {
      for (const old of credsRows.values()) closeCredForm(old);
      credsRows.clear();
      wrap.replaceChildren();
      credsWrapRef = wrap;
      credsCatalogSig = nextSig;

      for (const item of LIMIT_PROVIDER_CATALOG) {
        const live = statusById.get(item.id);
        const box = mk('div', 'limit-cred-item');
        box.dataset.credProviderId = item.id;

        const head = mk('div', 'limit-cred-head');
        const left = mk('div', 'bd-name');
        left.append(createBrandIconElement(item.id, { label: item.label, size: 18 }), mk('span', 'small bold', item.label));

        const statusTag = mk('span', 'limit-status-tag', `${getCredSourceLabel(live)} ▾`);
        head.append(left, statusTag);
        const nodes: LimitCredRowNodes = { box, statusTag, form: null, secretInput: null, baseUrlInput: null };
        evOn(head, 'click', () => {
          expandedCredProviderId = expandedCredProviderId === item.id ? null : item.id;
          syncCredExpandedForms();
        });
        box.append(head);
        credsRows.set(item.id, nodes);
        wrap.append(box);
      }
      syncCredExpandedForms();
    } else {
      for (const item of LIMIT_PROVIDER_CATALOG) {
        const nodes = credsRows.get(item.id);
        if (!nodes) continue;
        const nextText = `${getCredSourceLabel(statusById.get(item.id))} ▾`;
        if (nodes.statusTag.textContent !== nextText) nodes.statusTag.textContent = nextText;
      }
      syncCredExpandedForms();
    }
    renderCustomPlansHost(wrap);
  };

  let cpCache: CustomApiPlanView[] | null = null;
  let cpListState: 'loading' | 'ready' | 'error' = isTauriRuntime() ? 'loading' : 'ready';
  let cpListErr: string | null = null;
  let cpOpen = false;
  let cpGuideOpen = false;
  let cpUrlPh = '';
  let cpEdit: CustomApiPlanView | null = null;
  let cpDraft: CustomApiPlanConfig = createEmptyCustomPlan();
  let cpCurl = '';
  let cpSec = '';
  let cpClr = false;
  let cpBusy: 'test' | 'save' | 'del' | null = null;
  let cpTest: CustomPlanTestResult | null = null;
  let cpErr: string | null = null;
  let cpTBtn: HTMLButtonElement | null = null;
  let cpListEl: HTMLElement | null = null;
  let cpListSig = '';
  let cpGuideEl: HTMLElement | null = null;
  let cpFormHost: HTMLElement | null = null;
  let cpPwInput: HTMLInputElement | null = null;

  const openExternalSafe = async (url: string) => {
    if (!isSafeConsoleUrl(url)) return toast('控制台地址不安全');
    try { await ipc.openExternalUrl(url.trim()); }
    catch (err) { failMsg('打开控制台失败')(err); }
  };

  const loadCustomPlans = async () => {
    cpListState = 'loading'; cpListErr = null; cpRender(false);
    try { cpCache = await ipc.listCustomApiPlans(); cpListState = 'ready'; }
    catch (err) { cpCache = null; cpListState = 'error'; cpListErr = formatIpcError(err); }
    cpRender(false);
  };

  const syncPlanUi = () => { renderLimitsCard(); void loadCustomPlans(); void refresh().catch(() => {}); };

  const resetCp = (open: boolean, view: CustomApiPlanView | null = null) => {
    if (cpPwInput) cpPwInput.value = '';
    cpPwInput = null;
    cpOpen = open; cpEdit = view;
    cpDraft = view ? { ...view.plan, extra_headers: { ...view.plan.extra_headers } } : createEmptyCustomPlan();
    cpCurl = ''; cpSec = ''; cpClr = false; cpTest = null; cpErr = null; cpUrlPh = '';
    if (open || view) cpGuideOpen = false;
  };

  const runCp = async (kind: 'test' | 'save' | 'del', fn: () => Promise<void>) => {
    if (cpBusy) return;
    cpBusy = kind; cpErr = null; cpRender(true);
    try { await fn(); }
    catch (err) {
      const msg = formatIpcError(err);
      if (kind === 'del') toast(`删除失败：${msg}`); else cpErr = msg;
    } finally { cpBusy = null; cpRender(true); }
  };

  const cpRender = (withForm: boolean, focusField?: 'secret' | 'url') => {
    const busy = cpBusy !== null;
    if (cpTBtn) { cpTBtn.textContent = cpOpen ? '收起' : '+ 添加套餐'; cpTBtn.disabled = busy; }
    if (cpGuideEl) cpGuideEl.hidden = !cpGuideOpen;
    const views = cpCache ?? (!isTauriRuntime() ? (appSnap?.config.monitor?.custom_api_plans ?? []).map((plan) => ({ plan, has_secret: false })) : []);
    const nextCpListSig = `${cpListState}|${cpListErr ?? ''}|${busy ? '1' : '0'}|${views.map((v) => `${v.plan.id}:${v.plan.label}:${v.plan.mode}:${v.plan.auth_kind}:${v.has_secret ? '1' : '0'}`).join(',')}`;

    if (cpListEl && (nextCpListSig !== cpListSig || cpListEl.children.length === 0)) {
      cpListSig = nextCpListSig;
      cpListEl.replaceChildren();
      if (cpListState === 'loading' && !cpCache) {
        cpListEl.append(mk('div', 'muted small', '加载中…'));
      } else if (cpListState === 'error') {
        const box = mk('div', 'err-banner row-between small');
        box.append(mk('span', undefined, `加载失败：${cpListErr || '未知'}`), domBtn('micro-btn', '重试', () => void loadCustomPlans()));
        cpListEl.append(box);
      } else if (!views.length) {
        cpListEl.append(mk('div', 'muted small', '暂无自定义套餐'));
      } else {
        for (const view of views) {
          const { plan, has_secret } = view;
          const lb = plan.label || plan.id;
          const item = mk('div', 'limit-cred-item');
          const head = mk('div', 'limit-cred-head');
          const left = mk('div', 'bd-name');
          left.append(
            createBrandIconElement(plan.id, { label: lb, size: 16 }),
            mk('span', 'small bold', lb),
            mk('span', 'limit-status-tag', plan.mode === 'json' ? 'JSON' : plan.mode === 'browser_push' ? '网页同步' : '自动'),
          );
          const acts = mk('div', 'row-actions');
          acts.append(
            mk('span', `limit-status-tag${has_secret ? ' ok' : ''}`, plan.mode === 'browser_push' || plan.auth_kind === 'none' ? '免密' : has_secret ? '已存密' : '未存密'),
            domBtn('micro-btn', '编辑', () => { resetCp(true, view); cpRender(true); }, busy),
            domBtn('micro-btn', '删除', async () => {
              const delSource: CustomPlanDeleteSource = plan.mode === 'browser_push' ? 'browser_push' : 'custom_plan';
              const confirmMsg = delSource === 'browser_push' ? `停止本机接收并移除「${lb}」？` : `删除「${lb}」？`;
              if (await askConfirm(confirmMsg, '确认删除')) {
                await runCp('del', async () => {
                  setMonSnap({ ...monSnap, limits: await ipc.deleteCustomApiPlan(plan.id, { source: delSource }) });
                  if (cpCache) {
                    cpCache = cpCache.filter((x) => !(x.plan.id === plan.id && (x.plan.mode === 'browser_push') === (delSource === 'browser_push')));
                  }
                  if (cpEdit?.plan.id === plan.id && (cpEdit.plan.mode === 'browser_push') === (delSource === 'browser_push')) {
                    resetCp(false);
                  }
                  toast(
                    delSource === 'browser_push'
                      ? `已移除「${lb}」并停止本机接收（等待网页桥确认停采，旧扩展请在扩展内解绑）`
                      : `已删除「${lb}」`,
                  );
                  syncPlanUi();
                });
              }
            }, busy),
          );
          head.append(left, acts);
          item.append(head);
          cpListEl.append(item);
        }
      }
    }

    if (!withForm || !cpFormHost) return;
    if (cpPwInput) cpPwInput.value = '';
    cpPwInput = null;
    cpFormHost.replaceChildren();
    if (!cpOpen) return;

    const cI = (k: 'label' | 'endpoint_url' | 'auth_header' | typeof CP_PATHS[number], ph: string) => {
      const el = mk('input');
      el.type = 'text'; el.value = cpDraft[k] ?? ''; el.placeholder = ph;
      evOn(el, 'input', () => {
        if (k === 'label' || k === 'endpoint_url') cpDraft[k] = el.value;
        else cpDraft[k] = el.value.trim() || null;
      });
      return el;
    };
    const cS = (k: 'mode' | 'http_method' | 'auth_kind' | 'unit', spec: string, rerender = false) => {
      const el = mk('select');
      for (const pair of spec.split(',')) {
        const [v, t] = pair.split(':');
        el.append(new Option(t, v));
      }
      el.value = cpDraft[k] || el.options[0]?.value || '';
      evOn(el, 'change', () => {
        if (k === 'mode') cpDraft.mode = normMode(el.value);
        else if (k === 'http_method') cpDraft.http_method = normMethod(el.value);
        else if (k === 'auth_kind') cpDraft.auth_kind = normAuth(el.value);
        else cpDraft.unit = normUnit(el.value);
        if (rerender) { cpErr = null; cpRender(true); }
      });
      return el;
    };

    const form = mk('fieldset');
    form.className = 'limit-cred-item cp-fs';
    form.disabled = busy;
    const area = mk('textarea');
    area.rows = 2; area.spellcheck = false; area.value = cpCurl;
    area.placeholder = '粘贴 F12 复制的 cURL 命令';
    evOn(area, 'input', () => { cpCurl = area.value; });
    const adv = mk('details', 'cp-adv');
    adv.open = Boolean(cpCurl.trim());
    adv.append(mk('summary', undefined, '进阶：粘贴网络请求（cURL）导入'), area);

    const r1 = mk('div', 'cp-grid');
    r1.append(cI('label', '名称'), cS('mode', 'auto:自动识别,json:JSON路径,browser_push:网页同步', true));
    const pushMode = cpDraft.mode === 'browser_push';
    const urlEl = cI('endpoint_url', pushMode ? '控制台 URL(可选)' : cpUrlPh || '查额 URL(https://...)');
    form.append(r1, urlEl);

    let pwEl: HTMLInputElement | null = null;
    if (!pushMode) {
      const r2 = mk('div', 'cp-grid');
      r2.append(cS('http_method', 'GET:GET,POST:POST'), cS('auth_kind', 'bearer:Bearer,header:Header,cookie:Cookie,none:无认证', true));
      form.append(r2);
      if (cpDraft.auth_kind === 'header') form.append(cI('auth_header', 'X-API-Key'));
      if (cpDraft.auth_kind !== 'none') {
        pwEl = mk('input');
        pwEl.type = 'password'; pwEl.value = cpSec;
        pwEl.placeholder = cpEdit?.has_secret ? '留空保留原密' : 'API Key / Cookie';
        evOn(pwEl, 'input', () => { cpSec = pwEl!.value; });
        cpPwInput = pwEl;
        form.append(pwEl);
      }
      if (cpEdit?.has_secret) {
        const lbl = mk('label', 'cp-chk small muted');
        const cb = mk('input'); cb.type = 'checkbox'; cb.checked = cpClr;
        evOn(cb, 'change', () => { cpClr = cb.checked; });
        lbl.append(cb, mk('span', undefined, '清空已存密钥'));
        form.append(lbl);
      }
    }

    if (cpDraft.mode === 'json') {
      const jg = mk('div', 'cp-grid');
      for (const k of CP_PATHS) jg.append(cI(k, k));
      form.append(jg, cS('unit', 'auto:自动,percent:%,usd:USD,cny:CNY,credits:积分,times:次数'));
    }
    form.append(adv);

    if (cpErr) form.append(mk('div', 'err-banner small', cpErr));
    if (cpTest) {
      const pv = mk('div', 'limit-cred-item');
      const ph = mk('div', 'row-between');
      ph.append(
        mk('span', `limit-status-tag ${cpTest.ok ? 'ok' : 'error'}`, cpTest.ok ? '试测成功' : '未识别'),
        mk('span', 'small muted', cpTest.status.plan_label || cpTest.status.label),
      );
      pv.append(ph);
      for (const w of cpTest.status.windows) {
        pv.append(mk('div', 'small', [w.label, `余 ${Math.round(w.remaining_percent)}%`, w.balance_text, w.reset_text].filter(Boolean).join(' · ')));
      }
      if (cpTest.raw_json_preview) {
        const det = mk('details');
        det.append(mk('summary', undefined, '脱敏 JSON'), mk('pre', 'code-box cp-json', cpTest.raw_json_preview));
        pv.append(det);
      }
      form.append(pv);
    }

    const runForm = (kind: 'test' | 'save') => {
      if (!isTauriRuntime()) return void ((cpErr = '仅桌面端可用'), cpRender(true));
      if (kind === 'test' && pushMode && !cpCurl.trim()) return void ((cpErr = '保存后扩展推送'), cpRender(true));
      if (!pushMode && !cpCurl.trim() && !cpDraft.endpoint_url.trim()) return void ((cpErr = '请填 URL 或 cURL'), cpRender(true));
      if (kind === 'save' && cpDraft.mode === 'json' && !CP_PATHS.slice(0, 4).some((k) => cpDraft[k])) {
        return void ((cpErr = '至少填一个额度路径'), cpRender(true));
      }
      void runCp(kind, async () => {
        if (kind === 'test') {
          const res = await ipc.testCustomApiPlan({ ...cpDraft, id: cpEdit?.plan.id || cpDraft.id || 'plan-preview' }, cpSec.trim() || null, cpCurl.trim() || null);
          cpTest = res;
          const applied = applyTestResultToDraft(cpDraft, res);
          cpDraft = applied.draft;
          if (applied.autoSwitchedJson) cpErr = '已填推荐路径，请试测';
          else if (!res.ok) cpErr = res.error_message || res.status.error_message || '未识别额度';
        } else {
          const id = cpEdit?.plan.id || buildCustomPlanId(cpDraft.label, cpDraft.endpoint_url, new Set(views.map((v) => v.plan.id)));
          const plan: CustomApiPlanConfig = { ...cpDraft, id, label: cpDraft.label.trim() || id.slice(5) };
          setMonSnap({ ...monSnap, limits: await ipc.saveCustomApiPlan(plan, cpSec.trim() || null, cpClr, cpCurl.trim() || null) });
          resetCp(false);
          toast(`已保存「${plan.label}」`);
          syncPlanUi();
        }
      });
    };

    const acts = mk('div', 'row-actions');
    acts.append(
      domBtn('micro-btn', cpBusy === 'test' ? '检测中…' : '检测额度', () => runForm('test')),
      domBtn('btn-pri', cpBusy === 'save' ? '保存中…' : '加密保存', () => runForm('save')),
      domBtn('micro-btn', '取消', () => { resetCp(false); cpRender(true); }),
    );
    form.append(acts);
    cpFormHost.append(form);
    if (focusField === 'secret') pwEl?.focus?.();
    else if (focusField === 'url') urlEl.focus?.();
  };

  const renderCustomPlansHost = (credsWrap: HTMLElement) => {
    if (!cpListEl) {
      const sec = mk('div', 'settings-item');
      sec.dataset.searchItem = 'monitor';
      const head = mk('div', 'row-between');
      cpTBtn = domBtn('micro-btn', '+ 添加套餐', () => { if (!cpBusy) { resetCp(!cpOpen); cpRender(true); } });
      head.append(mk('span', 'settings-item-label', '中转站与自定义套餐'), cpTBtn);
      const presets = mk('div', 'row-actions wrap');
      const pickPreset = (id: CustomPlanPresetId) => {
        if (cpBusy) return;
        const p = applyCustomPlanPreset(id);
        resetCp(true);
        cpDraft = p.draft;
        cpUrlPh = p.urlPlaceholder;
        cpRender(true, p.focus);
      };
      presets.append(
        domBtn('cc-preset-chip', '硅基流动', () => pickPreset('siliconflow')),
        domBtn('cc-preset-chip', 'New-API 中转站', () => pickPreset('newapi')),
        domBtn('cc-preset-chip', '网页控制台（免填）', () => {
          if (cpBusy) return;
          cpGuideOpen = !cpGuideOpen;
          if (cpGuideOpen && cpOpen) resetCp(false);
          cpRender(true);
        }),
      );
      const hint = mk('div', 'muted small', '网页控制台（OpenDesign / 火山方舟 / 阿里云百炼）打开后点网页桥扩展「自动同步此站」即可');
      cpListEl = mk('div', 'limit-creds-list');
      cpGuideEl = mk('div', 'limit-cred-item cp-guide');
      cpGuideEl.hidden = true;
      const openOdBtn = domBtn('micro-btn', '打开 OpenDesign 控制台', async () => {
        openOdBtn.disabled = true;
        try { await openExternalSafe(OPENDESIGN_DASHBOARD_URL); }
        finally { openOdBtn.disabled = false; }
      });
      const guideActs = mk('div', 'row-actions');
      guideActs.append(openOdBtn, domBtn('micro-btn', '收起', () => { cpGuideOpen = false; cpRender(false); }));
      cpGuideEl.append(
        mk('div', 'small bold', '2 步免填接入网页控制台（免贴请求命令）'),
        mk('div', 'small', '① 打开目标控制台网页'),
        mk('div', 'small', '② 点「智枢 · 网页桥」扩展的「自动同步此站」，自动定时更新'),
        guideActs,
      );
      cpFormHost = mk('div', 'limit-creds-list');
      sec.append(head, presets, hint, cpListEl, cpGuideEl, cpFormHost);
      const anchor = credsWrap.parentElement?.classList?.contains('settings-item') ? credsWrap.parentElement : credsWrap;
      anchor.after(sec);
    }
    cpRender(false);
  };

  const paintHomeTrend = () => {
    if (isHeatmapHidden()) {
      homeTrendDirty = true;
      return;
    }
    homeTrendDirty = false;
    renderHomeTrendLite(
      byId('home-trend-plot'),
      byId('home-trend-meta'),
      byId('home-trend-dates'),
      monSnap,
      curCur,
      () => openTrends(),
    );
  };

  const renderMonitorSnapshot = (snap: MonitorSnapshot) => {
    monitorHydrated = true;
    setMonSnap(snap);
    if (snap.currency) setCurCur(snap.currency);
    syncCurrencyToggle();
    renderMonitorStatusBar();
    renderOverviewCard();
    renderLimitsCard();
    renderClientsCard();
    renderHeatmap();
    paintHomeTrend();
    renderLimitCredsList();
    renderSub();

    const tokText = snap.tokscale_available
      ? `本地用量扫描引擎 ${snap.tokscale_version ?? '已就绪'}`
      : '首次扫描将自动下载校验本地用量扫描引擎';
    const rtNames = snap.local_runtimes.filter((r) => r.running).map((r) => r.label);
    setTxt('scan-engine-status', `${tokText}${rtNames.length ? ` · 运行中: ${rtNames.join(' / ')}` : ''}`);
  };

  const applyCurrency = (next: CurrencyCode) => {
    setCurCur(next);
    syncCurrencyToggle();
    renderOverviewCard();
    renderClientsCard();
    renderHeatmap();
    paintHomeTrend();
    renderSub();
    if (isTauriRuntime()) {
      const reqSeq = ++currencyReqSeq;
      void ipc.updateMonitorConfig({ currency: curCur }).then((snap) => {
        if (reqSeq === currencyReqSeq) commit(snap);
      }).catch(fail);
    }
  };

  const renderCheckpoints = (items: CheckpointSummary[]) => {
    const box = byId('checkpoint-undo-list');
    if (!box) return;
    box.replaceChildren();
    if (!items.length) {
      box.append(mk('div', 'muted small', '暂无 AI 修改可还原记录'));
      return;
    }
    for (const cp of items) {
      const row = mk('div', 'checkpoint-undo-row');
      const left = mk('div', 'min-w-0');
      const title = mk('div', 'small bold', `${cp.op === 'delete' ? '删除' : '修改'} ${cp.target_name}`);
      const sub = mk('div', 'muted small', `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ''}`);
      sub.title = cp.target_path;
      left.append(title, sub);
      const btn = mkBtn('micro-btn', cp.undone ? '已还原' : '还原', cp.undone);
      evOn(btn, 'click', (ev) =>
        void confirmUndo(
          ev,
          `确定要将「${cp.target_name}」恢复到此前的备份版本吗？`,
          '确认还原',
          async () => {
            await ipc.undoCheckpoint(cp.id);
            toast(`已还原「${cp.target_name}」`);
          },
          '还原失败',
        ),
      );
      row.append(left, btn);
      box.append(row);
    }
  };

  const loadCheckpoints = async (showError = false) => {
    if (!isTauriRuntime()) return;
    try {
      s.cps = await ipc.listRecentCheckpoints(20);
      renderCheckpoints(s.cps);
      renderSessionsCard();
    } catch (err) {
      const box = byId('checkpoint-undo-list');
      if (box) box.replaceChildren(mk('div', 'muted small', `加载还原点失败：${formatIpcError(err)}`));
      if (showError) failMsg('加载还原点列表失败')(err);
    }
  };

  const refreshSessions = async () => {
    if (!isTauriRuntime()) return;
    const reqSeq = ++s.sSeq;
    const reqWsId = appSnap?.active_workspace_id ?? '';
    try {
      const [sessRes, cpRes] = await Promise.allSettled([ipc.getActivitySessions(20), ipc.listRecentCheckpoints(20)]);
      if (reqSeq !== s.sSeq || isStale(reqWsId)) return;
      if (sessRes.status === 'fulfilled') s.sess = sessRes.value;
      if (cpRes.status === 'fulfilled') {
        s.cps = cpRes.value;
        renderCheckpoints(s.cps);
      }
      renderSessionsCard();
      renderToolboxes();
    } catch {
      if (reqSeq === s.sSeq) {
        renderSessionsCard();
        renderToolboxes();
      }
    }
  };

  const refreshMonitor = async (force = false) => {
    if (!isTauriRuntime()) return;
    if (force && monitorScanInFlight) return;
    const reqSeq = ++s.mSeq;
    const reqWsId = appSnap?.active_workspace_id ?? '';
    if (force) monitorScanInFlight = true;
    try {
      if (force) {
        setMonSnap({ ...monSnap, loading: true });
        renderMonitorStatusBar();
        renderOverviewCard();
        const snap = await ipc.refreshMonitorUsage(true);
        if (reqSeq !== s.mSeq || isStale(reqWsId)) return;
        renderMonitorSnapshot(snap);
      } else {
        const snap = await ipc.getMonitorSnapshot();
        if (reqSeq !== s.mSeq || isStale(reqWsId)) return;
        renderMonitorSnapshot(snap);
      }
    } catch (err) {
      if (reqSeq !== s.mSeq) return;
      setMonSnap({ ...monSnap, loading: false, last_error: formatIpcError(err) });
      renderMonitorStatusBar();
      renderOverviewCard();
    } finally {
      if (force) monitorScanInFlight = false;
    }
  };

  const triggerForceScan = () => {
    if (!isTauriRuntime()) return toast('浏览器预览模式无法执行本机扫描');
    if (monitorScanInFlight) return;
    void refreshMonitor(true);
    refreshAllLimits('已完成全机 AI 用量与额度刷新', '额度刷新失败');
  };

  onClick('btn-monitor-retry', triggerForceScan);
  onClick('btn-refresh-monitor', triggerForceScan);
  onClick('btn-force-scan', triggerForceScan);
  onClick('btn-refresh-limits', () => { if (isTauriRuntime()) refreshAllLimits('套餐额度已刷新', '刷新额度失败'); });
  onClick('btn-config-limits', () => openSetGroup('monitor'));

  document.querySelectorAll<HTMLButtonElement>('.period-pill[data-period]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const p = btn.dataset.period;
      if (!isUsagePeriodKey(p)) return;
      s.uPer = true;
      setCurPer(p);
      renderOverviewCard();
      renderClientsCard();
      renderSub();
    });
  });

  onClick('btn-toggle-currency', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-currency]');
    const next = target?.dataset.currency;
    if ((next === 'CNY' || next === 'USD') && next !== curCur) applyCurrency(next);
  });

  for (const mins of [5, 15] as const) {
    const undoBtn = buttonById(`btn-undo-${mins}m`);
    if (undoBtn) {
      ctx.unlisteners.push(
        attachHoldToConfirm(undoBtn, { durationMs: 700, holdLabel: '长按以撤回', onConfirm: () => executeTimedUndo(mins, true) }),
      );
    }
  }

  evOn(byId('checkpoints-details'), 'toggle', (ev) => {
    if (ev.currentTarget instanceof HTMLDetailsElement && ev.currentTarget.open) void loadCheckpoints(true);
  });
  onClick('btn-refresh-checkpoints', () => void loadCheckpoints(true));

  const settingsDrawer = byId('settings-drawer');
  if (settingsDrawer && typeof MutationObserver !== 'undefined') {
    drawerObserver = new MutationObserver(() => {
      if (!settingsDrawer.hidden && credsDirty) renderLimitCredsList();
    });
    drawerObserver.observe(settingsDrawer, { attributes: true, attributeFilter: ['hidden'] });
  }

  if (isTauriRuntime()) void loadCustomPlans();

  const disposeHome = () => {
    disposeSessionsStageHolds();
    disposeHomeTrendLite(byId('home-trend-plot'));
    drawerObserver?.disconnect();
    drawerObserver = null;
  };

  regHome(
    applyHomeModulesLayout,
    renderModulePrefsList,
    renderHeatmap,
    renderMonitorStatusBar,
    syncCurrencyToggle,
    renderOverviewCard,
    renderLimitsCard,
    renderClientsCard,
    renderSessionsCard,
    renderLimitCredsList,
    renderMonitorSnapshot,
    applyCurrency,
    refreshMonitor,
    refreshSessions,
    triggerForceScan,
    loadCheckpoints,
    disposeHome,
  );
}
