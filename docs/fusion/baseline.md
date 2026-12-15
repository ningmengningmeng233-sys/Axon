# 智枢（LingoHub）v2.2.0 融合基线与打包机制报告

- **基线日期**：2026-12-15
- **工作分支**：`fusion/v2.2.0`（切自 `dev/web-edits@afff9078cb81531972211a2efd1654ad5eb76869`；`main` 位于 `bcec943`，严禁触碰）
- **工具链版本**：Node `v24.19.0`、Rust `rustc 1.100.0` / `cargo 1.100.0`
- **Rust 编译环境**：`. 'F:\AI\tools\rust\env.ps1'` 与 `$env:CARGO_TARGET_DIR = 'F:\AI\tools\rust\target-lingoball'`

---

## 1. 仓库工作树与隔离保护约定

- `fusion/v2.2.0` 源码工作树干净，原有 6 项历史未跟踪交接/设计草稿保持原样（所有融合工单严禁修改、删除或误提交）：
  1. `.agents/specs/20261214-ui-verify-speed-recovery.md`
  2. `docs/HANDOFF-R2-多工作区与后续优化.md`
  3. `docs/HANDOFF-R2B-多工作区前端接力.md`
  4. `docs/HANDOFF-v2.1.0-交接文档.md`
  5. `docs/REVIEW-v2.1.0-web-edits.md`
  6. `文档/柠檬/设计/`
- 严禁修改对象：`main` 分支、桌面「智枢-使用版」、`Claude-Cage` 仓库、`F:\AI\tools\gemini-web2api-go` 独立版及其运行配置/DB/密钥、以及用户真实 `%APPDATA%\AGY Lab` / `%APPDATA%\Antigravity`。

---

## 2. 自动化测试基线与 F00 竞态修复

| 检查命令 | 基线结果 | 备注 |
|---|---|---|
| `npx tsc --noEmit` | **通过（0 错误）** | exit code `0` |
| `npm test` | **121 / 121 通过** | 覆盖 `approve.test.ts`、`ball_state.test.ts`、`ball_menu.test.ts`、`ui_contract.test.ts`、`analytics.test.ts`、`glisse_glass.test.ts`、`charts.test.ts`、`gemini-extension/tests/session_sync.test.mjs` |
| `npm run build` | **通过** | Vite 构建产出 21 个文件（`44 modules transformed`） |
| `node scripts/check_release_bundle.mjs` | **通过** | `dist=838248 bytes (818.60 KiB <= 840 KiB [860160 B]), distFiles=21, scanned=99 files` |
| `cargo test --locked -j 1 -- --test-threads=4` | **385 / 385 通过** | lib 单元测试 `321` + 17 个集成测试文件 `64` |
| `node scripts/measure_fusion.mjs --self-test` | **24 / 24 通过** | `{ "selfTestsPassed": 24 }` |

### `tests/security_approval_checkpoint_test.rs` 第 48–49 行竞态核实与修复

- **现象**：历史后台运行曾观察到 `approval_parked_retry_reminder_kill_switch_red_no_whitelist_and_binary_chunk_token_contract` 第 49 行偶现 `left: 0, right: 1`。
- **根因**：测试配置 `park_after = 40ms`、`remind_after = 90ms`。`approval.rs:427-430` 异步 `tokio::spawn` 一个 `sleep(90ms)` 任务触发提醒；主测试在 `wait_timeout = 40ms` 超时返回 `ParkedRetry` 后固定 `sleep(70ms)`（理论总时间 `110ms`，仅比 `90ms` 宽 `20ms`）。在 Windows 默认 `15.625ms` 时钟节拍与 `current_thread` 首轮 poll 起算偏差下，主任务先于提醒回调读取 `reminders` 即可出现 `0`。
- **F00 修复**：保持 `park_after = 40ms`、`remind_after = 90ms` 语义完全不变，将第 48–49 行固定 `sleep(70ms)` 改为有界轮询（每 `10ms` 检查一次、上限 `500ms` 等待 `reminders.load(Ordering::SeqCst) == 1`），确认触发后继续等待 `30ms` 断言仍为 `1`（不重复触发）。连续 10 轮 `cargo test --locked -j 1 --test security_approval_checkpoint_test` 实测 `0` 失败。

---

## 3. 体积基线与 `scripts/measure_fusion.mjs` 预算演算

### 3.1 `afff907` 精确体积实测

- **前端 `dist/` 递归总字节**：**`838,248 B`**（`818.60 KiB`，共 21 个文件）
  - 硬上限：`860,160 B`（`840 KiB`），当前硬余量 **`21,912 B`**
  - 内部建议线：`858,112 B`（预留 `2,048 B`），当前可用余量 **`19,864 B`**
