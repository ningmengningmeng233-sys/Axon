import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  EDITIONS,
  FEATURE_COMMAND_TABLE,
  REQUIRED_CORE_COMMANDS,
  extractBackendCommandsByEdition,
  extractFrontendCommandsByEdition,
  verifyIpcParityForEditions,
} from './check_ipc_parity.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

const MINI_REQUIRED_CORE = ['get_app_state', 'save_settings'];
const MINI_FEATURE_TABLE = {
  'agent-rules': ['open_dashboard_rules', 'agent_rules_get_state'],
  'multi-instance': ['multi_instance_list_summary', 'multi_instance_create'],
};

function makeMiniFeSource(overrides = {}) {
  const {
    coreLines = [
      "getAppState: z<void>('get_app_state'),",
      "saveSettings: (p: unknown) => c<void>('save_settings', { p }),",
    ],
    rulesLines = [
      "// @feature:agent-rules\n  openDashboardRules: () => HAS_FEAT_RULES ? c<void>('open_dashboard_rules') : rejectFeat<void>('agent-rules'),",
      "// @feature:agent-rules\n  agentRulesGetState: () => HAS_FEAT_RULES ? c<void>('agent_rules_get_state') : rejectFeat<void>('agent-rules'),",
    ],
    multiLines = [
      "// @feature:multi-instance\n  multiInstanceListSummary: () => HAS_FEAT_MULTI_INSTANCE ? c<void>('multi_instance_list_summary') : rejectFeat<void>('multi-instance'),",
      "// @feature:multi-instance\n  multiInstanceCreate: () => HAS_FEAT_MULTI_INSTANCE ? c<void>('multi_instance_create') : rejectFeat<void>('multi-instance'),",
    ],
    extraLines = [],
  } = overrides;
  return [
    'export const ipc = {',
    ...coreLines.map((l) => `  ${l}`),
    ...rulesLines.map((l) => `  ${l}`),
    ...multiLines.map((l) => `  ${l}`),
    ...extraLines.map((l) => `  ${l}`),
    '};',
  ].join('\n');
}

function makeMiniBeSource(overrides = {}) {
  const {
    coreLines = [
      '"get_app_state" => sync_arm!(invoke, "get_app_state", AllowWin::AnyAppWindow, val, commands::get_app_state, s),',
      '"save_settings" => sync_arm!(invoke, "save_settings", AllowWin::MainOrDash, res, commands::save_settings, a),',
    ],
    rulesLines = [
      '#[cfg(feature = "agent-rules")]\n            "open_dashboard_rules" => sync_arm!(invoke, "open_dashboard_rules", AllowWin::MainOnly, res, commands::open_dashboard_rules, a),',
      '#[cfg(feature = "agent-rules")]\n            "agent_rules_get_state" => sync_arm!(invoke, "agent_rules_get_state", AllowWin::DashOnly, res, commands::agent_rules_get_state, s),',
    ],
    multiLines = [
      '#[cfg(feature = "multi-instance")]\n            "multi_instance_list_summary" => sync_arm!(invoke, "multi_instance_list_summary", AllowWin::MainOrDash, val, commands::multi_instance_list_summary, s),',
      '#[cfg(feature = "multi-instance")]\n            "multi_instance_create" => async_arm!(invoke, "multi_instance_create", AllowWin::MainOnly, commands::multi_instance_create, s),',
    ],
    extraLines = [],
  } = overrides;
  return [
    'pub(crate) fn invoke_handler() {',
    '    match invoke.message.command() {',
    ...coreLines.map((l) => `        ${l}`),
    ...rulesLines.map((l) => `        ${l}`),
    ...multiLines.map((l) => `        ${l}`),
    ...extraLines.map((l) => `        ${l}`),
    '        _ => false,',
    '    }',
    '}',
    '#[cfg(test)]',
    'mod tests {',
    '    fn ignored() {',
    '        let _ = sync_arm!(invoke, "fake_test_only_arm", AllowWin::MainOnly, val, f);',
    '    }',
    '}',
  ].join('\n');
}

