# 项目高频踩坑与错题本（Pitfalls & Guardrails）

> 本文件记录历次 `strict-review` 打回暴露出的真实项目易错点（原位去重合并，严控在 30 条以内，不记日期流水账）。所有 Author 动工前必读：

1. **[Tauri/Windows] 局部透明置顶窗禁刷全窗亚克力 & 必须物理缩窗**：
   - 禁止：类似 `ball` / `edge-dock` 这类局部置顶挂件对整个 HWND 调用 `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`（会产生全屏/大矩形幽灵透明底板吞噬鼠标事件）。
   - 必须：休眠态必须收缩物理窗口尺寸（如收起至 `32×224`），仅悬停展开时才扩至 `300×440`（展开先移位后扩窗、收起先缩窗后移位），避免透明置顶区吞噬桌面侧边滚动条点击。

2. **[Tauri/IPC] 事件载荷与工作区 ID 展示规范**：
   - 禁止：前端将 `workspace://changed` 事件载荷当作对象解构，或直接向用户呈现 16 位 hex 的 SHA-256 `workspace_id`。
   - 必须：明确 `workspace://changed` 载荷仅为 `string` 类型的 `workspace_id`；展示时必须通过 `resolveWorkspaceLabel` 结合 `config.active_workspace` 与 `recent_workspaces` 映射为人类可读的工作区目录名。

3. **[Tauri/Window] 多窗口配置变更必须同步更新冒烟契约与窗口记忆**：
   - 禁止：仅修改 `tauri.conf.json` 的窗口列表或最小尺寸，漏掉 Rust 端集成测试契约。
   - 必须：增删改窗口属性时同步更新 `src-tauri/tests/skeleton_smoke.rs`；可拉伸窗口接入 `Moved`/`Resized` 500ms 节流持久化 `panel_bounds`，呼出时优先恢复并钳制在显示器工作区内，避免无条件重置。

4. **[Rust/Build] Windows 大规模集成测试并发链接防页面文件溢出**：
   - 禁止：在 Windows 环境无约束并发链接 12+ 个大型 Tauri 集成测试二进制导致触发 `os error 1455`（页面文件不足）。
   - 必须：运行全量集成测试时显式追加 `-j 1` 或 `-j 2`（如 `cargo test -j 1 --manifest-path src-tauri/Cargo.toml`）限制并发链接消耗。

5. **[TypeScript] 无 Node 类型环境下内置模块单测类型声明规范**：
   - 禁止：为了绕过 `node:test` / `node:assert/strict` 缺少 `@types/node` 而引入 `any` 或 `@ts-ignore`。
   - 必须：在 `src/shared/node-builtins.d.ts` 提供精确的最小化声明，保证全仓 `npx tsc --noEmit` 零报错、零 `any`、零忽略。

6. **[WebQuota/Security] 密钥、Cookie 脱敏与本地/远程鉴权解耦**：
   - 禁止：在日志、`Debug` 输出、诊断摘要、`WebQuotaStatus` JSON 或浏览器扩展 `storage` / `console` 中留存 Google Cookie 值或四把 `webquota_*` 密钥；禁止本地端口信任 `X-Forwarded-For` / `Forwarded` / `Tailscale-Funnel-Request` / `Cf-Connecting-Ip` 转发头，或复用外部 `8084` 中继时向外部发空 `Bearer ` 管理请求。
   - 必须：`RelayRuntime.local_key` 使用 `RwLock<String>` 支持热轮换，`log_vault.rs` 脱敏 `/webquota/<key>` 路径、Cookie 头及密钥字段，远程路径仅返回统一 `404`。

7. **[WebQuota/macOS] 跨平台路径、权限与隔离属性**：
   - 禁止：仅在 Windows 测试发布或把 `gateway_bin` / `connect` 路径写成 `#[cfg]` 死分支导致跨平台测试盲区，或下载 macOS 网关二进制后遗漏执行权限与隔离属性清理。
   - 必须：`webquota/` 目录与 `gemini.db` 在 Unix 设 `0o700` / `0o600`；网关二进制设 `0o755` 并对 macOS 执行 `xattr -d com.apple.quarantine`；Antigravity 配置路径在 macOS 指向 `~/Library/Application Support/`。

8. **[Approval/full_auto] 只读互斥、信任级联与绝对红线边界**：
   - 禁止：在 `read_only` 工作区开启 `full_auto`，或在取消工作区信任（`set_workspace_trust(false)`）后残留 `full_auto` 状态；禁止将 `#btn-full-auto` 做成第二个实心主按钮（`.b2`）。
   - 必须：`revoke_workspace_trust` 同步清除 `full_auto_workspaces`，`ApprovalGate::is_absolute_redline` 严守红线，`#btn-full-auto` 固定使用次级玻璃样式 `.b1`。