- **Windows 轻量精简版 ZIP**（`release-dist/智枢试验版-v2.2.0-Windows轻量精简版.zip`）：**`5,226,635 B`**
  - 硬上限：`5,242,880 B`（`5 MiB`），当前硬余量 **`16,245 B`**
  - 内部建议线：`5,238,784 B`（预留 `4,096 B`），当前可用余量 **`12,149 B`**

<details>
<summary>dist/ 21 个构建产物与 release-dist/ 现有发行产物只读明细</summary>

| `dist/` 文件相对路径 | 字节数 |
|---|---:|
| `dist/approve.html` | 2,979 |
| `dist/ball-menu.html` | 3,835 |
| `dist/ball.html` | 2,336 |
| `dist/dashboard.html` | 19,107 |
| `dist/edge-dock.html` | 1,844 |
| `dist/index.html` | 47,300 |
| `dist/a/approve.css` | 6,311 |
| `dist/a/approve.js` | 7,921 |
| `dist/a/ball.css` | 8,856 |
| `dist/a/ball.js` | 16,640 |
| `dist/a/ballMenu.css` | 12,542 |
| `dist/a/ballMenu.js` | 14,799 |
| `dist/a/dashboard.css` | 62,242 |
| `dist/a/dashboard.js` | 160,804 |
| `dist/a/edgeDock.css` | 6,846 |
| `dist/a/edgeDock.js` | 6,390 |
| `dist/a/main.css` | 104,875 |
| `dist/a/main.js` | 217,584 |
| `dist/a/orb_canvas.js` | 22,229 |
| `dist/a/s.css` | 7,871 |
| `dist/a/s.js` | 104,937 |
| **合计（21 个文件）** | **838,248** |

`release-dist/` 与 `release-portable/` 基线产物（只读核对）：
- `release-portable/LingoHub.exe`：`10,893,312 B`
- `release-dist/智枢试验版-v2.2.0-Windows轻量精简版.zip`：`5,226,635 B`
- `release-dist/智枢试验版-v2.2.0-Windows开箱即用版.zip`：`24,646,038 B`
- `release-dist/智枢-Gemini网页伴侣扩展.zip`：`425,080 B`

</details>

### 3.2 `node scripts/measure_fusion.mjs plan 30720` 实测预算表

以 `P0-03` 净省 `30,720 B`（`30 KiB`）为例，各分档累计预算如下：

| 分档 | 含模块 | 预计 ZIP（B） | ZIP 硬余量（B） | 预计 dist（B） | dist 硬余量（B） | 距目标 ZIP（5,238,784）仍需净省 |
|---|---|---:|---:|---:|---:|---:|
| `P0` | `P0-01 + P0-02` | 5,202,059 | 40,821 | 838,248 | 21,912 | 0 B（累计需省 0 B） |
| `L0` | `+ B01` | 5,210,251 | 32,629 | 839,272 | 20,888 | 0 B（累计需省 2,187 B） |
| `adapter` | `+ B02` | 5,214,347 | 28,533 | 840,296 | 19,864 | 0 B（累计需省 6,283 B） |
| `L1` | `+ B03` | 5,217,419 | 25,461 | 846,440 | 13,720 | 0 B（累计需省 9,355 B） |
| `L2` | `+ B04` | 5,220,491 | 22,389 | 852,584 | 7,576 | 0 B（累计需省 12,427 B） |
| `L3` | `+ P1-01 + P1-02` | 5,238,923 | 3,957 | 856,680 | 3,480 | 139 B（累计需省 30,859 B） |

> 注：若 `P0-03` 净省达到 `30,859 B`，`L3` 可同时满足 `5,238,784 B` 内部建议线；若净省在 `26,763 B` ~ `30,858 B` 之间，则 `L3` 满足 `5,242,880 B` 硬上限但 `measure` 返回码 `2`（进入 `HOLD_FOR_REVIEW` 分档裁决）。

---

## 4. 正式打包流程与三轮独立测量隔离机制

核查 `scripts/check_release_bundle.mjs`、`scripts/package_release.mjs` 与 `scripts/package_release_mac.sh` 确认：