test('positive: independently extracts all 4 editions with zero drift and ignores #[cfg(test)]', () => {
  const feSource = makeMiniFeSource();
  const beSource = makeMiniBeSource();

  assert.deepEqual([...extractFrontendCommandsByEdition(feSource, 'full')].sort(), [
    'agent_rules_get_state',
    'get_app_state',
    'multi_instance_create',
    'multi_instance_list_summary',
    'open_dashboard_rules',
    'save_settings',
  ]);
  assert.deepEqual([...extractFrontendCommandsByEdition(feSource, 'rules_only')].sort(), [
    'agent_rules_get_state',
    'get_app_state',
    'open_dashboard_rules',
    'save_settings',
  ]);
  assert.deepEqual([...extractFrontendCommandsByEdition(feSource, 'multi_only')].sort(), [
    'get_app_state',
    'multi_instance_create',
    'multi_instance_list_summary',
    'save_settings',
  ]);
  assert.deepEqual([...extractFrontendCommandsByEdition(feSource, 'lite_base')].sort(), [
    'get_app_state',
    'save_settings',
  ]);

  for (const ed of EDITIONS) {
    assert.deepEqual(
      [...extractBackendCommandsByEdition(beSource, ed)].sort(),
      [...extractFrontendCommandsByEdition(feSource, ed)].sort(),
      `edition ${ed} should match exactly`,
    );
  }

  const report = verifyIpcParityForEditions({
    feSource,
    beSources: [beSource],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(report.ok, true, report.errors.join('\n'));
  assert.equal(report.editions.full.frontendCount, 6);
  assert.equal(report.editions.rules_only.frontendCount, 4);
  assert.equal(report.editions.multi_only.frontendCount, 4);
  assert.equal(report.editions.lite_base.frontendCount, 2);
});

test('negative 1: same command count but different command names must fail', () => {
  const feSource = makeMiniFeSource({
    extraLines: ["alphaCmd: () => c<void>('cmd_alpha'),"],
  });
  const beSource = makeMiniBeSource({
    extraLines: ['"cmd_beta" => sync_arm!(invoke, "cmd_beta", AllowWin::MainOnly, val, commands::beta, s),'],
  });

  const report = verifyIpcParityForEditions({
    feSource,
    beSources: [beSource],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(report.ok, false);
  assert.equal(report.editions.lite_base.frontendCount, report.editions.lite_base.backendCount);
  assert.match(report.errors.join('\n'), /missing in backend.*cmd_alpha/);
  assert.match(report.errors.join('\n'), /missing in frontend.*cmd_beta/);
});

test('negative 2: only one side trimmed (frontend trimmed, backend kept, or vice versa) must fail', () => {
  // Case 2A: frontend properly gated multi_instance_create, backend forgot #[cfg(feature = "multi-instance")]
  const feOk = makeMiniFeSource();
  const beUnGated = makeMiniBeSource({
    multiLines: [
      '#[cfg(feature = "multi-instance")]\n            "multi_instance_list_summary" => sync_arm!(invoke, "multi_instance_list_summary", AllowWin::MainOrDash, val, commands::s, s),',
      '"multi_instance_create" => async_arm!(invoke, "multi_instance_create", AllowWin::MainOnly, commands::c, s),',
    ],
  });
  const rA = verifyIpcParityForEditions({
    feSource: feOk,
    beSources: [beUnGated],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(rA.ok, false);
  assert.equal(rA.editions.full.ok, true);
  assert.equal(rA.editions.rules_only.ok, false);
  assert.equal(rA.editions.lite_base.ok, false);
  assert.match(rA.errors.join('\n'), /\[lite_base\].*multi_instance_create/);

  // Case 2B: backend properly gated agent_rules_get_state, frontend forgot HAS_FEAT_RULES and @feature
  const feUnGated = makeMiniFeSource({
    rulesLines: [
      "// @feature:agent-rules\n  openDashboardRules: () => HAS_FEAT_RULES ? c<void>('open_dashboard_rules') : rejectFeat<void>('agent-rules'),",
      "agentRulesGetState: () => c<void>('agent_rules_get_state'),",
    ],
  });
  const beOk = makeMiniBeSource();
  const rB = verifyIpcParityForEditions({
    feSource: feUnGated,
    beSources: [beOk],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(rB.ok, false);
  assert.equal(rB.editions.full.ok, true);
  assert.equal(rB.editions.multi_only.ok, false);
  assert.equal(rB.editions.lite_base.ok, false);
  assert.match(rB.errors.join('\n'), /\[lite_base\].*agent_rules_get_state/);
});

test('negative 3: both sides simultaneously deleting a required core or feature command must fail', () => {
  // Core command deleted on both sides
  const feNoCore = makeMiniFeSource({
    coreLines: ["getAppState: z<void>('get_app_state'),"],
  });
  const beNoCore = makeMiniBeSource({
    coreLines: ['"get_app_state" => sync_arm!(invoke, "get_app_state", AllowWin::AnyAppWindow, val, commands::get_app_state, s),'],
  });
  const rCore = verifyIpcParityForEditions({
    feSource: feNoCore,
    beSources: [beNoCore],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(rCore.ok, false);
  assert.match(rCore.errors.join('\n'), /missing required core command "save_settings"/);

  // Feature command deleted on both sides
  const feNoFeat = makeMiniFeSource({
    rulesLines: [
      "// @feature:agent-rules\n  openDashboardRules: () => HAS_FEAT_RULES ? c<void>('open_dashboard_rules') : rejectFeat<void>('agent-rules'),",
    ],
  });
  const beNoFeat = makeMiniBeSource({
    rulesLines: [
      '#[cfg(feature = "agent-rules")]\n            "open_dashboard_rules" => sync_arm!(invoke, "open_dashboard_rules", AllowWin::MainOnly, res, commands::open_dashboard_rules, a),',
    ],
  });
  const rFeat = verifyIpcParityForEditions({
    feSource: feNoFeat,
    beSources: [beNoFeat],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(rFeat.ok, false);
  assert.equal(rFeat.editions.lite_base.ok, true);
  assert.equal(rFeat.editions.full.ok, false);
  assert.equal(rFeat.editions.rules_only.ok, false);
  assert.match(rFeat.errors.join('\n'), /missing required feature\(agent-rules\) command "agent_rules_get_state"/);
});

test('negative 4: lite_base retaining any sensitive handler from disabled modules must fail even when FE/BE match', () => {
  // Both sides expose an unannounced `agent_rules_backdoor` and `multi_instance_debug` even in lite_base
  const feLeak = makeMiniFeSource({
    extraLines: [
      "rulesBackdoor: () => c<void>('agent_rules_backdoor'),",
      "multiDebug: () => c<void>('multi_instance_debug'),",
    ],
  });
  const beLeak = makeMiniBeSource({
    extraLines: [
      '"agent_rules_backdoor" => sync_arm!(invoke, "agent_rules_backdoor", AllowWin::DashOnly, res, commands::bd, s),',
      '"multi_instance_debug" => sync_arm!(invoke, "multi_instance_debug", AllowWin::MainOnly, res, commands::dbg, s),',
    ],
  });
  const report = verifyIpcParityForEditions({
    feSource: feLeak,
    beSources: [beLeak],
    requiredCoreCommands: MINI_REQUIRED_CORE,
    featureCommands: MINI_FEATURE_TABLE,
  });
  assert.equal(report.ok, false);
  assert.equal(report.editions.full.ok, true);
  assert.equal(report.editions.lite_base.ok, false);
  assert.equal(report.editions.rules_only.ok, false);
  assert.equal(report.editions.multi_only.ok, false);
  assert.match(report.errors.join('\n'), /\[lite_base\].*disabled feature\(agent-rules\) leaked in (frontend|backend).*agent_rules_backdoor/);
  assert.match(report.errors.join('\n'), /\[lite_base\].*disabled feature\(multi-instance\) leaked in (frontend|backend).*multi_instance_debug/);
});

test('negative 5: mismatched @feature tag vs HAS_FEAT_* guard and real client.ts per-edition counts', () => {
  const mismatchedFe = makeMiniFeSource({
    rulesLines: [
      "// @feature:agent-rules\n  openDashboardRules: () => HAS_FEAT_MULTI_INSTANCE ? c<void>('open_dashboard_rules') : rejectFeat<void>('multi-instance'),",
    ],
  });
  assert.throws(
    () => extractFrontendCommandsByEdition(mismatchedFe, 'full'),
    /gate mismatch/,
  );

  // Independently verify real repository client.ts extracts exact 156/169/173/186 counts across 4 editions
  const realFeSource = fs.readFileSync(path.join(REPO_ROOT, 'src/shared/ipc/client.ts'), 'utf8');
  const fullSet = extractFrontendCommandsByEdition(realFeSource, 'full');
  const rulesSet = extractFrontendCommandsByEdition(realFeSource, 'rules_only');
  const multiSet = extractFrontendCommandsByEdition(realFeSource, 'multi_only');
  const liteSet = extractFrontendCommandsByEdition(realFeSource, 'lite_base');

  assert.equal(liteSet.size, 156);
  assert.equal(rulesSet.size, 156 + FEATURE_COMMAND_TABLE['agent-rules'].length);
  assert.equal(multiSet.size, 156 + FEATURE_COMMAND_TABLE['multi-instance'].length);
  assert.equal(fullSet.size, 156 + 17 + 13);
  for (const coreCmd of REQUIRED_CORE_COMMANDS) {
    assert.ok(liteSet.has(coreCmd), `real client.ts lite_base missing core cmd ${coreCmd}`);
  }
  for (const cmd of FEATURE_COMMAND_TABLE['agent-rules']) {
    assert.equal(liteSet.has(cmd), false, `lite_base must not include ${cmd}`);
    assert.equal(multiSet.has(cmd), false, `multi_only must not include ${cmd}`);
    assert.equal(rulesSet.has(cmd), true, `rules_only must include ${cmd}`);
    assert.equal(fullSet.has(cmd), true, `full must include ${cmd}`);
  }
  for (const cmd of FEATURE_COMMAND_TABLE['multi-instance']) {
    assert.equal(liteSet.has(cmd), false, `lite_base must not include ${cmd}`);
    assert.equal(rulesSet.has(cmd), false, `rules_only must not include ${cmd}`);
    assert.equal(multiSet.has(cmd), true, `multi_only must include ${cmd}`);
    assert.equal(fullSet.has(cmd), true, `full must include ${cmd}`);
  }
});
