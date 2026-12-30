# 项目高频踩坑与错题本（Pitfalls & Guardrails）

> 本文件记录历次 `strict-review` 打回暴露出的真实项目易错点（原位去重合并，严控在 25 条以内、硬上限 30 条，不记日期流水账）。所有 Author 动工前必读：

1. **[Tauri/Windows] 局部透明置顶窗禁刷全窗亚克力 & 必须物理缩窗**：
   - 禁止：类似 `ball` / `edge-dock` 这类局部置顶挂件对整个 HWND 调用 `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`（会产生全屏/大矩形幽灵透明底板吞噬鼠标事件）。
   - 必须：休眠态必须收缩物理窗口尺寸（如收起至 `32×224`），仅悬停展开时才扩至 `300×440`（展开先移位后扩窗、收起先缩窗后移位），避免透明置顶区吞噬桌面侧边滚动条点击。

2. **[Tauri/IPC] 事件载荷与工作区 ID 展示规范**：
   - 禁止：前端将 `workspace://changed` 事件载荷当作对象解构，或直接向用户呈现 16 位 hex 的 SHA-256 `workspace_id`。
   - 必须：明确 `workspace://changed` 载荷仅为 `string` 类型的 `workspace_id`；展示时必须通过 `resolveWorkspaceLabel` 结合 `config.active_workspace` 与 `recent_workspaces` 映射为人类可读的工作区目录名。

3. **[Tauri/Window] 多窗口配置/默认尺寸变更必须同步冒烟契约、平台缩放基准与钳制断言**：
   - 禁止：仅修改 `tauri.conf.json` 的窗口列表、默认尺寸或最小尺寸，漏掉 Rust 端集成测试契约、`platform/` 硬编码缩放基准常量或缩放钳制单测。
   - 必须：增删改窗口属性或品牌标题（`智枢` / `智枢 · ...`，严禁残留「试验版」）时同步更新 `src-tauri/tests/skeleton_smoke.rs` 与 `brand_guard.ts` 校验锚点；修改默认窗口尺寸时必须同步对齐 `src-tauri/src/platform/mod.rs` 的 `ZoomWindowKind`、`src-tauri/src/platform/win/popup.rs` 的默认自愈与缩放回退常量，以及 `platform/mod.rs` / `platform/win/mod.rs` 对应基准与工作区钳制断言（保留最小硬底与用户已保存 `panel_bounds`）；可拉伸窗口接入 `Moved`/`Resized` 500ms 节流持久化 `panel_bounds`，呼出时优先恢复并钳制在显示器工作区内，避免无条件重置。

4. **[Rust/Build] Windows 大规模集成测试并发链接防页面文件溢出**：
   - 禁止：在 Windows 环境无约束并发链接 12+ 个大型 Tauri 集成测试二进制导致触发 `os error 1455`（页面文件不足）。
   - 必须：运行全量集成测试时显式追加 `-j 1` 或 `-j 2`（如 `cargo test -j 1 --manifest-path src-tauri/Cargo.toml`）限制并发链接消耗。

5. **[TypeScript] Node v24 strip-only 单测环境与类型声明规范**：
   - Why: 为了绕过 `node:test` / `node:assert/strict` 缺少 `@types/node` 而引入 `any` 会破坏类型防线；且 Node v24 直接执行 `.ts` 处于 strip-only 模式，不支持 `constructor(readonly x: T)` 等 TS 参数属性，会报 `ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX` 打崩 `npm test`。
   - Rule: 禁止使用 `any`、`@ts-ignore` 或 TS 构造函数参数属性（`readonly`/`private`/`public` 简写）；须在 `src/shared/node-builtins.d.ts` 提供精确最小化声明，并在类里显式声明属性后于构造函数体赋值。

6. **[WebQuota/Security] 密钥、Cookie 脱敏与本地/远程鉴权解耦**：
   - 禁止：在日志、`Debug` 输出、诊断摘要、`WebQuotaStatus` JSON 或浏览器扩展 `storage` / `console` 中留存 Google Cookie 值或四把 `webquota_*` 密钥；禁止本地端口信任 `X-Forwarded-For` / `Forwarded` / `Tailscale-Funnel-Request` / `Cf-Connecting-Ip` 转发头，或复用外部 `8084` 中继时向外部发空 `Bearer ` 管理请求。
   - 必须：`RelayRuntime.local_key` 使用 `RwLock<String>` 支持热轮换，`log_vault.rs` 脱敏 `/webquota/<key>` 路径、Cookie 头及密钥字段，远程路径仅返回统一 `404`。

