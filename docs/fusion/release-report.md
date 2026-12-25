# 智枢（LingoHub）v2.2.0 `R01` 终版发布测量、分档裁决与审计报告

- **报告日期**：2026-12-16
- **目标分支**：`fusion/v2.2.0`（评估基线提交 `82ad24f34b60e98924f35c6c92404914616790e6`，切自 `dev/web-edits@afff907`）
- **发布版本**：`v2.2.0`（Windows x64 隔离验证；macOS 仅静态代码核对，见 [`macos-verification-checklist.md`](./macos-verification-checklist.md)）
- **工具链环境**：Node `v24.19.0`、Rust `rustc 1.100.0` / `cargo 1.100.0`、`RUSTFLAGS` 含 10 个 `--remap-path-prefix` 路径脱敏映射
- **隔离执行声明**：全程未修改任何产品/测试源码、未触碰 `main` 分支、桌面「智枢-使用版」、`release-portable/`、`release-dist/`、`Claude-Cage` 仓库、`<EXTERNAL_TOOLS_DIR>\gemini-web2api-go` 与真实 `%APPDATA%`；三轮 `L3` 与 `L2`/`L1` 参考构建均输出至隔离目录 `<isolated-out>`。

---

## 1. 结论摘要与终版分档裁决

| 交付门禁 | 目标阈值 / 要求 | `82ad24f` 实测结果 | 裁决结论 |
|---|---|---|---|
| **前端构建体积（`dist/`）** | 硬上限 `<= 860,160 B`；建议线 `<= 858,112 B` | 3 轮均为 **`856,391 B`**（21 文件，极差 `0 B`，硬余量 `+3,769 B` / 建议余量 `+1,721 B`） | **`L3` 完全通过** |
| **Windows 轻量精简版 ZIP（`L3`）** | 原硬上限 `<= 5,242,880 B`（用户已明确放宽 5 MiB 轻量瘦身硬约束） | 3 轮：**`5,262,376 B` / `5,262,376 B` / `5,262,377 B`**（`5.019 MiB`，极差 **`1 B`**；`measure_fusion.mjs` 退出码 **`1` `HARD_FAIL`**，相对 `5,242,880 B` 超出 `+19,497 B`） | **按用户放宽决策如实记录并签收 `L3` 全功能版** |
| **二进制脱敏与归档洁净** | `auditReleaseBinary`、MIT 声明、`assertCleanZip` | 3 轮 `LingoHub.exe`（`10,934,784 B`）隐私扫描全零命中；`lite.zip` 内容洁净（8 条目） | **全部通过** |
| **Windows 开箱即用版 & 伴侣扩展（`L3`）** | 含只读复制的 `_cache\cloudflared.exe` 与独立扩展包 | 开箱版 **`24,681,779 B`**（`23.538 MiB`，55 条目）、扩展包 **`425,080 B`**（`415.1 KiB`，42 条目），均通过 `assertCleanZip` | **全部通过** |
| **自动化回归与安全/隐私审计** | TS / 前端单测 / 扩展 / Rust 全量（含 21 个集成文件）/ P2 隔离 / 零占位 / 零隐私 | `tsc` 0 错、`npm test` 132/132、Rust `L3` **517/517**（lib `439` + 21 个集成文件 `78`）、P2 52/52、扩展前端全绿、待办/未实现占位 0、隐私命中 0 | **全部通过** |

### 1.1 终版裁决说明（基于 `82ad24f` Repair Iter 3 与用户放宽决策）

1. **变化归因（`7be7ad2` → `82ad24f`）**：
   - `82ad24f`（Repair Iter 3）补齐了 `cmd_guard.rs` 3 项极端引号/命令树旁路封堵、对齐 `client_tx.rs` `FusionErrorCode` 10 枚举契约，并新增 `tests/gate2_shard1_recheck_probe_test.rs`（5/5 永久回归，使 `src-tauri/tests/` 增至 **21 个集成测试文件、78 项测试**）。
   - 受 `cmd_guard.rs` 加固影响，`L3` `LingoHub.exe` 从 `7be7ad2` 的 `10,931,712 B` 增至 **`10,934,784 B`**（`+3,072 B`），`lite.zip` 从 `5,261,041 B` 增至 **`5,262,376 ~ 5,262,377 B`**（`5.019 MiB`，相对 `5,242,880 B` 多 `+19,497 B`）；`dist/` 保持 **`856,391 B`**（硬余量 `+3,769 B` / 建议余量 `+1,721 B`）。
