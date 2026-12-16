# 智枢（LingoHub）v2.2.0 `R01` 发布测量、分档裁决与审计报告

- **报告日期**：2026-12-16
- **目标分支**：`fusion/v2.2.0`（评估基线提交 `9e8fbc6`，切自 `dev/web-edits@afff907`）
- **发布版本**：`v2.2.0`（Windows x64 隔离验证；macOS 仅静态代码核对，见 [`macos-verification-checklist.md`](./macos-verification-checklist.md)）
- **工具链环境**：Node `v24.19.0`、Rust `rustc 1.100.0` / `cargo 1.100.0`、`RUSTFLAGS` 含 10 个 `--remap-path-prefix` 路径脱敏映射
- **隔离执行声明**：全程未修改 `main` 分支、桌面「智枢-使用版」、`release-portable/`、`release-dist/`、`Claude-Cage` 仓库、`F:\AI\tools\gemini-web2api-go` 与真实 `%APPDATA%`；三轮构建与打包均在项目外隔离临时目录执行。

---

## 1. 结论摘要与分档裁决

| 交付门禁 | 目标阈值 / 要求 | 实测结果 | 裁决结论 |
|---|---|---|---|
| **前端构建体积（`dist/`）** | 硬上限 `<= 860,160 B`；建议线 `<= 858,112 B` | 3 轮均为 **`856,399 B`**（21 文件，极差 `0 B`，硬余量 `+3,761 B` / 建议余量 `+1,713 B`） | **`L3` 通过** |
| **Windows 轻量精简版 ZIP（`L3`）** | 硬上限 `<= 5,242,880 B`；建议线 `<= 5,238,784 B` | 3 轮：`5,364,838 B` / `5,364,839 B` / `5,364,836 B`（`measure_fusion.mjs` 退出码 **`1` `HARD_FAIL`**，超硬上限 **`+121,959 B`**） | **不通过（超硬红线）** |
| **降档重测 `L2`（剥离 `P1`）** | `--features custom-protocol,fusion-b04`，`VITE_FUSION_TIER=L2` | `LingoHub.exe = 11,163,648 B`、`lite.zip = 5,344,664 B`（仍超硬上限 **`+101,784 B`**） | **不通过（超硬红线）** |
| **降档重测 `L1`（剥离 `P1 + B04`）** | `--features custom-protocol`，`VITE_FUSION_TIER=L1` | `LingoHub.exe = 11,163,648 B`、`lite.zip = 5,344,690 B`（仅压缩后 `LingoHub.exe` 单文件已达 **`5,329,618 B`**，超硬上限 **`+101,810 B`**） | **不通过（触发 `SPEC.md` §4.1 停止轻量融合版规则）** |
| **Windows 开箱即用版 & 伴侣扩展（`L3`）** | 无 5 MiB 硬限制；需过隐私脱敏、MIT 声明与隔离校验 | 开箱版 `32,303,318 B`（`30.807 MiB`）、扩展包 `425,080 B`（`415.1 KiB`），均通过 `assertCleanZip` 与 `auditReleaseBinary` | **功能验证成品就绪（待主控统一拍板发布口径）** |
| **自动化回归与安全/隐私审计** | TS / 前端单测 / 扩展 / Rust 全量 / P2 隔离 / 零占位 / 零隐私 | `tsc` 0 错、`npm test` 132/132、Rust `L3` 492/492、P2 52/52、扩展前端全绿、待办/未实现占位 0、隐私命中 0 | **全部通过** |

### 1.1 依据 `SPEC.md` §4.1 的正式裁决

1. **轻量精简版（`<= 5,242,880 B`）强制停发裁决**：
   - `SPEC.md` §4.1 明确规定：`L3` 超限降 `L2`、`L2` 超限降 `L1`、**`L1` 再超限则停止轻量融合版，退回 `L0`（`P0 + 配置修复`）或独立 `P0` 安全维护包**；且 5 MiB 硬红线不可豁免，亦严禁删除 `docs/新手教程/`、`使用说明.txt`、`THIRD_PARTY_NOTICES.md` 或降低安全检查。
   - 因此，**禁止在未压降体积的情况下签发当前 `L3 / L2 / L1` 版本的 `Windows轻量精简版.zip`**。