7. **[WebQuota/macOS] 跨平台路径、权限与隔离属性**：
   - 禁止：仅在 Windows 测试发布或把 `gateway_bin` / `connect` 路径写成 `#[cfg]` 死分支导致跨平台测试盲区，或下载 macOS 网关二进制后遗漏执行权限与隔离属性清理。
   - 必须：`webquota/` 目录与 `gemini.db` 在 Unix 设 `0o700` / `0o600`；网关二进制设 `0o755` 并对 macOS 执行 `xattr -d com.apple.quarantine`；Antigravity 配置路径在 macOS 指向 `~/Library/Application Support/`。

8. **[Approval/full_auto] 只读互斥、信任级联与绝对红线边界**：
   - 禁止：在 `read_only` 工作区开启 `full_auto`，或在取消工作区信任（`set_workspace_trust(false)`）后残留 `full_auto` 状态；禁止将 `#btn-full-auto` 做成第二个实心主按钮（`.b2`）。
   - 必须：`revoke_workspace_trust` 同步清除 `full_auto_workspaces`，`ApprovalGate::is_absolute_redline` 严守红线，`#btn-full-auto` 固定使用次级玻璃样式 `.b1`。

9. **[Release/Packaging] 1200 KiB 前端门禁、180 KiB 英文包、公开版 6 MiB 硬限与同卷暂存原子提升**：
   - Why: 公开轻量包放开超限例外会破坏发布契约，直接在 `outDir` 原地覆盖打包在半途失败时会留下残缺包或过期 `SHA256SUMS.txt`；未隔离运行产物或网关二进制会导致体积超限或隐私泄漏。
   - Rule: 禁止将 `tools/wm-verify/dist/`、`gemini.db`、`webquota_usage.json` 打入任何发布包，或将 `gemini-web2api-go` 塞入轻量精简版；开箱即用版预置网关须放 `<app>/bin/`。保持核心 `dist/` 与 `dist-public/` ≤ `1,228,800 B`（1,200 KiB）、英文懒加载 `a/i18n-en.js` ≤ `184,320 B`（180 KiB）、公开版轻量精简 ZIP ≤ `6,291,456 B`（6 MiB）且**严禁超限例外**（屏蔽 `--allow-l3-size` / `ALLOW_L3_SIZE=1`）；打包必须在同卷暂存目录完成全部隐私/内容/6 MiB 门禁后再原子提升至 `outDir`，最后写 `SHA256SUMS.txt`，失败保留旧批次无半成品残留。

10. **[Build/DualChannel] 双轨构建物理隔离与渠道互校**：
    - Why: 双版本共用 `dist/` 或在单测中靠运行时 early-return 伪装通过，会导致私有网关名/内部逻辑残留在公开产物中并掩盖真实回归。
    - Rule: 严禁双版本共用 `dist/` 或靠运行时 early-return 伪装单测通过；必须坚持 `dist/` vs `dist-public/` 物理隔离 + `src/shared/channel.ts` 唯一读取 `__AXON_PUBLIC_DIST__` + `channel.json` 启动互校 + 公开版前端自动防私有网关名泄漏扫描。

11. **[Rust/UI-Thread] 窗口事件禁持全局锁同步写盘与严格锁序**：
    - Why: 在 `WindowEvent::Moved/Resized` 回调里同步持全局锁写盘会直接阻塞 Tauri/Windows UI 消息泵，且反向加锁极易引发死锁。
    - Rule: 严禁在 `WindowEvent::Moved/Resized` 回调里同步持全局锁写盘；高频配置更新必须走 `update_config_deferred`（400ms 尾缘防抖 + `spawn_blocking` + 退出 `flush`）并严守锁序 `workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config`。

12. **[Extension/Build] 网页桥扩展 Overlay 构建防漂移、LF 锁定与测试卫生**：
    - Why: `bridge_overlay.js` 导出契约或 `overlay.css` 漂移会破坏扩展注入，Windows CRLF 行尾转换会篡改黄金 SHA-256，依赖 `git show HEAD` 的测试在未提交/浅克隆下会自毁，JSDoc `any` 会破坏 `@ts-check` 类型防线。
    - Rule: `.gitattributes` 锁定 `overlay.css` 与 `bridge_overlay.js` 为 `text eol=lf`（严禁改写 `overlay.css` 黄金哈希）；修改 `src/overlay/*.js` 必须走 `build_overlay.mjs --check` 防漂移（14 命名导出含 `mountAxonOverlay` + 3 外部单例），严禁写依赖 `git show HEAD` 的自毁测试或 JSDoc `any`。

