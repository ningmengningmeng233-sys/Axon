import { localTodayKey } from '../shared/analytics.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallPrefsPayload, BallProgressEvent, BallStateEvent, DailySpendSnapshot, MonitorSnapshot, TaskCompletedEvent, TokenStatsSnapshot } from '../shared/ipc.ts';
import { computeOrbMeter, computeOrbTelemetry, computeUsageColorPalette, createOrbCanvasController, formatOrbCompactTokens, normalizeOrbSize, normalizeOrbSkin } from './orb_canvas.ts';
import type { OrbMeterInput, OrbMeterMode, OrbMeterState, OrbMeterTier, OrbSizeTier, OrbSkinId, OrbTelemetry } from './orb_canvas.ts';

export { computeOrbMeter, computeOrbTelemetry, computeUsageColorPalette, formatOrbCompactTokens, normalizeOrbSize, normalizeOrbSkin };
export type { OrbMeterInput, OrbMeterMode, OrbMeterState, OrbMeterTier, OrbSizeTier, OrbSkinId, OrbTelemetry };

export const BALL_SIZE_DIMS: Record<OrbSizeTier, { collapsed: number; expanded: number }> = {
  sm: { collapsed: 50, expanded: 268 },
  md: { collapsed: 58, expanded: 292 },
  lg: { collapsed: 72, expanded: 320 },
};

export interface SparkPoint {
  x: number;
  y: number;
}

export function computeTokenSparkPoints(
  samples: readonly number[],
  width: number,
  height: number,
  padX = 4,
  padY = 5,
): SparkPoint[] {
  const n = samples.length;
  if (n < 2) return [];
  const logs = samples.map((v) => Math.log10(1 + Math.max(0, Number.isFinite(v) ? v : 0) / 300));
  const peak = Math.max(0.45, ...logs);
  const usableW = Math.max(4, width - padX * 2);
  const usableH = Math.max(4, height - padY * 2);
  const baseY = height - padY;
  return logs.map((lv, i) => ({
    x: padX + (i / (n - 1)) * usableW,
    y: baseY - (lv / peak) * usableH,
  }));
}

const SPARK_TIER_COLORS: Record<OrbMeterTier, { stroke: string; rgb: string }> = {
  calm: { stroke: '#34d399', rgb: '16, 185, 129' },
  active: { stroke: '#818cf8', rgb: '99, 102, 241' },
  warm: { stroke: '#fbbf24', rgb: '245, 158, 11' },
  hot: { stroke: '#fb7185', rgb: '244, 63, 94' },
};