2. **超限根因精确归因**：
   - `P0-03`（`66fb384`）完成态基线为：`LingoHub.exe = 10,846,208 B`、`lite.zip = 5,188,070 B`（硬余量 `+54,810 B`）。
   - `P1-01 + P1-02`（`fusion-p1`）实际增量：`LingoHub.exe` `+33,792 B`、`lite.zip` `+20,174 B`（接近 `+18,432 B` 预算）。
   - **`B01 + B02 + B03 + B04` 实际增量**：`LingoHub.exe` 从 `10,846,208 B` 增至 `11,163,648 B`（**`+317,440 B`**），`lite.zip` 从 `5,188,070 B` 增至 `5,344,664 B`（**`+156,594 B`**），达到 `SPEC.md` §4.1 给 `B01..B04` 预留总预算（`+18,432 B`）的 **8.5 倍**；且 `fusion-b04` 特性未在 `src-tauri/src/` 中挂载 `#[cfg(feature = "fusion-b04")]` 条件编译，导致关闭 `fusion-b04` 后 `L1` 与 `L2` 二进制体积完全相同（`11,163,648 B`）。
   - 仅 `L1` 的 `LingoHub.exe` 经 Deflate Optimal 压缩后单文件已占 `5,329,618 B`，超过 `5,242,880 B` 上限 `+86,738 B`；叠加固定文本/教程/ZIP 目录头（`15,072 B`）后达到 `5,344,690 B`。
3. **后续可选推进路径（需上游主控决策，不在 `R01` 权限内擅自改动业务代码）**：
   - **路径 A（立即遵循 `SPEC.md` §4.1 退档）**：轻量精简版退回 `L0`（`P0-01/02/03` + 最小化客户端配置修复）或独立 `P0` 安全维护包（`~5.19 MiB <= 5,242,880 B`）；同时全功能 `L3` 仅通过无 5 MiB 限制的「Windows 开箱即用版」与「macOS 版」交付。
   - **路径 B（Rust 侧体积重构后重提 `R01`）**：若轻量版仍需包含 `B01–B03`，需立项重构精简 `src-tauri/src/webquota/`（当前 `client_tx.rs` 3,750 行、`metrics.rs` 1,587 行、`supervisor.rs` +1,013 行、`instance.rs` 968 行、`mod.rs` +1,154 行等新增代码），并给 `B04` 补齐 `#[cfg(feature = "fusion-b04")]` 门控，累计压降至少 `>= 106 KiB` 压缩体积（约 `>= 220 KiB` EXE 体积）后重跑三轮 `measure_fusion.mjs`。

---

## 2. 三轮独立构建实测明细与分档对比

### 2.1 `L3` 候选（`--features custom-protocol,fusion-b04,fusion-p1` + `VITE_FUSION_TIER=L3`）三轮测量

每轮均在独立临时目录执行 `npm run build`、`node scripts/check_release_bundle.mjs`、`cargo clean -p lingoball-v2 --release`、`cargo build --release --features custom-protocol,fusion-b04,fusion-p1 -j 2`、`node scripts/package_release.mjs --require-remap`。

| 轮次 | `dist/` (B) | `dist` 文件数 | `distManifestSha256` | `LingoHub.exe` (B) | `LingoHub.exe` SHA-256 | `lite.zip` (B) | `lite.zip` SHA-256 |
|---:|---:|---:|---|---:|---|---:|---|
| Run 1 | `856,399` | 21 | `705666491653ec927645dcf81f07bfbc8f66ec8824903b9d7c0612fa36c2f0de` | `11,197,440` | `C5D905CC8DD8B667FE804462B1F6B1D01710165DFB88488912BAD8E58D1544D0` | `5,364,838` | `1FB33E6A238E396AD81366CC417C95434C4B7E9403B5634F6DC6456A4A614C4E` |
| Run 2 | `856,399` | 21 | `705666491653ec927645dcf81f07bfbc8f66ec8824903b9d7c0612fa36c2f0de` | `11,197,440` | `9B9BB49A71BA530BA3D6A0FE65011AAC6FE8CFE7071A1EA9AC39BC0A055A5B3E` | `5,364,839` | `431AE3B2006A99C4BC5447B80B04F11B6F3A64FA1F65627C1CB19174C6844B58` |
| Run 3 | `856,399` | 21 | `705666491653ec927645dcf81f07bfbc8f66ec8824903b9d7c0612fa36c2f0de` | `11,197,440` | `E3FD3588E47DA72B52A0183DDE8B0429E757B12F8AEA65C31EB01D7A9AED6BC9` | `5,364,836` | `42D44BE00355053BCEA7E4A1668D60A7E4401CAFDDC906B5DF48425E73269317` |

