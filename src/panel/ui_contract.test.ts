import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  buildHeatmapModel,
  buildMcpConfigSnippet,
  buildMiniCardViewModel,
  buildTrendPaths,
  buildUniversalCopyPayload,
  completeWorkspaceSwitch,
  computeSettingsSearchVisibility,
  countUndoableCheckpoints,
  createWorkspaceRulesLoader,
  formatActivityTime,
  formatCompactTokens,
  formatTunnelRetryStatus,
  groupActivitiesFallback,
  isLocalFallbackState,
  isMiniCardViewport,
  nextWindowBehavior,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
} from './main.ts';
import { resolveCommandEdit, shouldAllowSessionCheckbox } from '../approve/main.ts';
import {
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  TAURI_EVENTS,
  type SwitchWorkspaceOutcome,
  type WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import {
  createVerticalDragSnapshot,
  formatMoneyFromUsd,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getRateHeatColor,
  getUsageIntensityGradient,
  normalizeHomeModules,
  reorderHomeModules,
  resolveVerticalDrag,
  resolveWorkspaceLabel,
} from '../shared/format.ts';
import {
  applyAppearanceToDocument,
  hexToRgbTriplet,
  isLightHex,
  normalizeAppearance,
  resolveThemePreset,
  THEME_PRESETS,
} from '../shared/themes.ts';
import { renderBrandIconHtml, resolveBrandIconKey } from '../shared/brand_icons.ts';

test('panel defines 4 clean period scopes, 5 home modules, heatmap levels, and unified diff lines', () => {
  assert.deepEqual([...PERIOD_SCOPES], ['today', 'last7d', 'last30d', 'all']);
  assert.deepEqual([...PANEL_VIEWS], ['overview', 'limits', 'clients', 'heatmap', 'sessions']);
  const hm = buildHeatmapModel([
    { date: '2026-11-25', tokens: 0, saved_tokens: 0, calls: 0, weekday: 3 },
    { date: '2026-11-26', tokens: 200, saved_tokens: 50, calls: 2, weekday: 4 },
    { date: '2026-11-27', tokens: 1000, saved_tokens: 300, calls: 8, weekday: 5 },
  ], 22);
  assert.equal(hm.activeDays, 2);
  assert.equal(hm.cells.length, 22 * 7);
  assert.equal(hm.cells[hm.cells.length - 1].level, 4);
  assert.equal(hm.cells[hm.cells.length - 3].level, 0);
  const parsed = parseUnifiedDiffLines('@@ -1,2 +1,2 @@\n-old\n+new\n ctx');
  assert.deepEqual(
    parsed.map((l) => l.kind),
    ['hunk', 'del', 'add', 'ctx'],
  );
});

test('red risk level forbids session whitelist checkbox in approve window', () => {
  assert.equal(shouldAllowSessionCheckbox('Red', false), false);
  assert.equal(shouldAllowSessionCheckbox('Red', true), false);
  assert.equal(shouldAllowSessionCheckbox('Yellow', true), true);
  assert.equal(resolveCommandEdit('rm -rf dist', 'rm -rf dist'), null);
  assert.equal(resolveCommandEdit('rm -rf dist', 'ls dist'), 'ls dist');
  assert.equal(resolveCommandEdit(null, 'ls'), null);
  assert.equal(TAURI_EVENTS.BALL_DROP_HOVER, 'ball://drop-hover');
  assert.equal(TAURI_EVENTS.BALL_CUSTOM_SKIN, 'ball://custom-skin');
});

test('buildUniversalCopyPayload splits endpoint/token and builds universal JSON cleanly', () => {
  const url = 'https://demo.example.com/mcp/tok_secret_123';
  assert.deepEqual(splitMcpEndpointAndToken(url), {
    endpoint: 'https://demo.example.com/mcp',
    token: 'tok_secret_123',
  });

  const jsonPayload = buildUniversalCopyPayload('json', url);
  const parsed = JSON.parse(jsonPayload.text);
  assert.deepEqual(parsed, { mcpServers: { lingoball: { url } } });
  assert.equal(buildMcpConfigSnippet(url), jsonPayload.text);
  assert.equal(buildUniversalCopyPayload('endpoint', url).text, 'https://demo.example.com/mcp');
  assert.equal(buildUniversalCopyPayload('token', url).text, 'tok_secret_123');
  assert.equal(buildUniversalCopyPayload('url', url).text, url);

  const cherry = JSON.parse(buildUniversalCopyPayload('cherry', url).text);
  assert.deepEqual(cherry, { mcpServers: { lingoball: { type: 'streamableHttp', url } } });
  const header = JSON.parse(buildUniversalCopyPayload('header', url).text);
  assert.deepEqual(header, { mcpServers: { lingoball: { url: 'https://demo.example.com/mcp', headers: { Authorization: 'Bearer tok_secret_123' } } } });

  const now = 1_700_000_000_000;
  assert.deepEqual(
    countUndoableCheckpoints(
      [
        { ts_unix_ms: now - 60_000, checkpoint_id: 'cp1' },
        { ts_unix_ms: now - 120_000, checkpoint_id: null },
        { ts_unix_ms: now - 600_000, checkpoint_id: 'cp2' },
        { ts_unix_ms: now - 1_200_000, checkpoint_id: 'cp3' },
      ],
      now,
    ),
    { m5: 1, m15: 2 },
  );
  assert.match(formatActivityTime(now), /^\d{2}:\d{2}:\d{2}$/);
  assert.match(formatActivityTime(now, true), /^\d{2}:\d{2}$/);
});

test('buildTrendPaths handles empty, single, and multi-point series cleanly', () => {
  const empty = buildTrendPaths([]);
  assert.equal(empty.peak, 0);
  assert.match(empty.linePath, /^M/);
  assert.deepEqual(empty.labels, ['—', '—', '—']);

  const single = buildTrendPaths([{ label: '10:00', tokens: 420 }]);
  assert.equal(single.peak, 420);
  assert.deepEqual(single.labels, ['10:00', '10:00', '10:00']);

  const multi = buildTrendPaths([
    { label: '01', tokens: 100 },
    { label: '02', tokens: 800 },
    { label: '03', tokens: 300 },
  ]);
  assert.equal(multi.peak, 800);
  assert.match(multi.linePath, / C/);
  assert.match(multi.areaPath, /Z$/);
  assert.deepEqual(multi.labels, ['01', '02', '03']);
  assert.equal(formatCompactTokens(12500), '12.5K');
});

test('parseIgnorePatternSet and toggleIgnorePresetText manage .lingo/ignore lines', () => {
  const initial = '# comment\nnode_modules/\n*.log\n';
  const set = parseIgnorePatternSet(initial);
  assert.equal(set.has('node_modules/'), true);
  assert.equal(set.has('# comment'), false);

  const added = toggleIgnorePresetText(initial, 'target/', true);
  assert.equal(parseIgnorePatternSet(added).has('target/'), true);

  const removed = toggleIgnorePresetText(added, 'node_modules/', false);
  assert.equal(parseIgnorePatternSet(removed).has('node_modules/'), false);
  assert.equal(parseIgnorePatternSet(removed).has('*.log'), true);
});

test('ignore preset normalization matches trailing-slash variants and preserves root or negation rules', () => {
  const noSlash = '# header\nnode_modules\n!dist/\n/\n';
  const set = parseIgnorePatternSet(noSlash);
  assert.equal(set.has('node_modules/'), true);
  assert.equal(set.has('node_modules'), true);
  assert.equal(set.has('dist/'), false);
  assert.equal(set.has('!dist/'), true);
  assert.equal(set.has('/'), true);

  const deduped = toggleIgnorePresetText(noSlash, 'node_modules/', true);
  assert.equal(deduped.split(/\r?\n/).filter((l) => l.includes('node_modules')).length, 1);

  const cleared = toggleIgnorePresetText(deduped, 'node_modules/', false);
  assert.equal(parseIgnorePatternSet(cleared).has('node_modules/'), false);
  assert.equal(parseIgnorePatternSet(cleared).has('!dist/'), true);
  assert.equal(parseIgnorePatternSet(cleared).has('/'), true);
});

test('buildTrendPaths sanitizes NaN, Infinity, and negative values without producing NaN in SVG paths', () => {
  for (const series of [
    [{ label: 'a', tokens: Infinity }],
    [{ label: 'a', tokens: NaN }, { label: 'b', tokens: 100 }],
    [{ label: 'a', tokens: 0 }, { label: 'b', tokens: Infinity }],
    [{ label: 'a', tokens: -Infinity }, { label: 'b', tokens: -25 }],
  ]) {
    const res = buildTrendPaths(series);
    assert.equal(Number.isFinite(res.peak), true);
    assert.equal(res.linePath.includes('NaN'), false);
    assert.equal(res.areaPath.includes('NaN'), false);
    assert.equal(res.linePath.includes('Infinity'), false);
    assert.equal(res.areaPath.includes('Infinity'), false);
  }
});

test('TAURI_EVENTS exposes workspace://changed and merge events for panel/backend sync', () => {
  assert.equal(TAURI_EVENTS.WORKSPACE_CHANGED, 'workspace://changed');
  assert.equal(TAURI_EVENTS.TOKEN_STATS, 'token://stats');
  assert.equal(TAURI_EVENTS.BALL_PROGRESS, 'ball://progress');
  assert.equal(TAURI_EVENTS.MONITOR_UPDATED, 'lingoball://monitor-updated');
  assert.equal(TAURI_EVENTS.APPEARANCE_UPDATED, 'lingoball://appearance-updated');
  assert.equal(TAURI_EVENTS.DASHBOARD_TAB, 'lingoball://dashboard-tab');
});

test('completeWorkspaceSwitch uses target_path on requires_job_confirm, respects cancel, and rejects missing target', async () => {
  const calls: Array<{ newRoot: string; terminateOldJobs: boolean }> = [];
  const switchFn = async (newRoot: string, terminateOldJobs: boolean): Promise<SwitchWorkspaceOutcome> => {
    calls.push({ newRoot, terminateOldJobs });
    return {
      switched: true,
      requires_job_confirm: false,
      active_job_count: 0,
      workspace_id: 'wsB',
      previous_workspace_id: 'wsA',
      target_path: newRoot,
    };
  };

  const confirmed = await completeWorkspaceSwitch(
    {
      switched: false,
      requires_job_confirm: true,
      active_job_count: 2,
      workspace_id: 'wsA',
      previous_workspace_id: null,
      target_path: 'C:\\wsB',
    },
    null,
    switchFn,
    (count) => {
      assert.equal(count, 2);
      return true;
    },
  );
  assert.equal(confirmed?.workspace_id, 'wsB');
  assert.deepEqual(calls, [{ newRoot: 'C:\\wsB', terminateOldJobs: true }]);

  const cancelled = await completeWorkspaceSwitch(
    {
      switched: false,
      requires_job_confirm: true,
      active_job_count: 1,
      workspace_id: 'wsA',
      previous_workspace_id: null,
      target_path: 'C:\\wsB',
    },
    null,
    switchFn,
    () => false,
  );
  assert.equal(cancelled, null);
  assert.equal(calls.length, 1);

  await assert.rejects(
    () =>
      completeWorkspaceSwitch(
        {
          switched: false,
          requires_job_confirm: true,
          active_job_count: 1,
          workspace_id: 'wsA',
          previous_workspace_id: null,
        },
        null,
        switchFn,
        () => true,
      ),
    /缺少目标工作区路径/,
  );

  const viaFallback = await completeWorkspaceSwitch(
    {
      switched: false,
      requires_job_confirm: true,
      active_job_count: 1,
      workspace_id: 'wsA',
      previous_workspace_id: null,
    },
    'C:\\wsC',
    switchFn,
    () => true,
  );
  assert.equal(viaFallback?.target_path, 'C:\\wsC');
});

test('createWorkspaceRulesLoader prevents out-of-order A->B->A race, coalesces loads, and prioritizes save()', async () => {
  const makePayload = (wsId: string, rulesText: string): WorkspaceRulesPayload => ({
    workspace_id: wsId,
    workspace_name: wsId,
    root_path: `C:\\${wsId}`,
    ignore_text: `${wsId}_ignore`,
    rules_text: rulesText,
    ignore_exists: true,
    rules_exists: true,
    active_rules_source: '.lingo/rules.md',
  });

  let activeWs = 'wsA';
  let resolvers: Array<(p: WorkspaceRulesPayload) => void> = [];
  const rendered: WorkspaceRulesPayload[] = [];
  let fetchCount = 0;

  const loader = createWorkspaceRulesLoader({
    getWorkspaceRules: () => {
      fetchCount += 1;
      return new Promise<WorkspaceRulesPayload>((resolve) => {
        resolvers.push(resolve);
      });
    },
    saveWorkspaceRules: async (_ig, rules) => makePayload(activeWs, rules),
    getActiveWorkspaceId: () => activeWs,
    onRender: (p) => rendered.push(p),
  });

  const pA1 = loader.load(false);
  const pA1Dup = loader.load(false);
  assert.equal(fetchCount, 1);
  assert.equal(pA1, pA1Dup);

  activeWs = 'wsB';
  loader.invalidateForWorkspace('wsB');
  const pB = loader.load(false);
  assert.equal(fetchCount, 2);

  activeWs = 'wsA';
  loader.invalidateForWorkspace('wsA');
  const pA2 = loader.load(false);
  assert.equal(fetchCount, 3);

  resolvers[2](makePayload('wsA', 'RULES_A_FRESH'));
  await pA2;
  resolvers[1](makePayload('wsB', 'RULES_B_STALE'));
  await pB;
  resolvers[0](makePayload('wsA', 'RULES_A_STALE'));
  await pA1;

  assert.equal(rendered.length, 1);
  assert.equal(rendered[0].rules_text, 'RULES_A_FRESH');
  assert.equal(loader.getLoadedWsId(), 'wsA');

  await loader.load(false);
  assert.equal(fetchCount, 3);

  resolvers = [];
  const pStaleLoad = loader.load(true);
  assert.equal(fetchCount, 4);
  const saved = await loader.save('new_ig', 'RULES_SAVED');
  assert.equal(saved?.rules_text, 'RULES_SAVED');
  resolvers[0](makePayload('wsA', 'RULES_OLD_FROM_DISK'));
  await pStaleLoad;
  assert.equal(rendered[rendered.length - 1].rules_text, 'RULES_SAVED');
});

test('formatIpcError unwraps Rust AppError enum objects without [object Object] and isLocalFallbackState checks phase', () => {
  assert.equal(formatIpcError({ Tunnel: 'ngrok 域名被占用' }), 'ngrok 域名被占用');
  assert.equal(formatIpcError({ Io: '目录不存在' }), '目录不存在');
  assert.equal(formatIpcError(new Error('network boom')), 'network boom');
  assert.equal(formatIpcError('plain error'), 'plain error');
  assert.equal(TAURI_EVENTS.BALL_DRAG_ENDED, 'ball://drag-ended');

  assert.equal(
    isLocalFallbackState({ config: { tunnel_kind: 'ngrok' }, tunnel_state: { phase: 'Off' } }),
    true,
  );
  assert.equal(
    isLocalFallbackState({
      config: { tunnel_kind: 'ngrok' },
      tunnel_state: { phase: 'Online' },
    }),
    false,
  );
  assert.equal(
    isLocalFallbackState({ config: { tunnel_kind: 'none' }, tunnel_state: { phase: 'Off' } }),
    false,
  );
  assert.equal(typeof ipc.setWorkspaceTrust, 'function');
  assert.equal(typeof ipc.resolveApproval, 'function');
  assert.equal(isTauriRuntime(), false);
});

test('Token-Monitor money formatting, reset countdown, themes, and vertical drag sort work accurately', () => {
  assert.equal(formatMoneyFromUsd(2.5, 'CNY', 7.2), '¥18.00');
  assert.equal(formatMoneyFromUsd(2.5, 'USD', 7.2), '$2.50');
  assert.equal(formatMoneyFromUsd(0.0025, 'USD', 7.2), '$0.0025');
  assert.equal(formatResetCountdown(1_700_007_800, '—', 1_700_000_000_000), '2h 10m 后重置');
  assert.equal(formatResetCountdown(1_699_999_000, '—', 1_700_000_000_000), '即将重置');

  assert.equal(THEME_PRESETS.length >= 4, true);
  assert.equal(isLightHex('#f2f5fa'), true);
  assert.equal(isLightHex('#303438'), false);
  assert.equal(hexToRgbTriplet('#b7ead4'), '183, 234, 212');
  const norm = normalizeAppearance({ glass_opacity: 200, glass_blur: -5, ui_zoom: 999 });
  assert.equal(norm.glass_opacity, 100);
  assert.equal(norm.glass_blur, 0);
  assert.equal(norm.ui_zoom, 150);

  const normalized = normalizeHomeModules([{ id: 'sessions', visible: false }, { id: 'overview', visible: true }]);
  assert.equal(normalized.length, 5);
  assert.equal(normalized[0].id, 'sessions');
  const reordered = reorderHomeModules(normalized, ['heatmap', 'overview', 'limits']);
  assert.equal(reordered[0].id, 'heatmap');
  assert.equal(reordered[1].id, 'overview');

  const snap = createVerticalDragSnapshot(
    [
      { id: 'overview', top: 0, height: 30 },
      { id: 'limits', top: 36, height: 30 },
      { id: 'clients', top: 72, height: 30 },
    ],
    'overview',
  );
  const res = resolveVerticalDrag(snap, 76);
  assert.equal(res.targetIndex, 2);
  assert.deepEqual(res.order, ['limits', 'clients', 'overview']);
  assert.deepEqual(res.shifts, [0, -36, -36]);
});

test('panel window behavior cycle, mini-card breakpoint, search filter, and session grouping behave cleanly', () => {
  assert.equal(nextWindowBehavior('topmost'), 'normal');
  assert.equal(nextWindowBehavior('normal'), 'desktop');
  assert.equal(nextWindowBehavior('desktop'), 'topmost');

  assert.equal(isMiniCardViewport(240, 480), true);
  assert.equal(isMiniCardViewport(360, 220), true);
  assert.equal(isMiniCardViewport(360, 616), false);

  assert.equal(
    formatTunnelRetryStatus({ phase: 'DegradedReconnecting', attempt: 2, reason: 'EOF' }, 4),
    '断线重连 #2 · 4s 后重试：EOF',
  );

  const search = computeSettingsSearchVisibility('edge dock', [
    { groupId: 'general', keywords: '快捷键 开机自启' },
    { groupId: 'window', keywords: '窗口 灵珠 Edge Dock 侧边停靠' },
  ]);
  assert.equal(search.hasQuery, true);
  assert.deepEqual([...search.matchedGroups], ['window']);
  assert.deepEqual(search.itemMatches, [false, true]);

  const groups = groupActivitiesFallback(
    [
      {
        id: '1',
        ts_unix_ms: 1_700_000_060_000,
        workspace_id: 'ws1',
        tool: 'edit_file',
        summary: '修改 a.ts',
        status: 'Success',
        checkpoint_id: 'cp-1',
        diff_preview: null,
      },
      {
        id: '2',
        ts_unix_ms: 1_700_000_000_000,
        workspace_id: 'ws1',
        tool: 'read_file',
        summary: '读取 a.ts',
        status: 'Success',
        checkpoint_id: null,
        diff_preview: null,
      },
    ],
    'ws1',
  );
  assert.equal(groups.length, 1);
  assert.equal(groups[0].total_steps, 2);
  assert.equal(groups[0].mutating_steps, 1);
  assert.deepEqual(groups[0].checkpoint_ids, ['cp-1']);

  const emptyMonitor = createEmptyMonitorSnapshot('CNY');
  emptyMonitor.periods.today.total_tokens = 25_000;
  emptyMonitor.periods.today.cost_usd = 1.5;
  const mini = buildMiniCardViewModel(emptyMonitor, 'today', 'CNY');
  assert.equal(mini.tokens, '25K');
  assert.equal(mini.cost, '¥10.80');

  assert.equal(
    resolveWorkspaceLabel('9f86d081884c7d65', {
      active_workspace_id: '9f86d081884c7d65',
      config: {
        active_workspace: 'C:\\Users\\Janson\\Desktop\\LingoBall-v2',
        recent_workspaces: [],
      },
    }),
    'LingoBall-v2',
  );
  assert.equal(
    resolveWorkspaceLabel('abcd1234ef567890', {
      active_workspace_id: '9f86d081884c7d65',
      config: {
        active_workspace: 'C:\\Users\\Janson\\Desktop\\LingoBall-v2',
        recent_workspaces: [{ workspace_id: 'abcd1234ef567890', path: 'D:\\Projects\\DemoApp' }],
      },
    }),
    'DemoApp',
  );
  assert.equal(resolveWorkspaceLabel('deadbeef12345678', null), '工作区 #deadbe');

  for (const method of [
    ipc.getMonitorSnapshot,
    ipc.refreshMonitorUsage,
    ipc.refreshLimits,
    ipc.setLimitCredential,
    ipc.setWindowBehavior,
    ipc.updateAppearance,
    ipc.updateMonitorConfig,
    ipc.setToggleShortcut,
    ipc.setEdgeDock,
    ipc.setAutoReconnectTunnel,
    ipc.openDashboardWindow,
    ipc.closeDashboardWindow,
    ipc.getActivitySessions,
    ipc.rollbackSession,
    ipc.exportUsageReport,
  ]) {
    assert.equal(typeof method, 'function');
  }
});

test('THEME_PRESETS is exactly the four curated skins with optical/glass surface tokens', () => {
  assert.deepEqual(
    THEME_PRESETS.map((preset) => preset.id),
    ['obsidian-prism', 'warm-carbon', 'daylight-crystal', 'smoked-glass'],
  );
  assert.deepEqual(
    THEME_PRESETS.map((preset) => preset.surfaceStyle),
    ['optical', 'optical', 'optical', 'glass'],
  );

  for (const preset of THEME_PRESETS) {
    assert.equal(preset.surface.heatmap.length, 5);
    assert.match(preset.surface.floor, /^(#[0-9a-f]{6}|rgba?\(.+\))$/i);
    assert.match(preset.surface.rimStops, /transparent 100%$/);
    assert.equal(preset.tagline.length > 0, true);
  }

  const daylight = resolveThemePreset('daylight-crystal');
  assert.equal(daylight.baseTheme, 'light');
  assert.equal(daylight.defaultOpacity, 96);
  assert.equal(daylight.defaultBlur, 16);
});

test('resolveThemePreset migrates every legacy preset id to a valid curated skin', () => {
  const cases: Array<[string, string]> = [
    ['obsidian', 'obsidian-prism'],
    ['violet-nebula', 'obsidian-prism'],
    ['porcelain', 'daylight-crystal'],
    ['amber-dusk', 'warm-carbon'],
    ['emerald-aurora', 'smoked-glass'],
    ['OBSIDIAN', 'obsidian-prism'],
    ['  porcelain  ', 'daylight-crystal'],
  ];
  for (const [legacy, expected] of cases) {
    const preset = resolveThemePreset(legacy);
    assert.equal(preset.id, expected, `${legacy} -> ${expected}`);
    assert.ok(THEME_PRESETS.some((item) => item.id === preset.id));
  }

  assert.equal(resolveThemePreset('default').id, 'obsidian-prism');
  assert.equal(resolveThemePreset(null, 'obsidian').id, 'obsidian-prism');
  assert.equal(resolveThemePreset(undefined, 'light').id, 'daylight-crystal');
  assert.equal(resolveThemePreset(undefined, 'dark').id, 'smoked-glass');
  assert.equal(normalizeAppearance({ theme_preset: 'violet-nebula' }).theme_preset, 'obsidian-prism');
});

test('applyAppearanceToDocument writes surface-style, theme, and full optical CSS tokens', () => {
  const props = new Map<string, string>();
  const doc = {
    documentElement: {
      dataset: {} as Record<string, string>,
      style: {
        setProperty: (key: string, value: string) => {
          props.set(key, value);
        },
        removeProperty: (key: string) => {
          props.delete(key);
        },
      },
    },
    querySelector: () => null,
    body: null,
  } as unknown as Document;

  applyAppearanceToDocument({ theme_preset: 'daylight-crystal' }, 'light', doc);

  assert.equal(doc.documentElement.dataset.theme, 'light');
  assert.equal(doc.documentElement.dataset.themePreset, 'daylight-crystal');
  assert.equal(doc.documentElement.dataset.surfaceStyle, 'optical');
  assert.equal(props.get('--surface-floor'), '#e9eff7');
  assert.equal(props.get('--surface-card'), '#ffffff');
  assert.equal(props.get('--specular-top'), 'rgba(255, 255, 255, 0.96)');
  assert.equal(props.get('--card-border'), 'rgba(15, 23, 42, 0.11)');
  assert.equal(props.get('--h1'), 'rgba(37, 99, 235, 0.22)');
  assert.equal(props.get('--h4'), '#1d4ed8');
  assert.equal(props.get('--ln'), 'rgba(15, 23, 42, 0.09)');
  assert.equal(props.get('--glass-alpha'), '0.95');

  applyAppearanceToDocument({ theme_preset: 'obsidian-prism' }, 'obsidian', doc);
  assert.equal(doc.documentElement.dataset.surfaceStyle, 'optical');
  assert.equal(doc.documentElement.dataset.theme, 'obsidian');
  assert.equal(props.get('--surface-floor'), '#09090b');
  assert.equal(props.get('--surface-card'), '#141418');
  assert.equal(props.get('--prism-rim-grad'), THEME_PRESETS[0].surface.rimStops);

  applyAppearanceToDocument({ theme_preset: 'smoked-glass' }, 'dark', doc);
  assert.equal(doc.documentElement.dataset.surfaceStyle, 'glass');
  assert.equal(props.get('--h0'), 'rgba(255, 255, 255, 0.045)');
  assert.equal(props.get('--h2'), 'rgba(115, 189, 245, 0.48)');
});

test('panel and dashboard markup expose the one-click skin switchers', () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const dashboardHtml = readFileSync(new URL('dashboard.html', root), 'utf8');

  assert.match(indexHtml, /id="btn-skin-picker"/);
  assert.match(indexHtml, /id="skin-picker-popover"/);
  assert.match(indexHtml, /id="theme-preset-chips"/);

  assert.match(dashboardHtml, /id="dashSkinBtn"/);
  assert.match(dashboardHtml, /id="dashSkinMenu"/);
});

test('default appearance is obsidian-prism and both windows expose two-segment currency switches', () => {
  assert.equal(DEFAULT_APPEARANCE_CONFIG.theme_preset, 'obsidian-prism');
  assert.equal(DEFAULT_APPEARANCE_CONFIG.glass_opacity, 95);
  assert.equal(DEFAULT_APPEARANCE_CONFIG.glass_blur, 18);

  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const dashboardHtml = readFileSync(new URL('dashboard.html', root), 'utf8');

  for (const html of [indexHtml, dashboardHtml]) {
    assert.match(html, /data-currency="CNY"/);
    assert.match(html, /data-currency="USD"/);
  }

  const orbSrc = readFileSync(new URL('src/ball/orb_canvas.ts', root), 'utf8');
  assert.match(orbSrc, /const sz = 256/);
  assert.match(orbSrc, /uniform int M;/);
  assert.match(orbSrc, /sdBladeL/);
  assert.match(orbSrc, /M==6/);
  assert.match(orbSrc, /gl\.uniform1i\(u\.M/);

  const ballMenuHtml = readFileSync(new URL('ball-menu.html', root), 'utf8');
  assert.match(ballMenuHtml, /id="bmSkinGrid"/);
  assert.match(indexHtml, /id="menu-editor-modal"/);
  assert.match(indexHtml, /id="btn-cc-pick-app"/);
  assert.match(indexHtml, /id="btn-cc-pick-folder"/);
  assert.doesNotMatch(indexHtml, /id="ball-menu-shortcuts-card"/);
});

test('optical prism rim uses 2D canvas near-field radial glow without static conic borders', () => {
  const root = new URL('../../', import.meta.url);
  const prismFx = readFileSync(new URL('src/shared/prism_fx.ts', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');

  assert.match(prismFx, /createRadialGradient/);
  assert.match(prismFx, /prism-rim-cv/);
  assert.doesNotMatch(panelCss, /html\[data-surface-style="optical"\][^{]*\.shell::after\s*\{[^}]*conic-gradient/);
  assert.doesNotMatch(dashCss, /html\[data-surface-style="optical"\][^{]*\.dash-shell::after\s*\{[^}]*conic-gradient/);
});

test('usage and quota progress bar gradients shift cleanly across intensity tiers', () => {
  const tiers = [0.02, 0.18, 0.42, 0.65, 0.85].map((r) => getUsageIntensityGradient(r, false, undefined, 'today', 'obsidian-prism'));
  assert.equal(new Set(tiers).size, 5);
  assert.ok(tiers.every((g) => g.startsWith('linear-gradient(90deg,')));
  // Heavy bars include calm multi-stop transitions along the theme's analogous ramp
  assert.ok((tiers[4].match(/#/g) ?? []).length >= 3);
  // Each of the 4 themes produces its own harmonized eye-friendly gradient palette
  const themeGrads = ['obsidian-prism', 'warm-carbon', 'daylight-crystal', 'smoked-glass'].map((id) =>
    getUsageIntensityGradient(0.85, id === 'daylight-crystal', undefined, 'today', id),
  );
  assert.equal(new Set(themeGrads).size, 4);
  // Heavy absolute token burn escalates color stops even when relative share is modest
  const lowShareOnly = getUsageIntensityGradient(0.14, false, undefined, 'today', 'obsidian-prism');
  const heavyTodayBurn = getUsageIntensityGradient(0.14, false, 350_000_000, 'today', 'obsidian-prism');
  assert.notEqual(heavyTodayBurn, lowShareOnly);
  assert.ok((heavyTodayBurn.match(/#/g) ?? []).length >= (lowShareOnly.match(/#/g) ?? []).length);
  const heavyAllBurn = getUsageIntensityGradient(0.48, false, 7_500_000_000, 'all', 'obsidian-prism');
  assert.ok((heavyAllBurn.match(/#/g) ?? []).length >= 3);
  assert.notEqual(getRateHeatColor(500, false, 'obsidian-prism'), getRateHeatColor(52_000, false, 'obsidian-prism'));

  const quotaTiers = [90, 50, 25, 8].map((pct) => getQuotaRemainingGradient(pct, false, 'obsidian-prism'));
  assert.equal(new Set(quotaTiers).size, 4);
  assert.ok(quotaTiers.every((g) => g.startsWith('linear-gradient(90deg,')));
});

test('brand icons resolve authentic vector marks for all primary AI tools and models', () => {
  assert.equal(resolveBrandIconKey('antigravity'), 'antigravity');
  assert.equal(resolveBrandIconKey('commandcode'), 'commandcode');
  assert.equal(resolveBrandIconKey('lingoball'), 'lingoball');
  assert.equal(resolveBrandIconKey('zcode'), 'zcode');
  assert.equal(resolveBrandIconKey('claude'), 'claude');
  assert.equal(resolveBrandIconKey('cherrystudio'), 'cherrystudio');
  assert.equal(resolveBrandIconKey('muse'), 'muse');
  assert.equal(resolveBrandIconKey('gemini-4-hydrogen-t', 'google'), 'gemini');
  assert.equal(resolveBrandIconKey('gpt-5.4', 'openai'), 'codex');
  assert.equal(resolveBrandIconKey('glm-5.3-flash', 'zhipu'), 'zhipu');
  assert.equal(resolveBrandIconKey('deepseek-v4-flash', 'deepseek'), 'deepseek');

  const g1 = renderBrandIconHtml('antigravity');
  const g2 = renderBrandIconHtml('antigravity');
  assert.match(g1, /<svg viewBox="0 0 20 20"/);
  assert.notEqual(g1, g2, 'unique gradient IDs prevent multi-instance SVG defs collision');
});

import { parseSmartRelayPaste } from '../dashboard/fingerprint_view.ts';

test('dashboard exposes model fingerprint tab with always-visible URL+Key verifier, smart paste, saved relays and Dynamic Island', () => {
  const dashHtml = readFileSync(new URL('../../dashboard.html', import.meta.url), 'utf8');
  assert.match(dashHtml, /data-tab="fingerprint"/);
  assert.match(dashHtml, /id="fingerprintPane"/);
  assert.match(dashHtml, /id="fpWorkbench" class="fp-mc"/);
  assert.match(dashHtml, /<option value="auto" selected>/);
  assert.match(dashHtml, /id="fpSaveRelayBtn"/);
  assert.match(dashHtml, /id="fpModelChips"/);
  assert.match(dashHtml, /id="fpSavedRelaysBar"/);
  assert.match(dashHtml, /id="fpArchiveGrid"/);
  assert.match(dashHtml, /id="fpRunBtn"/);
  assert.match(dashHtml, /id="fpBaselinesList"/);

  const parsed = parseSmartRelayPaste('接口地址：https://api.susu.example/v1\nAPI Key: sk-ant-api03-abcdef1234567890');
  assert.equal(parsed?.baseUrl, 'https://api.susu.example/v1');
  assert.equal(parsed?.apiKey, 'sk-ant-api03-abcdef1234567890');
  assert.equal(parsed?.protocol, 'anthropic');

  const ballHtml = readFileSync(new URL('../../ball.html', import.meta.url), 'utf8');
  assert.match(ballHtml, /id="island-pill"/);
  assert.match(ballHtml, /id="island-spark"/);
  assert.match(ballHtml, /id="btn-island-stop"/);
  assert.match(ballHtml, /id="btn-island-dash"/);
  assert.match(ballHtml, /id="btn-island-fp"/);

  const panelHtml = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  assert.match(panelHtml, /id="seg-ball-size"/);
  assert.match(panelHtml, /id="orb-preview-studio"/);
  assert.match(panelHtml, /id="orb-preview-canvas"/);
  assert.match(panelHtml, /id="orb-usage-demo"/);
  assert.match(panelHtml, /id="onboarding-strip"/);
  assert.match(panelHtml, /id="hub-wizard-modal"/);
  assert.match(panelHtml, /id="btn-open-hub-wizard"/);

  const menuHtml = readFileSync(new URL('../../ball-menu.html', import.meta.url), 'utf8');
  assert.match(menuHtml, /id="bmServiceLights"/);
  assert.match(menuHtml, /id="bmQrPanel"/);
  assert.match(menuHtml, /id="bmDropPanel"/);
  assert.match(menuHtml, /id="bmPreviewStudio"/);
  assert.match(menuHtml, /id="bmPreviewCanvas"/);
  assert.match(menuHtml, /id="bmTierBar"/);
  assert.match(menuHtml, /id="bmBody"/);
  assert.match(menuHtml, /id="bmSizeBar"/);
  assert.match(menuHtml, /data-size="sm"/);
  assert.match(menuHtml, /data-size="md"/);
  assert.match(menuHtml, /data-size="lg"/);

  const orbCanvasSrc = readFileSync(new URL('../ball/orb_canvas.ts', import.meta.url), 'utf8');
  assert.match(orbCanvasSrc, /export function renderOrbSkinSnapshots/);
  const menuCss = readFileSync(new URL('../ball-menu/menu.css', import.meta.url), 'utf8');
  const panelCss = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');
  assert.doesNotMatch(menuCss, /\.bm-orb-bridge/);
  assert.doesNotMatch(panelCss, /\.orb-p-bridge/);

  // 2026-12 Beginner UX + Hardening contracts
  assert.match(panelHtml, /智枢 · 试验版/);
  assert.match(panelHtml, /value="Ctrl\+Shift\+Space"/);
  assert.match(panelHtml, /id="temp-dir-banner"/);
  assert.match(panelHtml, /id="mcp-401-banner"/);
  assert.match(panelHtml, /id="opt-keep-awake"/);
  assert.match(panelHtml, /id="sel-relay-percent"/);
  assert.match(panelHtml, /id="opt-cred-scan"/);
  assert.match(panelHtml, /id="input-cf-public-url"/);
  assert.match(panelHtml, /id="checkpoint-undo-list"/);
  assert.match(panelHtml, /id="btn-copy-diag"/);
  assert.match(panelHtml, /id="btn-check-update"/);
  assert.match(panelCss, /\.hub-wizard-modal\s*\{\s*z-index:\s*38/);

  assert.match(formatIpcError('HTTP 401 Unauthorized'), /访问口令不对或旧令牌已过期/);
  assert.match(formatIpcError('ECONNREFUSED 127.0.0.1:8791'), /连不上目标软件/);
  assert.match(formatIpcError('429 Too Many Requests'), /请求太频繁被暂时限流/);
});
