# 智枢（LingoHub）v2.2.0 `P0-03` 无损体积瘦身对照实验台账

- **分支**：`fusion/v2.2.0`
- **基线参照**：`dev/web-edits@afff907`（`lite.zip = 5,226,635 B`，`dist/ = 838,248 B`，`LingoHub.exe = 10,893,312 B`）与 `P0-02` 完成态候选 `A`
- **编译锁定约束**：保持 `[profile.release]` 不变（`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`）；保持 `docs/新手教程/`、`使用说明.txt`、`THIRD_PARTY_NOTICES.md` 与所有安全校验不变；使用 `--remap-path-prefix` 进行隔离编译与二进制隐私审计（零个人路径/密钥泄漏）。

---

## 1. 编译期分档开关定义（`Cargo.toml` & `vite.config.ts`）

1. **`src-tauri/Cargo.toml` `[features]`**：
   - 保留 `custom-protocol = ["tauri/custom-protocol"]` 与 `e2e-test-hooks = []`。
   - 新增无损预留开关 `fusion-b04 = []`、`fusion-p1 = []`（默认不启用，对当前 `--features custom-protocol` 产物体积增量为 `0 B`）。
2. **`vite.config.ts` `define` 编译期常量**：
   - 读取 `process.env.VITE_FUSION_TIER`（默认 `'L3'`）、`VITE_ENABLE_B04`、`VITE_ENABLE_P1`，注入 `'import.meta.env.VITE_FUSION_TIER'`、`'import.meta.env.VITE_ENABLE_B04'`、`'import.meta.env.VITE_ENABLE_P1'`。
   - 当前前端代码未引用上述常量，因此对 `dist/` 体积影响严格为 `0 B`（`841,754 B`），且 `npx tsc --noEmit` 与 `npm test`（`123/123`）全绿。

---

## 2. `cargo tree` 特征归因核查摘要

在 `src-tauri/` 下执行 `cargo tree --locked --target x86_64-pc-windows-msvc --features custom-protocol -e normal,build,features` 核实：

1. **`tokio` 冗余特征（候选 `B`）**：
   - 基线 `tokio = { version = "1", features = ["full"] }` 是全图中唯一启用 `tokio/parking_lot` 与 `tokio/signal` 的节点；`src-tauri/src/` 全仓均未调用 `tokio::signal`、`tokio::fs`、`tokio::io::stdin/stdout/stderr` 或 `parking_lot`。
   - 收窄为 `["rt-multi-thread", "macros", "net", "process", "sync", "time", "io-util"]` 后，`tokio/parking_lot` 与 `tokio/signal` 从特征树消失（`fs`/`io-std` 由 `tauri`、`reqwest/stream` 与 `hyper-http-proxy` 按需启用）。
2. **`reqwest` 重复根证书表（候选 `C1`）**：
   - 基线 `reqwest` 启用 `rustls-tls`（即 `rustls-tls-webpki-roots`），是全依赖图中唯一引入 `webpki-roots v1.0.12`（约 `371 KiB` 静态 Mozilla DER 根证书数组）的来源；与此同时，`ngrok` 经 `hyper-http-proxy` 已启用 `hyper-rustls/rustls-native-certs`（Windows Schannel / macOS Security.framework）。
   - 切换为 `rustls-tls-native-roots` 后，保留 `rustls + ring + TLS 1.2/1.3 + socks + stream + json` 全套行为不变，`webpki-roots` 从 Windows 依赖图完全消除，`.rdata` 段净减 **`57,376 B`**。
3. **`axum 0.8` 与 `ngrok -> axum 0.7` 双版本冗余（候选 `C2` & `C5`）**：
   - 宿主全部 HTTP 路由仅使用 `axum 0.8` 的 `http1`、`json`、`query`、`tokio`（以及核心自带的 `DefaultBodyLimit` / `Path`），未使用 `form`、`matched-path`、`original-uri`、`tower-log`、`tracing`（`C2`）。
   - `ngrok` 在 `src-tauri/src/tunnel/ngrok_native.rs` 中仅调用 `ep.listen_and_forward(...)`（`Forwarder<HttpTunnel>`），完全未使用 `ngrok/axum`（该特性仅在 `ngrok/src/conn.rs` 中为旧版 `axum 0.7` 实现 `Connected` trait）。将 `ngrok` 从 `features = ["axum", "ring"]` 收窄为 `features = ["hyper", "ring"]` 后，整条重复的 `axum v0.7.9` + `axum-core v0.4.5` + `matchit v0.7.3` 依赖树从 `Cargo.lock` 彻底移除（保留 `hyper` 以维持隧道上游不可达时的 502 错误页响应）。
