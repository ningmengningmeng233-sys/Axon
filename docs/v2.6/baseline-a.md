# AXON v2.6.0 基线 A 实测报告（P0-01 · v2.5.1 / d456bf7）

- **测量日期**：2026-12-30（UTC `2026-12-30T19:55:06Z` – `2026-12-30T20:19:43Z`）
- **基线提交**：`d456bf770a85b0539197da427612fbbd2a1ba2f3`（短 SHA `d456bf7`， detached 独立隔离 worktree，未污染主仓并行改动）
- **产品版本**：`2.5.1`（`channel: "public"`）
- **隔离原则**：使用独立 `CARGO_TARGET_DIR=<RUST_TOOLS_DIR>\target-baseline-a` 与独立输出目录 `<RUST_TOOLS_DIR>\out-baseline-a`、`out-baseline-a-r1` / `r2` / `r3`；全程未触碰现网运行中的桌面版 `Axon.exe` 或任何用户主号配置。测毕已先断开 `node_modules` junction 并移除临时 worktree。
- **签名状态**：本地无商业代码签名证书、未执行 `tauri-action` Ed25519 更新包签名（未签名便携二进制 / ZIP）。
- **路径脱敏说明**：本文档以 `<RUST_TOOLS_DIR>`、`<WORKTREE_DIR>`、`<TARGET_DIR>`、`<OUT_DIR>` 代替本机真实绝对路径。

---

## 1. 固定构建参数、工具链与锁文件

### 1.1 工具链与宿主环境
- OS：`Microsoft Windows 11 专业版`（`10.0.26300`，Build `26300`，`64-bit`）
- `rustc`：`1.100.0 (0ef1bc386 2026-11-09)`（host `x86_64-pc-windows-msvc`，LLVM `23.1.5`）
- `cargo`：`1.100.0 (3acc79c0c 2026-11-05)`
- `node`：`v24.19.0` / `npm`：`10.8.2`
- 编译器/链接器（来自 `env.ps1`）：`CC/CXX=clang-cl`、`AR=llvm-lib`、`RC=llvm-rc`、`LINKER=lld-link`、`xwin` sysroot

### 1.2 锁文件 SHA-256
| 文件 | 字节数 | SHA-256 |
|---|---:|---|
| `src-tauri/Cargo.lock` | — | `D74C35B19A494480D285D7F1BF49FF24F5E09955AAF6FBAF7D6CC520F2DA4622` |
| `pnpm-lock.yaml` | `26,239` | `71582E9EC00F176AC518862599D723EF0A4BEFB11FC79BD800D41FEF28C7196D` |

### 1.3 编译特性与构建命令
- **前端构建环境**：`VITE_PUBLIC_DIST=1`、`VITE_FUSION_TIER=L3`、`VITE_ENABLE_B04=1`、`VITE_ENABLE_P1=1`（`vite v6.4.6`，`81 modules transformed`，耗时 `9.44s`）
- **生成 `dist-public/channel.json`**：`{"channel":"public","version":"2.5.1","gitSha":"d456bf7","builtAt":"2026-12-30T19:55:18.062Z"}`
- **Rust 构建配置**：`src-tauri/tauri.public.conf.json`（`frontendDist = "../dist-public"`, `beforeBuildCommand = ""`）
- **Rust 编译命令**：
  ```text
  node scripts/release_public.mjs --target-dir <TARGET_DIR> --out-dir <OUT_DIR> --skip-package
  # 内部执行：
  cargo build --release --locked --no-default-features --features custom-protocol,fusion-b04,fusion-p1,private-ext -j 2
  ```
- **Release Profile（未改）**：`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`
- **编译耗时**：Rust `23m 37s`（整体 `1445.5 s`，exit `0`）
- **打包参数与路径重映射**：`--require-remap --public-dist`，共注入 `12` 个 `--remap-path-prefix` 标志；ZIP 压缩方法 `System.IO.Compression.CompressionLevel::Optimal`（`includeBaseDirectory=$false`，`UTF-8`）

---

## 2. 基线 A 现有测试与契约检查状态

| 检查命令 | 退出码 | 结果摘要 | 已有失败 |
|---|---:|---|---|
| `npx tsc --noEmit` | `0` | 通过（0 错误） | 无 |
| `node scripts/check_version_ssot.mjs` | `0` | `check_version_ssot OK: version=2.5.1` | 无 |
| `node scripts/check_ipc_parity.mjs` | `0` | `OK: 156/156 IPC commands matched (0 drift)` | 无 |
| `node --test scripts/scan_binary_privacy.test.mjs` | `0` | `20/20` 通过（未加载 `env.ps1` 时运行期规则含 3 项，共 20 条） | 无 |
| `node gemini-extension/build_overlay.mjs --check` | `0` | `src/bridge_overlay.js (409377 B)` 与 `src/overlay/*` 完全同步 | 无 |
| `npm test` | `0` | `225/225` 通过（`0 fail / 0 skipped / 0 todo`，`6326.1 ms`） | 无 |
| `node scripts/check_release_bundle.mjs --dir=dist-public --channel=public` | `0` | `core=883509 B <= 1228800 B`, `lazyLocales=128125 B <= 184320 B`, `distFiles=29`, `docsChecked=9`, `scanned=314 files` | 无 |

