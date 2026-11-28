import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildHeatmapModel,
  buildMcpConfigSnippet,
  buildTrendPaths,
  buildUniversalCopyPayload,
  completeWorkspaceSwitch,
  countUndoableCheckpoints,
  createWorkspaceRulesLoader,
  formatActivityTime,
  formatCompactTokens,
  isLocalFallbackState,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
} from './main.ts';
import { resolveCommandEdit, shouldAllowSessionCheckbox } from '../approve/main.ts';
import { formatIpcError, ipc, TAURI_EVENTS } from '../shared/ipc.ts';
import type { SwitchWorkspaceOutcome, WorkspaceRulesPayload } from '../shared/ipc.ts';

test('panel defines 3 period scopes, 5 views (incl. tokens breakdown), heatmap levels, and unified diff lines', () => {
  assert.deepEqual([...PERIOD_SCOPES], ['session', 'today', 'total']);
  assert.deepEqual([...PANEL_VIEWS], ['overview', 'tokens', 'activity', 'channel', 'rules']);
  const hm = buildHeatmapModel([
    { date: '2026-11-25', tokens: 0, saved_tokens: 0, calls: 0, weekday: 3 },
    { date: '2026-11-26', tokens: 200, saved_tokens: 50, calls: 2, weekday: 4 },
    { date: '2026-11-27', tokens: 1000, saved_tokens: 300, calls: 8, weekday: 5 },
  ], 22);
  assert.equal(hm.activeDays, 2);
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

  // Enabling 'node_modules/' when 'node_modules' exists must not append a duplicate
  const deduped = toggleIgnorePresetText(noSlash, 'node_modules/', true);
  assert.equal(deduped.split(/\r?\n/).filter((l) => l.includes('node_modules')).length, 1);

  // Disabling 'node_modules/' removes existing 'node_modules' without touching '!dist/' or '/'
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

test('TAURI_EVENTS exposes workspace://changed for panel/backend sync', () => {
  assert.equal(TAURI_EVENTS.WORKSPACE_CHANGED, 'workspace://changed');
  assert.equal(TAURI_EVENTS.TOKEN_STATS, 'token://stats');
  assert.equal(TAURI_EVENTS.BALL_PROGRESS, 'ball://progress');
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

  // Pick folder with active jobs: uses target_path (never old active_workspace) when confirmed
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

  // Cancel skips switchWorkspace and returns null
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

  // Missing target_path and fallbackPath throws instead of switching to old workspace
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

  // Menu switch uses fallbackPath when target_path is absent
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

  // 1. Out-of-order A -> B -> A race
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
  // Concurrent load for same workspace coalesces into single IPC
  const pA1Dup = loader.load(false);
  assert.equal(fetchCount, 1);
  assert.equal(pA1, pA1Dup);

  // Rapid switch to wsB before wsA resolves
  activeWs = 'wsB';
  loader.invalidateForWorkspace('wsB');
  const pB = loader.load(false);
  assert.equal(fetchCount, 2);

  // Rapid switch back to wsA before wsB resolves
  activeWs = 'wsA';
  loader.invalidateForWorkspace('wsA');
  const pA2 = loader.load(false);
  assert.equal(fetchCount, 3);

  // Newest wsA resolves first, then stale wsB and stale wsA1 resolve late
  resolvers[2](makePayload('wsA', 'RULES_A_FRESH'));
  await pA2;
  resolvers[1](makePayload('wsB', 'RULES_B_STALE'));
  await pB;
  resolvers[0](makePayload('wsA', 'RULES_A_STALE'));
  await pA1;

  assert.equal(rendered.length, 1);
  assert.equal(rendered[0].rules_text, 'RULES_A_FRESH');
  assert.equal(loader.getLoadedWsId(), 'wsA');

  // Subsequent non-forced load for same wsA issues 0 extra IPCs
  await loader.load(false);
  assert.equal(fetchCount, 3);

  // 2. In-flight load cannot overwrite a completed save()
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
    isLocalFallbackState({ config: { tunnel_kind: 'ngrok' } as never, tunnel_state: { phase: 'Off' } }),
    true,
  );
  assert.equal(
    isLocalFallbackState({
      config: { tunnel_kind: 'ngrok' } as never,
      tunnel_state: { phase: 'Online', public_url: 'https://a.ngrok-free.dev', latency_ms: 42 },
    }),
    false,
  );
  assert.equal(
    isLocalFallbackState({ config: { tunnel_kind: 'none' } as never, tunnel_state: { phase: 'Off' } }),
    false,
  );
  assert.equal(typeof ipc.setWorkspaceTrust, 'function');
  assert.equal(typeof ipc.resolveApproval, 'function');
});