9. **[Release/Packaging] 840 KiB 前端门禁与 6 MiB 轻量全能力包边界**：
   - 禁止：将 `tools/wm-verify/dist/`、`gemini.db`、`webquota_usage.json` 打入任何发布包，或将 `gemini-web2api-go` 塞入 Windows 轻量精简版 / macOS 压缩包；开箱即用版预置网关时禁止放入 `data/`（应放在 `<app>/bin/`）。
   - 必须：保持 `dist/` 与 `dist-public/` ≤ `860,160` 字节（840 KiB）、对外全能力轻量精简版 ZIP ≤ `6,291,456` 字节（6 MiB），对外全能力版开启 `private-ext` 但严格关闭 `personal-gateways`。

10. **[Build/DualChannel] 双轨构建物理隔离与渠道互校**：
    - Why: 双版本共用 `dist/` 或在单测中靠运行时 early-return 伪装通过，会导致私有网关名/内部逻辑残留在公开产物中并掩盖真实回归。
    - Rule: 严禁双版本共用 `dist/` 或靠运行时 early-return 伪装单测通过；必须坚持 `dist/` vs `dist-public/` 物理隔离 + `channel.json` 启动互校 + 公开版前端自动防私有网关名泄漏扫描。

11. **[Rust/UI-Thread] 窗口事件禁持全局锁同步写盘与严格锁序**：
    - Why: 在 `WindowEvent::Moved/Resized` 回调里同步持全局锁写盘会直接阻塞 Tauri/Windows UI 消息泵，且反向加锁极易引发死锁。
    - Rule: 严禁在 `WindowEvent::Moved/Resized` 回调里同步持全局锁写盘；高频配置更新必须走 `update_config_deferred`（400ms 尾缘防抖 + `spawn_blocking` + 退出 `flush`）并严守锁序 `workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config`。

12. **[Extension/Build] 伴侣扩展 Overlay 构建防漂移与测试卫生**：
    - Why: `bridge_overlay.js` 导出契约或 `overlay.css` 漂移会破坏扩展注入，而依赖 `git show HEAD` 的测试在工作区未提交/浅克隆下会自毁，JSDoc `any` 会破坏 `@ts-check` 类型防线。
    - Rule: 伴侣扩展 `bridge_overlay.js` 为带 14 命名导出与 3 外部单例的 ESM 模块，修改 `src/overlay/*` 必须走 `build_overlay.mjs --check` 防漂移，严禁写依赖 `git show HEAD` 的自毁测试或 JSDoc `any`。

13. **[CI/Release-Sanitization] 单一隐私深扫真源、上传前扫描与 Windows CI Bash 规范**：
    - Why: 多处复制敏感词表会漂移，`set -euo pipefail` 下 `strings | grep -q` 会触发 SIGPIPE (141) 静默放行泄漏，在 `tauri-action` 之后扫描会先上传泄漏包，且 `windows-latest` 缺 `shell: bash` 会吞掉中途失败命令、全新 CI 无 `dist/` 会使 `cargo test` 崩于 `generate_context!()`。
    - Rule: 全部公开构建（`release_public.mjs` / `package_release_mac.sh` / `release.yml`）必须复用唯一真源 `scripts/scan_binary_privacy.mjs` 并在发布上传前完成 0 命中扫描；`release.yml` 全步骤声明 `shell: bash`、全量 `cargo test` 强制 `-j 2` 且注入 `TAURI_CONFIG` 指向 `../dist-public`；`tauri.public.conf.json` 固定 `"beforeBuildCommand": ""` 防止打包覆盖已审计产物。

14. **[Monitor/CustomPlan-Security] 自定义外部探针 SSRF、事务回滚、扩展权限与直达 URL 隔离**：
    - Why: 先查 DNS 再发请求存在 DNS Rebinding 窗口且 `reqwest::Client::new()` 兜底会绕过 SSRF 策略；配置与加密凭据分步落盘失败会留下孤儿密钥；浏览器推送载荷重复清洗或覆写非 `browser_push` 探针会引发漂移与误盖；MV3 SW 唤醒无条件重建闹钟会重置 5 分钟周期，默认 `<all_urls>` 或绑定失败不撤权会扩大攻击面，未清洗的 `console_url` 会泄露敏感参数或放行危险协议。
    - Rule: 自定义外部探针必须挂单次解析 `reqwest::dns::Resolve`（fail-closed、拦截私有/6to4/Teredo/云元数据 IP 与跨主机重定向，严禁回退默认 Client）；`save/delete_custom_api_plan` 必须做配置+加密凭据原子回滚；伴侣扩展 `sanitizePlanPushPayload` 收口为唯一真源且只放行 `webplan-`/`plan-` 前缀，绝不覆写非 `browser_push` 探针结果；伴侣扩展后台 5 分钟闹钟必须先 `alarms.get` 校验周期防 MV3 SW 唤醒重置，绝不申请全局 `<all_urls>` 默认权限，绑定失败须回滚新授单站权限；`console_url` 在前后端与扩展三端均须剥离敏感 query/hash 且仅放行 `https://` 或 `http://127.0.0.1|localhost`。
