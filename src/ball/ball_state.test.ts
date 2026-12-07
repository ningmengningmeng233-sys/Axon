import test from 'node:test';
import assert from 'node:assert/strict';
import {
  BALL_SIZE_DIMS,
  computeEdgePeekPosition,
  computeOrbMeter,
  computeOrbTelemetry,
  computeTokenSparkPoints,
  computeUsageColorPalette,
  createBallCapsuleController,
  formatBallCollapsedSpend,
  formatBallExpandedSpend,
  formatOrbCompactTokens,
  isRightDocked,
  mapTunnelToBallState,
  normalizeOrbSize,
  normalizeOrbSkin,
  shouldShowLiveCapsule,
} from './main.ts';
import type { BallStateEvent } from '../shared/ipc.ts';

function makeBaseState(overrides: Partial<BallStateEvent> = {}): BallStateEvent {
  return {
    tunnel_kind: 'ngrok',
    tunnel_phase: 'Online',
    has_working_job: false,
    has_pending_approval: false,
    kill_switched: false,
    label: '',
    skin: 'glass',
    edge_peek: false,
    ...overrides,
  };
}

function createFakeTimers() {
  let nextId = 1;
  const tasks = new Map<number, { fn: () => void; ms: number }>();
  return {
    setTimer: (fn: () => void, ms: number) => {
      const id = nextId++;
      tasks.set(id, { fn, ms });
      return id;
    },
    clearTimer: (id: unknown) => {
      tasks.delete(id as number);
    },
    fireAll: () => {
      for (const [id, task] of [...tasks.entries()]) {
        tasks.delete(id);
        task.fn();
      }
    },
    pendingCount: () => tasks.size,
    getTaskMs: (id: number) => tasks.get(id)?.ms,
  };
}

test('maps 6 visual states with approval and working priority', () => {
  assert.equal(mapTunnelToBallState('ngrok', 'Off', false, false), 'off');
  assert.equal(mapTunnelToBallState('ngrok', 'Starting', false, false), 'starting');
  assert.equal(mapTunnelToBallState('ngrok', 'Online', false, false), 'ready');
  assert.equal(mapTunnelToBallState('ngrok', 'Online', true, false), 'working');
  assert.equal(mapTunnelToBallState('ngrok', 'DegradedReconnecting', false, false), 'reconnecting');
  assert.equal(mapTunnelToBallState('ngrok', 'Online', true, true), 'approval');
});

test('computes 8px crescent peek on left and right screen edges', () => {
  assert.deepEqual(computeEdgePeekPosition(12, 200, 1920, 60), { edge: 'left', peekX: -52 });
  assert.deepEqual(computeEdgePeekPosition(1855, 200, 1920, 60), { edge: 'right', peekX: 1912 });
  assert.deepEqual(computeEdgePeekPosition(500, 200, 1920, 60), { edge: 'none', peekX: 500 });
});

test('transient ball://progress expands pill and auto-collapses after ttl_ms', () => {
  const timers = createFakeTimers();
  const expandCalls: boolean[] = [];
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    onExpandChange: (exp) => expandCalls.push(exp),
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '读取 foo.ts', kind: 'read', ttl_ms: 3000 });
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '读取 foo.ts');
  assert.equal(ctrl.getState().kind, 'read');
  assert.equal(ctrl.getState().persistent, false);
  assert.deepEqual(expandCalls, [true]);
  assert.equal(timers.pendingCount(), 1);

  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
  assert.deepEqual(expandCalls, [true, false]);
});

test('superseding progress resets timer and stale generation cannot collapse newer pill', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '读取 a.ts', kind: 'read', ttl_ms: 3000 });
  const staleGen = ctrl.getState().generation;
  ctrl.handleProgress({ label: '修改 b.ts', kind: 'write', ttl_ms: 3000 });
  assert.equal(ctrl.getState().label, '修改 b.ts');
  assert.equal(ctrl.getState().kind, 'write');

  // Stale generation expiry must be ignored
  ctrl.expire(staleGen);
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '修改 b.ts');

  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
});

test('routine ball://state tick with empty label does not clobber active transient pill', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '已放行', kind: 'done', ttl_ms: 1500 });
  ctrl.handleState(makeBaseState({ label: '' }), 'ready');

  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '已放行');

  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
});

