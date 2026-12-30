# 项目架构与知识图谱总索引（Wiki Index）

> 本目录由 **Swarm Forge** 维护：`_generated/` 为 AST 脚本确定性提取，其余文档为迭代过程中持续增量编译的语义词条。

## 1. 结构与复用必查索引
- [组件变体与 Hooks 清单](./_generated/COMPONENT_INDEX.md) — **新建任何组件/Hook 前必查**
- [模块依赖图谱与爆炸半径](./_generated/MODULE_GRAPH.md) — **跨模块改动与定位实现必查**
- [交互式可视化架构看板](./_generated/graph-viewer.html) — **面向人类：浏览器直接打开查看 L1 模块拓扑 / L2 爆炸半径 / L3 组件变体库**
- [系统技术约定与设计模式](./SYSTEM_PATTERNS.md) — 状态管理、接口请求、样式与多窗口架构规范
- [高频踩坑与错题本](./PITFALLS.md) — **编码与 Review 前必读，防止重犯历史扣分项（当前已沉淀 25 条铁律）**

## 2. 核心架构与业务域速览
- **6 窗口与双轨前端架构 (Multi-Window & Dual-Channel)**：
  - `main` (`src/panel/`)：一屏整合流主面板，默认 **`420×640`**（硬底 `240×140`），包含快捷桥接条、模块化用量流（拖拽排序/显隐，`ctx.ts` 0 `export let` 域状态存储；`home_cards*.ts` 拆分且均 `<= 504` 行，含 R7 凭据表单 `home_creds_form.ts`、自定义计划 `home_custom_plans.ts` 与标题栏 `+ 添加套餐` 直达 `#btn-add-custom-plan`）、无 `data-module-id` 的版本功能速达卡 `#whats-new-card`（`updater_ctrl.ts`，互斥 `#onboarding-modal`，双底栏 `新版功能` 重开）、DreamSkin Prism 外观归位入口（`#btn-skin-menu-dreamskin` / `#btn-open-dreamskin`）、底部快捷胶囊（`网页额度`/`模型验真`/`软件`/`工具箱`）、引擎中心首次展开自动扫描（`enginesAutoScanned`）、独立首页 45 天轻趋势叶子模块（`home_trend_lite.ts`）、首次引导（`onboarding.ts` 3 选 1 + 老用户零弹窗 + 定位 B）、便携自更新横幅、代理模式保留与 Cloudflare 协议切换（`bridge_ctrl.ts`，`auto`/`http2`）、WebQuota 人话排障卡 + 异步打工子代理任务卡（四态 + 3 连败熔断与一键恢复，独立 `delegateHost` 不扰 R7 焦点，`webquota_view.ts`）、面板视图轻过渡动效（`motion.ts` 180ms 尊 Reduced Motion）及声明式设置页（`settings_schema.ts`，含 `labs` 折叠分组）。
  - `ball` (`src/ball/`) & `ball-menu` (`src/ball-menu/`)：WebGL 灵动悬浮球与快捷菜单，支持 6 款灵珠着色器与边缘磁吸。
  - `approve` (`src/approve/`)：安全控制审批窗口，接入 `diff_view.{ts,css}` 多文件折叠 Diff（`+N/-M` 芯片、左右行号槽、四态降级与 Unicode `Cc/Cf/Zl/Zp` 双向格式字符高亮强制展开警示），`#btn-full-auto` 严守 `.b1` 次级态。
  - `dashboard` (`src/dashboard/`)：独立宽屏统计大盘，包含 370 天发光热力图、趋势堆叠柱状图/K 线图、下钻明细与多格式账单导出。
  - `edgeDock` (`src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠条（默认关闭）。
  - **双轨构建隔离与懒加载**：公开版 `dist-public/` v2.5.0 实测 core **862.80 KiB**（`883,509 B`，硬门禁 `<= 1,200 KiB` / `1,228,800 B`）+ 独立懒加载英文包 `a/i18n-en.js` **125.12 KiB**（`128,125 B`，硬门禁 `<= 180 KiB` / `184,320 B`），公开轻量精简 ZIP 硬门禁 **`<= 6 MiB`（`6,291,456 B`）**（个人版 `dist/` 仍沿用同一门禁上限，旧 `ASSET_REPORT.private.json` 基线为 v2.4.1 `856,421 B`）；`channel.json` 启动互校 + 分渠道报告 `ASSET_REPORT.<channel>.json`。
- **共享底座 (`src/shared/`)**：
  - `ipc.ts` / `ipc/{client,types}.ts`：唯一合法 IPC 请求门面、事件监听与完整类型定义（含 `deleteCustomApiPlan`、`check_app_update` / `apply_app_update` / `get_update_status`、`rollback_failed`，以及 v2.5.0 新增 7 个异步打工/Worktree 沙盒 IPC）。
  - `i18n/{index,en}.ts`：全 6 窗口中英双语底座（`hydrateDom`、有界 `trCache`、游离节点与用户数据保护、动态加载失败回退 `zh-CN`；`i18n_parity.test.ts` 守门）。
  - `channel.ts`：全前端唯一允许读取 `__AXON_PUBLIC_DIST__` 的单点渠道真源（配合 Vite DCE 消除私有分支）。
  - `chart_core.ts`：大盘与统计视图共享的 Canvas/SVG 图表核心底座。
  - `diff_view.{ts,css}` / `conn_diagnostic.ts` / `motion.ts`：源自 `rein1t/agy-agent-team`（MIT）适配的多文件 Diff 视图、人话排障与重试文案、遵守 `prefers-reduced-motion` 的轻位移淡入过渡底座。
  - `format.ts` / `themes.ts` / `diff.ts` / `glisse_glass.ts`：格式化、磨砂变量主题、Diff 基础解析与玻璃态组件底座。
- **后端 Strict DAG 引擎 (`src-tauri/src/`)**：
  - Workspace 成员：`axon-desktop`（`axon_desktop_lib` / 主程序 `Axon.exe`、`productName = "Axon"`、`identifier = "com.axon.desktop"`）及 `crates/axon-{core,media-scrub,fingerprint}`；数据目录优先 `%LOCALAPPDATA%\Axon`（向下兼容回退读取老 `LingoHub` / `LingoBall-v2`）、日志 `axon.log`、工作区规则 `.axon/`（兼容读取老 `.lingo/ignore`，安全红线双保护 `.axon` 与 `.lingo`）。
  - `bootstrap/`：应用装配、窗口事件、`loops/` 与统一 `watch` 停机总闸（`shutdown.rs`）。
  - `config/`、`state/` & `config_writer.rs`：分层配置模型（含 `hub_removed_builtin_ids` 内置服务移除墓碑与 `dreamskin-prism` 懒探测补齐迁移）、运行时状态与两档写盘（含 `update_config_deferred` 防抖落盘）。
  - `ext/{mod,real,stub}`：收口至 9 处 `private-ext` 门控边界，`env_shield` 归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间、校验下载底座、`http.rs` 四模式代理策略工厂（`Direct`/`Custom`/`System`/`Auto` + `POST` 禁自动重发）与 `exec.rs` 托管子进程计费环境变量清洗辅助函数。
  - `platform/win/`：Windows 亚克力磨砂、事件驱动低唤醒（`power.rs`）与合并通知队列（`notify.rs`）。
  - `mcp/server/` & `mcp/tools/`：6 域 21 路由 MCP HTTP 服务与权限中间件；**31 个 MCP 工具**（原 20 + 增效 6 件套 `outline.rs` / `batch_search.rs` / `workflow.rs` + v2.5.0 生态融合 5 工具：`gemini_dispatch`、`gemini_followup`、`gemini_status`、`gemini_cancel`、`worktree_sandbox`，分置 `delegate_gemini.rs` / `worktree_sandbox.rs`），全量经 `schema_clean.rs` 清洗 `input_schema`（禁改/伪造 `annotations`），`batch_search.rs` 与 `worktree_sandbox.rs` 共用 18 项 `SAFE_GIT_FLAGS` + 清空 `GIT_*` 环境；`window_capture.rs` 补充并发限流/5s 超时/`IsIconic` 诊断，`fs_ops/search.rs` 补非 Git `.gitignore` 有界搜索。
  - `engines.rs`、`hub/services.rs`、`i18n.rs` & `updater/{mod,manifest,swap,tests}.rs`：只读引擎中心新增 `dsh-agy-bridge`（`0.4.1`）、`agy-lab`（`1.4.6`）与跨平台只读 `agy-agent-team`（`1.4.0`，`can_upgrade: false`，零 Node 打包）检测；`i18n.rs` 以无锁 `AtomicU8` 同步托盘 tooltip（`tray_tooltip_for_tunnel`）、通知文案与 6 窗口标题；`updater/` 实现 `Axon-releases` Ed25519 清单验签、SHA-256 与 Zip-Slip 守卫、`.old` 原子替换与启动自检回滚（含显式 `rollback_failed`，绝不触碰 `data/`，全量 **156/156** IPC ACL 覆盖）。
  - `commands/delegate.rs`、`monitor/`、`webquota/`、`security/` & `tunnel/`：`commands/delegate.rs` 暴露异步打工与 Worktree 沙盒 7 个 IPC；`monitor/{state,persist,refresh,aggregate,quota_alerts,mod_tests}.rs`（含 5h/7d 迟滞去重水位预警 `quota_alerts.rs`、`source = 'axon'` 兼容老 `'lingoball'`）；`monitor/pushed_store.rs`（`pushed_plans.json` v2 权威存储与独立 `revocations` 墓碑）；`monitor/limits/custom_plans/{mod,ssrf_guard,protocols,creds_tx,tests}.rs`（`ssrf_guard.rs` 增三轮 URL 解码防凭据偷运）；`webquota/{client_tx,slots,relay,supervisor,mod}.rs`（AGY Lab 12 位短 ID 防碰撞、三方无损合并、`ClientApplyReport` 密钥状态机、动态 7 档解析、8084 单一配置协调器 + `/v1/models` 鉴权探活 + POST `<= 1`）；`security/{approval_tests,cmd_guard}.rs`（`cmd_guard.rs` 拦 `git branch`/`tag` 显式写标志）、双向撤销与非审批工作流原语 `workflow.{get,answer,cancel}` 的 `native_host.rs`（含严格 chunked 解析）/ `native_backend.rs`（`com.axon.web_bridge` / `web-bridge@axon.local` / `X-Axon-Native`），以及支持 `cloudflare_protocol`（`auto`/`http2`）、Named stderr 排空与 429 退避代次控制的 `tunnel/{cloudflare,mod}.rs`。
- **网页桥扩展（「智枢 · 网页桥」）与构建门禁 (`gemini-extension/src/`, `scripts/`)**：
  - `gemini-extension/src/overlay/`：12 个核心 ESM 模块 + `overlay.css`（黄金哈希冻结）+ `workflow_cards.js`（非审批工作流卡）+ `project_dock.js`（默认关闭/故障隔离增强栏），全量 `@ts-check` 零 `any`，导出 `mountAxonOverlay` 与 `data-axon-*` 属性，以独立 `<style data-axon-workflow-style="1">` 注入同 closed ShadowRoot；构建产物 `axon-web-bridge-{chromium,firefox}.zip`；由 `.gitattributes` 锁定 `overlay.css` 与 `bridge_overlay.js` 为 LF 并经 `build_overlay.mjs --check` 校验零漂移。
  - `gemini-extension/src/panel.js` & `src/panel/`：`panel.js` 拆解为 6 个原生 ESM 子模块（`panel_{helpers,desktop,handlers,webquota,plan_radar,enhancements}.js`；其中 `panel_enhancements.js` 「可选增强」卡默认展开并记忆折叠态 `axon_enhancements_collapsed`，但双增强开关 `axon_ext_enhancements_v1` 默认关闭），连同 `plan_{sync,binding_store,collector,parsers,radar,transport}.js`（均 `<= 537` 行）保留 `bound_plan_sites` 单串行写队列、坏记录 `previewRepair()`/`applyRepair()` 版本校验修复、只读预览→落盘→推送与双向撤销回执。
  - `scripts/` & CI：包名 `"name": "axon"`、版本号 SSOT `2.5.0`（`check_version_ssot.mjs`）、`THIRD_PARTY_NOTICES.md` §16 `rein1t/agy-agent-team`（`v1.4.0`, MIT）& §17 `hejingzhouai/geminidock`（`v1.4.5`, MIT）、`scripts/cf-worker/worker.js`（MIT 加固固定域名隧道中转模板）、`build_update_manifest.mjs`（Ed25519 更新清单构建与校验）、单一二进制隐私深扫并集真源（`scan_binary_privacy.mjs`）、公开版发布流（`release_public.mjs`）、**6 MiB** 硬门禁（`lite_size_policy.mjs`）、同卷暂存原子提升打包（`package_release.mjs`，`APP_FOLDER_NAME = '智枢'`）、分渠道包体报告（`check_release_bundle.mjs` → `ASSET_REPORT.<channel>.json`，含 `coreBytes <= 1,200 KiB` 与 `lazyLocaleBytes <= 180 KiB` 双预算门禁）与跨平台 CI `pnpm install --frozen-lockfile` 规范。