**`node scripts/measure_fusion.mjs measure` 原始输出摘要**：
- `code`: **`1`**（`result: "HARD_FAIL"`）
- `reasons`: **`["zip_HARD_LIMIT"]`**
- `metrics.zip`: `min = 5,364,836 B`, `max = 5,364,839 B`, `spread = 3 B`（<= 4,096 B），`hardRoom = -121,959 B`，`targetRoom = -126,055 B`
- `metrics.dist`: `min = 856,399 B`, `max = 856,399 B`, `spread = 0 B`，`hardRoom = +3,761 B`，`targetRoom = +1,713 B`

### 2.2 降档对照测量（`L3` vs `L2` vs `L1` vs `P0-03` 基线）

| 档位 | Cargo Features | Vite 环境变量 | `dist/` (B) | `LingoHub.exe` (B) | `lite.zip` (B) | `exe` 内压缩字节 (B) | 相对 `5,242,880 B` 余量 |
|---|---|---|---:|---:|---:|---:|---:|
| `P0-03` (`66fb384`) | `custom-protocol` | `L3` (空开关) | `841,754` | `10,846,208` | `5,188,070` | — | **`+54,810 B`**（通过） |
| **`L3`**（`9e8fbc6`） | `custom-protocol,fusion-b04,fusion-p1` | `L3` (`B04=1,P1=1`) | `856,399` | `11,197,440` | `5,364,839` | `5,349,766` | **`-121,959 B`**（超限） |
| **`L2`**（降档） | `custom-protocol,fusion-b04` | `L2` (`B04=1,P1=0`) | `856,399` | `11,163,648` | `5,344,664` | — | **`-101,784 B`**（超限） |
| **`L1`**（降档） | `custom-protocol` | `L1` (`B04=0,P1=0`) | `856,399` | `11,163,648` | `5,344,690` | `5,329,618` | **`-101,810 B`**（超限） |

---

## 3. 隔离验证成品清单与 SHA-256（`L3` Run 1 隔离打包实测）

> 说明：以下成品在隔离构建目录生成并完成校验，未覆盖仓库 `release-dist/` 或 `release-portable/`。`Windows开箱即用版` 通过只读引入已校验的 `cloudflared.exe`（`SHA256: 555B46C85582461D189CAC30D14AD05480D612613801BE9F110B8CE08C5B2113`）与 `gemini-web2api-go.exe v4.34.1`（`SHA256: 4BFFB4A0A8CCA4D99A57E1DC518DDA2440F75C1DD1A342FE49219869A3730602`）完成全量封包。

| 成品名称 | 字节数 | 人类可读大小 | SHA-256 | 门禁状态 |
|---|---:|---:|---|---|
| `LingoHub.exe`（Run 1） | `11,197,440` | `10.679 MiB` | `C5D905CC8DD8B667FE804462B1F6B1D01710165DFB88488912BAD8E58D1544D0` | 二进制隐私审计通过 |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 1 初版 / Run 2 / Run 3） | `5,364,838` / `5,364,839` / `5,364,836` | `5.116 MiB` | `1FB33E6A...` / `431AE3B2...` / `42D44BE0...` | **体积超限停发（内容洁净通过 `assertCleanZip`）** |
| `智枢试验版-v2.2.0-Windows开箱即用版.zip`（Run 1 全量封包） | `32,303,318` | `30.807 MiB` | `C64DF802D171926F33ED125101B5E8FA3D14F04BDF5EA71B833D2A4422B00EA6` | 56 文件通过 `assertCleanZip`（含 `cloudflared`、`gemini-web2api-go`、截图与扩展） |
| `智枢-Gemini网页伴侣扩展.zip`（Run 1 独立扩展包） | `425,080` | `415.1 KiB` | `5FB0DBD60ED47AC2E244A6FAA0747727A2DAB6827B5E314D5E5943A5D4242627` | 42 文件通过洁净与 MIT 声明检查 |