2. **三轮稳定性与放宽签收结论**：
   - `L3` 三轮完全独立构建的 `dist/` 极差为 **`0 B`**，`LingoHub.exe` 体积完全一致（`10,934,784 B`），`lite.zip` 压缩极差仅 **`1 B`**，构建确定性极高。
   - 依据用户最新明确决策——**放宽 5 MiB 轻量包体积硬瘦身要求，优先保证全功能（`L3`）正常触发、零报错与稳定运行，绝不再为压体积而裁剪任何功能或开启新一轮瘦身循环**——本报告如实记录 `measure_fusion.mjs` 退出码 `1`（`zip_HARD_LIMIT`, `-19,497 B`）的同时，**正式签收 `L3` 全功能版作为最终交付形态**。
   - 若后续需严格卡在 `<= 5,242,880 B` 内，第 2.3 节实测表明 **`L1`（`5,236,061 B`）** 可在不改代码的情况下满足 5 MiB 硬上限及建议预留线（`L2` 为 `5,243,546 B`）。

---

## 2. 三轮独立构建实测明细与三档对照数据

### 2.1 `L3` 全功能版（`--features custom-protocol,fusion-b04,fusion-p1` + `VITE_ENABLE_B04=1`, `VITE_ENABLE_P1=1`）三轮测量

每轮均在隔离目录 `<isolated-out>/run{1,2,3}` 执行：`npm run build` → `node scripts/check_release_bundle.mjs` → `cargo clean -p lingoball-v2 --release --manifest-path src-tauri/Cargo.toml` → `cargo build --manifest-path src-tauri/Cargo.toml --release --locked --features custom-protocol,fusion-b04,fusion-p1 -j 2` → `node scripts/package_release.mjs --require-remap --exe <isolated_exe> --out-dir <isolated_out>`。

| 轮次 | `dist/` (B) | `dist` 文件数 | `distManifestSha256` | `LingoHub.exe` (B) | `LingoHub.exe` SHA-256 | `lite.zip` (B) | `lite.zip` SHA-256 |
|---:|---:|---:|---|---:|---|---:|---|
| Run 1 | `856,391` | 21 | `2eda273efcd0a107d8d21e0f6e561093d43a97107e0cc6a934d1e65157bb120f` | `10,934,784` | `39BF9132F29035481EFC5E56AA1EE032089AEFAEB592D137E9FBB8FA479DABD7` | `5,262,376` | `ECB72A53A1C923CB06D4B283B428C1365D9509B84F851966B1C620043CBE89DF` |
| Run 2 | `856,391` | 21 | `2eda273efcd0a107d8d21e0f6e561093d43a97107e0cc6a934d1e65157bb120f` | `10,934,784` | `2568614CEAD68EBCCCCF6D4AE8AFDD67028B86A9064961AF54A5757511306401` | `5,262,376` | `5EB1DA4F7C217BEEA9DB74188E514BEE469274F2B870990D984BB46A35AE1A7D` |
| Run 3 | `856,391` | 21 | `2eda273efcd0a107d8d21e0f6e561093d43a97107e0cc6a934d1e65157bb120f` | `10,934,784` | `D0E685148D70DB1B1D12A02B88339DD57C65261058B9957CBE2FFC53DCC50963` | `5,262,377` | `3E0F3BD7E87E49D892F8A5BFCEB1FBD4B68FA13AD9407DAAF78B6FFF939AC204` |

### 2.2 `node scripts/measure_fusion.mjs measure` 实测输出摘要

- **`code`**：**`1`**（`result: "HARD_FAIL"`，按用户最新放宽决策仅作度量记录，不触发功能裁剪）
- **`reasons`**：**`["zip_HARD_LIMIT"]`**
- **`metrics.zip`**：`min = 5,262,376 B`、`max = 5,262,377 B`、`spread = 1 B`（<= `4,096 B`）、`hardRoom = -19,497 B`（相对 `5,242,880 B`）、`targetRoom = -23,593 B`（相对 `5,238,784 B`）
- **`metrics.dist`**：`min = 856,391 B`、`max = 856,391 B`、`spread = 0 B`（<= `2,048 B`）、`hardRoom = +3,769 B`（<= `860,160 B`）、`targetRoom = +1,721 B`（<= `858,112 B`）

### 2.3 `82ad24f` 三档独立打包对照数据（`L3` vs `L2` vs `L1` 与历史基线）

> 在 `<isolated-out>/ref_l2` 与 `<isolated-out>/ref_l1` 各完成 1 轮独立 `npm run build` + `cargo clean` + `cargo build --release --locked` + `package_release.mjs --require-remap` 测量。

