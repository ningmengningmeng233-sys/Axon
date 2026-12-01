import { ipc, listenEvent, TAURI_EVENTS, warmIpc } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallPrefsPayload, BallProgressEvent, BallStateEvent, MonitorSnapshot, TaskCompletedEvent, TokenStatsSnapshot } from '../shared/ipc.ts';
import { classifyLatencyTier, computeOrbMeter, computeOrbTelemetry, computeUsageColorPalette, createOrbCanvasController, formatOrbCompactTokens, mapStateToMotionMode, normalizeOrbSize, normalizeOrbSkin, recommendedOrbSkinForTheme } from './orb_canvas.ts';
import type { OrbMeterInput, OrbMeterMode, OrbMeterState, OrbMeterTier, OrbNetTier, OrbSizeTier, OrbSkinId, OrbTelemetry } from './orb_canvas.ts';

export { classifyLatencyTier, computeOrbMeter, computeOrbTelemetry, computeUsageColorPalette, formatOrbCompactTokens, mapStateToMotionMode, normalizeOrbSize, normalizeOrbSkin, recommendedOrbSkinForTheme };
export type { OrbMeterInput, OrbMeterMode, OrbMeterState, OrbMeterTier, OrbNetTier, OrbSizeTier, OrbSkinId, OrbTelemetry };

export const BALL_SIZE_DIMS: Record<OrbSizeTier, { collapsed: number; expanded: number }> = {
  sm: { collapsed: 50, expanded: 216 },
  md: { collapsed: 58, expanded: 244 },
  lg: { collapsed: 72, expanded: 280 },
};

export interface ActiveToolPulse {
  id: string;
  name: string;
  delta: number;
  rate: number;
  lastAt: number;
}

export function summarizeActiveTools(
  tools: ReadonlyMap<string, ActiveToolPulse> | ReadonlyArray<ActiveToolPulse>,
  nowMs: number,
  staleMs = 12_000,
): { count: number; title: string; namesText: string; totalDelta: number; totalRate: number } {
  const arr = (Array.isArray(tools) ? tools : Array.from((tools as ReadonlyMap<string, ActiveToolPulse>).values()))
    .filter((t) => nowMs - t.lastAt <= staleMs)
    .sort((a, b) => b.lastAt - a.lastAt);
  if (arr.length === 0) {
    return { count: 0, title: '', namesText: '', totalDelta: 0, totalRate: 0 };
  }
  const totalDelta = arr.reduce((sum, x) => sum + Math.max(0, x.delta || 0), 0);
  const totalRate = arr.reduce((sum, x) => sum + Math.max(0, x.rate || 0), 0);
  if (arr.length === 1) {
    return {
      count: 1,
      title: `${arr[0].name} 运算中`,
      namesText: arr[0].name,
      totalDelta,
      totalRate,
    };
  }
  const namesText = arr.slice(0, 2).map((x) => x.name).join(' · ') + (arr.length > 2 ? ' 等' : '');
  return {
    count: arr.length,
    title: `${arr.length} 个 AI 并行`,
    namesText,
    totalDelta,
    totalRate,
  };
}
export type BallVisualState = 'off' | 'starting' | 'ready' | 'working' | 'reconnecting' | 'approval';
export type PillKind = 'read' | 'write' | 'done' | 'approval' | 'working' | 'warn';
export interface BallCapsuleState { visible: boolean; label: string; kind: PillKind; persistent: boolean; generation: number; }
export interface BallCapsuleControllerHooks {
  onRender: (state: BallCapsuleState) => void;
  onExpandChange?: (expanded: boolean) => void;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
}
export interface BallCapsuleController {
  getState: () => BallCapsuleState;
  isVisible: () => boolean;
  handleProgress: (ev: BallProgressEvent) => void;
  handleState: (ev: BallStateEvent, nextVisual: BallVisualState) => void;
  expire: (timerGeneration: number) => void;
  dispose: () => void;
}

export function mapTunnelToBallState(tunnelKind: string, tunnelPhase: string, hasWorkingJob: boolean, hasPendingApproval: boolean): BallVisualState {
  if (hasPendingApproval) return 'approval';
  if (hasWorkingJob) return 'working';
  const ph = tunnelPhase.toLowerCase();
  if (ph === 'degradedreconnecting' || ph === 'reconnecting') return 'reconnecting';
  if (ph === 'starting' || ph === 'probing') return 'starting';
  if (ph === 'online' || (tunnelKind === 'none' && ph === 'ready')) return 'ready';
  return 'off';
}