> 注：基线 A 阶段按任务范围未额外重跑 `cargo test`（Rust 全量测试将在后续模块集成回归中执行）；上述 JS/TS/契约/打包门禁**0 项已有失败**。

---

## 3. 核心体积指标（对照硬上限与旧版历史值）

| 公开指标 | 旧版历史参考（总工单） | 基线 A 实测 | 硬上限 | 余量（硬上限 − 基线 A） | 状态 |
|---|---:|---:|---:|---:|---|
| Windows Lite ZIP（3 次打包最大值） | `6,252,376 B` | **`6,252,383 B`** | `6,291,456 B` | **`39,073 B`**（`38.16 KiB`） | 达标（极紧） |
| `Axon.exe` 原始字节 | — | **`12,887,040 B`** | — | — | 基线记录 |
| `Axon.exe` ZIP 压缩后字节 | — | **`6,234,432 B`** | — | — | 占 Lite ZIP `99.71%` |
| 核心前端（`dist-public/` 不含 `a/i18n-*.js`） | `883,509 B` | **`883,509 B`** | `1,228,800 B` | **`345,291 B`**（`337.20 KiB`） | 达标 |
| 英文懒加载包（`a/i18n-en.js`） | `128,125 B` | **`128,125 B`** | `184,320 B` | **`56,195 B`**（`54.88 KiB`） | 达标 |
| 前端总计（含懒加载包，30 文件） | — | `1,011,634 B` | — | — | 仅供参考 |

- **`Axon.exe` SHA-256**：`F5E8DD1C18B900E8173AFDE55A63DAA57B0A453DAE4CFE7E924772553472949E`
- **备注**：基线 A 实测 Lite ZIP 比总工单记录的历史值高 `+7 B`（`6,252,383 B` vs `6,252,376 B`），前端核心与英文懒加载包与历史值**逐字节完全一致**。

---

## 4. 三次独立 ZIP 打包实测（仅衡量打包波动）

> **方法与口径声明（遵循裁决 2）**：固定同一份基线 A 编译产物 `Axon.exe`（SHA-256 恒为 `F5E8DD1C...2949E`），先后 3 次调用 `scripts/package_release.mjs --require-remap --public-dist --exe <exe> --out-dir <out-r1|r2|r3>`，每次均从全新的 `_staging-*` 暂存目录独立装配资源并重新压缩生成 ZIP（绝未复制 ZIP 凑数）。**下表结果仅衡量 ZIP 打包波动，不代表“三次独立 Rust 编译可复现”。**

| 轮次 | Lite ZIP 名称 | Lite ZIP 字节 | Lite ZIP SHA-256 | EXE 压缩后字节 | 独立扩展包字节（70 项） | 扩展包 SHA-256 |
|---|---|---:|---|---:|---:|---|
| `r1` | `智枢-v2.5.1-Windows轻量精简版.zip` | `6,252,383` | `EF8C30C366E300D8F30F903326B20F7FFC509962327404D8F4DC5442A8DD8A2F` | `6,234,432` | `550,634` | `31B16E90F9E707DC7412698D8705A01C5750EFACD13E1D55F975E670A8267AE1` |
| `r2` | `智枢-v2.5.1-Windows轻量精简版.zip` | `6,252,383` | `3D7D72E3850AC8462F6D6F6B385290B5959B4539DD1E2B2757BD5BDD3BE7098D` | `6,234,432` | `550,634` | `81BCF8FFBEC80AE10D9383825D8ABDA198F7ECD55A76D6A7AB4B06C19C8A77BD` |
| `r3` | `智枢-v2.5.1-Windows轻量精简版.zip` | `6,252,383` | `C413D6E9EEEA318D36DF1DC4991259E471EB167A1E6BEDD386E83366CEBBA402` | `6,234,432` | `550,634` | `DE993DB1F8166EC304334A5D08C92387D0E4E64D49B48BDEF8F1879A8DD2A89A` |
| **汇总** | 最大值 / 极差 | **`6,252,383`** / `0 B` | 差异系 ZIP 条目时间戳 | `6,234,432` | `550,634` | 差异系 ZIP 条目时间戳 |