| 档位 / 基线 | Cargo Features | Vite 编译开关 | `dist/` (B) | `LingoHub.exe` (B) | `lite.zip` (B) | 相对 `5,242,880 B` 余量 | 相对 `5,238,784 B` 建议余量 | `lite.zip` / `LingoHub.exe` SHA-256 |
|---|---|---|---:|---:|---:|---:|---:|---|
| `afff907`（原始基线） | `custom-protocol` | — | `838,248` | `10,893,312` | `5,226,635` | `+16,245 B` | `+12,149 B` | 基线参照 |
| `P0-03`（`66fb384`） | `custom-protocol` | `L3`（空开关） | `841,754` | `10,846,208` | `5,188,070` | `+54,810 B` | `+50,714 B` | 瘦身阶段基线 |
| `3a13e4d`（`L3`） | `custom-protocol,fusion-b04,fusion-p1` | `B04=1, P1=1` | `856,303` | `10,892,288` | `5,240,719` | `+2,161 B` | `-1,935 B` | `5625B203...` / `515C3E2E...` |
| `7be7ad2`（`L3`） | `custom-protocol,fusion-b04,fusion-p1` | `B04=1, P1=1` | `856,391` | `10,931,712` | `5,261,041` | `-18,161 B` | `-22,257 B` | `490B26FB...` / `96D26C9C...` |
| **`L3`（`82ad24f` 3 轮）** | `custom-protocol,fusion-b04,fusion-p1` | `B04=1, P1=1` | **`856,391`** | **`10,934,784`** | **`5,262,377`** | **`-19,497 B`**（放宽签收） | **`-23,593 B`** | `ECB72A53...`（Run1）/ `39BF9132...` |
| **`L2`（`ref_l2`）** | `custom-protocol,fusion-b04` | `B04=1, P1=''` | `853,415` | `10,900,992` | `5,243,546` | `-666 B` | `-4,762 B` | `88A3E3BC9DE25821315861112AC05CA105A480810616FD64700DDFC85E3BCCE0` / `BFA529C81199C5F0CF35E1B4BE55E1CCA4E8824047D9143E0493010D79CA7E9B` |
| **`L1`（`ref_l1`）** | `custom-protocol` | `B04='', P1=''` | `851,688` | `10,887,168` | `5,236,061` | **`+6,819 B`** | **`+2,723 B`** | `ADC90105D56B53C8EE42A1F4D680E8F313E52521E5E93A22B362A4C31E964BCB` / `DBF4DF81191A8C5C1B7DA1F5B0C5A40303260EC40C5BBCA3C68D5E45405540CB` |

---

## 3. `L3` 隔离验证成品清单与 SHA-256（Run 1–3）