test('persistent approval and kill_switched override transient pill and clear when resolved', () => {
  const timers = createFakeTimers();
  const expandCalls: boolean[] = [];
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    onExpandChange: (exp) => expandCalls.push(exp),
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '读取 a.ts', kind: 'read', ttl_ms: 3000 });
  ctrl.handleState(makeBaseState({ has_pending_approval: true, label: '待审批' }), 'approval');
  assert.equal(ctrl.getState().persistent, true);
  assert.equal(ctrl.getState().kind, 'approval');
  assert.equal(timers.pendingCount(), 0);

  // Resolving approval clears persistent capsule cleanly
  ctrl.handleState(makeBaseState({ has_pending_approval: false, label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), false);
  assert.deepEqual(expandCalls, [true, false]);

  // Kill switch persistent pill
  ctrl.handleState(makeBaseState({ kill_switched: true, label: '' }), 'approval');
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '已急停');
  assert.equal(ctrl.getState().persistent, true);
});

test('isRightDocked detects right-side and right-edge positions', () => {
  assert.equal(isRightDocked(1740, 72, 0, 1920), true);
  assert.equal(isRightDocked(1000, 72, 0, 1920), true);
  assert.equal(isRightDocked(40, 72, 0, 1920), false);
});

test('empty-label persistent or approval progress does not interrupt active capsule', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '读取 foo.ts', kind: 'read', ttl_ms: 3000 });
  ctrl.handleProgress({ label: '   ', kind: 'approval', ttl_ms: 3000 });
  ctrl.handleProgress({ label: '', kind: 'read', ttl_ms: 0 });

  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '读取 foo.ts');
  assert.equal(ctrl.getState().persistent, false);
  assert.equal(timers.pendingCount(), 1);

  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
});

test('routine ball://state heartbeat does not clobber progress-originated persistent capsule', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  // Case 1: persistent read/write via ttl_ms <= 0
  ctrl.handleProgress({ label: '持久只读提示', kind: 'read', ttl_ms: -1 });
  ctrl.handleState(makeBaseState({ has_pending_approval: false, kill_switched: false, label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '持久只读提示');
  assert.equal(ctrl.getState().persistent, true);

  // Case 2: approval progress before ball://state flips has_pending_approval=true
  ctrl.handleProgress({ label: '等待确认', kind: 'approval', ttl_ms: 3000 });
  ctrl.handleState(makeBaseState({ has_pending_approval: false, kill_switched: false, label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '等待确认');
  assert.equal(ctrl.getState().persistent, true);

  // Case 3: once state syncs has_pending_approval=true and then resolves, state clears cleanly
  ctrl.handleState(makeBaseState({ has_pending_approval: true, label: '待审批' }), 'approval');
  assert.equal(ctrl.isVisible(), true);
  ctrl.handleState(makeBaseState({ has_pending_approval: false, label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), false);

  // Case 4: transient progress after state-persistent does not leave stale persistentSource
  ctrl.handleProgress({ label: '读取 bar.ts', kind: 'read', ttl_ms: 3000 });
  assert.equal(ctrl.getState().persistent, false);
  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
});

test('computeEdgePeekPosition supports multi-monitor availLeft and isRightDocked is width-stable', () => {
  // Right monitor [1920, 3840)
  assert.deepEqual(computeEdgePeekPosition(1930, 200, 1920, 72, 1920), { edge: 'left', peekX: 1856 });
  assert.deepEqual(computeEdgePeekPosition(3760, 200, 1920, 72, 1920), { edge: 'right', peekX: 3832 });
  assert.deepEqual(computeEdgePeekPosition(2800, 200, 1920, 72, 1920), { edge: 'none', peekX: 2800 });

  // Left monitor [-1920, 0)
  assert.deepEqual(computeEdgePeekPosition(-1910, 200, 1920, 72, -1920), { edge: 'left', peekX: -1984 });
  assert.deepEqual(computeEdgePeekPosition(-80, 200, 1920, 72, -1920), { edge: 'right', peekX: -8 });

  // Stability across collapsed (72px) and expanded (236px) near centerline
  assert.equal(isRightDocked(900, 72, 0, 1920), false);
  assert.equal(isRightDocked(900, 236, 0, 1920, false), false);

  // Right-docked shifted left on expand (orb at x=940, expanded window at x=776, pillLeft=true)
  assert.equal(isRightDocked(940, 72, 0, 1920, false), true);
  assert.equal(isRightDocked(776, 236, 0, 1920, true), true);
});

test('normalizes all 7 built-in orb skins (including prism) and maps visual states to motion modes', () => {
  assert.equal(normalizeOrbSkin('prism'), 'prism');
  assert.equal(normalizeOrbSkin('bridge'), 'bridge');
  assert.equal(normalizeOrbSkin('particles'), 'bridge');
  assert.equal(normalizeOrbSkin('plasma'), 'plasma');
  assert.equal(normalizeOrbSkin('galaxy'), 'galaxy');
  assert.equal(normalizeOrbSkin('glass'), 'glass');
  assert.equal(normalizeOrbSkin('caustic'), 'caustic');
  assert.equal(normalizeOrbSkin('light'), 'light');
  assert.equal(normalizeOrbSkin('unknown'), 'prism');
  assert.equal(normalizeOrbSkin(undefined), 'prism');
  assert.equal(normalizeOrbSkin(null), 'prism');
  assert.equal(normalizeOrbSkin(''), 'prism');
});

test('warn progress pill is non-persistent and auto-collapses after ttl_ms', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '图片超过 380KB', kind: 'warn', ttl_ms: 2500 });
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().kind, 'warn');
  assert.equal(ctrl.getState().persistent, false);
  assert.equal(timers.pendingCount(), 1);

  timers.fireAll();
  assert.equal(ctrl.isVisible(), false);
});