export function computeEdgePeekPosition(x: number, _y: number, screenW: number, ballSize: number, availLeft = 0): { edge: 'left' | 'right' | 'none'; peekX: number } {
  const right = availLeft + screenW;
  if (x <= availLeft + 24) return { edge: 'left', peekX: availLeft - (ballSize - 8) };
  if (x + ballSize >= right - 24) return { edge: 'right', peekX: right - 8 };
  return { edge: 'none', peekX: x };
}

export function isRightDocked(
  screenX: number,
  outerWidth: number,
  availLeft: number,
  availWidth: number,
  pillLeft = false,
  collapsedW = 72,
  expandedW = 284,
): boolean {
  const orbX = pillLeft && outerWidth > collapsedW + 12 ? screenX + outerWidth - collapsedW : screenX;
  return orbX + collapsedW / 2 >= availLeft + availWidth / 2 || orbX + expandedW > availLeft + availWidth;
}

const normKind = (k: string): PillKind => (k === 'write' || k === 'done' || k === 'approval' || k === 'working' || k === 'warn' ? k : 'read');

export function createBallCapsuleController(hooks: BallCapsuleControllerHooks): BallCapsuleController {
  const schedule = hooks.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms));
  const cancel = hooks.clearTimer ?? ((id) => globalThis.clearTimeout(id as ReturnType<typeof setTimeout>));
  let st: BallCapsuleState = { visible: false, label: '', kind: 'read', persistent: false, generation: 0 };
  let tid: unknown = null, lastExp = false, pSrc: 'none' | 'state' | 'progress' = 'none';
  const clr = () => { if (tid !== null) { cancel(tid); tid = null; } };
  const put = (visible: boolean, label: string, kind: PillKind, persistent: boolean) => {
    st = { visible, label, kind, persistent, generation: st.generation + 1 };
    hooks.onRender(st);
    if (visible !== lastExp) { lastExp = visible; hooks.onExpandChange?.(lastExp); }
  };
  const expire = (gen: number) => {
    tid = null;
    if (!st.visible || st.persistent || st.generation !== gen) return;
    pSrc = 'none';
    put(false, '', st.kind, false);
  };
  return {
    getState: () => st,
    isVisible: () => st.visible,
    expire,
    dispose: clr,
    handleProgress: (ev) => {
      const lbl = ev.label.trim();
      if (!lbl) return;
      const kind = normKind(ev.kind), persistent = ev.ttl_ms <= 0 || kind === 'approval';
      clr();
      pSrc = persistent ? 'progress' : 'none';
      put(true, lbl, kind, persistent);
      const gen = st.generation;
      if (!persistent) tid = schedule(() => expire(gen), Math.max(200, ev.ttl_ms));
    },
    handleState: (ev, next) => {
      const lbl = ev.label.trim();
      if (ev.kill_switched || ev.has_pending_approval) {
        clr(); pSrc = 'state';
        return put(true, lbl || (ev.kill_switched ? '已熔断' : '待审批'), 'approval', true);
      }
      if ((st.visible && st.persistent && pSrc === 'progress') || (st.visible && !st.persistent && st.kind !== 'working')) return;
      if (next === 'working' && lbl) { clr(); pSrc = 'none'; return put(true, lbl, 'working', false); }
      if (st.visible && ((st.persistent && pSrc === 'state') || st.kind === 'working')) { clr(); pSrc = 'none'; put(false, '', st.kind, false); }
    },
  };
}

const SKIN_KEY = 'lingoball.v2.customSkinDataUrl';
const TOOL_DISPLAY_NAMES: Record<string, string> = {
  antigravity: 'Antigravity',
  claude: 'Claude Code',
  codex: 'Codex',
  commandcode: 'Command Code',
  cursor: 'Cursor',
  dsh: 'DSH',
  windsurf: 'Windsurf',
  cherrystudio: 'Cherry Studio',
  zcode: 'ZCode',
  lingoball: '智枢 MCP',
};
const formatToolDisplay = (id?: string | null): string => {
  const clean = (id ?? '').trim().toLowerCase();
  return TOOL_DISPLAY_NAMES[clean] ?? (clean ? clean : 'AI 工具');
};
const formatLiveRateChip = (ratePerMin: number): string => {
  if (!Number.isFinite(ratePerMin) || ratePerMin <= 0) return '';
  if (ratePerMin >= 1_000_000) return `${(ratePerMin / 1_000_000).toFixed(1)}M/分`;
  if (ratePerMin >= 1_000) return `${(ratePerMin / 1_000).toFixed(1)}K/分`;
  return `${Math.round(ratePerMin)}/分`;
};
const formatCompactSpend = (costUsd: number, fx: number, currency: string): string => {
  const isCny = currency === 'CNY';
  const sym = isCny ? '¥' : '$';
  const val = Math.max(0, Number.isFinite(costUsd) ? (isCny ? costUsd * Math.max(1, fx || 7.2) : costUsd) : 0);
  if (val >= 100) return `${sym}${Math.round(val)}`;
  if (val >= 10) return `${sym}${val.toFixed(1)}`;
  return `${sym}${val.toFixed(2)}`;
};
const formatDurationBrief = (secs: number): string => {
  const s = Math.max(1, Math.round(secs || 0));
  if (s >= 60) return `${Math.floor(s / 60)}分${s % 60 ? `${s % 60}秒` : ''}`;
  return `${s}秒`;
};