> 说明：以下成品均在隔离目录 `<isolated-out>` 构建并完成校验，未触碰仓库 `release-dist/` 或 `release-portable/`。`run1` 通过只读复制仓库 `release-dist\_cache\cloudflared.exe`（`SHA-256: 555B46C85582461D189CAC30D14AD05480D612613801BE9F110B8CE08C5B2113`）至 `<isolated-out>/run1/out_full/_cache/` 同步生成全量开箱即用版与独立伴侣扩展包（`release-dist\_cache\` 不含 `gemini-web2api-go.exe`，故开箱版 `webquota_bin=false`）。

| 成品名称 | 字节数 | 人类可读大小 | SHA-256 | 校验状态 |
|---|---:|---:|---|---|
| `LingoHub.exe`（`L3` Run 1） | `10,934,784` | `10.428 MiB` | `39BF9132F29035481EFC5E56AA1EE032089AEFAEB592D137E9FBB8FA479DABD7` | `auditReleaseBinary` 通过 |
| `LingoHub.exe`（`L3` Run 2） | `10,934,784` | `10.428 MiB` | `2568614CEAD68EBCCCCF6D4AE8AFDD67028B86A9064961AF54A5757511306401` | `auditReleaseBinary` 通过 |
| `LingoHub.exe`（`L3` Run 3） | `10,934,784` | `10.428 MiB` | `D0E685148D70DB1B1D12A02B88339DD57C65261058B9957CBE2FFC53DCC50963` | `auditReleaseBinary` 通过 |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 1） | `5,262,376` | `5.019 MiB` | `ECB72A53A1C923CB06D4B283B428C1365D9509B84F851966B1C620043CBE89DF` | 8 条目，`assertCleanZip` 通过（放宽 5 MiB 签收） |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 2） | `5,262,376` | `5.019 MiB` | `5EB1DA4F7C217BEEA9DB74188E514BEE469274F2B870990D984BB46A35AE1A7D` | 8 条目，`assertCleanZip` 通过（放宽 5 MiB 签收） |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 3） | `5,262,377` | `5.019 MiB` | `3E0F3BD7E87E49D892F8A5BFCEB1FBD4B68FA13AD9407DAAF78B6FFF939AC204` | 8 条目，`assertCleanZip` 通过（放宽 5 MiB 签收） |
| `智枢试验版-v2.2.0-Windows开箱即用版.zip`（Run 1） | `24,681,779` | `23.538 MiB` | `815B91019A4FFD91E8511A0A5473D8F50441E2A3C5E13402A8A38C1169E9394D` | 55 条目，通过 `assertCleanZip` |
| `智枢-Gemini网页伴侣扩展.zip`（Run 1） | `425,080` | `415.1 KiB` | `196B5EF42D69C173277C796BEA5173807AB2FCC2705074524D8AD3F64C2F94A4` | 42 条目，通过洁净与 MIT 声明检查 |

---

## 4. 全量工程验证与 `experiments/fusion/` 零增量核验

### 4.1 `82ad24f` 自动化测试汇总

| 验证命令 | 覆盖范围 | 实测结果 |
|---|---|---|
| `npx tsc --noEmit` | 全量 TypeScript 类型检查 | **通过（0 错误）** |
| `npm test` | `approve`、`ball_state`、`ball_menu`、`ui_contract`、`analytics`、`glisse_glass`、`charts`、`cage`、`session_sync` | **132 / 132 通过** |
| `node gemini-extension/test_frontend.mjs` | Gemini 伴侣扩展同意态、安全策略、双端通信与脱敏加固 | **ALL PASSED** |
| `node scripts/check_release_bundle.mjs` | `dist <= 860,160 B`、4 处品牌锚点、零待办/未实现占位符、禁入边界脚本护栏 | **通过**（`L3 dist=856,391 B`, `21` 文件, 扫描 `116` 源码文件） |
| `node scripts/measure_fusion.mjs --self-test` | 预算表与三轮裁决自测矩阵 | **24 / 24 通过** |
| `cargo test --locked --features fusion-b04,fusion-p1 -j 1 -- --test-threads=4` | `lingoball_v2_lib`（`439`）+ `src-tauri/tests/` 全部 **21 个集成测试文件**（`78`，含 `gate2_shard1_probe_test.rs` `5` 项、`gate2_shard1_recheck_probe_test.rs` `5` 项与 `gate2_shard2_probe_test.rs` `4` 项） | **517 / 517 通过** |
| `node experiments/fusion/quota/contract.test.mjs` | `P2-01` 缓存+1分钟节流+防跨周期误算隔离实验 | **24 / 24 通过** |
| `node experiments/fusion/bridge/contract.test.mjs` | `P2-02` stdio 布尔查询、4000B UTF-8 与 `Cc/Cf/Zl/Zp` 边界实验 | **28 / 28 通过** |

### 4.2 `experiments/fusion/` 零增量与隔离证据

1. 扫描全仓生产与打包入口（`src/**/*.ts,css`、`src-tauri/src/**/*.rs`、`package.json`、`vite.config.ts`、`src-tauri/Cargo.toml`、`src-tauri/build.rs`、`src-tauri/tauri.conf.json` 共 126 个文件）：**0 处引用 `experiments/fusion`**（仅 `scripts/check_release_bundle.mjs`、`scripts/package_release.mjs`、`scripts/package_release_mac.sh` 包含对其路径的黑名单拦截规则）。
2. 检查 `L3` `LingoHub.exe`（ASCII + UTF-16LE 全串扫描）：`experiments/fusion`、`vendor/webquota`、`runtime/python`、`e2e-test-hooks` 命中数均为 **0**。
3. 核查 `lite.zip` 全部 8 个条目：`LingoHub.exe`、`portable.flag`、`THIRD_PARTY_NOTICES.md`、`使用说明.txt` 及 `docs/新手教程/*.txt`（4 个 txt），完全排除截图、伴侣扩展、外部二进制与实验目录。

---

## 5. 隐私、安全与红线审计记录

### 5.1 合成隐私与零占位扫描

- **源码占位符扫描**：`src/`、`src-tauri/src/` 命中待办标记与未实现宏占位符数量 = **0**。
- **源码与文档敏感标记扫描**：`docs/fusion/*.md`、`src/`、`src-tauri/src/` 中真实用户名、个人绝对路径、API Key（`sk-`/`AIza`/`ghp_`）、Token、Cookie 命中数量 = **0**（单测中仅存在 `Demo`、`Alice`、`SecretName`、`Public` 等脱敏夹具字面量）。
- **二进制隐私扫描**：`LingoHub.exe` 通过 `package_release.mjs::auditReleaseBinary` 及全串扫描，确认 `e2e-test-hooks`、Windows 用户目录前缀、个人用户名、工作区/Cargo/Rustup 路径命中数 = **0**。

### 5.2 各工单与 Gate 2 加固核验摘要

- **`P0-01` & Gate 2 回归（`gate2_shard1_probe_test.rs` / `gate2_shard1_recheck_probe_test.rs` / `gate2_shard2_probe_test.rs`）**：6 类危险外壳硬拒（`HardBlocked`）、19 类敏感配置单次不可绕过审批（`RequireSingleApproval`）、封堵 `cmd_guard.rs` 嵌套引号/命令树旁路、禁用 `chunk_token` 与中途切权放行、写前快照 SHA-256 校验与写后人工漂移冲突拒绝覆盖。
- **`P0-02`（`818bfde` + `7be7ad2`）**：Unicode 16.0.0 `Cc/Cf/Zl/Zp` 全量禁用表、UTF-8 字节硬上限（128 B / 4,096 B）拒绝不截断、编辑篡改回退拒批与普通正文合法制表符/换行往返保真。
- **`P0-03` & `3a13e4d` 无损瘦身**：`tokio` 收窄、`reqwest` `rustls-tls-native-roots`、去除重复 `axum 0.7`/`rand`/`sha2`/`hex`/`reqwest/json`、抽取 `crypto_util.rs` 复用 `ring`、补全 `fusion-b04` / `fusion-p1` 与 Vite `__FUSION_ENABLE_*__` 门控。
- **`B01`（`21e25ec` + `7be7ad2` + `82ad24f`）**：宿主 Rust 唯一写入权、`FusionErrorCode` 10 枚举对齐、`<state>/fusion/v1/{owners,tx,locks}` 全序加锁（修复同键死锁并加固错误上下文）、`RepairLegacy`（H0→H1 精准清理 24 孤儿并保护混合同前缀键）、`EXACT/MERGED/CONFLICT/NO_CHANGE` 4 态撤回与同卷 `ReplaceFileW`（Windows）。
- **`B02`（`4074cba` + `7be7ad2`）**：单一 Rust 原生运行主链、`Legacy/Attached/Managed/Unavailable` 4 态、Win32 Job Object (`KILL_ON_JOB_CLOSE`)、macOS/Unix 存活管道写端补充 **`FD_CLOEXEC`** 防子进程继承泄漏、`SO_EXCLUSIVEADDRUSE` + `ReadyV1`、0.7s 紧急断开零残留、Q1–Q9 调优落地。
- **`B03/B04`（`feb58e1` / `ecd1da0` + `7be7ad2`）**：事件去重 5h 滚动聚合、12 项本地零写入体检（补齐第 12 项隔离核验）、`Attached` 强制只读、批量启停逐项结果汇报、隐藏/15s 停刷、`.wq-*` 零硬编码色值且字号 `>= 12px`。
- **`P1-01/02`（`2fbd3b5` / `9e8fbc6`）**：仅 Windows `#[cfg(all(windows, feature = "fusion-p1"))]` 编译、离线缓存吊销 `WinVerifyTrust` + OID `2.5.4.6=CN` & `2.5.4.10=LI SHI HAO` 精确比对、`CLAUDE_CAGE_CONFIG` 剥离、256 KiB/5s 双 CLI 有界读取、`gate.until` 过期强制撤绿、后端强校验 `window.label() == "dashboard"` 与内置本地 `dashboard.html` 来源。
- **真机手机只读核验（G05）**：通过仓库内隔离 `release-portable/data/bin/platform-tools/adb.exe devices` 只读查询返回空列表（本轮未连接真机手机），**G05 沿用基线 `afff907` 小米 17 验收记录且未执行任何手机写操作**。

### 5.3 Git 与文件系统红线审计

- `git branch --show-current`：`fusion/v2.2.0`
- `git rev-parse main`：`bcec943e0cf59b39f130a429be3a4a7a28d344a3`（未移动、未切换、未推送）
- `git tag`：`v2.1.0-stable`（无新增标签、未推送远端）
- `Claude-Cage` 仓库：`git status --short` 为空（干净无修改）
- `<EXTERNAL_TOOLS_DIR>\gemini-web2api-go`、`release-portable/`、`release-dist/` 与桌面「智枢-使用版」：本轮 `R01` 完全未触碰；原有 6 项历史未跟踪草稿文档原样保留。
