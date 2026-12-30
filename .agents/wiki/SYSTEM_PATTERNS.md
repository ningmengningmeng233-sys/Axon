# 系统技术约定与复用模式（System Patterns）

> 本文件维护 **智枢 · Axon**（`package.json` `"name": "axon"`、主程序 `Axon.exe` / `Axon`）项目的架构惯例、状态流转与扩展规范，由 `wiki` 持续增量编译维护，严禁流水账。

## 1. 技术栈与目录分层职责

- **技术底座与双轨物理隔离**：
  - 版本号单一真源（SSOT **`2.5.0`**）：通过 `scripts/check_version_ssot.mjs` 校验全仓版本、`package.name = "axon"`、`productName = "Axon"` 及 `axon-{core,fingerprint,media-scrub}` 一致，公开版发布由 `scripts/release_public.mjs` 驱动。
  - 后端：Rust + Tauri v2 (`src-tauri/`) Strict DAG 分层架构，管理 Windows 底层材质、全局快捷键、进程隔离、加密凭据、`tokscale` 监控聚合与隧道自动重连。
  - 前端：Vite 6 + TypeScript 5.8+（原生 ESM，零重量框架运行时）。v2.5.0 公开版 `dist-public/` 实测 core **862.80 KiB**（`883,509 B`），双渠道 core 硬门禁放宽至 **`<= 1,200 KiB` / `1,228,800 B`**；英文词典按懒加载 chunk `a/i18n-en.js` 独立隔离（公开版实测 **125.12 KiB** / `128,125 B`，硬门禁放宽至 **`<= 180 KiB` / `184,320 B`**）；个人版 `dist/` `ASSET_REPORT.private.json` 暂留 v2.4.1 基线 `856,421 B`（待个人版重新构建刷新）。两者均生成 `channel.json` 在启动期与后端互校；`scripts/check_release_bundle.mjs` 默认按渠道独立输出 `release-dist/ASSET_REPORT.<channel>.json`（含 `coreBytes` 与 `lazyLocaleBytes`）。`scripts/measure_fusion.mjs` 同步 `HARD.dist: 1228800` 并保留历史 `HARD.zip: 5242880` 严限；CI（`release.yml` 与 `build-mac.yml`）统一使用 `pnpm install --frozen-lockfile`；发布命名 `APP_FOLDER_NAME = '智枢'`；Windows 轻量精简版 ZIP 硬门禁严守 **6 MiB**（`6,291,456 B`，见 `scripts/lite_size_policy.mjs`），公开版禁超限例外（屏蔽 `--allow-l3-size`），打包走同卷暂存原子提升并最后写 `SHA256SUMS.txt`。
  - 核心共享层与模块拆分：`src/shared/`（`ipc.ts` + `ipc/{client,types}.ts`、`channel.ts` 单点读取 `__AXON_PUBLIC_DIST__`、`i18n/{index,en}.ts` 双语底座、`format.ts`、`themes.ts`、`diff.ts`、`chart_core.ts`，以及 v2.5.0 适配自 `rein1t/agy-agent-team` MIT 的 `diff_view.{ts,css}`、`motion.ts`、`conn_diagnostic.ts`）；`src/shared/brand_guard.ts` 校验 `['智枢']`；`localStorage` 统一 `axon.v2.*` 前缀。`src/panel/ctx.ts` 收拢为域状态存储（**0 `export let`**）；首页卡片拆为 `home_cards.ts` + `home_cards_{limits,order,render,sessions}.ts` + `home_creds_form.ts` + `home_custom_plans.ts`（均 `<= 504` 行，`home_cards_render.ts` 504 行），`#card-limits` 标题栏提供 `+ 添加套餐`（`#btn-add-custom-plan`）直达 `openCustomPlanForm()` 并展开定位 `#custom-plans-section`；首页顶部挂载无 `data-module-id` 的 `#whats-new-card` 版本功能速达卡（`updater_ctrl.ts`，`axon.whatsNewSeen`、动态解析版本号、`MutationObserver` 互斥 `#onboarding-modal` 并在 `disposeUpdaterUi` 断开，设置双底栏 `#sidebar-link-whats-new` / `#link-whats-new` 支持重开）；底部快捷胶囊重排为 `网页额度`、`模型验真`（`#btn-quick-fingerprint` → `openDashboard('fingerprint')`）、`软件`、`工具箱`，`subview_router.ts` 的 `ensureEnginesCenter` 以 `enginesAutoScanned` 仅首次自动触发扫描；DreamSkin Prism 归位至外观/皮肤菜单（`appearance_ctrl.ts::openDreamSkinPrism()` 挂 `#btn-skin-menu-dreamskin` 与 `settings_schema.ts` `appearance` 组 `#btn-open-dreamskin`，失败 toast 并跳 `hub('apps')`，双渠道副标题与引导同步提及）；`webquota_view.ts` 折叠态去除 `.is-collapsed` 半透 `opacity:.72`，文案统一为「浏览器 Gemini 会员转本地 API」+「去开启 ›」，并新增 `.wq-diag-card` 人话排障卡与独立常驻 `delegateHost`（「异步打工子代理」任务卡）；`src/panel/main.ts` 接入 `observeViewStageTransitions(shell)` 面板视图过渡；首次引导见 `src/panel/onboarding.ts`（3 选 1 + 老用户零弹窗 + 定位 B `中文用户的 AI 额度总管 + 本地安全连接器`），设置页 `settings_schema.ts` 将高级/实验能力收口至默认折叠的 `labs` 分组，首页 45 天走势保留叶子模块 `home_trend_lite.ts`。
