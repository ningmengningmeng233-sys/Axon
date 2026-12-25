# 系统技术约定与复用模式（System Patterns）

> 本文件维护 `LingoBall-v2 × Token-Monitor` 二合一项目的架构惯例、状态流转与扩展规范，由 `wiki` 持续增量编译维护，严禁流水账。

## 1. 技术栈与目录分层职责

- **技术底座与双轨物理隔离**：
  - 版本号单一真源（SSOT **`2.3.0`**）：通过 `scripts/check_version_ssot.mjs` 校验全仓版本一致，公开版发布由 `scripts/release_public.mjs` 驱动。
  - 后端：Rust + Tauri v2 (`src-tauri/`) Strict DAG 分层架构，管理 Windows 底层材质、全局快捷键、进程隔离、加密凭据、`tokscale` 监控聚合与隧道自动重连。
  - 前端：Vite 6 + TypeScript 5.8+（原生 ESM，零重量框架运行时）。个人版构建至 `dist/`（**820.80 KiB**，门禁 `<= 840 KiB` / `860,160 bytes`），公开版构建至 `dist-public/`（**771.56 KiB**），两者均生成 `channel.json` 在启动期与后端互校；Windows 轻量精简版 ZIP 门禁为 **5 MB**（`<= 5,242,880 bytes`，见 `scripts/check_release_bundle.mjs`）。
  - 核心共享层与渠道真源：`src/shared/`（类型、IPC、`format.ts`、`themes.ts`、`diff.ts`、`chart_core.ts`）；`src/shared/channel.ts` 是全前端唯一允许读取 `__LINGO_PUBLIC_DIST__` 的单点真源（配合 Vite `define` DCE 消除私有分支）；面板设置采用声明式 `src/panel/settings_schema.ts`。
- **后端 Strict DAG 分层（`src-tauri/src/`）**：
  - `bootstrap/`：启动装配、窗口事件、`loops/` 与统一 `tokio::sync::watch` 停机总闸（`shutdown.rs`）。
  - `config/` & `state/` & `config_writer.rs`：配置模型与路径拆分子模块（`model.rs`、`paths.rs`、`persist.rs`、`subconfigs.rs`、`secrets_iface.rs`），搭配两档写盘策略。
  - `ext/{mod,real,stub}`：私有扩展收口至 **9 处** `private-ext` 特征门控边界；`env_shield` 整体归入 `ext/real/env_shield/`。
  - `infra/{time,download,http,net,exec}`：统一时间源与 `.part` 流式校验下载底座。
  - `platform/win/`：事件驱动低唤醒（`power.rs`）、合并通知队列（`notify.rs`）与三态窗口/磁吸控制。
  - `mcp/server/`：模块化为 `routes_mcp.rs`、`routes_files.rs`、`routes_oauth.rs`、`routes_pinky.rs` 与 `middleware.rs`，共 **6 域 21 路由**。