---

## 4. 全量工程验证与 `experiments/fusion/` 零增量核验

### 4.1 自动化测试汇总

| 验证命令 | 覆盖范围 | 实测结果 |
|---|---|---|
| `npx tsc --noEmit` | 全量 TypeScript 类型检查 | **通过（0 错误）** |
| `npm test` | `approve`、`ball_state`、`ball_menu`、`ui_contract`、`analytics`、`glisse_glass`、`charts`、`cage`、`session_sync` | **132 / 132 通过** |
| `node gemini-extension/test_frontend.mjs` | Gemini 伴侣扩展同意态、安全策略、双端通信与脱敏加固 | **ALL PASSED** |
| `node scripts/check_release_bundle.mjs` | `dist <= 860,160 B`、4 处品牌锚点、零待办/未实现占位符、禁入边界脚本护栏 | **通过**（`dist=856,399 B`, `21` 文件, 扫描 `115` 源码文件） |
| `node scripts/measure_fusion.mjs --self-test` | 预算表与三轮裁决自测矩阵 | **24 / 24 通过** |
| `cargo test --locked --features fusion-b04,fusion-p1 -j 1 -- --test-threads=4` | `lingoball_v2_lib`（`428`）+ 17 个集成测试文件（`64`） | **492 / 492 通过** |
| `node experiments/fusion/quota/contract.test.mjs` | `P2-01` 缓存+1分钟节流+防跨周期误算隔离实验 | **24 / 24 通过** |
| `node experiments/fusion/bridge/contract.test.mjs` | `P2-02` stdio 布尔查询、4000B UTF-8 与 `Cc/Cf/Zl/Zp` 边界实验 | **28 / 28 通过** |

### 4.2 `experiments/fusion/` 零增量与隔离证据

1. 扫描全仓生产与打包入口（`src/**/*.ts,css`、`src-tauri/src/**/*.rs`、`package.json`、`vite.config.ts`、`src-tauri/Cargo.toml`、`src-tauri/build.rs`、`src-tauri/tauri.conf.json`共 125 个文件）：**0 处引用 `experiments/fusion`**（仅 `scripts/check_release_bundle.mjs`、`scripts/package_release.mjs`、`scripts/package_release_mac.sh` 包含对其路径的黑名单拦截规则）。
2. 检查 `dist/`（21 个文件）与 `LingoHub.exe`（ASCII + UTF-16LE 扫描）：`experiments/fusion`、`vendor/webquota`、`runtime/python` 命中数均为 **0**。
3. 核查 `lite.zip` 全部 8 个条目：`LingoHub.exe`、`portable.flag`、`THIRD_PARTY_NOTICES.md`、`使用说明.txt` 及 `docs/新手教程/*.txt`（4 个 txt），完全排除截图、伴侣扩展、外部二进制与实验目录。

---

## 5. 隐私、安全与红线审计记录

### 5.1 合成隐私与零占位扫描

- **源码占位符扫描**：`src/`、`src-tauri/src/` 命中待办标记与未实现宏占位符数量 = **0**。
- **源码与文档敏感标记扫描**：`docs/fusion/*.md`、`src/`、`src-tauri/src/` 中真实用户名、个人绝对路径、API Key（`sk-`/`AIza`/`ghp_`）、Token、Cookie 命中数量 = **0**（单测中仅存在 `Demo`、`Alice`、`SecretName`、`Public` 等脱敏夹具字面量）。
- **二进制隐私扫描**：`LingoHub.exe` 通过 `package_release.mjs::auditReleaseBinary` 及额外全串扫描，确认 `e2e-test-hooks`、Windows 用户目录前缀、个人用户名、工作区/Cargo/Rustup 路径命中数 = **0**。

