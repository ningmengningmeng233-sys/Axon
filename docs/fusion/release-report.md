# 智枢（LingoHub）v2.2.0 `R01` 终版发布测量、分档裁决与审计报告

- **报告日期**：2026-12-16
- **目标分支**：`fusion/v2.2.0`（评估基线提交 `3a13e4d`，切自 `dev/web-edits@afff907`）
- **发布版本**：`v2.2.0`（Windows x64 隔离验证；macOS 仅静态代码核对，见 [`macos-verification-checklist.md`](./macos-verification-checklist.md)）
- **工具链环境**：Node `v24.19.0`、Rust `rustc 1.100.0` / `cargo 1.100.0`、`RUSTFLAGS` 含 10 个 `--remap-path-prefix` 路径脱敏映射
- **隔离执行声明**：全程未修改任何产品/测试源码、未触碰 `main` 分支、桌面「智枢-使用版」、`release-portable/`、`release-dist/`、`Claude-Cage` 仓库、`F:\AI\tools\gemini-web2api-go` 与真实 `%APPDATA%`；三轮 `L3` 与 `L2`/`L1` 参考构建均输出至隔离目录 `<isolated-out>`。

---

## 1. 结论摘要与终版分档裁决

| 交付门禁 | 目标阈值 / 要求 | `3a13e4d` 实测结果 | 裁决结论 |
|---|---|---|---|
| **前端构建体积（`dist/`）** | 硬上限 `<= 860,160 B`；建议线 `<= 858,112 B` | 3 轮均为 **`856,303 B`**（21 文件，极差 `0 B`，硬余量 `+3,857 B` / 建议余量 `+1,809 B`） | **`L3` 完全通过** |
| **Windows 轻量精简版 ZIP（`L3`）** | 硬上限 `<= 5,242,880 B`；内部建议线 `<= 5,238,784 B` | 3 轮均为 **`5,240,719 B`**（极差 `0 B`，硬余量 **`+2,161 B`**，占用建议预留 `1,935 B`；`measure_fusion.mjs` 退出码 **`2` `HOLD_FOR_REVIEW`**，仅 `zip_IN_RESERVE`） | **满足 5 MiB 硬上限，按决策签收 `L3` 全功能版** |
| **`package_release.mjs --require-remap`** | `<= 5,242,880 B`、二进制脱敏、MIT 声明、`assertCleanZip` | 3 轮 `L3` 均以退出码 **`0`** 一次性通过 | **全部通过** |
| **Windows 开箱即用版 & 伴侣扩展（`L3`）** | 含只读复制的 `_cache\cloudflared.exe` 与独立扩展包 | 开箱版 **`24,660,122 B`**（`23.518 MiB`，55 条目）、扩展包 **`425,080 B`**（`415.1 KiB`，42 条目），均通过 `assertCleanZip` | **全部通过** |
| **自动化回归与安全/隐私审计** | TS / 前端单测 / 扩展 / Rust 全量 / P2 隔离 / 零占位 / 零隐私 | `tsc` 0 错、`npm test` 132/132、Rust `L3` 492/492、P2 52/52、扩展前端全绿、待办/未实现占位 0、隐私命中 0 | **全部通过** |

### 1.1 终版裁决说明（基于 `3a13e4d` 无损收敛与用户放宽决策）

1. **无损收敛实效**：提交 `3a13e4d`（无损压缩 `webquota` 结构、抽取 `crypto_util.rs` 复用 `ring` 密码原语、移除重复 `rand`/`sha2`/`hex`/`reqwest/json` 依赖，并补齐 `#[cfg(feature = "fusion-b04")]` 与 Vite `__FUSION_ENABLE_B04__` / `__FUSION_ENABLE_P1__` 编译期开关）将 `L3` 全功能态 `LingoHub.exe` 从 `11,197,440 B` 压降至 **`10,892,288 B`**（甚至低于 `afff907` 基线的 `10,893,312 B`），将 `lite.zip` 从 `5,364,839 B` 压降至 **`5,240,719 B`**（净省 `-124,120 B`），一举回落至 `5,242,880 B`（5 MiB）硬上限之内，硬余量 **`+2,161 B`**。
2. **三轮稳定性与分档签收结论**：
   - `L3` 三轮完全独立构建的 `dist/`（`856,303 B`）、`LingoHub.exe`（`10,892,288 B`）与 `lite.zip`（`5,240,719 B`）体积均保持 **`0 B` 极差**，无任何随机波动风险。
   - `measure_fusion.mjs measure` 返回退出码 **`2`（`HOLD_FOR_REVIEW`）** 的唯一原因为 `zip_IN_RESERVE`（占用内部 `4,096 B` 建议预留线中的 `1,935 B`，硬上限 `5,242,880 B` 仍余 `2,161 B`）。
   - 结合用户最新明确决策（放宽 5 MiB 轻量包建议预留要求，优先保证 `L3` 全功能正常触发、零报错与稳定运行，不再为压体积裁剪任何功能或开启新一轮瘦身循环），**正式签收 `L3` 全功能版（`P0 + B01–B04 + P1`）作为终版交付口径**，同时在第 2.3 节保留 `L2`、`L1` 参考实测数据供备查。

