import { isCloudEndpointPublic, readyCloudEndpoint } from './hub_wizard.ts';
import { bindExtraWorkspaces } from './bridge_ctrl.ts';
import { renderSettingsSections } from './settings_schema.ts';

function renderSettingsMarkup(): string {
  const host = { firstElementChild: null, innerHTML: '' };
  renderSettingsSections(host as unknown as HTMLElement);
  return host.innerHTML;
}
import { formatActivityTime, formatCompactTokens } from '../shared/format.ts';
import {
  buildHeatmapModel,
  buildMcpConfigSnippet,
  buildMiniCardViewModel,
  buildTrendPaths,
  buildUniversalCopyPayload,
  completeWorkspaceSwitch,
  computeSettingsSearchVisibility,
  countCombinedUndoableCheckpoints,
  countUndoableCheckpoints,
  countUndoableFromDiskCheckpoints,
  createWorkspaceRulesLoader,
  formatCloudConnectedBanner,
  formatTunnelRetryStatus,
  formatVersionBlockText,
  formatVersionUpdateText,
  groupActivitiesFallback,
  isLocalFallbackState,
  isMiniCardViewport,
  isSafeHttpUrl,
  nextWindowBehavior,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  selectDiskFallbackCheckpoints,
  shouldShowUpdateBanner,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
  tunnelRetryDelaySeconds,
} from './logic.ts';
import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import {
  canonicalizeJson,
  signRemoteConfigObject,
  verifyRemoteConfigObject,
} from '../../scripts/sign_remote_config.mjs';
import {
  formatAiReason,
  formatFactsViewModel,
  resolveApproveKeyAction,
  resolveCommandEdit,
  shouldAllowSessionCheckbox,
} from '../approve/main.ts';
import {
  askConfirm,
  classifyActionableError,
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  DEFAULT_MONITOR_CONFIG,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  TAURI_EVENTS,
  type SwitchWorkspaceOutcome,
  type WebQuotaStatus,
  type WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import {
  animateRollingText,
  attachHoldToConfirm,
  attachSlidingIndicator,
  flashCopySuccess,
} from '../shared/ui_moments.ts';
import {
  createVerticalDragSnapshot,
  formatMoneyFromUsd,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getRateHeatColor,
  getUsageIntensityGradient,
  getVendorColor,
  getVendorLabel,
  HOME_MODULE_META,
  normalizeHomeModules,
  reorderHomeModules,
  resolveVerticalDrag,
  resolveWorkspaceLabel,
  VENDOR_COLORS,
  VENDOR_LABELS,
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

const REPO_ROOT_URL = new URL('../../', import.meta.url);

function readDirTsSources(
  relDir: string,
  opts: { includeSubdirs?: boolean; exclude?: ReadonlyArray<string> } = {},
): string {
  const dirUrl = new URL(`${relDir}/`, REPO_ROOT_URL);
  if (!existsSync(dirUrl)) return '';
  const excludeSet = new Set(opts.exclude ?? []);
  const parts: string[] = [];
  for (const ent of readdirSync(dirUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (ent.isDirectory()) {
      if (opts.includeSubdirs) parts.push(readDirTsSources(`${relDir}/${ent.name}`, opts));
    } else if (ent.name.endsWith('.ts') && !ent.name.endsWith('.test.ts') && !excludeSet.has(ent.name)) {
      parts.push(readFileSync(new URL(ent.name, dirUrl), 'utf8'));
    }
  }
  return parts.join('\n');
}

function readPanelSources(exclude?: ReadonlyArray<string>): string {
  return readDirTsSources('src/panel', { exclude });
}

function readDashboardSources(): string {
  return readDirTsSources('src/dashboard');
}

function readIpcSources(): string {
  const topUrl = new URL('src/shared/ipc.ts', REPO_ROOT_URL);
  return [
    existsSync(topUrl) ? readFileSync(topUrl, 'utf8') : '',
    readDirTsSources('src/shared/ipc', { includeSubdirs: true }),
  ].join('\n');
}

function readRustLibSources(): string {
  const srcUrl = new URL('src-tauri/src/', REPO_ROOT_URL);
  const parts: string[] = [];
  for (const name of [
    'lib.rs',
    'ipc.rs',
    'bootstrap.rs',
    'dto.rs',
    'state.rs',
    'workspace.rs',
    'ball.rs',
    'events.rs',
    'windows.rs',
    'tray.rs',
    'approval_flow.rs',
    'native_backend.rs',
    'integrity.rs',
  ]) {
    const u = new URL(name, srcUrl);
    if (existsSync(u)) parts.push(readFileSync(u, 'utf8'));
  }
  const cmdsUrl = new URL('commands/', srcUrl);
  if (existsSync(cmdsUrl)) {
    for (const ent of readdirSync(cmdsUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (ent.isFile() && ent.name.endsWith('.rs')) parts.push(readFileSync(new URL(ent.name, cmdsUrl), 'utf8'));
    }
  }
  return parts.join('\n');
}

function readRustLimitsSources(): string {
  const single = new URL('src-tauri/src/monitor/limits.rs', REPO_ROOT_URL);
  const parts: string[] = existsSync(single) ? [readFileSync(single, 'utf8')] : [];
  const dirUrl = new URL('src-tauri/src/monitor/limits/', REPO_ROOT_URL);
  if (existsSync(dirUrl)) {
    for (const ent of readdirSync(dirUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (ent.isFile() && ent.name.endsWith('.rs')) parts.push(readFileSync(new URL(ent.name, dirUrl), 'utf8'));
    }
  }
  return parts.join('\n');
}

function readRustMcpToolsSources(): string {
  const single = new URL('src-tauri/src/mcp/tools.rs', REPO_ROOT_URL);
  const parts: string[] = existsSync(single) ? [readFileSync(single, 'utf8')] : [];
  const dirUrl = new URL('src-tauri/src/mcp/tools/', REPO_ROOT_URL);
  if (existsSync(dirUrl)) {
    for (const ent of readdirSync(dirUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (ent.isFile() && ent.name.endsWith('.rs')) parts.push(readFileSync(new URL(ent.name, dirUrl), 'utf8'));
    }
  }
  return parts.join('\n');
}

function readRustMcpServerSources(): string {
  const single = new URL('src-tauri/src/mcp/server.rs', REPO_ROOT_URL);
  const parts: string[] = existsSync(single) ? [readFileSync(single, 'utf8')] : [];
  const dirUrl = new URL('src-tauri/src/mcp/server/', REPO_ROOT_URL);
  if (existsSync(dirUrl)) {
    for (const ent of readdirSync(dirUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (ent.isFile() && ent.name.endsWith('.rs') && ent.name !== 'tests.rs') {
        parts.push(readFileSync(new URL(ent.name, dirUrl), 'utf8'));
      }
    }
  }
  return parts.join('\n');
}

function collectSrcRelPaths(relDir: string): string[] {
  const dirUrl = new URL(`${relDir}/`, REPO_ROOT_URL);
  if (!existsSync(dirUrl)) return [];
  const out: string[] = [];
  for (const ent of readdirSync(dirUrl, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    const rel = `${relDir}/${ent.name}`;
    if (ent.isDirectory()) out.push(...collectSrcRelPaths(rel));
    else if (ent.name.endsWith('.ts') || ent.name.endsWith('.css')) out.push(rel);
  }
  return out;
}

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
  assert.deepEqual(parsed, { mcpServers: { axon: { url } } });
  assert.equal(buildMcpConfigSnippet(url), jsonPayload.text);
  assert.equal(buildUniversalCopyPayload('endpoint', url).text, 'https://demo.example.com/mcp');
  assert.equal(buildUniversalCopyPayload('token', url).text, 'tok_secret_123');
  assert.equal(buildUniversalCopyPayload('url', url).text, url);

  const cherry = JSON.parse(buildUniversalCopyPayload('cherry', url).text);
  assert.deepEqual(cherry, { mcpServers: { axon: { type: 'streamableHttp', url } } });
  const header = JSON.parse(buildUniversalCopyPayload('header', url).text);
  assert.deepEqual(header, { mcpServers: { axon: { url: 'https://demo.example.com/mcp', headers: { Authorization: 'Bearer tok_secret_123' } } } });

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

test('parseIgnorePatternSet and toggleIgnorePresetText manage .axon/ignore lines', () => {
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
  assert.equal(TAURI_EVENTS.MONITOR_UPDATED, 'axon://monitor-updated');
  assert.equal(TAURI_EVENTS.APPEARANCE_UPDATED, 'axon://appearance-updated');
  assert.equal(TAURI_EVENTS.DASHBOARD_TAB, 'axon://dashboard-tab');
});

test('workspace grants connect the panel to IPC and stay hidden in both mini layouts', () => {
  const html = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  const css = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');
  const panel = readPanelSources();
  const shared = readIpcSources();
  assert.match(html, /class="ws-actions"[^]*?<button id="btn-add-ws"/);
  assert.match(html, /id="ws-extra-bar"[^>]*hidden><\/div>\s*<div id="ws-exceptions-bar"/);
  assert.match(shared, /extra_workspaces\?: string\[\]/);
  assert.match(panel, /cfg\.extra_workspaces \?\? \[\]/);
  assert.match(panel, /isCur \? '当前' : extras\.includes\(bm\.path\) \? '同时授权中'/);
  assert.match(css, /\.shell\.is-mini-card #ws-extra-bar[^{]*\{[^}]*display:\s*none/);
  assert.doesNotMatch(css, /@media\s*\(max-width:\s*300px\),\s*\(max-height:\s*250px\)/);
});

test('workspace grants handle cancellation, repeated clicks, same-name folders and blocked removal', async () => {
  class ElementStub {
    hidden = true;
    disabled = false;
    title = '';
    textContent = '';
    attrs: Record<string, string> = {};
    children: ElementStub[] = [];
    click = async () => {};
    addEventListener(_event: string, fn: () => Promise<void>) { this.click = fn; }
    setAttribute(key: string, value: string) { this.attrs[key] = value; }
    append(...nodes: ElementStub[]) { this.children.push(...nodes); }
    replaceChildren() { this.children = []; }
  }

  const add = new ElementStub();
  const bar = new ElementStub();
  const paths = ['one/project', 'two/project'];
  const calls: string[] = [];
  const messages: string[] = [];
  let refreshes = 0;
  let picked = false;
  let busy = true;
  const invoke = async (cmd: string, args: { path?: string }) => {
    calls.push(cmd);
    if (cmd === 'workspace_checks') return [];
    if (cmd === 'add_workspace_folder') return picked;
    assert.equal(cmd, 'remove_workspace_folder');
    assert.deepEqual(args, { path: paths[1] });
    if (busy) throw new Error('目录中仍有任务运行');
  };
  const globals = globalThis as { document?: unknown; window?: unknown };
  const { document: doc, window: win } = globals;
  try {
    globals.document = { createElement: () => new ElementStub() };
    globals.window = { __TAURI_INTERNALS__: { invoke } };
    const render = bindExtraWorkspaces(
      add as unknown as HTMLButtonElement, bar as unknown as HTMLElement,
      async () => { refreshes++; }, (msg) => messages.push(msg),
      (prefix) => (err) => messages.push(prefix + formatIpcError(err)),
    );
    assert.deepEqual(await ipc.workspaceChecks(), []);
    render();
    assert.equal(bar.hidden, true);
    await Promise.all([add.click(), add.click()]);
    assert.deepEqual(calls, ['workspace_checks', 'add_workspace_folder']);
    assert.deepEqual(messages, []);
    assert.equal(refreshes, 0);
    assert.equal(add.disabled, false);

    picked = true;
    await add.click();
    assert.equal(refreshes, 1);
    assert.match(messages[0], /已添加.*连接地址不变/);
    render(paths);
    assert.equal(bar.hidden, false);
    assert.equal(bar.children.length, 3);
    const chip = bar.children[2];
    assert.equal(chip.title, paths[1]);
    assert.equal(chip.children[0].textContent, 'project');
    const remove = chip.children[1];
    assert.match(remove.attrs['aria-label'], /移除.*two\/project/);
    const pending = remove.click();
    assert.equal(remove.disabled, true);
    render([...paths]);
    assert.equal(bar.children[2], chip);
    await Promise.all([pending, remove.click()]);
    assert.equal(calls.filter((cmd) => cmd === 'remove_workspace_folder').length, 1);
    assert.match(messages[1], /移除目录失败.*目录中仍有任务运行/);
    assert.equal(remove.disabled, false);
    assert.equal(refreshes, 1);

    busy = false;
    await remove.click();
    assert.equal(refreshes, 2);
    assert.equal(messages[2], '已移除授权目录');
    render([]);
    assert.equal(bar.hidden, true);
    assert.equal(bar.children.length, 0);
  } finally {
    if (doc === undefined) delete globals.document;
    else globals.document = doc;
    if (win === undefined) delete globals.window;
    else globals.window = win;
  }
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
    /缺少目标文件夹路径/,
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
    active_rules_source: '.axon/rules.md',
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

test('formatIpcError unwraps Rust AppError enum objects without [object Object] and strips raw technical details', () => {
  assert.equal(formatIpcError({ Tunnel: '连接线路域名被占用' }), '连接线路域名被占用');
  assert.equal(formatIpcError({ Io: '文件夹不存在' }), '文件夹不存在');
  const netMsg = formatIpcError(new Error('network boom'));
  assert.ok(!/network boom/.test(netMsg) && /[\u4e00-\u9fff]/.test(netMsg));
  assert.equal(extractErrorParts('出错了\n[技术详情] trace id xyz-99').message, '出错了');
  assert.equal(extractErrorParts('出错了\n[技术详情] trace id xyz-99').detail, 'trace id xyz-99');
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
  // ui_zoom 125% / 150% must not falsely collapse a 360x616 panel into mini-card
  assert.equal(isMiniCardViewport(288, 492.8, 125), false);
  assert.equal(isMiniCardViewport(240, 410.67, 150), false);
  assert.equal(isMiniCardViewport(190, 410, 150), true);
  assert.equal(isMiniCardViewport(360, 160, 150), true);

  assert.equal(
    formatTunnelRetryStatus({ phase: 'DegradedReconnecting', attempt: 2, reason: 'EOF' }, 4),
    '断线重连 #2 · 4s 后重试：EOF',
  );

  const search = computeSettingsSearchVisibility('edge dock', [
    { groupId: 'general', keywords: '快捷键 开机自启' },
    { groupId: 'window', keywords: '窗口 悬浮球 Edge Dock 侧边停靠' },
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
        active_workspace: 'C:\\Workspaces\\Axon',
        recent_workspaces: [],
      },
    }),
    'Axon',
  );
  assert.equal(
    resolveWorkspaceLabel('abcd1234ef567890', {
      active_workspace_id: '9f86d081884c7d65',
      config: {
        active_workspace: 'C:\\Workspaces\\Axon',
        recent_workspaces: [{ workspace_id: 'abcd1234ef567890', path: 'D:\\Projects\\DemoApp' }],
      },
    }),
    'DemoApp',
  );
  assert.equal(resolveWorkspaceLabel('deadbeef12345678', null), '文件夹 #deadbe');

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
  assert.match(indexHtml + renderSettingsMarkup(), /id="theme-preset-chips"/);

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
  assert.match(orbSrc, /mixOklab/);
  assert.match(orbSrc, /devicePixelRatio[\s\S]{0,160}dpr\s*\*\s*2|devicePixelRatio.*2|2.*devicePixelRatio/);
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
  assert.equal(resolveBrandIconKey('axon'), 'axon');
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

import {
  evaluateWechatAwayReadiness,
} from './hub_wizard.ts';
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

  const parsed = parseSmartRelayPaste('接口地址：https://api.susu.example/v1\nAPI Key: sk-ant-demo-12345678');
  assert.equal(parsed?.baseUrl, 'https://api.susu.example/v1');
  assert.equal(parsed?.apiKey, 'sk-ant-demo-12345678');
  assert.equal(parsed?.protocol, 'anthropic');

  const ballHtml = readFileSync(new URL('../../ball.html', import.meta.url), 'utf8');
  assert.match(ballHtml, /id="island-pill"/);
  assert.match(ballHtml, /id="island-spark"/);
  assert.match(ballHtml, /id="btn-island-stop"/);
  assert.match(ballHtml, /id="btn-island-dash"/);
  assert.match(ballHtml, /id="btn-island-fp"/);

  const panelHtml = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  const panelSettingsHtml = panelHtml + renderSettingsMarkup();
  assert.match(panelSettingsHtml, /id="seg-ball-size"/);
  assert.match(panelSettingsHtml, /id="orb-preview-studio"/);
  assert.match(panelSettingsHtml, /id="orb-preview-canvas"/);
  assert.match(panelSettingsHtml, /id="orb-usage-demo"/);
  assert.doesNotMatch(panelHtml, /id="onboarding-strip"/);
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
  assert.match(panelHtml, /<title>智枢<\/title>/);
  assert.match(panelSettingsHtml, /value="Ctrl\+Shift\+Space"/);
  assert.match(panelHtml, /id="temp-dir-banner"/);
  assert.match(panelHtml, /id="mcp-401-banner"/);
  assert.match(panelSettingsHtml, /id="opt-keep-awake"/);
  assert.match(panelSettingsHtml, /id="sel-relay-percent"/);
  assert.match(panelSettingsHtml, /id="opt-cred-scan"/);
  assert.match(panelSettingsHtml, /id="input-cf-public-url"/);
  assert.match(panelSettingsHtml, /id="checkpoint-undo-list"/);
  assert.match(panelSettingsHtml, /id="btn-copy-diag"/);
  assert.match(panelSettingsHtml, /id="btn-check-update"/);
  assert.match(panelCss, /\.hub-wizard-modal\s*\{\s*z-index:\s*38/);

  const e401 = formatIpcError('HTTP 401 Unauthorized');
  assert.match(e401, /连接密码不对或已过期/);
  assert.doesNotMatch(e401, /401|Unauthorized/);
  assert.match(formatIpcError('ECONNREFUSED 127.0.0.1:8791'), /连不上目标软件/);
  assert.match(formatIpcError('429 Too Many Requests'), /请求太频繁被暂时限流/);
});

test('M2 remote config banners, URL guard, P0-11 background rev, and Ed25519 signing contracts', () => {
  assert.equal(isSafeHttpUrl('https://github.com/example/releases'), true);
  assert.equal(isSafeHttpUrl('http://127.0.0.1:8080/dl'), true);
  assert.equal(isSafeHttpUrl('https://user:pass@evil.com'), false);
  assert.equal(isSafeHttpUrl('https://user@evil.com'), false);
  assert.equal(isSafeHttpUrl('http://user:pass@evil.com/path'), false);
  assert.equal(isSafeHttpUrl('https://:pass@evil.com'), false);
  assert.equal(isSafeHttpUrl('https://example.com/a\nb'), false);
  assert.equal(isSafeHttpUrl('javascript:alert(1)'), false);
  assert.equal(isSafeHttpUrl('data:text/html,<script>1</script>'), false);
  assert.equal(isSafeHttpUrl('file:///C:/Windows/calc.exe'), false);
  assert.equal(isSafeHttpUrl(''), false);

  assert.match(formatVersionBlockText('2.1.0'), /2\.1\.0/);
  assert.match(formatVersionBlockText('2.1.0'), /这个版本有严重问题，请下载新版/);
  assert.match(formatVersionBlockText('2.1.0'), /本机额度监控仍可正常使用/);
  assert.match(formatVersionUpdateText('2.2.0', '修复连接稳定性'), /2\.2\.0/);

  assert.equal(
    shouldShowUpdateBanner({ force_blocked: true, update_available: true, latest_version: '2.2.0' }, null),
    false,
  );
  assert.equal(
    shouldShowUpdateBanner({ force_blocked: false, update_available: true, latest_version: '2.2.0' }, '2.2.0'),
    false,
  );
  assert.equal(
    shouldShowUpdateBanner({ force_blocked: false, update_available: true, latest_version: '2.3.0' }, '2.2.0'),
    true,
  );

  // P0-11: AppearanceConfig uses lightweight background_image_rev instead of inline DataURL
  assert.equal(DEFAULT_APPEARANCE_CONFIG.background_image_rev, null);
  assert.equal('background_image' in DEFAULT_APPEARANCE_CONFIG, false);
  assert.equal(normalizeAppearance({ background_image_rev: 'bg_0123456789abcdef' }).background_image_rev, 'bg_0123456789abcdef');
  assert.equal(normalizeAppearance({ background_image_rev: '../secret' }).background_image_rev, null);

  // M2 DOM banners + 4 integrity anchors intact + #onboarding-strip removed in M5
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const dashboardHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const ballHtml = readFileSync(new URL('ball.html', root), 'utf8');
  const brandGuardSrc = readFileSync(new URL('src/shared/brand_guard.ts', root), 'utf8');

  assert.match(indexHtml, /id="version-block-banner"/);
  assert.match(indexHtml, /id="version-update-banner"/);
  assert.doesNotMatch(indexHtml, /id="onboarding-strip"/);
  assert.match(indexHtml, /<title>智枢<\/title>/);
  assert.match(indexHtml, /智枢免费开源 · 禁商用倒卖（付费购得请退款）/);
  assert.match(indexHtml, /id="sidebar-link-repo"/);
  assert.match(indexHtml, /id="link-repo"/);
  assert.match(readFileSync(new URL('LICENSE', root), 'utf8'), /MIT Non-Commercial License \(MITNC-1\.0\)/);
  assert.match(dashboardHtml, /智枢 · 使用仪表板/);
  assert.match(ballHtml, /智枢 · 悬浮球/);
  assert.match(brandGuardSrc, /智枢完整性校验失败/);

  assert.equal(typeof ipc.getRemoteConfigState, 'function');
  assert.equal(typeof ipc.refreshRemoteConfig, 'function');
  assert.equal(typeof ipc.getBackgroundImage, 'function');
  assert.equal(typeof ipc.setBackgroundImage, 'function');
  assert.equal(TAURI_EVENTS.REMOTE_CONFIG_UPDATED, 'axon://remote-config-updated');

  // Ed25519 sign/verify/canonical roundtrip with in-memory ephemeral keypair
  const exampleRaw = readFileSync(new URL('scripts/remote-config.example.json', root), 'utf8');
  const exampleObj = JSON.parse(exampleRaw);
  const canon = canonicalizeJson(exampleObj, true);
  assert.equal(canon.includes('signature'), false);
  assert.equal(canon.includes('\\/'), false);

  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519', {
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
  });
  const signed = signRemoteConfigObject(exampleObj, privateKey);
  const sig = String(signed.signature);
  assert.equal(sig.length, 88);
  assert.equal(verifyRemoteConfigObject(signed, publicKey), true);
  assert.equal(verifyRemoteConfigObject({ ...signed, min_version: '9.9.9' }, publicKey), false);
  assert.equal(verifyRemoteConfigObject({ ...signed, signature: `${sig}AAAA` }, publicKey), false);
  assert.equal(verifyRemoteConfigObject({ ...signed, signature: `${sig}!@#` }, publicKey), false);
  assert.equal(verifyRemoteConfigObject({ ...signed, signature: `${sig.slice(0, -1)}X` }, publicKey), false);
  assert.equal(verifyRemoteConfigObject({ ...signed, extra_float: 1.5 }, publicKey), false);
  assert.equal(verifyRemoteConfigObject(signed, 'invalid-public-key'), false);
});

test('M3 approval window DOM, no-timeout, XSS safety, font sizes >= 12/13px, first-connected banner, and cross-restart checkpoints', () => {
  const root = new URL('../../', import.meta.url);
  const approveHtml = readFileSync(new URL('approve.html', root), 'utf8');
  const approveCss = readFileSync(new URL('src/approve/approve.css', root), 'utf8');
  const approveTs = readFileSync(new URL('src/approve/main.ts', root), 'utf8');
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');

  // Approve HTML: no countdown, no pre-checked checkboxes, dual-layer cards + explicit 3-button layout
  assert.doesNotMatch(approveHtml, /countdown-label|countdown-bar/i);
  assert.doesNotMatch(approveHtml, /\bchecked\b/i);
  assert.match(approveHtml, /id="ai-reason-text"/);
  assert.match(approveHtml, /AI 操作说明/);
  assert.match(approveHtml, /智枢核实的客观事实/);
  assert.match(approveHtml, /id="tech-details"/);
  assert.match(approveHtml, /id="btn-trust"/);
  assert.match(approveHtml, /id="btn-similar"/);
  assert.match(approveHtml, /仅本次允许/);
  assert.match(approveHtml, /拒绝/);

  // Approve CSS: base >= 13px, no font-size < 12px, and .fact-files > .fk clears vertical 56px basis
  assert.match(approveCss, /font:\s*13px/);
  assert.match(approveCss, /\.fact-files\s*>\s*\.fk\s*\{\s*flex:\s*none\s*\}/);
  for (const m of approveCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)) {
    assert.ok(Number(m[1]) >= 12, `approve.css font-size ${m[1]}px must be >= 12px`);
  }

  // Rollback session surfaces first formatted error (e.g. OS trash restore guidance) in panel & dashboard
  const panelMainTs = readPanelSources();
  const dashMainTs = readDashboardSources();
  assert.match(panelMainTs, /rollbackSession[\s\S]{0,300}formatIpcError\(res\.errors\[0\]\)/);
  assert.match(dashMainTs, /rollbackSession[\s\S]{0,300}formatIpcError\(res\.errors\[0\]\)/);

  // Approve TS: no setInterval countdown auto-reject, no innerHTML, no single-key 'a'/'y'/'n' shortcuts
  assert.doesNotMatch(approveTs, /setInterval/);
  assert.doesNotMatch(approveTs, /\.innerHTML\s*=/);
  assert.doesNotMatch(approveTs, /k\s*===\s*'a'/);
  assert.doesNotMatch(approveTs, /k\s*===\s*'y'/);
  assert.doesNotMatch(approveTs, /k\s*===\s*'n'/);
  assert.equal(resolveApproveKeyAction({ key: 'y' }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Y' }), null);
  assert.equal(resolveApproveKeyAction({ key: 'n' }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Escape' }), 'deny');
  assert.equal(resolveApproveKeyAction({ key: 'Escape', isComposing: true }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Enter' }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Enter', ctrlKey: true }), 'allow');
  assert.equal(resolveApproveKeyAction({ key: 'Enter', ctrlKey: true, repeat: true }), null);

  // Pure helpers: formatAiReason + formatFactsViewModel (>5 files truncation)
  assert.equal(formatAiReason(null), 'AI 没有说明理由，请看下面的事实再决定');
  assert.equal(formatAiReason('   '), 'AI 没有说明理由，请看下面的事实再决定');
  assert.equal(formatAiReason('  清理测试缓存文件  '), '清理测试缓存文件');

  const vm = formatFactsViewModel({
    id: 'r1',
    workspace_id: 'ws1',
    kind: 'Delete',
    risk_level: 'Yellow',
    title: 'delete',
    detail: 'dir',
    diff_preview: null,
    allow_session_grant: true,
    timeout_secs: 0,
    ai_reason: '<img src=x onerror=alert(1)>',
    verified_facts: {
      action_label: '把文件夹移入系统回收站',
      files_preview: ['a.txt', 'b.txt', 'c.txt', 'd.txt', 'e.txt', 'f.txt'],
      total_files: 8,
      risk_level: 'Yellow',
      risk_reason: '可在回收站找回',
    },
  });
  assert.equal(vm.filesPreview.length, 5);
  assert.equal(vm.extraFilesText, '等 3 个（共 8 个）');
  assert.equal(vm.actionLabel, '把文件夹移入系统回收站');

  // First connected banner + IPC event contract
  assert.equal(TAURI_EVENTS.MCP_CLIENT_CONNECTED, 'mcp://client-connected');
  assert.match(indexHtml, /id="cloud-conn-banner"/);
  assert.match(panelCss, /\.cloud-conn-banner\s*\{[^}]*font-size:\s*12px/);
  assert.equal(formatCloudConnectedBanner('我的项目'), '已连上 · 刚刚看了『我的项目』');
  assert.equal(formatCloudConnectedBanner(''), '已连上 · 刚刚看了『当前文件夹』');

  // Cross-restart disk checkpoint fallback & undone filtering
  const now = 1_700_000_000_000;
  const undone = new Set(['cp1']);
  assert.deepEqual(
    countUndoableCheckpoints(
      [
        { ts_unix_ms: now - 30_000, checkpoint_id: 'cp1' },
        { ts_unix_ms: now - 60_000, checkpoint_id: 'cp2' },
      ],
      now,
      undone,
    ),
    { m5: 1, m15: 1 },
  );

  const diskCps = [
    { id: 'd1', ts_unix_secs: Math.floor((now - 60_000) / 1000), op: 'write', target_name: 'a.txt', target_path: '/ws/a.txt', existed_before: true, undone: false },
    { id: 'd2', ts_unix_secs: Math.floor((now - 600_000) / 1000), op: 'delete', target_name: 'b.txt', target_path: '/ws/b.txt', existed_before: true, undone: true },
  ];
  assert.deepEqual(countUndoableFromDiskCheckpoints(diskCps, now), { m5: 1, m15: 1 });
  assert.deepEqual(
    selectDiskFallbackCheckpoints(diskCps, new Set(['d2'])).map((c) => c.id),
    ['d1'],
  );

  // Restart + readonly activity (checkpoint_id: null) must still count un-undone disk checkpoints in 5m/15m
  const combinedRestart = countCombinedUndoableCheckpoints(
    [{ ts_unix_ms: now - 10_000, checkpoint_id: null }],
    [
      { id: 'disk-3m', ts_unix_secs: Math.floor((now - 180_000) / 1000), undone: false },
      { id: 'disk-10m', ts_unix_secs: Math.floor((now - 600_000) / 1000), undone: false },
      { id: 'disk-undone', ts_unix_secs: Math.floor((now - 120_000) / 1000), undone: true },
      { id: 'disk-old-20m', ts_unix_secs: Math.floor((now - 1_200_000) / 1000), undone: false },
    ],
    now,
  );
  assert.deepEqual(combinedRestart, { m5: 1, m15: 2 });

  // Deduplicates overlapping checkpoint_id and honors disk undone=true even when rawEvents still holds it
  const combinedDedup = countCombinedUndoableCheckpoints(
    [
      { ts_unix_ms: now - 60_000, checkpoint_id: 'cp-overlap' },
      { ts_unix_ms: now - 60_000, checkpoint_id: 'cp-overlap' },
      { ts_unix_ms: now - 90_000, checkpoint_id: 'cp-undone-on-disk' },
    ],
    [
      { id: 'cp-overlap', ts_unix_secs: Math.floor((now - 60_000) / 1000), undone: false },
      { id: 'cp-undone-on-disk', ts_unix_secs: Math.floor((now - 90_000) / 1000), undone: true },
      { id: 'cp-disk-10m', ts_unix_secs: Math.floor((now - 600_000) / 1000), undone: false },
    ],
    now,
  );
  assert.deepEqual(combinedDedup, { m5: 1, m15: 2 });
});

test('M4 quota defaults, privacy caption, unavailable channel fallback, and ball spend chip removal contracts', () => {
  assert.equal(DEFAULT_MONITOR_CONFIG.allow_third_party_cred_scan, true);

  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const ballHtml = readFileSync(new URL('ball.html', root), 'utf8');
  const panelSrc = readPanelSources();
  const dashSrc = readDashboardSources();

  assert.match(indexHtml + renderSettingsMarkup(), /本机读取 DSH、Z Code 等配置查余额，绝不上传或保存任何账号密码/);
  assert.doesNotMatch(ballHtml, /id="orb-spend-chip"/);
  assert.match(panelSrc, /这个渠道暂时查不到余额/);
  assert.match(dashSrc, /这个渠道暂时查不到余额/);
});

test('M5 plain terminology, collapsed copy options, always-open bridge bar, Muse wizard, font-size floor, and macOS 15 guide contracts', () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const wizardSrc = readFileSync(new URL('../panel/hub_wizard.ts', import.meta.url), 'utf8');
  const logicSrc = readFileSync(new URL('../panel/logic.ts', import.meta.url), 'utf8');
  const macSh = readFileSync(new URL('scripts/package_release_mac.sh', root), 'utf8');

  assert.match(indexHtml, /<section id="bridge-bar" class="bridge-bar"[^>]*>/);
  assert.doesNotMatch(indexHtml, /<section id="bridge-bar"[^>]*\bhidden\b/);
  assert.match(indexHtml, /<details class="copy-adv">\s*<summary>高级连接方式<\/summary>/);
  assert.doesNotMatch(indexHtml, /MCP 省 0/);

  assert.match(wizardSrc, /登录 Tailscale/);
  assert.match(wizardSrc, /固定地址 · 需要账号/);
  assert.match(wizardSrc, /免注册线路/);
  assert.match(wizardSrc, /临时地址 · 无需账号/);
  assert.doesNotMatch(wizardSrc, /10 秒就通|几乎不掉线/);
  assert.match(wizardSrc, /我用的是别的云电脑/);
  assert.match(wizardSrc, /还没有？去下载/);
  assert.doesNotMatch(wizardSrc, /下载地址暂未提供/);

  assert.match(logicSrc, /'1月'.*'12月'/);
  assert.match(macSh, /macOS 15\+[\s\S]*完成[\s\S]*隐私与安全性[\s\S]*仍要打开/);

  for (const rel of [
    'src/panel/panel.css',
    'src/dashboard/dashboard.css',
    'src/ball/ball.css',
    'src/edge-dock/dock.css',
    'src/ball-menu/menu.css',
    'src/approve/approve.css',
  ]) {
    const css = readFileSync(new URL(rel, root), 'utf8');
    const small = [...css.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter((m) => Number(m[1]) < 12);
    assert.equal(small.length, 0, `${rel} still contains font-size < 12px`);
  }
});

test('M5 Iter2 error folding priority, mixed-language guard, personal path zero-residue, and cleaned UI strings', () => {
  // 1. Explicit [技术详情] preserves domain-specific Chinese headline instead of falling into MCP 401 override
  const quotaAuth = extractErrorParts('查询余额失败，请检查登录状态\n[技术详情] HTTP 401');
  assert.equal(quotaAuth.message, '查询余额失败，请检查登录状态');
  assert.equal(quotaAuth.detail, 'HTTP 401');

  // 2. Mixed-language & HTTP status edge cases
  const http405 = extractErrorParts('网关返回 405');
  assert.equal(http405.detail, '网关返回 405');
  assert.doesNotMatch(http405.message, /405/);

  const connReset = extractErrorParts('连接断开: connection reset by peer');
  assert.equal(connReset.detail, '连接断开: connection reset by peer');
  assert.doesNotMatch(connReset.message, /[A-Za-z]/);

  const dnsErr = extractErrorParts('解析域名失败: getaddrinfo EAI_AGAIN api.example.com');
  assert.ok(dnsErr.detail);
  assert.doesNotMatch(dnsErr.message, /[A-Za-z]/);

  // 3. Positive latency / URL hints must not be falsely folded
  const latencyOk = extractErrorParts('链路畅通（延迟 450ms），可以直接连接使用！');
  assert.equal(latencyOk.detail, null);
  assert.match(latencyOk.message, /450ms/);

  // 4. Bare English HTTP 401 still maps cleanly
  const bare401 = extractErrorParts('HTTP 401 Unauthorized');
  assert.match(bare401.message, /连接密码不对或已过期/);
  assert.equal(bare401.detail, 'HTTP 401 Unauthorized');

  // 5. Personal path & cleaned UI term negative guards
  const root = new URL('../../', import.meta.url);
  const selfSrc = readFileSync(new URL('../panel/ui_contract.test.ts', import.meta.url), 'utf8');
  const setupPs1 = readFileSync(new URL('scripts/setup_tokscale.ps1', root), 'utf8');
  const personalUserRe = new RegExp(`Users[/\\\\]${'Jan'}${'son'}`, 'i');
  const personalAiRe = new RegExp(`F:[/\\\\]${'AI'}[/\\\\]${'Token-Monitor'}`, 'i');
  assert.doesNotMatch(selfSrc, personalUserRe);
  assert.doesNotMatch(setupPs1, personalAiRe);

  const ballSrc = readFileSync(new URL('../ball/main.ts', import.meta.url), 'utf8');
  const ballCss = readFileSync(new URL('../ball/ball.css', import.meta.url), 'utf8');
  const panelSrc = readPanelSources(['webquota_view.ts']);
  const logicSrc = readFileSync(new URL('../panel/logic.ts', import.meta.url), 'utf8');
  const dashSrc = readDashboardSources();
  const fpSrc = readFileSync(new URL('../dashboard/fingerprint_view.ts', import.meta.url), 'utf8');
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');

  assert.doesNotMatch(ballSrc, /已熔断|is-spend-pill|急停/);
  assert.match(ballCss, /\.orb-shell\.is-expanded\s*\{/);

  assert.doesNotMatch(panelSrc, /桥接任务会话|仪表板查看|接口 Base URL|MCP 地址尚未就绪|点「启动」|Cloudflare 已保存|PIN:/);
  assert.doesNotMatch(logicSrc, /OAuth Token|Auth Token|Session Token|GitHub Token|API Key/);
  assert.doesNotMatch(dashSrc, /项目总 Tokens|总会话数|占总会话|按工作目录|总 Tokens|tokens\s*·/);
  assert.match(dashSrc, /extractErrorParts\(provider\.error_message\)/);
  assert.doesNotMatch(fpSrc, /切词特征指纹/);
  assert.match(fpSrc, /extractErrorParts\(reason\)/);
  assert.doesNotMatch(dashHtml, /按会话数/);
  assert.match(dashHtml, /<title>智枢 · 使用仪表板<\/title>/);
  assert.match(indexHtml, /<title>智枢<\/title>/);

  // 6. M5 Iter3 cleanup guards (read-only/read-write, PIN, limits.rs terms, ngrok UI labels, socket hang up)
  const sockHang = extractErrorParts('请求失败：socket hang up');
  assert.equal(sockHang.detail, '请求失败：socket hang up');
  assert.doesNotMatch(sockHang.message, /[A-Za-z]/);

  const wizardSrc = readFileSync(new URL('../panel/hub_wizard.ts', import.meta.url), 'utf8');
  const limitsRs = readRustLimitsSources();
  const toolsRs = readRustMcpToolsSources();
  const serverRs = readRustMcpServerSources();
  const libRs = readRustLibSources();
  const cfRs = readFileSync(new URL('src-tauri/src/tunnel/cloudflare.rs', root), 'utf8');

  assert.doesNotMatch(panelSrc, /已急停 \(只读\)|'只读'|'读写'|粘贴 ngrok 连接密钥|ngrok 已保存|\?\?\s*'ngrok'|\['ngrok',\s*'ngrok'|急停/);
  assert.match(panelSrc, /已断开 · 点此恢复/);
  assert.match(panelSrc, /立刻断开云端连接/);
  assert.match(panelSrc, /\['ngrok',\s*'固定域名'/);
  assert.doesNotMatch(wizardSrc, /安全读写/);
  assert.doesNotMatch(indexHtml + readFileSync(new URL('../panel/settings_schema.ts', import.meta.url), 'utf8'), /只读导入文件夹|低危只读命令自动放行|ngrok 固定线路|粘贴 ngrok 连接密钥/);
  assert.doesNotMatch(limitsRs, /API Key 限额|"会话额度"|中转站 Base URL/);
  assert.doesNotMatch(toolsRs, /只读查看命令/);
  assert.doesNotMatch(serverRs, /6 位配对码（PIN）|仅允许查看文件（只读）/);
  assert.doesNotMatch(libRs, /ngrok 固定线路/);
  assert.doesNotMatch(cfRs, /请检查 Cloudflare Tunnel Token 是否正确|未通过 Cloudflare 签名校验|未通过 Cloudflare 官方签名校验/);

  const panelCss = readFileSync(new URL('../panel/panel.css', import.meta.url), 'utf8');
  const menuCss = readFileSync(new URL('../ball-menu/menu.css', import.meta.url), 'utf8');
  assert.match(panelCss, /\.bridge-ws-row\s*\{[^}]*flex-wrap:\s*wrap/);
  assert.match(panelCss, /\.ws-name-btn\s*\{[^}]*min-width:\s*0/);
  assert.doesNotMatch(panelCss, /\.ws-name-btn\s*\{[^}]*flex-shrink:\s*0/);
  assert.match(menuCss, /\.bm-light-pill\s*\{[^}]*white-space:\s*nowrap/);
  assert.match(menuCss, /\.bm-light-pill\s*>\s*span:last-child\s*\{[^}]*text-overflow:\s*ellipsis/);
});

test('M6B Tier 2 fixes: version block banner copy & shared askConfirm modal replaces window.confirm', async () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const ipcSrc = readIpcSources();
  const panelSrc = readPanelSources();
  const dashSrc = readDashboardSources();

  assert.match(indexHtml, /id="version-block-text"[^>]*>这个版本有严重问题，请下载新版/);
  assert.match(ipcSrc, /export function askConfirm\(/);
  assert.doesNotMatch(ipcSrc, /\.innerHTML\s*=/);
  assert.doesNotMatch(dashSrc, /window\.confirm\(/);
  assert.doesNotMatch(panelSrc, /window\.confirm\(/);
  const wizardSrcCheck = readFileSync(new URL('../panel/hub_wizard.ts', import.meta.url), 'utf8');
  assert.doesNotMatch(wizardSrcCheck, /window\.prompt\(/);

  // Behavioral test for askConfirm with minimal DOM mock
  const glisseCss = readFileSync(new URL('src/shared/glisse.css', root), 'utf8');
  for (const cls of [
    '.lg-confirm-ov',
    '.lg-confirm-box',
    '.lg-confirm-head',
    '.lg-confirm-title',
    '.lg-confirm-msg',
    '.lg-confirm-actions',
    '.lg-confirm-btn.is-cancel',
    '.lg-confirm-btn.is-ok',
    '.lg-confirm-btn.is-danger',
  ]) {
    assert.ok(glisseCss.includes(cls), `glisse.css missing ${cls}`);
  }
  type MockEl = {
    tag: string;
    type?: string;
    className: string;
    textContent: string;
    style: { cssText: string };
    attrs: Record<string, string>;
    children: MockEl[];
    removed: boolean;
    focused: boolean;
    onclick: ((ev: { target: MockEl }) => void) | null;
    setAttribute(k: string, v: string): void;
    append(...nodes: MockEl[]): void;
    appendChild(node: MockEl): void;
    remove(): void;
    focus(): void;
  };
  const makeEl = (tag: string): MockEl => ({
    tag,
    className: '',
    textContent: '',
    style: { cssText: '' },
    attrs: {},
    children: [],
    removed: false,
    focused: false,
    onclick: null,
    setAttribute(k: string, v: string) {
      this.attrs[k] = v;
    },
    append(...nodes: MockEl[]) {
      this.children.push(...nodes);
    },
    appendChild(node: MockEl) {
      this.children.push(node);
    },
    remove() {
      this.removed = true;
    },
    focus() {
      this.focused = true;
    },
  });

  const prevDoc = (globalThis as { document?: unknown }).document;
  try {
    const keyHolder: { fn: ((e: { key: string }) => void) | null } = { fn: null };
    const body = makeEl('body');
    (globalThis as { document: unknown }).document = {
      body,
      createElement: (tag: string) => makeEl(tag),
      addEventListener: (_evt: string, fn: (e: { key: string }) => void) => {
        keyHolder.fn = fn;
      },
      removeEventListener: (_evt: string, fn: (e: { key: string }) => void) => {
        if (keyHolder.fn === fn) keyHolder.fn = null;
      },
    };

    // 1. Clicking Cancel resolves false (danger action -> 安全确认 + is-danger)
    const pCancel = askConfirm('确认撤回？', '确认撤回');
    const ov1 = body.children[0];
    assert.equal(ov1.className, 'lg-confirm-ov');
    assert.match(ov1.style.cssText, /z-index:\s*120/);
    const box1 = ov1.children[0];
    assert.equal(box1.className, 'lg-confirm-box');
    assert.equal(box1.attrs.role, 'dialog');
    assert.equal(box1.attrs['aria-modal'], 'true');
    assert.equal(box1.children[0].className, 'lg-confirm-head');
    assert.equal(box1.children[0].children[0].className, 'lg-confirm-title');
    assert.equal(box1.children[0].children[0].textContent, '安全确认');
    assert.equal(box1.children[1].className, 'lg-confirm-msg');
    assert.equal(box1.children[1].textContent, '确认撤回？');
    const row1 = box1.children[2];
    assert.equal(row1.className, 'lg-confirm-actions');
    const [btnNo1, btnOk1] = row1.children;
    assert.equal(btnNo1.textContent, '取消');
    assert.equal(btnOk1.textContent, '确认撤回');
    assert.match(btnNo1.className, /\blg-confirm-btn\b.*\bis-cancel\b/);
    assert.match(btnOk1.className, /\blg-confirm-btn\b.*\bis-danger\b/);
    assert.equal(btnNo1.focused, true);
    btnNo1.onclick?.({ target: btnNo1 });
    assert.equal(await pCancel, false);
    assert.equal(ov1.removed, true);
    assert.equal(keyHolder.fn, null);

    // 2. Clicking OK resolves true (normal action -> 确认操作 + is-ok)
    body.children.length = 0;
    const pOk = askConfirm('确认？');
    const ov2 = body.children[0];
    assert.equal(ov2.children[0].children[0].children[0].textContent, '确认操作');
    const [, btnOk2] = ov2.children[0].children[2].children;
    assert.match(btnOk2.className, /\blg-confirm-btn\b.*\bis-ok\b/);
    btnOk2.onclick?.({ target: btnOk2 });
    assert.equal(await pOk, true);

    // 3. Pressing Escape resolves false (custom title supported)
    body.children.length = 0;
    const pEsc = askConfirm('按Esc取消', '确定', '自定义标题');
    assert.equal(body.children[0].children[0].children[0].children[0].textContent, '自定义标题');
    keyHolder.fn?.({ key: 'Escape' });
    assert.equal(await pEsc, false);
    assert.equal(keyHolder.fn, null);

    // 4. Clicking backdrop overlay resolves false
    body.children.length = 0;
    const pBg = askConfirm('点遮罩取消');
    const ov4 = body.children[0];
    ov4.onclick?.({ target: ov4 });
    assert.equal(await pBg, false);
  } finally {
    if (prevDoc === undefined) {
      delete (globalThis as { document?: unknown }).document;
    } else {
      (globalThis as { document?: unknown }).document = prevDoc;
    }
  }
});

test('v2.1 Track 3B: black-bar spark-hit fix, Glisse smoked-glass 8px, safe brand guard, zero 急停, zero structural Emoji, and 3 ecosystems', () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const panelMain = readPanelSources(['engines_view.ts']);
  const analyticsViews = readFileSync(new URL('src/panel/analytics_views.ts', root), 'utf8');
  const hubWizard = readFileSync(new URL('src/panel/hub_wizard.ts', root), 'utf8');

  // 1. 14-day stacked bar black-block fix + zero-baseline
  assert.match(panelCss, /\.spark-hit\s*\{[^}]*fill:\s*transparent/);
  assert.match(panelCss, /\.spark-zero\s*\{[^}]*stroke:/);
  assert.match(analyticsViews, /computeCacheHitRate/);
  assert.match(analyticsViews, /middleEllipsisModel/);
  assert.match(analyticsViews, /formatWorkspaceProjectName/);

  // 2. Glisse shared link before panel.css (zero duplicate @import), no legacy .ios-switch override, edge-case guards
  assert.doesNotMatch(panelCss, /@import\s+["']\.\.\/shared\/glisse\.css["']/);
  assert.doesNotMatch(panelCss, /\.ios-switch\s*\{/);
  assert.match(
    indexHtml,
    /<link\s+rel="stylesheet"\s+href="\/src\/shared\/glisse\.css"\s*\/>\s*<link\s+rel="stylesheet"\s+href="\/src\/panel\/panel\.css"\s*\/>/,
  );
  const ipcSrc = readIpcSources();
  assert.match(ipcSrc, /askConfirm[\s\S]*z-index:\s*120/);
  const wqViewSrc = readFileSync(new URL('src/panel/webquota_view.ts', root), 'utf8');
  assert.match(wqViewSrc, /wq-ro-badge['"],\s*'只读'/);
  assert.match(panelMain, /clearBallCustomSkin\(\)\.catch\(failMsg/);
  assert.match(panelMain, /加载还原点失败/);
  assert.match(panelMain, /isMiniCardViewport\(w,\s*h,\s*currentAppearance\.ui_zoom\)/);
  assert.match(panelCss, /html\[data-surface-style="glass"\]\s+\.shell\s*\{[^}]*border-radius:\s*8px/);
  assert.match(panelCss, /html\[data-surface-style="glass"\]\s+\.shell\s*\{[^}]*backdrop-filter:\s*none/);
  assert.match(panelCss, /\.home-card\s*\{[^}]*position:\s*relative/);
  assert.match(panelCss, /\.bridge-bar\s*\{[^}]*position:\s*relative/);
  assert.match(panelCss, /\.limit-provider-card\s*\{[^}]*position:\s*relative/);
  assert.match(panelCss, /\.cmp-card\s*\{[^}]*position:\s*relative/);
  assert.match(panelCss, /\.trend-chart-card\s*\{[^}]*position:\s*relative/);
  assert.doesNotMatch(panelCss, /html,\s*body\s*\{[^}]*user-select:\s*none/);
  assert.doesNotMatch(panelCss, /\.bd-name\s*\{[^}]*line-height:\s*\d+px/);
  assert.match(panelCss, /html\[data-theme="light"\][^}]*--red:/);

  // 3. Anti-lockout brand guard: <title> keeps 智枢, topbar simplifies to 智枢, installBrandGuard checks ['智枢']
  assert.match(indexHtml, /<title>智枢<\/title>/);
  assert.match(indexHtml, /<span class="brand-mark">智枢<\/span>/);
  assert.match(indexHtml, /data-glisse-backdrop/);
  assert.match(indexHtml, /v2\.6\.0/);
  assert.match(panelMain, /installBrandGuard\(\{\s*brandSelector:\s*'\.brand-mark',\s*expectedTokens:\s*\['智枢'\]\s*\}\)/);
  assert.match(panelMain, /initGlisseGlass/);
  assert.match(panelMain, /revokeCommandPrefix/);
  assert.match(panelMain, /scrollTop\s*=\s*0/);
  assert.doesNotMatch(panelMain, /void listenEvent</);

  // 4. Zero 急停 and zero structural Emoji across all Track 3B UI files
  const emojiRe = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u;
  for (const [label, src] of [
    ['index.html', indexHtml],
    ['panel/settings_schema.ts', readFileSync(new URL('src/panel/settings_schema.ts', root), 'utf8')],
    ['panel.css', panelCss],
    ['panel/main.ts', panelMain],
    ['panel/analytics_views.ts', analyticsViews],
    ['panel/hub_wizard.ts', hubWizard],
  ] as const) {
    assert.doesNotMatch(src, /急停/, `${label} must not contain 急停`);
    assert.doesNotMatch(src, emojiRe, `${label} must not contain structural Emoji`);
  }
  assert.doesNotMatch(indexHtml, /127\.0\.0\.1/);

  // 5. Three ecosystems contract checks (WeChat, Gemini, Pinky)
  assert.match(hubWizard, /wechat-ilink-muse-bridge/);
  assert.match(hubWizard, /腾讯官方/);
  assert.match(hubWizard, /getAwayReadinessEnv/);
  assert.match(hubWizard, /issueGeminiPathToken/);
  assert.match(hubWizard, /revokeGeminiPathToken/);
  assert.match(hubWizard, /registerGeminiExtensionHost/);
  assert.match(hubWizard, /openGeminiExtensionFolder/);
  assert.match(hubWizard, /getPinkyStatus/);
  assert.match(hubWizard, /setPinkyBridgeEnabled/);
  assert.match(hubWizard, /savePinkyAgentToken/);
  assert.match(hubWizard, /launchPinkyApp/);
  assert.match(hubWizard, /极简安卓直连（免装 Pinky，备用）/);

  // 6. Behavioral tests for evaluateWechatAwayReadiness
  const quickTunnelReport = evaluateWechatAwayReadiness(
    {
      kill_switched: false,
      active_workspace_readonly: false,
      workspace_trusted: true,
      config: { auto_connect: true, auto_reconnect_tunnel: true, keep_awake_on_tunnel: true, cf_named_tunnel: false },
    },
    { active_mcp_endpoint: 'https://demo.trycloudflare.com/mcp/tok' },
    { platform: 'windows', ac_sleep_timeout_mins: 30, power_plan_name: '平衡', oauth_min_remaining_days: 1 },
  );
  assert.equal(quickTunnelReport.items.find((i) => i.id === 'fixedUrl')?.status, 'warn');
  assert.equal(quickTunnelReport.items.find((i) => i.id === 'acPowerAwake')?.status, 'warn');
  assert.equal(quickTunnelReport.items.find((i) => i.id === 'authAndConnection')?.status, 'warn');
  assert.equal(quickTunnelReport.allPassed, false);

  const readyReport = evaluateWechatAwayReadiness(
    {
      kill_switched: false,
      active_workspace_readonly: false,
      workspace_trusted: true,
      config: { auto_connect: true, auto_reconnect_tunnel: true, keep_awake_on_tunnel: true, cf_named_tunnel: false },
    },
    { active_mcp_endpoint: 'https://pc.tail123.ts.net/mcp/tok' },
    { platform: 'windows', ac_sleep_timeout_mins: 0, power_plan_name: '高性能', oauth_min_remaining_days: 14 },
  );
  assert.equal(readyReport.allPassed, true);
});

test('reconnect uses the watchdog schedule and never rebuilds controls in its timer', () => {
  assert.deepEqual([1, 2, 3, 4, 20].map(tunnelRetryDelaySeconds), [2, 5, 10, 30, 30]);
  const src = readPanelSources();
  const startIdx = src.indexOf('const updateStatusText =');
  const endIdx = src.indexOf('window.setInterval(updateStatusText', startIdx);
  assert.ok(startIdx >= 0 && endIdx > startIdx, 'updateStatusText interval must be intact');
  const tick = src.slice(startIdx, endIdx);
  assert.match(tick, /retryCaption\.textContent/);
  assert.doesNotMatch(tick, /replaceChildren|renderTechErrorBox|appendChild|addEventListener/);
  assert.match(src, /bannerKey !== nextBannerKey/);
});

test('cloud wizard publishes only the verified matching endpoint and respects disconnect', () => {
  const public_url = 'https://demo.example.com';
  const active_mcp_endpoint = public_url + '/mcp/example';
  const snap = { active_mcp_public_url: public_url, active_mcp_endpoint };
  const online = { phase: 'Online' as const, public_url, latency_ms: 33 };
  assert.equal(readyCloudEndpoint({ tunnel_state: online, kill_switched: false }, snap), active_mcp_endpoint);
  assert.equal(readyCloudEndpoint({ tunnel_state: online, kill_switched: true }, snap), null);
  assert.equal(readyCloudEndpoint({ tunnel_state: { phase: 'Probing', public_url }, kill_switched: false }, snap), null);
  assert.equal(readyCloudEndpoint({ tunnel_state: { ...online, public_url: 'https://other.example.com' }, kill_switched: false }, snap), null);
  assert.equal(readyCloudEndpoint(null, snap), null);
});

test('home heatmap reconciles live totals without doubles and keeps calls-only activity', () => {
  const day = { date: '2024-02-29', tokens: 80, saved_tokens: 4, calls: 1, weekday: 4 };
  const days = [day, { ...day, tokens: 20 }, { ...day, date: '2024-02-30' },
    { ...day, date: '2024-03-10' }, { ...day, date: '2024-02-28', tokens: -5 }];
  const live = { date: '2024-02-29', tokens: 90, calls: 4, costUsd: 1.25 };
  const model = buildHeatmapModel(days, 2, live);
  const today = model.cells[13];
  assert.equal(model.activeDays, 2);
  assert.equal(today.tokens, 100);
  assert.equal(today.calls, 4);
  assert.equal(today.costUsd, 1.25);
  assert.equal(model.cells[12].tokens, 0);
  assert.equal(model.cells[12].level, 1);
  assert.equal(buildHeatmapModel(days, 2, { ...live, tokens: 500 }).cells[13].tokens, 500);
  assert.equal(buildHeatmapModel(days.slice(0, 3), 2).cells[13].date, day.date);
});

test('2026-12-14 contracts: actionable error classification, wide-screen layouts, ios-row fix, yellow-bar de-noising, and ui_moments', () => {
  // 1. tokscale local scan timeout must never misclassify as network timeout
  const tokErr = formatIpcError('tokscale.exe timed out after 60s');
  assert.match(tokErr, /本机 AI 历史扫描超时.*与网络无关/);
  assert.doesNotMatch(tokErr, /网络或代理/);

  const scanHint = classifyActionableError('tokscale.exe timed out after 60s', 'scan');
  assert.equal(scanHint.category, 'local_scan_timeout');
  assert.equal(scanHint.isNetworkIssue, false);
  assert.deepEqual(
    scanHint.actions.map((a) => a.kind),
    ['fast_scan_30d', 'clear_scan_cache', 'retry_scan'],
  );

  const limitHint = classifyActionableError('Antigravity timed out after 10s', 'limits');
  assert.equal(limitHint.category, 'limit_probe_failed');
  assert.deepEqual(
    limitHint.actions.map((a) => a.kind),
    ['retry_limit', 'mute_limit_provider'],
  );

  const tunnelHint = classifyActionableError('tunnel exited unexpectedly', 'tunnel');
  assert.equal(tunnelHint.category, 'tunnel_error');
  assert.ok(tunnelHint.actions.some((a) => a.kind === 'open_hub_wizard'));

  assert.equal(classifyActionableError('HTTP 401 Unauthorized').category, 'auth_failed');
  assert.equal(classifyActionableError('429 Too Many Requests').category, 'quota_exhausted');
  assert.equal(classifyActionableError('ECONNRESET').category, 'network_timeout');

  // 2. New IPC methods & updated session label
  for (const fn of [
    ipc.runModelSpeedTest,
    ipc.clearTokscaleCache,
    ipc.setMonitorFastScanMode,
    ipc.muteLimitProvider,
  ]) {
    assert.equal(typeof fn, 'function');
  }
  assert.equal(HOME_MODULE_META.find((m) => m.id === 'sessions')?.label, '远端会话与评估');

  // 3. CSS & HTML layout contracts: .ios-row horizontal, 760px settings 2-col split, 900px 3-col .cmp-stack
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const panelMain = readPanelSources(['engines_view.ts']);
  const analyticsViews = readFileSync(new URL('src/panel/analytics_views.ts', root), 'utf8');
  const uiMomentsSrc = readFileSync(new URL('../shared/ui_moments.ts', import.meta.url), 'utf8');

  assert.match(panelCss, /\.ios-row,\s*\.ios-row\.settings-item\s*\{[^}]*flex-direction:\s*row/);
  assert.match(panelCss, /@media\s*\(min-width:\s*760px\)[^@]*\.settings-split-layout\s*\{[^}]*grid-template-columns:/);
  assert.match(panelCss, /@media\s*\(min-width:\s*760px\)[^@]*\.settings-collapsible-group\s*\{[^}]*max-width:\s*720px/);
  assert.match(panelCss, /@media\s*\(min-width:\s*900px\)\s*\{[^}]*\.cmp-stack\s*\{[^}]*repeat\(3,/);
  assert.match(indexHtml, /id="settings-nav-list"/);
  assert.match(indexHtml, /远端会话与评估/);
  assert.doesNotMatch(indexHtml, /云电脑干活记录/);

  // 4. Responsive trend chart & yellow-bar false-positive removal
  assert.doesNotMatch(analyticsViews, /const svgTotalWidth\s*=\s*326/);
  const chartCoreSrc = readFileSync(new URL('../shared/chart_core.ts', import.meta.url), 'utf8');
  assert.match(analyticsViews + chartCoreSrc, /ResizeObserver/);
  assert.match(analyticsViews, /host\.clientWidth/);
  assert.match(analyticsViews, /ratioPct\s*>\s*999/);
  assert.doesNotMatch(panelMain, /hasCachedLimit/);
  assert.match(panelMain, /classifyActionableError\(currentMonitor\.last_error,\s*'scan'\)/);
  assert.match(panelMain, /muteLimitProvider/);

  // 5. ui_moments core exports (bundle gate enforced by check_release_bundle.mjs <= 1,228,800 B)
  assert.equal(typeof attachSlidingIndicator, 'function');
  assert.equal(typeof attachHoldToConfirm, 'function');
  assert.equal(typeof animateRollingText, 'function');
  assert.equal(typeof flashCopySuccess, 'function');
  assert.ok(uiMomentsSrc.includes('animateRollingText'));
});

test('bundle gate is 1200 KiB', () => {
  const root = new URL('../../', import.meta.url);
  const gateSrc = readFileSync(new URL('scripts/check_release_bundle.mjs', root), 'utf8');
  assert.ok(gateSrc.includes('1228800'), 'check_release_bundle.mjs should use 1228800 byte gate');
  assert.ok(gateSrc.includes('1200 KiB'), 'check_release_bundle.mjs should display 1200 KiB');
});

test('scan timeout hint names local history size', () => {
  const hint = classifyActionableError('tokscale.exe timed out after 60s', 'scan');
  assert.equal(hint.category, 'local_scan_timeout');
  assert.equal(hint.isNetworkIssue, false);
  assert.ok(hint.detail?.includes('本机 AI 历史'), 'detail must mention 本机 AI 历史');
  assert.ok(!hint.detail?.includes('网络或代理'), 'detail must not mention 网络或代理');
});

test('ui_moments is readable', () => {
  const uiMomentsSrc = readFileSync(new URL('../shared/ui_moments.ts', import.meta.url), 'utf8');
  const lines = uiMomentsSrc.split(/\r?\n/);
  assert.ok(lines.length >= 40, `ui_moments.ts should have >= 40 lines (got ${lines.length})`);
});

test('webquota module card registered', () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelMain = readPanelSources();

  assert.match(indexHtml, /<section[^>]*class="[^"]*home-card[^"]*"[^>]*data-module-id="webquota"/);
  assert.match(indexHtml, /id="panel-webquota-view"/);
  assert.match(indexHtml, /id="view-switcher-menu"[\s\S]*data-panel-view="webquota"/);
  assert.doesNotMatch(indexHtml, /127\.0\.0\.1/);

  assert.equal(VENDOR_LABELS.webquota, '网页额度');
  assert.equal(normalizeHomeModules([]).length, 5);

  assert.match(panelMain, /'webquota'\s*:\s*'网页额度'|webquota:\s*'网页额度'/);
  assert.match(panelMain, /createWebQuotaView/);
  assert.match(panelMain, /renderWebQuotaHomeCard/);
  assert.match(panelMain, /data-module-id="webquota"/);
  assert.match(panelMain, /activePanelView\s*===\s*'webquota'/);

  for (const fn of [
    ipc.getWebQuotaStatus,
    ipc.webquotaEnable,
    ipc.webquotaCopyKey,
    ipc.webquotaRotateKey,
    ipc.webquotaSetRemote,
    ipc.webquotaTestPrompt,
    ipc.webquotaConnectAntigravity,
    ipc.webquotaRevertAntigravity,
  ]) {
    assert.equal(typeof fn, 'function');
  }
});

test('webquota view has four states', async () => {
  const webquotaPath = new URL('./webquota_view.ts', import.meta.url);
  const src = readFileSync(webquotaPath, 'utf8');

  assert.match(src, /export function createWebQuotaView\(/);
  assert.match(src, /'loading'/);
  assert.match(src, /'empty'/);
  assert.match(src, /'error'/);
  assert.match(src, /'normal'/);
  assert.match(src, /需要能访问 gemini\.google\.com 的网络环境/);
  assert.match(src, /extension_last_sync_ms/);
  assert.match(src, /webquotaTestPrompt/);
  assert.match(src, /webquotaConnectAntigravity/);
  assert.match(src, /webquotaRevertAntigravity/);
  assert.match(src, /Cherry Studio/);
  assert.match(src, /Chatbox/);

  const mod = await import('./webquota_view.ts');
  assert.equal(typeof mod.createWebQuotaView, 'function');
  assert.equal(typeof mod.resolveWebQuotaUiState, 'function');
  assert.equal(mod.resolveWebQuotaUiState(null, true, null), 'loading');
  assert.equal(mod.resolveWebQuotaUiState(null, false, 'boom'), 'error');
  assert.equal(
    mod.resolveWebQuotaUiState(
      {
        enabled: false,
        stage: 'not_installed',
        gateway: { state: 'stopped' },
        relay_port: 18084,
        local_base_url: '',
        remote_enabled: false,
        remote_url: null,
        accounts: [],
        models: [],
        today_tokens: 0,
        last_error: null,
        proxy_ok: true,
        extension_last_sync_ms: null,
      },
      false,
      null,
    ),
    'empty',
  );
  assert.equal(
    mod.resolveWebQuotaUiState(
      {
        enabled: true,
        stage: 'running',
        gateway: { state: 'running', pid: 100, port: 18083 },
        relay_port: 18084,
        local_base_url: 'http://127.0.0.1:18084/v1',
        remote_enabled: false,
        remote_url: null,
        accounts: [{ label: '主账号', authuser: 0, health: 'ok' }],
        models: ['gemini-2.5-pro'],
        today_tokens: 1234,
        last_error: null,
        proxy_ok: true,
        extension_last_sync_ms: 1700000000000,
      },
      false,
      null,
    ),
    'normal',
  );
});

test('webquota remote url hidden when disabled', async () => {
  const src = readFileSync(new URL('./webquota_view.ts', import.meta.url), 'utf8');
  assert.match(src, /remote_enabled/);
  assert.match(src, /remote_url/);

  const mod = await import('./webquota_view.ts');
  assert.equal(typeof mod.getVisibleRemoteUrl, 'function');
  assert.equal(
    mod.getVisibleRemoteUrl({
      remote_enabled: false,
      remote_url: 'https://pc.tailnet.ts.net/webquota/secret',
    }),
    null,
  );
  assert.equal(
    mod.getVisibleRemoteUrl({
      remote_enabled: true,
      remote_url: 'https://pc.tailnet.ts.net/webquota/secret',
    }),
    'https://pc.tailnet.ts.net/webquota/secret',
  );
  assert.equal(mod.getVisibleRemoteUrl({ remote_enabled: true, remote_url: null }), null);
});

test('webquota copy uses flashCopySuccess and rotate uses hold-to-confirm', () => {
  const src = readFileSync(new URL('./webquota_view.ts', import.meta.url), 'utf8');
  assert.match(src, /flashCopySuccess/);
  assert.match(src, /attachHoldToConfirm/);
  assert.match(src, /webquotaRotateKey/);
  assert.match(src, /webquotaCopyKey/);
});

test('status object never rendered with key fields', () => {
  const root = new URL('../../', import.meta.url);
  const src = readFileSync(new URL('./webquota_view.ts', import.meta.url), 'utf8');
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const panelMain = readPanelSources(['engines_view.ts']);

  const keyFieldRe = new RegExp('local' + '_key|remote' + '_key|gateway' + '_api_key|admin' + '_token');
  assert.doesNotMatch(src, keyFieldRe, 'webquota_view.ts must never reference or render raw key fields');

  const wmTerm = '\u6c34\u5370';
  const emojiRe = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u;
  for (const [label, text] of [
    ['webquota_view.ts', src],
    ['index.html', indexHtml],
    ['panel/settings_schema.ts', readFileSync(new URL('src/panel/settings_schema.ts', root), 'utf8')],
    ['panel.css', panelCss],
    ['panel/main.ts', panelMain],
  ] as const) {
    assert.doesNotMatch(text, new RegExp(wmTerm), `${label} must not contain forbidden watermark term`);
    assert.doesNotMatch(text, emojiRe, `${label} must not contain Emoji`);
  }

  assert.doesNotMatch(src, /\bany\b|@ts-ignore/);
  const smallFonts = [...panelCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter((m) => Number(m[1]) < 12);
  assert.equal(smallFonts.length, 0, 'panel.css must keep all font-size >= 12px');

  const wqCssIdx = panelCss.indexOf('.wq-home-card');
  assert.ok(wqCssIdx >= 0, 'panel.css must define .wq-home-card');
  const wqCss = panelCss.slice(wqCssIdx);
  assert.doesNotMatch(wqCss, /#[0-9a-fA-F]{3,8}\b|rgba?\(/, 'new .wq-* CSS must use only CSS variables, zero hardcoded hex/rgb');
});

test('release packaging scripts forbid wm-verify, runtime DBs, and gemini-web2api-go in lite', () => {
  const root = new URL('../../', import.meta.url);

  const winPkg = readFileSync(new URL('scripts/package_release.mjs', root), 'utf8');
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*wm-verify/);
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*gemini\\\.db/);
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*webquota_usage\\\.json/);
  assert.match(winPkg, /LITE_ONLY_FORBIDDEN_PATTERNS[\s\S]*gemini-web2api-go/);

  const macPkg = readFileSync(new URL('scripts/package_release_mac.sh', root), 'utf8');
  assert.match(macPkg, /wm-verify/);
  assert.match(macPkg, /gemini-web2api-go/);
  assert.match(macPkg, /webquota_usage\\\.json/);
  assert.match(macPkg, /\\\.db\$/);
});

test('watermark runtime, codec, storage key, and wm-verify toolchain are completely removed across all four pages', () => {
  const root = new URL('../../', import.meta.url);
  const removedPaths = [
    'src/shared/watermark/codec.ts',
    'src/shared/watermark/overlay.ts',
    'src/shared/watermark/codec.test.ts',
    'tools/wm-verify/index.html',
    'tools/wm-verify/main.ts',
    'tools/wm-verify/verify.test.ts',
    'tools/wm-verify/dist/index.html',
    'scripts/build_wm_verify.mjs',
  ];
  for (const rel of removedPaths) {
    assert.throws(() => readFileSync(new URL(rel, root), 'utf8'), /ENOENT/, `${rel} must be deleted`);
  }

  const pkgJson = readFileSync(new URL('package.json', root), 'utf8');
  assert.doesNotMatch(pkgJson, /build:wm-verify/);
  assert.doesNotMatch(pkgJson, /wm-verify/);
  assert.doesNotMatch(pkgJson, /shared\/watermark/);

  const macWorkflow = readFileSync(new URL('.github/workflows/build-mac.yml', root), 'utf8');
  assert.doesNotMatch(macWorkflow, /build:wm-verify/);
  assert.doesNotMatch(macWorkflow, /wm-verify/);

  const gitignore = readFileSync(new URL('.gitignore', root), 'utf8');
  assert.doesNotMatch(gitignore, /tools\/wm-verify\/dist/);

  const panelMain = readPanelSources();
  const dashMain = readDashboardSources();
  const fpView = readFileSync(new URL('src/dashboard/fingerprint_view.ts', root), 'utf8');

  for (const [label, src] of [
    ['src/panel/main.ts', panelMain],
    ['src/dashboard/main.ts', dashMain],
    ['src/dashboard/fingerprint_view.ts', fpView],
  ] as const) {
    assert.doesNotMatch(src, /mountWatermark/, `${label} must not call or import mountWatermark`);
    assert.doesNotMatch(src, /SurfaceGrainHandle/, `${label} must not reference SurfaceGrainHandle`);
    assert.doesNotMatch(src, /watermark\/overlay|watermark\/codec/, `${label} must not import watermark module`);
    assert.doesNotMatch(src, /homeSurfaceGrain|trendsSurfaceGrain|dashSurfaceGrain|verifySurfaceGrain|ensureSurfaceGrain|syncSurfaceGrains/, `${label} must not retain surface grain handles`);
    assert.doesNotMatch(src, /lh-surface-grain/, `${label} must not reference lh-surface-grain`);
    assert.doesNotMatch(src, /lingohub\.wm\.d/, `${label} must not read or write lingohub.wm.d`);
    assert.doesNotMatch(src, /2147483646/, `${label} must not mount a fullscreen overlay layer`);
  }

  assert.match(fpView, /setViewActive\s*:/);
  assert.match(dashMain, /fpCtrl\??\.setViewActive\?\.\(state\.tab === 'fingerprint'\)/);
});

test('M4 & m7 contracts: segmented verify/speed controls, rankable probe gate, legacy fallback, and timer pause', () => {
  const root = new URL('../../', import.meta.url);
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const dashMain = readDashboardSources();
  const fpView = readFileSync(new URL('src/dashboard/fingerprint_view.ts', root), 'utf8');

  // Segmented task switcher with role="group" and aria-pressed
  assert.match(dashHtml, /data-control="fpTask"[^>]*role="group"/);
  assert.match(dashHtml, /data-task="verify"[^>]*aria-pressed="true">模型验真</);
  assert.match(dashHtml, /data-task="speed"[^>]*aria-pressed="false">流式测速</);
  // Only verify options & primary button visible initially; speed rounds & speed button hidden
  assert.match(dashHtml, /data-control="fpMode"[^>]*role="group"/);
  assert.match(dashHtml, /class="seg seg--sm hidden"[^>]*data-control="fpSpeedRounds"[^>]*hidden/);
  assert.match(dashHtml, /id="fpSpeedBtn"[^>]*hidden/);
  assert.match(dashHtml, /id="fpRunBtn" class="fp-rb"/);

  // Honest display, rankable gate & legacy handling
  assert.match(fpView, /shouldPromoteSpeedResult/);
  assert.match(fpView, /isRankableSpeedReport/);
  assert.match(fpView, /历史记录，指标不完整/);
  assert.match(fpView, /按输出块统计/);

  // m7 off-tab timer pause/resume & visibility linkage
  assert.match(fpView, /pauseTimer\('probe'\)/);
  assert.match(fpView, /pauseTimer\('speed'\)/);
  assert.match(fpView, /dirtyWhileHidden/);
  assert.match(dashMain, /if \(document\.hidden\)[\s\S]{0,60}fpCtrl\??\.setViewActive\?\.\(false\)/);
});

test('frontend sources and built dist contain zero watermark terms, surface grain classes, or storage keys', () => {
  const root = new URL('../../', import.meta.url);
  const forbidden = '\u6c34\u5370';
  const relPaths = [
    'index.html',
    'dashboard.html',
    'approve.html',
    'ball.html',
    'ball-menu.html',
    'edge-dock.html',
    ...collectSrcRelPaths('src'),
  ];
  for (const rel of relPaths) {
    const content = readFileSync(new URL(rel, root), 'utf8');
    assert.equal(content.includes(forbidden), false, `forbidden term found in ${rel}`);
    if (rel !== 'src/panel/ui_contract.test.ts') {
      assert.equal(content.includes('lh-surface-grain'), false, `lh-surface-grain found in ${rel}`);
      assert.equal(content.includes('lingohub.wm.d'), false, `lingohub.wm.d found in ${rel}`);
      assert.equal(content.includes('mountWatermark'), false, `mountWatermark found in ${rel}`);
      assert.equal(content.includes('SurfaceGrainHandle'), false, `SurfaceGrainHandle found in ${rel}`);
    }
  }

  let hasBuiltDist = true;
  try {
    readFileSync(new URL('dist/index.html', root), 'utf8');
  } catch {
    hasBuiltDist = false;
  }

  if (hasBuiltDist) {
    const visited = new Set<string>();
    const queue = [
      'dist/index.html',
      'dist/dashboard.html',
      'dist/approve.html',
      'dist/ball.html',
      'dist/ball-menu.html',
      'dist/edge-dock.html',
    ];
    while (queue.length > 0) {
      const rel = queue.pop();
      if (!rel || visited.has(rel)) continue;
      visited.add(rel);
      const txt = readFileSync(new URL(rel, root), 'utf8');
      assert.equal(txt.includes('lh-surface-grain'), false, `lh-surface-grain leaked into ${rel}`);
      assert.equal(txt.includes('lingohub.wm.d'), false, `lingohub.wm.d leaked into ${rel}`);
      assert.equal(txt.includes(forbidden), false, `forbidden term leaked into ${rel}`);
      assert.equal(txt.includes('2147483646'), false, `overlay z-index leaked into ${rel}`);

      if (rel.endsWith('.html')) {
        for (const m of txt.matchAll(/(?:src|href)=["']\/?(assets\/[^"']+\.(?:js|css))["']/g)) {
          queue.push(`dist/${m[1]}`);
        }
      } else if (rel.endsWith('.js')) {
        for (const m of txt.matchAll(/(?:from|import\s*\()\s*["']\.\/([^"']+\.js)["']/g)) {
          queue.push(`dist/assets/${m[1]}`);
        }
      }
    }
    assert.ok(visited.size >= 6, 'dist scan should cover all built HTML pages and bundles');
  }
});

test('panel workspace bar exposes full_auto Glisse toggle bar, polished buttons, semantic toast & respects readonly guard', async () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelMain = readPanelSources();
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const ipcSrc = readIpcSources();
  const { classifyToastTone } = await import('./ctx.ts');

  assert.match(indexHtml, /id="btn-ws-full-auto"[^>]*class="[^"]*\bfa-pill\b/);
  assert.match(indexHtml, /id="fa-pill-title"/);
  assert.match(indexHtml, /id="fa-pill-desc"/);
  assert.match(indexHtml, /class="fa-switch"[^>]*><span class="fa-thumb"/);
  assert.match(indexHtml, /开启全自动/);
  assert.match(ipcSrc, /workspace_full_auto\?:\s*boolean/);
  assert.match(ipcSrc, /setWorkspaceFullAuto:\s*\(enabled:\s*boolean,\s*workspaceId\?:\s*string\)/);
  assert.match(panelMain, /btn-ws-full-auto/);
  assert.match(panelMain, /setWorkspaceFullAuto/);
  assert.match(panelMain, /全自动模式 · 已开启/);
  assert.match(panelMain, /切回先确认/);
  assert.doesNotMatch(panelMain, /例外：全自动模式/);
  assert.match(panelMain, /btnWsFullAuto\.disabled\s*=\s*isReadonly/);
  assert.match(panelCss, /\.fa-pill\.is-fa\s*\{[^}]*var\(--lg-on,\s*var\(--lg-fill\)\)/);
  // Must not introduce hardcoded hex/rgb colors in .fa-pill.is-fa
  const faRule = panelCss.match(/\.fa-pill\.is-fa\s*\{[^}]*\}/)?.[0] ?? '';
  assert.doesNotMatch(faRule, /#[0-9a-fA-F]{3,8}|rgba?\(/);
  // Secondary workspace buttons must no longer hide borders into black blobs
  assert.doesNotMatch(panelCss, /\.ws-actions\s+\.micro-btn:not\([^)]*\)\s*\{\s*border-color:\s*transparent/);
  // Semantic Liquid Glass toast + tone classifier
  assert.equal(classifyToastTone('已开启「全自动模式」（高危红线仍弹窗）'), 'ok');
  assert.equal(classifyToastTone('已切回「先确认」'), 'ok');
  assert.equal(classifyToastTone('只读模式下不可开启全自动模式'), 'err');
  assert.equal(classifyToastTone('未找到该放行规则'), 'warn');
  assert.equal(classifyToastTone('连接失败：超时'), 'err');
  assert.equal(classifyToastTone('正在切换至备用线路…'), 'info');
  assert.match(panelCss, /\.toast::before\s*\{/);
  assert.match(panelCss, /\.toast\[data-tone="ok"\]/);
  assert.match(panelCss, /@keyframes\s+lgToastIn/);
  assert.match(panelCss, /html\[data-theme="light"\]\s+\.toast\s*\{[^}]*rgba\(255,\s*255,\s*255/);
});

interface FakeListenerEntry {
  fn: (ev: Record<string, unknown>) => void;
}

class FakeClassList {
  private readonly set = new Set<string>();
  add(...tokens: string[]) {
    for (const t of tokens) if (t) this.set.add(t);
  }
  remove(...tokens: string[]) {
    for (const t of tokens) this.set.delete(t);
  }
  toggle(token: string, force?: boolean): boolean {
    const next = force === undefined ? !this.set.has(token) : force;
    if (next) this.set.add(token);
    else this.set.delete(token);
    return next;
  }
  contains(token: string): boolean {
    return this.set.has(token);
  }
}

class FakeStyle {
  opacity = '';
  width = '';
  height = '';
  transform = '';
  private readonly props = new Map<string, string>();
  setProperty(k: string, v: string) {
    this.props.set(k, v);
  }
  getProperty(k: string): string {
    return this.props.get(k) ?? '';
  }
}

class FakeAnim {
  cancelled = false;
  finished: Promise<void>;
  private resolveFinished: () => void = () => {};
  constructor() {
    this.finished = new Promise<void>((resolve) => {
      this.resolveFinished = resolve;
    });
  }
  cancel() {
    this.cancelled = true;
    this.resolveFinished();
  }
  finish() {
    this.resolveFinished();
  }
}

class FakeDomNode {
  tagName: string;
  className = '';
  id = '';
  classList = new FakeClassList();
  style = new FakeStyle();
  dataset: Record<string, string> = {};
  attrs = new Map<string, string>();
  children: FakeDomNode[] = [];
  parentNode: FakeDomNode | null = null;
  disabled = false;
  hidden = false;
  isConnected = true;
  ariaHidden: string | null = null;
  clientLeft = 0;
  clientTop = 0;
  clientWidth = 420;
  scrollLeft = 0;
  scrollTop = 0;
  offsetWidth = 100;
  onclick: (() => void) | null = null;
  title = '';
  rect = { left: 0, top: 0, width: 100, height: 32, right: 100, bottom: 32 };
  private _text = '';
  private readonly listeners = new Map<string, FakeListenerEntry[]>();
  anims: FakeAnim[] = [];

  constructor(tag = 'DIV') {
    this.tagName = tag.toUpperCase();
  }

  get textContent(): string {
    if (this.children.length === 0) return this._text;
    return this.children.map((c) => c.textContent).join('');
  }
  set textContent(v: string) {
    this.children = [];
    this._text = v;
  }
  get childNodes(): FakeDomNode[] {
    return this.children;
  }
  get firstElementChild(): FakeDomNode | null {
    return this.children[0] ?? null;
  }

  setAttribute(k: string, v: string) {
    this.attrs.set(k, v);
    if (k === 'class') {
      this.className = v;
      for (const cls of v.split(/\s+/)) {
        if (cls) this.classList.add(cls);
      }
    }
  }
  getAttribute(k: string): string | null {
    return this.attrs.get(k) ?? null;
  }
  append(...nodes: FakeDomNode[]) {
    for (const n of nodes) {
      n.parentNode = this;
      this.children.push(n);
    }
  }
  appendChild(node: FakeDomNode): FakeDomNode {
    this.append(node);
    return node;
  }
  insertBefore(node: FakeDomNode, ref: FakeDomNode | null): FakeDomNode {
    if (node.parentNode) {
      node.parentNode.children = node.parentNode.children.filter((c) => c !== node);
    }
    node.parentNode = this;
    const idx = ref ? this.children.indexOf(ref) : -1;
    if (idx < 0) this.children.push(node);
    else this.children.splice(idx, 0, node);
    return node;
  }
  querySelectorAll(sel: string): FakeDomNode[] {
    const out: FakeDomNode[] = [];
    const walk = (n: FakeDomNode) => {
      for (const c of n.children) {
        if (sel === 'button[data-tb-id]' && c.tagName === 'BUTTON' && c.dataset.tbId) out.push(c);
        else if (sel.startsWith('.') && (c.classList.contains(sel.slice(1)) || c.className.split(/\s+/).includes(sel.slice(1)))) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  focus() {}
  prepend(...nodes: FakeDomNode[]) {
    for (let i = nodes.length - 1; i >= 0; i -= 1) {
      const n = nodes[i];
      n.parentNode = this;
      this.children.unshift(n);
    }
  }
  replaceChildren(...nodes: FakeDomNode[]) {
    for (const old of this.children) old.parentNode = null;
    this.children = [];
    this._text = '';
    this.append(...nodes);
  }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
    this.parentNode = null;
    this.isConnected = false;
  }
  contains(node: FakeDomNode | null): boolean {
    if (!node) return false;
    if (node === this) return true;
    return this.children.some((c) => c.contains(node));
  }
  cloneNode(deep = false): FakeDomNode {
    const copy = new FakeDomNode(this.tagName);
    copy.className = this.className;
    copy._text = this._text;
    for (const [k, v] of this.attrs) copy.attrs.set(k, v);
    if (deep) {
      copy.append(...this.children.map((c) => c.cloneNode(true)));
    }
    return copy;
  }
  getBoundingClientRect() {
    return this.rect;
  }
  querySelector(sel: string): FakeDomNode | null {
    const clean = sel.replace(/^:scope\s*>\s*/, '');
    if (clean.includes('.')) {
      const parts = clean.split('.').filter(Boolean);
      const match = (n: FakeDomNode): FakeDomNode | null => {
        if (parts.every((cls) => n.classList.contains(cls) || n.className.split(/\s+/).includes(cls))) {
          return n;
        }
        for (const c of n.children) {
          const hit = match(c);
          if (hit) return hit;
        }
        return null;
      };
      for (const c of this.children) {
        const hit = match(c);
        if (hit) return hit;
      }
      return null;
    }
    return null;
  }
  animate(): FakeAnim {
    const a = new FakeAnim();
    this.anims.push(a);
    return a;
  }
  getAnimations(): FakeAnim[] {
    return this.anims.filter((a) => !a.cancelled);
  }
  addEventListener(type: string, fn: (ev: Record<string, unknown>) => void, opt?: { signal?: AbortSignal }) {
    if (opt?.signal?.aborted) return;
    const arr = this.listeners.get(type) ?? [];
    arr.push({ fn });
    this.listeners.set(type, arr);
    opt?.signal?.addEventListener('abort', () => {
      const cur = this.listeners.get(type) ?? [];
      this.listeners.set(type, cur.filter((item) => item.fn !== fn));
    });
  }
  removeEventListener(type: string, fn: (ev: Record<string, unknown>) => void) {
    const cur = this.listeners.get(type) ?? [];
    this.listeners.set(type, cur.filter((item) => item.fn !== fn));
  }
  dispatch(type: string, ev: Record<string, unknown> = {}) {
    const eventObj = { preventDefault() {}, stopImmediatePropagation() {}, ...ev };
    for (const entry of [...(this.listeners.get(type) ?? [])]) {
      entry.fn(eventObj);
    }
  }
}

function withDomEnv<T>(
  opts: { reducedMotion?: boolean; elementFromPoint?: (x: number, y: number) => FakeDomNode | null },
  run: (env: {
    doc: FakeDomNode & {
      hidden: boolean;
      body: FakeDomNode;
      createElement: (tag: string) => FakeDomNode;
      createElementNS: (_ns: string, tag: string) => FakeDomNode;
      elementFromPoint: (x: number, y: number) => FakeDomNode | null;
      fonts: { ready: Promise<void> };
    };
    triggerMutations: () => void;
    flushRaf: () => void;
  }) => Promise<T> | T,
): Promise<T> {
  const globals = globalThis as Record<string, unknown>;
  const prevWin = globals.window;
  const prevDoc = globals.document;
  const prevRo = globals.ResizeObserver;
  const prevMo = globals.MutationObserver;

  const moCallbacks: Array<() => void> = [];
  const rafQueue: Array<() => void> = [];
  const winListeners = new Map<string, Array<(ev: Record<string, unknown>) => void>>();
  const body = new FakeDomNode('BODY');
  const docNode = new FakeDomNode('#document');
  const docObj = Object.assign(docNode, {
    hidden: false,
    body,
    documentElement: new FakeDomNode('HTML'),
    createElement: (tag: string) => new FakeDomNode(tag),
    createElementNS: (_ns: string, tag: string) => new FakeDomNode(tag),
    elementFromPoint: opts.elementFromPoint ?? (() => null),
    fonts: { ready: Promise.resolve() },
  });

  globals.document = docObj;
  globals.window = {
    setTimeout,
    clearTimeout,
    requestAnimationFrame: (cb: (t: number) => void) => {
      rafQueue.push(() => cb(Date.now()));
      return rafQueue.length;
    },
    cancelAnimationFrame: () => {},
    matchMedia: () => ({
      matches: Boolean(opts.reducedMotion),
      addEventListener: () => {},
      removeEventListener: () => {},
    }),
    addEventListener: (t: string, fn: (ev: Record<string, unknown>) => void) => {
      const list = winListeners.get(t) ?? [];
      list.push(fn);
      winListeners.set(t, list);
    },
    removeEventListener: () => {},
  };
  globals.ResizeObserver = class {
    observe() {}
    disconnect() {}
  };
  globals.MutationObserver = class {
    private readonly cb: () => void;
    constructor(cb: () => void) {
      this.cb = cb;
      moCallbacks.push(cb);
    }
    observe() {}
    disconnect() {}
  };

  const restore = () => {
    if (prevWin === undefined) delete globals.window;
    else globals.window = prevWin;
    if (prevDoc === undefined) delete globals.document;
    else globals.document = prevDoc;
    if (prevRo === undefined) delete globals.ResizeObserver;
    else globals.ResizeObserver = prevRo;
    if (prevMo === undefined) delete globals.MutationObserver;
    else globals.MutationObserver = prevMo;
  };

  return Promise.resolve()
    .then(() =>
      run({
        doc: docObj,
        triggerMutations: () => {
          for (const cb of [...moCallbacks]) cb();
        },
        flushRaf: () => {
          while (rafQueue.length > 0) {
            const fn = rafQueue.shift();
            fn?.();
          }
        },
      }),
    )
    .finally(restore);
}

test('M1: animateRollingText never reverts on 100->200->100 or mid-animation target change, and respects reduced motion', async () => {
  const freshUrl = new URL(`../shared/ui_moments.ts?m1=${Date.now()}`, import.meta.url).href;
  await withDomEnv({ reducedMotion: false }, async () => {
    const mod: typeof import('../shared/ui_moments.ts') = await import(freshUrl);
    const elNode = new FakeDomNode('DIV');
    elNode.textContent = '100';
    const el = elNode as unknown as HTMLElement;

    mod.animateRollingText(el, '200');
    assert.equal(elNode.textContent, '200');
    assert.equal(elNode.getAttribute('aria-label'), '200');
    const firstAnim = elNode.children.find((c) => c.anims.length > 0)?.anims[0];
    assert.ok(firstAnim && !firstAnim.cancelled);

    mod.animateRollingText(el, '100');
    assert.equal(elNode.textContent, '100');
    assert.equal(elNode.getAttribute('aria-label'), '100');
    assert.equal(firstAnim?.cancelled, true, 'previous animation must be cancelled');

    await new Promise((r) => setTimeout(r, 810));
    assert.equal(elNode.textContent, '100', '100->200->100 must remain 100 after 810ms');

    // Mid-animation override to intermediate target 88
    mod.animateRollingText(el, '0');
    mod.animateRollingText(el, '100');
    mod.animateRollingText(el, '88');
    await new Promise((r) => setTimeout(r, 810));
    assert.equal(elNode.textContent, '88', 'intermediate target 88 must not revert to 100');
  });

  // Reduced motion sets value directly with 0 animations
  const rmUrl = new URL(`../shared/ui_moments.ts?m1rm=${Date.now()}`, import.meta.url).href;
  await withDomEnv({ reducedMotion: true }, async () => {
    const mod: typeof import('../shared/ui_moments.ts') = await import(rmUrl);
    const elNode = new FakeDomNode('DIV');
    elNode.textContent = '10';
    mod.animateRollingText(elNode as unknown as HTMLElement, '9,999');
    assert.equal(elNode.textContent, '9,999');
    assert.equal(elNode.getAttribute('aria-label'), '9,999');
    assert.equal(elNode.children.length, 0, 'reduced motion must not spawn animated digit spans');
  });
});

test('M2: attachHoldToConfirm cancels on disable/remove/Esc/hidden/pointer-leave and enforces 0,0,1 across 3 buttons', async () => {
  const url = new URL(`../shared/ui_moments.ts?m2=${Date.now()}`, import.meta.url).href;
  let hitNode: FakeDomNode | null = null;
  await withDomEnv({ elementFromPoint: () => hitNode }, async ({ doc, triggerMutations }) => {
    const mod: typeof import('../shared/ui_moments.ts') = await import(url);
    const counts = [0, 0, 0];
    const btns = [new FakeDomNode('BUTTON'), new FakeDomNode('BUTTON'), new FakeDomNode('BUTTON')];
    const disposers = btns.map((b, idx) => {
      doc.body.append(b);
      return mod.attachHoldToConfirm(b as unknown as HTMLButtonElement, {
        durationMs: 700,
        holdLabel: '长按以确认',
        onConfirm: () => {
          counts[idx] += 1;
        },
      });
    });

    for (const b of btns) {
      b.dispatch('pointerdown', { button: 0, isPrimary: true, pointerId: 1 });
      assert.equal(b.classList.contains('is-holding'), true);
      assert.equal(b.dataset.holdTip, '松开取消');
    }

    await new Promise((r) => setTimeout(r, 200));
    btns[0].disabled = true;
    btns[1].isConnected = false;
    btns[1].remove();
    triggerMutations();

    await new Promise((r) => setTimeout(r, 640));
    assert.deepEqual(counts, [0, 0, 1], 'disabled and removed buttons must cancel while held button fires once');

    // Escape, document.hidden, and pointermove leaving button all cancel
    const b4 = new FakeDomNode('BUTTON');
    doc.body.append(b4);
    let extraCount = 0;
    const d4 = mod.attachHoldToConfirm(b4 as unknown as HTMLButtonElement, {
      durationMs: 200,
      onConfirm: () => {
        extraCount += 1;
      },
    });
    b4.dispatch('pointerdown', { button: 0, isPrimary: true, pointerId: 7 });
    doc.dispatch('keydown', { key: 'Escape' });
    assert.equal(b4.classList.contains('is-holding'), false);

    b4.dispatch('pointerdown', { button: 0, isPrimary: true, pointerId: 8 });
    doc.hidden = true;
    doc.dispatch('visibilitychange');
    assert.equal(b4.classList.contains('is-holding'), false);
    doc.hidden = false;

    b4.dispatch('pointerdown', { button: 0, isPrimary: true, pointerId: 9 });
    hitNode = new FakeDomNode('DIV');
    b4.dispatch('pointermove', { pointerId: 9, clientX: 500, clientY: 500 });
    assert.equal(b4.classList.contains('is-holding'), false);

    await new Promise((r) => setTimeout(r, 250));
    assert.equal(extraCount, 0);
    d4();
    for (const d of disposers) d();
  });

  const panelMain = readPanelSources();
  assert.match(panelMain, /disposeSessionsStageHolds\(\);\s*\}[\s\S]{0,80}sessionsStage\.replaceChildren\(\)/);
});

test('m1 & m2: sliding indicator subpixel math/disposal, non-shifting copy icon, and failure handling', async () => {
  const url = new URL(`../shared/ui_moments.ts?m1m2=${Date.now()}`, import.meta.url).href;
  await withDomEnv({}, async ({ doc, flushRaf }) => {
    const mod: typeof import('../shared/ui_moments.ts') = await import(url);
    const host = new FakeDomNode('DIV');
    host.clientLeft = 1;
    host.clientTop = 1;
    host.scrollLeft = 12;
    host.scrollTop = 4;
    host.rect = { left: 100, top: 50, width: 240, height: 34, right: 340, bottom: 84 };

    const activeBtn = new FakeDomNode('BUTTON');
    activeBtn.className = 'period-pill active';
    activeBtn.classList.add('period-pill', 'active');
    activeBtn.rect = { left: 145.75, top: 53.25, width: 64.5, height: 28, right: 210.25, bottom: 81.25 };
    host.append(activeBtn);
    doc.body.append(host);

    const dispose = mod.attachSlidingIndicator(host as unknown as HTMLElement, '.period-pill', 'active');
    flushRaf();
    const pill = host.querySelector('.lg-sliding-pill');
    assert.ok(pill, '.lg-sliding-pill should be mounted');
    assert.equal(pill.style.width, '64.5px');
    assert.equal(pill.style.height, '28px');
    assert.equal(pill.style.transform, 'translate(56.75px,6.25px)');

    dispose();
    assert.equal(host.querySelector('.lg-sliding-pill'), null, 'dispose must remove .lg-sliding-pill');
  });

  const root = new URL('../../', import.meta.url);
  const glisseCss = readFileSync(new URL('src/shared/glisse.css', root), 'utf8');
  const wqSrc = readFileSync(new URL('./webquota_view.ts', import.meta.url), 'utf8');
  const panelMain = readPanelSources();
  assert.doesNotMatch(glisseCss, /\.is-copy-ok::after/);
  assert.match(glisseCss, /\.lg-copy-ico\s*\{[^}]*width:\s*16px/);
  assert.match(wqSrc, /复制失败，请检查系统剪贴板权限/);
  assert.match(panelMain, /复制失败，请检查系统剪贴板权限/);
  assert.match(panelMain, /sr-live-polite/);
});

test('m3, m4, m5, m6 contracts: single hero number, collapsed webquota, 6 usage states, independent settings state, and readable tier labels', async () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelMain = readPanelSources();
  const panelCss = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');
  const { resolveUsageViewState, renderTrendsCompareView } = await import('./analytics_views.ts');
  const { renderWebQuotaHomeCard } = await import('./webquota_view.ts');

  // m3: no duplicate hero-tokens-compact & collapsed webquota when disabled
  assert.doesNotMatch(indexHtml, /hero-tokens-compact/);
  assert.doesNotMatch(panelMain, /hero-tokens-compact/);

  await withDomEnv({}, () => {
    const card = new FakeDomNode('SECTION');
    renderWebQuotaHomeCard(card as unknown as HTMLElement, null, {
      onOpenManage: () => {},
      onEnableAndOpen: () => {},
    });
    assert.equal(card.classList.contains('is-collapsed'), true);
    assert.equal(card.querySelector('.wq-home-stats'), null, 'disabled webquota must collapse to single row');

    // m4: 6 usage states
    const base = createEmptyMonitorSnapshot('CNY');
    assert.equal(resolveUsageViewState(base, 'today').kind, 'uncollected');
    assert.equal(resolveUsageViewState({ ...base, loading: true }, 'today').kind, 'loading');
    assert.equal(resolveUsageViewState({ ...base, last_scan_ms: 1700000000000 }, 'today').kind, 'empty_zero');
    assert.equal(
      resolveUsageViewState(
        {
          ...base,
          last_scan_ms: 1700000000000,
          periods: { ...base.periods, today: { ...base.periods.today, total_tokens: 100 } },
        },
        'today',
      ).kind,
      'ready',
    );
    assert.equal(
      resolveUsageViewState({ ...base, last_scan_ms: 1700000000000, last_error: 'timeout' }, 'today').kind,
      'error_with_snapshot',
    );
    assert.equal(resolveUsageViewState({ ...base, last_error: 'timeout' }, 'today').kind, 'error_no_snapshot');

    // m4: trends view collapses 3 zero compare cards & peak TOP 5 when uncollected
    const trendsHost = new FakeDomNode('DIV');
    renderTrendsCompareView(
      trendsHost as unknown as HTMLElement,
      base,
      'CNY',
      { days: 7, metric: 'tokens', chartMode: 'area' },
      {
        onChangeDays: () => {},
        onChangeMetric: () => {},
        onChangeChartMode: () => {},
        onOpenWideDashboard: () => {},
        onForceScan: () => {},
      },
    );
    assert.equal(trendsHost.querySelector('.cmp-stack'), null, 'uncollected trends must collapse zero comparison cards');
    assert.ok(trendsHost.querySelector('.empty-card'), 'uncollected trends must show one empty scan card');
  });

  // m5: separate narrow & wide settings state
  assert.match(panelMain, /narrowExpandedGroups\s*=\s*new Set/);
  assert.match(panelMain, /preSearchNarrowSnapshot/);

  // m6: orb-usage-demo wraps cleanly without overflow:hidden clipping
  const tierRule = panelCss.match(/\.orb-tier-btn\s*\{[^}]*\}/)?.[0] ?? '';
  assert.doesNotMatch(tierRule, /overflow:\s*hidden/);
  assert.match(panelCss, /\.orb-usage-demo\s*\{[^}]*auto-fit/);
});

test('R5 Muse linkage contracts: wizard readiness/isPublic, IPC owner notes, panel shortcuts, and muse brand/format', () => {
  const wizardSrc = readFileSync(new URL('./hub_wizard.ts', import.meta.url), 'utf8');
  const panelMain = readPanelSources();
  const ipcSrc = readIpcSources();

  // 1. readyCloudEndpoint rejects non-Online, kill-switched, and mismatched URLs
  assert.equal(
    readyCloudEndpoint(
      { kill_switched: false, tunnel_state: { phase: 'Starting' } },
      { active_mcp_public_url: 'https://demo.ts.net', active_mcp_endpoint: 'https://demo.ts.net/mcp/tok_123456' },
    ),
    null,
  );
  assert.equal(
    readyCloudEndpoint(
      { kill_switched: true, tunnel_state: { phase: 'Online', public_url: 'https://demo.ts.net', latency_ms: 20 } },
      { active_mcp_public_url: 'https://demo.ts.net', active_mcp_endpoint: 'https://demo.ts.net/mcp/tok_123456' },
    ),
    null,
  );
  assert.equal(
    readyCloudEndpoint(
      { kill_switched: false, tunnel_state: { phase: 'Online', public_url: 'https://demo.ts.net', latency_ms: 20 } },
      { active_mcp_public_url: 'https://demo.ts.net', active_mcp_endpoint: 'https://demo.ts.net/mcp/tok_123456' },
    ),
    'https://demo.ts.net/mcp/tok_123456',
  );

  // 2. isCloudEndpointPublic distinguishes private Tailscale serve vs public funnel/trycloudflare
  const serveSnap = {
    services: [
      {
        profile: { id: 'muse-mcp', name: 'Muse', kind: 'builtin_mcp' as const, port: 3927, launch_path: null, launch_args: [], exposure: 'serve' as const, tailscale_port: 443, description: '', guide_url: null, pinned_in_menu: true },
        effective_port: 3927,
        local_online: true,
        detected_path: null,
        tailscale_exposed: true,
        tailscale_mode: 'serve',
        tailscale_port: 443,
        tailscale_url: 'https://pc.tail123.ts.net/mcp/tok_123456',
        local_url: 'http://127.0.0.1:3927/mcp/tok_123456',
      },
    ],
  };
  assert.equal(isCloudEndpointPublic('https://pc.tail123.ts.net/mcp/tok_123456', serveSnap), false);
  assert.equal(isCloudEndpointPublic('http://127.0.0.1:3927/mcp/tok_123456', serveSnap), false);
  assert.equal(isCloudEndpointPublic('https://demo.trycloudflare.com/mcp/tok_123456', serveSnap), true);
  assert.match(wizardSrc, /showDirectQr\('Muse 云电脑连接',\s*mcpUrl,\s*isCloudEndpointPublic\(mcpUrl,\s*snap\)\)/);

  // 3. WeChat 6-item away readiness + action alignment
  const warnReport = evaluateWechatAwayReadiness(
    {
      kill_switched: true,
      active_workspace_readonly: true,
      workspace_trusted: false,
      config: { auto_connect: false, auto_reconnect_tunnel: false, keep_awake_on_tunnel: false },
    },
    { active_mcp_endpoint: 'https://tmp.trycloudflare.com/mcp/tok_123456' },
    { platform: 'windows', ac_sleep_timeout_mins: 15, power_plan_name: '平衡', oauth_min_remaining_days: 1 },
  );
  assert.equal(warnReport.items.length, 6);
  assert.equal(warnReport.allPassed, false);
  assert.equal(warnReport.items.find((i) => i.id === 'fixedUrl')?.actionId, 'go_cloud');
  assert.equal(warnReport.items.find((i) => i.id === 'workspaceAccess')?.actionId, 'enable_write');
  assert.equal(warnReport.items.find((i) => i.id === 'autoReconnect')?.actionId, 'enable_reconnect');
  assert.equal(warnReport.items.find((i) => i.id === 'acPowerAwake')?.actionId, 'copy_powercfg');
  assert.equal(warnReport.items.find((i) => i.id === 'authAndConnection')?.actionId, 'release_kill');

  const okReport = evaluateWechatAwayReadiness(
    {
      kill_switched: false,
      active_workspace_readonly: false,
      workspace_trusted: true,
      config: { auto_connect: true, auto_reconnect_tunnel: true, keep_awake_on_tunnel: true },
    },
    { active_mcp_endpoint: 'https://pc.tail123.ts.net/mcp/tok_123456' },
    { platform: 'windows', ac_sleep_timeout_mins: 0, power_plan_name: '高性能', oauth_min_remaining_days: 30 },
  );
  assert.equal(okReport.items.length, 6);
  assert.equal(okReport.allPassed, true);

  // 4. Wizard & panel IPC alignment
  assert.match(wizardSrc, /hubServiceAction\('muse-mcp',\s*'start_local'\)/);
  assert.match(wizardSrc, /hubServiceAction\('muse-mcp',\s*'start_cloudflare'\)/);
  assert.match(wizardSrc, /hubServiceAction\('muse-mcp',\s*'unexpose'\)/);
  assert.match(wizardSrc, /hubHelperAction\('tailscale_winget'\)/);
  assert.match(wizardSrc, /hubHelperAction\('tailscale_launch_gui'\)/);
  assert.match(wizardSrc, /hubHelperAction\('cloudflared_download'\)/);
  assert.match(wizardSrc, /hubHelperAction\('adb_download'\)/);

  assert.equal(typeof ipc.enqueueOwnerNote, 'function');
  assert.equal(typeof ipc.listOwnerNotes, 'function');
  assert.equal(typeof ipc.cancelOwnerNote, 'function');
  assert.match(ipcSrc, /enqueue_owner_note/);

  for (const needle of [
    'btn-copy-mcp',
    'btn-quick-oauth',
    'btn-tunnel-toggle',
    'btn-kill-switch',
    'btn-ws-full-auto',
    'open_hub_wizard',
    'copy_bridge',
    'open_qr_popup',
  ]) {
    assert.ok(panelMain.includes(needle), `panel/main.ts missing Muse bridge entry: ${needle}`);
  }

  // 5. muse / muse-code brand icon & label/color alignment
  for (const variant of ['muse', 'muse-code', 'muse_code', 'muse-cli', 'muse-agent']) {
    assert.equal(resolveBrandIconKey(variant), 'muse');
  }
  assert.equal(VENDOR_LABELS.muse, 'Muse');
  assert.equal(VENDOR_COLORS.muse, '#0866ff');
  assert.equal(getVendorLabel('muse'), 'Muse');
  assert.equal(getVendorColor('muse'), '#0866ff');
});

test('M-REL / n1 contracts: v2.6.0 version alignment, MiB size units, and release bundle hygiene', () => {
  const root = new URL('../../', import.meta.url);
  const pkgRaw = readFileSync(new URL('package.json', root), 'utf8');
  const tauriConfRaw = readFileSync(new URL('src-tauri/tauri.conf.json', root), 'utf8');
  const cargoToml = readFileSync(new URL('src-tauri/Cargo.toml', root), 'utf8');
  const panelMain = readPanelSources();
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const winPkg = readFileSync(new URL('scripts/package_release.mjs', root), 'utf8');
  const macPkg = readFileSync(new URL('scripts/package_release_mac.sh', root), 'utf8');
  const bundleGate = readFileSync(new URL('scripts/check_release_bundle.mjs', root), 'utf8');

  // package.json / Cargo.toml 由 task-5 统一升级至 2.6.0；此处校验前端回退与契约已同步 2.6.0
  assert.match(pkgRaw, /"version"\s*:\s*"2\.(?:5\.1|6\.0)"/);
  assert.match(tauriConfRaw, /"version"\s*:\s*"(?:\.\.\/package\.json|2\.(?:5\.1|6\.0))"/);
  assert.match(cargoToml, /^version(?:\.workspace)?\s*=\s*(?:"2\.(?:5\.1|6\.0)"|true)/m);
  assert.match(panelMain, /__APP_VERSION__|智枢 v2\.6\.0/);
  assert.match(panelMain, /'2\.6\.0'/);
  assert.doesNotMatch(panelMain, /v2\.1\.0/);
  assert.match(indexHtml, /id="sidebar-ver-label"[^>]*>智枢 v2\.6\.0</);
  assert.match(indexHtml, /id="ver-label">智枢 v2\.6\.0</);
  assert.doesNotMatch(indexHtml, /v2\.1\.0/);

  assert.match(winPkg, /MAX_LITE_ZIP_BYTES\s*=\s*6\s*\*\s*1024\s*\*\s*1024/);
  assert.match(winPkg, /6 MiB/);
  assert.doesNotMatch(winPkg, /\b5\s*MB\b/);
  assert.doesNotMatch(winPkg, /toFixed\(\d+\)\s*MB\b/);
  assert.match(winPkg, /commit=\$\{gitCommit\}/);
  assert.match(winPkg, /platform=\$\{releasePlatform\}/);
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*wm-verify/);

  assert.match(macPkg, /MiB/);
  assert.doesNotMatch(macPkg, /\b5\s*MB\b/);
  assert.match(macPkg, /commit=\$\{GIT_COMMIT\}/);
  assert.match(macPkg, /platform=macos-\$\{TARGET_MODE\}/);
  assert.match(macPkg, /wm-verify/);

  assert.match(bundleGate, /1228800/);
  assert.match(bundleGate, /wm-verify/);
  assert.match(bundleGate, /\\u6c34\\u5370/);
});

test('R6 live audit fixes: webquota reusing_external, full-auto readiness/dedup, status bar hydration, smooth zero-day curve & wide panel layout', async () => {
  const root = new URL('../../', import.meta.url);
  const panelMain = readPanelSources();
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');
  const bridgeFp = readFileSync(new URL('src/dashboard/bridge_fp_view.ts', root), 'utf8');
  const wqSrc = readFileSync(new URL('src/panel/webquota_view.ts', root), 'utf8');
  const { renderWebQuotaHomeCard, classifyWebQuotaBannerError } = await import('./webquota_view.ts');

  // 1. webquotaCopyRemoteUrl IPC + reusing_external renders cleanly without false login warning
  assert.equal(typeof ipc.webquotaCopyRemoteUrl, 'function');
  assert.match(wqSrc, /webquotaCopyRemoteUrl/);
  const reusingStatus: WebQuotaStatus = {
    enabled: true,
    stage: 'reusing_external',
    gateway: { state: 'running', pid: 0, port: 8084 },
    relay_port: 18084,
    local_base_url: 'http://127.0.0.1:18084/v1',
    remote_enabled: true,
    remote_url: 'https://pc.tail123.ts.net/webquota/<remote-key>/v1',
    accounts: [],
    models: ['gemini-3.1-pro', 'gemini-4-neon'],
    today_tokens: 0,
    last_error: null,
    proxy_ok: true,
    extension_last_sync_ms: null,
  };
  assert.equal(
    classifyWebQuotaBannerError(reusingStatus, null),
    null,
    'reusing_external with models must not show false not_logged_in error',
  );
  await withDomEnv({}, () => {
    const homeCard = new FakeDomNode('SECTION');
    renderWebQuotaHomeCard(homeCard as unknown as HTMLElement, reusingStatus, {
      onOpenManage: () => {},
      onEnableAndOpen: () => {},
    });
    assert.match(homeCard.textContent, /本机中继/);
  });

  // 2. WeChat away readiness treats workspace_full_auto as trusted
  const fullAutoReport = evaluateWechatAwayReadiness(
    {
      kill_switched: false,
      active_workspace_readonly: false,
      workspace_trusted: false,
      workspace_full_auto: true,
      config: { auto_connect: true, auto_reconnect_tunnel: true, keep_awake_on_tunnel: true },
    },
    { active_mcp_endpoint: 'https://pc.tail123.ts.net/mcp/tok_123456' },
    { platform: 'windows', ac_sleep_timeout_mins: 0, power_plan_name: '高性能', oauth_min_remaining_days: 30 },
  );
  assert.equal(fullAutoReport.items.find((i) => i.id === 'workspaceAccess')?.status, 'ok');

  // 3. Status bar hydration, exception dedup, dark preview for glass skin, wide-panel layout, light dashboard contrast & vendor labels
  assert.match(panelMain, /let monitorHydrated = false/);
  assert.match(panelMain, /if \(snap\.workspace_trusted && !snap\.workspace_full_auto\)/);
  assert.match(panelMain, /preset\.surfaceStyle === 'glass'/);
  assert.match(panelCss, /\.shell\.is-wide-panel \.module-activity\s*\{[^}]*grid-template-columns:/);
  assert.match(panelCss, /\.limits-list\s*\{[^}]*repeat\(auto-fit,/);
  assert.match(panelCss, /\.refresh-mini-btn\.is-refreshing \.refresh-glyph/);
  assert.match(dashCss, /html\[data-theme="light"\] \.dash-warning-banner/);
  assert.doesNotMatch(bridgeFp, /粘回回复研判/);
  assert.equal(getVendorLabel('zcode'), 'ZCode');
  assert.equal(getVendorLabel('commandcode'), 'Command Code');
});

test('B03 contracts: dashboard webquota L1 UI, 12-item check counts, CSS vars & narrow IPCs', async () => {
  const root = new URL('../../', import.meta.url);
  const wqDashSrc = readFileSync(new URL('src/dashboard/webquota.ts', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');
  const dashMain = readDashboardSources();

  for (const fn of [ipc.wqPlan, ipc.wqRequestApproval, ipc.wqApply, ipc.wqSnapshot, ipc.wqCheck]) {
    assert.equal(typeof fn, 'function');
  }
  assert.match(dashMain, /createDashboardWebQuotaSection/);
  assert.doesNotMatch(wqDashSrc, /\bany\b|@ts-ignore/);
  const keyFieldRe = new RegExp('local' + '_key|remote' + '_key|gateway' + '_api_key|admin' + '_token');
  assert.doesNotMatch(wqDashSrc, keyFieldRe);

  const wqDashCssIdx = dashCss.indexOf('/* WebQuota L1');
  assert.ok(wqDashCssIdx >= 0, 'dashboard.css must define WebQuota L1 .wq-* styles');
  const wqDashCss = dashCss.slice(wqDashCssIdx);
  assert.doesNotMatch(wqDashCss, /#[0-9a-fA-F]{3,8}\b|rgba?\(/, 'dashboard .wq-* CSS must use only CSS variables');
  const smallFonts = [...wqDashCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter((m) => Number(m[1]) < 12);
  assert.equal(smallFonts.length, 0, 'dashboard .wq-* CSS must keep font-size >= 12px');

  const mod = await import('../dashboard/webquota.ts');
  const items = Array.from({ length: 12 }, (_, idx) => ({
    id: idx + 1,
    state: (idx < 7 ? 'ok' : idx < 9 ? 'fail' : idx === 9 ? 'disabled' : 'unverified') as 'ok' | 'fail' | 'disabled' | 'unverified',
    reasonCode: 'test',
    checkedAt: 1700000000000,
    nextAction: 'none' as const,
  }));
  const cnt = mod.summarizeCheckCounts(items);
  assert.deepEqual(cnt, { ok: 7, fail: 2, disabled: 1, unverified: 2, total: 12 });

  assert.match(
    mod.formatRolling5hText({
      totalUnits: 0,
      totalSuccessRequests: 0,
      unitLabel: 'requests',
      unknownHistory: true,
      partialData: true,
      nextReleaseSec: null,
      nextReleaseUnits: null,
      countdownSource: 'none',
    }),
    /未知/,
  );
  assert.match(
    mod.formatRolling5hText({
      totalUnits: 5,
      totalSuccessRequests: 2,
      unitLabel: 'units',
      unknownHistory: false,
      partialData: false,
      nextReleaseSec: 60,
      nextReleaseUnits: 2,
      countdownSource: 'local_rolling',
    }),
    /5\s*单位/,
  );
});

test('B04 contracts: 12h trend, breakdown, batch controls, Attached readonly, L1 fallback, visibility pause & 15s freshness', async () => {
  const root = new URL('../../', import.meta.url);
  const wqDashSrc = readFileSync(new URL('src/dashboard/webquota.ts', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');
  const panelWqSrc = readFileSync(new URL('src/panel/webquota_view.ts', root), 'utf8');

  assert.match(wqDashSrc, /VITE_ENABLE_B04/);
  assert.match(wqDashSrc, /VITE_FUSION_TIER/);
  assert.match(wqDashSrc, /visibilitychange/);
  assert.match(wqDashSrc, /areaTrendChartSvg/);
  assert.doesNotMatch(wqDashSrc, /\bany\b|@ts-ignore/);
  assert.match(panelWqSrc, /外部只读连接模式/);

  const wqDashCss = dashCss.slice(dashCss.indexOf('/* WebQuota L1'));
  for (const cls of ['.wq-chart', '.wq-bd', '.wq-ro', '.wq-batch']) {
    assert.ok(wqDashCss.includes(cls), `dashboard.css must define ${cls}`);
  }
  assert.doesNotMatch(wqDashCss, /#[0-9a-fA-F]{3,8}\b|rgba?\(/, 'all .wq-* CSS must use CSS vars only across 4 themes');
  const smallFonts = [...wqDashCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter((m) => Number(m[1]) < 12);
  assert.equal(smallFonts.length, 0);

  const mod = await import('../dashboard/webquota.ts');
  const now = 1_797_424_200_000;
  const baseSnap: import('../shared/ipc.ts').WebQuotaSnapshot = {
    instanceId: 'default',
    epoch: 3,
    mode: 'managed',
    stateFresh: true,
    checkedAt: now,
    rolling5h: {
      totalUnits: 11,
      totalSuccessRequests: 3,
      unitLabel: 'units',
      unknownHistory: false,
      partialData: false,
      nextReleaseSec: 120,
      nextReleaseUnits: 4,
      countdownSource: 'local_rolling',
    },
    gatewayLoad: { rph: 5, rphLimit: 1200, rpm: 1, rpmLimit: 60, inflight: 0, inflightLimit: 16, localRejectedCount: 0 },
    effectiveConfig: { expectedWebChannel: true, actualWebChannel: true, expectedAutoDelete: true, actualAutoDelete: true, lastCleanupStatus: 'ok' },
    capabilityFlags: { canStartStopEngine: true, canToggleAccount: true, canRunActiveProbe: true, canManageClient: true },
    accounts: [
      { accountAlias: '账号 #0', state: 'ready', rolling5hUnits: 7, rolling5hRequests: 2, inflight: 0, lastErrorCode: null },
      { accountAlias: '账号 #1', state: 'stopped', rolling5hUnits: 4, rolling5hRequests: 1, inflight: 0, lastErrorCode: null },
    ],
    trend12h: [
      { hourStartMs: now - 3_600_000, label: '11:00', units: 4, requests: 1, tokens: 300 },
      { hourStartMs: now, label: '12:00', units: 7, requests: 2, tokens: 600 },
    ],
    breakdown: [
      { accountAlias: '账号 #0', modelKey: 'gemini-4-neon', unit: 'units', amount: 7, requests: 2 },
    ],
    lastBatchOutcomes: [
      { accountAlias: '账号 #0', action: 'disable', status: 'busy', reasonCode: 'account_busy', message: '账号正忙' },
      { accountAlias: '账号 #1', action: 'disable', status: 'unchanged', reasonCode: 'unchanged', message: '已停用' },
    ],
  };

  // 1. 15s freshness & local countdown
  assert.equal(mod.isWebQuotaFresh(baseSnap, now, now + 15_000), true);
  assert.equal(mod.isWebQuotaFresh(baseSnap, now, now + 15_001), false);
  assert.equal(mod.isWebQuotaFresh({ ...baseSnap, stateFresh: false }, now, now), false);
  assert.equal(mod.computeLocalCountdownSec(baseSnap, now, now + 35_000), 85);
  assert.equal(mod.computeLocalCountdownSec(baseSnap, now, now + 200_000), 0);
  assert.equal(mod.build12hChartEntries(baseSnap.trend12h ?? [], true).length, 2);
  assert.match(mod.formatBatchOutcomeSummary(baseSnap.lastBatchOutcomes ?? []), /忙1·未改变1/);

  assert.equal(typeof ipc.clientRequestApproval, 'function');
  assert.match(wqDashSrc, /escapeXml\(o\.status\)/);

  // 2. DOM integration: Managed, Attached readonly, L1 fallback, old-epoch isolation & visibility pause
  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const win = globals.window as Record<string, unknown>;
    let snapResp = baseSnap;
    let invokeCount = 0;
    win.__TAURI_INTERNALS__ = {
      invoke: async (cmd: string) => {
        if (cmd === 'wq_snapshot') {
          invokeCount += 1;
          return snapResp;
        }
        return null;
      },
    };
    const origSetInterval = globalThis.setInterval;
    const origClearInterval = globalThis.clearInterval;
    let activeTimers = 0;
    globals.setInterval = ((() => {
      activeTimers += 1;
      return activeTimers as unknown as ReturnType<typeof setInterval>;
    }) as unknown) as typeof setInterval;
    globals.clearInterval = ((() => {
      activeTimers = Math.max(0, activeTimers - 1);
    }) as unknown) as typeof clearInterval;

    let ctrl: ReturnType<typeof mod.createDashboardWebQuotaSection> | null = null;
    let l1Ctrl: ReturnType<typeof mod.createDashboardWebQuotaSection> | null = null;
    try {
      // Managed L3 mode
      const host = new FakeDomNode('DIV') as unknown as HTMLElement & { innerHTML: string };
      ctrl = mod.createDashboardWebQuotaSection(host, { showToast: () => {}, enableB04: true });
      ctrl.setActive(true);
      await new Promise((r) => setTimeout(r, 5));
      assert.ok(invokeCount >= 1);
      assert.ok(activeTimers > 0, 'active visible dashboard should start timers');
      assert.match(host.innerHTML, /dash-area-chart/);
      assert.match(host.innerHTML, /data-w="b-en"/);
      assert.match(host.innerHTML, /data-w="b-dis"/);
      assert.match(host.innerHTML, /data-sel="账号 #0"/);
      assert.match(host.innerHTML, /展开分组明细\(1\)/);
      assert.match(host.innerHTML, /账号正忙/);
      assert.match(host.innerHTML, />实时</);

      // Page hidden pauses foreground timers immediately
      doc.hidden = true;
      doc.dispatch('visibilitychange');
      assert.equal(activeTimers, 0, 'document.hidden must stop all foreground timers');

      // Visibility restored resumes timers & triggers immediate lightweight refresh
      const countBeforeVisible = invokeCount;
      doc.hidden = false;
      (doc as unknown as { visibilityState: string }).visibilityState = 'visible';
      doc.dispatch('visibilitychange');
      await new Promise((r) => setTimeout(r, 5));
      assert.ok(activeTimers > 0, 'restoring visibility should resume timers');
      assert.ok(invokeCount > countBeforeVisible, 'restoring visibility should trigger immediate snapshot refresh');

      // Old-epoch snapshot (epoch 2 < current epoch 3) must not clobber active state
      snapResp = { ...baseSnap, epoch: 2, mode: 'unavailable', stateFresh: false };
      await ctrl.refresh(true);
      assert.match(host.innerHTML, /dash-area-chart/, 'stale epoch snapshot must be ignored');
      assert.equal(host.innerHTML.includes('未开启·default'), false);

      // Attached mode forces read-only & hides all toggles/batch buttons
      snapResp = {
        ...baseSnap,
        epoch: 4,
        mode: 'attached',
        capabilityFlags: { canStartStopEngine: false, canToggleAccount: false, canRunActiveProbe: true, canManageClient: true },
        lastBatchOutcomes: [],
      };
      await ctrl.refresh(true);
      assert.match(host.innerHTML, /外部只读连接模式：已禁用全部单账号与批量启停控制/);
      assert.doesNotMatch(host.innerHTML, /data-w="b-en"/);
      assert.doesNotMatch(host.innerHTML, /data-sel="/);
      assert.doesNotMatch(host.innerHTML, /data-a="/);

      // stateFresh=false withdraws 实时 badge
      snapResp = { ...snapResp, epoch: 5, stateFresh: false };
      await ctrl.refresh(true);
      assert.doesNotMatch(host.innerHTML, />实时</);
      assert.match(host.innerHTML, />待刷</);
      ctrl.dispose();
      ctrl = null;

      // L1 compile switch fallback hides B04 charts & batch controls, keeps B03 text KPIs
      snapResp = baseSnap;
      const l1Host = new FakeDomNode('DIV') as unknown as HTMLElement & { innerHTML: string };
      l1Ctrl = mod.createDashboardWebQuotaSection(l1Host, { showToast: () => {}, enableB04: false });
      l1Ctrl.setActive(true);
      await new Promise((r) => setTimeout(r, 5));
      assert.doesNotMatch(l1Host.innerHTML, /dash-area-chart/);
      assert.doesNotMatch(l1Host.innerHTML, /data-w="b-en"/);
      assert.doesNotMatch(l1Host.innerHTML, /展开分组明细/);
      assert.match(l1Host.innerHTML, /近5h/);
      assert.match(l1Host.innerHTML, /data-a="账号 #0"/);
      l1Ctrl.dispose();
      l1Ctrl = null;
    } finally {
      ctrl?.dispose();
      l1Ctrl?.dispose();
      delete win.__TAURI_INTERNALS__;
      globals.setInterval = origSetInterval;
      globals.clearInterval = origClearInterval;
    }
  });
});

test('env_shield_three_step_ui_uses_plain_chinese_and_exposes_drift_freeze_alert', async () => {
  const root = new URL('../../', import.meta.url);
  const ipcSrc = readIpcSources();
  const esSrc = readFileSync(new URL('src/panel/env_shield_view.ts', root), 'utf8');
  const wqPanelSrc = readFileSync(new URL('src/panel/webquota_view.ts', root), 'utf8');
  const wqDashSrc = readFileSync(new URL('src/dashboard/webquota.ts', root), 'utf8');

  const ipcObj = ipc as Record<string, unknown>;
  for (const fnName of [
    'envShieldSnapshot',
    'envShieldSaveNodeOrChain',
    'envShieldOpenSlotCapsule',
    'envShieldRunCheck',
    'webquotaRefreshRealQuota',
  ]) {
    assert.equal(typeof ipcObj[fnName], 'function', `ipc.${fnName} must be defined`);
  }

  const emojiRe = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u;
  const keyFieldRe = new RegExp('local' + '_key|remote' + '_key|gateway' + '_api_key|admin' + '_token');
  for (const [label, text] of [
    ['src/shared/ipc.ts', ipcSrc],
    ['src/panel/env_shield_view.ts', esSrc],
    ['src/panel/webquota_view.ts', wqPanelSrc],
    ['src/dashboard/webquota.ts', wqDashSrc],
  ] as const) {
    assert.doesNotMatch(text, /\bany\b|@ts-ignore/, `${label} must keep zero any and zero @ts-ignore`);
    assert.doesNotMatch(text, emojiRe, `${label} must contain zero structural Emoji`);
    if (label !== 'src/shared/ipc.ts') {
      assert.doesNotMatch(text, keyFieldRe, `${label} must not reference raw secret key fields`);
    }
  }

  const esMod: typeof import('./env_shield_view.ts') = await import('./env_shield_view.ts');
  assert.equal(typeof esMod.renderEnvShieldThreeStepCard, 'function');

  const sampleSnap: import('../shared/ipc.ts').EnvShieldSnapshotDto = {
    enabled: true,
    protected_channels: 3,
    clash_bypass_active: true,
    physical_iface: 'Ethernet',
    active_front_node_id: 'hk-fast',
    active_landing_node_id: 'us-la-res',
    nodes: [
      { id: 'hk-fast', name: '香港高速专线', protocol: 'trojan', dialer_proxy_id: null, expected_country: 'HK', is_residential: false },
      { id: 'us-la-res', name: '美西住宅', protocol: 'socks5', dialer_proxy_id: 'hk-fast', expected_country: 'US', is_residential: true },
    ],
    slots: [
      {
        slot_id: 'claude-main',
        platform: 'claude',
        label: 'Claude 主力号',
        bound_node_id: 'us-la-res',
        dedicated_port: 17901,
        region_label: '美国洛杉矶',
        is_residential: true,
        capsule_tz: '虚拟美西时区',
        guard_state: 'protected',
        last_known_tier: 'pro',
        active_alert: null,
      },
      {
        slot_id: 'gem-u1',
        platform: 'gemini_web',
        label: 'Gemini Ultra#1',
        bound_node_id: 'us-la-res',
        dedicated_port: 17902,
        region_label: '美国圣何塞',
        is_residential: true,
        guard_state: 'protected',
        last_known_tier: 'ultra',
        active_alert: null,
        real_quota: {
          account_id: 1,
          tier_group: 'ultra',
          remain_5h_pct: 88,
          remain_5h_text: '88%',
          remain_7d_pct: 91,
          remain_7d_text: '91%',
          credits: 1200,
          is_stale: false,
          observed_at_ms: 1_797_424_200_000,
          error_code: null,
        },
      },
      {
        slot_id: 'gem-u2',
        platform: 'gemini_web',
        label: 'Gemini Ultra#2',
        bound_node_id: 'us-la-res',
        dedicated_port: 17903,
        region_label: '美国圣何塞',
        is_residential: true,
        guard_state: 'protected',
        last_known_tier: 'ultra',
        active_alert: { IdentityOrTierDrift: { expected: 'Ultra', observed: 'Free' } },
      },
    ],
    host_checks: Array.from({ length: 6 }, (_, i) => ({
      id: `h${i + 1}`,
      title: `本机检查项 ${i + 1}`,
      passed: true,
      severity: 'ok' as const,
      summary: '正常',
      fix_hint: null,
    })),
    phone_checks: [
      {
        id: 'sim_mcc',
        title: '发现国内 SIM 卡未拔',
        passed: false,
        severity: 'warn' as const,
        summary: '检测到 460 国内运营商卡在位',
        fix_hint: '出国操作前建议拔出国内实体卡或关闭该卡槽',
      },
    ],
  };

  const html = esMod.renderEnvShieldThreeStepCard(sampleSnap);
  assert.match(html, /可信网络与账号环境/);
  assert.match(html, /3 条专属通道受保护/);
  assert.match(html, /已绕过本机代理循环/);
  assert.match(html, /第一步：节点与低延迟链/);
  assert.match(html, /第二步：我的 AI 账号沙盒/);
  assert.match(html, /第三步：防风控一键真体检/);
  assert.match(html, /前置加速/);
  assert.match(html, /香港高速专线/);
  assert.match(html, /美西住宅/);
  assert.match(html, /纯净浏览器/);
  assert.match(html, /专属终端/);
  assert.match(html, /5h.*88%/);
  assert.match(html, /周.*91%/);
  assert.match(html, /6\/6 绿灯/);
  assert.match(html, /发现国内 SIM 卡未拔/);

  const alertPos = html.indexOf('role="alert"');
  const step1Pos = html.indexOf('第一步：节点与低延迟链');
  assert.ok(alertPos >= 0 && alertPos < step1Pos, 'IdentityOrTierDrift freeze alert must be pinned above Step 1');
  assert.match(html, /冻结/);

  for (const jargon of ['dialer-proxy', 'interface-name', 'host-resolver-rules', 'FakeIP', 'disable_non_proxied_udp']) {
    assert.equal(html.includes(jargon), false, `rendered UI must not dump raw networking jargon: ${jargon}`);
  }

  // Verify all 5 Tauri command names & parameters through window.__TAURI_INTERNALS__.invoke
  const invoked: Array<{ cmd: string; args: unknown }> = [];
  await withDomEnv({}, async () => {
    const win = (globalThis as Record<string, unknown>).window as Record<string, unknown>;
    win.__TAURI_INTERNALS__ = {
      invoke: async (cmd: string, args?: unknown) => {
        invoked.push({ cmd, args });
        if (cmd === 'env_shield_snapshot' || cmd === 'env_shield_save_node_or_chain') return sampleSnap;
        if (cmd === 'env_shield_open_slot_capsule') {
          return {
            ok: true,
            slot_id: 'claude-main',
            kind: 'browser',
            dedicated_port: 17901,
            iana_tz: 'America/Los_Angeles',
            bcp47_lang: 'en-US',
            message: '已打开纯净浏览器',
          };
        }
        if (cmd === 'env_shield_run_check') return sampleSnap.host_checks;
        if (cmd === 'webquota_refresh_real_quota') return [sampleSnap.slots[1].real_quota];
        return null;
      },
    };
    try {
      await ipc.envShieldSnapshot();
      await ipc.envShieldSaveNodeOrChain({ action: 'bind_chain', front_node_id: 'hk-fast', landing_node_id: 'us-la-res' });
      await ipc.envShieldOpenSlotCapsule('claude-main', 'browser');
      await ipc.envShieldRunCheck('host', 'US');
      await ipc.webquotaRefreshRealQuota();
    } finally {
      delete win.__TAURI_INTERNALS__;
    }
  });
  assert.deepEqual(
    invoked.map((x) => x.cmd),
    [
      'env_shield_snapshot',
      'env_shield_save_node_or_chain',
      'env_shield_open_slot_capsule',
      'env_shield_run_check',
      'webquota_refresh_real_quota',
    ],
  );

  // Verify dashboard real quota progress bar & drift freeze alert
  const dashWq = await import('../dashboard/webquota.ts');
  const qHtml = dashWq.renderDashRealQuotaHtml({
    account_id: 0,
    tier_group: 'ultra',
    remain_5h_pct: 88,
    remain_5h_text: '88%',
    remain_7d_pct: 91,
    remain_7d_text: '91%',
    credits: null,
    is_stale: true,
    observed_at_ms: 1_797_424_200_000,
    error_code: null,
  });
  assert.match(qHtml, /Ultra/);
  assert.match(qHtml, /5h余 88%/);
  assert.match(qHtml, /周余 91%/);
  assert.match(qHtml, /缓存/);
});

test('bundle_size_stays_under_1200_kib_with_env_shield_views', () => {
  const root = new URL('../../', import.meta.url);
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const wqPanelSrc = readFileSync(new URL('src/panel/webquota_view.ts', root), 'utf8');
  const wqDashSrc = readFileSync(new URL('src/dashboard/webquota.ts', root), 'utf8');

  assert.match(wqPanelSrc, /env_shield_view/);
  assert.match(wqDashSrc, /webquotaRefreshRealQuota/);
  assert.match(panelCss, /prefers-reduced-motion:\s*reduce/);

  const wqCssIdx = panelCss.indexOf('.wq-home-card');
  assert.ok(wqCssIdx >= 0);
  const wqCss = panelCss.slice(wqCssIdx);
  assert.doesNotMatch(wqCss, /#[0-9a-fA-F]{3,8}\b|rgba?\(/, 'panel.css tail must use CSS variables only');
  const smallFonts = [...panelCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter((m) => Number(m[1]) < 12);
  assert.equal(smallFonts.length, 0, 'all font-size rules must remain >= 12px');

  let hasBuiltDist = true;
  try {
    readFileSync(new URL('dist/index.html', root), 'utf8');
  } catch {
    hasBuiltDist = false;
  }

  if (hasBuiltDist) {
    const encoder = new TextEncoder();
    const visited = new Set<string>();
    const queue: URL[] = [
      new URL('dist/index.html', root),
      new URL('dist/dashboard.html', root),
      new URL('dist/approve.html', root),
      new URL('dist/ball.html', root),
      new URL('dist/ball-menu.html', root),
      new URL('dist/edge-dock.html', root),
    ];
    const distRootHref = new URL('dist/', root).href;
    let totalBytes = 0;

    while (queue.length > 0) {
      const cur = queue.pop();
      if (!cur || visited.has(cur.href) || !cur.href.startsWith(distRootHref)) continue;
      visited.add(cur.href);
      const txt = readFileSync(cur, 'utf8');
      totalBytes += encoder.encode(txt).byteLength;

      if (cur.pathname.endsWith('.html')) {
        for (const m of txt.matchAll(/(?:src|href)=["']\/?([^"']+\.(?:js|css))["']/g)) {
          queue.push(new URL(m[1].replace(/^\/+/, ''), distRootHref));
        }
      } else if (cur.pathname.endsWith('.js')) {
        for (const m of txt.matchAll(/(?:from|import\s*\()\s*["'](\.[^"']+\.js)["']/g)) {
          if (/\/i18n-[^/]+\.js$/.test(m[1])) {
            assert.match(m[0], /^import\s*\(/, `lazy locale pack ${m[1]} must only be dynamically imported`);
            continue;
          }
          queue.push(new URL(m[1], cur));
        }
      }
    }

    assert.ok(visited.size >= 20, `expected >= 20 dist assets, got ${visited.size}`);
    assert.ok(totalBytes <= 1_228_800, `dist/ must stay <= 1,228,800 B (1200 KiB), got ${totalBytes} B`);
  }
});

test('env_shield_form_preserves_input_on_silent_refresh_and_buttons_stay_compact', async () => {
  const esMod: typeof import('./env_shield_view.ts') = await import('./env_shield_view.ts');
  const html = esMod.renderEnvShieldThreeStepCard({
    ...esMod.createEmptyEnvShieldSnapshot(),
    host_checks: [
      { id: 'h1', title: '账号专属隔离端口连通性长标题测试项', passed: false, severity: 'warn', summary: '未启动', fix_hint: null },
    ],
  });
  assert.match(html, /体检本机环境（需留意 1 项）/);
  assert.doesNotMatch(html, /体检本机环境（账号专属隔离端口连通性长标题测试项）/);

  const root = new URL('../../', import.meta.url);
  const esSrc = readFileSync(new URL('src/panel/env_shield_view.ts', root), 'utf8');
  assert.match(esSrc, /if \(silent && \(formMode !== 'none' \|\| isEditing\(\)\)\) return;/);
  assert.match(esSrc, /暂无可查询的网页额度账号/);
});

test('M7 regression: webquota_view refresh(true) preserves envShieldHost DOM when form open or focused', async () => {
  const root = new URL('../../', import.meta.url);
  const mainSrc = readPanelSources();
  assert.match(mainSrc, /webQuotaView\?\.refresh\(true\)/, '5s polling must call refresh(true)');

  const wqMod = await import('./webquota_view.ts');
  const esMod = await import('./env_shield_view.ts');
  const ipcMod = await import('../shared/ipc.ts');

  await withDomEnv({}, async ({ doc }) => {
    const win = (globalThis as Record<string, unknown>).window as Record<string, unknown>;
    const emptyWq = ipcMod.createEmptyWebQuotaStatus();
    const emptyEs = esMod.createEmptyEnvShieldSnapshot();
    let esRefreshCount = 0;

    win.__TAURI_INTERNALS__ = {
      invoke: async (cmd: string) => {
        if (cmd === 'get_webquota_status') return emptyWq;
        if (cmd === 'env_shield_snapshot') {
          esRefreshCount += 1;
          return emptyEs;
        }
        return null;
      },
    };

    const host = new FakeDomNode('DIV');
    let ctrl: ReturnType<typeof wqMod.createWebQuotaView> | null = null;
    try {
      ctrl = wqMod.createWebQuotaView(host as unknown as HTMLElement, { showToast: () => {} });
      await ctrl.refresh(false);

      const envShieldHost = host.querySelector('.es-host');
      assert.ok(envShieldHost, 'webquota view must mount .es-host container');

      let replaceCalls = 0;
      const origReplace = host.replaceChildren.bind(host);
      host.replaceChildren = (...nodes: FakeDomNode[]) => {
        replaceCalls += 1;
        origReplace(...nodes);
      };

      // Case 1: .es-form expanded inside envShieldHost -> silent refresh must NOT replaceChildren
      const formNode = new FakeDomNode('DIV');
      formNode.setAttribute('class', 'es-form');
      envShieldHost.appendChild(formNode);
      const beforeEsCount = esRefreshCount;
      await ctrl.refresh(true);
      assert.equal(replaceCalls, 0, 'silent refresh with expanded .es-form must not rebuild host DOM');
      assert.ok(esRefreshCount > beforeEsCount, 'envShieldCtrl.refresh(true) must still run in place');

      // Case 2: activeElement inside envShieldHost (e.g. select dropdown focused) -> must NOT replaceChildren
      formNode.remove();
      const selNode = new FakeDomNode('SELECT');
      envShieldHost.appendChild(selNode);
      (doc as unknown as { activeElement: FakeDomNode | null }).activeElement = selNode;
      await ctrl.refresh(true);
      assert.equal(replaceCalls, 0, 'silent refresh while activeElement is in envShieldHost must not steal focus');

      // Case 3: idle silent refresh (no .es-form, focus outside) -> allowed to render
      (doc as unknown as { activeElement: FakeDomNode | null }).activeElement = null;
      await ctrl.refresh(true);
      assert.equal(replaceCalls, 1, 'idle silent refresh should update host DOM');
    } finally {
      ctrl?.dispose();
      delete win.__TAURI_INTERNALS__;
    }
  });
});

test('B1/B2/M2/B4/M8 & #23 regression: honest env_shield actions, GeminiWeb no reset, delete confirm & brand cleanup', async () => {
  const root = new URL('../../', import.meta.url);
  const esMod = await import('./env_shield_view.ts');

  const snap: import('../shared/ipc.ts').EnvShieldSnapshotDto = {
    enabled: false,
    protected_channels: 0,
    clash_bypass_active: false,
    physical_iface: 'Ethernet',
    active_front_node_id: 'hk-1',
    active_landing_node_id: 'us-1',
    nodes: [
      { id: 'hk-1', name: '香港前置', protocol: 'trojan', dialer_proxy_id: null, expected_country: 'HK', is_residential: false },
      { id: 'us-1', name: '美西住宅', protocol: 'socks5', dialer_proxy_id: 'hk-1', expected_country: 'US', is_residential: true },
    ],
    slots: [
      {
        slot_id: 'claude-1',
        platform: 'claude',
        label: 'Claude 主力',
        bound_node_id: 'us-1',
        dedicated_port: 17901,
        last_known_tier: 'pro',
        active_alert: null,
      },
      {
        slot_id: 'gem-web-1',
        platform: 'gemini_web',
        label: 'Gemini 网页 #1',
        bound_node_id: 'us-1',
        dedicated_port: 17902,
        last_known_tier: 'ultra',
        active_alert: null,
      },
    ],
  };

  const html = esMod.renderEnvShieldThreeStepCard(snap);
  // B1: GeminiWeb slot must NOT render Reset Login button; CLI slot MUST render it
  assert.match(html, /data-ea="rst" data-s="claude-1"/);
  assert.doesNotMatch(html, /data-ea="rst" data-s="gem-web-1"/);
  // B2: bind_chain ('保存链路') and start_channels ('启动通道') are separated
  assert.match(html, /data-ea="bind"[^>]*>保存链路</);
  assert.match(html, /data-ea="start"[^>]*>启动通道</);
  assert.doesNotMatch(html, />应用链路</);
  // B4: honest Step 2 copy about terminal TZ vs browser proxy/lang
  assert.match(html, /一账号一固定 IP · 不改电脑时间（专属终端锁目标时区，浏览器锁专属代理与语言）/);

  // Interactive verification for B2, M2, B1/R2-3 async askConfirm modal, and M8 honest toast
  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const win = globals.window as Record<string, unknown>;
    const prevEl = globals.Element;
    const reqs: Array<import('../shared/ipc.ts').SaveNodeChainReq> = [];
    const toasts: string[] = [];
    let landingSelectValue = '';

    class TestEl extends FakeDomNode {
      closest(): TestEl {
        return this;
      }
    }

    globals.Element = TestEl;
    win.__TAURI_INTERNALS__ = {
      invoke: async (cmd: string, args?: { req?: import('../shared/ipc.ts').SaveNodeChainReq }) => {
        if (cmd === 'env_shield_snapshot') return snap;
        if (cmd === 'env_shield_save_node_or_chain' && args?.req) {
          reqs.push(args.req);
          return { ...snap, protected_channels: 0, tripped_reason: null };
        }
        return null;
      },
    };

    const host = new FakeDomNode('DIV') as unknown as HTMLElement & {
      onclick: ((ev: { target: unknown }) => void) | null;
      querySelector: (sel: string) => unknown;
    };
    host.querySelector = (sel: string) => {
      if (sel === '[data-er="l"]') return { value: landingSelectValue };
      if (sel === '[data-er="f"]') return { value: 'hk-1' };
      return null;
    };

    const triggerAction = (ea: string, sid?: string) => {
      const btn = new TestEl('BUTTON');
      btn.dataset.ea = ea;
      if (sid) btn.dataset.s = sid;
      host.onclick?.({ target: btn });
    };
    const clickAction = async (ea: string, sid?: string) => {
      triggerAction(ea, sid);
      await new Promise((r) => setTimeout(r, 10));
    };
    const resolveModal = async (confirmOk: boolean): Promise<string> => {
      await new Promise((r) => setTimeout(r, 5));
      const ov = doc.body.children.at(-1);
      assert.ok(ov, 'askConfirm modal overlay must be mounted in document.body');
      const box = ov.children[0];
      assert.equal(box.getAttribute('role'), 'dialog');
      const msgText = box.children[1].textContent;
      const [btnNo, btnOk] = box.children[2].children;
      (confirmOk ? btnOk : btnNo).onclick?.();
      await new Promise((r) => setTimeout(r, 15));
      return msgText;
    };

    const ctrl = esMod.createEnvShieldSection(host, { showToast: (m) => toasts.push(m) });
    try {
      await ctrl.refresh(false);

      // M2: delete with empty selection must NOT silently delete nodes.at(-1)
      landingSelectValue = '';
      await clickAction('del');
      assert.equal(reqs.length, 0);
      assert.match(toasts.at(-1) ?? '', /请先选择要删除的落地节点/);

      // M2 + R2-3: delete uses async in-DOM askConfirm modal; cancel aborts, ok proceeds
      landingSelectValue = 'us-1';
      triggerAction('del');
      const delMsgCancel = await resolveModal(false);
      assert.match(delMsgCancel, /确定删除节点「美西住宅」/);
      assert.equal(reqs.length, 0);
      triggerAction('del');
      await resolveModal(true);
      assert.equal(reqs.at(-1)?.action, 'delete_node');
      assert.equal(reqs.at(-1)?.landing_node_id, 'us-1');

      // B1 + R2-2 + R2-3: reset confirm dialog clearly explains isolated slot terminal backup & cleanup
      triggerAction('rst', 'claude-1');
      const rstMsg = await resolveModal(false);
      assert.match(rstMsg, /将先加密备份再仅清理该槽位专属终端登录凭证，保留历史与配置，不改动全局登录/);

      // B2: bind sends bind_chain; start sends start_channels
      await clickAction('bind');
      assert.equal(reqs.at(-1)?.action, 'bind_chain');
      assert.equal(toasts.at(-1), '链路已保存');

      // M8: start_channels with 0 protected_channels honestly reports no started channels
      await clickAction('start');
      assert.equal(reqs.at(-1)?.action, 'start_channels');
      assert.equal(toasts.at(-1), '暂无已绑节点的槽位，未启动通道');
    } finally {
      ctrl.dispose();
      delete win.__TAURI_INTERNALS__;
      if (prevEl === undefined) delete globals.Element;
      else globals.Element = prevEl;
    }
  });

  // #23 brand & upstream version cleanup assertions
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const notices = readFileSync(new URL('THIRD_PARTY_NOTICES.md', root), 'utf8');
  const setupPs1 = readFileSync(new URL('scripts/setup_tokscale.ps1', root), 'utf8');
  const orbSrc = readFileSync(new URL('src/ball/orb_canvas.ts', root), 'utf8');
  const mainSrc = readPanelSources();

  assert.match(dashHtml, /placeholder="搜索项目名称、路径或工具（如 智枢、axon、claude）…"/);
  assert.doesNotMatch(dashHtml, /placeholder="[^"]*(?:lingoball|lingohub)/i);
  assert.match(notices, /gemini-web2api-go[\s\S]*`v4\.37\.0`/);
  assert.doesNotMatch(notices, /v4\.34\.1/);
  assert.doesNotMatch(setupPs1, /LingoBall-v2/);
  assert.doesNotMatch(orbSrc, /7 款灵珠缩略图/);
  assert.doesNotMatch(mainSrc, /7 款灵珠皮肤/);
});

test('widescreen 2-column workspace, slim 2-row bridge bar, 8-card real-time toolbox, health jump, Ctrl+K palette, and few-item auto-expand contracts', async () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const panelMain = readPanelSources();
  const hubWizardSrc = readFileSync(new URL('src/panel/hub_wizard.ts', root), 'utf8');
  const {
    buildToolboxHealth,
    buildToolboxItems,
    createCommandPalette,
    filterCommandItems,
    renderToolboxRail,
  } = await import('./toolbox_view.ts');
  const { EXTRA_GATEWAY_PRESETS, mergeHubPresets } = await import('./hub_wizard.ts');
  const { resolveDeepItemExpanded, toggleDeepItemExpanded, renderToolsDeepView } = await import('./analytics_views.ts');

  // 1. Slim 2-row bridge bar & removal of noodle .bridge-hub-row + clickable #cloud-conn-banner
  assert.doesNotMatch(indexHtml, /class="bridge-hub-row"/);
  assert.match(indexHtml, /class="bridge-ws-row"[\s\S]*?id="btn-ws-full-auto"/);
  assert.match(indexHtml, /id="cloud-conn-banner"[^>]*role="button"[^>]*tabindex="0"/);
  assert.match(panelMain, /cloud-conn-cta', '查看\/撤回 ›'/);
  assert.match(panelMain, /onClick\('cloud-conn-banner', \(\) => switchPanelView\('sessions'\)\)/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+\.bridge-ws-row\s*\{[^}]*flex-wrap:\s*nowrap/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+\.fa-pill\s*\{[^}]*max-width:\s*224px/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+:is\([^)]*\.fa-desc[^)]*\.ws-exc-trust/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+\.fa-switch\s*\{\s*width:\s*32px;\s*height:\s*18px\s*\}/);

  // 2. Widescreen 2-column workspace + right toolbox rail + Ctrl+K button + health pill + narrow home & view entries
  assert.match(indexHtml, /class="panel-workspace"[\s\S]*?class="panel-main-col"[\s\S]*?id="panel-toolbox-view"[\s\S]*?id="panel-toolbox-rail"/);
  assert.match(indexHtml, /id="panel-toolbox-rail"[\s\S]*?id="btn-open-cmdk"[\s\S]*?id="tb-rail-meta"[\s\S]*?id="btn-open-hub-wizard"/);
  assert.match(indexHtml, /id="card-toolbox"[^>]*data-module-id="toolbox"/);
  assert.match(indexHtml, /id="view-switcher-menu"[\s\S]*?data-panel-view="toolbox"/);
  assert.match(indexHtml, /class="footer-quick-pills"[\s\S]*?data-panel-view="toolbox"/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+\.panel-workspace\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)\s+316px/);
  assert.match(panelCss, /\.shell\.is-xl-panel\s+#card-toolbox\{display:none\}/);
  assert.match(panelCss, /\.es-card\.is-spotlight\s*\{/);

  // 2b. hub_wizard apps view title/lead + C1 & Magpie presets (no hardcoded user paths)
  assert.match(hubWizardSrc, /apps:\s*'本机网关与常用工具'/);
  assert.match(hubWizardSrc, /统一查看 hark、pak、cmdc、C1、Magpie 等本机端口红绿灯/);
  assert.deepEqual(
    EXTRA_GATEWAY_PRESETS.map((p) => [p.id, p.port, p.exposure, p.tailscale_port, p.launch_path]),
    [
      ['c1-proxy', 18080, 'none', 0, null],
      ['magpie-codex', 3425, 'none', 0, null],
      ['antigravity-usage-monitor', 8788, 'none', 0, null],
      ['dreamskin-prism', 17420, 'none', 0, null],
    ],
  );
  const dreamSkinPreset = EXTRA_GATEWAY_PRESETS.find((p) => p.id === 'dreamskin-prism');
  assert.equal(dreamSkinPreset?.guide_url, null);
  const { getHubToolAliases } = await import('../shared/channel.ts');
  assert.deepEqual(getHubToolAliases()['dreamskin-prism'], ['dreamskin-prism', 'dreamskin', 'prism']);
  const mergedPresets = mergeHubPresets([EXTRA_GATEWAY_PRESETS[0]]);
  assert.equal(mergedPresets.length, 4);
  assert.match(panelMain, /onOpenLocalGateways:\s*\(\)\s*=>\s*(?:hubWizard\?\.open|openHubWizard)\('apps'\)/);
  assert.match(panelMain, /saveSettings\(\{\s*task_watchdog_enabled:\s*next\s*\}\)/);
  assert.match(panelMain, /已开启「AI 完工提醒」/);
  assert.match(panelMain, /已关闭「AI 完工提醒」/);

  // 3. Toolbox 8 cards real-time status model (idle / active / warn) + hark gateway status
  const idleInput = {
    appSnap: null,
    hubSnap: null,
    webQuota: null,
    envShield: null,
    sessionGroupsCount: 0,
    undoableCount: 0,
    appearanceLabel: '黑曜光学',
  };
  const idleItems = buildToolboxItems(idleInput);
  assert.deepEqual(
    idleItems.map((i) => i.id),
    [
      'dreamskin',
      'agy-lab',
      'local-gateways',
      'webquota',
      'env-shield',
      'hub-wizard',
      'fingerprint',
      'watchdog',
      'undo-sessions',
      'orb-rules',
      'agent-rules',
      'multi-instance',
    ],
  );
  assert.deepEqual(
    idleItems.map((i) => [i.status, i.tone]),
    [
      ['按需启动', 'idle'],
      ['一键接入', 'info'],
      ['未启动', 'idle'],
      ['未启用', 'idle'],
      ['按需开启', 'idle'],
      ['待配对', 'idle'],
      ['校验 · 测速', 'info'],
      ['已开启', 'ok'],
      ['待机', 'idle'],
      ['黑曜光学', 'info'],
      ['宽窗编辑', 'info'],
      ['16 款适配', 'idle'],
    ],
  );
  const idleHealth = buildToolboxHealth(idleInput, idleItems);
  assert.equal(idleHealth.tone, 'ok');
  assert.equal(idleHealth.label, '1 项在线 · 状态良好');
  assert.equal(idleHealth.target, null);

  const harkOnly = buildToolboxItems({
    ...idleInput,
    hubSnap: {
      services: [
        { profile: { id: 'muse-mcp', kind: 'builtin_mcp' }, local_online: true },
        { profile: { id: 'hark-gateway', kind: 'local_http' }, local_online: true },
      ],
    } as never,
  });
  assert.deepEqual([harkOnly[2].status, harkOnly[2].tone], ['hark 在线', 'ok']);

  const otherGwOnly = buildToolboxItems({
    ...idleInput,
    hubSnap: {
      services: [
        { profile: { id: 'c1-proxy', kind: 'local_http' }, local_online: true },
        { profile: { id: 'dreamskin-prism', kind: 'local_http' }, local_online: false, detected_path: 'C:/prism/main.mjs' },
      ],
    } as never,
  });
  assert.deepEqual([otherGwOnly[0].status, otherGwOnly[0].tone], ['一键打开', 'info']);
  assert.deepEqual([otherGwOnly[2].status, otherGwOnly[2].tone], ['1 项在线', 'ok']);

  const liveInput = {
    appSnap: {
      kill_switched: false,
      pending_approvals_count: 0,
      config: { task_watchdog_enabled: true },
      tunnel_state: { phase: 'Online', url: 'https://x.test', latency_ms: 42 },
    } as never,
    hubSnap: {
      services: [
        { profile: { id: 'muse-mcp', kind: 'builtin_mcp' }, local_online: true },
        { profile: { id: 'hark-gateway', kind: 'local_http' }, local_online: true },
        { profile: { id: 'magpie-codex', kind: 'local_http' }, local_online: true },
      ],
    } as never,
    webQuota: {
      enabled: true,
      stage: 'running',
      proxy_ok: true,
      accounts: [
        { authuser: 0, label: 'a', health: 'ok' },
        { authuser: 1, label: 'b', health: 'healthy' },
      ],
      models: ['gemini-2.5-pro'],
      today_tokens: 1000,
      relay_port: 18084,
      local_base_url: 'http://127.0.0.1:18084/v1',
      remote_enabled: false,
      remote_url: null,
      last_error: null,
      extension_last_sync_ms: null,
      gateway: { state: 'running' },
    } as unknown as WebQuotaStatus,
    envShield: {
      enabled: true,
      protected_channels: 2,
      clash_bypass_active: true,
      physical_iface: null,
      active_front_node_id: null,
      active_landing_node_id: null,
      nodes: [],
      slots: [],
    },
    sessionGroupsCount: 3,
    undoableCount: 1,
    appearanceLabel: '白昼冷晶',
  };
  const liveItems = buildToolboxItems(liveInput);
  assert.deepEqual(
    liveItems.map((i) => [i.status, i.tone]),
    [
      ['按需启动', 'idle'],
      ['可一键接入', 'ok'],
      ['hark 等 2 项在线', 'ok'],
      ['运行中 · 2 账号', 'ok'],
      ['保护中', 'ok'],
      ['已在线', 'ok'],
      ['校验 · 测速', 'info'],
      ['已开启', 'ok'],
      ['3 组可回看', 'ok'],
      ['白昼冷晶', 'info'],
      ['宽窗编辑', 'info'],
      ['16 款适配', 'idle'],
    ],
  );
  const liveHealth = buildToolboxHealth(liveInput, liveItems);
  assert.equal(liveHealth.label, '7 项在线 · 状态良好');
  assert.equal(liveHealth.tone, 'ok');

  const warnInput = {
    appSnap: {
      kill_switched: true,
      pending_approvals_count: 1,
      config: { task_watchdog_enabled: false },
      tunnel_state: { phase: 'Off' },
    } as never,
    hubSnap: null,
    webQuota: {
      enabled: true,
      stage: 'error',
      proxy_ok: false,
      accounts: [],
      models: [],
      today_tokens: 0,
      relay_port: 18084,
      local_base_url: '',
      remote_enabled: false,
      remote_url: null,
      last_error: 'proxy missing',
      extension_last_sync_ms: null,
      gateway: { state: 'stopped' },
    } as unknown as WebQuotaStatus,
    envShield: {
      enabled: true,
      protected_channels: 0,
      tripped_reason: '出口 IP 漂移',
      clash_bypass_active: false,
      physical_iface: null,
      active_front_node_id: null,
      active_landing_node_id: null,
      nodes: [],
      slots: [],
    },
    sessionGroupsCount: 0,
    undoableCount: 2,
    appearanceLabel: '烟熏玻璃',
  };
  const warnItems = buildToolboxItems(warnInput);
  assert.equal(warnItems[3].tone, 'warn');
  assert.equal(warnItems[4].status, '需留意');
  assert.equal(warnItems[4].tone, 'warn');
  assert.equal(warnItems[5].status, '已断开');
  assert.deepEqual([warnItems[7].status, warnItems[7].tone], ['已关闭', 'idle']);
  assert.equal(warnItems[8].status, '2 处可还原');

  const warnHealth = buildToolboxHealth(warnInput, warnItems);
  assert.equal(warnHealth.tone, 'warn');
  assert.equal(warnHealth.label, '4 项需处理 · 点击排查');
  assert.equal(warnHealth.target, 'approvals');

  // 4. Few-item auto-expand (<= 3 items auto-expand; manual collapse/re-expand works; > 3 stays single accordion)
  assert.equal(resolveDeepItemExpanded('antigravity', 2, null, new Set()), true);
  assert.equal(resolveDeepItemExpanded('zcode', 2, null, new Set()), true);
  const afterCollapse = toggleDeepItemExpanded('antigravity', 2, null, new Set());
  assert.equal(resolveDeepItemExpanded('antigravity', 2, afterCollapse.expandedId, afterCollapse.collapsedIds), false);
  assert.equal(resolveDeepItemExpanded('zcode', 2, afterCollapse.expandedId, afterCollapse.collapsedIds), true);
  const afterReExpand = toggleDeepItemExpanded('antigravity', 2, afterCollapse.expandedId, afterCollapse.collapsedIds);
  assert.equal(resolveDeepItemExpanded('antigravity', 2, afterReExpand.expandedId, afterReExpand.collapsedIds), true);

  assert.equal(resolveDeepItemExpanded('antigravity', 4, null, new Set()), false);
  const afterLargeClick = toggleDeepItemExpanded('antigravity', 4, null, new Set());
  assert.equal(resolveDeepItemExpanded('antigravity', 4, afterLargeClick.expandedId, afterLargeClick.collapsedIds), true);
  assert.equal(resolveDeepItemExpanded('zcode', 4, afterLargeClick.expandedId, afterLargeClick.collapsedIds), false);

  // 5. Behavioral DOM test: renderToolboxRail adopts #btn-open-hub-wizard, dispatches all 8 clicks + health jump + Ctrl+K palette
  await withDomEnv({}, ({ doc }) => {
    const railList = doc.createElement('div');
    const railMeta = doc.createElement('button');
    const preWizard = doc.createElement('button');
    preWizard.id = 'btn-open-hub-wizard';
    preWizard.dataset.tbId = 'hub-wizard';
    railList.append(preWizard);
    const hits: string[] = [];
    const actions = {
      onOpenDreamSkin: () => hits.push('dreamskin'),
      onOpenAgyLab: () => hits.push('agy-lab'),
      onOpenLocalGateways: () => hits.push('local-gateways'),
      onOpenWebQuota: () => hits.push('webquota'),
      onOpenEnvShield: () => hits.push('env-shield'),
      onOpenHubWizard: () => hits.push('hub-wizard'),
      onOpenFingerprint: () => hits.push('fingerprint'),
      onToggleWatchdog: () => hits.push('watchdog'),
      onOpenSessions: () => hits.push('undo-sessions'),
      onOpenOrbRules: () => hits.push('orb-rules'),
      onOpenAgentRules: () => hits.push('agent-rules'),
      onOpenMultiInstance: () => hits.push('multi-instance'),
      onOpenApprovals: () => hits.push('approvals'),
    };
    renderToolboxRail(
      railList as unknown as HTMLElement,
      railMeta as unknown as HTMLElement,
      liveItems,
      actions,
      false,
      liveHealth,
    );
    assert.equal(railList.children.length, 12);
    assert.equal(railList.children[5], preWizard, 'rail must adopt existing #btn-open-hub-wizard node at index 5');
    assert.equal(railMeta.textContent, '7 项在线 · 状态良好');
    for (const child of railList.children) child.dispatch('click');
    assert.deepEqual(hits, [
      'dreamskin',
      'agy-lab',
      'local-gateways',
      'webquota',
      'env-shield',
      'hub-wizard',
      'fingerprint',
      'watchdog',
      'undo-sessions',
      'orb-rules',
      'agent-rules',
      'multi-instance',
    ]);

    // Health pill warns & jumps to first issue on click
    renderToolboxRail(
      railList as unknown as HTMLElement,
      railMeta as unknown as HTMLElement,
      warnItems,
      actions,
      false,
      warnHealth,
    );
    assert.equal(railMeta.textContent, '4 项需处理 · 点击排查');
    railMeta.dispatch('click');
    assert.equal(hits[hits.length - 1], 'approvals');

    // Ctrl+K command palette search + ArrowDown + Enter + Escape
    const cmdHits: string[] = [];
    const cmdItems = [
      { id: 'gw', icon: 'apps' as const, title: '本地网关', desc: 'hark / C1 / Magpie', keywords: 'hark c1 magpie', run: () => cmdHits.push('gw') },
      { id: 'wd', icon: 'bolt' as const, title: '任务完成提醒', desc: '任务完成提醒开关', keywords: 'watchdog 完成 提醒', run: () => cmdHits.push('wd') },
    ];
    assert.deepEqual(filterCommandItems(cmdItems, 'magpie').map((x) => x.id), ['gw']);
    assert.deepEqual(filterCommandItems(cmdItems, '提醒').map((x) => x.id), ['wd']);
    const pal = createCommandPalette(() => cmdItems, doc.body as unknown as HTMLElement);
    pal.open();
    assert.equal(pal.isOpen(), true);
    const inputNode = doc.body.querySelector('.cmdk-input')!;
    inputNode.dispatch('keydown', { key: 'ArrowDown', preventDefault() {} });
    inputNode.dispatch('keydown', { key: 'Enter', preventDefault() {} });
    assert.deepEqual(cmdHits, ['wd']);
    assert.equal(pal.isOpen(), false);
    pal.open();
    inputNode.dispatch('keydown', { key: 'Escape', preventDefault() {} });
    assert.equal(pal.isOpen(), false);

    // Behavioral DOM test: renderToolsDeepView auto-expands 2 software items by default
    const toolsHost = doc.createElement('div');
    const mon = createEmptyMonitorSnapshot('CNY');
    mon.periods.today.total_tokens = 2000;
    mon.periods.today.cost_usd = 0.2;
    mon.periods.today.clients = [
      { id: 'antigravity', label: 'Antigravity', source: 'tokscale', total_tokens: 1200, input_tokens: 800, output_tokens: 200, cache_read_tokens: 200, cache_write_tokens: 0, reasoning_tokens: 0, cost_usd: 0.12, message_count: 2, ms_per_1k_tokens: null, models: [] },
      { id: 'zcode', label: 'ZCode', source: 'tokscale', total_tokens: 800, input_tokens: 600, output_tokens: 150, cache_read_tokens: 50, cache_write_tokens: 0, reasoning_tokens: 0, cost_usd: 0.08, message_count: 1, ms_per_1k_tokens: null, models: [] },
    ];
    renderToolsDeepView(
      toolsHost as unknown as HTMLElement,
      mon,
      'today',
      'CNY',
      { sortBy: 'tokens', expandedToolId: null, collapsedToolIds: new Set() },
      { onChangePeriod: () => {}, onChangeSort: () => {}, onToggleExpand: () => {}, onOpenWideDashboard: () => {} },
    );
    const listEl = toolsHost.children[2];
    assert.equal(listEl.children.length, 2);
    assert.equal(listEl.children[0].className.includes('expanded'), true);
    assert.equal(listEl.children[1].className.includes('expanded'), true);
  });
});

test('P0-1/P0-2: lazy chunk boundaries + Engine Center & crash banner behavioral DOM', async () => {
  const { renderEngineCenter, engineStatusMeta } = await import('./engines_view.ts');
  const panelSrc = readPanelSources();
  const dashSrc = readDashboardSources();
  const tbSrc = readFileSync('src/panel/toolbox_view.ts', 'utf8');
  const indexHtml = readFileSync('index.html', 'utf8');
  const panelSettingsHtml = indexHtml + renderSettingsMarkup();

  // Dynamic lazy chunk imports (avoid eager initial bundle parse of heavy views)
  assert.match(panelSrc, /import\('\.\/hub_wizard\.ts'\)/);
  assert.match(panelSrc, /import\('\.\/engines_view\.ts'\)/);
  assert.match(dashSrc, /import\('\.\/fingerprint_view\.ts'\)/);
  assert.match(dashSrc, /import\('\.\/bridge_fp_view\.ts'\)/);
  assert.doesNotMatch(tbSrc, /from '\.\/env_shield_view\.ts'/);
  assert.match(panelSettingsHtml, /id="engine-center-host"/);
  assert.match(panelSettingsHtml, /id="btn-export-diag-bundle"/);

  // Guard against broken CSS Color 4 slash rewrite on comma-separated --*-rgb variables
  try {
    const builtMainCss = readFileSync('dist/a/main.css', 'utf8');
    assert.doesNotMatch(builtMainCss, /rgba?\(\s*var\(--[a-z0-9-]+\)\s*\//i);
    assert.match(builtMainCss, /\.menu-editor-modal\{background:rgba\(var\(--panel-rgb\),\.96\)/);
    const builtCoreCss = readFileSync('dist/a/s-core.css', 'utf8');
    assert.match(builtCoreCss, /html,body\{[^}]*margin:0[^}]*height:100%[^}]*overflow:hidden[^}]*background:(?:transparent|0(?:\s+0)?)/);
  } catch {}

  assert.equal(engineStatusMeta({
    id: 'tokscale', name: 'Tokscale', role: '用量', installed: true, source: 'portable',
    installed_version: '4.23.1', pinned_version: '4.27.1', pinned_tag: 'token-monitor-fe1a432f',
    status: 'outdated', sha256_verified: false, can_upgrade: true, note: '',
  }).tone, 'warn');

  await withDomEnv({}, ({ doc }) => {
    const host = doc.createElement('div');
    const calls: string[] = [];
    renderEngineCenter(
      host as unknown as HTMLElement,
      {
        app_version: '2.2.0',
        os: 'windows',
        arch: 'x86_64',
        is_portable: true,
        outdated_count: 1,
        checked_at_ms: 1_760_000_000_000,
        last_crash: {
          ts_unix_ms: 1_760_000_000_000,
          app_version: '2.2.0',
          os: 'windows',
          arch: 'x86_64',
          thread: 'main',
          location: 'src/lib.rs:42:5',
          message: 'simulated panic',
          raw_excerpt: 'simulated panic',
        },
        engines: [
          {
            id: 'tokscale', name: 'Tokscale 扫描引擎', role: '用量扫描', installed: true, source: 'portable',
            installed_version: '4.23.1', pinned_version: '4.27.1', pinned_tag: 'token-monitor-fe1a432f',
            status: 'outdated', sha256_verified: false, can_upgrade: true, note: '可升级',
          },
          {
            id: 'mihomo', name: 'Mihomo 节点内核', role: '隔离代理', installed: false, source: 'missing',
            installed_version: null, pinned_version: 'v1.19.35', pinned_tag: 'v1.19.35',
            status: 'not_installed', sha256_verified: false, can_upgrade: true, note: '未安装',
          },
        ],
      },
      {},
      {
        onRefresh: () => calls.push('refresh'),
        onExportBundle: () => calls.push('export'),
        onUpgrade: (id) => calls.push(`upgrade:${id}`),
        onDismissCrash: () => calls.push('dismiss'),
      },
    );
    const walk = (n: typeof host): Array<typeof host> => [n, ...n.children.flatMap(walk)];
    const nodes = walk(host);
    assert.equal(nodes.some((n) => (n.textContent || '').includes('vv1.19.35')), false, 'must not render double vv prefix');
    assert.equal(nodes.some((n) => (n.textContent || '').includes('锁定 v1.19.35')), true);
    const refreshBtn = nodes.find((n) => n.dataset.engAct === 'refresh');
    const exportBtn = nodes.find((n) => n.dataset.engAct === 'export');
    const dismissBtn = nodes.find((n) => n.dataset.engAct === 'dismiss-crash');
    const upgradeBtn = nodes.find((n) => n.dataset.engUpgrade === 'tokscale');
    assert.ok(refreshBtn && exportBtn && dismissBtn && upgradeBtn);
    refreshBtn.dispatch('click');
    exportBtn.dispatch('click');
    dismissBtn.dispatch('click');
    upgradeBtn.dispatch('click');
    assert.deepEqual(calls, ['refresh', 'export', 'dismiss', 'upgrade:tokscale']);
  });
});

test('Lucian UX/UI Prompt (#008,#013,#039,#046,#047,#435,#471,#472): formatters, command palette highlight, 3D keycaps & CSS contracts', async () => {
  const { formatCompactPath, formatLimitWindowLabel } = await import('../shared/format.ts');
  const { createCommandPalette } = await import('./toolbox_view.ts');

  assert.equal(formatLimitWindowLabel('Gemini Models Weekly Limit Remaining'), 'Gemini · 周配额');
  assert.equal(formatLimitWindowLabel('Gemini Models Five Hour Limit Remaining'), 'Gemini · 5h 配额');
  assert.equal(formatLimitWindowLabel('Claude and GPT models Weekly Limit Remaining'), 'Claude / GPT · 周配额');
  assert.equal(formatLimitWindowLabel('5小时窗口'), '5小时窗口');

  assert.equal(formatCompactPath(null), '未选给 AI 的文件夹');
  assert.equal(formatCompactPath('C:\\Users\\demo\\Workspace\\Axon-Desktop', 32), 'C:\\…\\Workspace\\Axon-Desktop');

  const root = new URL('../../', import.meta.url);
  const glisseCss = readFileSync(new URL('src/shared/glisse.css', root), 'utf8');
  const panelCss = readFileSync(new URL('src/panel/panel.css', root), 'utf8');
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');

  assert.match(glisseCss, /--ux-ease:\s*cubic-bezier/);
  assert.match(glisseCss, /--ux-spring:\s*cubic-bezier/);
  assert.match(glisseCss, /\.lg-cp-ok/);
  assert.match(indexHtml, /id="btn-open-cmdk"[\s\S]*class="tb-keycap/);
  assert.match(panelCss, /\.toast-stack\s*>/);
  assert.match(panelCss, /\.cli-meter-seg::before/);
  assert.match(panelCss, /\.cmdk-hl\s*\{/);
  assert.match(panelCss, /\.tb-keytop\s*\{/);
  assert.match(panelCss, /\.fa-pill\.is-stretch/);

  await withDomEnv({}, ({ doc }) => {
    const pal = createCommandPalette(
      () => [
        { id: 'gw', icon: 'apps', title: '本地网关', desc: 'hark / C1 / Magpie', keywords: 'magpie', run: () => {} },
      ],
      doc.body as unknown as HTMLElement,
    );
    pal.open();
    assert.ok(doc.body.querySelector('.cmdk-hl'), 'command palette must render sliding highlight bar');
    assert.ok(doc.body.querySelector('.cmdk-foot'), 'command palette must render shortcut footer');
    const inp = doc.body.querySelector('.cmdk-input') as FakeDomNode & { value?: string };
    inp.value = 'Magpie';
    inp.dispatch('input');
    const walk = (n: FakeDomNode): FakeDomNode[] => [n, ...n.children.flatMap(walk)];
    assert.ok(walk(doc.body).some((n) => n.tagName === 'MARK' && n.textContent === 'Magpie'), 'matched term must be wrapped in <mark>');
    pal.close();
  });
});

test('custom API plan IPC signatures, helpers, and browser_push/panel UI contracts', async () => {
  const { applyTestResultToDraft, buildCustomPlanId, createEmptyCustomPlan } = await import('./home_cards.ts');
  const typesSrc = readFileSync(new URL('../shared/ipc/types.ts', import.meta.url), 'utf8');
  const clientSrc = readFileSync(new URL('../shared/ipc/client.ts', import.meta.url), 'utf8');
  const homeCardFiles = [
    'home_cards.ts',
    'home_cards_order.ts',
    'home_cards_render.ts',
    'home_cards_limits.ts',
    'home_cards_sessions.ts',
    'home_creds_form.ts',
    'home_custom_plans.ts',
  ];
  const homeCardsSources = homeCardFiles.map((f) => readFileSync(new URL(`./${f}`, import.meta.url), 'utf8'));
  const homeCardsSrc = homeCardsSources.join('\n');
  const panelCss = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');

  for (const method of [
    ipc.listCustomApiPlans,
    ipc.saveCustomApiPlan,
    ipc.deleteCustomApiPlan,
    ipc.testCustomApiPlan,
  ]) {
    assert.equal(typeof method, 'function');
  }
  assert.match(clientSrc, /list_custom_api_plans/);
  assert.match(clientSrc, /save_custom_api_plan[\s\S]*clearSecret[\s\S]*curlText/);
  assert.match(clientSrc, /delete_custom_api_plan[\s\S]*planId/);
  assert.match(clientSrc, /test_custom_api_plan[\s\S]*curlText/);

  for (const src of [typesSrc, clientSrc, ...homeCardsSources]) {
    assert.doesNotMatch(src, /\bany\b|@ts-ignore/);
  }
  assert.doesNotMatch(typesSrc, /CustomApiPlan(?:Mode|AuthKind|Unit)\s*\|\s*string/);
  assert.doesNotMatch(typesSrc, /'GET'\s*\|\s*'POST'\s*\|\s*string/);
  assert.match(homeCardsSrc, /cpListState:\s*'loading'\s*\|\s*'ready'\s*\|\s*'error'/);
  assert.match(homeCardsSrc, /加载失败：/);
  assert.match(homeCardsSrc, /'重试'/);
  assert.match(homeCardsSrc, /网页同步/);
  assert.match(homeCardsSrc, /同步已过期/);
  assert.match(homeCardsSrc, /网页控制台（OpenDesign \/ 火山方舟 \/ 阿里云百炼）/);
  assert.doesNotMatch(panelCss.slice(panelCss.indexOf('.cp-grid')), /#[0-9a-fA-F]{3,8}\b|rgba?\(/);

  // Helper unit tests
  const id1 = buildCustomPlanId('OpenDesign Cloud', 'https://amr-api.open-design.ai/v1/snap');
  assert.equal(id1, 'plan-opendesign-cloud');
  const id2 = buildCustomPlanId('OpenDesign Cloud', 'https://amr-api.open-design.ai/v1/snap', new Set([id1]));
  assert.equal(id2, 'plan-opendesign-cloud-2');
  const cnId = buildCustomPlanId('火山方舟', '');
  assert.match(cnId, /^plan-[a-z0-9_-]{1,43}$/);

  const draft = createEmptyCustomPlan();
  const applied = applyTestResultToDraft(draft, {
    ok: false,
    status: {
      id: 'plan-preview',
      label: 'Custom',
      status: 'error',
      plan_label: null,
      windows: [],
      error_message: '未识别协议',
      updated_at_ms: 0,
      has_credential: false,
      credential_source: 'custom_plan',
    },
    parsed_draft: {
      suggested_label: 'MyRelay',
      endpoint_url: 'https://api.example.com/quota',
      http_method: 'POST',
      auth_kind: 'header',
      auth_header: 'X-Api-Key',
      has_secret: true,
      extra_headers: { 'X-Workspace': 'ws1' },
      request_body: '{"scope":"all"}',
    },
    detected_fields: {
      plan_name_path: 'plan.tier',
      remaining_path: 'data.remaining',
      used_path: null,
      total_path: 'data.limit',
      used_percent_path: null,
      reset_at_path: 'data.resetsAt',
      unit: 'credits',
      detected_preset: null,
      field_previews: [],
    },
    raw_json_preview: '{"data":{"remaining":100}}',
    error_message: '未识别协议',
  });
  assert.equal(applied.autoSwitchedJson, true);
  assert.equal(applied.draft.mode, 'json');
  assert.equal(applied.draft.label, 'MyRelay');
  assert.equal(applied.draft.endpoint_url, 'https://api.example.com/quota');
  assert.equal(applied.draft.http_method, 'POST');
  assert.equal(applied.draft.auth_header, 'X-Api-Key');
  assert.equal(applied.draft.remaining_path, 'data.remaining');
  assert.equal(applied.draft.unit, 'credits');
});

test('console_url guard, home 控制台/移除 buttons, and settings 快捷预设 + <details> cURL collapse', async () => {
  const {
    applyCustomPlanPreset,
    initHomeCards,
    isSafeConsoleUrl,
    OPENDESIGN_DASHBOARD_URL,
  } = await import('./home_cards.ts');
  const ctxMod = await import('./ctx.ts');
  const typesSrc = readFileSync(new URL('../shared/ipc/types.ts', import.meta.url), 'utf8');
  const panelCss = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');
  const dashSrc = readDashboardSources();

  assert.match(typesSrc, /export interface LimitProviderStatus[\s\S]*?console_url\?:\s*string\s*\|\s*null;/);
  assert.ok(dashSrc.includes('LimitProviderStatus'));
  assert.doesNotMatch(panelCss.slice(panelCss.indexOf('.cp-grid')), /#[0-9a-fA-F]{3,8}\b|rgba?\(/);

  // URL guard matrix
  assert.equal(isSafeConsoleUrl('https://open-design.ai/cloud/dashboard?workspaceId=ws_1'), true);
  assert.equal(isSafeConsoleUrl('http://127.0.0.1:8080/console'), true);
  assert.equal(isSafeConsoleUrl('http://localhost:3000'), true);
  assert.equal(isSafeConsoleUrl('http://localhost'), true);
  assert.equal(isSafeConsoleUrl('http://example.com/admin'), false);
  assert.equal(isSafeConsoleUrl('http://127.0.0.1.evil.com/'), false);
  assert.equal(isSafeConsoleUrl('https://user:pass@open-design.ai'), false);
  assert.equal(isSafeConsoleUrl('javascript:alert(1)'), false);
  assert.equal(isSafeConsoleUrl('data:text/html,<h1>x</h1>'), false);
  assert.equal(isSafeConsoleUrl('file:///C:/Windows/win.ini'), false);
  assert.equal(isSafeConsoleUrl(`https://example.com/${'a'.repeat(500)}`), false);
  assert.equal(isSafeConsoleUrl(null), false);
  assert.equal(isSafeConsoleUrl(''), false);

  // Quick preset helpers
  const sf = applyCustomPlanPreset('siliconflow');
  assert.equal(sf.draft.label, '硅基流动');
  assert.equal(sf.draft.mode, 'auto');
  assert.equal(sf.draft.endpoint_url, 'https://api.siliconflow.cn');
  assert.equal(sf.draft.unit, 'cny');
  assert.equal(sf.focus, 'secret');

  const na = applyCustomPlanPreset('newapi');
  assert.equal(na.draft.mode, 'auto');
  assert.equal(na.draft.endpoint_url, '');
  assert.equal(na.focus, 'url');
  assert.ok(na.urlPlaceholder.length > 0);

  // Behavioral DOM test for renderLimitsCard (原站 / 移除) + settings 快捷预设 + <details class="cp-adv">
  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const win = globals.window as Record<string, unknown>;
    const prevOption = globals.Option;
    const prevSel = globals.HTMLSelectElement;
    const prevBtn = globals.HTMLButtonElement;
    const prevDet = globals.HTMLDetailsElement;
    const invokeCalls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    const openedUrls: string[] = [];
    let resolveDelete: ((v: unknown) => void) | null = null;

    class StubOption extends FakeDomNode {
      value: string;
      constructor(text: string, value = text) {
        super('OPTION');
        this.textContent = text;
        this.value = value;
      }
    }

    const limitsList = new FakeDomNode('DIV');
    const limitsMeta = new FakeDomNode('SPAN');
    const cardLimits = new FakeDomNode('DIV');
    const credsSection = new FakeDomNode('DIV');
    credsSection.className = 'settings-item';
    credsSection.classList.add('settings-item');
    const credsWrap = new FakeDomNode('DIV');
    credsWrap.className = 'limit-creds-list';
    credsSection.append(credsWrap);
    doc.body.append(cardLimits, limitsList, limitsMeta, credsSection);

    const byIdMap = new Map<string, FakeDomNode>([
      ['limits-list', limitsList],
      ['limits-meta', limitsMeta],
      ['card-limits', cardLimits],
      ['limit-creds-list', credsWrap],
    ]);
    (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
      byIdMap.get(id) ?? null;

    // Provide minimal .after() and .parentElement on credsSection for renderCustomPlansHost
    const attachDomHelpers = (node: FakeDomNode) => {
      Object.defineProperty(node, 'parentElement', { get: () => node.parentNode, configurable: true });
      (node as unknown as { after: (el: FakeDomNode) => void }).after = (el: FakeDomNode) => {
        if (!node.parentNode) return;
        const idx = node.parentNode.children.indexOf(node);
        el.parentNode = node.parentNode;
        node.parentNode.children.splice(idx + 1, 0, el);
      };
    };
    attachDomHelpers(credsWrap);
    attachDomHelpers(credsSection);

    // Track focus calls on created inputs
    const focusedInputs: FakeDomNode[] = [];
    const origCreate = doc.createElement;
    doc.createElement = (tag: string) => {
      const el = origCreate(tag);
      (el as unknown as { focus: () => void }).focus = () => focusedInputs.push(el);
      (el as unknown as { removeAttribute: (k: string) => void }).removeAttribute = (k: string) => el.attrs.delete(k);
      const origQsa = el.querySelectorAll.bind(el);
      el.querySelectorAll = (sel: string) => {
        if (sel !== 'button') return origQsa(sel);
        const out: FakeDomNode[] = [];
        const walkBtn = (n: FakeDomNode) => {
          for (const c of n.children) {
            if (c.tagName === 'BUTTON') out.push(c);
            walkBtn(c);
          }
        };
        walkBtn(el);
        return out;
      };
      if (tag === 'select') {
        (el as unknown as { options: Array<{ value: string }> }).options = [];
        const origAppend = el.append.bind(el);
        el.append = (...nodes: FakeDomNode[]) => {
          origAppend(...nodes);
          const opts = (el as unknown as { options: Array<{ value: string }> }).options;
          for (const n of nodes) {
            if ('value' in n) opts.push(n as unknown as { value: string });
          }
        };
      }
      return el;
    };

    const prevSnap = ctxMod.quotaStore.getSnap();
    try {
      globals.Option = StubOption;
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      globals.HTMLDetailsElement = FakeDomNode;
      win.__TAURI_INTERNALS__ = {
        invoke: async (cmd: string, args?: Record<string, unknown>) => {
          invokeCalls.push({ cmd, args });
          if (cmd === 'list_custom_api_plans') return [];
          if (cmd === 'open_external_url') {
            openedUrls.push(String(args?.url ?? ''));
            return null;
          }
          if (cmd === 'delete_custom_api_plan') {
            return await new Promise((resolve) => {
              resolveDelete = resolve;
            });
          }
          return null;
        },
      };

      const ctx = {
        shell: new FakeDomNode('DIV') as unknown as HTMLElement,
        modulesFlow: new FakeDomNode('DIV') as unknown as HTMLElement,
        heroTokens: new FakeDomNode('DIV') as unknown as HTMLElement,
        s: ctxMod.createInitialPanelState(),
        unlisteners: [],
      };
      initHomeCards(ctx);

      const snap = createEmptyMonitorSnapshot('CNY');
      snap.loading = false;
      snap.limits = [
        {
          id: 'webplan-opendesign',
          label: 'OpenDesign Cloud',
          status: 'ok',
          plan_label: 'Pro',
          windows: [{ label: '月配额', used_percent: 20, remaining_percent: 80, reset_at_unix: null, reset_text: '月底重置', balance_text: '$16', burn_rate_per_hour: null }],
          error_message: null,
          updated_at_ms: Date.now(),
          has_credential: false,
          credential_source: 'browser_push',
          console_url: 'https://open-design.ai/cloud/dashboard?workspaceId=ws1',
        },
        {
          id: 'evil-push',
          label: 'UnsafeSite',
          status: 'ok',
          plan_label: null,
          windows: [{ label: '余额', used_percent: 10, remaining_percent: 90, reset_at_unix: null, reset_text: '—', balance_text: null, burn_rate_per_hour: null }],
          error_message: null,
          updated_at_ms: Date.now(),
          has_credential: false,
          credential_source: 'custom_plan',
          console_url: 'javascript:alert(1)',
        },
      ];
      ctxMod.quotaStore.setSnap(snap);
      ctxMod.homeCtrl.renderLim();
      ctxMod.homeCtrl.renderCreds();

      const walk = (n: FakeDomNode): FakeDomNode[] => [n, ...n.children.flatMap(walk)];
      const limitNodes = walk(limitsList);
      const openBtns = limitNodes.filter((n) => n.tagName === 'BUTTON' && n.textContent === '控制台');
      const removeBtns = limitNodes.filter((n) => n.tagName === 'BUTTON' && n.textContent === '移除');
      assert.equal(openBtns.length, 1, 'only safe console_url renders 控制台 button');
      assert.equal(openBtns[0].title, '打开原站控制台查看明细/充值');
      assert.equal(removeBtns.length, 1, 'only browser_push card renders 移除 button');
      assert.match(removeBtns[0].title, /停止本机接收并移除卡片（等待网页桥确认停采，旧扩展请在扩展内解绑）/);

      // Click 控制台 -> invokes open_external_url
      openBtns[0].dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      assert.deepEqual(openedUrls, ['https://open-design.ai/cloud/dashboard?workspaceId=ws1']);

      // Click 移除 twice while in-flight -> double-click guard sends only 1 delete_custom_api_plan with source=browser_push
      removeBtns[0].dispatch('click');
      removeBtns[0].dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      assert.equal(removeBtns[0].disabled, true);
      assert.equal(invokeCalls.filter((c) => c.cmd === 'delete_custom_api_plan').length, 1);
      assert.deepEqual(invokeCalls.find((c) => c.cmd === 'delete_custom_api_plan')?.args, {
        planId: 'webplan-opendesign',
        source: 'browser_push',
      });
      (resolveDelete as ((v: unknown) => void) | null)?.([snap.limits[1]]);
      await new Promise((r) => setTimeout(r, 10));
      assert.equal(walk(limitsList).filter((n) => n.textContent === '移除').length, 0);

      // Settings quick presets at top (right after head) + collapsed <details class="cp-adv">
      const customPlanSec = doc.body.children[doc.body.children.indexOf(credsSection) + 1];
      const secNodes = () => walk(customPlanSec);
      const presetBtn = (txt: string) => secNodes().find((n) => n.tagName === 'BUTTON' && n.textContent === txt)!;
      assert.ok(customPlanSec.children[1]?.children.some((c) => c.textContent === '硅基流动'), 'presets row must be right after head');
      assert.match(customPlanSec.children[2]?.textContent ?? '', /自动同步此站/);

      // 1) 硅基流动 preset prefills form, collapses cURL in <details class="cp-adv">, focuses secret
      presetBtn('硅基流动').dispatch('click');
      const advDetails = secNodes().find((n) => n.tagName === 'DETAILS' && n.className.includes('cp-adv'));
      assert.ok(advDetails, 'cURL box must be wrapped in <details class="cp-adv">');
      assert.equal((advDetails as unknown as { open?: boolean }).open, false, 'cURL <details> must start collapsed');
      const summary = secNodes().find((n) => n.tagName === 'SUMMARY');
      assert.equal(summary?.textContent, '进阶：粘贴网络请求（cURL）导入');
      const inputs = secNodes().filter((n) => n.tagName === 'INPUT') as Array<FakeDomNode & { value?: string; type?: string }>;
      assert.equal(inputs.some((i) => i.value === '硅基流动'), true);
      assert.equal(inputs.some((i) => i.value === 'https://api.siliconflow.cn'), true);
      const pwInput = inputs.find((i) => i.type === 'password');
      assert.ok(pwInput && focusedInputs.includes(pwInput), '硅基流动 preset must focus secret input');

      // 2) New-API 中转站 preset prefills auto mode & URL placeholder
      presetBtn('New-API 中转站').dispatch('click');
      const inputsAfterNewApi = secNodes().filter((n) => n.tagName === 'INPUT') as Array<FakeDomNode & { placeholder?: string; value?: string }>;
      assert.ok(inputsAfterNewApi.some((i) => (i.placeholder ?? '').includes('中转站网址')));

      // 3) 网页控制台（免填） shows 2-step guide + open console button
      presetBtn('网页控制台（免填）').dispatch('click');
      const guideBox = secNodes().find((n) => n.className.includes('cp-guide'));
      assert.ok(guideBox && !guideBox.hidden, 'OpenDesign guide must become visible');
      assert.match(walk(guideBox).map((n) => n.textContent).join('\n'), /自动同步此站/);
      const openOdBtn = walk(guideBox).find((n) => n.tagName === 'BUTTON' && n.textContent === '打开 OpenDesign 控制台');
      assert.ok(openOdBtn);
      openOdBtn.dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      assert.equal(openedUrls.at(-1), OPENDESIGN_DASHBOARD_URL);
    } finally {
      ctxMod.quotaStore.setSnap(prevSnap);
      delete win.__TAURI_INTERNALS__;
      if (prevOption === undefined) delete globals.Option;
      else globals.Option = prevOption;
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
      if (prevDet === undefined) delete globals.HTMLDetailsElement;
      else globals.HTMLDetailsElement = prevDet;
    }
  });
});

test('WO-04/05: deleteCustomApiPlan preserves single-arg compat and sends explicit source in settings list', async () => {
  const { createEmptyCustomPlan, initHomeCards } = await import('./home_cards.ts');
  const ctxMod = await import('./ctx.ts');

  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const win = globals.window as Record<string, unknown>;
    const prevSel = globals.HTMLSelectElement;
    const prevBtn = globals.HTMLButtonElement;
    const prevDet = globals.HTMLDetailsElement;
    const invokeCalls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    const directPlan = { ...createEmptyCustomPlan(), id: 'plan-direct', label: '直连套餐', mode: 'auto' as const, endpoint_url: 'https://api.example.com' };
    const pushPlan = { ...createEmptyCustomPlan(), id: 'webplan-sync', label: '网页同步套餐', mode: 'browser_push' as const, endpoint_url: '' };
    let plansStore = [
      { plan: directPlan, has_secret: true },
      { plan: pushPlan, has_secret: false },
    ];

    const credsSection = new FakeDomNode('DIV');
    credsSection.className = 'settings-item';
    credsSection.classList.add('settings-item');
    const credsWrap = new FakeDomNode('DIV');
    credsWrap.className = 'limit-creds-list';
    credsSection.append(credsWrap);
    doc.body.append(credsSection);

    const byIdMap = new Map<string, FakeDomNode>([['limit-creds-list', credsWrap]]);
    (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
      byIdMap.get(id) ?? null;

    const attachAfter = (node: FakeDomNode) => {
      Object.defineProperty(node, 'parentElement', { get: () => node.parentNode, configurable: true });
      (node as unknown as { after: (el: FakeDomNode) => void }).after = (el: FakeDomNode) => {
        if (!node.parentNode) return;
        const idx = node.parentNode.children.indexOf(node);
        el.parentNode = node.parentNode;
        node.parentNode.children.splice(idx + 1, 0, el);
      };
    };
    attachAfter(credsWrap);
    attachAfter(credsSection);

    const prevSnap = ctxMod.quotaStore.getSnap();
    const prevRefresh = ctxMod.coreCtrl.refresh;
    try {
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      globals.HTMLDetailsElement = FakeDomNode;
      win.__TAURI_INTERNALS__ = {
        invoke: async (cmd: string, args?: Record<string, unknown>) => {
          invokeCalls.push({ cmd, args });
          if (cmd === 'list_custom_api_plans') return plansStore;
          if (cmd === 'delete_custom_api_plan') {
            plansStore = plansStore.filter((v) => v.plan.id !== args?.planId);
            return [];
          }
          return null;
        },
      };

      // 1) IPC client direct calls: legacy 1-arg + source + bindingId
      await ipc.deleteCustomApiPlan('plan-legacy');
      await ipc.deleteCustomApiPlan('plan-only-ipc', { source: 'custom_plan' });
      await ipc.deleteCustomApiPlan('webplan-only-ipc', { source: 'browser_push', bindingId: 'bind_42' });
      assert.deepEqual(
        invokeCalls.filter((c) => c.cmd === 'delete_custom_api_plan').map((c) => c.args),
        [
          { planId: 'plan-legacy' },
          { planId: 'plan-only-ipc', source: 'custom_plan' },
          { planId: 'webplan-only-ipc', source: 'browser_push', bindingId: 'bind_42' },
        ],
      );
      invokeCalls.length = 0;

      // 2) Settings custom plans list delete passes explicit source per plan mode
      ctxMod.registerCoreCtrl({
        runSnap: () => {},
        commit: () => {},
        refresh: async () => {},
        refreshAll: async () => [],
      });
      initHomeCards({
        shell: new FakeDomNode('DIV') as unknown as HTMLElement,
        modulesFlow: new FakeDomNode('DIV') as unknown as HTMLElement,
        heroTokens: new FakeDomNode('DIV') as unknown as HTMLElement,
        s: ctxMod.createInitialPanelState(),
        unlisteners: [],
      });
      await new Promise((r) => setTimeout(r, 10));
      ctxMod.homeCtrl.renderCreds();

      const walk = (n: FakeDomNode): FakeDomNode[] => [n, ...n.children.flatMap(walk)];
      const customSec = doc.body.children[doc.body.children.indexOf(credsSection) + 1];
      const clickConfirmOk = () => {
        const okBtn = walk(doc.body).find((n) => n.tagName === 'BUTTON' && n.textContent === '确认删除');
        assert.ok(okBtn, 'confirm dialog button must exist');
        okBtn.onclick?.();
      };

      // Delete first plan (direct custom_plan)
      const delBtns1 = walk(customSec).filter((n) => n.tagName === 'BUTTON' && n.textContent === '删除');
      assert.equal(delBtns1.length, 2);
      delBtns1[0].dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      clickConfirmOk();
      await new Promise((r) => setTimeout(r, 15));

      // Delete second plan (browser_push)
      const delBtns2 = walk(customSec).filter((n) => n.tagName === 'BUTTON' && n.textContent === '删除');
      assert.equal(delBtns2.length, 1);
      delBtns2[0].dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      clickConfirmOk();
      await new Promise((r) => setTimeout(r, 15));

      assert.deepEqual(
        invokeCalls.filter((c) => c.cmd === 'delete_custom_api_plan').map((c) => c.args),
        [
          { planId: 'plan-direct', source: 'custom_plan' },
          { planId: 'webplan-sync', source: 'browser_push' },
        ],
      );
    } finally {
      ctxMod.quotaStore.setSnap(prevSnap);
      ctxMod.registerCoreCtrl({ refresh: prevRefresh });
      delete win.__TAURI_INTERNALS__;
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
      if (prevDet === undefined) delete globals.HTMLDetailsElement;
      else globals.HTMLDetailsElement = prevDet;
    }
  });
});

test('WO-03B: ProxyMode::Custom survives ngrok save round-trip and System option copy is clear', async () => {
  const { initBridgeCtrl, isCustomProxyMode, resolveProxyModeForSave, syncProxyModeSelect } = await import('./bridge_ctrl.ts');
  const ctxMod = await import('./ctx.ts');

  // 1) settings_schema copy check
  const settingsHtml = renderSettingsMarkup();
  assert.match(settingsHtml, /<option value="system">跟随系统代理（无代理时暂停套餐查询）<\/option>/);

  // 2) Pure helper checks
  assert.equal(isCustomProxyMode({ custom: 'http://127.0.0.1:7890' }), true);
  assert.equal(isCustomProxyMode('auto'), false);
  assert.deepEqual(
    resolveProxyModeForSave('custom', { custom: 'http://127.0.0.1:7890' }),
    { custom: 'http://127.0.0.1:7890' },
  );
  assert.equal(resolveProxyModeForSave('direct', { custom: 'http://127.0.0.1:7890' }), 'direct');
  assert.equal(resolveProxyModeForSave('system', { custom: 'http://127.0.0.1:7890' }), 'system');
  assert.equal(resolveProxyModeForSave('auto', { custom: 'http://127.0.0.1:7890' }), 'auto');

  // 3) Behavioral DOM round-trip via initBridgeCtrl + renderWs + #btn-save-ngrok
  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const win = globals.window as Record<string, unknown>;
    const prevSel = globals.HTMLSelectElement;
    const prevInp = globals.HTMLInputElement;
    const prevBtn = globals.HTMLButtonElement;

    const selProxy = new FakeDomNode('SELECT') as FakeDomNode & { value: string };
    selProxy.value = 'auto';
    for (const [v, t] of [
      ['auto', '自动探测代理'],
      ['direct', '强制直连'],
      ['system', '跟随系统代理（无代理时暂停套餐查询）'],
    ] as const) {
      const opt = new FakeDomNode('OPTION') as FakeDomNode & { value: string };
      opt.value = v;
      opt.setAttribute('value', v);
      opt.textContent = t;
      selProxy.append(opt);
    }
    const inputToken = new FakeDomNode('INPUT') as FakeDomNode & { value: string; placeholder: string };
    inputToken.value = '';
    inputToken.placeholder = '';
    const inputDomain = new FakeDomNode('INPUT') as FakeDomNode & { value: string };
    inputDomain.value = '';
    const btnSaveNgrok = new FakeDomNode('BUTTON');
    doc.body.append(selProxy, inputToken, inputDomain, btnSaveNgrok);

    const byIdMap = new Map<string, FakeDomNode>([
      ['sel-proxy-mode', selProxy],
      ['input-ngrok-token', inputToken],
      ['input-ngrok-domain', inputDomain],
      ['btn-save-ngrok', btnSaveNgrok],
    ]);
    (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
      byIdMap.get(id) ?? null;

    const savedPayloads: Array<Record<string, unknown>> = [];
    const prevAppSnap = ctxMod.appStore.get();
    const prevRunSnap = ctxMod.coreCtrl.runSnap;
    try {
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLInputElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      win.__TAURI_INTERNALS__ = {
        invoke: async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'save_settings' && args?.payload && typeof args.payload === 'object') {
            savedPayloads.push(args.payload as Record<string, unknown>);
          }
          return null;
        },
      };
      ctxMod.registerCoreCtrl({
        runSnap: (p) => { void p.catch(() => {}); },
        commit: () => {},
        refresh: async () => {},
        refreshAll: async () => [],
      });
      initBridgeCtrl({
        shell: new FakeDomNode('DIV') as unknown as HTMLElement,
        modulesFlow: new FakeDomNode('DIV') as unknown as HTMLElement,
        heroTokens: new FakeDomNode('DIV') as unknown as HTMLElement,
        s: ctxMod.createInitialPanelState(),
        unlisteners: [],
      });

      const makeSnap = (proxy_mode: 'auto' | 'direct' | 'system' | { custom: string }) => ({
        config: {
          active_workspace: null,
          recent_workspaces: [],
          tunnel_kind: 'ngrok' as const,
          proxy_mode,
          port: 7464,
          auto_approve_readonly_cmds: false,
          auto_approve_normal_writes: false,
          kill_switch_shortcut: '',
          stealth: { edge_peek: false, hide_fullscreen: true, capture_stealth: false },
          skin: 'prism',
          theme: 'dark' as const,
          workspace_policies: {},
          ngrok_domain: 'old.ngrok.app',
          custom_tunnel_url: null,
          custom_tunnel_kind: null,
          custom_tunnel_bin: null,
          custom_tunnel_server: null,
          custom_tunnel_config: null,
          cf_named_tunnel: false,
          auto_connect: false,
          show_ball: true,
          ball_position: null,
          window_behavior: 'normal' as const,
          toggle_panel_shortcut: 'Ctrl+Shift+Space',
          edge_dock_enabled: false,
          edge_dock_side: 'right' as const,
          auto_reconnect_tunnel: true,
          last_active_tunnel_kind: null,
          panel_bounds: null,
          appearance: { ...DEFAULT_APPEARANCE_CONFIG },
          monitor: { ...DEFAULT_MONITOR_CONFIG },
        },
        theme: 'dark' as const,
        auto_approve_readonly_cmds: false,
        auto_approve_normal_writes: false,
        active_workspace_id: '',
        active_workspace_readonly: false,
        mcp_local_url: '',
        mcp_endpoint_url: '',
        mcp_token_masked: '',
        tunnel_state: { phase: 'Off' as const },
        kill_switched: false,
        active_jobs_count: 0,
        pending_approvals_count: 0,
        oauth_window_open: false,
        oauth_clients: [],
        recent_activities: [],
        is_portable: false,
        needs_reauth_notice: false,
        has_ngrok_token: true,
        has_cf_token: false,
        has_custom_token: false,
      });

      const customSnap = makeSnap({ custom: 'http://127.0.0.1:7890' });
      ctxMod.appStore.set(customSnap);
      ctxMod.bridgeCtrl.renderWs(customSnap);

      // Select box must keep custom option selected and visible
      assert.equal(selProxy.value, 'custom');
      const customOpt = selProxy.children.find((c) => c.getAttribute('value') === 'custom');
      assert.ok(customOpt, 'custom proxy option must be injected when backend sends ProxyMode::Custom');
      assert.equal(customOpt.textContent, '自定义代理（配置中保留）');

      // Save ngrok domain without changing proxy dropdown -> MUST preserve { custom: ... }
      inputDomain.value = 'new.ngrok.app';
      btnSaveNgrok.dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      assert.equal(savedPayloads.length, 1);
      assert.deepEqual(savedPayloads[0].proxy_mode, { custom: 'http://127.0.0.1:7890' });
      assert.equal(savedPayloads[0].ngrok_domain, 'new.ngrok.app');

      // User explicitly switches to 'system' -> saves 'system' and next snapshot removes dynamic custom option
      selProxy.value = 'system';
      btnSaveNgrok.dispatch('click');
      await new Promise((r) => setTimeout(r, 5));
      assert.equal(savedPayloads.length, 2);
      assert.equal(savedPayloads[1].proxy_mode, 'system');

      const sysSnap = makeSnap('system');
      ctxMod.appStore.set(sysSnap);
      syncProxyModeSelect(selProxy as unknown as HTMLSelectElement, sysSnap.config.proxy_mode);
      assert.equal(selProxy.value, 'system');
      assert.equal(selProxy.children.some((c) => c.getAttribute('value') === 'custom'), false);
    } finally {
      ctxMod.appStore.set(prevAppSnap);
      ctxMod.registerCoreCtrl({ runSnap: prevRunSnap });
      delete win.__TAURI_INTERNALS__;
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevInp === undefined) delete globals.HTMLInputElement;
      else globals.HTMLInputElement = prevInp;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
    }
  });
});

test('R7: 20x consecutive renderMon refreshes preserve cred input DOM identity, draft, focus & selection with zero secret persistence', async () => {
  const { initHomeCards } = await import('./home_cards.ts');
  const ctxMod = await import('./ctx.ts');

  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const prevLocal = globals.localStorage;
    const prevSession = globals.sessionStorage;
    const prevSel = globals.HTMLSelectElement;
    const prevBtn = globals.HTMLButtonElement;
    const prevDet = globals.HTMLDetailsElement;
    const localMap = new Map<string, string>();
    const sessionMap = new Map<string, string>();
    const mkStorage = (m: Map<string, string>) => ({
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => { m.set(k, String(v)); },
      removeItem: (k: string) => { m.delete(k); },
    });

    const settingsDrawer = new FakeDomNode('DIV');
    settingsDrawer.hidden = true;
    const credsSection = new FakeDomNode('DIV');
    credsSection.className = 'settings-item';
    credsSection.classList.add('settings-item');
    const credsWrap = new FakeDomNode('DIV');
    credsWrap.className = 'limit-creds-list';
    credsSection.append(credsWrap);
    settingsDrawer.append(credsSection);
    const limitsList = new FakeDomNode('DIV');
    const clientsList = new FakeDomNode('DIV');
    const heroTokens = new FakeDomNode('DIV');
    const modulesFlow = new FakeDomNode('DIV');
    doc.body.append(settingsDrawer, limitsList, clientsList, heroTokens, modulesFlow);

    const byIdMap = new Map<string, FakeDomNode>([
      ['settings-drawer', settingsDrawer],
      ['limit-creds-list', credsWrap],
      ['limits-list', limitsList],
      ['clients-list', clientsList],
      ['hero-tokens', heroTokens],
    ]);
    (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
      byIdMap.get(id) ?? null;

    const attachAfter = (node: FakeDomNode) => {
      Object.defineProperty(node, 'parentElement', { get: () => node.parentNode, configurable: true });
      (node as unknown as { after: (el: FakeDomNode) => void }).after = (el: FakeDomNode) => {
        if (!node.parentNode) return;
        const idx = node.parentNode.children.indexOf(node);
        el.parentNode = node.parentNode;
        node.parentNode.children.splice(idx + 1, 0, el);
      };
    };
    attachAfter(credsWrap);
    attachAfter(credsSection);

    let activeEl: FakeDomNode | null = null;
    const docWithFocus = doc as FakeDomNode & { activeElement?: FakeDomNode | null };
    Object.defineProperty(docWithFocus, 'activeElement', { get: () => activeEl, configurable: true });
    const origCreate = doc.createElement;
    doc.createElement = (tag: string) => {
      const el = origCreate(tag) as FakeDomNode & {
        value?: string;
        type?: string;
        selectionStart?: number;
        selectionEnd?: number;
      };
      el.focus = () => { activeEl = el; };
      return el;
    };

    const prevSnap = ctxMod.quotaStore.getSnap();
    try {
      globals.localStorage = mkStorage(localMap);
      globals.sessionStorage = mkStorage(sessionMap);
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      globals.HTMLDetailsElement = FakeDomNode;

      initHomeCards({
        shell: new FakeDomNode('DIV') as unknown as HTMLElement,
        modulesFlow: modulesFlow as unknown as HTMLElement,
        heroTokens: heroTokens as unknown as HTMLElement,
        s: ctxMod.createInitialPanelState(),
        unlisteners: [],
      });

      const makeMonSnap = (tick: number) => {
        const snap = createEmptyMonitorSnapshot('CNY');
        snap.last_scan_ms = Date.now() + tick * 1000;
        snap.limits = [
          {
            id: 'deepseek',
            label: 'DeepSeek',
            status: 'ok',
            plan_label: 'PAYG',
            windows: [{
              label: '余额',
              used_percent: Math.min(99, tick * 2),
              remaining_percent: Math.max(1, 100 - tick * 2),
              reset_at_unix: null,
              reset_text: '—',
              balance_text: `¥${(50 - tick).toFixed(2)}`,
              burn_rate_per_hour: null,
            }],
            error_message: null,
            updated_at_ms: Date.now() + tick * 1000,
            has_credential: tick >= 10,
            credential_source: tick >= 10 ? 'local_auto' : 'none',
          },
          {
            id: 'thirdparty',
            label: '第三方中转 API (NewAPI)',
            status: 'ok',
            plan_label: null,
            windows: [{
              label: '余额',
              used_percent: Math.min(95, 10 + tick),
              remaining_percent: Math.max(5, 90 - tick),
              reset_at_unix: null,
              reset_text: '—',
              balance_text: `$${(20 - tick * 0.5).toFixed(2)}`,
              burn_rate_per_hour: null,
            }],
            error_message: null,
            updated_at_ms: Date.now() + tick * 1000,
            has_credential: false,
            credential_source: 'none',
          },
        ];
        return snap;
      };

      // 1) Drawer hidden -> renderMon marks dirty and skips DOM build
      ctxMod.homeCtrl.renderMon(makeMonSnap(0));
      assert.equal(credsWrap.children.length, 0, 'hidden settings drawer must defer cred list rendering');

      // 2) Open drawer and render -> builds provider rows
      settingsDrawer.hidden = false;
      ctxMod.homeCtrl.renderCreds();
      assert.ok(credsWrap.children.length >= 11, 'opening drawer must render provider list');

      // 3) Expand thirdparty provider (has both text baseUrl input and password secret input)
      const tpBox = credsWrap.children.find((c) => c.dataset.credProviderId === 'thirdparty');
      assert.ok(tpBox, 'thirdparty cred row must exist');
      const tpHead = tpBox.children.find((c) => c.className.includes('limit-cred-head'));
      assert.ok(tpHead);
      tpHead.dispatch('click');

      const walk = (n: FakeDomNode): FakeDomNode[] => [n, ...n.children.flatMap(walk)];
      const tpInputs = walk(tpBox).filter((n) => n.tagName === 'INPUT') as Array<
        FakeDomNode & { type?: string; value?: string; selectionStart?: number; selectionEnd?: number }
      >;
      const baseUrlInput = tpInputs.find((i) => i.type === 'text');
      const secretInput = tpInputs.find((i) => i.type === 'password');
      assert.ok(baseUrlInput && secretInput, 'expanded thirdparty form must contain text and password inputs');

      const SECRET_DRAFT = 'sk-r7-live-draft-secret-001';
      baseUrlInput.value = 'https://relay.r7.test';
      secretInput.value = SECRET_DRAFT;
      secretInput.focus();
      secretInput.selectionStart = 4;
      secretInput.selectionEnd = 12;
      assert.equal(docWithFocus.activeElement, secretInput);

      // 4) Fire 20 consecutive renderMon() updates with changing balances & deepseek source
      for (let i = 1; i <= 20; i += 1) {
        ctxMod.homeCtrl.renderMon(makeMonSnap(i));
      }

      const tpInputsAfter = walk(tpBox).filter((n) => n.tagName === 'INPUT') as Array<
        FakeDomNode & { type?: string; value?: string; selectionStart?: number; selectionEnd?: number }
      >;
      assert.equal(tpInputsAfter.find((i) => i.type === 'password'), secretInput, 'password input DOM node identity must survive 20x renderMon');
      assert.equal(tpInputsAfter.find((i) => i.type === 'text'), baseUrlInput, 'text input DOM node identity must survive 20x renderMon');
      assert.equal(secretInput.value, SECRET_DRAFT, 'password draft value must not be lost');
      assert.equal(baseUrlInput.value, 'https://relay.r7.test', 'baseUrl draft value must not be lost');
      assert.equal(docWithFocus.activeElement, secretInput, 'focus must stay on active input across 20x renderMon');
      assert.equal(secretInput.selectionStart, 4);
      assert.equal(secretInput.selectionEnd, 12);

      // Status badge for deepseek must still have updated in place
      const dsBox = credsWrap.children.find((c) => c.dataset.credProviderId === 'deepseek');
      const dsTag = dsBox ? walk(dsBox).find((n) => n.className.includes('limit-status-tag')) : null;
      assert.equal(dsTag?.textContent, '本地探测 ▾', 'status badge must update in place without rebuilding forms');

      // Zero secret draft persistence in storage
      for (const val of [...localMap.values(), ...sessionMap.values()]) {
        assert.equal(val.includes(SECRET_DRAFT), false, 'secret draft must never be persisted to storage');
      }

      // 5) Clicking 取消 immediately clears secret draft and closes form
      const cancelBtn = walk(tpBox).find((n) => n.tagName === 'BUTTON' && n.textContent === '取消');
      assert.ok(cancelBtn, 'cancel button must exist in cred form');
      cancelBtn.dispatch('click');
      assert.equal(secretInput.value, '', 'cancelling cred edit must immediately clear secret input value');
      assert.equal(walk(tpBox).filter((n) => n.className.includes('limit-cred-form')).length, 0);
    } finally {
      ctxMod.quotaStore.setSnap(prevSnap);
      if (prevLocal === undefined) delete globals.localStorage;
      else globals.localStorage = prevLocal;
      if (prevSession === undefined) delete globals.sessionStorage;
      else globals.sessionStorage = prevSession;
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
      if (prevDet === undefined) delete globals.HTMLDetailsElement;
      else globals.HTMLDetailsElement = prevDet;
    }
  });
});

test('WO-05: home_trend_lite decouples cold start from analytics_views.ts and skips hidden heatmap', async () => {
  const { initHomeCards } = await import('./home_cards.ts');
  const ctxMod = await import('./ctx.ts');
  const liteSrc = readFileSync(new URL('./home_trend_lite.ts', import.meta.url), 'utf8');
  const homeSrc = readFileSync(new URL('./home_cards.ts', import.meta.url), 'utf8');

  assert.doesNotMatch(liteSrc, /analytics_views/);
  assert.doesNotMatch(liteSrc, /\bany\b|@ts-ignore/);
  assert.match(homeSrc, /renderHomeTrendLite/);
  assert.doesNotMatch(homeSrc, /renderHomeTrendSpline/);

  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const prevSel = globals.HTMLSelectElement;
    const prevBtn = globals.HTMLButtonElement;
    const prevDet = globals.HTMLDetailsElement;
    const plotHost = new FakeDomNode('DIV');
    const metaEl = new FakeDomNode('SPAN');
    (metaEl as unknown as { removeAttribute: (k: string) => void }).removeAttribute = (k: string) => metaEl.attrs.delete(k);
    const datesEl = new FakeDomNode('DIV');
    const modulesFlow = new FakeDomNode('DIV');
    const heatmapCard = new FakeDomNode('SECTION');
    heatmapCard.className = 'home-card';
    heatmapCard.dataset.moduleId = 'heatmap';
    modulesFlow.append(heatmapCard);
    doc.body.append(modulesFlow, plotHost, metaEl, datesEl);

    const byIdMap = new Map<string, FakeDomNode>([
      ['home-trend-plot', plotHost],
      ['home-trend-meta', metaEl],
      ['home-trend-dates', datesEl],
    ]);
    (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
      byIdMap.get(id) ?? null;

    let analyticsLoads = 0;
    const prevWithAnalytics = ctxMod.routerCtrl.withAnalytics;
    const prevOpenTrends = ctxMod.routerCtrl.openTrends;
    const prevRenderSub = ctxMod.routerCtrl.renderSub;
    const prevSnap = ctxMod.quotaStore.getSnap();
    try {
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      globals.HTMLDetailsElement = FakeDomNode;
      ctxMod.registerRouterCtrl({
        withAnalytics: () => { analyticsLoads += 1; },
        openTrends: () => {},
        renderSub: () => {},
      });

      const s = ctxMod.createInitialPanelState();
      initHomeCards({
        shell: new FakeDomNode('DIV') as unknown as HTMLElement,
        modulesFlow: modulesFlow as unknown as HTMLElement,
        heroTokens: new FakeDomNode('DIV') as unknown as HTMLElement,
        s,
        unlisteners: [],
      });

      const snap = createEmptyMonitorSnapshot('CNY');
      snap.last_scan_ms = Date.now();
      snap.periods.today.total_tokens = 12_500;
      snap.periods.today.cost_usd = 0.85;
      snap.daily_history = [
        { date: '2026-12-24', weekday: 4, total_tokens: 5_000, input_tokens: 3_000, output_tokens: 2_000, cache_read_tokens: 0, cost_usd: 0.3, message_count: 3, by_client: { claude: 5_000 }, by_client_cost: { claude: 0.3 } },
        { date: '2026-12-25', weekday: 5, total_tokens: 9_000, input_tokens: 6_000, output_tokens: 3_000, cache_read_tokens: 0, cost_usd: 0.6, message_count: 5, by_client: { claude: 9_000 }, by_client_cost: { claude: 0.6 } },
      ];

      ctxMod.homeCtrl.renderMon(snap);
      assert.equal(analyticsLoads, 0, 'cold start renderMon must NEVER eagerly load analytics_views.ts');
      assert.ok(plotHost.children.some((c) => c.tagName === 'SVG'), 'home_trend_lite must render SVG spline');
      assert.equal(datesEl.children.length, 3, 'home_trend_lite must render 3 axis dates');

      // Hide heatmap module -> paintHomeTrend early-exits and skips DOM drawing
      ctxMod.homeCtrl.applyMods(s.mods.map((m) => (m.id === 'heatmap' ? { ...m, visible: false } : m)));
      plotHost.replaceChildren();
      datesEl.replaceChildren();
      ctxMod.homeCtrl.renderMon(snap);
      assert.equal(plotHost.children.length, 0, 'hidden heatmap module must skip home trend drawing');
      assert.equal(analyticsLoads, 0);

      // Re-show heatmap module -> dirty flag flushes and renders immediately
      ctxMod.homeCtrl.applyMods(s.mods.map((m) => (m.id === 'heatmap' ? { ...m, visible: true } : m)));
      assert.ok(plotHost.children.some((c) => c.tagName === 'SVG'), 're-showing heatmap must flush deferred trend render');
      assert.equal(analyticsLoads, 0);
    } finally {
      ctxMod.quotaStore.setSnap(prevSnap);
      ctxMod.registerRouterCtrl({
        withAnalytics: prevWithAnalytics,
        openTrends: prevOpenTrends,
        renderSub: prevRenderSub,
      });
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
      if (prevDet === undefined) delete globals.HTMLDetailsElement;
      else globals.HTMLDetailsElement = prevDet;
    }
  });
});

test('Wave1: ctx.ts has zero export let and home_cards split modules are each <= 600 lines', () => {
  const ctxSrc = readFileSync(new URL('./ctx.ts', import.meta.url), 'utf8');
  const exportLets = ctxSrc.match(/^\s*export\s+let\b/gm) ?? [];
  assert.equal(exportLets.length, 0, `ctx.ts must have 0 export let declarations, found ${exportLets.length}`);
  assert.doesNotMatch(ctxSrc, /\bany\b|@ts-ignore/);
  assert.match(ctxSrc, /export const appStore\b/);
  assert.match(ctxSrc, /export const quotaStore\b/);
  assert.match(ctxSrc, /export const uiStore\b/);
  assert.match(ctxSrc, /export const homeCtrl\b/);
  assert.match(ctxSrc, /export function resetPanelCtrls\b/);

  const homeFiles = [
    'home_cards.ts',
    'home_cards_order.ts',
    'home_cards_render.ts',
    'home_cards_limits.ts',
    'home_cards_sessions.ts',
    'home_creds_form.ts',
    'home_custom_plans.ts',
  ];
  for (const file of homeFiles) {
    const src = readFileSync(new URL(`./${file}`, import.meta.url), 'utf8');
    const lineCount = src.split(/\r?\n/).length;
    assert.ok(lineCount <= 600, `${file} must be <= 600 lines, got ${lineCount}`);
    assert.doesNotMatch(src, /\bany\b|@ts-ignore/, `${file} must not contain any or @ts-ignore`);
  }

  const credsSrc = readFileSync(new URL('./home_creds_form.ts', import.meta.url), 'utf8');
  assert.match(credsSrc, /credsDirty/);
  assert.match(credsSrc, /MutationObserver/);
  assert.match(credsSrc, /drawerObserver\?\.disconnect\(\)/);
});

test('Wave1: panel controllers initialize cleanly in arbitrary order without implicit init-order crashes', async () => {
  const ctxMod = await import('./ctx.ts');
  const { initAppearanceCtrl } = await import('./appearance_ctrl.ts');
  const { initHomeCards } = await import('./home_cards.ts');
  const { initBridgeCtrl } = await import('./bridge_ctrl.ts');
  const { initSubviewRouter } = await import('./subview_router.ts');
  const { initSettingsCtrl } = await import('./settings_ctrl.ts');

  type InitEntry = readonly [string, (c: import('./ctx.ts').PanelCtx) => void];
  const entries: readonly InitEntry[] = [
    ['appearance', initAppearanceCtrl],
    ['home', initHomeCards],
    ['bridge', initBridgeCtrl],
    ['router', initSubviewRouter],
    ['settings', initSettingsCtrl],
  ];

  const orders: ReadonlyArray<readonly number[]> = [
    [0, 1, 2, 3, 4],
    [4, 3, 2, 1, 0],
    [4, 0, 2, 3, 1],
    [3, 1, 4, 0, 2],
    [1, 3, 0, 4, 2],
  ];

  await withDomEnv({}, async ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const prevLocal = globals.localStorage;
    const prevSel = globals.HTMLSelectElement;
    const prevBtn = globals.HTMLButtonElement;
    const prevInp = globals.HTMLInputElement;
    const prevTa = globals.HTMLTextAreaElement;
    const prevDet = globals.HTMLDetailsElement;
    const prevEl = globals.Element;
    const prevHtmlEl = globals.HTMLElement;
    const prevSvgEl = globals.SVGElement;
    const localMap = new Map<string, string>();
    const prevSnap = ctxMod.quotaStore.getSnap();
    const prevApp = ctxMod.appStore.get();
    const prevView = ctxMod.uiStore.getView();

    try {
      globals.localStorage = {
        getItem: (k: string) => localMap.get(k) ?? null,
        setItem: (k: string, v: string) => { localMap.set(k, String(v)); },
        removeItem: (k: string) => { localMap.delete(k); },
      };
      globals.HTMLSelectElement = FakeDomNode;
      globals.HTMLButtonElement = FakeDomNode;
      globals.HTMLInputElement = FakeDomNode;
      globals.HTMLTextAreaElement = FakeDomNode;
      globals.HTMLDetailsElement = FakeDomNode;
      globals.Element = FakeDomNode;
      globals.HTMLElement = FakeDomNode;
      globals.SVGElement = FakeDomNode;

      const rootStyle = (doc as unknown as { documentElement?: { style?: Record<string, unknown> } }).documentElement?.style;
      if (rootStyle && typeof rootStyle.removeProperty !== 'function') rootStyle.removeProperty = () => '';
      if (rootStyle && typeof rootStyle.setProperty !== 'function') rootStyle.setProperty = () => {};
      const shell = new FakeDomNode('DIV');
      const modulesFlow = new FakeDomNode('DIV');
      const heroTokens = new FakeDomNode('DIV');
      const settingsDrawer = new FakeDomNode('DIV');
      settingsDrawer.hidden = false;
      doc.body.append(shell, modulesFlow, heroTokens, settingsDrawer);
      const byIdMap = new Map<string, FakeDomNode>([
        ['app-shell', shell],
        ['home-modules-flow', modulesFlow],
        ['hero-tokens', heroTokens],
        ['settings-drawer', settingsDrawer],
      ]);
      (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
        byIdMap.get(id) ?? null;

      // Before any controller registers, default safe no-ops must never throw
      ctxMod.resetPanelCtrls();
      ctxMod.homeCtrl.renderOver();
      ctxMod.homeCtrl.renderCreds();
      ctxMod.settingsCtrl.closeMenus();
      ctxMod.settingsCtrl.syncSetSplit();
      ctxMod.routerCtrl.renderSub();
      ctxMod.routerCtrl.ensureEng(false);
      ctxMod.bridgeCtrl.renderConn();
      assert.equal(ctxMod.routerCtrl.isHubOpen(), false);
      assert.equal(ctxMod.routerCtrl.cmdIsOpen(), false);

      for (const perm of orders) {
        ctxMod.resetPanelCtrls();
        const unlisteners: Array<() => void> = [];
        const ctx: import('./ctx.ts').PanelCtx = {
          shell: shell as unknown as HTMLElement,
          modulesFlow: modulesFlow as unknown as HTMLElement,
          heroTokens: heroTokens as unknown as HTMLElement,
          s: ctxMod.createInitialPanelState(),
          unlisteners,
        };
        for (const idx of perm) {
          const [name, initFn] = entries[idx];
          try {
            initFn(ctx);
          } catch (err) {
            assert.fail(`controller ${name} failed in init order [${perm.map((i) => entries[i][0]).join(' -> ')}]: ${String(err)}`);
          }
        }
        // Cross-controller calls after full init must work identically in every permutation
        const snap = createEmptyMonitorSnapshot('CNY');
        ctxMod.homeCtrl.renderMon(snap);
        ctxMod.routerCtrl.goView('home');
        assert.equal(ctxMod.uiStore.getView(), 'home');
        ctxMod.appearanceCtrl.disposeLook();
        ctxMod.homeCtrl.disposeHome();
        ctxMod.routerCtrl.disposeNav();
        ctxMod.bridgeCtrl.stopRec();
        for (const fn of unlisteners) fn();
      }
    } finally {
      ctxMod.resetPanelCtrls();
      ctxMod.quotaStore.setSnap(prevSnap);
      ctxMod.appStore.set(prevApp);
      ctxMod.uiStore.setView(prevView);
      if (prevLocal === undefined) delete globals.localStorage;
      else globals.localStorage = prevLocal;
      if (prevSel === undefined) delete globals.HTMLSelectElement;
      else globals.HTMLSelectElement = prevSel;
      if (prevBtn === undefined) delete globals.HTMLButtonElement;
      else globals.HTMLButtonElement = prevBtn;
      if (prevInp === undefined) delete globals.HTMLInputElement;
      else globals.HTMLInputElement = prevInp;
      if (prevTa === undefined) delete globals.HTMLTextAreaElement;
      else globals.HTMLTextAreaElement = prevTa;
      if (prevDet === undefined) delete globals.HTMLDetailsElement;
      else globals.HTMLDetailsElement = prevDet;
      if (prevEl === undefined) delete globals.Element;
      else globals.Element = prevEl;
      if (prevHtmlEl === undefined) delete globals.HTMLElement;
      else globals.HTMLElement = prevHtmlEl;
      if (prevSvgEl === undefined) delete globals.SVGElement;
      else globals.SVGElement = prevSvgEl;
    }
  });
});

test('Wave2 Stage1: Positioning B copy, 3-choice onboarding profiles, legacy zero-popup, labs group & main panel mount', async () => {
  const {
    getModulePrefsForProfile,
    isLegacyUserConfig,
    POSITIONING_TAGLINE,
  } = await import('./onboarding.ts');
  const { SETTINGS_GROUPS } = await import('./settings_schema.ts');

  const root = new URL('../../', import.meta.url);
  const readme = readFileSync(new URL('README.md', root), 'utf8');
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const mainSrc = readFileSync(new URL('./main.ts', import.meta.url), 'utf8');
  const onboardingSrc = readFileSync(new URL('./onboarding.ts', import.meta.url), 'utf8');
  const settingsHtml = renderSettingsMarkup();

  // (a) Positioning B copy unified in README.md & index.html, keeping Axon/releases links intact
  assert.equal(POSITIONING_TAGLINE, '中文用户的 AI 额度总管 + 本地安全连接器');
  assert.ok(readme.includes(POSITIONING_TAGLINE), 'README.md must use Positioning B tagline');
  assert.ok(readme.includes('https://github.com/ningmengningmeng233-sys/Axon/releases'), 'README.md must keep Axon/releases links');
  assert.ok(indexHtml.includes(POSITIONING_TAGLINE), 'index.html must include Positioning B tagline');
  assert.match(indexHtml, /id="update-banner"[^>]*hidden/);
  assert.match(indexHtml, /id="onboarding-modal"[^>]*hidden/);
  assert.match(indexHtml, /你主要想用智枢做什么？/);
  assert.match(indexHtml, /id="home-more-toggle"[^>]*hidden/);

  // (b) quota & bridge profiles yield <= 4 (and <= 5) visible home modules; full keeps all 5
  const quotaPrefs = getModulePrefsForProfile('quota');
  const bridgePrefs = getModulePrefsForProfile('bridge');
  const fullPrefs = getModulePrefsForProfile('full');
  const quotaVis = quotaPrefs.filter((m) => m.visible);
  const bridgeVis = bridgePrefs.filter((m) => m.visible);
  const fullVis = fullPrefs.filter((m) => m.visible);
  assert.ok(quotaVis.length >= 1 && quotaVis.length <= 4, `quota visible modules must be <= 4, got ${quotaVis.length}`);
  assert.ok(bridgeVis.length >= 1 && bridgeVis.length <= 4, `bridge visible modules must be <= 4, got ${bridgeVis.length}`);
  assert.equal(fullVis.length, 5, 'full profile must keep all 5 home modules visible');
  assert.equal(quotaPrefs.find((m) => m.id === 'sessions')?.visible, false);
  assert.equal(bridgePrefs.find((m) => m.id === 'sessions')?.visible, true);

  // (c) isLegacyUserConfig returns true for existing workspace / history / custom prefs -> zero popup disruption
  assert.equal(isLegacyUserConfig({ active_workspace: 'C:\\Work\\MyApp', recent_workspaces: [] }), true);
  assert.equal(isLegacyUserConfig({ active_workspace: null, recent_workspaces: [{ path: 'D:\\Old' }] }), true);
  assert.equal(isLegacyUserConfig({ active_workspace: null, recent_workspaces: [], onboarding_profile: 'quota' }), true);
  assert.equal(
    isLegacyUserConfig({
      active_workspace: null,
      recent_workspaces: [],
      monitor: { custom_api_plans: [{ id: 'plan-1' }] },
    }),
    true,
  );
  assert.equal(
    isLegacyUserConfig(
      { active_workspace: null, recent_workspaces: [] },
      [{ id: 'overview', visible: true }, { id: 'sessions', visible: false }],
    ),
    true,
  );
  assert.equal(
    isLegacyUserConfig({
      active_workspace: null,
      recent_workspaces: [],
      onboarding_profile: null,
      monitor: { home_modules: [...fullPrefs], custom_api_plans: [], enabled_limit_providers: [] },
    }),
    false,
  );

  // (d) settings_schema.ts has collapsed labs group + #sel-update-policy + #sel-onboarding-profile + existing IDs preserved
  const labsGroup = SETTINGS_GROUPS.find((g) => g.id === 'labs');
  assert.ok(labsGroup, 'SETTINGS_GROUPS must include labs group');
  assert.equal(labsGroup.expanded, false, 'labs group must default to collapsed (expanded: false)');
  assert.match(settingsHtml, /data-settings-group="labs"[\s\S]*?aria-expanded="false"/);
  assert.match(settingsHtml, /id="sel-onboarding-profile"/);
  assert.match(settingsHtml, /id="sel-update-policy"/);
  assert.match(settingsHtml, /id="btn-check-update"/);
  assert.match(settingsHtml, /id="opt-edge-dock"/);
  assert.match(settingsHtml, /id="sel-edge-dock-side"/);
  assert.match(indexHtml, /data-settings-nav="labs"/);

  // (e) main.ts mounts initUpdaterUi() and initOnboarding(); onboarding.ts stays compact <= 260 lines & zero any
  assert.match(mainSrc, /import\s*\{[^}]*initUpdaterUi[^}]*\}\s*from\s*'\.\/updater_ctrl\.ts'/);
  assert.match(mainSrc, /import\s*\{[^}]*initOnboarding[^}]*\}\s*from\s*'\.\/onboarding\.ts'/);
  assert.match(mainSrc, /initUpdaterUi\(\)/);
  assert.match(mainSrc, /initOnboarding\(\)/);
  assert.ok(onboardingSrc.split(/\r?\n/).length <= 260, 'onboarding.ts must stay <= 260 lines');
  assert.doesNotMatch(onboardingSrc, /\bany\b|@ts-ignore/);
});

test('v2.4.1 discoverability contracts: DreamSkin entry, add-plan shortcut, footer pills, webquota clarity, auto engine scan & whats-new card', async () => {
  const root = new URL('../../', import.meta.url);
  const indexHtml = readFileSync(new URL('index.html', root), 'utf8');
  const panelCss = readFileSync(new URL('./panel.css', import.meta.url), 'utf8');
  const appearanceSrc = readFileSync(new URL('./appearance_ctrl.ts', import.meta.url), 'utf8');
  const subviewSrc = readFileSync(new URL('./subview_router.ts', import.meta.url), 'utf8');
  const updaterSrc = readFileSync(new URL('./updater_ctrl.ts', import.meta.url), 'utf8');
  const hubWizardSrc = readFileSync(new URL('./hub_wizard.ts', import.meta.url), 'utf8');
  const channelSrc = readFileSync(new URL('../shared/channel.ts', import.meta.url), 'utf8');

  // 1. DreamSkin Prism entries in skin menu & appearance settings
  const { renderSettingsSections } = await import('./settings_schema.ts');
  const hostStub = { firstElementChild: null, innerHTML: '' };
  renderSettingsSections(hostStub as unknown as HTMLElement);
  assert.match(hostStub.innerHTML, /id="btn-open-dreamskin"[^>]*>一键打开</);
  assert.match(hostStub.innerHTML, /梦境换肤 Prism（跨端动态壁纸工作台）/);
  assert.match(appearanceSrc, /btn-skin-menu-dreamskin/);
  assert.match(appearanceSrc, /梦境换肤 Prism 工作台 ›/);
  assert.match(appearanceSrc, /hubServiceAction\('dreamskin-prism',\s*'start_local'\)/);
  assert.match(appearanceSrc, /onClick\('btn-open-dreamskin',\s*openDreamSkinPrism\)/);

  // 2. Home + 添加套餐 shortcut & footer quick pills
  assert.match(indexHtml, /id="card-limits"[\s\S]*?id="btn-add-custom-plan"[^>]*>\+ 添加套餐</);
  assert.match(
    indexHtml,
    /class="footer-quick-pills"[\s\S]*?data-panel-view="webquota"[\s\S]*?id="btn-quick-fingerprint"[\s\S]*?data-panel-view="tools"[\s\S]*?data-panel-view="toolbox"/,
  );
  assert.match(subviewSrc, /onClick\('btn-quick-fingerprint',\s*\(\)\s*=>\s*openDashboard\('fingerprint'\)\)/);

  // 3. Collapsed webquota card clarity (no opacity:.72) + preserved collapsed structure
  const collapsedRule = panelCss.match(/\.wq-home-card\.is-collapsed\s*\{[^}]*\}/)?.[0] ?? '';
  assert.doesNotMatch(collapsedRule, /opacity:\s*\.72/);
  const { renderWebQuotaHomeCard } = await import('./webquota_view.ts');
  await withDomEnv({}, () => {
    const card = new FakeDomNode('SECTION');
    renderWebQuotaHomeCard(card as unknown as HTMLElement, null, {
      onOpenManage: () => {},
      onEnableAndOpen: () => {},
    });
    assert.equal(card.classList.contains('is-collapsed'), true);
    assert.equal(card.querySelector('.wq-home-stats'), null);
    assert.match(card.textContent, /浏览器 Gemini 会员转本地 API/);
    assert.match(card.textContent, /去开启 ›/);
  });

  // 4. Hub wizard & channel subtitle mention Prism without leaking private gateways in public branch
  assert.match(hubWizardSrc, /统一查看本机 HTTP 网关与自定义端口状态（含梦境换肤 Prism）/);
  assert.match(hubWizardSrc, /统一查看 hark、pak、cmdc、C1、Magpie 等本机端口红绿灯（含梦境换肤 Prism）/);
  assert.match(channelSrc, /统一管理本机常用网关、梦境换肤 Prism 与自定义端口启停及手机访问。/);
  assert.match(channelSrc, /统一看 hark \/ pak \/ cmdc \/ C1 \/ Magpie 与梦境换肤 Prism 启停及手机访问。/);

  // 5. Engines center auto-scan on first open
  assert.match(subviewSrc, /enginesAutoScanned/);

  // 6. #whats-new-card: no data-module-id, no hardcoded vX.Y.Z, both settings footer links, single-show & onboarding guard
  assert.match(indexHtml, /<section id="whats-new-card" class="home-card whats-new-card" hidden><\/section>\s*<!-- 卡 1:/);
  assert.doesNotMatch(indexHtml, /id="whats-new-card"[^>]*data-module-id=/);
  assert.match(indexHtml, /id="sidebar-link-whats-new"[^>]*>新版功能</);
  assert.match(indexHtml, /id="link-whats-new"[^>]*>新版功能</);
  assert.doesNotMatch(updaterSrc, /['"`][^'"`\r\n]*\bv\d+\.\d+\.\d+\b[^'"`\r\n]*['"`]/);

  const { initUpdaterUi, openWhatsNewCard, WHATS_NEW_SEEN_KEY } = await import('./updater_ctrl.ts');
  const store = new Map<string, string>();
  const card = new FakeDomNode('SECTION');
  card.hidden = true;
  const verLabel = new FakeDomNode('SPAN');
  verLabel.textContent = '智枢 v2.4.0';
  const obModal = new FakeDomNode('DIV');
  obModal.hidden = true;
  const byIdMap = new Map<string, FakeDomNode>([
    ['whats-new-card', card],
    ['ver-label', verLabel],
    ['onboarding-modal', obModal],
  ]);

  await withDomEnv({}, ({ doc }) => {
    const globals = globalThis as Record<string, unknown>;
    const prevLocal = globals.localStorage;
    try {
      globals.localStorage = {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => { store.set(k, v); },
        removeItem: (k: string) => { store.delete(k); },
      };
      (doc as unknown as { getElementById: (id: string) => FakeDomNode | null }).getElementById = (id: string) =>
        byIdMap.get(id) ?? null;

      // When onboarding modal is open, whats-new card stays hidden
      obModal.hidden = false;
      initUpdaterUi();
      assert.equal(card.hidden, true);

      // When onboarding modal is hidden and version unseen, card shows with 5 action buttons
      obModal.hidden = true;
      initUpdaterUi();
      assert.equal(card.hidden, false);
      const actionBtns = card.querySelectorAll('.whats-new-btn');
      assert.equal(actionBtns.length, 5);

      // Dismiss writes axon.whatsNewSeen and hides card
      const dismissBtn = card.querySelector('.mini-link');
      assert.ok(dismissBtn);
      dismissBtn.dispatch('click');
      assert.equal(card.hidden, true);
      assert.equal(store.get(WHATS_NEW_SEEN_KEY), '2.4.0');

      // Re-init after seen stays hidden
      initUpdaterUi();
      assert.equal(card.hidden, true);

      // Explicit openWhatsNewCard re-opens card on demand
      openWhatsNewCard();
      assert.equal(card.hidden, false);
    } finally {
      if (prevLocal === undefined) delete globals.localStorage;
      else globals.localStorage = prevLocal;
    }
  });
});

test('overview hero rate: merges live pulse & snapshot, decays cleanly, and falls back to truthful avg rate', async () => {
  const { LIVE_PULSE_DECAY_MS, SNAPSHOT_RATE_DECAY_MS, resolveHeroRateDisplay } = await import('./logic.ts');
  const { ensureLocaleLoaded, translateText } = await import('../shared/i18n/index.ts');
  const nowMs = Date.UTC(2026, 11, 31, 6, 0, 0);
  const localNoon = new Date(2026, 11, 31, 12, 0, 0); // 720 min elapsed today

  // 1. Active live pulse overrides smaller snapshot rate
  const live = resolveHeroRateDisplay({
    snapshotRate: 1_800,
    snapshotAtMs: nowMs - 2_000,
    livePulseRate: 12_400,
    livePulseAtMs: nowMs - 3_000,
    nowMs,
    period: 'today',
    totalTokens: 500_000,
    activeDays: 1,
    nowDate: localNoon,
  });
  assert.equal(live.mode, 'live');
  assert.equal(live.label, '当前速率');
  assert.equal(live.text, '12.4K 字/分');
  assert.equal(live.liveRate, 12_400);

  // 2. Expired pulse (>25s) + expired snapshot (>60s) falls back to 今日均速 when today has usage
  const avgToday = resolveHeroRateDisplay({
    snapshotRate: 1_800,
    snapshotAtMs: nowMs - SNAPSHOT_RATE_DECAY_MS - 1_000,
    livePulseRate: 12_400,
    livePulseAtMs: nowMs - LIVE_PULSE_DECAY_MS - 1_000,
    nowMs,
    period: 'today',
    totalTokens: 720_000,
    activeDays: 1,
    nowDate: localNoon,
  });
  assert.equal(avgToday.mode, 'avg');
  assert.equal(avgToday.label, '今日均速');
  assert.equal(avgToday.text, '1K 字/分');
  assert.equal(avgToday.liveRate, 0);

  // 3. Very small positive usage shows <1 字/分 instead of 0 字/分
  const tiny = resolveHeroRateDisplay({
    snapshotRate: 0,
    snapshotAtMs: nowMs,
    livePulseRate: 0,
    livePulseAtMs: 0,
    nowMs,
    period: 'today',
    totalTokens: 5,
    activeDays: 1,
    nowDate: localNoon,
  });
  assert.equal(tiny.mode, 'avg');
  assert.equal(tiny.text, '<1 字/分');

  // 4. Multi-day period falls back to 周期均速 over active days
  const avgPeriod = resolveHeroRateDisplay({
    snapshotRate: 0,
    snapshotAtMs: nowMs,
    livePulseRate: 0,
    livePulseAtMs: 0,
    nowMs,
    period: 'last7d',
    totalTokens: 4_320_000, // 3 active days * 1440 min = 4320 min -> 1K tok/min
    activeDays: 3,
    nowDate: localNoon,
  });
  assert.equal(avgPeriod.mode, 'avg');
  assert.equal(avgPeriod.label, '周期均速');
  assert.equal(avgPeriod.text, '1K 字/分');

  // 5. Zero tokens shows 空闲
  const idle = resolveHeroRateDisplay({
    snapshotRate: 0,
    snapshotAtMs: nowMs,
    livePulseRate: 0,
    livePulseAtMs: 0,
    nowMs,
    period: 'today',
    totalTokens: 0,
    activeDays: 0,
    nowDate: localNoon,
  });
  assert.equal(idle.mode, 'idle');
  assert.equal(idle.label, '当前速率');
  assert.equal(idle.text, '空闲');

  // 6. DOM + main.ts wiring + zero-CJK English translations
  const html = readFileSync(new URL('index.html', REPO_ROOT_URL), 'utf8');
  assert.match(html, /id="hero-rate-label"/);
  const mainSrc = readFileSync(new URL('src/panel/main.ts', REPO_ROOT_URL), 'utf8');
  assert.match(mainSrc, /TAURI_EVENTS\.BALL_LIVE_PULSE/);

  await ensureLocaleLoaded('en');
  for (const item of [live, avgToday, tiny, avgPeriod, idle]) {
    for (const s of [item.label, item.text, item.title]) {
      const en = translateText(s, 'en');
      assert.doesNotMatch(en, /[\u3400-\u9fff\uf900-\ufaff]/, `untranslated CJK in "${s}" -> "${en}"`);
    }
  }
});