- **后端 Strict DAG 分层（`src-tauri/src/`，Workspace：`axon-desktop` / `axon_desktop_lib` / `Axon.exe` + `crates/axon-{core,media-scrub,fingerprint}`）**：
  - `bootstrap/`：启动装配、窗口事件、`loops/` 与统一 `tokio::sync::watch` 停机总闸（`shutdown.rs`）。
  - `config/` & `state/` & `config_writer.rs`：配置模型与路径拆分子模块（`model.rs`、`paths.rs`、`persist.rs`、`subconfigs.rs`、`secrets_iface.rs`），搭配两档写盘策略；`AppConfig.hub_removed_builtin_ids`（`#[serde(default)]`）记录用户移除的内置服务墓碑（`model.rs::sync_hub_removed_builtin_ids` 仅追踪 `default_hub_services()` 中非 `builtin_mcp` 条目，在 `commands/hub.rs::save_hub_services` 覆盖前同步去重/重加清除），`persist.rs::migrate_builtin_hub_services` 仅在缺失 `"dreamskin-prism"` 且无墓碑时懒探测补齐并落盘，防已移除项复活；非便携数据目录优先 `%LOCALAPPDATA%\Axon`（无新数据时向下兼容回退读取老 `LingoHub` / `LingoBall-v2`），日志 `axon.log`（兼容回退 `lingohub.log`），macOS/Linux Keyring service 为 `"com.axon.desktop"`，审批测试/运行覆盖环境变量使用 `AXON_APPROVAL_{PARK,REMIND,PASS_TTL}_MS`。
  - `ext/{mod,real,stub}`：私有扩展收口至 **9 处** `private-ext` 特征门控边界；`env_shield` 整体归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间源、`.part` 流式校验下载底座与 `http.rs` 四模式代理策略工厂。
  - `platform/win/`：事件驱动低唤醒（`power.rs`）、合并通知队列（`notify.rs`）与三态窗口/磁吸控制。
  - `mcp/server/` & `mcp/tools/`：HTTP 服务模块化为 `routes_mcp.rs`、`routes_files.rs`、`routes_oauth.rs`、`routes_pinky.rs` 与 `middleware.rs`（**6 域 21 路由**）；工具层扩展至 **31 个 MCP 工具**（见第 10–11 节），搭配 `schema_clean.rs` 清洗、`window_capture.rs` 并发限流与 `fs_ops/search.rs` 非 Git `.gitignore` 有界搜索。
  - `commands/delegate.rs`、`monitor/`、`security/` & `engines.rs` / `hub/services.rs`：监控引擎拆分为 `monitor/{state,persist,refresh,aggregate,quota_alerts,mod_tests}.rs`；自定义外部探针拆分为 `monitor/limits/custom_plans/{mod,ssrf_guard,protocols,creds_tx,tests}.rs`（`ssrf_guard.rs` 含三轮 URL 解码凭据拦截）；审批与命令守卫含 `security/{approval_tests,cmd_guard}.rs`；`engines.rs` 与 `hub/services.rs` 提供只读生态组件版本检测（`dsh-agy-bridge`、`agy-lab` 及 `agy-agent-team`）。
  - `i18n.rs` & `updater/` & `tunnel/`：`i18n.rs` 使用无锁 `AtomicU8` 存储语言态，统一驱动 `tray_tooltip_for_tunnel`、`window_title`（懒建子窗即时应用）与合并通知文案；`updater/{mod,manifest,swap,tests}.rs` 负责便携自更新，全量 **156/156** IPC 命令均绑定显式 `AllowWin` 策略；`tunnel/cloudflare.rs` 支持 `cloudflare_protocol`（默认 `auto` / 可选 `http2`）与 Named stderr 独立线程持续排空，`tunnel/mod.rs` 实现 429 `Retry-After` 有界退避与 `generation` 原子代次所有权。
