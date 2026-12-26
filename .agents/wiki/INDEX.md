# 项目架构与知识图谱总索引（Wiki Index）

> 本目录由 **Swarm Forge** 维护：`_generated/` 为 AST 脚本确定性提取，其余文档为迭代过程中持续增量编译的语义词条。

## 1. 结构与复用必查索引
- [组件变体与 Hooks 清单](./_generated/COMPONENT_INDEX.md) — **新建任何组件/Hook 前必查**
- [模块依赖图谱与爆炸半径](./_generated/MODULE_GRAPH.md) — **跨模块改动与定位实现必查**
- [交互式可视化架构看板](./_generated/graph-viewer.html) — **面向人类：浏览器直接打开查看 L1 模块拓扑 / L2 爆炸半径 / L3 组件变体库**
- [系统技术约定与设计模式](./SYSTEM_PATTERNS.md) — 状态管理、接口请求、样式与多窗口架构规范
- [高频踩坑与错题本](./PITFALLS.md) — **编码与 Review 前必读，防止重犯历史扣分项（当前已沉淀 18 条铁律）**

## 2. 核心架构与业务域速览
- **6 窗口与双轨前端架构 (Multi-Window & Dual-Channel)**：
  - `main` (`src/panel/`)：一屏整合流主面板，包含快捷桥接条、模块化用量流（拖拽排序/显隐，`home_cards.ts` 含 R7 凭据表单保焦点局部更新与来源隔离移除）、独立首页 45 天轻趋势叶子模块（`home_trend_lite.ts`，冷启动不拉 `analytics_views.js`）、代理模式保留（`bridge_ctrl.ts`）与声明式设置页（`settings_schema.ts`）。
  - `ball` (`src/ball/`) & `ball-menu` (`src/ball-menu/`)：WebGL 灵动悬浮球与快捷菜单，支持 6 款灵珠着色器与边缘磁吸。
  - `approve` (`src/approve/`)：安全控制审批窗口，支持 Diff 查看与一键审批/拒绝。
  - `dashboard` (`src/dashboard/`)：独立宽屏统计大盘，包含 370 天发光热力图、趋势堆叠柱状图/K 线图、下钻明细与多格式账单导出。
  - `edgeDock` (`src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠条（默认关闭）。
  - **双轨构建隔离**：个人版 `dist/`（**799.57 KiB**）vs 公开版 `dist-public/`（**798.32 KiB**）+ `channel.json` 启动互校 + 分渠道报告 `ASSET_REPORT.<channel>.json`（当前均 `<= 800 KiB`，硬门禁 `<= 840 KiB`）。
- **共享底座 (`src/shared/`)**：
  - `ipc.ts`：唯一合法 IPC 请求门面、事件监听与完整类型定义（含 `deleteCustomApiPlan` 可选来源与绑定 ID 参数）。
  - `channel.ts`：全前端唯一允许读取 `__AXON_PUBLIC_DIST__` 的单点渠道真源（配合 Vite DCE 消除私有分支）。
  - `chart_core.ts`：大盘与统计视图共享的 Canvas/SVG 图表核心底座。
  - `format.ts` / `themes.ts` / `diff.ts` / `glisse_glass.ts`：格式化、磨砂变量主题、Diff 高亮与玻璃态组件底座。
- **后端 Strict DAG 引擎 (`src-tauri/src/`)**：
  - Workspace 成员：`axon-desktop`（`axon_desktop_lib` / 主程序 `Axon.exe`、`productName = "Axon"`、`identifier = "com.axon.desktop"`）及 `crates/axon-{core,media-scrub,fingerprint}`；数据目录优先 `%LOCALAPPDATA%\Axon`（向下兼容回退读取老 `LingoHub` / `LingoBall-v2`）、日志 `axon.log`、工作区规则 `.axon/`（兼容读取老 `.lingo/ignore`，安全红线双保护 `.axon` 与 `.lingo`）。
  - `bootstrap/`：应用装配、窗口事件、`loops/` 与统一 `watch` 停机总闸（`shutdown.rs`）。
  - `config/`、`state/` & `config_writer.rs`：分层配置模型、运行时状态与两档写盘（含 `update_config_deferred` 防抖落盘）。
  - `ext/{mod,real,stub}`：收口至 9 处 `private-ext` 门控边界，`env_shield` 归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间、校验下载底座与 `http.rs` 四模式代理策略工厂（`Direct`/`Custom`/`System`/`Auto` + `POST` 禁自动重发）。
  - `platform/win/`：Windows 亚克力磨砂、事件驱动低唤醒（`power.rs`）与合并通知队列（`notify.rs`）。
  - `mcp/server/`：6 域 21 路由 MCP HTTP 服务与权限中间件。
  - `monitor/` & `tunnel/`：`tokscale` 桥接、额度聚合（`source = 'axon'` / `axon_saved_tokens` / `axon_calls`，反序列化兼容老 `'lingoball'` 与 `lingoball_*` 缓存）、`monitor/pushed_store.rs`（`pushed_plans.json` v2 权威存储、6 类磁盘边界态识别、先原子写盘再推进版本、独立 `revocations` 撤销墓碑表与 32 条活动上限隔离）、`custom_plans.rs`（通用多站 API Plan 探针、cURL/JSON 映射与多协议探测）、`native_host.rs` / `native_backend.rs` 双向撤销与能力协商桥（宿主名 `com.axon.web_bridge`、Firefox Gecko ID `web-bridge@axon.local`、控制面请求头 `X-Axon-Native`，向下兼容读取老 `com.lingohub.gemini_host` / `gemini-companion@lingohub.local` 与旧注册记录；`plan_sync_v2` / `plan_sync.push` / `plan_sync.ack_revoke` 与 `console_url` 原站控制台安全直达）及反向隧道（ngrok / Tailscale / Cloudflare）自动重连。
- **网页桥扩展（「智枢 · 网页桥」）与构建门禁 (`gemini-extension/src/`, `scripts/`)**：
  - `gemini-extension/src/overlay/`：12 个 ESM 模块 + `overlay.css`（`@ts-check` 零 `any`，导出 `mountAxonOverlay` 与 `data-axon-*` 属性），构建产物 `axon-web-bridge-{chromium,firefox}.zip`；由 `.gitattributes` 锁定 `overlay.css` 与 `bridge_overlay.js` 为 LF 并经 `build_overlay.mjs --check` 校验产物与黄金哈希零漂移。
  - `gemini-extension/src/plan_binding_store.js` & `plan_sync.js`：`bound_plan_sites` 单串行写队列、坏记录 `previewRepair()`/`applyRepair()` 版本校验修复与旧票据失效、6 类控制台自动识别雷达、只读预览→落盘→推送、以及双向撤销回执与单站权限复核。
  - `scripts/` & CI：包名 `"name": "axon"`、版本号 SSOT `2.3.0`（`check_version_ssot.mjs` 校验 `axon-{core,fingerprint,media-scrub}` 与 `axon`/`Axon`）、单一二进制隐私深扫真源（`scan_binary_privacy.mjs`，覆盖 ASCII + UTF-16LE 奇偶偏移）、公开版发布流（`release_public.mjs`）、**6 MiB** 硬门禁策略（`lite_size_policy.mjs`，公开版禁超限例外）、同卷暂存原子提升打包（`package_release.mjs`，`APP_FOLDER_NAME = '智枢'`，Windows `智枢-v${version}-Windows{轻量精简版,开箱即用版}.zip`、macOS `智枢.app`，兼容清理老 `LingoBall-v2-*`/`LingoHub-*`/`智枢试验版-*` 旧产物，最后写 `SHA256SUMS.txt`）、分渠道包体报告（`check_release_bundle.mjs` → `ASSET_REPORT.<channel>.json`）、跨平台 CI `pnpm install --frozen-lockfile` 规范（`release.yml` / `build-mac.yml` 统一 `Axon.exe` / `Axon`）与发布说明（`docs/RELEASE-NOTES-v2.3.0.md` 保留历史归档）。
