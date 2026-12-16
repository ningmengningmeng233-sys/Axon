# 智枢（LingoHub）v2.2.0 待 macOS 实机验证清单

> **重要状态声明**：本清单所列全部条目在 Windows 开发主机周期内（截至提交 `82ad24f34b60e98924f35c6c92404914616790e6`）**仅完成了静态代码兼容与条件编译结构核对**，**均【未在 macOS 实机验证】**。在 Apple Silicon（M1–M4）与 Intel（x86_64）macOS 实机完成逐项实测并签收前，**严禁**将以下任一项标注为“已通过”。

---

## 1. 平台驱动与悬浮球窗口行为（`src-tauri/src/platform/mac.rs`）

| 编号 | 验证项 | 代码定位 | 实机验证方法与通过标准 | 状态 |
|---|---|---|---|---|
| **MAC-01** | `LingoBallPanel` 非激活悬浮面板 | `platform/mac.rs:144-229` | 点击悬浮球、悬浮菜单与边缘停靠胶囊时，不抢占当前前台编辑器/浏览器焦点；全屏应用切换与多桌面（Spaces）切换时 `can_join_all_spaces` 与 `full_screen_auxiliary` 表现正常 | **未在 macOS 实机验证** |
| **MAC-02** | 防截屏隐私模式（`set_capture_stealth`） | `platform/mac.rs:171-192` | 启用防截屏后触发 macOS 系统截屏/录屏，确认受保护窗口呈 `NSWindowSharingType::None` 不可见状态；关闭后恢复 `ReadOnly` | **未在 macOS 实机验证** |
| **MAC-03** | 液态玻璃毛玻璃（`apply_window_vibrancy`） | `platform/mac.rs:231-235` | 验证 `Effect::HudWindow` 在 4 套液态玻璃皮肤（含深/浅色外观）及 Retina 2x 缩放下的圆角、模糊、对比度与性能（无拖卡） | **未在 macOS 实机验证** |
| **MAC-04** | 系统休眠唤醒通知（`NSWorkspaceDidWakeNotification`） | `platform/mac.rs:237-257` | 合盖休眠 30s+ 后唤醒，确认 `WakeObserver` 正常回调且不崩溃，隧道与网页额度看门狗按预期恢复 | **未在 macOS 实机验证** |
| **MAC-05** | 防息屏与原生提示（`caffeinate` / `osascript`） | `platform/mac.rs:36-94` | 验证连接保持期间 `/usr/bin/caffeinate -i -s -w <pid>` 拉起与退出回收无残留；致命弹窗与系统通知权限行为正常 | **未在 macOS 实机验证** |
| **MAC-06** | 发布态 WebView 调试禁用 | `platform/mac.rs:96-107` | 发布版中对 `WKWebView` 调用 `setInspectable: NO`，确认右键不出现「检查元素」且 Safari Web Inspector 不可挂载 | **未在 macOS 实机验证** |

---

## 2. 客户端配置唯一所有权与原子事务（`B01`：`connect.rs` & `client_tx.rs`）

| 编号 | 验证项 | 代码定位 | 实机验证方法与通过标准 | 状态 |
|---|---|---|---|---|
| **MAC-07** | macOS 客户端路径定位 | `connect.rs:74-97` | 验证 `lab` 解析为 `~/Library/Application Support/AGY Lab/model-connections.json`、`original` 解析为 `~/Library/Application Support/Antigravity/model-connections.json`，并联动同目录下 `native-model-slots.json` | **未在 macOS 实机验证** |
| **MAC-08** | 同卷 `rename` + 目录 `fsync` 原子替换 | `client_tx.rs:653-750, 752-772` | APFS 卷上验证写入同目录 `.lh-stage-*` 临时文件（`mode 0o600`）→ `sync_all()` → `fs::rename` → 父目录 `File::open(parent).sync_all()`；不向客户端目录写新 `.bak-lingohub-*` 或 `.lingohub-meta.json` | **未在 macOS 实机验证** |
| **MAC-09** | `flock` 跨进程独占锁与私有目录权限 | `client_tx.rs:642-651, 782-877` | 验证 `<state>/fusion/v1/{owners,tx,locks}` 目录权限 `0o700`、状态/锁文件权限 `0o600`；双进程并发对同一 `targetId` 发起预览/提交时 `libc::flock(LOCK_EX | LOCK_NB)` 正确互斥并返回 `BUSY`（且无同键死锁） | **未在 macOS 实机验证** |
| **MAC-10** | 历史清理与客户端实机重载 | `client_tx.rs` / `slots.rs` | 在 macOS 版 AGY Lab / Antigravity 中验证接入、清理历史孤儿槽位、两次重启/重载客户端后自定义模型下拉框完整可用，撤回后精确恢复基准 `H1`（LF / UTF-8 BOM 保真） | **未在 macOS 实机验证** |

---

## 3. 增强引擎托管生命周期与系统 TLS 根证书（`B02` & `P0-03`/`3a13e4d`/`7be7ad2`）