### 5.2 各工单故障恢复与安全边界核验摘要

- **`P0-01`（`42c3606` / `2cf8437` / `9a75695`）**：6 类危险外壳硬拒（`HardBlocked`）、19 类敏感配置单次不可绕过审批（`RequireSingleApproval`）、禁用 `chunk_token` 与中途切权放行、写前快照 SHA-256 校验与写后人工漂移冲突拒绝覆盖，均由 `write_policy_tests.rs` 及 `security_approval_checkpoint_test.rs` 验证。
- **`P0-02`（`818bfde`）**：Unicode 16.0.0 `Cc/Cf/Zl/Zp` 全量禁用表、UTF-8 字节硬上限（128 B / 4,096 B）拒绝不截断、编辑篡改回退拒批与普通正文合法制表符/换行往返保真，均由 `approval_input_tests.rs` 与 `approve.test.ts` 验证。
- **`B01`（`21e25ec`）**：宿主 Rust 唯一写入权、`<state>/fusion/v1/{owners,tx,locks}` 全序加锁、`RepairLegacy`（H0→H1 精准清理 24 孤儿并保护混合同前缀键）、`EXACT/MERGED/CONFLICT/NO_CHANGE` 4 态撤回与同卷 `ReplaceFileW`（Windows）。
- **`B02`（`4074cba`）**：单一 Rust 原生运行主链、`Legacy/Attached/Managed/Unavailable` 4 态、Win32 Job Object (`KILL_ON_JOB_CLOSE`)、`SO_EXCLUSIVEADDRUSE` + `ReadyV1`、0.7s 紧急断开零残留、Q1–Q9 调优落地（`web_channel`、`auto_delete_conversation`、`multi_turn=false`、`max_prompt_bytes=128000`、`per_ip_*`、`cap_attachments_in_messages`、非幂等 POST 502 不重试）。
- **`B03/B04`（`feb58e1` / `ecd1da0`）**：事件去重 5h 滚动聚合、12 项本地零写入体检、`Attached` 强制只读、批量启停逐项结果汇报、隐藏/15s 停刷、`.wq-*` 零硬编码色值且字号 `>= 12px`。
- **`P1-01/02`（`2fbd3b5` / `9e8fbc6`）**：仅 Windows `#[cfg(all(windows, feature = "fusion-p1"))]` 编译、离线缓存吊销 `WinVerifyTrust` + OID `2.5.4.6=CN` & `2.5.4.10=LI SHI HAO` 精确比对、`CLAUDE_CAGE_CONFIG` 剥离、256 KiB/5s 双 CLI 有界读取、`gate.until` 过期强制撤绿、后端强校验 `window.label() == "dashboard"` 与内置本地 `dashboard.html` 来源。
- **真机手机只读核验（G05）**：通过仓库内隔离 `release-portable/data/bin/platform-tools/adb.exe devices` 只读查询返回空列表（本轮未连接真机手机），**G05 沿用基线 `afff907` 小米 17 验收记录且未执行任何手机写操作**。

### 5.3 Git 与文件系统红线审计

- `git branch --show-current`：`fusion/v2.2.0`
- `git rev-parse main`：`bcec943e0cf59b39f130a429be3a4a7a28d344a3`（未移动、未切换、未推送）
- `git tag`：`v2.1.0-stable`（无新增标签、未推送远端）
- `Claude-Cage` 仓库：`git status --short` 为空（干净无修改）
- `F:\AI\tools\gemini-web2api-go\gemini-web2api-go.exe`：修改时间保持 `2026-12-10T02:18:09`（未修改）
- `release-portable/LingoHub.exe` & `release-dist/SHA256SUMS.txt`：修改时间保持 `2026-12-15T23:30:22` 与 `2026-12-15T23:31:12`（未修改）
- 原有 6 项历史未跟踪文件/目录原样保留。