---

## 2. 三轮独立构建实测明细与三档对照数据

### 2.1 `L3` 全功能版（`--features custom-protocol,fusion-b04,fusion-p1` + `VITE_ENABLE_B04=1`, `VITE_ENABLE_P1=1`）三轮测量

每轮均在隔离目录 `<isolated-out>/run{1,2,3}` 执行：`npm run build` → `node scripts/check_release_bundle.mjs` → `cargo clean -p lingoball-v2 --release --manifest-path src-tauri/Cargo.toml` → `cargo build --manifest-path src-tauri/Cargo.toml --release --locked --features custom-protocol,fusion-b04,fusion-p1 -j 2` → `node scripts/package_release.mjs --require-remap --exe <isolated_exe> --out-dir <isolated_out>`。

| 轮次 | `dist/` (B) | `dist` 文件数 | `distManifestSha256` | `LingoHub.exe` (B) | `LingoHub.exe` SHA-256 | `lite.zip` (B) | `lite.zip` SHA-256 |
|---:|---:|---:|---|---:|---|---:|---|
| Run 1 | `856,303` | 21 | `1f166fe7021402fc6eca685a519d7fbc9185edd3dbd5397356cf854351de0d9a` | `10,892,288` | `515C3E2E368AB3A7EB9C91D69F972FCCD21342D2B554CF27C36A2BC455D0AF65` | `5,240,719` | `5625B203E4830A3160DA850BE38AA9C81571D8FDCD60280155F8E2976B4A3B71` |
| Run 2 | `856,303` | 21 | `1f166fe7021402fc6eca685a519d7fbc9185edd3dbd5397356cf854351de0d9a` | `10,892,288` | `93931D141F709D503BE14C52499D111C6291B6D07783B569F765D3DD04A73E20` | `5,240,719` | `0132B722442B6F4891040CF2D4FD970CB9AA6C49A0885E1AB28908BF9F21EC8C` |
| Run 3 | `856,303` | 21 | `1f166fe7021402fc6eca685a519d7fbc9185edd3dbd5397356cf854351de0d9a` | `10,892,288` | `A1FF92BCF351528E04497BF19BA8B3B4798BAABB879EDDAC8930E4E4F8A6B06E` | `5,240,719` | `C26542A1B01A8F2536C50F3BED1899CF565B5B1C284F3BD4F289E289ACFD3433` |

### 2.2 `node scripts/measure_fusion.mjs measure` 实测输出摘要

- **`code`**：**`2`**（`result: "HOLD_FOR_REVIEW"`）
- **`reasons`**：**`["zip_IN_RESERVE"]`**（硬上限与极差均无超限）
- **`metrics.zip`**：`min = 5,240,719 B`、`max = 5,240,719 B`、`spread = 0 B`（<= `4,096 B`）、`hardRoom = +2,161 B`（<= `5,242,880 B`）、`targetRoom = -1,935 B`（相对 `5,238,784 B`）
- **`metrics.dist`**：`min = 856,303 B`、`max = 856,303 B`、`spread = 0 B`（<= `2,048 B`）、`hardRoom = +3,857 B`（<= `860,160 B`）、`targetRoom = +1,809 B`（<= `858,112 B`）

### 2.3 `3a13e4d` 三档独立打包对照数据（`L3` vs `L2` vs `L1` 与历史基线）

> 在 `<isolated-out>/ref_l2` 与 `<isolated-out>/ref_l1` 各完成 1 轮独立 `npm run build` + `cargo clean` + `cargo build --release --locked` + `package_release.mjs --require-remap` 测量。