- **开箱即用 Full ZIP**：本次隔离 worktree 不含 `cloudflared.exe`，按脚本既有逻辑输出 `SKIPPED FULL ZIP`（不影响基线 A Lite 测量）。

### 4.1 Lite ZIP 完整资源清单（8 条目，`r1/r2/r3` 逐项一致）
| ZIP 内路径 | 原始字节 | 压缩后字节 |
|---|---:|---:|
| `智枢\Axon.exe` | `12,887,040` | `6,234,432` |
| `智枢\docs\新手教程\1-先看我-3步打开智枢.txt` | `4,385` | `2,145` |
| `智枢\docs\新手教程\2-云电脑用户-把智枢连到Muse.txt` | `5,859` | `2,818` |
| `智枢\docs\新手教程\3-DSH与ZCode用户-看额度和花费.txt` | `3,606` | `1,970` |
| `智枢\docs\新手教程\4-连不上怎么办-8条自查表.txt` | `5,411` | `2,699` |
| `智枢\portable.flag` | `0` | `0` |
| `智枢\THIRD_PARTY_NOTICES.md` | `25,954` | `4,922` |
| `智枢\使用说明.txt` | `3,635` | `2,087` |

---

## 5. 前端 `dist-public/` 资源明细（30 文件，`ASSET_REPORT.public.json`）

<details>
<summary>展开查看全部 30 个前端产物字节数</summary>

| 路径 | 字节数 |
|---|---:|
| `a/analytics_views.js` | `20,559` |
| `a/approve.css` | `16,116` |
| `a/approve.js` | `11,841` |
| `a/ball.css` | `8,728` |
| `a/ball.js` | `16,684` |
| `a/ballMenu.css` | `12,758` |
| `a/ballMenu.js` | `15,087` |
| `a/bridge_fp_view.js` | `7,126` |
| `a/dashboard.css` | `40,863` |
| `a/dashboard.js` | `92,579` |
| `a/edgeDock.css` | `6,466` |
| `a/edgeDock.js` | `6,446` |
| `a/engines_view.js` | `4,897` |
| `a/fingerprint_view.js` | `50,640` |
| `a/hub_wizard.js` | `35,899` |
| `a/i18n-en.js`（懒加载英文包） | `128,125` |
| `a/main.css` | `94,104` |
| `a/main.js` | `177,484` |
| `a/orb_canvas.js` | `22,229` |
| `a/s-charts.js` | `29,921` |
| `a/s-core.css` | `19,743` |
| `a/s-core.js` | `99,181` |
| `a/webquota_view.js` | `37,671` |
| `approve.html` | `3,368` |
| `ball-menu.html` | `3,930` |
| `ball.html` | `2,328` |
| `channel.json` | `94` |
| `dashboard.html` | `18,713` |
| `edge-dock.html` | `1,837` |
| `index.html` | `26,217` |

</details>

---

## 6. 23 条二进制隐私扫描规则实测基线

- **实测结果（加载 `env.ps1` 后执行 `release_public.mjs` 与 3 次 `package_release.mjs`）**：
  ```text
  DEEP_BINARY_PRIVACY_SCAN_OK (Axon.exe, 12887040 bytes, 0 leaks across 23 rules)
  ```
- **23 条规则明细（17 条静态 SSOT + 6 条动态运行期，详见 `scripts/scan_binary_privacy.mjs`）**：
  - **静态通用规则（7 条）**：本机常见用户目录与构建路径前缀（Windows / macOS / Linux Runner 路径前缀、本机外置构建盘前缀边界正则、默认构建产物与 E2E 测试桩标记）
  - **静态公开版专有规则（10 条，`publicOnly: true`）**：私有代理/网关/工具链/个人域名与联系邮箱正则规则（定义于 `scripts/scan_binary_privacy.mjs` 的 `publicOnly` 清单）
  - **动态运行期规则（6 条，由 `buildRuntimePrivacyRules` 生成）**：`workspace_root`、`user_home`、`env_CARGO_HOME`、`env_RUSTUP_HOME`、`env_CARGO_TARGET_DIR`、`runtime_username`
- **注**：在未加载 `env.ps1` 的默认 shell 中，因缺少 `CARGO_HOME`、`RUSTUP_HOME`、`CARGO_TARGET_DIR` 三个环境变量，`scan_binary_privacy.test.mjs` 显示为 `20 rules`；加载 `env.ps1` 执行正式构建与打包扫描时完整生效全部 **23 条规则**，扫描编码覆盖 ASCII/Latin-1、UTF-8（非 ASCII）、UTF-16LE 偶偏移与奇偏移，实测 **0 泄漏**。