13. **[CI/Release-Sanitization] 单一隐私深扫真源、CI `pnpm` 冻结依赖与上传前扫描**：
    - Why: 多处复制敏感词表会漂移，未冻结锁文件与共享报告路径会引发构建不可复现和双渠道覆盖，`set -euo pipefail` 下 `strings | grep -q` 会触发 SIGPIPE (141) 静默放行泄漏，上传后扫描会先发布泄漏包，且 `windows-latest` 缺 `shell: bash` 或无 `dist/` 会导致门禁失效或 `cargo test` 崩于 `generate_context!()`。
    - Rule: 全部公开构建复用唯一真源 `scripts/scan_binary_privacy.mjs` 并在上传前完成 0 命中扫描；`release.yml` 与 `build-mac.yml` 统一使用 `pnpm install --frozen-lockfile`（声明 devDependencies 并同步锁文件），`check_release_bundle.mjs` 按渠道独立输出 `ASSET_REPORT.<channel>.json`；`release.yml` 全步骤声明 `shell: bash`、全量 `cargo test` 强制 `-j 2` 且注入 `TAURI_CONFIG` 指向 `../dist-public`，`tauri.public.conf.json` 固定 `"beforeBuildCommand": ""`。

14. **[Monitor/CustomPlan-Security] 自定义外部探针 SSRF、事务回滚、扩展权限与直达 URL 隔离**：
    - Why: 先查 DNS 再发请求存在 DNS Rebinding 窗口且 `reqwest::Client::new()` 兜底会绕过 SSRF 策略；配置与加密凭据分步落盘失败会留下孤儿密钥；浏览器推送载荷重复清洗或覆写非 `browser_push` 探针会引发漂移与误盖；MV3 SW 唤醒无条件重建闹钟会重置 5 分钟周期，默认 `<all_urls>` 或绑定失败不撤权会扩大攻击面，未清洗的 `console_url` 会泄露敏感参数或放行危险协议。
    - Rule: 自定义外部探针必须挂单次解析 `reqwest::dns::Resolve`（fail-closed、拦截私有/6to4/Teredo/云元数据 IP 与跨主机重定向，严禁回退默认 Client）；`save/delete_custom_api_plan` 必须做配置+加密凭据原子回滚；网页桥扩展 `sanitizePlanPushPayload` 收口为唯一真源且只放行 `webplan-`/`plan-` 前缀，绝不覆写非 `browser_push` 探针结果；后台 5 分钟闹钟先 `alarms.get` 校验周期防 MV3 SW 唤醒重置，绝不申请全局 `<all_urls>` 默认权限，绑定失败须回滚新授单站权限；`console_url` 三端均须剥离敏感 query/hash 且仅放行 `https://` 或 `http://127.0.0.1|localhost`。

15. **[Monitor/PushedStore] 权威存储先写盘再推版本、禁隐式迁移与剥离陈旧推送**：
    - Why: 先改内存再写盘或吞掉 I/O 错误会令内存版本与磁盘分裂；对损坏/未来高版本 `pushed_plans.json` 回退旧 `monitor_cache.json` 迁移会静默复活已撤销或越权卡片；刷新路径透传陈旧 `browser_push` 会覆盖最新撤销态。
    - Rule: `pushed_plans.json`（v2）为唯一权威源，严格区分 6 类边界态（非 `is_writable()` 态如 `UnknownFutureVersion`/`Corrupted`/`IoError` 严禁覆写，保留原文件并停隐式迁移）；串行提交器须先 `write_atomic` 成功（传播 `Result`）再推进内存版本与状态；四条刷新路径（`commands/monitor.rs` 3 处 + `bootstrap/loops/monitor.rs`）必须剥离陈旧 `browser_push` 仅按权威源投影，独立 `revocations` 墓碑不参与 32 条活动上限淘汰。