4. **未保留变量的负对照核实**：
   - **`C3`（`dirs` `"6"` -> `"7"`）**：`dirs 6.0.0` 仍被传递依赖引用且实测无净收益（`exe` 同为 `10,883,584 B`，`lite.zip` 仅 `1 B` 压缩浮动），按单变量规则撤回。
   - **`C4`（移除 `windows` 的 `Win32_System_IO` / `Win32_NetworkManagement_Ndis`）**：触发编译错误（`IpHelper::GetAdaptersAddresses` 依赖 `Win32_NetworkManagement_Ndis`，`FileSystem::ReadDirectoryChangesW` 依赖 `Win32_System_IO`），按规则撤回。
   - **`D`（`src-tauri/src/` 重复辅助与错误文案去重）**：在 `lto = true` + `codegen-units = 1` + `/OPT:ICF` 下重复字面量已由链接器合并；保持安全模块与各模块源码零改动，避免对 `P0-01`/`P0-02` 产生多余风险，实测增量记 `0 B`。

---

## 3. 单变量对照实验记录（`A -> B -> C -> D -> E`）

> 所有体积数据均在项目外独立目录以 `package_release.mjs` 同源的 `auditReleaseBinary` 隐私扫描、教程文案打包与 `ZipFile::CreateFromDirectory(..., Optimal, $false, UTF8)` 实测获得，未覆盖 `release-portable/`、`release-dist/` 或本地桌面版本。

| 候选编号 | 变更变量（单变量叠加或撤回） | `dist/` (B) | `LingoHub.exe` (B) | `lite.zip` (B) | 相对上一保留态净差 (ZIP / EXE) | Rust 测试 | 处置结论 |
|---|---|---:|---:|---:|---:|---|---|
| **`A`** | `P0-02` 完成态基线（3 轮最大值） | `841,754` | `10,940,416` | `5,247,702` | 基线（超 5 MiB 硬上限 `+4,822 B`） | 400/400 | 基线对照 |
| **`B`** | 仅收窄 `tokio` 特征（剔除 `parking_lot`/`signal`） | `841,754` | `10,932,736` | `5,246,986` | `-716 B` / `-7,680 B` | 400/400 | **保留** |
| **`C1`** | 叠加 `reqwest`：`rustls-tls` → `rustls-tls-native-roots` | `841,754` | `10,883,584` | `5,208,121` | `-38,865 B` / `-49,152 B` | 400/400 | **保留** |
| **`C2`** | 叠加 `axum 0.8` 收窄为 `http1,json,query,tokio` | `841,754` | `10,883,584` | `5,207,742` | `-379 B` / `0 B` | 400/400 | **保留** |
| **`C3`** | `dirs` `"6"` → `"7"` | `841,754` | `10,883,584` | `5,207,741` | `-1 B`（噪声） / `0 B` | 400/400 | **撤回** |
| **`C4`** | 尝试移除 `windows` `System_IO` / `NetworkManagement_Ndis` | — | — | — | 编译失败（`GetAdaptersAddresses`/`ReadDirectoryChangesW` 依赖） | 编译拦截 | **撤回** |
| **`C5`** | 叠加 `ngrok`：`["axum", "ring"]` → `["hyper", "ring"]` | `841,754` | `10,846,208` | `5,188,070` | `-19,672 B` / `-37,376 B` | 400/400 | **保留** |
| **`D`** | `src-tauri/src/` 重复辅助/错误文案去重（链接器已合并常量） | `841,754` | `10,846,208` | `5,188,070` | `0 B` / `0 B` | 400/400 | **保留原样** |
| **`E`** | 锁定组合（`B + C1 + C2 + C5` + 分档开关，3 轮最大值） | `841,754` | `10,846,208` | `5,188,070` | **相对 `A` 净省 `59,632 B` / `94,208 B`** | 400/400 | **锁定交付** |

---