| 档位 / 基线 | Cargo Features | Vite 编译开关 | `dist/` (B) | `LingoHub.exe` (B) | `lite.zip` (B) | 相对 `5,242,880 B` 余量 | 相对 `5,238,784 B` 建议余量 | `lite.zip` / `LingoHub.exe` SHA-256 |
|---|---|---|---:|---:|---:|---:|---:|---|
| `afff907`（原始基线） | `custom-protocol` | — | `838,248` | `10,893,312` | `5,226,635` | `+16,245 B` | `+12,149 B` | 基线参照 |
| `P0-03`（`66fb384`） | `custom-protocol` | `L3`（空开关） | `841,754` | `10,846,208` | `5,188,070` | `+54,810 B` | `+50,714 B` | 瘦身阶段基线 |
| **`L3`（`3a13e4d` 3 轮）** | `custom-protocol,fusion-b04,fusion-p1` | `B04=1, P1=1` | **`856,303`** | **`10,892,288`** | **`5,240,719`** | **`+2,161 B`** | **`-1,935 B`** | `5625B203...`（Run1）/ `515C3E2E...` |
| **`L2`（`ref_l2`）** | `custom-protocol,fusion-b04` | `B04=1, P1=''` | `853,327` | `10,857,472` | `5,221,420` | **`+21,460 B`** | **`+17,364 B`** | `101DCB01CB9699BB7341F612DD83FA8DBEDF33D2BF181B8E28E4745DEFE56398` / `B59EF4F8CD12495D9BEA91175EED299BEABDC7174B73E4B970C46A6819716210` |
| **`L1`（`ref_l1`）** | `custom-protocol` | `B04='', P1=''` | `851,624` | `10,843,136` | `5,214,983` | **`+27,897 B`** | **`+23,801 B`** | `C24FB5AE4D8E410E8C23B437C10C38D7E1A2859D2B391D7DB8E49BDE78C4E1AC` / `884265591C5103270B195C58D8CF8B9457D79E5247B2B2FC447BE0F43CB59AD9` |

---

## 3. `L3` 隔离验证成品清单与 SHA-256（Run 1–3）