16. **[Net/ProxyPolicy] 四模式代理禁静默直连与 `POST` 禁自动重发**：
    - Why: 在 `Custom`/`System` 模式下代理缺失或失败时静默直连会破坏用户网络边界与出口 IP 预期；对 `POST` 等非幂等请求自动重试会造成重复提交与副作用。
    - Rule: `Direct` 仅直连；`Custom` 与 `System` 严格仅走对应代理（直连请求=0，无代理/失败报错，保留本机 loopback 例外）；`Auto` 仅在可靠确认未发出的代理连接错 + 幂等只读 `GET` 时允许 1 次受限直连重试；`POST` 永不自动重发；前端 `bridge_ctrl.ts` 保存时必须保留 `{ custom }` 配置，禁覆盖为 `'auto'`。

17. **[Extension/BindingStore] 串行写队列、坏记录禁静默置空与预览优先绑定**：
    - Why: 并发修改 `bound_plan_sites` 会丢更新或产生票据竞争；读错静默置空解锁会直接丢失用户绑定与权限状态；绑定落盘前先推送会在存储失败时留下孤儿桌面卡片。
    - Rule: `bound_plan_sites` 全部变更必须经 `plan_binding_store.js` 单串行写队列；遇坏记录或重复条目必须抛 `corrupted_store` 拒改，严禁静默置空，须走 `previewRepair()`（仅返回清洗后项与计数）+ `applyRepair({ version, mode })` 版本校验修复并清空旧票据；首次绑定须严格按「只读采集预览 → 落盘绑定 → 再推送」执行；收到桌面撤销先停采落盘再回执。

18. **[Panel/Focus-R7] 监控刷新禁整块 `replaceChildren()` 重建已展开凭据输入框**：
    - Why: 定时监控快照刷新若对 `#limit-creds-list` 整块调用 `replaceChildren()`，会销毁用户正在编辑的凭据 `<input>` DOM，导致丢焦点、选区归零及输入中断。
    - Rule: `#settings-drawer` 隐藏时仅置脏标记 `credsDirty` 延迟渲染（附 `MutationObserver` 打开即刷并纳入 `disposeHome`）；可见时仅首次或结构变化建 DOM，后续监控刷新仅就地更新 `.limit-status-tag`，严禁对已展开表单执行 `replaceChildren()`；密钥草稿严禁写入 `localStorage`/`sessionStorage`/日志，取消/折叠/保存时立即清空。

19. **[i18n/DOM] 禁单字通配正则、必护游离节点与用户数据区，并隔离懒加载英文包**：
    - Why: `EN_PATTERNS` 含单字锚定通配正则会劫持并篡改未知中文或路径文案；`applyDomLocale(null)` 回退 `document` 或处理游离节点会触发全量重扫与无效开销；无界缓存会随动态文案膨胀；英文包静态打入主包会击穿 `1,200 KiB` 核心门禁，动态加载失败不回滚会留下半残语言态。
    - Rule: `EN_PATTERNS` 严禁单字通配正则（静态句一律进 `EN_DICT`，由 `i18n_parity.test.ts` 守门）；`applyDomLocale(null)` 与游离 `characterData` 节点直接跳过，跳过 `[data-i18n-skip]` / `.ws-name` / `.code-box` / `.log-box` / `CODE` / `PRE` 等用户数据区；`trCache` 上限 `2,000` 条且随 `setLocale` 清空；英文包严格隔离为懒加载 `a/i18n-en.js`（`<= 180 KiB`），动态 `import()` 失败须回滚至 `zh-CN` 并派发 `axon:locale-error`。

20. **[Updater/Rollback] 仅 `Ready` 态可重启退出，禁吞回滚错误且绝不触碰 `data/`**：
    - Why: `apply_app_update` 在 `UpToDate` 等非 `Ready` 态触发重启会导致无意义退出与体验断裂；吞掉 `restore_old_backup` 错误或被 `interactive === false` 隐藏会让最严重的自动回滚失败静默失声；误碰 `data/` 会损毁用户配置与本地凭据。
    - Rule: `apply_app_update` 必须仅在 `state == UpdateStateKind::Ready` 时才执行重启/退出；严禁 `let _ = restore_old_backup(...)` 吞错，失败必须置显式 `rollback_failed` 状态且前端无论 `interactive` 标志均强制展示恢复横幅与手动还原 `Axon.exe.old` 指引；下载、解压与原子替换全程严禁读写或列举 `data/`。