function drawTokenSparkline(canvas: HTMLCanvasElement, samples: readonly number[], tier: OrbMeterTier, isLive: boolean): void {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const w = canvas.width, h = canvas.height;
  ctx.clearRect(0, 0, w, h);
  const pts = computeTokenSparkPoints(samples, w, h, 5, 7);
  if (pts.length < 2) return;
  const col = SPARK_TIER_COLORS[tier] ?? SPARK_TIER_COLORS.calm;

  // Build smooth quadratic path
  const trace = () => {
    ctx.beginPath();
    ctx.moveTo(pts[0].x, pts[0].y);
    for (let i = 1; i < pts.length - 1; i += 1) {
      const mx = (pts[i].x + pts[i + 1].x) * 0.5;
      const my = (pts[i].y + pts[i + 1].y) * 0.5;
      ctx.quadraticCurveTo(pts[i].x, pts[i].y, mx, my);
    }
    const last = pts[pts.length - 1];
    ctx.lineTo(last.x, last.y);
  };

  // Gradient area fill under curve
  trace();
  ctx.lineTo(pts[pts.length - 1].x, h - 2);
  ctx.lineTo(pts[0].x, h - 2);
  ctx.closePath();
  const grad = ctx.createLinearGradient(0, 4, 0, h - 2);
  grad.addColorStop(0, `rgba(${col.rgb}, ${isLive ? 0.38 : 0.24})`);
  grad.addColorStop(1, `rgba(${col.rgb}, 0.0)`);
  ctx.fillStyle = grad;
  ctx.fill();

  // Luminous curve stroke
  ctx.save();
  trace();
  ctx.strokeStyle = col.stroke;
  ctx.lineWidth = 2.4;
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';
  ctx.shadowColor = `rgba(${col.rgb}, 0.65)`;
  ctx.shadowBlur = 7;
  ctx.stroke();
  ctx.restore();

  // Live pulse beacon on latest sample
  const end = pts[pts.length - 1];
  ctx.beginPath();
  ctx.arc(end.x, end.y, isLive ? 5.2 : 3.6, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${col.rgb}, ${isLive ? 0.34 : 0.22})`;
  ctx.fill();
  ctx.beginPath();
  ctx.arc(end.x, end.y, 2.3, 0, Math.PI * 2);
  ctx.fillStyle = '#ffffff';
  ctx.fill();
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
  expandedW = 292,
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
        return put(true, lbl || (ev.kill_switched ? '已急停' : '等你确认'), 'approval', true);
      }
      if ((st.visible && st.persistent && pSrc === 'progress') || (st.visible && !st.persistent && st.kind !== 'working')) return;
      if (next === 'working' && lbl) { clr(); pSrc = 'none'; return put(true, lbl, 'working', false); }
      if (st.visible && ((st.persistent && pSrc === 'state') || st.kind === 'working')) { clr(); pSrc = 'none'; put(false, '', st.kind, false); }
    },
  };
}

const fmtChipNum = (v: number): string =>
  v >= 10 ? String(Math.round(v)) : v >= 1 ? String(Number(v.toFixed(1))) : v.toFixed(2);

export function formatBallCollapsedSpend(spend?: DailySpendSnapshot | null): string {
  if (!spend || !spend.has_data) return '';
  if (spend.actual_cny > 0 && (spend.has_actual || spend.actual_cny >= 0.005)) {
    return `¥${fmtChipNum(spend.actual_cny)}`;
  }
  if (spend.estimated_cny > 0 && (spend.has_estimated || spend.estimated_cny > 0.0001)) {
    return `约¥${fmtChipNum(spend.estimated_cny)}`;
  }
  return '';
}

export function formatBallExpandedSpend(
  spend?: DailySpendSnapshot | null,
): { title: string; sub: string } | null {
  if (!spend || !spend.has_data || (spend.actual_cny <= 0 && spend.estimated_cny <= 0)) return null;
  return {
    title: `今天实扣 ¥${Math.max(0, spend.actual_cny).toFixed(2)} · 约值 ¥${Math.max(0, spend.estimated_cny).toFixed(2)}`,
    sub: '按今天开机以来余额变化计算',
  };
}

export function shouldShowLiveCapsule(
  capOn: boolean,
  bgBusy: boolean,
  hoverPillOn: boolean,
  liveBriefActive: boolean,
  hasSpend: boolean,
): boolean {
  return !capOn && bgBusy && (hoverPillOn ? !hasSpend : liveBriefActive);
}

const SKIN_KEY = 'lingoball.v2.customSkinDataUrl';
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
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const root = $('orb-root'), wrap = $('orb-wrap'), cv = $<HTMLCanvasElement>('orb-canvas');
  const img = $<HTMLImageElement>('orb-skin-img'), pill = $('orb-pill'), pillText = $('pill-text');
  const pillDot = $('pill-dot'), islandSpark = $<HTMLCanvasElement>('island-spark'), islandSub = $('island-sub');
  const spendChip = $('orb-spend-chip');
  const islandActs = $('island-acts'), stopBtn = $<HTMLButtonElement>('btn-island-stop');
  const dashBtn = $('btn-island-dash'), fpBtn = $('btn-island-fp');
  if (!root || !img || !pill || !pillText) return;

  const orb = cv ? createOrbCanvasController(cv) : null;
  const unlisteners: Array<() => void> = [];
  const trackListen = <T>(ev: string, fn: (p: T) => void) => {
    void listenEvent<T>(ev, fn).then((u) => unlisteners.push(u)).catch(() => {});
  };
  let peekOn = false, peekT: number | null = null, dropT: number | null = null;
  let hoverT: number | null = null, leaveT: number | null = null, hoverPillOn = false;
  let vis: BallVisualState = 'off', skin: OrbSkinId = 'prism', killSwitched = false;
  let ballSize: OrbSizeTier = 'md';
  let activePreset = 'obsidian-prism';
  let currentTier: OrbMeterTier = 'calm';
  let baseTodayTok = 0, liveAddedTok = 0, avg7dTok = 0;
  let todayCostUsd = 0, usdToCny = 7.2, displayCurrency = 'CNY';
  let budgetAmount = 0, budgetCurrency = 'CNY', budgetNotifiedDay = '';
  let ballOpacity = 100, opacitySaveT: number | null = null, taskDoneT: number | null = null;
  let recentDeltaTok = 0, liveRatePerMin = 0, lastFlowAt = 0;
  let liveBriefUntil = 0, lastAutoExpandAt = 0;
  let liveRetractT: number | null = null, livePruneT: number | null = null;
  const SPARK_LEN = 22;
  const liveSpark = new Array<number>(SPARK_LEN).fill(0);
  let historySpark: number[] = [];
  let secBucket = 0;
  let sparkTickT: ReturnType<typeof setInterval> | null = null;
  let capSubText = '', lastWindowExpanded = false;
  let lastMeterTitle = '智枢待机', lastMeterSub = '右键换皮肤或开始连接';
  let dailySpend: DailySpendSnapshot | null = null;

  const getDims = () => BALL_SIZE_DIMS[ballSize];
  const applyBallSize = (sz?: string | null) => {
    ballSize = normalizeOrbSize(sz);
    root.dataset.size = ballSize;
  };
  applyBallSize('md');

  const isFlowActive = (now = Date.now()) => lastFlowAt > 0 && now - lastFlowAt <= 4_500;
  const renderSparkCanvas = () => {
    if (!islandSpark || islandSpark.hidden) return;
    const hasLive = liveSpark.some((v) => v > 0);
    const series = hasLive ? liveSpark : (historySpark.length >= 2 ? historySpark : liveSpark);
    drawTokenSparkline(islandSpark, series, currentTier, hasLive);
  };
  const ensureSparkTicker = () => {
    if (sparkTickT !== null) return;
    sparkTickT = setInterval(() => {
      const now = Date.now();
      const active = isFlowActive(now);
      liveSpark.shift();
      liveSpark.push(secBucket);
      secBucket = 0;
      if (!active && !liveSpark.some((v) => v > 0)) {
        if (sparkTickT !== null) { clearInterval(sparkTickT); sparkTickT = null; }
      }
      renderSparkCanvas();
    }, 1000);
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
    currentTier = m.tier;
    root.classList.remove('tier-calm', 'tier-active', 'tier-warm', 'tier-hot');
    root.classList.add(`tier-${m.tier}`);
    orb?.setUsageRatio(displayTok > 0 || todayCostUsd > 0 ? m.ratio : 0);

    // Only real-time streaming throughput drives 60fps flow; idle daily ratio must NOT spin GPU/CPU continuously.
    orb?.setTelemetry(undefined, liveRatePerMin, recentDeltaTok > 0 ? 0.56 : 0);

    const spendStr = formatCompactSpend(todayCostUsd, usdToCny, displayCurrency);
    if (m.mode === 'baseline' && displayTok <= 0) {
      lastMeterTitle = '智枢待机';
      lastMeterSub = '悬停看趋势 · 右键开始连接';
    } else {
      lastMeterTitle = `${spendStr} · ${m.mainText}`;
      lastMeterSub = `${m.scaleLabel} ${m.percent}%`;
    }
    syncIsland();
  };

  const triggerLiveFlow = (deltaTokens: number, ratePerMin?: number, autoExpand = true) => {
    const now = Date.now();
    const wasIdle = !isFlowActive(now);
    const add = Math.max(0, Math.round(deltaTokens || 0));
    if (add > 0) {
      liveAddedTok += add;
      recentDeltaTok += add;
    }
    const safeRate = typeof ratePerMin === 'number' && Number.isFinite(ratePerMin) && ratePerMin > 0 ? ratePerMin : 0;
    if (safeRate > 0) liveRatePerMin = safeRate;
    const sampleVal = Math.max(add, Math.round(safeRate / 60));
    if (sampleVal > 0) {
      secBucket += sampleVal;
      liveSpark[SPARK_LEN - 1] = Math.max(liveSpark[SPARK_LEN - 1], secBucket);
      ensureSparkTicker();
    }
    lastFlowAt = now;

    if (autoExpand && (wasIdle || now - lastAutoExpandAt >= 24_000)) {
      liveBriefUntil = now + 4500;
      lastAutoExpandAt = now;
      if (liveRetractT !== null) clearTimeout(liveRetractT);
      liveRetractT = setTimeout(() => {
        liveRetractT = null;
        syncIsland();
      }, 4550);
    }

    renderOrbMeter();
    orb?.setTelemetry(undefined, Math.max(liveRatePerMin, 120_000), 0.78);
    if (livePruneT !== null) clearTimeout(livePruneT);
    livePruneT = setTimeout(() => {
      livePruneT = null;
      recentDeltaTok = 0;
      liveRatePerMin = 0;
      renderOrbMeter();
    }, 4_600);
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
      const dayKey = localTodayKey();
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
    dailySpend = snap.daily_spend ?? null;
    historySpark = (snap.daily_history ?? [])
      .slice(-14)
      .map((d) => Math.max(0, d.total_tokens ?? 0));
    if (prevBase > 0 && todayTok > prevBase) {
      triggerLiveFlow(todayTok - prevBase);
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
    const capSt = capRef?.getState();
    const capOn = Boolean(capSt?.visible);
    const bgBusy = isFlowActive(now) || vis === 'working';
    const liveBriefActive = now < liveBriefUntil;
    const hasSpend = Boolean(formatBallExpandedSpend(dailySpend));
    const showLive = shouldShowLiveCapsule(capOn, bgBusy, hoverPillOn, liveBriefActive, hasSpend);
    const wantExp = capOn || hoverPillOn || showLive;

    root.classList.toggle('is-bg-busy', bgBusy);
    root.classList.toggle('is-expanded', wantExp);
    root.classList.toggle('is-live-flow', showLive);
    root.classList.toggle('is-hover-acts', wantExp && hoverPillOn);
    if (spendChip) {
      const chipTxt = formatBallCollapsedSpend(dailySpend);
      spendChip.textContent = chipTxt;
      spendChip.hidden = !chipTxt;
    }

    if (!wantExp) {
      root.classList.remove('is-spend-pill');
      pill.removeAttribute('title');
      pill.hidden = true;
      pillText.textContent = '';
      if (islandSub) islandSub.textContent = '';
      if (islandSpark) islandSpark.hidden = true;
      if (pillDot) pillDot.hidden = true;
      if (islandActs) islandActs.hidden = true;
      root.dataset.pillKind = '';
      syncExp(false);
      schedPeek();
      return;
    }

    clrPeek();
    unpeek();
    pill.hidden = false;

    const showStop = killSwitched || vis === 'working' || vis === 'approval';
    if (stopBtn) {
      stopBtn.hidden = !showStop;
      stopBtn.classList.toggle('is-resume', killSwitched);
      stopBtn.title = killSwitched
        ? '已急停：点此恢复云电脑连接'
        : '急停：立刻断开云电脑控制';
      stopBtn.innerHTML = killSwitched
        ? '<svg viewBox="0 0 16 16" width="11" height="11" fill="currentColor" aria-hidden="true"><polygon points="5,3.2 13,8 5,12.8"></polygon></svg>'
        : '<svg viewBox="0 0 16 16" width="11" height="11" fill="currentColor" aria-hidden="true"><rect x="3.5" y="3.5" width="9" height="9" rx="1.8"></rect></svg>';
    }
    if (dashBtn) dashBtn.hidden = showStop && !hoverPillOn;
    if (fpBtn) fpBtn.hidden = showStop && !hoverPillOn;

    if (capOn && capSt) {
      root.classList.remove('is-spend-pill');
      pill.removeAttribute('title');
      root.dataset.pillKind = capSt.kind;
      pillText.textContent = capSt.label;
      if (islandSub) islandSub.textContent = capSubText || (killSwitched ? '点右侧按钮可恢复' : vis === 'working' ? '点右侧红钮秒断操控' : '');
      if (islandSpark) islandSpark.hidden = true;
      if (pillDot) pillDot.hidden = false;
      if (islandActs) islandActs.hidden = !(hoverPillOn || showStop);
    } else if (showLive) {
      root.classList.remove('is-spend-pill');
      pill.removeAttribute('title');
      root.dataset.pillKind = '';
      const rateTxt = formatLiveRateChip(liveRatePerMin);
      pillText.textContent = rateTxt || (recentDeltaTok > 0 ? `+${formatOrbCompactTokens(recentDeltaTok)}` : lastMeterTitle);
      if (islandSub) {
        islandSub.textContent = rateTxt || recentDeltaTok > 0 ? lastMeterTitle : lastMeterSub;
      }
      if (islandSpark) islandSpark.hidden = false;
      if (pillDot) pillDot.hidden = true;
      if (islandActs) islandActs.hidden = !(hoverPillOn || showStop);
      renderSparkCanvas();
    } else {
      root.dataset.pillKind = '';
      const expSpend = formatBallExpandedSpend(dailySpend);
      if (expSpend) {
        root.classList.add('is-spend-pill');
        pill.title = `${expSpend.title}（${expSpend.sub}）`;
        const sepIdx = expSpend.title.indexOf(' · ');
        if (sepIdx > 0) {
          const s1 = document.createElement('span');
          s1.className = 'spend-seg';
          s1.textContent = `${expSpend.title.slice(0, sepIdx)} ·`;
          const s2 = document.createElement('span');
          s2.className = 'spend-seg';
          s2.textContent = expSpend.title.slice(sepIdx + 3);
          pillText.replaceChildren(s1, document.createTextNode(' '), s2);
        } else {
          pillText.textContent = expSpend.title;
        }
        if (islandSub) islandSub.textContent = expSpend.sub;
        if (islandSpark) islandSpark.hidden = true;
        if (pillDot) pillDot.hidden = true;
        if (islandActs) islandActs.hidden = false;
      } else {
        root.classList.remove('is-spend-pill');
        pill.removeAttribute('title');
        pillText.textContent = lastMeterTitle;
        if (islandSub) islandSub.textContent = lastMeterSub;
        const showCurve = liveSpark.some((v) => v > 0) || historySpark.length >= 2;
        if (islandSpark) islandSpark.hidden = !showCurve;
        if (pillDot) pillDot.hidden = showCurve;
        if (islandActs) islandActs.hidden = false;
        if (showCurve) renderSparkCanvas();
      }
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

  stopBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    if (killSwitched) q(ipc.releaseKillSwitch());
    else q(ipc.triggerKillSwitch());
  });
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
    killSwitched = Boolean(ev.kill_switched);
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

  trackListen<boolean>(TAURI_EVENTS.BALL_DROP_HOVER, (h) => setDrop(Boolean(h)));
  trackListen<boolean>(TAURI_EVENTS.BALL_DRAG_ENDED, () => { clrDrag(); resync(); schedPeek(); });
  trackListen<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, (u) => {
    if (!u) localStorage.removeItem(SKIN_KEY);
    else if (u.startsWith('data:image/')) localStorage.setItem(SKIN_KEY, u);
    else return;
    paintSkin();
  });
  addEventListener('beforeunload', () => {
    hideHoverPill();
    clrPeek();
    if (dropT !== null) clearTimeout(dropT);
    if (opacitySaveT !== null) clearTimeout(opacitySaveT);
    if (taskDoneT !== null) clearTimeout(taskDoneT);
    if (liveRetractT !== null) clearTimeout(liveRetractT);
    if (livePruneT !== null) clearTimeout(livePruneT);
    if (sparkTickT !== null) clearInterval(sparkTickT);
    for (const u of unlisteners) { try { u(); } catch {} }
    cap.dispose();
    orb?.dispose();
  });
  trackListen<BallProgressEvent>(TAURI_EVENTS.BALL_PROGRESS, (ev) => {
    cap.handleProgress(ev);
  });
  let lastMcpTok = 0;
  trackListen<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (st) => {
    const t = st.session?.total_tokens ?? 0;
    if (lastMcpTok > 0 && t > lastMcpTok) {
      triggerLiveFlow(t - lastMcpTok);
    }
    lastMcpTok = t;
  });
  trackListen<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, ingestMonitorRate);
  trackListen<{ tool_id: string; delta_tokens: number; est_rate_tok_per_min: number }>(
    TAURI_EVENTS.BALL_LIVE_PULSE,
    (p) => {
      if ((p.delta_tokens ?? 0) > 0) {
        triggerLiveFlow(p.delta_tokens, p.est_rate_tok_per_min, false);
      }
    },
  );
  trackListen<boolean>(TAURI_EVENTS.BALL_PASSTHROUGH, (on) => {
    root.classList.toggle('is-passthrough', Boolean(on));
  });
  trackListen<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (v) => {
    orb?.setVisible?.(Boolean(v));
  });
  trackListen<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    budgetAmount = p.daily_budget_amount || 0;
    budgetCurrency = p.daily_budget_currency || 'CNY';
    applyOpacity(p.ball_opacity ?? 100);
    if (p.ball_size) applyBallSize(p.ball_size);
    evalBudgetAlert();
  });
  trackListen<TaskCompletedEvent>(TAURI_EVENTS.TASK_COMPLETED, (ev) => {
    root.classList.remove('is-task-done');
    void root.offsetWidth;
    root.classList.add('is-task-done');
    capSubText = `耗时 ${formatDurationBrief(ev.duration_secs)} · 点击查看`;
    cap.handleProgress({ label: `✓ ${ev.tool_label} 任务完成`, kind: 'done', ttl_ms: 4800 });
    if (taskDoneT !== null) clearTimeout(taskDoneT);
    taskDoneT = setTimeout(() => { taskDoneT = null; root.classList.remove('is-task-done'); }, 4800);
    if (ev.play_sound) playSoftChime();
  });
  trackListen<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (ev) => {
    applyPresetClass(ev.appearance?.theme_preset);
  });
  trackListen<BallStateEvent>(TAURI_EVENTS.BALL_STATE, applyState);
  void ipc.getAppState().then((s) => {
    applyPresetClass(s.config.appearance?.theme_preset);
    budgetAmount = s.config.daily_budget_amount ?? 0;
    budgetCurrency = s.config.daily_budget_currency ?? 'CNY';
    applyOpacity(s.config.ball_opacity ?? 100);
    applyBallSize(s.config.ball_size);
    evalBudgetAlert();
    applyState({
      tunnel_kind: s.config.tunnel_kind, tunnel_phase: s.tunnel_state.phase, has_working_job: s.active_jobs_count > 0,
      has_pending_approval: s.pending_approvals_count > 0, kill_switched: s.kill_switched, label: s.kill_switched ? '已急停' : '',
      skin: s.config.skin, edge_peek: Boolean(s.config.stealth.edge_peek), latency_ms: s.tunnel_state.phase === 'Online' ? s.tunnel_state.latency_ms : null,
    });
  }).catch(() => {});
  void ipc.getTokenStats().then((s) => {
    lastMcpTok = s.session?.total_tokens ?? 0;
  }).catch(() => {});
  void ipc.getMonitorSnapshot().then(ingestMonitorRate).catch(() => {});
}

if (typeof document !== 'undefined') {
  const start = () => {
    installBrandGuard();
    initBallUi();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}
