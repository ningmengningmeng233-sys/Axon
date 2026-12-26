# 项目架构与知识图谱总索引（Wiki Index）

> 本目录由 **Swarm Forge** 维护：`_generated/` 为 AST 脚本确定性提取，其余文档为迭代过程中持续增量编译的语义词条。

## 1. 结构与复用必查索引
- [组件变体与 Hooks 清单](./_generated/COMPONENT_INDEX.md) — **新建任何组件/Hook 前必查**
- [模块依赖图谱与爆炸半径](./_generated/MODULE_GRAPH.md) — **跨模块改动与定位实现必查**
- [交互式可视化架构看板](./_generated/graph-viewer.html) — **面向人类：浏览器直接打开查看 L1 模块拓扑 / L2 爆炸半径 / L3 组件变体库**
- [系统技术约定与设计模式](./SYSTEM_PATTERNS.md) — 状态管理、接口请求、样式与多窗口架构规范
- [高频踩坑与错题本](./PITFALLS.md) — **编码与 Review 前必读，防止重犯历史扣分项（当前已沉淀 14 条铁律）**

## 2. 核心架构与业务域速览
- **多窗口与双轨前端架构 (Multi-Window & Dual-Channel)**：
  - `main` (`src/panel/`)：一屏整合流主面板，包含快捷桥接条、模块化用量流（拖拽排序/显隐）与声明式设置页（`settings_schema.ts`）。
  - `ball` (`src/ball/`) & `ball-menu` (`src/ball-menu/`)：WebGL 灵动悬浮球与快捷菜单，支持 6 款灵珠着色器与边缘磁吸。
  - `approve` (`src/approve/`)：安全控制审批窗口，支持 Diff 查看与一键审批/拒绝。
  - `dashboard` (`src/dashboard/`)：独立宽屏统计大盘，包含 370 天发光热力图、趋势堆叠柱状图/K 线图、下钻明细与多格式账单导出。
  - `edgeDock` (`src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠条（默认关闭）。
  - **双轨构建隔离**：个人版 `dist/` vs 公开版 `dist-public/` + `channel.json` 启动互校。
- **共享底座 (`src/shared/`)**：
  - `ipc.ts`：唯一合法 IPC 请求门面、事件监听与完整类型定义。
  - `channel.ts`：全前端唯一允许读取 `__LINGO_PUBLIC_DIST__` 的单点渠道真源（配合 Vite DCE 消除私有分支）。
  - `chart_core.ts`：大盘与统计视图共享的 Canvas/SVG 图表核心底座。
  - `format.ts` / `themes.ts` / `diff.ts` / `glisse_glass.ts`：格式化、磨砂变量主题、Diff 高亮与玻璃态组件底座。
- **后端 Strict DAG 引擎 (`src-tauri/src/`)**：
  - `bootstrap/`：应用装配、窗口事件、`loops/` 与统一 `watch` 停机总闸（`shutdown.rs`）。
  - `config/`、`state/` & `config_writer.rs`：分层配置模型、运行时状态与两档写盘（含 `update_config_deferred` 防抖落盘）。
  - `ext/{mod,real,stub}`：收口至 9 处 `private-ext` 门控边界，`env_shield` 归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间与校验下载基础设施。
  - `platform/win/`：Windows 亚克力磨砂、事件驱动低唤醒（`power.rs`）与合并通知队列（`notify.rs`）。
  - `mcp/server/`：6 域 21 路由 MCP HTTP 服务与权限中间件。
  - `monitor/` & `tunnel/`：`tokscale` 桥接、额度聚合、`custom_plans.rs`（通用多站 API Plan 探针、cURL/JSON 映射与多协议探测）、`native_host` 的 `plan_sync.push` 网页额度同步桥（含 `pushed_plans.json` 原子持久化与 `console_url` 原站控制台安全直达）与反向隧道（ngrok / Tailscale / Cloudflare）自动重连。
- **伴侣扩展与构建门禁 (`gemini-extension/src/overlay/`, `gemini-extension/src/plan_sync.js`, `scripts/`)**：
  - `gemini-extension/src/overlay/`：12 个 ESM 模块 + `overlay.css`（`@ts-check` 零 `any`），由 `build_overlay.mjs --check` 校验产物与 CSS 逐字节一致；`plan_sync.js` 提供 6 类控制台自动识别雷达、基于 `activeTab` 与 `optional_host_permissions` 按需单站绑定无感同步当前页套餐额度能力。
  - `scripts/`：版本号 SSOT `2.3.0`（`check_version_ssot.mjs`）、单一二进制隐私深扫真源（`scan_binary_privacy.mjs`，覆盖 ASCII + UTF-16LE 奇偶偏移）、公开版发布流（`release_public.mjs`）、包体体积门禁（`check_release_bundle.mjs`）与跨平台发布说明（`docs/RELEASE-NOTES-v2.3.0.md`）。