## 4. `A` 与 `E` 三轮独立构建明细（`scripts/measure_fusion.mjs measure`）

### 4.1 候选 `A`（P0-02 基线，3 轮独立构建）

- `measure_fusion.mjs` 判定：`code = 1`（`HARD_FAIL`，`reasons: ["zip_HARD_LIMIT"]`）
- `dist/`：3 轮均为 `841,754 B`（21 个文件，极差 `0 B`，`distManifestSha256 = f2c62de3150ebd8620d1d79900d7a788bfcd9b4f7c734f0455afee331bb42a9b`）
- `lite.zip`：最小值 `5,247,700 B`，最大值 `5,247,702 B`，极差 `2 B`，硬余量 **`-4,822 B`**，建议线余量 **`-8,918 B`**

| 轮次 | `dist` (B) | `LingoHub.exe` (B) | `exe` SHA-256 | `lite.zip` (B) | `lite.zip` SHA-256 |
|---:|---:|---:|---|---:|---|
| Run 1 | `841,754` | `10,940,416` | `AA40199EF9E9F5BFE5D894A413A68FB56C7A61E40D31D6CEF3DBA4F052F47ED7` | `5,247,700` | `188BBBA5746AAC8472EEC0B505EA4DC86D349D474D2E17C0D6A73D85E42190E4` |
| Run 2 | `841,754` | `10,940,416` | `DEA18DCB0E51505781A99D85A7F108F50D332C9F4F61B7FEA073D77C69F91238` | `5,247,702` | `436C522167189F0E397EEE08E70A3FC4CA081A954115132BE1BDC2215F1EE90E` |
| Run 3 | `841,754` | `10,940,416` | `87A99BD02FB6CAA7460BBF8BF61A73EAD58FD4A9B810B223E7110BCCE556B612` | `5,247,702` | `21741D5E0EC6D857A5DFBC6B9D2D70A4F80C5D4A13D0B0A8E5AE1BF5E69C4E2C` |

### 4.2 候选 `E`（锁定净省组合，3 轮独立构建）

- `measure_fusion.mjs` 判定：**`code = 0`（`SIZE_OK_ONLY`，`reasons: []`）**
- `dist/`：3 轮均为 `841,754 B`（21 个文件，极差 `0 B`，`distManifestSha256 = f2c62de3150ebd8620d1d79900d7a788bfcd9b4f7c734f0455afee331bb42a9b`；硬余量 `18,406 B`，建议线余量 `16,358 B`）
- `lite.zip`：最小值 `5,188,068 B`，最大值 `5,188,070 B`，极差 `2 B`，硬余量 **`54,810 B`**，建议线余量 **`50,714 B`**

| 轮次 | `dist` (B) | `LingoHub.exe` (B) | `exe` SHA-256 | `lite.zip` (B) | `lite.zip` SHA-256 |
|---:|---:|---:|---|---:|---|
| Run 1 | `841,754` | `10,846,208` | `495D1C4E2165C34372D25FAED40899EDF1248AFDF82210EB21F01B8EE365A954` | `5,188,069` | `6EF36834B86030D6E7C7A242EE0206CB18AB362950CB7B9E29CE8FC386F12BF6` |
| Run 2 | `841,754` | `10,846,208` | `9AE7F7040D355738433E1D643DA35BB2D98EAF92F555AB2E9489AA52F0A51524` | `5,188,068` | `070EF334DB0E8B909597623BD8E075C92EF4F341A344CBA7083FE60C7BE12533` |
| Run 3 | `841,754` | `10,846,208` | `A7618C2E66D7CBB7574718CE218FE681B52973D91B3B161D793EC70797DE8DF0` | `5,188,070` | `2755DC9AB2078BCBC1AF31C6087C1EAC5EDC1B1DA2DDE690168A4261017CACA5` |

### 4.3 净省字节汇总

- **相对候选 `A`（`P0-02` 完成态）**：
  - `lite.zip`：`-59,632 B`（`5,247,702 B` → `5,188,070 B`）
  - `LingoHub.exe`：`-94,208 B`（`10,940,416 B` → `10,846,208 B`）
  - `dist/`：`0 B`（`841,754 B` → `841,754 B`）