> 说明：以下成品均在隔离目录 `<isolated-out>` 构建并完成校验，未触碰仓库 `release-dist/` 或 `release-portable/`。`run1` 通过只读复制仓库 `release-dist\_cache\cloudflared.exe`（`SHA-256: 555B46C85582461D189CAC30D14AD05480D612613801BE9F110B8CE08C5B2113`）至 `<isolated-out>/run1/out/_cache/` 同步生成全量开箱即用版与独立伴侣扩展包（`release-dist\_cache\` 不含 `gemini-web2api-go.exe`，故开箱版 `webquota_bin=false`）。

| 成品名称 | 字节数 | 人类可读大小 | SHA-256 | 校验状态 |
|---|---:|---:|---|---|
| `LingoHub.exe`（`L3` Run 1） | `10,892,288` | `10.388 MiB` | `515C3E2E368AB3A7EB9C91D69F972FCCD21342D2B554CF27C36A2BC455D0AF65` | `auditReleaseBinary` 通过 |
| `LingoHub.exe`（`L3` Run 2） | `10,892,288` | `10.388 MiB` | `93931D141F709D503BE14C52499D111C6291B6D07783B569F765D3DD04A73E20` | `auditReleaseBinary` 通过 |
| `LingoHub.exe`（`L3` Run 3） | `10,892,288` | `10.388 MiB` | `A1FF92BCF351528E04497BF19BA8B3B4798BAABB879EDDAC8930E4E4F8A6B06E` | `auditReleaseBinary` 通过 |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 1） | `5,240,719` | `4.998 MiB` | `5625B203E4830A3160DA850BE38AA9C81571D8FDCD60280155F8E2976B4A3B71` | 8 条目，`assertCleanZip` & 5 MiB 通过 |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 2） | `5,240,719` | `4.998 MiB` | `0132B722442B6F4891040CF2D4FD970CB9AA6C49A0885E1AB28908BF9F21EC8C` | 8 条目，`assertCleanZip` & 5 MiB 通过 |
| `智枢试验版-v2.2.0-Windows轻量精简版.zip`（Run 3） | `5,240,719` | `4.998 MiB` | `C26542A1B01A8F2536C50F3BED1899CF565B5B1C284F3BD4F289E289ACFD3433` | 8 条目，`assertCleanZip` & 5 MiB 通过 |
| `智枢试验版-v2.2.0-Windows开箱即用版.zip`（Run 1） | `24,660,122` | `23.518 MiB` | `D15F2CB8C585B4D9739B95C9609C9E2AEBBDA9D12E1318A159958E2A100A5601` | 55 条目，通过 `assertCleanZip` |
| `智枢-Gemini网页伴侣扩展.zip`（Run 1） | `425,080` | `415.1 KiB` | `BA9B15064FAE14A2F94C8C28BD5229091E6B15779BC8D865EBE32AC339777AAA` | 42 条目，通过洁净与 MIT 声明检查 |

---

## 4. 全量工程验证与 `experiments/fusion/` 零增量核验

### 4.1 `3a13e4d` 自动化测试汇总

| 验证命令 | 覆盖范围 | 实测结果 |
|---|---|---|
| `npx tsc --noEmit` | 全量 TypeScript 类型检查 | **通过（0 错误）** |
| `npm test` | `approve`、`ball_state`、`ball_menu`、`ui_contract`、`analytics`、`glisse_glass`、`charts`、`cage`、`session_sync` | **132 / 132 通过** |
| `node gemini-extension/test_frontend.mjs` | Gemini 伴侣扩展同意态、安全策略、双端通信与脱敏加固 | **ALL PASSED** |
| `node scripts/check_release_bundle.mjs` | `dist <= 860,160 B`、4 处品牌锚点、零待办/未实现占位符、禁入边界脚本护栏 | **通过**（`L3 dist=856,303 B`, `21` 文件, 扫描 `116` 源码文件） |
| `node scripts/measure_fusion.mjs --self-test` | 预算表与三轮裁决自测矩阵 | **24 / 24 通过** |
| `cargo test --locked --features fusion-b04,fusion-p1 -j 1 -- --test-threads=4` | `lingoball_v2_lib`（`428`）+ 17 个集成测试文件（`64`） | **492 / 492 通过** |
| `node experiments/fusion/quota/contract.test.mjs` | `P2-01` 缓存+1分钟节流+防跨周期误算隔离实验 | **24 / 24 通过** |
| `node experiments/fusion/bridge/contract.test.mjs` | `P2-02` stdio 布尔查询、4000B UTF-8 与 `Cc/Cf/Zl/Zp` 边界实验 | **28 / 28 通过** |

### 4.2 `experiments/fusion/` 零增量与隔离证据

1. 扫描全仓生产与打包入口（`src/**/*.ts,css`、`src-tauri/src/**/*.rs`、`package.json`、`vite.config.ts`、`src-tauri/Cargo.toml`、`src-tauri/build.rs`、`src-tauri/tauri.conf.json` 共 126 个文件）：**0 处引用 `experiments/fusion`**（仅 `scripts/check_release_bundle.mjs`、`scripts/package_release.mjs`、`scripts/package_release_mac.sh` 包含对其路径的黑名单拦截规则）。
2. 检查 `L3` `LingoHub.exe`（ASCII + UTF-16LE 全串扫描）：`experiments/fusion`、`vendor/webquota`、`runtime/python`、`e2e-test-hooks` 命中数均为 **0**。
3. 核查 `lite.zip` 全部 8 个条目：`LingoHub.exe`（压缩后 `5,225,647 B`）、`portable.flag`、`THIRD_PARTY_NOTICES.md`、`使用说明.txt` 及 `docs/新手教程/*.txt`（4 个 txt），完全排除截图、伴侣扩展、外部二进制与实验目录。

---

## 5. 隐私、安全与红线审计记录

### 5.1 合成隐私与零占位扫描

- **源码占位符扫描**：`src/`、`src-tauri/src/` 命中待办标记与未实现宏占位符数量 = **0**。
- **源码与文档敏感标记扫描**：`docs/fusion/*.md`、`src/`、`src-tauri/src/` 中真实用户名、个人绝对路径、API Key（`sk-`/`AIza`/`ghp_`）、Token、Cookie 命中数量 = **0**（单测中仅存在 `Demo`、`Alice`、`SecretName`、`Public` 等脱敏夹具字面量）。
- **二进制隐私扫描**：`LingoHub.exe` 通过 `package_release.mjs::auditReleaseBinary` 及全串扫描，确认 `e2e-test-hooks`、Windows 用户目录前缀、个人用户名、工作区/Cargo/Rustup 路径命中数 = **0**。

### 5.2 各工单故障恢复与安全边界核验摘要

- **`P0-01`（`42c3606` / `2cf8437` / `9a75695`）**：6 类危险外壳硬拒（`HardBlocked`）、19 类敏感配置单次不可绕过审批（`RequireSingleApproval`）、禁用 `chunk_token` 与中途切权放行、写前快照 SHA-256 校验与写后人工漂移冲突拒绝覆盖。
- **`P0-02`（`818bfde`）**：Unicode 16.0.0 `Cc/Cf/Zl/Zp` 全量禁用表、UTF-8 字节硬上限（128 B / 4,096 B）拒绝不截断、编辑篡改回退拒批与普通正文合法制表符/换行往返保真。
- **`P0-03` & `3a13e4d` 无损瘦身**：`tokio` 收窄、`reqwest` `rustls-tls-native-roots`、去除重复 `axum 0.7`/`rand`/`sha2`/`hex`/`reqwest/json`、抽取 `crypto_util.rs` 复用 `ring`、补全 `fusion-b04` / `fusion-p1` 与 Vite `__FUSION_ENABLE_*__` 门控。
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
- `F:\AI\tools\gemini-web2api-go`、`release-portable/`、`release-dist/` 与桌面「智枢-使用版」：本轮 `R01` 仅只读核对或完全未触碰；原有 6 项历史未跟踪草稿文档原样保留。
