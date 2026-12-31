import type { BallServiceLight, HubServiceProfile } from './ipc/types.ts';

declare const __AXON_FEAT_RULES__: boolean | undefined;
declare const __AXON_FEAT_MULTI_INSTANCE__: boolean | undefined;
declare const __AXON_EDITION__: 'lite' | 'full' | undefined;

export type BuildEdition = 'lite' | 'full';

/**
 * 前端构建渠道与分版特性单一真源（全前端唯一允许读取 `__AXON_PUBLIC_DIST__`、
 * `__AXON_FEAT_RULES__`、`__AXON_FEAT_MULTI_INSTANCE__`、`__AXON_EDITION__` 的模块）。
 * Vite `define` 在构建期将其折叠为布尔/字面量常量以支持死代码消除（DCE）。
 */
export const IS_PUBLIC_DIST: boolean =
  typeof __AXON_PUBLIC_DIST__ !== 'undefined' && __AXON_PUBLIC_DIST__;

export const HAS_FEAT_RULES: boolean =
  typeof __AXON_FEAT_RULES__ === 'undefined' ? true : Boolean(__AXON_FEAT_RULES__);

export const HAS_FEAT_MULTI_INSTANCE: boolean =
  typeof __AXON_FEAT_MULTI_INSTANCE__ === 'undefined' ? true : Boolean(__AXON_FEAT_MULTI_INSTANCE__);

export const BUILD_EDITION: BuildEdition =
  typeof __AXON_EDITION__ === 'string' && (__AXON_EDITION__ === 'lite' || __AXON_EDITION__ === 'full')
    ? __AXON_EDITION__
    : HAS_FEAT_RULES && HAS_FEAT_MULTI_INSTANCE
      ? 'full'
      : 'lite';

export function isPrivateServiceId(serviceId: string): boolean {
  if (IS_PUBLIC_DIST) return false;
  return (
    serviceId === 'cmdc-pak'
    || serviceId === 'hark-gateway'
    || serviceId === 'cmdc-pool'
    || serviceId === 'c1-proxy'
    || serviceId === 'magpie-codex'
  );
}

export function isPublicHiddenView(_viewId: string): boolean {
  return false;
}

export function filterBallMenuForChannel<T extends { id: string }>(items: readonly T[]): T[] {
  if (!IS_PUBLIC_DIST) return [...items];
  return items.filter((item) => !isPrivateServiceId(item.id));
}

export function hasActiveBallMenuApp(lights: readonly BallServiceLight[]): boolean {
  if (IS_PUBLIC_DIST) {
    return lights.some(
      (l) => l.id !== 'tailscale' && l.id !== 'muse-mcp' && (l.state === 'online' || l.state === 'exposed'),
    );
  }
  return lights.some(
    (l) => (l.id === 'cmdc-pak' || l.id === 'hark-gateway') && (l.state === 'online' || l.state === 'exposed'),
  );
}

export function formatBallQrTabLabel(serviceId: string, fallbackName: string): string {
  if (serviceId === 'muse-mcp') return '云电脑';
  if (!IS_PUBLIC_DIST) {
    if (serviceId === 'cmdc-pak') return 'pak 工具';
    if (serviceId === 'hark-gateway') return 'hark 工具';
  }
  return fallbackName.slice(0, 4);
}

export function getHubToolAliases(): Record<string, string[]> {
  return IS_PUBLIC_DIST
    ? {
        'antigravity-usage-monitor': ['antigravity-usage-monitor', 'usage-monitor', 'aum'],
        'dreamskin-prism': ['dreamskin-prism', 'dreamskin', 'prism'],
      }
    : {
        'cmdc-pak': ['cmdc-pak', 'pak'],
        'hark-gateway': ['hark-gateway', 'hark'],
        'cmdc-pool': ['cmdc-pool', 'cmdc'],
        'antigravity-usage-monitor': ['antigravity-usage-monitor', 'usage-monitor', 'aum'],
        'dreamskin-prism': ['dreamskin-prism', 'dreamskin', 'prism'],
      };
}

const ANTIGRAVITY_PRESET: HubServiceProfile = {
  id: 'antigravity-usage-monitor',
  name: 'Antigravity 用量监控',
  kind: 'local_http',
  port: 8788,
  launch_path: null,
  launch_args: [],
  exposure: 'none',
  tailscale_port: 0,
  description: 'Antigravity 实时速率/上下文/5h与周配额面板（仅本机 8788）',
  guide_url: 'https://github.com/yuhuan-dev/antigravity-usage-monitor',
  pinned_in_menu: false,
};