1. **发布编译与路径重映射**：
   - 前端构建：`npm run build` → 输出至 `dist/`，随后由 `node scripts/check_release_bundle.mjs` 校验 `dist <= 860,160 B`、品牌锚点（4 处）、无 `wm-verify` / 禁用词、源码零 `TODO`/`FIXME`/`unimplemented!`。
   - Rust 编译：`RUSTFLAGS = (node scripts/package_release.mjs --print-rustflags).Trim()`（至少 10 个 `--remap-path-prefix` 抹除本机路径），执行 `cargo build --release --features custom-protocol -j 2`，并将产物 `LingoHub.exe` 复制到 `release-portable/LingoHub.exe`。
   - 打包阶段：`node scripts/package_release.mjs --require-remap`：
     - 对 `release-portable/LingoHub.exe` 进行二进制隐私扫描（拦截 `e2e-test-hooks`、Windows 用户目录前缀、当前用户名、工作区/Cargo/Rustup 路径）；
     - 校验 `THIRD_PARTY_NOTICES.md` 包含 `0kzh/glisse`、`Sword-New-New/Gemini-Bridge`、`zexadev/gemini-web2api-go` 的 MIT 声明；
     - 在 `release-dist/_stage/` 组装三类归档并输出到 `release-dist/`：
       1. `智枢试验版-v2.2.0-Windows轻量精简版.zip`（含 `LingoHub.exe`、`portable.flag`、`使用说明.txt`、`THIRD_PARTY_NOTICES.md`、`docs/新手教程/*.txt`，**不含**截图、扩展、`cloudflared.exe`、`gemini-web2api-go.exe`、`scripts/measure_fusion.mjs`、`vendor/`、`experiments/`；强制校验 `<= 5,242,880 B`）；
       2. `智枢-Gemini网页伴侣扩展.zip`（`chromium/` + `firefox/` + `THIRD_PARTY_NOTICES.md` + `扩展安装说明.txt`）；
       3. `智枢试验版-v2.2.0-Windows开箱即用版.zip`（当存在 `cloudflared.exe` 时组装全量包，含截图、`data/bin/cloudflared.exe`、`bin/gemini-web2api-go.exe` 及伴侣扩展）。
2. **绝不覆盖桌面「智枢-使用版」的三轮隔离测量方案**：
   - `package_release.mjs` 默认读写仓库内 `release-portable/LingoHub.exe` 与 `release-dist/`，**不会**自动写入桌面路径；但 `measure_fusion.mjs measure <dist1> <zip1> <dist2> <zip2> <dist3> <zip3>` 严格要求 3 组互不嵌套且 `dev/ino` 唯一的文件对象。
   - 因此后续 `P0-03` 与 `R01` 执行三轮测量时：
     1. 在项目外临时测量目录（如 `<appDataDir>/scratch/teamwork/measure_tmp/<tag>/run{1,2,3}/`）准备 3 个独立子目录；
     2. 每轮分别执行独立重建（`npm run build` + `cargo build --release ...` + 复制至 `release-portable/LingoHub.exe` + `node scripts/package_release.mjs --require-remap`），紧接着将该轮的 `dist/` 递归拷贝到 `run{i}/dist/`、将 `release-dist/智枢试验版-v2.2.0-Windows轻量精简版.zip` 拷贝到 `run{i}/lite.zip`（确保 3 份 ZIP 各自拥有独立 inode 且不在同一目录嵌套）；
     3. 三轮完成后执行 `node scripts/measure_fusion.mjs measure run1/dist run1/lite.zip run2/dist run2/lite.zip run3/dist run3/lite.zip`，全程**零触碰**桌面「智枢-使用版」。
3. **打包禁入清单（供 `B02` / `R01` 加固 `check_release_bundle.mjs` 与 `package_release.mjs`）**：
   - `scripts/measure_fusion.mjs`、`vendor/webquota/**`、`runtime/python/**`、`experiments/fusion/**` 严禁进入轻量版或伴侣扩展；`cage_trust` / `fusion-p1` 相关实现在关闭 `fusion-p1` 时不得出现在轻量版产物中。

---

## 5. `Cargo.toml` 依赖与特征核查摘要（供 `P0-03` 参考）

- **Profile 锁定不变**：`opt-level = "z"`、`lto = true"`、`codegen-units = 1`、`strip = true`、`panic = "abort"`。
- **`tokio = { version = "1", features = ["full"] }`（`Cargo.toml:33`）**：
  - 全仓源码未使用 `tokio::signal`、`tokio::fs`、`tokio::io::stdin/stdout/stderr` 与 `parking_lot`；
  - `tokio/full` 是 `tokio/parking_lot` 与 `tokio/signal`（含 `signal-hook-registry`）的唯一启用源；
  - `fs`、`rt-multi-thread`、`io-std` 等仍被 `tauri` / `reqwest` / `ngrok` 等传递依赖启用，`P0-03` 需逐一通过 `cargo tree --locked --target x86_64-pc-windows-msvc --features custom-protocol` 做单变量对照验证。
- **`windows = "0.62"`（`Cargo.toml:71-91`）**：当前已启用 `Win32_Security_Cryptography`、`Win32_Security_WinTrust`、`Win32_System_JobObjects` 等特征，尚未启用 `Win32_System_Registry`（由 `P1-01` 按最小特征增量引入并单独记账）。