- **多窗口架构（5 大 Entry Points）**：
  1. `main` (`index.html` + `src/panel/`)：一屏整合流主面板，包含快捷桥接条、模块化用量流（拖拽排序/显隐）与设置页。
  2. `ball` (`ball.html` + `src/ball/`)：桌面悬浮灵珠（WebGL / Canvas 动画 + 边缘停靠），默认常驻。
  3. `approve` (`approve.html` + `src/approve/`)：安全审查与危险指令/写操作审批弹窗。
  4. `dashboard` (`dashboard.html` + `src/dashboard/`)：独立宽屏统计大盘（KPI 带、370 天发光热力图、堆叠柱状图 / K 线图、下钻明细与账单导出）。
  5. `edgeDock` (`edge-dock.html` + `src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠胶囊（默认关闭的可选组件）。

## 2. 状态流转与 IPC 请求约定

- **IPC 通信唯一收拢**：所有与后端的通信必须通过 `src/shared/ipc.ts` 导出的 `ipc` 对象与 `listenEvent`，严禁在业务组件中直接引入 `@tauri-apps/api/core` 的裸 `invoke`。
- **配置持久化与向下兼容**：
  - 后端 `AppConfig` 的所有新增字段必须标记 `#[serde(default = "...")]`，确保旧版本 `config.json` 能够无损平滑升级。
  - 窗口尺寸与位置变动等高频配置更新严禁在 UI 回调中同步持全局锁写盘，统一走 `update_config_deferred`（**400ms 尾缘防抖 + `spawn_blocking` + 退出 `flush`**），并严守锁序 `workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config`。
- **实时事件规范（`TAURI_EVENTS`）**：
  - `lingoball://appearance-updated`：外观参数（透明度、预设、模糊度、壁纸）全窗广播更新。
  - `lingoball://monitor-updated`：用量快照与额度刷新事件广播。
  - `lingoball://dashboard-tab`：多窗口联动直接定位到统计大盘指定 Tab。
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
3. **体积与安全红线**：严禁将二进制文件（如 `tokscale.exe`、`gemini-web2api-go.exe`）或 `tools/wm-verify/dist/` 产物提交进 git 或塞入轻量精简版 ZIP；严禁明文存储凭据，所有敏感 Token 必须走 DPAPI / macOS Keychain 加密，Cookie 与四把 `webquota_*` 密钥禁止写入日志与诊断摘要。

## 5. `webquota` 网页额度中继约定

- **分层结构**（`src-tauri/src/webquota/`）：
  - `gateway_bin.rs`：复用 `monitor/tokscale.rs::download_verified_binary`（`.part` 流式下载 + SHA-256 校验 + Unix `0o755` + macOS `xattr -d com.apple.quarantine`），按 `<exe_dir>/bin/` → `<data_dir>/bin/` → `$PATH` 定位。
  - `discovery.rs`：启用 `reuse_existing` 时先探测 `http://127.0.0.1:8084/_relay/health`（`ok == true`），健康则走 `StackPlan::ReuseExternalRelay`（兼容中继另分配非 `8083/8084` 空闲端口，且跳过无 `admin_token` 的 `/admin/api/*` 请求）；否则走 `StackPlan::OwnGateway`。
  - `supervisor.rs`：管理子进程生命周期（Windows `CREATE_NO_WINDOW`，`kill_on_drop(true)`，Unix `webquota/` `0o700` 与 `gemini.db` `0o600`），启动后 `GET /admin/api/config` 仅修改 4 个字段并整份 `PUT` 回写；看门狗按 `10s -> 30s -> 60s -> 120s` 指数退避；代理重置具备 3s 去抖。
  - `relay.rs` & `normalize.rs`：本地监听严格绑定 `127.0.0.1` 并拒绝携带转发头的请求（401）；远程路径 `/webquota/{key}[/{*rest}]` 默认关闭，受 `check_host_and_cors`、`is_kill_switched`、Cloudflare 匿名隧道拒止与速率限制保护，未启用/受阻/密钥不匹配统一返回 `404`。
  - `session.rs` & `usage.rs` & `connect.rs`：仅保留 `google.com` 域且校验 `__Secure-1PSID`；用量按 `日期 + 模型` 5s 节流落盘 `webquota_usage.json` 并合并进 `MonitorEngine`（`client_id = "webquota"`, `cost_usd = 0.0`）；一键接入 AGY Lab / 原版 Antigravity 前必须原子创建 `.bak-lingohub-*` 备份并保留非 webquota 条目。

## 6. `full_auto` 一键全自动审批约定

- **配置与开关互斥**（`src-tauri/src/config.rs`, `security/approval.rs`, `lib.rs`）：
  - `WorkspaceSafetyPolicy.full_auto` 默认 `false`（`#[serde(default)]`）；当 `pol.read_only == true` 时禁止开启 `full_auto`；关闭 `trusted_auto_approve`（`revoke_workspace_trust`）必须联动清除 `full_auto`。
- **绝对红线不可豁免**（`ApprovalGate::is_absolute_redline`）：
  - 仅 `Command(RiskLevel::Red)`、`OAuthPairing`、`PhoneSensitive`、`WindowScreenshot` 以及 `RiskLevel::Red` / `.lingo` / `.git/hooks` 目标路径属于绝对红线，在 `full_auto` 下仍强制弹窗；其余常规文件写删移、工作区脚本与 `Yellow`/`Green` 命令静默放行并立即排空待审队列。
- **审批窗视觉秩序**（`approve.html`, `src/approve/main.ts`）：
  - `#btn-full-auto`（「以后全自动（别再问我）」）使用次级玻璃样式 `.b1`，严格保留 `.b2`（「同意这一次」）作为唯一实心主按钮，仅在非编辑命令且非绝对红线时显示。

## 7. 伴侣扩展 Overlay 模块化规范（`gemini-extension/src/overlay/`）

- **模块边界**：拆分为 **12 个 ESM 模块** + `overlay.css` + `overlay.d.ts`，全量开启 `@ts-check` 且保持零 `any`。
- **构建校验门禁**：`bridge_overlay.js` 为包含 **14 个命名导出** 与 **3 个外部单例** 的 ESM 产物；修改 `src/overlay/*` 后必须运行 `build_overlay.mjs --check`（已接入 `npm test`），校验产物无漂移且 `overlay.css` 逐字节一致。