const DREAMSKIN_PRESET: HubServiceProfile = {
  id: 'dreamskin-prism',
  name: '梦境换肤 Prism',
  kind: 'local_http',
  port: 17420,
  launch_path: null,
  launch_args: [],
  exposure: 'none',
  tailscale_port: 0,
  description: '跨 13 端动态壁纸、液态玻璃、莱茵终端与护眼换肤独立工作台（仅本机 17420）',
  guide_url: null,
  pinned_in_menu: false,
};

export function getExtraGatewayPresets(): readonly HubServiceProfile[] {
  return IS_PUBLIC_DIST
    ? [ANTIGRAVITY_PRESET, DREAMSKIN_PRESET]
    : [
        {
          id: 'c1-proxy',
          name: '绿 C1 代理网关',
          kind: 'local_http',
          port: 18080,
          launch_path: null,
          launch_args: [],
          exposure: 'none',
          tailscale_port: 0,
          description: '本机 StarTokenC1Connect 代理状态监控与一键启动（仅本机 18080）',
          guide_url: null,
          pinned_in_menu: false,
        },
        {
          id: 'magpie-codex',
          name: 'Magpie Codex 网关',
          kind: 'local_http',
          port: 3425,
          launch_path: null,
          launch_args: [],
          exposure: 'none',
          tailscale_port: 0,
          description: '本机 Magpie Codex 代理状态监控与一键启动（仅本机 3425）',
          guide_url: null,
          pinned_in_menu: false,
        },
        ANTIGRAVITY_PRESET,
        DREAMSKIN_PRESET,
      ];
}

export function getHubAppsCardSubtitle(): string {
  return IS_PUBLIC_DIST
    ? '统一管理本机常用网关、梦境换肤 Prism 与自定义端口启停及手机访问。'
    : '统一看 hark / pak / cmdc / C1 / Magpie 与梦境换肤 Prism 启停及手机访问。';
}

export function getLocalGatewaysCardDesc(): string {
  return IS_PUBLIC_DIST
    ? '统一管理本机 API 网关与常用服务启停状态'
    : '统一管理 hark / pak / cmdc / C1 / Magpie 服务与状态';
}

export function formatLocalGatewaysBadge(
  onlineServices: ReadonlyArray<{ profile: { id: string } }>,
): [string, 'ok' | 'idle'] {
  if (!IS_PUBLIC_DIST && onlineServices.some((s) => s.profile.id === 'hark-gateway')) {
    return [onlineServices.length > 1 ? `hark 等 ${onlineServices.length} 项在线` : 'hark 在线', 'ok'];
  }
  return onlineServices.length > 0 ? [`${onlineServices.length} 项在线`, 'ok'] : ['未启动', 'idle'];
}

export function getToolboxCmdkPlaceholder(): string {
  return IS_PUBLIC_DIST
    ? '搜规则中心 / 多开管理 / 网页额度 / 本地网关 / 远程连接 / 换肤…'
    : '搜规则 / 多开 / hark / C1 / Magpie / 网页额度 / 验真 / 换肤…';
}

export function getToolboxCmdkKeywords(): Record<string, string> {
  return IS_PUBLIC_DIST
    ? {
        dreamskin: 'dreamskin prism 换肤 壁纸 动态 玻璃 17420',
        'agy-lab': 'agy lab antigravity 接入 客户端 版本 模型',
        'local-gateways': 'gateway 代理 端口 本地服务',
        webquota: 'webquota 网页额度 账号池',
        'env-shield': 'env shield 环境隔离 可信网络',
        'hub-wizard': 'hub wizard tailscale muse 配对',
        fingerprint: 'fingerprint',
        watchdog: 'watchdog 开关',
        'undo-sessions': 'undo sessions 记录',
        'orb-rules': 'orb rules 规矩 ignore 窗口',
        'agent-rules': 'agent rules prompts agents.md claude.md gemini.md mdc 规则 提示词 预设 快照',
        'multi-instance': 'multi instance launcher zcode cursor vscode cli 多开 分身 实例 快捷方式',
      }
    : {
        dreamskin: 'dreamskin prism 换肤 壁纸 动态 玻璃 17420',
        'agy-lab': 'agy lab antigravity 接入 客户端 版本 模型',
        'local-gateways': 'gateway 代理 端口 18080 3425',
        webquota: 'webquota',
        'env-shield': 'env shield 可信网络',
        'hub-wizard': 'hub wizard tailscale muse 配对',
        fingerprint: 'fingerprint',
        watchdog: 'watchdog 开关',
        'undo-sessions': 'undo sessions 记录',
        'orb-rules': 'orb rules 规矩 ignore 窗口',
        'agent-rules': 'agent rules prompts agents.md claude.md gemini.md mdc 规则 提示词 预设 快照',
        'multi-instance': 'multi instance launcher zcode cursor vscode cli 多开 分身 实例 快捷方式',
      };
}
