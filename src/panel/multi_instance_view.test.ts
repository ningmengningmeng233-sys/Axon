import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  canMoveInstanceToTrash,
  formatLaunchLatency,
  groupAdaptersByTier,
  parseCustomLaunchExtras,
} from './multi_instance_view.ts';
import { buildToolboxItems, filterCommandItems, fireToolboxCard } from './toolbox_view.ts';
import { getToolboxCmdkKeywords } from '../shared/channel.ts';
import {
  createFeatureUnavailableError,
  IPC_FEATURE_COMMAND_GROUPS,
  isFeatureUnavailableError,
  type MultiInstanceAdapterDto,
} from '../shared/ipc.ts';
import { ensureLocaleLoaded, translateText } from '../shared/i18n/index.ts';

const ROOT_URL = new URL('../../', import.meta.url);

test('Toolbox adds agent-rules & multi-instance cards, integrates Ctrl+K search, and degrades cleanly for Lite builds', () => {
  const baseInput = {
    appSnap: null,
    hubSnap: null,
    webQuota: null,
    envShield: null,
    sessionGroupsCount: 0,
    undoableCount: 0,
    appearanceLabel: '黑曜光学',
  };

  // Full 模式：显示真实状态
  const fullItems = buildToolboxItems({
    ...baseInput,
    featAgentRules: true,
    featMultiInstance: true,
    instancesRunningCount: 2,
    instancesTotalCount: 3,
  });
  const rulesCard = fullItems.find((x) => x.id === 'agent-rules');
  const multiCard = fullItems.find((x) => x.id === 'multi-instance');
  assert.ok(rulesCard);
  assert.ok(multiCard);
  assert.equal(rulesCard.status, '宽窗编辑');
  assert.equal(multiCard.status, '运行中 · 2 实例');
  assert.equal(multiCard.tone, 'ok');

  // Lite 能力降级：卡片展示清晰 Full 引导徽标而非报错
  const liteItems = buildToolboxItems({
    ...baseInput,
    featAgentRules: false,
    featMultiInstance: false,
  });
  assert.equal(liteItems.find((x) => x.id === 'agent-rules')?.status, 'Full 开箱版');
  assert.equal(liteItems.find((x) => x.id === 'multi-instance')?.status, 'Full 开箱版');

  // Ctrl+K 快捷检索命中两张新卡
  const kw = getToolboxCmdkKeywords();
  const cmdItems = fullItems.map((it) => ({
    id: it.id,
    icon: it.icon,
    title: it.title,
    desc: it.desc,
    keywords: kw[it.id] ?? '',
    badge: it.status,
    run: () => {},
  }));
  assert.ok(filterCommandItems(cmdItems, 'agents.md').some((x) => x.id === 'agent-rules'));
  assert.ok(filterCommandItems(cmdItems, 'zcode 多开').some((x) => x.id === 'multi-instance'));

  // 卡片动作派发
  const fired: string[] = [];
  const noop = () => {};
  const actions = {
    onOpenLocalGateways: noop,
    onOpenWebQuota: noop,
    onOpenEnvShield: noop,
    onOpenHubWizard: noop,
    onOpenFingerprint: noop,
    onToggleWatchdog: noop,
    onOpenSessions: noop,
    onOpenOrbRules: noop,
    onOpenAgentRules: () => fired.push('rules'),
    onOpenMultiInstance: () => fired.push('multi'),
  };
  fireToolboxCard('agent-rules', actions);
  fireToolboxCard('multi-instance', actions);
  assert.deepEqual(fired, ['rules', 'multi']);
});