test('orb telemetry adapts color & energy smoothly across 5 real traffic speed tiers without false red', () => {
  const idle = computeOrbTelemetry('ready', 40, 0, 0);
  const slowNetIdle = computeOrbTelemetry('ready', 2014, 0, 0);
  const lightWorking = computeOrbTelemetry('working', 680, 1200, 0.45);
  const midFlow = computeOrbTelemetry('working', 40, 80_000, 0.2);
  const heavyFlow = computeOrbTelemetry('working', 40, 500_000, 0.3);
  const extremeFlow = computeOrbTelemetry('working', 40, 2_800_000, 0.5);

  // Idle and light working stay cool emerald-cyan / lake-blue (NEVER false red even on high latency!)
  assert.ok(idle.c1[1] > idle.c1[0] + 100);
  assert.ok(slowNetIdle.c1[1] > slowNetIdle.c1[0] + 100);
  assert.ok(lightWorking.c1[1] > lightWorking.c1[0] + 80);
  assert.ok(lightWorking.speed > idle.speed + 0.5);
  // Medium shifts indigo-violet, heavy shifts amber-gold, extreme shifts coral-red
  assert.ok(midFlow.traffic > 0.45 && midFlow.traffic < 0.65);
  assert.ok(midFlow.c1[2] > midFlow.c1[0] + 80);
  assert.ok(heavyFlow.traffic > 0.70 && heavyFlow.traffic < 0.88);
  assert.ok(heavyFlow.c1[0] > 210 && heavyFlow.c1[1] > 130);
  assert.ok(extremeFlow.traffic > 0.95);
  assert.ok(extremeFlow.c1[0] > 235 && extremeFlow.c2[0] > 220 && extremeFlow.c2[1] < 100);
  assert.ok(extremeFlow.speed > idle.speed + 1.8);

  // Approval and calm-off preserve distinct palettes; local AI traffic still lights up the orb even when remote bridge is off!
  const alert = computeOrbTelemetry('approval', 40, 0, 0);
  assert.ok(alert.c1[0] > 220 && alert.c1[1] < 90);
  const offIdle = computeOrbTelemetry('off', 2014, 0, 0);
  assert.equal(offIdle.traffic, 0);
  const offLocalActive = computeOrbTelemetry('off', 40, 80_000, 0.3);
  assert.ok(offLocalActive.traffic > 0.48);
  assert.ok(offLocalActive.speed > offIdle.speed + 0.8);
});

test('orb harmonizes palette with active UI theme preset', () => {
  const warmIdle = computeOrbTelemetry('ready', 50, 0, 0, 'warm-carbon');
  assert.ok(warmIdle.c1[0] > warmIdle.c1[2] + 90);
  assert.ok(warmIdle.c2[0] > warmIdle.c2[2] + 100);

  const obsidianIdle = computeOrbTelemetry('ready', 50, 0, 0, 'obsidian-prism');
  assert.ok(obsidianIdle.c1[2] > obsidianIdle.c1[0] + 100);

  const daylightIdle = computeOrbTelemetry('ready', 50, 0, 0, 'daylight-crystal');
  assert.ok(daylightIdle.c1[2] > daylightIdle.c1[0] + 150);
});

