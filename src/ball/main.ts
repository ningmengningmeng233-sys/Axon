import { ipc, listenEvent, TAURI_EVENTS, warmIpc } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallPrefsPayload, BallProgressEvent, BallStateEvent, MonitorSnapshot, TaskCompletedEvent, TokenStatsSnapshot, TunnelState } from '../shared/ipc.ts';
import { classifyLatencyTier, computeOrbTelemetry, createOrbCanvasController, mapStateToMotionMode, normalizeOrbSkin, recommendedOrbSkinForTheme } from './orb_canvas.ts';
import type { OrbNetTier, OrbSkinId, OrbTelemetry } from './orb_canvas.ts';

export { classifyLatencyTier, computeOrbTelemetry, mapStateToMotionMode, normalizeOrbSkin, recommendedOrbSkinForTheme };
export type { OrbNetTier, OrbSkinId, OrbTelemetry };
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

export function isRightDocked(screenX: number, outerWidth: number, availLeft: number, availWidth: number, pillLeft = false): boolean {
  const orbX = pillLeft && outerWidth > 80 ? screenX + outerWidth - 72 : screenX;
  return orbX + 36 >= availLeft + availWidth / 2 || orbX + 236 > availLeft + availWidth;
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

function initBallUi(): void {
  warmIpc();
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const root = $('orb-root'), wrap = $('orb-wrap'), cv = $<HTMLCanvasElement>('orb-canvas');
  const img = $<HTMLImageElement>('orb-skin-img'), pill = $('orb-pill'), pillText = $('pill-text');
  if (!root || !img || !pill || !pillText) return;

  const orb = cv ? createOrbCanvasController(cv, (c1, c2, c3, spin, aa) => {
    const s = root.style;
    s.setProperty('--c1', c1); s.setProperty('--c2', c2); s.setProperty('--c3', c3);
    s.setProperty('--aura', c1 + Math.round(Math.max(0.2, Math.min(0.9, aa)) * 255).toString(16).padStart(2, '0'));
  }) : null;
  let lastTok = 0, peekOn = false, peekT: number | null = null, dropT: number | null = null;
  let mcpRate = 0, monitorRate = 0, lastMonToday = -1, lastMonAt = 0, lastTrafficAt = 0, decayT: number | null = null;
  let vis: BallVisualState = 'off', skin: OrbSkinId = 'prism';

  const clrDecay = () => { if (decayT !== null) { clearTimeout(decayT); decayT = null; } };
  const pushLiveRate = (pulse = 0) => {
    const combined = Math.max(mcpRate, monitorRate);
    orb?.setTelemetry(undefined, combined, pulse);
    clrDecay();
    // Self-stopping idle cooldown timer: smoothly cools orb back to calm resting color when traffic pauses
    if (combined > 0) {
      decayT = setTimeout(() => {
        decayT = null;
        if (Date.now() - lastTrafficAt < 18_000) {
          pushLiveRate(0);
          return;
        }
        mcpRate = mcpRate < 150 ? 0 : Math.round(mcpRate * 0.58);
        monitorRate = monitorRate < 150 ? 0 : Math.round(monitorRate * 0.58);
        pushLiveRate(0);
      }, 6_000);
    }
  };
  let todayCostUsd = 0, usdToCny = 7.2;
  let budgetAmount = 0, budgetCurrency = 'CNY', budgetNotifiedDay = '';
  let ballOpacity = 100, opacitySaveT: number | null = null, taskDoneT: number | null = null;
  const applyOpacity = (pct: number) => {
    ballOpacity = Math.max(25, Math.min(100, Math.round(pct)));
    root.style.opacity = String(ballOpacity / 100);
  };
  const evalBudgetAlert = () => {
    if (budgetAmount <= 0 || !Number.isFinite(todayCostUsd)) {
      root.classList.remove('budget-warn', 'budget-over');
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
    todayCostUsd = snap.periods?.today?.cost_usd ?? 0;
    usdToCny = snap.usd_to_cny || 7.2;
    evalBudgetAlert();
    const todayTok = snap.periods?.today?.total_tokens ?? 0;
    const now = Date.now();
    if (lastMonToday >= 0 && todayTok > lastMonToday && lastMonAt > 0) {
      const delta = todayTok - lastMonToday;
      const elapsedMin = Math.max(0.5, (now - lastMonAt) / 60_000);
      monitorRate = Math.round(delta / elapsedMin);
      lastTrafficAt = now;
      const pulse = Math.min(0.5, 0.12 + Math.log10(1 + delta / 10000) * 0.16);
      pushLiveRate(pulse);
    }
    lastMonToday = todayTok;
    lastMonAt = now;
  };

  const q = (p: Promise<unknown>) => { void p.catch(() => {}); };
  const unpeek = () => root.classList.remove('is-peeking-left', 'is-peeking-right');
  const clrPeek = () => { if (peekT !== null) { clearTimeout(peekT); peekT = null; } };
  const setDrop = (h: boolean) => {
    if (dropT !== null) { clearTimeout(dropT); dropT = null; }
    root.classList.toggle('is-drop-hover', h);
    if (h) dropT = setTimeout(() => { dropT = null; root.classList.remove('is-drop-hover'); }, 4000);
  };
  const rightDock = () => isRightDocked(screenX, outerWidth || 72, (screen as Screen & { availLeft?: number }).availLeft ?? 0, screen.availWidth, root.classList.contains('is-pill-left'));
  const syncExp = (exp: boolean) => {
    if (exp) { root.classList.toggle('is-pill-left', rightDock()); q(ipc.expandBallWindow(true, false)); }
    else { q(ipc.expandBallWindow(false, false)); root.classList.remove('is-pill-left'); }
  };

  let capRef: BallCapsuleController | null = null;
  const schedPeek = () => {
    clrPeek(); unpeek();
    if (!peekOn || vis === 'approval' || vis === 'working' || capRef?.isVisible()) return;
    peekT = setTimeout(() => {
      if (capRef?.isVisible()) return;
      const pos = computeEdgePeekPosition(screenX, screenY, screen.availWidth, 72, (screen as Screen & { availLeft?: number }).availLeft ?? 0);
      if (pos.edge !== 'none') root.classList.add(`is-peeking-${pos.edge}`);
    }, 3000);
  };

  const cap = createBallCapsuleController({
    onRender: (s) => {
      pill.hidden = !s.visible; pillText.textContent = s.visible ? s.label : '';
      root.dataset.pillKind = s.visible ? s.kind : '';
      if (s.visible) { clrPeek(); unpeek(); } else schedPeek();
    },
    onExpandChange: (exp) => {
      syncExp(exp);
      if (!exp && outerWidth > 80) setTimeout(() => { if (!cap.isVisible() && outerWidth > 80) syncExp(false); }, 250);
    },
  });
  capRef = cap;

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
    if (ev.latency_ms !== undefined) orb?.setTelemetry(ev.latency_ms);
    if (ev.rate_tok_per_min !== undefined) {
      mcpRate = Math.max(0, Math.round(ev.rate_tok_per_min));
      if (mcpRate > 0) lastTrafficAt = Date.now();
      pushLiveRate(0);
    }
    paintSkin();
    cap.handleState(ev, vis);
    schedPeek();
  };

  addEventListener('storage', (e) => { if (e.key === SKIN_KEY) paintSkin(); });
  root.addEventListener('mouseenter', () => { clrPeek(); unpeek(); orb?.setPointer(0, 0, true); });
  wrap?.addEventListener('pointermove', (e) => {
    const r = wrap.getBoundingClientRect();
    orb?.setPointer(((e.clientX - r.left) / Math.max(1, r.width) - 0.5) * 2, ((e.clientY - r.top) / Math.max(1, r.height) - 0.5) * 2, true);
  });
  root.addEventListener('mouseleave', () => { setDrop(false); orb?.setPointer(0, 0, false); schedPeek(); });
  addEventListener('blur', () => setDrop(false));

  let pid: number | null = null, sx0 = 0, sy0 = 0, ldx = 0, ldy = 0, drag = false, rafP = false, hw = false;
  let begP: Promise<boolean> | null = null;
  const clrDrag = () => { pid = null; drag = rafP = hw = false; begP = null; root.classList.remove('is-dragging'); orb?.setDragging(false); };
  const resync = () => {
    if (!cap.isVisible() && outerWidth > 80) syncExp(false);
    else if (cap.isVisible()) { root.classList.toggle('is-pill-left', rightDock()); if (outerWidth <= 80) syncExp(true); }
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
    if (!drag) { if (Math.hypot(e.screenX - sx0, e.screenY - sy0) <= 4) return; drag = true; orb?.setDragging(true); return q(ipc.updateBallDrag(ldx, ldy)); }
    if (!rafP) { rafP = true; requestAnimationFrame(() => { rafP = false; if (drag && !hw) q(ipc.updateBallDrag(ldx, ldy)); }); }
  });
  addEventListener('pointerup', (e) => { if (pid !== null && e.pointerId === pid) endGest(e.button === 0); else if (root.classList.contains('is-dragging')) clrDrag(); });
  addEventListener('pointercancel', () => { if (pid !== null) endGest(false); else if (root.classList.contains('is-dragging')) clrDrag(); });
  root.addEventListener('contextmenu', (e) => { e.preventDefault(); q(ipc.showBallContextMenu()); });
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
  addEventListener('beforeunload', () => { clrDecay(); cap.dispose(); orb?.dispose(); });
  void listenEvent<BallProgressEvent>(TAURI_EVENTS.BALL_PROGRESS, (ev) => {
    cap.handleProgress(ev);
    if (ev.kind === 'read' || ev.kind === 'write' || ev.kind === 'done') orb?.setTelemetry(undefined, undefined, ev.kind === 'write' ? 0.45 : 0.3);
  });
  void listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (st) => {
    const t = st.session?.total_tokens ?? 0;
    const pulse = t > lastTok ? Math.min(0.6, 0.15 + Math.log10(1 + (t - lastTok) / 800) * 0.2) : 0;
    lastTok = t;
    mcpRate = Math.max(0, Math.round(st.rate_tok_per_min || 0));
    if (mcpRate > 0) lastTrafficAt = Date.now();
    pushLiveRate(pulse);
  });
  void listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, ingestMonitorRate);
  void listenEvent<{ tool_id: string; delta_tokens: number; est_rate_tok_per_min: number }>(
    TAURI_EVENTS.BALL_LIVE_PULSE,
    (p) => {
      const r = Math.max(0, Math.round(p.est_rate_tok_per_min || 0));
      if (r <= 0) return;
      monitorRate = Math.max(r, Math.round(monitorRate * 0.72 + r * 0.45));
      lastTrafficAt = Date.now();
      const pulse = Math.min(0.85, 0.24 + Math.log10(1 + Math.max(100, p.delta_tokens || 0) / 1500) * 0.22);
      pushLiveRate(pulse);
    },
  );
  void listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (ts) => orb?.setTelemetry(ts.phase === 'Online' ? ts.latency_ms : null));
  void listenEvent<boolean>(TAURI_EVENTS.BALL_PASSTHROUGH, (on) => {
    root.classList.toggle('is-passthrough', Boolean(on));
  });
  void listenEvent<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    budgetAmount = p.daily_budget_amount || 0;
    budgetCurrency = p.daily_budget_currency || 'CNY';
    applyOpacity(p.ball_opacity ?? 100);
    evalBudgetAlert();
  });
  void listenEvent<TaskCompletedEvent>(TAURI_EVENTS.TASK_COMPLETED, (ev) => {
    root.classList.remove('is-task-done');
    void root.offsetWidth;
    root.classList.add('is-task-done');
    if (taskDoneT !== null) clearTimeout(taskDoneT);
    taskDoneT = setTimeout(() => { taskDoneT = null; root.classList.remove('is-task-done'); }, 2400);
    orb?.setTelemetry(undefined, undefined, 0.55);
    if (ev.play_sound) playSoftChime();
  });
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (ev) => {
    orb?.setThemePreset(ev.appearance?.theme_preset);
  });
  void listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, applyState);
  void ipc.getAppState().then((s) => {
    orb?.setThemePreset(s.config.appearance?.theme_preset);
    budgetAmount = s.config.daily_budget_amount ?? 0;
    budgetCurrency = s.config.daily_budget_currency ?? 'CNY';
    applyOpacity(s.config.ball_opacity ?? 100);
    evalBudgetAlert();
    applyState({
      tunnel_kind: s.config.tunnel_kind, tunnel_phase: s.tunnel_state.phase, has_working_job: s.active_jobs_count > 0,
      has_pending_approval: s.pending_approvals_count > 0, kill_switched: s.kill_switched, label: s.kill_switched ? '已熔断' : '',
      skin: s.config.skin, edge_peek: s.config.stealth.edge_peek, latency_ms: s.tunnel_state.phase === 'Online' ? s.tunnel_state.latency_ms : null,
    });
  }).catch(() => {});
  void ipc.getTokenStats().then((s) => {
    lastTok = s.session?.total_tokens ?? 0;
    mcpRate = Math.max(0, Math.round(s.rate_tok_per_min || 0));
    if (mcpRate > 0) lastTrafficAt = Date.now();
    pushLiveRate(0);
  }).catch(() => {});
  void ipc.getMonitorSnapshot().then(ingestMonitorRate).catch(() => {});
}

if (typeof document !== 'undefined') {
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initBallUi);
  else initBallUi();
}