function initBallUi(): void {
  warmIpc();
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const root = $('orb-root'), wrap = $('orb-wrap'), cv = $<HTMLCanvasElement>('orb-canvas');
  const img = $<HTMLImageElement>('orb-skin-img'), pill = $('orb-pill'), pillText = $('pill-text');
  const pillDot = $('pill-dot'), islandWave = $('island-wave'), islandSub = $('island-sub');
  const islandChip = $('island-chip'), islandActs = $('island-acts');
  if (!root || !img || !pill || !pillText) return;

  const orb = cv ? createOrbCanvasController(cv) : null;
  let peekOn = false, peekT: number | null = null, dropT: number | null = null;
  let hoverT: number | null = null, leaveT: number | null = null, hoverPillOn = false;
  let vis: BallVisualState = 'off', skin: OrbSkinId = 'prism';
  let ballSize: OrbSizeTier = 'md';
  let activePreset = 'obsidian-prism';
  let baseTodayTok = 0, liveAddedTok = 0, avg7dTok = 0;
  let todayCostUsd = 0, usdToCny = 7.2, displayCurrency = 'CNY';
  let budgetAmount = 0, budgetCurrency = 'CNY', budgetNotifiedDay = '';
  let ballOpacity = 100, opacitySaveT: number | null = null, taskDoneT: number | null = null;
  let recentDeltaTok = 0, liveRatePerMin = 0;
  let liveBriefUntil = 0, lastAutoExpandAt = 0, lastActiveCount = 0;
  let liveRetractT: number | null = null, livePruneT: number | null = null;
  const activeTools = new Map<string, ActiveToolPulse>();
  const lastClientTok = new Map<string, number>();
  let clientBaselineReady = false;
  let capSubText = '', lastWindowExpanded = false;
  let lastMeterTitle = '智枢待机', lastMeterSub = '右键切换皮肤与快捷菜单', lastMeterChip = '';

  const getDims = () => BALL_SIZE_DIMS[ballSize];
  const applyBallSize = (sz?: string | null) => {
    ballSize = normalizeOrbSize(sz);
    root.dataset.size = ballSize;
  };
  applyBallSize('md');

  const pruneActiveTools = (now: number) => {
    for (const [k, v] of activeTools.entries()) {
      if (now - v.lastAt > 12_000) activeTools.delete(k);
    }
    if (activeTools.size === 0) {
      lastActiveCount = 0;
      recentDeltaTok = 0;
      liveRatePerMin = 0;
    }
  };

  const applyPresetClass = (presetId?: string | null) => {
    const p = (presetId || '').trim() || 'obsidian-prism';
    activePreset = p;
    root.className = `${root.className.replace(/\bpreset-\S+/g, '').trim()} preset-${p}`;
    orb?.setThemePreset(p);
  };

  const renderOrbMeter = () => {
    const displayTok = baseTodayTok + liveAddedTok;
    const m = computeOrbMeter({
      todayTokens: displayTok,
      todayCostUsd,
      usdToCny,
      budgetAmount,
      budgetCurrency,
      avg7dTokens: avg7dTok,
    });
    root.classList.remove('tier-calm', 'tier-active', 'tier-warm', 'tier-hot');
    root.classList.add(`tier-${m.tier}`);
    orb?.setUsageRatio(displayTok > 0 || todayCostUsd > 0 ? m.ratio : 0);

    const mappedRate = m.ratio <= 0 ? 0 : Math.round(Math.min(1.15, m.ratio) * 420_000);
    orb?.setTelemetry(undefined, Math.max(mappedRate, liveRatePerMin), recentDeltaTok > 0 ? 0.56 : 0);

    const spendStr = formatCompactSpend(todayCostUsd, usdToCny, displayCurrency);
    if (m.mode === 'baseline' && displayTok <= 0) {
      lastMeterTitle = '智枢待机';
      lastMeterSub = '点击主面板 · 右键换肤';
      lastMeterChip = '';
    } else {
      lastMeterTitle = `${spendStr} · ${m.mainText}`;
      lastMeterSub = `${m.scaleLabel} ${m.percent}%`;
      lastMeterChip = `${m.percent}%`;
    }
    syncIsland();
  };

  const triggerLiveFlow = (deltaTokens: number, toolId?: string, ratePerMin?: number) => {
    const now = Date.now();
    pruneActiveTools(now);
    const add = Math.max(0, Math.round(deltaTokens || 0));
    if (add > 0) {
      liveAddedTok += add;
      recentDeltaTok += add;
    }
    const cleanId = (toolId ?? 'ai').trim().toLowerCase() || 'ai';
    const cleanName = formatToolDisplay(cleanId);
    const safeRate = typeof ratePerMin === 'number' && Number.isFinite(ratePerMin) && ratePerMin > 0 ? ratePerMin : 0;
    const prev = activeTools.get(cleanId);
    activeTools.set(cleanId, {
      id: cleanId,
      name: cleanName,
      delta: (prev ? prev.delta : 0) + add,
      rate: safeRate > 0 ? safeRate : (prev?.rate ?? 0),
      lastAt: now,
    });
    const summary = summarizeActiveTools(activeTools, now);
    liveRatePerMin = Math.max(summary.totalRate, safeRate);

    const countIncreased = summary.count > lastActiveCount;
    const cooldownReady = now - lastAutoExpandAt >= 24_000;
    if (countIncreased || cooldownReady) {
      liveBriefUntil = now + 4500;
      lastAutoExpandAt = now;
      if (liveRetractT !== null) clearTimeout(liveRetractT);
      liveRetractT = setTimeout(() => {
        liveRetractT = null;
        syncIsland();
      }, 4550);
    }
    lastActiveCount = summary.count;

    orb?.setTelemetry(undefined, Math.max(liveRatePerMin, 120_000), 0.78);
    if (livePruneT !== null) clearTimeout(livePruneT);
    livePruneT = setTimeout(() => {
      livePruneT = null;
      pruneActiveTools(Date.now());
      renderOrbMeter();
    }, 12_200);
    renderOrbMeter();
  };

  const applyOpacity = (pct: number) => {
    ballOpacity = Math.max(25, Math.min(100, Math.round(pct)));
    root.style.opacity = String(ballOpacity / 100);
  };
  const evalBudgetAlert = () => {
    if (budgetAmount <= 0 || !Number.isFinite(todayCostUsd)) {
      root.classList.remove('budget-warn', 'budget-over');
      renderOrbMeter();
      return;
    }
    const spent = budgetCurrency === 'CNY' ? todayCostUsd * Math.max(1, usdToCny) : todayCostUsd;
    const ratio = spent / budgetAmount;
    const over = ratio >= 1;
    const warn = !over && ratio >= 0.85;
    root.classList.toggle('budget-over', over);
    root.classList.toggle('budget-warn', warn);
    if (over) {
      const dayKey = new Date().toISOString().slice(0, 10);
      if (budgetNotifiedDay !== dayKey) {
        budgetNotifiedDay = dayKey;
        const sym = budgetCurrency === 'CNY' ? '¥' : '$';
        cap.handleProgress({ label: `今日花费超 ${sym}${Math.round(budgetAmount)}`, kind: 'warn', ttl_ms: 4200 });
      }
    }
    renderOrbMeter();
  };
  const playSoftChime = () => {
    try {
      const AC = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!AC) return;
      const ctx = new AC();
      const now = ctx.currentTime;
      [587.33, 880].forEach((freq, idx) => {
        const osc = ctx.createOscillator(), gain = ctx.createGain();
        osc.type = 'sine';
        osc.frequency.setValueAtTime(freq, now + idx * 0.11);
        gain.gain.setValueAtTime(0.0001, now + idx * 0.11);
        gain.gain.exponentialRampToValueAtTime(0.055, now + idx * 0.11 + 0.02);
        gain.gain.exponentialRampToValueAtTime(0.0001, now + idx * 0.11 + 0.28);
        osc.connect(gain); gain.connect(ctx.destination);
        osc.start(now + idx * 0.11); osc.stop(now + idx * 0.11 + 0.3);
      });
      setTimeout(() => { void ctx.close().catch(() => {}); }, 700);
    } catch {}
  };
  const ingestMonitorRate = (snap: MonitorSnapshot) => {
    const todayTok = snap.periods?.today?.total_tokens ?? 0;
    const last7dTotal = snap.periods?.last7d?.total_tokens ?? 0;
    const recentActive = (snap.daily_history ?? [])
      .slice(-7)
      .filter((d) => (d.total_tokens ?? 0) > 0).length;
    avg7dTok = last7dTotal > 0 ? Math.round(last7dTotal / Math.max(1, recentActive)) : 0;
    const prevBase = baseTodayTok;
    baseTodayTok = todayTok;
    liveAddedTok = 0;
    todayCostUsd = snap.periods?.today?.cost_usd ?? 0;
    usdToCny = snap.usd_to_cny || 7.2;
    if (snap.currency === 'USD' || snap.currency === 'CNY') displayCurrency = snap.currency;
    const clients = snap.periods?.today?.clients ?? [];
    if (clientBaselineReady) {
      let matchedMulti = false;
      for (const c of clients) {
        const cid = (c.id || '').trim().toLowerCase();
        if (!cid) continue;
        const prevC = lastClientTok.get(cid) ?? 0;
        if (c.total_tokens > prevC) {
          matchedMulti = true;
          triggerLiveFlow(c.total_tokens - prevC, cid);
        }
        lastClientTok.set(cid, c.total_tokens);
      }
      if (!matchedMulti && prevBase > 0 && todayTok > prevBase) {
        triggerLiveFlow(todayTok - prevBase, clients[0]?.id);
      }
    } else {
      for (const c of clients) {
        const cid = (c.id || '').trim().toLowerCase();
        if (cid) lastClientTok.set(cid, c.total_tokens);
      }
      clientBaselineReady = true;
    }
    evalBudgetAlert();
  };

  const q = (p: Promise<unknown>) => { void p.catch(() => {}); };
  const unpeek = () => root.classList.remove('is-peeking-left', 'is-peeking-right');
  const clrPeek = () => { if (peekT !== null) { clearTimeout(peekT); peekT = null; } };
  const setDrop = (h: boolean) => {
    if (dropT !== null) { clearTimeout(dropT); dropT = null; }
    root.classList.toggle('is-drop-hover', h);
    if (h) dropT = setTimeout(() => { dropT = null; root.classList.remove('is-drop-hover'); }, 4000);
  };
  const rightDock = () => {
    const d = getDims();
    return isRightDocked(
      screenX,
      outerWidth || d.collapsed,
      (screen as Screen & { availLeft?: number }).availLeft ?? 0,
      screen.availWidth,
      root.classList.contains('is-pill-left'),
      d.collapsed,
      d.expanded,
    );
  };
  const syncExp = (exp: boolean) => {
    const thresh = getDims().collapsed + 24;
    if (exp) {
      root.classList.toggle('is-pill-left', rightDock());
      if (!lastWindowExpanded || outerWidth <= thresh) {
        lastWindowExpanded = true;
        q(ipc.expandBallWindow(true, false));
      }
    } else {
      if (lastWindowExpanded || outerWidth > thresh) {
        lastWindowExpanded = false;
        q(ipc.expandBallWindow(false, false));
      }
      root.classList.remove('is-pill-left');
    }
  };

  let capRef: BallCapsuleController | null = null;
  const syncIsland = () => {
    const now = Date.now();
    pruneActiveTools(now);
    const summary = summarizeActiveTools(activeTools, now);
    const capSt = capRef?.getState();
    const capOn = Boolean(capSt?.visible);
    const bgBusy = summary.count > 0 || vis === 'working';
    const liveBriefActive = now < liveBriefUntil;
    const showLive = !capOn && bgBusy && (hoverPillOn || liveBriefActive);
    const wantExp = capOn || hoverPillOn || showLive;

    root.classList.toggle('is-bg-busy', bgBusy);
    root.classList.toggle('is-expanded', wantExp);
    root.classList.toggle('is-live-flow', showLive);

    if (!wantExp) {
      pill.hidden = true;
      pillText.textContent = '';
      if (islandSub) islandSub.textContent = '';
      if (islandWave) islandWave.hidden = true;
      if (pillDot) pillDot.hidden = true;
      if (islandChip) islandChip.hidden = true;
      if (islandActs) islandActs.hidden = true;
      root.dataset.pillKind = '';
      syncExp(false);
      schedPeek();
      return;
    }

    clrPeek();
    unpeek();
    pill.hidden = false;

    if (capOn && capSt) {
      root.dataset.pillKind = capSt.kind;
      pillText.textContent = capSt.label;
      if (islandSub) islandSub.textContent = capSubText;
      if (islandWave) islandWave.hidden = capSt.kind !== 'working';
      if (pillDot) pillDot.hidden = capSt.kind === 'working';
      if (islandChip) islandChip.hidden = true;
      if (islandActs) islandActs.hidden = !hoverPillOn;
    } else if (showLive) {
      root.dataset.pillKind = '';
      const displayTok = baseTodayTok + liveAddedTok;
      if (summary.count >= 2) {
        pillText.textContent = summary.title;
        if (islandSub) {
          islandSub.textContent = summary.totalDelta > 0
            ? `${summary.namesText} +${formatOrbCompactTokens(summary.totalDelta)}`
            : `${summary.namesText} · 今日 ${formatOrbCompactTokens(displayTok)}`;
        }
      } else if (summary.count === 1) {
        pillText.textContent = summary.title;
        if (islandSub) {
          islandSub.textContent = summary.totalDelta > 0
            ? `+${formatOrbCompactTokens(summary.totalDelta)} · 今日 ${formatOrbCompactTokens(displayTok)}`
            : lastMeterTitle;
        }
      } else {
        pillText.textContent = '智枢 MCP 运算中';
        if (islandSub) islandSub.textContent = lastMeterTitle;
      }
      if (islandWave) islandWave.hidden = false;
      if (pillDot) pillDot.hidden = true;
      if (hoverPillOn) {
        if (islandChip) islandChip.hidden = true;
        if (islandActs) islandActs.hidden = false;
      } else {
        const chipTxt = formatLiveRateChip(summary.totalRate || liveRatePerMin) || lastMeterChip;
        if (islandChip) { islandChip.textContent = chipTxt; islandChip.hidden = !chipTxt; }
        if (islandActs) islandActs.hidden = true;
      }
    } else {
      root.dataset.pillKind = '';
      pillText.textContent = lastMeterTitle;
      if (islandSub) islandSub.textContent = lastMeterSub;
      if (islandWave) islandWave.hidden = true;
      if (pillDot) pillDot.hidden = false;
      if (islandChip) islandChip.hidden = true;
      if (islandActs) islandActs.hidden = false;
    }

    syncExp(true);
  };

  const hideHoverPill = () => {
    if (hoverT !== null) { clearTimeout(hoverT); hoverT = null; }
    if (leaveT !== null) { clearTimeout(leaveT); leaveT = null; }
    if (!hoverPillOn) return;
    hoverPillOn = false;
    syncIsland();
  };

  const schedPeek = () => {
    clrPeek(); unpeek();
    const liveShown = Date.now() < liveBriefUntil;
    if (!peekOn || vis === 'approval' || hoverPillOn || liveShown || capRef?.isVisible()) return;
    peekT = setTimeout(() => {
      if (hoverPillOn || Date.now() < liveBriefUntil || capRef?.isVisible()) return;
      const pos = computeEdgePeekPosition(
        screenX,
        screenY,
        screen.availWidth,
        getDims().collapsed,
        (screen as Screen & { availLeft?: number }).availLeft ?? 0,
      );
      if (pos.edge !== 'none') root.classList.add(`is-peeking-${pos.edge}`);
    }, 3000);
  };

  const cap = createBallCapsuleController({
    onRender: (s) => {
      if (!s.visible) capSubText = '';
      syncIsland();
    },
    onExpandChange: (exp) => {
      const thresh = getDims().collapsed + 24;
      if (!exp && !hoverPillOn && Date.now() >= liveBriefUntil && outerWidth > thresh) {
        setTimeout(() => {
          if (!hoverPillOn && Date.now() >= liveBriefUntil && !cap.isVisible() && outerWidth > getDims().collapsed + 24) {
            syncExp(false);
          }
        }, 250);
      }
    },
  });
  capRef = cap;

  $('btn-island-dash')?.addEventListener('click', (e) => {
    e.stopPropagation();
    hideHoverPill();
    q(ipc.runBallMenuAction('open_dashboard'));
  });
  $('btn-island-fp')?.addEventListener('click', (e) => {
    e.stopPropagation();
    hideHoverPill();
    q(ipc.runBallMenuAction('open_fingerprint_tab'));
  });

  const paintSkin = () => {
    const cs = localStorage.getItem(SKIN_KEY), has = Boolean(cs);
    root.classList.toggle('has-custom-skin', has);
    if (cs) img.src = cs; else img.removeAttribute('src');
    orb?.update(vis, skin, has);
  };
  const applyState = (ev: BallStateEvent) => {
    peekOn = ev.edge_peek;
    vis = ev.kill_switched ? 'approval' : mapTunnelToBallState(ev.tunnel_kind, ev.tunnel_phase, ev.has_working_job, ev.has_pending_approval);
    skin = normalizeOrbSkin(ev.skin);
    root.className = `${root.className.replace(/\b(?:state|skin)-\S+/g, '').trim()} state-${vis} skin-${skin}`;
    applyPresetClass(activePreset);
    renderOrbMeter();
    paintSkin();
    cap.handleState(ev, vis);
    schedPeek();
  };

  addEventListener('storage', (e) => { if (e.key === SKIN_KEY) paintSkin(); });
  root.addEventListener('mouseenter', () => {
    clrPeek(); unpeek();
    orb?.setPointer(0, 0, true);
    if (leaveT !== null) { clearTimeout(leaveT); leaveT = null; }
    if (!hoverPillOn && !drag && hoverT === null) {
      hoverT = setTimeout(() => {
        hoverT = null;
        if (drag) return;
        hoverPillOn = true;
        syncIsland();
      }, 140);
    }
  });
  wrap?.addEventListener('pointermove', (e) => {
    const r = wrap.getBoundingClientRect();
    orb?.setPointer(((e.clientX - r.left) / Math.max(1, r.width) - 0.5) * 2, ((e.clientY - r.top) / Math.max(1, r.height) - 0.5) * 2, true);
  });
  root.addEventListener('mouseleave', () => {
    setDrop(false);
    orb?.setPointer(0, 0, false);
    if (hoverT !== null) { clearTimeout(hoverT); hoverT = null; }
    if (hoverPillOn) {
      leaveT = setTimeout(() => { leaveT = null; hideHoverPill(); schedPeek(); }, 260);
    } else {
      schedPeek();
    }
  });
  addEventListener('blur', () => { setDrop(false); hideHoverPill(); });

  let pid: number | null = null, sx0 = 0, sy0 = 0, ldx = 0, ldy = 0, drag = false, rafP = false, hw = false;
  let begP: Promise<boolean> | null = null;
  const clrDrag = () => { pid = null; drag = rafP = hw = false; begP = null; root.classList.remove('is-dragging'); orb?.setDragging(false); };
  const resync = () => {
    syncIsland();
  };
  const endGest = (click: boolean) => {
    if (pid !== null) try { if (root.hasPointerCapture(pid)) root.releasePointerCapture(pid); } catch {}
    const [wasD, pb, dx, dy] = [drag, begP, ldx, ldy];
    clrDrag();
    void (pb ?? Promise.resolve(false)).then((h) => {
      if (h) return setTimeout(() => { resync(); schedPeek(); }, 90);
      if (wasD) q(ipc.updateBallDrag(dx, dy).finally(() => q(ipc.endBallDrag().finally(() => { resync(); schedPeek(); }))));
      else if (click) q(ipc.expandBallWindow(false, true));
      else schedPeek();
    });
  };

  root.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    if ((e.target as Element | null)?.closest('.island-act-btn')) return;
    setDrop(false); clrPeek(); unpeek();
    pid = e.pointerId; sx0 = e.screenX; sy0 = e.screenY; ldx = ldy = 0; drag = rafP = hw = false;
    root.classList.add('is-dragging');
    try { root.setPointerCapture(e.pointerId); } catch {}
    begP = ipc.beginBallDrag().then((h) => ((hw = h), h)).catch(() => false);
  });
  addEventListener('pointermove', (e) => {
    if (pid === null || e.pointerId !== pid || hw) return;
    if ((e.buttons & 1) === 0) return endGest(false);
    const dpr = devicePixelRatio || 1;
    ldx = Math.round((e.screenX - sx0) * dpr); ldy = Math.round((e.screenY - sy0) * dpr);
    if (!drag) { if (Math.hypot(e.screenX - sx0, e.screenY - sy0) <= 4) return; drag = true; hideHoverPill(); orb?.setDragging(true); return q(ipc.updateBallDrag(ldx, ldy)); }
    if (!rafP) { rafP = true; requestAnimationFrame(() => { rafP = false; if (drag && !hw) q(ipc.updateBallDrag(ldx, ldy)); }); }
  });
  addEventListener('pointerup', (e) => { if (pid !== null && e.pointerId === pid) endGest(e.button === 0); else if (root.classList.contains('is-dragging')) clrDrag(); });
  addEventListener('pointercancel', () => { if (pid !== null) endGest(false); else if (root.classList.contains('is-dragging')) clrDrag(); });
  root.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    liveBriefUntil = 0;
    hideHoverPill();
    syncIsland();
    q(ipc.showBallContextMenu());
  });
  root.addEventListener('auxclick', (e) => {
    if (e.button === 1) {
      e.preventDefault();
      q(ipc.openDashboardWindow());
    }
  });
  root.addEventListener('wheel', (e) => {
    if (!e.shiftKey) return;
    e.preventDefault();
    const next = Math.max(25, Math.min(100, ballOpacity + (e.deltaY < 0 ? 10 : -10)));
    if (next === ballOpacity) return;
    applyOpacity(next);
    cap.handleProgress({ label: `透明度 ${next}%`, kind: 'read', ttl_ms: 1100 });
    if (opacitySaveT !== null) clearTimeout(opacitySaveT);
    opacitySaveT = setTimeout(() => {
      opacitySaveT = null;
      q(ipc.saveSettings({ ball_opacity: ballOpacity }));
    }, 320);
  }, { passive: false });
  root.addEventListener('dragover', (e) => e.preventDefault());
  root.addEventListener('drop', (e) => {
    e.preventDefault(); setDrop(false);
    const f = e.dataTransfer?.files?.[0];
    if (!f || !/^image\/(png|webp|jpeg)$/i.test(f.type)) return;
    const rd = new FileReader();
    rd.onload = () => { if (typeof rd.result === 'string' && rd.result.length < 512_000) { localStorage.setItem(SKIN_KEY, rd.result); paintSkin(); } };
    rd.readAsDataURL(f);
  });

  void listenEvent<boolean>(TAURI_EVENTS.BALL_DROP_HOVER, (h) => setDrop(Boolean(h)));
  void listenEvent<boolean>(TAURI_EVENTS.BALL_DRAG_ENDED, () => { clrDrag(); resync(); schedPeek(); });
  void listenEvent<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, (u) => {
    if (!u) localStorage.removeItem(SKIN_KEY);
    else if (u.startsWith('data:image/')) localStorage.setItem(SKIN_KEY, u);
    else return;
    paintSkin();
  });
  addEventListener('beforeunload', () => {
    hideHoverPill();
    if (liveRetractT !== null) clearTimeout(liveRetractT);
    if (livePruneT !== null) clearTimeout(livePruneT);
    cap.dispose();
    orb?.dispose();
  });
  void listenEvent<BallProgressEvent>(TAURI_EVENTS.BALL_PROGRESS, (ev) => {
    cap.handleProgress(ev);
  });
  let lastMcpTok = 0;
  void listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (st) => {
    const t = st.session?.total_tokens ?? 0;
    if (lastMcpTok > 0 && t > lastMcpTok) {
      triggerLiveFlow(t - lastMcpTok);
    }
    lastMcpTok = t;
  });
  void listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, ingestMonitorRate);
  void listenEvent<{ tool_id: string; delta_tokens: number; est_rate_tok_per_min: number }>(
    TAURI_EVENTS.BALL_LIVE_PULSE,
    (p) => {
      if ((p.delta_tokens ?? 0) > 0) {
        triggerLiveFlow(p.delta_tokens, p.tool_id, p.est_rate_tok_per_min);
      }
    },
  );
  void listenEvent<boolean>(TAURI_EVENTS.BALL_PASSTHROUGH, (on) => {
    root.classList.toggle('is-passthrough', Boolean(on));
  });
  void listenEvent<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    budgetAmount = p.daily_budget_amount || 0;
    budgetCurrency = p.daily_budget_currency || 'CNY';
    applyOpacity(p.ball_opacity ?? 100);
    if (p.ball_size) applyBallSize(p.ball_size);
    evalBudgetAlert();
  });
  void listenEvent<TaskCompletedEvent>(TAURI_EVENTS.TASK_COMPLETED, (ev) => {
    root.classList.remove('is-task-done');
    void root.offsetWidth;
    root.classList.add('is-task-done');
    capSubText = `耗时 ${formatDurationBrief(ev.duration_secs)} · 点击查看`;
    cap.handleProgress({ label: `✓ ${ev.tool_label} 任务完成`, kind: 'done', ttl_ms: 4800 });
    if (taskDoneT !== null) clearTimeout(taskDoneT);
    taskDoneT = setTimeout(() => { taskDoneT = null; root.classList.remove('is-task-done'); }, 4800);
    if (ev.play_sound) playSoftChime();
  });
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (ev) => {
    applyPresetClass(ev.appearance?.theme_preset);
  });
  void listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, applyState);
  void ipc.getAppState().then((s) => {
    applyPresetClass(s.config.appearance?.theme_preset);
    budgetAmount = s.config.daily_budget_amount ?? 0;
    budgetCurrency = s.config.daily_budget_currency ?? 'CNY';
    applyOpacity(s.config.ball_opacity ?? 100);
    applyBallSize(s.config.ball_size);
    evalBudgetAlert();
    applyState({
      tunnel_kind: s.config.tunnel_kind, tunnel_phase: s.tunnel_state.phase, has_working_job: s.active_jobs_count > 0,
      has_pending_approval: s.pending_approvals_count > 0, kill_switched: s.kill_switched, label: s.kill_switched ? '已熔断' : '',
      skin: s.config.skin, edge_peek: Boolean(s.config.stealth.edge_peek || s.config.stealth.smart_avoid), latency_ms: s.tunnel_state.phase === 'Online' ? s.tunnel_state.latency_ms : null,
    });
  }).catch(() => {});
  void ipc.getTokenStats().then((s) => {
    lastMcpTok = s.session?.total_tokens ?? 0;
  }).catch(() => {});
  void ipc.getMonitorSnapshot().then(ingestMonitorRate).catch(() => {});
}

if (typeof document !== 'undefined') {
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initBallUi);
  else initBallUi();
}