test('computeOrbMeter maps budget and 7-day daily average scales into deterministic tiers and ring fill', () => {
  assert.equal(formatOrbCompactTokens(0), '0');
  assert.equal(formatOrbCompactTokens(12_400), '12.4K');
  assert.equal(formatOrbCompactTokens(673_000_000), '673M');
  assert.equal(formatOrbCompactTokens(1_850_000_000), '1.9B');

  // Budget ruler takes priority when daily budget is configured
  const budgetCalm = computeOrbMeter({
    todayTokens: 500_000,
    todayCostUsd: 5,
    usdToCny: 7.2,
    budgetAmount: 100,
    budgetCurrency: 'CNY',
    avg7dTokens: 400_000,
  });
  assert.equal(budgetCalm.mode, 'budget');
  assert.equal(budgetCalm.scaleLabel, '日预算');
  assert.equal(budgetCalm.percent, 36);
  assert.equal(budgetCalm.tier, 'calm');

  const budgetHot = computeOrbMeter({
    todayTokens: 900_000,
    todayCostUsd: 14,
    usdToCny: 7.2,
    budgetAmount: 100,
    budgetCurrency: 'CNY',
    avg7dTokens: 400_000,
  });
  assert.equal(budgetHot.tier, 'hot');

  // Without budget, falls back cleanly to 7-day daily average ruler (4-tier spectrum)
  const avgActive = computeOrbMeter({
    todayTokens: 750_000,
    todayCostUsd: 1,
    usdToCny: 7.2,
    budgetAmount: 0,
    budgetCurrency: 'CNY',
    avg7dTokens: 1_000_000,
  });
  assert.equal(avgActive.mode, 'avg7d');
  assert.equal(avgActive.scaleLabel, '近7日均');
  assert.equal(avgActive.percent, 75);
  assert.equal(avgActive.tier, 'active');

  const avgWarm = computeOrbMeter({
    todayTokens: 1_050_000,
    todayCostUsd: 1.5,
    usdToCny: 7.2,
    budgetAmount: 0,
    budgetCurrency: 'CNY',
    avg7dTokens: 1_000_000,
  });
  assert.equal(avgWarm.tier, 'warm');

  const avgHot = computeOrbMeter({
    todayTokens: 1_450_000,
    todayCostUsd: 2.2,
    usdToCny: 7.2,
    budgetAmount: 0,
    budgetCurrency: 'CNY',
    avg7dTokens: 1_000_000,
  });
  assert.equal(avgHot.tier, 'hot');
});

test('usage color palette shifts distinctly across 4 tiers, supports 3 size gears, and plots smooth Token sparkline', () => {
  const calm = computeUsageColorPalette(0.2);
  const active = computeUsageColorPalette(0.75);
  const warm = computeUsageColorPalette(1.08);
  const hot = computeUsageColorPalette(1.55);

  // Calm is emerald/teal (G dominant), active is blue-violet (B dominant), warm is amber (R+G), hot is crimson (R >> G)
  assert.ok(calm.c1[1] > calm.c1[0] + 100);
  assert.ok(active.c1[2] > active.c1[0] + 100);
  assert.ok(warm.c1[0] > 220 && warm.c1[1] > 120 && warm.c1[2] < 80);
  assert.ok(hot.c1[0] > 220 && hot.c1[0] > hot.c1[1] + 140);
  assert.ok(hot.energy > warm.energy && warm.energy > active.energy && active.energy > calm.energy);

  assert.equal(normalizeOrbSize('sm'), 'sm');
  assert.equal(normalizeOrbSize('lg'), 'lg');
  assert.equal(normalizeOrbSize('unknown'), 'md');
  assert.ok(BALL_SIZE_DIMS.sm.collapsed < BALL_SIZE_DIMS.md.collapsed);
  assert.ok(BALL_SIZE_DIMS.md.collapsed < BALL_SIZE_DIMS.lg.collapsed);

  const pts = computeTokenSparkPoints([0, 500, 12_000, 80_000, 4_000, 180_000], 168, 44);
  assert.equal(pts.length, 6);
  // Zero lies on the baseline; highest sample reaches near the top padding
  assert.ok(pts[0].y > pts[5].y);
  assert.ok(pts[3].y < pts[4].y);
  assert.ok(pts.every((p) => Number.isFinite(p.x) && Number.isFinite(p.y)));
});