test('Multi-instance adapter grouping, trash safety guard, custom extras parser & FeatureUnavailable error', () => {
  const sampleAdapters: MultiInstanceAdapterDto[] = [
    {
      adapter_id: 'cursor',
      label: 'Cursor',
      tier: 1,
      tier_label: 'Tier 1',
      platform_support: 'Win / macOS',
      install_kind: 'standard',
      detected_path: 'C:\\Users\\demo\\Cursor.exe',
      capabilities: ['user-data-dir'],
      limitations: [],
      rules_capable: true,
      supports_workspace_arg: true,
    },
    {
      adapter_id: 'zcode',
      label: 'ZCode',
      tier: 2,
      tier_label: 'Tier 2',
      platform_support: 'Win',
      install_kind: 'standard',
      detected_path: 'C:\\Users\\demo\\ZCode.exe',
      capabilities: ['env-isolation'],
      limitations: ['检查 dataBaseDir'],
      rules_capable: true,
      supports_workspace_arg: false,
    },
    {
      adapter_id: 'claude-code',
      label: 'Claude Code',
      tier: 3,
      tier_label: 'Tier 3',
      platform_support: 'Win / macOS',
      install_kind: 'standard',
      detected_path: 'claude',
      capabilities: ['CLAUDE_CONFIG_DIR'],
      limitations: [],
      rules_capable: true,
      supports_workspace_arg: true,
    },
    {
      adapter_id: 'custom',
      label: '自定义模板',
      tier: 4,
      tier_label: 'Tier 4',
      platform_support: '实验性',
      install_kind: 'unknown',
      detected_path: null,
      capabilities: [],
      limitations: ['可能受单实例锁限制'],
      rules_capable: false,
      supports_workspace_arg: false,
    },
  ];
  const groups = groupAdaptersByTier(sampleAdapters);
  assert.deepEqual(groups.map((g) => g.tier), [1, 2, 3, 4]);

  // 回收站安全守卫：必须同时满足归属验证通过 + 明确已停用
  assert.equal(canMoveInstanceToTrash({ ownership_verified: false, status: 'stopped' }).allowed, false);
  assert.equal(canMoveInstanceToTrash({ ownership_verified: true, status: 'running' }).allowed, false);
  assert.equal(canMoveInstanceToTrash({ ownership_verified: true, status: 'unknown' }).allowed, false);
  assert.equal(canMoveInstanceToTrash({ ownership_verified: true, status: 'stopped' }).allowed, true);

  assert.equal(formatLaunchLatency(42.6), '43 ms');
  assert.deepEqual(parseCustomLaunchExtras('--new-window\n  --disable-gpu ', 'FOO=bar\nBADLINE\nBAZ=1=2'), {
    args: ['--new-window', '--disable-gpu'],
    env: { FOO: 'bar', BAZ: '1=2' },
  });

  const featErr = createFeatureUnavailableError('multi-instance');
  assert.equal(isFeatureUnavailableError(featErr), true);
  assert.match(featErr.message, /FeatureUnavailable/);
  assert.equal(IPC_FEATURE_COMMAND_GROUPS['multi-instance'].length, 13);
});

test('Multi-instance lazy-load guard, index.html mount & EN_DICT coverage', async () => {
  const indexHtml = readFileSync(new URL('index.html', ROOT_URL), 'utf8');
  const routerSrc = readFileSync(new URL('src/panel/subview_router.ts', ROOT_URL), 'utf8');
  const multiSrc = readFileSync(new URL('src/panel/multi_instance_view.ts', ROOT_URL), 'utf8');

  assert.match(indexHtml, /id="panel-multi-instance-view"/);
  assert.match(routerSrc, /HAS_FEAT_MULTI_INSTANCE/);
  assert.match(routerSrc, /import\('\.\/multi_instance_view\.ts'\)/);
  assert.match(routerSrc, /ipc[\s\S]*?\.openDashboardRules\(\{\s*instance_id:/);
  // 编辑实例规则仅定向导航，绝不在前端直接携带路径或敏感数据
  assert.match(multiSrc, /opts\.onOpenInstanceRules\(rec\.instance_id\)/);

  await ensureLocaleLoaded('en');
  for (const zh of [
    '客户端多开管理器',
    '多开管理',
    '干跑预检',
    '确认创建实例',
    'ZCode 主配置独立修复预演与还原',
    '编辑该实例规则',
    '确认解除关联',
    'Full 开箱版',
  ]) {
    const en = translateText(zh, 'en');
    assert.notEqual(en, zh, `missing EN translation for "${zh}"`);
    assert.doesNotMatch(en, /[\u3400-\u9fff]/);
  }
});