| 编号 | 验证项 | 代码定位 | 实机验证方法与通过标准 | 状态 |
|---|---|---|---|---|
| **MAC-11** | 多实例 `flock` 锁与私有实例目录 | `webquota/instance.rs:92-114, 383-525` | 验证 `<state>/fusion/v1/instances/<instanceId>/` 权限 `0o700`/`0o600` 与 `flock` 互斥，不同实例端口/DB/日志完全隔离 | **未在 macOS 实机验证** |
| **MAC-12** | `process_group(0)` + 父端存活管道 `FD_CLOEXEC` 与 EOF 自退 | `webquota/supervisor.rs:125-193, 839-877` | 验证拉起 `gemini-web2api-go` 时写端描述符正确设置 **`libc::FD_CLOEXEC`**（子进程不继承写端 FD）；对父进程执行正常退出、紧急断开（`killpg(pgid, SIGKILL)`）及 `kill -9` 强杀模拟崩溃时，子进程收到管道 EOF 并在 10s 内使子进程树与新增监听端口全部归 `0` | **未在 macOS 实机验证** |
| **MAC-13** | Unix Socket 禁重绑（`SO_REUSEADDR = 0`） | `webquota/discovery.rs:126-146` | 验证 `bind_exclusive_loopback` 在端口已占用时稳定失败、不发生端口劫持或双绑 | **未在 macOS 实机验证** |
| **MAC-14** | macOS 网关二进制下载、SHA-256 与非符号链接校验 | `webquota/gateway_bin.rs:29-38, 100-170` | 在 Apple Silicon (`darwin_arm64`) 与 Intel (`darwin_amd64`) 验证自动拉取 `v4.34.1` 校验哈希、拒绝符号链接替换并赋予执行权限后正常启动 | **未在 macOS 实机验证** |
| **MAC-15** | `rustls-tls-native-roots` macOS 根证书链 & `dirs` 7 | `src-tauri/Cargo.toml:41, 62, 98` | `P0-03`/`3a13e4d` 将 `reqwest` 切换为 `rustls-tls-native-roots`（依赖 macOS `Security.framework`，移除 `reqwest/json` 改用 `serde_json`）并升级 `dirs = "7"`。必须在干净 macOS 上验证首次 HTTPS 请求（下载 `gemini-web2api-go` / `cloudflared` / `tokscale`、汇率 API、remote config）及标准目录解析均无报错 | **未在 macOS 实机验证** |

---

## 4. 安全边界与分档条件编译隔离

| 编号 | 验证项 | 代码定位 | 实机验证方法与通过标准 | 状态 |
|---|---|---|---|---|
| **MAC-16** | `PathGuard` / `write_policy` Unix 符号链接边界 | `security/path_guard.rs` / `write_policy.rs` | 验证 macOS 下软链接/硬链接逃逸、工作区外路径、`HardBlocked` 6 类外壳与 `RequireSingleApproval` 19 类配置文件全部正确拦截与落盘 | **未在 macOS 实机验证** |
| **MAC-17** | `fusion-p1` 与 `fusion-b04` 在 macOS 条件编译隔离 | `monitor/mod.rs:1-6`、`lib.rs:410,567,738,6889,6898,7399,7452`、`webquota/{metrics,mod}.rs`、`vite.config.ts:13-17` | 确认 `#[cfg(all(windows, feature = "fusion-p1"))]` 在 macOS 目标下完全不编入 `cage.rs`/`cage_trust.rs` 且仪表板静默隐藏 Cage 卡片；同时验证 `--features custom-protocol,fusion-b04` 与 `--features custom-protocol` 在 macOS 下编译通过且 `B04` 图表/批量开关行为一致 | **未在 macOS 实机验证** |

---

## 5. macOS 编译、测试、签名与打包流水线（`package_release_mac.sh` & `.github/workflows/release.yml`）

| 编号 | 验证项 | 代码/脚本定位 | 实机验证方法与通过标准 | 状态 |
|---|---|---|---|---|
| **MAC-18** | macOS 目标全量 Rust 单测与集成测试 | `src-tauri/Cargo.toml` | 在 macOS（`aarch64-apple-darwin` 与 `x86_64-apple-darwin`）执行 `cargo test --locked --features fusion-b04 -- --test-threads=4` 与默认 `--locked` 全绿（覆盖全部 **21 个集成测试文件**，含 `gate2_shard1_probe_test`、`gate2_shard1_recheck_probe_test` 与 `gate2_shard2_probe_test`） | **未在 macOS 实机验证** |
| **MAC-19** | `package_release_mac.sh` 三模式打包 | `scripts/package_release_mac.sh:11-27` | 分别以 `TARGET_MODE=arm64`、`x64`、`universal` 执行打包，确认 `lipo -info` 架构完整、路径脱敏检查（`strings` 无 `/Users/runner`/`e2e-test-hooks`）、`codesign --verify --deep --strict` 通过 | **未在 macOS 实机验证** |
| **MAC-20** | 产物洁净与隐私正则门禁 | `scripts/package_release_mac.sh:244,264` | 核验 `智枢-Gemini网页伴侣扩展.zip`、`便携压缩包.zip`、`安装包.dmg` 与 `SHA256SUMS-mac.txt`，确认不包含 `vendor/webquota`、`runtime/python`、`experiments/fusion`、`cage_trust`、`gemini.db` 等禁用项 | **未在 macOS 实机验证** |
| **MAC-21** | Gatekeeper 隔离放行与首次启动体验 | `scripts/package_release_mac.sh:95-145` | 模拟从浏览器下载带 `com.apple.quarantine` 标记的 `.dmg` / `.zip`，在 macOS 15+ 实机验证拖拽安装及「首次打开点我（一键解除苹果拦截）.command」可正常解除隔离并拉起悬浮球 | **未在 macOS 实机验证** |