test('first-connected bubble is preserved over ready heartbeat and approval red pill takes priority', () => {
  const timers = createFakeTimers();
  const ctrl = createBallCapsuleController({
    onRender: () => {},
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  ctrl.handleProgress({ label: '云电脑已经连上了', kind: 'done', ttl_ms: 4200 });
  ctrl.handleState(makeBaseState({ label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), true);
  assert.equal(ctrl.getState().label, '云电脑已经连上了');
  assert.equal(ctrl.getState().persistent, false);

  // Pending approval overrides and persists until approved/denied
  ctrl.handleState(makeBaseState({ has_pending_approval: true, label: '等你点头确认' }), 'approval');
  assert.equal(ctrl.getState().kind, 'approval');
  assert.equal(ctrl.getState().label, '等你点头确认');
  assert.equal(ctrl.getState().persistent, true);

  ctrl.handleState(makeBaseState({ has_pending_approval: false, label: '' }), 'ready');
  assert.equal(ctrl.isVisible(), false);
});

test('M4 ball spend formatters and expanded size tiers prevent truncation and hide zero spend', () => {
  assert.deepEqual(BALL_SIZE_DIMS.sm, { collapsed: 50, expanded: 268 });
  assert.deepEqual(BALL_SIZE_DIMS.md, { collapsed: 58, expanded: 292 });
  assert.deepEqual(BALL_SIZE_DIMS.lg, { collapsed: 72, expanded: 320 });

  assert.equal(formatBallCollapsedSpend(null), '');
  assert.equal(
    formatBallCollapsedSpend({
      date: '2026-12-06',
      actual_cny: 0,
      actual_usd: 0,
      estimated_cny: 0,
      estimated_usd: 0,
      has_actual: false,
      has_estimated: false,
      has_data: false,
      payg_channels_count: 0,
    }),
    '',
  );
  assert.equal(
    formatBallExpandedSpend({
      date: '2026-12-06',
      actual_cny: 0,
      actual_usd: 0,
      estimated_cny: 0,
      estimated_usd: 0,
      has_actual: false,
      has_estimated: false,
      has_data: false,
      payg_channels_count: 0,
    }),
    null,
  );

  // Actual spend takes priority for collapsed chip
  assert.equal(
    formatBallCollapsedSpend({
      date: '2026-12-06',
      actual_cny: 3.12,
      actual_usd: 0.43,
      estimated_cny: 12.4,
      estimated_usd: 1.72,
      has_actual: true,
      has_estimated: true,
      has_data: true,
      payg_channels_count: 1,
    }),
    '¥3.1',
  );
  assert.equal(
    formatBallCollapsedSpend({
      date: '2026-12-06',
      actual_cny: 15.8,
      actual_usd: 2.2,
      estimated_cny: 20,
      estimated_usd: 2.7,
      has_actual: true,
      has_estimated: true,
      has_data: true,
      payg_channels_count: 1,
    }),
    '¥16',
  );

  // Subscription-only / estimated spend shows "约¥..."
  assert.equal(
    formatBallCollapsedSpend({
      date: '2026-12-06',
      actual_cny: 0,
      actual_usd: 0,
      estimated_cny: 12.34,
      estimated_usd: 1.71,
      has_actual: false,
      has_estimated: true,
      has_data: true,
      payg_channels_count: 0,
    }),
    '约¥12',
  );

  assert.deepEqual(
    formatBallExpandedSpend({
      date: '2026-12-06',
      actual_cny: 3.5,
      actual_usd: 0.49,
      estimated_cny: 12.34,
      estimated_usd: 1.71,
      has_actual: true,
      has_estimated: true,
      has_data: true,
      payg_channels_count: 1,
    }),
    {
      title: '今天实扣 ¥3.50 · 约值 ¥12.34',
      sub: '按今天开机以来余额变化计算',
    },
  );
});

test('hovering over ball prioritizes daily spend pill over background live flow pulse', () => {
  assert.equal(shouldShowLiveCapsule(false, true, true, false, true), false);
  assert.equal(shouldShowLiveCapsule(false, true, true, true, true), false);
  assert.equal(shouldShowLiveCapsule(false, true, true, false, false), true);
  assert.equal(shouldShowLiveCapsule(false, true, false, true, true), true);
  assert.equal(shouldShowLiveCapsule(false, true, false, false, true), false);
  assert.equal(shouldShowLiveCapsule(true, true, true, true, false), false);
});
