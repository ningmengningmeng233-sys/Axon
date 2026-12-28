# 项目架构与知识图谱总索引（Wiki Index）

> 本目录由 **Swarm Forge** 维护：`_generated/` 为 AST 脚本确定性提取，其余文档为迭代过程中持续增量编译的语义词条。

## 1. 结构与复用必查索引
- [组件变体与 Hooks 清单](./_generated/COMPONENT_INDEX.md) — **新建任何组件/Hook 前必查**
- [模块依赖图谱与爆炸半径](./_generated/MODULE_GRAPH.md) — **跨模块改动与定位实现必查**
- [交互式可视化架构看板](./_generated/graph-viewer.html) — **面向人类：浏览器直接打开查看 L1 模块拓扑 / L2 爆炸半径 / L3 组件变体库**
- [系统技术约定与设计模式](./SYSTEM_PATTERNS.md) — 状态管理、接口请求、样式与多窗口架构规范
- [高频踩坑与错题本](./PITFALLS.md) — **编码与 Review 前必读，防止重犯历史扣分项（当前已沉淀 24 条铁律）**

## 2. 核心架构与业务域速览
- **6 窗口与双轨前端架构 (Multi-Window & Dual-Channel)**：
  - `main` (`src/panel/`)：一屏整合流主面板，默认 **`420×640`**（硬底 `240×140`），包含快捷桥接条、模块化用量流（拖拽排序/显隐，`ctx.ts` 0 `export let` 域状态存储；`home_cards*.ts` 拆分且均 `<= 504` 行，含 R7 凭据表单 `home_creds_form.ts`、自定义计划 `home_custom_plans.ts` 与标题栏 `+ 添加套餐` 直达 `#btn-add-custom-plan`）、无 `data-module-id` 的版本功能速达卡 `#whats-new-card`（`updater_ctrl.ts`，互斥 `#onboarding-modal`，双底栏 `新版功能` 重开）、DreamSkin Prism 外观归位入口（`#btn-skin-menu-dreamskin` / `#btn-open-dreamskin`）、底部快捷胶囊（`网页额度`/`模型验真`/`软件`/`工具箱`）、引擎中心首次展开自动扫描（`enginesAutoScanned`）、独立首页 45 天轻趋势叶子模块（`home_trend_lite.ts`）、首次引导（`onboarding.ts` 3 选 1 + 老用户零弹窗 + 定位 B）、便携自更新横幅、代理模式保留与 Cloudflare 协议切换（`bridge_ctrl.ts`，`auto`/`http2`）、WebQuota 短 ID/密钥同步引导与清晰折叠态（`webquota_view.ts`）及声明式设置页（`settings_schema.ts`，含 `labs` 折叠分组）。
  - `ball` (`src/ball/`) & `ball-menu` (`src/ball-menu/`)：WebGL 灵动悬浮球与快捷菜单，支持 6 款灵珠着色器与边缘磁吸。
  - `approve` (`src/approve/`)：安全控制审批窗口，支持 Diff 查看与一键审批/拒绝。
  - `dashboard` (`src/dashboard/`)：独立宽屏统计大盘，包含 370 天发光热力图、趋势堆叠柱状图/K 线图、下钻明细与多格式账单导出。
  - `edgeDock` (`src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠条（默认关闭）。
  - **双轨构建隔离与懒加载**：个人版 `dist/` core **835.33 KiB**（`855,383 B`）vs 公开版 `dist-public/` core **834.08 KiB**（`854,101 B`，硬门禁 `<= 840 KiB`），另独立懒加载英文包 `a/i18n-en.js` **118.45 KiB**（`121,295 B <= 120 KiB`），公开轻量精简包 **5.850 MiB**（`6,134,056 B <= 6 MiB`）；`channel.json` 启动互校 + 分渠道报告 `ASSET_REPORT.<channel>.json`。
- **共享底座 (`src/shared/`)**：
  - `ipc.ts` / `ipc/{client,types}.ts`：唯一合法 IPC 请求门面、事件监听与完整类型定义（含 `deleteCustomApiPlan`、`check_app_update` / `apply_app_update` / `get_update_status` 与 `rollback_failed`）。
  - `i18n/{index,en}.ts`：全 6 窗口中英双语底座（`hydrateDom`、有界 `trCache`、游离节点与用户数据保护、动态加载失败回退 `zh-CN`；`i18n_parity.test.ts` 守门）。
  - `channel.ts`：全前端唯一允许读取 `__AXON_PUBLIC_DIST__` 的单点渠道真源（配合 Vite DCE 消除私有分支）。
  - `chart_core.ts`：大盘与统计视图共享的 Canvas/SVG 图表核心底座。
  - `format.ts` / `themes.ts` / `diff.ts` / `glisse_glass.ts`：格式化、磨砂变量主题、Diff 高亮与玻璃态组件底座。
- **后端 Strict DAG 引擎 (`src-tauri/src/`)**：
  - Workspace 成员：`axon-desktop`（`axon_desktop_lib` / 主程序 `Axon.exe`、`productName = "Axon"`、`identifier = "com.axon.desktop"`）及 `crates/axon-{core,media-scrub,fingerprint}`；数据目录优先 `%LOCALAPPDATA%\Axon`（向下兼容回退读取老 `LingoHub` / `LingoBall-v2`）、日志 `axon.log`、工作区规则 `.axon/`（兼容读取老 `.lingo/ignore`，安全红线双保护 `.axon` 与 `.lingo`）。
  - `bootstrap/`：应用装配、窗口事件、`loops/` 与统一 `watch` 停机总闸（`shutdown.rs`）。
  - `config/`、`state/` & `config_writer.rs`：分层配置模型（含 `hub_removed_builtin_ids` 内置服务移除墓碑与 `dreamskin-prism` 懒探测补齐迁移）、运行时状态与两档写盘（含 `update_config_deferred` 防抖落盘）。
  - `ext/{mod,real,stub}`：收口至 9 处 `private-ext` 门控边界，`env_shield` 归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间、校验下载底座、`http.rs` 四模式代理策略工厂（`Direct`/`Custom`/`System`/`Auto` + `POST` 禁自动重发）与 `exec.rs` 托管子进程计费环境变量清洗辅助函数。
  - `platform/win/`：Windows 亚克力磨砂、事件驱动低唤醒（`power.rs`）与合并通知队列（`notify.rs`）。
  - `mcp/server/` & `mcp/tools/`：6 域 21 路由 MCP HTTP 服务与权限中间件；**26 个 MCP 工具**（原 20 + 新增增效 6 件套：`code_outline`、`batch_search`、`project_bootstrap`、`edit_and_verify`、`update_progress`、`ask_user_choice`，分置 `outline.rs` / `batch_search.rs` / `workflow.rs`），`window_capture.rs` 补充并发限流/5s 超时/`IsIconic` 诊断，`fs_ops/search.rs` 补非 Git `.gitignore` 有界搜索。
  - `engines.rs` & `i18n.rs` & `updater/{mod,manifest,swap,tests}.rs`：只读引擎中心新增 `dsh-agy-bridge`（`0.4.1`）与 `agy-lab`（`1.4.6`）版本检测（`can_upgrade: false`）；`i18n.rs` 以无锁 `AtomicU8` 同步托盘 tooltip（`tray_tooltip_for_tunnel`）、通知文案与 6 窗口标题；`updater/` 实现 `Axon-releases` Ed25519 清单验签、SHA-256 与 Zip-Slip 守卫、`.old` 原子替换与启动自检回滚（含显式 `rollback_failed`，绝不触碰 `data/`，全量 **149/149** IPC ACL 覆盖）。
  - `monitor/`、`webquota/`、`security/` & `tunnel/`：`monitor/{state,persist,refresh,aggregate,quota_alerts,mod_tests}.rs`（含 5h/7d 迟滞去重水位预警 `quota_alerts.rs`、`source = 'axon'` 兼容老 `'lingoball'`）；`monitor/pushed_store.rs`（`pushed_plans.json` v2 权威存储与独立 `revocations` 墓碑）；`monitor/limits/custom_plans/{mod,ssrf_guard,protocols,creds_tx,tests}.rs`；`webquota/{client_tx,slots,relay,supervisor,mod}.rs`（AGY Lab 12 位短 ID 防碰撞、三方无损合并、`ClientApplyReport` 密钥状态机、动态 7 档解析、8084 单一配置协调器 + `/v1/models` 鉴权探活 + POST `<= 1`）；`security/approval_tests.rs`、双向撤销与非审批工作流原语 `workflow.{get,answer,cancel}` 的 `native_host.rs`（含严格 chunked 解析）/ `native_backend.rs`（`com.axon.web_bridge` / `web-bridge@axon.local` / `X-Axon-Native`），以及支持 `cloudflare_protocol`（`auto`/`http2`）、Named stderr 排空与 429 退避代次控制的 `tunnel/{cloudflare,mod}.rs`。
- **网页桥扩展（「智枢 · 网页桥」）与构建门禁 (`gemini-extension/src/`, `scripts/`)**：
  - `gemini-extension/src/overlay/`：12 个核心 ESM 模块 + `overlay.css`（黄金哈希冻结）+ `workflow_cards.js`（非审批工作流卡）+ `project_dock.js`（默认关闭/故障隔离增强栏），全量 `@ts-check` 零 `any`，导出 `mountAxonOverlay` 与 `data-axon-*` 属性，以独立 `<style data-axon-workflow-style="1">` 注入同 closed ShadowRoot；构建产物 `axon-web-bridge-{chromium,firefox}.zip`；由 `.gitattributes` 锁定 `overlay.css` 与 `bridge_overlay.js` 为 LF 并经 `build_overlay.mjs --check` 校验零漂移。
  - `gemini-extension/src/panel.js` & `src/panel/`：`panel.js` 拆解为 6 个原生 ESM 子模块（`panel_{helpers,desktop,handlers,webquota,plan_radar,enhancements}.js`；其中 `panel_enhancements.js` 「可选增强」卡默认展开并记忆折叠态 `axon_enhancements_collapsed`，但双增强开关 `axon_ext_enhancements_v1` 默认关闭），连同 `plan_{sync,binding_store,collector,parsers,radar,transport}.js`（均 `<= 537` 行）保留 `bound_plan_sites` 单串行写队列、坏记录 `previewRepair()`/`applyRepair()` 版本校验修复、只读预览→落盘→推送与双向撤销回执。
  - `scripts/` & CI：包名 `"name": "axon"`、版本号 SSOT `2.4.1`（`check_version_ssot.mjs`）、`scripts/cf-worker/worker.js`（MIT 加固固定域名隧道中转模板）、`build_update_manifest.mjs`（Ed25519 更新清单构建与校验）、单一二进制隐私深扫并集真源（`scan_binary_privacy.mjs`）、公开版发布流（`release_public.mjs`）、**6 MiB** 硬门禁（`lite_size_policy.mjs`）、同卷暂存原子提升打包（`package_release.mjs`，`APP_FOLDER_NAME = '智枢'`）、分渠道包体报告（`check_release_bundle.mjs` → `ASSET_REPORT.<channel>.json`，含 `coreBytes` 与 `lazyLocaleBytes` 双预算门禁）与跨平台 CI `pnpm install --frozen-lockfile` 规范。