- **相对 `afff907` 基线（`5,226,635 B` / `838,248 B`）**：
  - `lite.zip`：**`-38,565 B`**（超出 `SPEC.md` §4.1 `L3` 建议净省目标 `30,859 B` 达 **`+7,706 B`**）
  - `LingoHub.exe`：**`-47,104 B`**（`10,893,312 B` → `10,846,208 B`）
  - `dist/`：`+3,506 B`（来自前置 `P0-02` `src/approve/main.ts`，`P0-03` 自身增量 `0 B`）

---

## 5. 与 `SPEC.md` §4.1 预算比对及分档预判（`L3 / L2 / L1`）

### 5.1 `scripts/measure_fusion.mjs plan 38565`（按 `afff907` 净省 `38,565 B` 演算）

- `P0`: ZIP `5,194,214 B`（硬余量 `48,666 B`）
- `L0`: ZIP `5,202,406 B`（硬余量 `40,474 B`）
- `adapter`: ZIP `5,206,502 B`（硬余量 `36,378 B`）
- `L1`: ZIP `5,209,574 B`（硬余量 `33,306 B`）
- `L2`: ZIP `5,212,646 B`（硬余量 `30,234 B`）
- `L3`: ZIP `5,231,078 B`（硬余量 `11,802 B`，建议线余量 `7,706 B`，`remainingSavingsNeededForTargetZip = 0`）

### 5.2 基于 `E` 实测起点的后续工单真实余量预判

从 `E` 实测最大值（`lite.zip = 5,188,070 B`，`dist = 841,754 B`）叠加 `SPEC.md` §4.1 后续工单预算：

| 目标分档 | 后续增量预算（ZIP / `dist`） | 预计 `lite.zip` (B) | ZIP 相对建议线余量（`5,238,784 B`） | 预计 `dist/` (B) | `dist` 相对硬上限余量（`860,160 B`） | 预判结果 |
|---|---|---:|---:|---:|---:|---|
| **`L1`**（`+B01..B03`） | `+15,360` / `+8,192` | `5,203,430` | **`+35,354 B`** | `849,946` | **`+10,214 B`** | **稳过** |
| **`L2`**（`+B04`） | `+18,432` / `+14,336` | `5,206,502` | **`+32,282 B`** | `856,090` | **`+4,070 B`** | **稳过**（建议 `dist` 留余量） |
| **`L3`**（`+P1-01/02`） | `+36,864` / `+18,432` | `5,224,934` | **`+13,850 B`** | `860,186` | **`-26 B`** | **ZIP 宽裕通过；`dist` 需收敛 `<= +16,358 B`** |

### 5.3 分档裁决建议

- **Rust / ZIP 侧结论**：候选 `E` 为轻量精简版腾出了 **`54,810 B` 硬余量（`50,714 B` 建议线余量）**，完全可容纳 **`L3` 全功能档（`P0 + B01–04 + P1`）**。
- **`dist/` 前端侧风险提示**：因 `P0-02` 审批页守卫已占用 `+3,506 B` `dist/`，当前 `dist/` 距 `858,112 B` 建议线余量为 **`16,358 B`**（距 `860,160 B` 硬上限余量 **`18,406 B`**）。后续 `B01–B04` 与 `P1-02` 在前端增量上须严格控制总增量 `<= 16,358 B`（硬底线 `<= 18,406 B`），否则由 `R01` 依据 `measure_fusion.mjs` 自动触发分档裁决降级至 **`L2`**（关闭 `fusion-p1` / `VITE_ENABLE_P1=0`）或 **`L1`**（关闭 `fusion-b04` / `VITE_ENABLE_B04=0`）。

---

## 6. 回归验证结果

- `npx tsc --noEmit`：**通过（0 错误）**
- `npm test`：**123 / 123 通过**
- `npm run build` + `node scripts/check_release_bundle.mjs`：**通过**（`dist=841754 bytes <= 860160 B`, `distFiles=21`, `scanned=103 files`）
- `cargo test --locked -j 1 -- --test-threads=4`：**400 / 400 通过**（lib `336` + 17 个集成测试文件 `64`）
- 隔离三轮构建隐私与归档检查（`auditReleaseBinary` + `assertCleanZip`）：**3/3 通过**，零路径/密钥泄露，未触碰 `release-portable/`、`release-dist/` 与桌面版本。