21. **[WebQuota/AGY-Lab-ShortId] AGY Lab `customModels` 仅取前 12 位作短 ID，新增模型必须互异短 ID**：
    - Why: AGY Lab 客户端剥离非字母数字字符后仅取 `model-connections.json` `id` 的前 12 位（`derive_short_id12`）作为槽位短 ID；复用旧固定前缀（如 `axonwebquota` / `lingohubwebq`）会导致多模型撞车相互覆写槽位，覆盖写入明文 `apiKey` 还会降级客户端 `safeStorage` 密文态。
    - Rule: 禁止为不同模型复用固定 12 位前缀或向 Lab 写入新明文 `apiKey`；新增模型必须经 `derive_non_colliding_managed_id` 加盐生成互异短 ID，三方合并以现行对象为基座无损保留 `safeStorage` 密文与未知字段，持锁后复核两文件 SHA-256 拦截漂移零写入。

22. **[WebQuota/8084-Probe-Post] 8084 无 `/health`，探活统一走鉴权 `GET /v1/models`，业务 POST 禁 502/超时后重发**：
    - Why: 8084 网关没有 `/health` 端点（盲探会误判离线），鉴权错（401/403）若当作可重试故障会陷入无限重启；非幂等业务 `POST` 在 `502`、超时或网络异常后重发会引发重复扣费与上游副作用，响应头刷出后重试还会破坏流式响应。
    - Rule: 探活统一走限时、限体（`<= 1 MiB`）且校验 JSON `data` 数组的鉴权 `GET /v1/models`（401/403 标 `NonRetryable` 停止重启）；业务 `POST` 严禁在 `502`/超时/网络错/重定向后重发（严格 `POST <= 1`）；单一配置协调器持锁按 `(instance_id, epoch, role, seq)` 拒旧代/重复事件。

23. **[Rust/Build-WinTestManifest] `tauri_build` 的 `resource.lib` 仅绑 `bins`，Windows `cargo test --lib` 需 `+whole-archive` 附带清单**：
    - Why: `tauri_build::build()` 生成的 `resource.lib`（含 Win32 Common Controls v6 清单）默认仅链接进 `[[bin]]`，Windows 下 `cargo test --lib` 缺失该清单会触发 `0xc0000139`（`STATUS_ENTRYPOINT_NOT_FOUND`）崩溃。
    - Rule: 必须在 `src-tauri/build.rs` 对 Windows 目标输出 `cargo:rustc-link-arg-tests=<OUT_DIR>/resource.lib`，并在 `src-tauri/src/lib.rs` 挂载 `#[cfg(all(windows, test))] #[link(name = "resource", kind = "static", modifiers = "+whole-archive")] extern "C" {}`（严禁通过跳过 Windows 库单测规避）。

24. **[Rust/Build-SharedTarget] 共享 `CARGO_TARGET_DIR` 时严禁在多 worktree 并发跑 `cargo`**：
    - Why: 多 worktree 共享同一 `CARGO_TARGET_DIR` 并发运行 `cargo` 会争抢 build-script 锁、覆写指纹缓存与 `resource.lib`，并放大 Windows 页面文件压力引发假失败或 `os error 1455`；无编译阶段的静写容易漏掉变量 move 后借用（`E0382`）与重复 `mod` 定义（`E0428`）。
    - Rule: 严禁在并行工兵 worktree 中各自跑 `cargo`（工兵阶段仅做只读静态核对，必查 `into_iter` 等移动后借用与重复测试 `mod` 定义）；合并回主仓后统一在主仓按 `-j 1`/`-j 2` 跑一次增量编译与测试。

25. **[Testing/SSOT-Platform] 跨文件断言同步、Windows CRLF 测试隔离与集成测试特征门控**：
    - Why: 升级版本号或增减 `TOOL_NAMES` 时，分散在 HTML/UI 契约/E2E/单测里的旧字面量会连锁失败；Windows 默认 `core.autocrlf=true` 会将测试 Git 仓检出内容转为 `\r\n` 造成换行断言失配；依赖 `private-ext` 的集成测试缺少文件级 `#![cfg(feature = "private-ext")]` 会击穿公开渠道全量 `cargo test --no-default-features`。
    - Rule: 变更版本 SSOT 或 `TOOL_NAMES` 数量时须全仓检索同步所有硬编码断言（含 `index.html`、`ui_contract.test.ts`、`mcp_tools_contract_test.rs`、`test_support.rs`、`e2e_mcp_tunnel_test.rs`）；Git 相关单测创建临时仓须显式配置 `core.autocrlf=false` 并规范化换行断言；私有特征集成测试文件顶部必挂 `#![cfg(feature = "private-ext")]`（严禁删测绕过公开渠道门禁）。