- **多窗口架构（6 窗口 Entry Points）**：
  1. `main` (`index.html` + `src/panel/`)：一屏整合流主面板（默认 **`420×640`**、硬底 `240×140`，基准与 `platform/mod.rs`、`platform/win/popup.rs` 同步），包含快捷桥接条、模块化用量流（拖拽排序/显隐）与设置页。
  2. `ball` (`ball.html` + `src/ball/`)：桌面悬浮灵珠（WebGL / Canvas 动画 + 边缘停靠），默认常驻。
  3. `ball-menu` (`ball-menu.html` + `src/ball-menu/`)：悬浮球快捷菜单（`256×224`，按渠道过滤可用服务入口）。
  4. `approve` (`approve.html` + `src/approve/`)：安全审查与危险指令/写操作审批弹窗。
  5. `dashboard` (`dashboard.html` + `src/dashboard/`)：独立宽屏统计大盘（KPI 带、370 天发光热力图、堆叠柱状图 / K 线图、下钻明细与账单导出）。
  6. `edgeDock` (`edge-dock.html` + `src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠胶囊（默认关闭的可选组件）。

## 2. 状态流转与 IPC 请求约定

- **IPC 通信唯一收拢**：所有与后端的通信必须通过 `src/shared/ipc.ts` 导出的 `ipc` 对象与 `listenEvent`，严禁在业务组件中直接引入 `@tauri-apps/api/core` 的裸 `invoke`。`delete_custom_api_plan` 保持原命令名与 `MainOnly` 权限，前端经 `ipc.deleteCustomApiPlan(planId, opts?)` 透传可选 `source` / `bindingId` 实现来源隔离（旧单参仅唯一匹配时执行，歧义明确报错）。v2.5.0 新增 7 个异步打工/Worktree IPC：`list_delegate_tasks`、`cancel_delegate_task(taskId)`、`reset_delegate_circuit`、`list_worktree_sandboxes`、`preview_worktree_merge(sandboxId)` 为 `AllowWin::MainOrDash`，`apply_worktree_merge(sandboxId, confirmationId)` 与 `discard_worktree_sandbox(sandboxId)` 为 `AllowWin::MainOnly`。
- **面板刷新保焦点约定（R7）**：`src/panel/home_cards.ts` / `home_creds_form.ts` 对 `#limit-creds-list` 状态徽标与展开表单解耦——`#settings-drawer` 隐藏时置脏标记 `credsDirty` 延迟渲染（附 `MutationObserver` 打开即刷并纳入 `disposeHome`），可见时监控刷新仅就地更新 `.limit-status-tag`，严禁对已展开凭据输入框整块调用 `replaceChildren()`；密码草稿严禁写入 `localStorage` / `sessionStorage` / 日志，取消/折叠/保存时立即清空。
- **配置持久化与向下兼容**：
  - 后端 `AppConfig` 的所有新增字段必须标记 `#[serde(default = "...")]`，确保旧版本 `config.json` 能够无损平滑升级；监控/分析字段统一使用 `source = 'axon'`、`axon_saved_tokens` / `axon_calls`（Rust 反序列化通过 `#[serde(alias = "lingoball_*")]` 与旧 `'lingoball'` 映射向下兼容读取老 JSON 缓存）。
  - 窗口尺寸与位置变动等高频配置更新严禁在 UI 回调中同步持全局锁写盘，统一走 `update_config_deferred`（**400ms 尾缘防抖 + `spawn_blocking` + 退出 `flush`**），并严守锁序 `workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config`。
- **实时事件规范（`TAURI_EVENTS`）**：
  - `axon://appearance-updated`：外观参数（透明度、预设、模糊度、壁纸）全窗广播更新。
  - `axon://monitor-updated`：用量快照与额度刷新事件广播。
  - `axon://dashboard-tab`：多窗口联动直接定位到统计大盘指定 Tab。
  - `axon://open-settings` & `axon://remote-config-updated`：跨窗打开设置页与远端配置变更通知。
  - `workspace://changed`：载荷为 `string` 类型的 `workspace_id`（十六进制摘要），前端通过 `resolveWorkspaceLabel` 转换为人类可读名称。

## 3. UI 规范与视觉体系

- **磨砂与三态窗口（Windows Glass）**：
  - 支持 `topmost`（置顶）、`normal`（普通）、`desktop`（贴桌面壁纸）三态切换。
  - 局部透明悬浮挂件（如 `ball`、`edge-dock`）休眠时必须收缩物理 HWND 尺寸，禁止对全窗调用亚克力磨砂，防止吞噬桌面点击事件。
- **主题与样式扩展（`src/shared/themes.ts`）**：
  - 基于 CSS 变量（`--glass-bg`, `--glass-blur`, `--accent-color`, `--text-primary` 等）。
  - 内置 `smoked-glass`（烟熏玻璃）、`cyberpunk` 等预设，支持一键切换汇率符号（`¥` / `$`）与平滑 UI 缩放（70%~160%）。
- **极端态与四态保证**：
  - 所有展示长文本、路径、模型名的区域必须应用 `.truncate-ellipsis` 并配置原生 `title` 或自定义 Tooltip。
  - 必须完整处理 `Loading`、`Empty`（引导导入/扫描）、`Offline / Degraded`（保留旧缓存并带离线标签）、`Normal` 四态。

## 4. 增量开发红线（Never Violate）

1. **类型零容忍**：全仓严禁使用 `any`、`@ts-ignore`、裸 `as` 强转；若涉及 Node 原生环境单测，必须在 `src/shared/node-builtins.d.ts` 提供零 `any` 的环境声明。
2. **零留白与未完成代码**：严禁提交包含 `TODO`、`FIXME`、`unimplemented!()` 或 `todo!()` 的代码进仓库。
3. **体积与安全红线**：严禁将二进制文件（如 `tokscale.exe`、`gemini-web2api-go.exe`）或 `tools/wm-verify/dist/` 产物提交进 git 或塞入 **6 MiB** 轻量精简版 ZIP；严禁明文存储凭据，所有敏感 Token 必须走 DPAPI / macOS Keychain 加密，Cookie 与四把 `webquota_*` 密钥禁止写入日志与诊断摘要。

## 5. `webquota` 网页额度中继约定

- **分层结构**（`src-tauri/src/webquota/`）：
  - `gateway_bin.rs`：复用 `monitor/tokscale.rs::download_verified_binary`（`.part` 流式下载 + SHA-256 校验 + Unix `0o755` + macOS `xattr -d com.apple.quarantine`），按 `<exe_dir>/bin/` → `<data_dir>/bin/` → `$PATH` 定位。
  - `discovery.rs` & `supervisor.rs`：8084 外部网关无 `/health`，探活统一走限时、限体（`<= 1 MiB`）且校验 `data` 数组的鉴权 `GET /v1/models`（`probe_gateway_models_authenticated`，401/403 标 `NonRetryable` 停止无限重启）。启用 `reuse_existing` 时若外部中继健康则走 `StackPlan::ReuseExternalRelay`（硬拦截无权限 `/admin/api/*` 管理写入）；否则走 `StackPlan::OwnGateway`。子进程（Windows `CREATE_NO_WINDOW`，`kill_on_drop(true)`，Unix `webquota/` `0o700` 与 `gemini.db` `0o600`）由单一配置协调器（`webquota/mod.rs` + `supervisor.rs`）持锁管理：按 `(instance_id, epoch, role, seq)` 拒旧代/重复事件，先读后写最多 1 次，回读+回环全过才发布路由；看门狗按 `10s -> 30s -> 60s -> 120s` 指数退避，代理重置具备 3s 去抖。
  - `relay.rs` & `normalize.rs`：本地监听严格绑定 `127.0.0.1` 并拒绝携带转发头的请求（401）；单发客户端禁代理/禁重定向，非幂等业务 `POST` 严禁在 `502`（含 `proxy_unavailable`）、超时、网络异常或重定向后重发（严格 **`POST <= 1`**），响应头刷出后立即锁定；远程路径 `/webquota/{key}[/{*rest}]` 默认关闭，受 `check_host_and_cors`、`is_kill_switched`、Cloudflare 匿名隧道拒止与速率限制保护，未启用/受阻/密钥不匹配统一返回 `404`。
  - `session.rs` & `usage.rs` & `connect.rs` & `client_tx.rs` & `slots.rs`：仅保留 `google.com` 域且校验 `__Secure-1PSID`；用量按 `日期 + 模型` 5s 节流落盘 `webquota_usage.json` 并合并进 `MonitorEngine`（`client_id = "webquota"`, `cost_usd = 0.0`）。面向 AGY Lab v1.4.6 的写入须原子创建 `.bak-axon-*` 备份（兼容老 `.bak-lingohub-*` / `.lingohub-meta.json`）：① `derive_short_id12` + `derive_non_colliding_managed_id` 加盐确保新增模型 12 位短 ID 互异且避开旧固定前缀；② `slots.rs::parse_slot_key` 跳过 `officialSlots` 并动态解析 **7 档推理**（`-none`/`-minimal`/`-low`/`-medium`/`-high`/`-xhigh`/`-max`）、2 档速度（`-ultrafast`/`-fast`）与任意 `--window<N>`，未知键原样保留；③ `client_tx.rs` 三方合并以现行对象为基座无损保留 `safeStorage` 密文与未知字段（Lab 禁写新明文 `apiKey`），持锁后复核两文件 SHA-256 拦截漂移零写入；④ `ClientApplyReport` / `ClientTargetStatus` 状态机输出 `needs_safe_storage_key_sync`、`key_binding_state` 与 `short_id_collision_detected`，驱动前端 `webquota_view.ts` 提示用户粘贴本地密钥或重新保存。

## 6. `full_auto` 一键全自动审批约定

- **配置与开关互斥**（`src-tauri/src/config.rs`, `security/approval.rs`, `lib.rs`）：
  - `WorkspaceSafetyPolicy.full_auto` 默认 `false`（`#[serde(default)]`）；当 `pol.read_only == true` 时禁止开启 `full_auto`；关闭 `trusted_auto_approve`（`revoke_workspace_trust`）必须联动清除 `full_auto`。
- **绝对红线不可豁免**（`ApprovalGate::is_absolute_redline`）：
  - 仅 `Command(RiskLevel::Red)`、`OAuthPairing`、`PhoneSensitive`、`WindowScreenshot` 以及 `RiskLevel::Red` / `.axon`（及兼容旧 `.lingo`） / `.git/hooks` 目标路径属于绝对红线，在 `full_auto` 下仍强制弹窗；工作区规则目录升级为 `.axon/`（`.axon/ignore` / `.axon/rules.md` 向下兼容读取老 `.lingo/{ignore,rules.md}`，`cmd_guard` 敏感外部路径同时保护 `axon`/`lingohub`/`lingoball` AppData）；其余常规文件写删移、工作区脚本与 `Yellow`/`Green` 命令静默放行并立即排空待审队列。
- **审批窗视觉秩序**（`approve.html`, `src/approve/main.ts`）：
  - `#btn-full-auto`（「以后全自动（别再问我）」）使用次级玻璃样式 `.b1`，严格保留 `.b2`（「同意这一次」）作为唯一实心主按钮，仅在非编辑命令且非绝对红线时显示。

## 7. 网页桥扩展（「智枢 · 网页桥」）规范（`gemini-extension/src/`）

- **Overlay 模块边界、工作流卡与 LF 锁定**：核心拆分为 **12 个 ESM 模块** + `overlay.css` + `overlay.d.ts`，全量开启 `@ts-check` 且保持零 `any`；英文品牌为 `Axon Web Bridge`，构建产物为 `axon-web-bridge-{chromium,firefox}.zip`（独立分享包名保持 `智枢-网页桥扩展.zip`），导出 `mountAxonOverlay` 并使用 `data-axon-*` DOM 属性。`overlay.css` 黄金 SHA-256 冻结不变，新增样式通过独立 `<style data-axon-workflow-style="1">` 注入同 closed ShadowRoot；新增 `workflow_cards.js`（单调 `seq` 合并、`<= 12` 步折叠进度卡、「非审批 · 仅偏好选择」标识、严格 `event.isTrusted` 与防双击）及默认双关/故障隔离的 `project_dock.js`（存储键 `axon_ext_enhancements_v1`，独立 try/catch、子树限频 `MutationObserver`、严禁触碰任何确认/授权按钮）。`bridge_overlay.js` 为包含 **14 个命名导出** 与 **3 个外部单例** 的 ESM 产物；`.gitattributes` 锁定 `overlay.css` 与 `bridge_overlay.js` 为 `text eol=lf`，修改 `src/overlay/*.js` 后必须运行 `node gemini-extension/build_overlay.mjs --check`（已接入 `npm test`）。
- **`panel.js` 6 模块拆解与站点绑定串行存储**：`src/panel.js` 拆解为 **6 个原生 ESM 子模块**（`src/panel/panel_{helpers,desktop,handlers,webquota,plan_radar,enhancements}.js`，已纳入 `build.mjs` `RUNTIME_FILES`）。其中 `panel_enhancements.js` 「可选增强」卡默认展开（仅 `localStorage['axon_enhancements_collapsed'] === '1'` 时收起，保障 `#plan-sync-card` 默认可见），但两项增强开关（`axon_ext_enhancements_v1`）保持默认关闭。`plan_*.js` 按职责拆分为 `plan_sync.js`、`plan_binding_store.js`、`plan_collector.js`、`plan_parsers.js`、`plan_radar.js`（537 行）与 `plan_transport.js`（全部 `<= 537` 行）。所有 `bound_plan_sites` 变更必须经单一串行队列执行；遇结构损坏或重复项抛 `corrupted_store` 并停止修改（严禁读错置空静默丢数据）。仅暴露 `previewRepair()` 与 `applyRepair({ version, mode })`。首次绑定拆为「只读采集预览 → 确认落盘绑定 → 再推送」防孤儿推送；`panel.js` 在同步用户手势内调用 `permissions.request`，移除单站权限后二次 `hasSingleOriginPermission` 复核。

## 8. 网页推送权威存储、双向撤销与四模式代理策略

- **权威存储与先写后推（`src-tauri/src/monitor/pushed_store.rs`）**：`pushed_plans.json`（v2）是网页桥推送卡片与撤销墓碑的唯一权威源（`monitor_cache.json` 仅为派生展示缓存，严禁隐式迁移复活）；`PushedStoreLoadState` 严格区分 6 类边界态 + 正常非空 v2 态（`NotCreated` / `ValidEmpty` / `LoadedV2` / `LegacyV1` / `UnknownFutureVersion` 只读隔离 / `Corrupted` 保留原文件告警 / `IoError` 暂停写入）。串行提交器必须先 `write_atomic` 成功（传播 `Result`）再推进内存版本与状态；非 `is_writable()` 态绝不覆写。四条刷新路径（`commands/monitor.rs` 3 处 + `bootstrap/loops/monitor.rs`）统一剥离陈旧 `browser_push` 条目，仅按权威源投影。
- **来源隔离与双向撤销墓碑（`native_host.rs` / `native_backend.rs`）**：活动网页卡片上限 **32 条**，独立 `revocations` 墓碑表不参与 32 条淘汰。Native Messaging 宿主名统一为 **`com.axon.web_bridge`**、Firefox Gecko ID 为 **`web-bridge@axon.local`**、控制面鉴权头为 **`X-Axon-Native`**（向下兼容识别老 `com.lingohub.gemini_host` / `gemini-companion@lingohub.local` 与旧 `LingoHub/native_host/registrations.json` 注册记录）。通过 `capabilities.plan_sync_v2`、`plan_revocations`、`plan_sync.push`（`binding_id` `[A-Za-z0-9_-]{1,64}`、`explicit_bind`）、`binding_revoked` + `revocation_version` 与 `plan_sync.ack_revoke` 实现双向撤销与能力协商；桌面拒收已撤销来源/绑定的普通推送，仅显式绑定分配新 `binding_id`。
- **四模式代理策略（`src-tauri/src/infra/http.rs`）**：统一接入内置、DSH、自定义刷新与手动测试 4 个探测入口：`Direct` 仅直连；`Custom` 严格仅用有效自定义代理（直连=0，`src/panel/bridge_ctrl.ts` 保留 `{ custom }` 不覆盖为 `auto`）；`System` 严格仅用系统代理（无代理/失败报错，直连=0，保留本机 loopback 例外）；`Auto` 仅在可靠确认未发出的代理连接错 + 幂等只读 `GET` 时允许 1 次受限直连重试；`POST` 永不自动重发；全程挂 `SafePlanDnsResolver`（fail-closed，严禁回退默认 Client）。

## 9. 便携自更新与全 6 窗口中英双语约定

- **便携自更新（`src-tauri/src/updater/`, `src/panel/updater_ctrl.ts`, `scripts/build_update_manifest.mjs`）**：
  - `manifest.rs` 从 `Axon-releases`（`raw.githubusercontent.com` / GitHub Releases `latest.json`）通过四模式代理拉取清单并强制 HTTPS + `ring::signature::ED25519` 验签。
  - `swap.rs` 执行纯 Rust SHA-256 校验、ZIP 中央目录全量防 Zip-Slip 单文件提取、`.old` 原子替换与启动健康自检自动回滚；全程绝不触碰 `data/` 目录。
  - `commands/app.rs::apply_app_update` 仅在 `state == UpdateStateKind::Ready` 时才允许重启退出；回滚失败绝不吞错，统一置显式 `rollback_failed` 状态并由前端无视 `interactive` 标志强制展示恢复横幅。相关 IPC（`check_app_update`、`apply_app_update`、`get_update_status`）均为 `MainOnly` 并纳入 **156/156** IPC ACL 断言。
- **全 6 窗口与 Rust 双语国际化（`src/shared/i18n/{index,en}.ts`, `src-tauri/src/i18n.rs`）**：
  - 前端以中文为源键，英文词典打包为独立懒加载 chunk `a/i18n-en.js`（v2.5.0 公开版 **125.12 KiB** `<= 180 KiB`），核心 bundle 硬门禁 **`<= 1,200 KiB`**（公开版实测 **862.80 KiB**）；`EN_PATTERNS` 仅允许严格锚定的参数化模板（禁单字通配正则），由 `i18n_parity.test.ts` 守门。
  - `index.ts` 导出 `hydrateDom`（`applyDomLocale` 别名），配备 2,000 条有界 `trCache`、游离节点守卫、用户数据区跳过（`[data-i18n-skip]` / `.ws-name` / `.code-box` / `.log-box` / `CODE` / `PRE`）以及动态 `import()` 失败自动回退 `zh-CN` 并派发 `axon:locale-error`。
  - Rust 侧 `i18n.rs` 以无锁 `AtomicU8` 维护 `UiLocale`，统一托盘 tooltip（`tray_tooltip_for_tunnel` 保留重连/异常/延迟细节）、懒建窗口标题（`window_title`）与合并通知文案。

## 10. MCP 增效 6 件套、非审批工作流、生态只读检测与 CF 隧道模板

- **MCP 26 工具与窗口截图保护（`src-tauri/src/mcp/`）**：
  - 在原有 20 工具完全向后兼容基础上（`search_text` 增可选 `files_only`）注册 **6 个增效工具**（`TOOL_NAMES` **26 项**）：`code_outline`（10 语言符号/行号区间、`<= 20` 文件、`8,800 B` Head-Tail 折叠）、`project_bootstrap`（2 级受限目录树 `<= 50` 项 + Git 摘要 + 4 类 manifest `name/version`）、`batch_search`（`1..=8` 条只读查询、固定无参 Git 白名单、共享预算与稀疏 `16 KiB` 折叠）、`edit_and_verify`（写与验证命令双过 `ApprovalGate`、`CI=1` 仅注验证子进程、仅回滚磁盘 SHA-256 匹配写后摘要的文件并回报 `rollback_conflicts`）、`update_progress`（单调 `seq` 合并、`<= 12` 步）、`ask_user_choice`。
  - `mcp/window_capture.rs` 增加全局 `Semaphore::new(1)` 并发限流、`5s` 超时保护与 `IsIconic` 最小化诊断（不自动还原或抢焦点）；`mcp/tools/exec.rs` 编辑命令提权或脱离白名单后强制二次审批复核。
- **非审批工作流卡边界（`workflow.rs`, `native_host.rs`, `native_backend.rs`, `api.js`）**：
  - `ask_user_choice` 严禁收集凭据或签发审批回执，默认 `wait_secs=0` 立即返回 `pending`（钳制 `0..=55s`），按 `(principal, workspace_id, workspace_gen, operation_id)` 四元组原子绑定，每主体上限 `16` / 全局 `64` / 切工作区与撤权递增 `workspace_gen` 立即失效，终态不可覆盖；Native Messaging 与扩展控制面严格白名单放行 `workflow.{get,answer,cancel}`（校验 UUIDv4、`version`、`<= 16` 选项 / `<= 240` 字 / `<= 1000` 字，显式拒收审批绕过字段）；`native_host.rs` 执行 RFC 9112 严格 chunked 解码防 `TE+CL` 冲突与截断。
- **生态只读检测、计费 env 清洗、水位预警与 Cloudflare 协议（`engines.rs`, `infra/exec.rs`, `monitor/quota_alerts.rs`, `scripts/cf-worker/worker.js`）**：
  - `engines.rs` 新增只读 `inspect_dsh_agy_bridge`（参考 `0.4.1`，探测 Node 20+ 与 64 KiB `package.json`）与 `inspect_agy_lab`（参考 `1.4.6`，仅读 `build-info.json` 的 `labVersion`），固定 `can_upgrade: false` / `sha256_verified: false`（`upgrade_engine_binary` 显式拒绝自动升级），严禁触碰凭据或静默下载。
  - `infra/exec.rs` 提供托管子进程计费环境变量（`GEMINI_API_KEY`、`GOOGLE_API_KEY`、`AGY_ADC_AUTH`、`DSH_AGY_LOCAL_KEY`）大小写不敏感剥离辅助函数，保留代理与 `PATH`，不全局套用至用户命令。
  - `monitor/quota_alerts.rs` 评估 `5h`/`7d` 配额窗口（默认阈值 `35%`/`20%`、迟滞 `3%`），触发后去重直至回升过 `threshold + hysteresis` 或窗口重置（忽略 `<= 60s` 抖动），`None`/`NaN`/无穷大/越界值绝不误报。
  - `scripts/cf-worker/worker.js` 保留 MIT 版权（`shamisen-dev/gemini-mcp-hub@4386e36d`），严格分离 `TUNNEL_TOKEN` 与可选 `MCP_ACCESS_TOKEN`（同值 fail-closed 500）、白名单仅放行 `/__tunnel`/`/mcp`/`/health`（拒透传 WebQuota 8084）、180s 首部超时 + 120s 流空闲超时、断线即中止旧请求。`config/model.rs` 与 `tunnel/cloudflare.rs` 提供 `cloudflare_protocol`（`auto`/`http2`）安全归一化与开关接线。

## 11. v2.5.0 生态融合：异步派发、Worktree 沙盒、Schema 清洗与前端升级

- **MIT 复用边界（`THIRD_PARTY_NOTICES.md` §16–§17）**：合法改编自 `rein1t/agy-agent-team`（`v1.4.0`, MIT）与 `hejingzhouai/geminidock`（`v1.4.5`, MIT），零 Node 运行时打包，严禁抄录 GPL-3.0 `DicSeek/gemlatch`；`engines.rs` 与 `hub/services.rs` 仅跨平台只读检测 `agent-team/plugin.json`（`can_upgrade: false`，引导仓库 `https://github.com/rein1t/agy-agent-team`）。
- **异步 Gemini 打工子代理（`mcp/tools/delegate_gemini.rs`, `commands/delegate.rs`）**：注册 `gemini_dispatch`、`gemini_followup`、`gemini_status`、`gemini_cancel`（MCP 工具总数 `TOOL_NAMES` **31** 项）；强制 `no_proxy()` + `webquota_local_key` 调用本机 `127.0.0.1:<relay_port>/v1/chat/completions`（双渠道由 `state/runtime_ops.rs::wire_delegate_relay_provider` 注入）；落盘 `<workspace>/.gemini-task/<task_id>/{brief.md,.alive,result.md}`；`wait_seconds` 默认 `120`（钳制 `5..=145`）超时不杀任务平滑返回 `running`（`watch::channel` 防丢唤醒）；3 连败触发 `circuit_open` 自动熔断（`reset_delegate_circuit` 一键恢复）；质量门禁校验非空 + 末行 `DONE` + 最多 1 次结构补全追问。
- **Worktree 沙盒与 Git/命令/SSRF 加固（`worktree_sandbox.rs`, `batch_search.rs`, `schema_clean.rs`, `cmd_guard.rs`, `ssrf_guard.rs`）**：
  - `worktree_sandbox` 支持 `create | preview_merge | apply_merge | discard | list`；导出 **18 项 `SAFE_GIT_FLAGS`** 与 `configure_safe_git_command`（清空全部 `GIT_*` 环境并注 `GIT_NO_LAZY_FETCH=1`），与 `batch_search.rs::run_fixed_readonly_git` 共用防钩子/`diff.external` RCE；`preview_merge` 走 `git merge-tree --write-tree` 零污染预演并签发 9 维上下文绑定一次性 `confirmation_id`（`WORKTREE_CONFIRMATION_TTL_MS = 5 * 60 * 1000`）；`apply_merge` 持仓库互斥锁 + MCP 侧强制 `ApprovalGate` 单次桌面审批（禁会话免批）+ 9 维复验；合入与丢弃绝不自动删除原分支。
  - `schema_clean.rs` 在 `build_tool_router()` 递归剥离 `$schema`/`additionalProperties`/`const`/空 `properties: {}` 并扁平化可空 `anyOf`/`oneOf`/`type`，严格隔离类型、绝不触碰或伪造工具 `annotations`（禁伪造 `readOnlyHint: true`）。
  - `cmd_guard.rs` 显式阻断 `git branch`/`tag` 写标志（`-D/-d/-m/-M/-c/-C/-f/--delete/...`）；`ssrf_guard.rs` 执行三轮 URL 解码（原始态 → `%XX` 百分号含二次编码 → `+` 表单空格）拦截凭据偷运。
- **前端复用组件（`src/shared/{diff_view.ts,diff_view.css,motion.ts,conn_diagnostic.ts}`）**：全量纯映射既有语义 CSS Token（零硬编码 hex/rgb、零大面积 blur、零霓虹、字号 `>= 12px`、行号/耗时 `tabular-nums`）；`diff_view` 接入 `src/approve/main.ts`（多文件折叠、`+N/-M` 芯片、双行号槽、四态，保留 Unicode `Cc/Cf/Zl/Zp` 与 RLO 高亮及危险文件强制展开）；`conn_diagnostic` 接入 `src/panel/webquota_view.ts`（「当前卡点 + 1 主修复动作」+ 独立 `delegateHost` 异步任务卡四态，禁污染 `envShieldHost`/R7 焦点与含敏感 Cookie 原始键名）；`motion.ts` 接入 `src/panel/main.ts`（`180ms` 轻位移淡入，遵守 `prefers-reduced-motion: reduce` / `solid-minimal` / `visibilitychange` 即时落位）。
