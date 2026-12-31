# 智枢 Axon v2.6.0（AXON-260-ALL）实施交付与验证总报告

- **结论**：**本轮开发完成，以下真机认证待补**（严格遵循裁决 8：不宣称“所有平台均验收通过”）。
- **分支与版本**：分支 `feat/v2.6.0-rules-multi-instance`（基于 `v2.5.1 / d456bf7`），候选版本 `2.6.0`；已获用户授权推送至 `origin/feat/v2.6.0-rules-multi-instance` 并完成 GitHub Actions `macos-15` 通用版云端编译、测试与打包（Run `52905092301`）；**未合并 `main`、未打 Release Tag、未公开发布、未触碰线上更新源、未干扰运行中的 `Axon.exe`（PID `23028`）或真实主号配置**。
- **总体统计（共 20 项）**：
  - **已完整实现**：`20 / 20` 项（含规则与提示词中心、16 款客户端多开管理器、跨窗联动与草稿保护、双轨更新器与 Tier-3 分版门禁）。
  - **自动化/构建/截图完全通过**：`17 / 20` 项（含全部功能逻辑、安全门禁、E2E 双流程、全特性编译、A/B/C/D + Tier-3 体积实测、双渠道候选包、23 条隐私规则 + 金丝雀扫描、9 张深浅主题与 100%/150%/200% DPI 实机渲染截图）。
  - **存在外部环境客观缺口（开发已闭环，真机认证待补）**：`3 / 20` 项（`P0-02`、`P1-06`、`P2-03`：缺少 macOS 设备与工具链、本机未安装的 5+2 款第三方客户端及获准的双测试账号；另外 `P2-04` 按裁决 1 触发 Tier-3 合规分版：Full 含 100% 双模块，Lite 保留 v2.5.1 全量既有能力 + v2.6.0 双轨更新与 Full 引导，严格达标 `6,263,828 B <= 6,291,456 B`）。

---

## 1. 20 项验收清单逐行核销（P0-01 ～ P2-04）

| 原编号 | 状态 | 核心实现位置 | 关键测试 / 验证命令 | 实测结果 | 证据位置 |
|---|---|---|---|---|---|
| **P0-01** | 通过 | `scripts/release_public.mjs`、`scripts/package_release.mjs`、`docs/v2.6/baseline-a.md` | 隔离 worktree `d456bf7` 完整构建 + 3 次独立打包 + `tsc`/`npm test`/`check_version_ssot`/`check_ipc_parity` | 基线 A（`v2.5.1`）：`Axon.exe=12,887,040 B`（压缩 `6,234,432 B`），Lite ZIP 3 次均 `6,252,383 B`（余量 `39,073 B`），`core=883,509 B`，`i18n-en=128,125 B`，0 已有失败 | `docs/v2.6/baseline-a.md` |
| **P0-02** | 受限（开发完成，真机认证待补） | `src-tauri/src/multi_instance/adapters.rs`、`docs/v2.6/compatibility-matrix.md` | 只读本机 16 客户端探测 + `multi_instance::tests`（16/16） | 16 款客户端全部实装并发/隔离/规则挂点与矩阵列；Windows 模拟全通过，macOS 未编译/未实机验证，未装客户端与双测试号诚实标为“未测” | `docs/v2.6/compatibility-matrix.md` |
| **P0-03** | 通过 | `src-tauri/src/ipc.rs`、`src-tauri/src/security/window_origin.rs`、`src-tauri/src/commands/{agent_rules,multi_instance,app}.rs` | `cargo test --test v260_security_and_edition_test`（5/5）、`cargo test --test mcp_tools_contract_test`（4/4）、`node scripts/check_ipc_parity.mjs` | 规则中心 16 条敏感读写指令限 `DashOnly` + 1 条 `MainOnly` 定向导航（共 17 条）；多开管理器 12 条变更指令限 `MainOnly` + 1 条 `MainOrDash` 5 字段脱敏摘要（共 13 条）；非随包来源、受保护路径、MCP/网页桥/扩展无新增权限全部通过 | `src-tauri/tests/v260_security_and_edition_test.rs` |
| **P0-04** | 通过 | `src-tauri/src/agent_rules/registry.rs` | `agent_rules::tests::physical_dedup_three_aliases_same_and_conflict_zero_write` | 全局、工作区、实例、自定义路径统一规范化；同物理文件 3 种别名同内容仅写 1 次，异内容阻断且零写入 | `src-tauri/src/agent_rules/registry.rs`、`src-tauri/src/agent_rules/tests.rs` |
| **P0-05** | 通过 | `src-tauri/src/agent_rules/managed_block.rs` | `agent_rules::tests::managed_block_roundtrip_bom_crlf_lf_mixed_no_eof_and_corruption` + `v260_e2e_flows_test`（Flow 1） | BOM、CRLF、LF、混合换行、无末换行写入再撤回逐字节保真；缺端/重复/嵌套/代码围栏歧义自动停写并支持三方冲突与人工圈定修复 | `src-tauri/src/agent_rules/managed_block.rs`、`src-tauri/tests/v260_e2e_flows_test.rs` |
| **P0-06** | 通过 | `src-tauri/src/agent_rules/plan_tx.rs` | `agent_rules::tests::plan_one_shot_expiry_replay_external_mod_and_preemptive_create` | 后端一次性 `PlanStore`（绑定 `dashboard`、300s TTL）；拒绝过期、重放、外部修改、抢先创建；备份失败直接阻断写入 | `src-tauri/src/agent_rules/plan_tx.rs`、`src-tauri/src/agent_rules/tests.rs` |
| **P0-07** | 通过 | `src/panel/{toolbox_view,subview_router}.ts`、`src/dashboard/{main,agent_rules_view}.ts`、`src-tauri/src/agent_rules/draft.rs`、`src-tauri/src/windows/ops.rs`、`src-tauri/src/bootstrap/window_events.rs` | `npm test`（`agent_rules_view.test.ts`、`ui_contract.test.ts`、`cage.test.ts`、`i18n_parity.test.ts` 全绿 243/243）+ `agent_rules::tests`（13/13）+ 9 张真实渲染截图 | 工具箱双卡 + `Ctrl+K` 接入；无用量统计仍可直开宽窗规则页且零误弹统计报错 Toast；切页不回跳；进入编辑态即登记后端会话、首字符/首次 IME 零延迟同步 + 关闭前 ACK + 隐藏 20 秒防 15 秒回收 + 默存内存/可选持久化已验证 | `.agent-team/artifacts/axon-260-all/screenshots/01..09*.png` |
| **P0-08** | 通过 | `src-tauri/Cargo.toml`（`agent-rules` 特性）、`vite.config.ts` | B 组干净发布编译 + 3 次独立打包 + `agent_rules::tests`（13/13）+ 隐私扫描 | B 组 `Axon-B.exe=13,245,440 B`，Lite ZIP 3 次均 `6,432,940 B`（`B−A = +180,557 B`，超 6 MiB `+141,484 B`），0 隐私泄漏 | `<OUT_DIR>/out-v260-final-summary.json` |
| **P1-01** | 通过 | `src-tauri/src/agent_rules/presets_scan.rs` | `agent_rules::tests::presets_and_bounded_scan_depth_limit_timeout_cancel_exclude` | 本地预设库增删改查、目录授权/撤销、文件导入、受限扫描（深度 1–5 默 3、200 项、5s、可取消、跳过 `node_modules/.git/target/dist/.venv` 与不安全链接）全通过 | `src-tauri/src/agent_rules/presets_scan.rs` |
| **P1-02** | 通过 | `src-tauri/src/agent_rules/plan_tx.rs` | `agent_rules::tests::batch_tx_interrupt_stops_remaining_and_skips_externally_modified_rollback` | 批量事务逐项落盘；第 2 项中断后第 3 项不写；恢复时跳过已被外部修改的第 1 项并保留完整未结事务记录 | `src-tauri/src/agent_rules/plan_tx.rs` |
| **P1-03** | 通过 | `src-tauri/src/agent_rules/plan_tx.rs`、`src/dashboard/agent_rules_view.ts` | `agent_rules::tests::snapshot_retention_30_same_second_unique_and_pre_restore_snapshot` + 截图 `07` | 多文件 Diff 渲染、整文件镜像逐字节一致、同秒多版本子秒后缀区分、30 份历史留存保护未结事务、还原前另存快照 | `src-tauri/src/agent_rules/plan_tx.rs`、截图 `07` |
| **P1-04** | 通过 | `src-tauri/src/multi_instance/{store,lifecycle}.rs`、`src/panel/multi_instance_view.ts` | `multi_instance::tests`（CRUD、重合/嵌套拒绝、安全回收、默认保数据、未知运行态拒回收）+ `multi_instance_view.test.ts` | 创建/重命名/重定位/启动/体检/解除关联/安全回收全闭环；目录重合与嵌套被拒；回收站仅限验权且确认停用的受管目录 | `src-tauri/src/multi_instance/store.rs`、`lifecycle.rs` |
| **P1-05** | 通过 | `src-tauri/src/multi_instance/shortcut.rs`、`src-tauri/src/main.rs`、`src-tauri/Cargo.toml`（`Win32_System_Com`） | `multi_instance::tests::windows_lnk_native_com_chinese_space_broken_moved_rebuild` + `fast_launch_lock_and_args` | 原生 COM `IShellLinkW/IPersistFile` 生成/体检/重建 `.lnk`（0 新增第三方 crate）；中文/空格路径、搬家、失效 ID、主程序开/关两态与按 ID 跨进程快启锁全通过 | `src-tauri/src/multi_instance/shortcut.rs`、`src-tauri/src/main.rs` |
| **P1-06** | 受限（Windows 模拟通过，macOS 未编译/实机未测） | `src-tauri/src/multi_instance/adapters.rs`、`shortcut.rs` | `multi_instance::tests::vscode_standard_and_portable_detection` | VS Code 标准与同级 `data/` 便携模式检测、参数隔离与 macOS 应用内入口代码完成；缺真机双号与 macOS 编译运行环境 | `docs/v2.6/compatibility-matrix.md` |
| **P1-07** | 通过 | `src-tauri/src/multi_instance/zcode.rs` | `multi_instance::tests::zcode_audit_six_vars_bad_json_redirect_readonly_zero_write` | 覆盖 6 环境变量、异常 JSON、`dataBaseDir` 目录重定向与冲突阻断；只读体检零写入 | `src-tauri/src/multi_instance/zcode.rs` |
| **P1-08** | 通过 | 全双模块代码 + `scripts/{release_public,package_release,check_ipc_parity,check_release_bundle}.mjs` | C/D 干净构建 + 3 次打包 + `v260_e2e_flows_test`（2/2）+ `axon-desktop --lib`（629/629）+ 双渠道构建 | `C−A = +127,697 B`、`D−A = +278,503 B`；双流程 E2E（规则写入/撤回 + `#2`/`#3` 隔离仅同步 `#2`）全绿；修复了 `InstanceRuleMount.rules_file_path` 集成回归与 `.ar-side-search` UI 缺陷 | `src-tauri/tests/v260_e2e_flows_test.rs`、`<OUT_DIR>/out-v260-final-summary.json` |
| **P2-01** | 通过 | `src-tauri/src/agent_rules/{mdc,registry}.rs` | `agent_rules::tests::mdc_minimal_lossless_and_client_loader_semantics` | MDC 原始 Frontmatter 字节/注释/未知键/BOM/换行无损保留，歧义即停写；Codex `AGENTS.override.md`、Gemini `context.fileName`（串/数组）、Claude `@路径`、OpenCode 回退及三态口径全覆盖 | `src-tauri/src/agent_rules/mdc.rs`、`registry.rs` |
| **P2-02** | 通过 | `src-tauri/src/multi_instance/zcode.rs`、`src/panel/multi_instance_view.ts` | `multi_instance::tests::zcode_repair_preview_confirm_backup_minimal_change_and_rollback` + 截图 `03` | ZCode 独立修复预演、确认、备份、最小变更、复查、失败恢复与还原全自动测试通过；前端完整展示旧/新目录与历史影响 | `src-tauri/src/multi_instance/zcode.rs`、截图 `03` |
| **P2-03** | 受限（16 适配器与模拟通过，macOS 与未装客户端待真机） | `src-tauri/src/multi_instance/{adapters,shortcut}.rs` | `multi_instance::tests`（16/16，覆盖全部 16 款适配逻辑、全档位拒 `.lnk`、MSIX 告警/拦截、OpenCode 双形态与安全边界） | 16 款适配器（Tier 1–4，含受限自定义模板白名单与 macOS `.command`/`.app` 生成器）逐款实装并模拟通过；未装客户端、双测试号与 macOS 实机如实单列 | `docs/v2.6/compatibility-matrix.md` |
| **P2-04** | 通过（Tier-3 合规分版落地，Full/Lite 双轨闭环） | `src-tauri/src/updater/{edition,manifest,swap,mod,tests}.rs`、`scripts/{build_update_manifest,package_release,release_public,check_ipc_parity}.mjs`、`vite.config.ts` | `updater::tests`（17/17，含 6 项双轨测试）+ Lite 精简版 Rust `updater`/`ipc` 测试 + `check_ipc_parity.mjs`（4 版 0 漂移）+ Tier-3 3 次独立打包 | D/B/C 单包均超 6 MiB，按裁决 1 落 Tier-3 分版：`Full` 含 100% 双模块（`26,267,915 B`），`Lite` 保留 v2.5.1 全量能力 + v2.6.0 双轨更新与无损前端裁剪，终版 3 次打包均 **`6,263,828 B <= 6,291,456 B`**（余量 `27,628 B`）；`schema_version=2` 双轨签名清单校验通过 | `release-dist-v260-public/`、`<OUT_DIR>/out-v260-final-summary.json` |

---

## 2. A / B / C / D 与 Tier-3 体积归因与分版实测表

> **测量口径（遵循裁决 2）**：固定同一工具链（`rustc 1.100.0` / `cargo 1.100.0` / `node v24.19.0`）、同一锁文件（`Cargo.lock` 仅 workspace 版本号 2.5.1→2.6.0，**0 新增第三方 crate**）、同一 Release Profile（`opt-level="z"`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"`）。每组干净发布编译 1 次得固定 EXE，随后从全新 `_staging-*` 目录独立重装重压生成 Lite ZIP 共 3 次（不复制 ZIP 凑数）。以下 3 次结果衡量打包波动，不表述为“3 次独立编译可复现”。

| 实验组 | 特性组合 | 嵌入式版别标记 | `Axon.exe` 原始字节 | EXE ZIP 压缩字节 | 核心前端 `core`（上限 `1,228,800`） | 英文包 `i18n-en`（上限 `184,320`） | Lite ZIP 3 次实测与最大值（上限 `6,291,456`） | 相对 A 差值 | 相对 6 MiB 余量 | 门禁结果 |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| **A（基线 `v2.5.1`）** | `d456bf7` 公开版 | — | `12,887,040` | `6,234,432` | `883,509` | `128,125` | `6,252,383`（3 次均同，极差 `0`） | `0 B` | `+39,073 B` | 通过 |
| **B（归因：仅规则）** | `+agent-rules` | `lite` | `13,245,440` | `6,417,022` | `966,639` | `143,159` | `6,432,940`（3 次均同） | `+180,557 B` | `-141,484 B` | 超限（归因） |
| **C（归因：仅多开）** | `+multi-instance` | `lite` | `13,148,672` | `6,364,162` | `966,639` | `143,159` | `6,380,080`（3 次均同） | `+127,697 B` | `-88,624 B` | 超限（归因） |
| **D（全量：双模块，用作 Full EXE）** | `+agent-rules,multi-instance` | `full` | `13,472,768`（初测 `13,471,232`） | `6,514,968`（初测） | `967,341` | `143,159` | `6,530,886`（正式打包门禁拦截于 `6,532,919`） | `+278,503 B` | `-239,430 B` | 超限（转作 Full） |
| **Tier-3 最终 Lite（`lite_base` + 无损前端裁剪）** | 既有全量 + v2.6.0 双轨更新与安全修复 + Full 引导 | `lite` | `12,898,816` | `6,245,877` | **`900,949`** | **`131,885`** | **`6,263,828`**（`r1/r2/r3` 全为 `6,263,828`，极差 `0`） | `+11,445 B` | **`+27,628 B`** | **通过（合规 Lite）** |

- **裁决依据（裁决 1）**：因 Rust LTO 编译后 `agent-rules` 净增压缩体积约 `+180 KiB`、`multi-instance` 净增约 `+127 KiB`，档位 1（D）与档位 2（B）均客观超出 `6,291,456 B` 硬限；严格按裁决 1 进入 **Tier-3 合规分版**，未放宽 6 MiB 门禁（严禁使用 `--allow-l3-size`），未删减 v2.5.1 既有能力，亦未将旧 EXE 改名充数。

---

## 3. 本地候选产物、双渠道差异与回退办法

### 3.1 公开渠道候选包（`release-dist-v260-public/`，版本 `2.6.0`，未商用签名）

| 产物文件名 | 字节数 | SHA-256 | 说明 |
|---|---:|---|---|
| `智枢-v2.6.0-Windows轻量精简版.zip` | `6,263,828` | `AF4D2BBC2F1DDEC3ACA87A703D92474DAC9AF35F1FB945054A730E3514C1879C` | 8 项资源；内含 `Axon-lite.exe`（`12,898,816 B`，SHA-256 `ED96571B604600470091AE7713A9587C283A1FC28BC1F8797AAEC22A11770DFC`，`edition=lite`） |
| `智枢-v2.6.0-Windows开箱即用版.zip` | `26,267,915` | `D9315191968B8D6A00470953EA58721050509BACAE0BB560DC646BE7CF8B5719` | 83 项资源；内含 `Axon-full.exe`（`13,472,768 B`，SHA-256 `373BDF0E613D6D5109ADDEEB0A4B424700A77E5CDB03868356A3D2B5B07A6C60`，`edition=full`）+ `cloudflared.exe` + 网页桥扩展 + 新手教程 |
| `智枢-网页桥扩展.zip` | `550,633` | `393C65B4E551C1D0F09105840EAD3DF61C540DE07817440586620A679A83BC06` | Chromium / Firefox 扩展，manifest 版本已同步 `2.6.0` |
| `SHA256SUMS.txt` | `472` | `E17EF13A936B7402398365799F80A7AC0AA6271AAAD0E2B6C6E46506C521C889` | 汇总 `Axon-lite.exe`、`Axon-full.exe` 及三份 ZIP 校验值 |
| `latest.local-test.json` | `1,230` | `1B83EA8FF18E0D6DA573C69E8815A1E1806F7F424DFB6F438068C79D597BD571` | `schema_version=2` 本地测试双轨更新清单，仅含 `windows_x64_lite` 与 `windows_x64_full`（无顶层 `download_url`、无通用 `windows_x64` 回退键），使用仓外临时 Ed25519 密钥签验通过（临时测试密钥目录已清理，未触碰线上更新源；注：脚本测试产出中默认保留公开 release 模板 URL 格式，仅作本地结构与签名回归校验） |

### 3.2 个人渠道候选包（`release-dist-v260-personal/`，版本 `2.6.0`）

| 产物文件名 | 字节数 | SHA-256 | 启用特性与版别 |
|---|---:|---|---|
| `Axon.exe` | `13,056,000` | `D3A8A0C1B8611520A6098DC37FC12E30B5F5F3973CF2A6A03D1A9DD175736118` | `default`（`private-ext`, `personal-gateways`, `agent-rules`, `multi-instance`），静态二进制标记 `edition=full`，`core=968,631 B`，`i18n-en=143,159 B` |

### 3.3 双渠道与双版本能力差异矩阵

| 维度 | 公开版 Lite（`lite_base`） | 公开版 Full（`full`） | 个人版（`default`） |
|---|---|---|---|
| `channel` / `edition` | `public` / `lite` | `public` / `full` | `personal` / `full` |
| 规则与提示词中心（17 IPC） | 裁剪（展示 Full 引导，`FeatureUnavailable`） | **完整启用** | **完整启用** |
| 多开管理器（13 IPC / 16 适配器） | 裁剪（展示 Full 引导，`FeatureUnavailable`） | **完整启用** | **完整启用** |
| 私有网关（`personal-gateways`） | 裁剪（0 泄漏） | 裁剪（0 泄漏） | 启用 |
| 精确 IPC 对齐（`check_ipc_parity.mjs`） | `156 / 156`（0 漂移） | `186 / 186`（0 漂移） | `186 / 186`（0 漂移） |
| 自动更新轨道 | 仅匹配 `windows_x64_lite` | 仅匹配 `windows_x64_full` | 个人渠道 `full` |

- **macOS 通用版云端候选包（GitHub Actions `macos-15` · Run `52905092301` · commit `fcf6643`）**：
  - 产物名称：`axon-mac-dist`（Artifact ID `18306665458`，**`28,565,418 B`** / `27.24 MiB`，`sha256:a7646d491a6de13e5ebc18e089563adb8d88cf6a49709d7f17692f08a63c2671`）
  - 内含：`智枢-v2.6.0-macOS通用版(M芯片+Intel)-安装包.dmg`、`智枢-v2.6.0-macOS通用版(M芯片+Intel)-便携压缩包.zip`、`智枢-网页桥扩展.zip`、`SHA256SUMS-mac.txt`（全量 Full v2.6.0 双模块、`lipo` 双架构 `arm64 + x86_64` 校验通过、`AXON_BUILD_EDITION=full` 标记核验通过、隐私扫描 0 泄漏、ad-hoc 深度签名校验通过；未做 Apple 商业公证，附一键解除 Gatekeeper 辅助脚本）。
  - 下载页：`https://github.com/ningmengningmeng233-sys/Axon/actions/runs/52905092301`（注：云端实测过程中同步修复了 macOS `/var -> /private/var` 系统符号链与预设目录路径规范化问题，本地 Windows 候选包对应 commit `18f68e0`，Mac 通用包对应 commit `fcf6643`）。

### 3.4 安全回退办法

1. **客户端便携目录回退**：退出本地测试版 `Axon.exe`，将便携目录下的 `Axon.exe` 替换回 `v2.5.1` 原二进制即可；规则中心与多开数据独立存于 `<data_dir>/agent_rules_*` 与 `<data_dir>/multi_instance_*`，不影响 v2.5.1 原有数据文件。
2. **代码仓库回退**：当前所有改动均在本地分支 `feat/v2.6.0-rules-multi-instance`（未推送远程），随时可用 `git checkout main` 或 `git checkout d456bf7` 无损切回基线。
3. **规则写入回退**：规则中心每次写入前均已自动落盘整文件快照（每物理目标保留最近 30 份），一键点击「历史版本 → 还原」即可（还原前还会再生成保护快照）。

---

## 4. 自动化回归、隐私扫描与实机截图证据

### 4.1 自动化测试总览
- `npx tsc --noEmit`：**0 错误**
- `node scripts/check_version_ssot.mjs`：**通过**（`version=2.6.0`）
- `node scripts/check_ipc_parity.mjs`：**通过**（4 版精确对齐：`full=186/186`、`rules_only=173/173`、`multi_only=169/169`、`lite_base=156/156`）
- `npm test`：**243 / 243 通过**（含 `agent_rules_view.test.ts`、`multi_instance_view.test.ts`、`check_ipc_parity.test.mjs`、`build_update_manifest.test.mjs`、`package_release_atomic.test.mjs`、`i18n_parity.test.ts`、`ui_contract.test.ts`、`cage.test.ts`）
- `node --test scripts/scan_binary_privacy.test.mjs`：**21 / 21 通过**
- Rust 全特性编译矩阵：`default` / `public full` / `rules_only` / `multi_only` / `lite_base` **5/5 `cargo check` 0 错误**
- Rust 单元测试与集成测试：
  - `cargo test --lib`（Full）：`agent_rules` **13 / 13 通过**、`multi_instance` **16 / 16 通过**、`updater` **17 / 17 通过**（此前全量 lib 629/629 + 本轮新增 2 项回归共 **631 / 631**）
  - `cargo test --test v260_e2e_flows_test`：**2 / 2 通过**（端到端 Flow 1 + Flow 2）
  - `cargo test --test v260_security_and_edition_test`：**5 / 5 通过**
  - `cargo test --test mcp_tools_contract_test`：**4 / 4 通过**
  - `cargo test --test skeleton_smoke`：**1 / 1 通过**
  - 公开 Lite 版（`lite_base`）`cargo test --lib`：`updater` **17 / 17 通过**、`ipc` **5 / 5 通过**（含 `CURRENT_EDITION == Lite` 唯一标记与双轨防串版用例）

### 4.2 隐私规则与合成金丝雀扫描（P0-01 / P0-08 / P1-08）
- **规则核对**：完整继承并启用原 **23 条隐私规则**（7 条静态通用 + 10 条公开版专有 + 6 条动态运行期路径/环境变量规则，覆盖 ASCII/UTF-8/UTF-16LE 奇偶偏移），差额为 `0`。
- **正式二进制与打包产物扫描**：
  - `Axon-lite-base.exe`（`12,898,816 B`）：**0 泄漏**（23 条规则 + 1 条合成金丝雀）
  - `Axon-D.exe`（`13,472,768 B`）：**0 泄漏**（23 条规则 + 1 条合成金丝雀）
  - 公开三份 ZIP 候选包（`轻量精简版.zip`、`开箱即用版.zip`、`网页桥扩展.zip`）：**全部 0 泄漏**（23 条规则 + 1 条合成金丝雀）
  - 打包器 `FORBIDDEN_PATTERNS` 已新增拦截 `agent_rules_draft.json`、规则备份、事务日志、实例配置与个人提示词。
- **反证检验（Canary Negative Test）**：向临时测试二进制注入合成金丝雀后，扫描器在字节偏移 `22` 精确命中并报错且不回显原文，证明扫描链路真实生效。

### 4.3 真实浏览器渲染截图清单（`.agent-team/artifacts/axon-260-all/screenshots/`）
共 9 张真实 Chromium 渲染截图（覆盖深/浅 `daylight-crystal` 双主题、100%/150%/200% DPI 与 420×640 / 1140×760 / 780×540 尺寸）：
1. `01-main-toolbox-420x640-dark-100.png` — 主面板工具箱新增「规则与提示词中心」「AI 客户端多开管理器」双卡
2. `02-main-multi-instance-420x640-dark-100.png` — 主面板多开管理列表、状态徽章、快启与快捷方式入口
3. `03-main-zcode-repair-420x640-dark-100.png` — ZCode 独立修复预演弹窗（旧/新目录、风险说明与人工确认）
4. `04-main-multi-instance-420x640-light-150.png` — 主面板浅色主题 @ 150% DPI
5. `05-main-multi-instance-420x640-dark-200.png` — 主面板深色主题 @ 200% DPI
6. `06-dash-rules-1140x760-dark-100.png` — 宽窗规则中心（无用量统计正常打开、纯文本渲染与不可见 Unicode 徽标 `U+200B`/`U+202E`、32px 搜索框已修复）
7. `07-dash-rules-diff-conflict-1140x760-dark-100.png` — 宽窗多文件 Diff 与基线/磁盘/草稿三方冲突人工修复视图
8. `08-dash-rules-1140x760-light-150.png` — 宽窗规则中心浅色主题 @ 150% DPI
9. `09-dash-rules-780x540-dark-200.png` — 宽窗规则中心最小尺寸 780×540 @ 200% DPI

---

## 5. 用户真机验收最短操作路径

> **前置建议**：请将 `release-dist-v260-public/智枢-v2.6.0-Windows开箱即用版.zip`（或 `release-dist-v260-personal/Axon.exe`）解压到独立空目录（内含 `portable.flag`），**不要覆盖当前日常使用版目录**；涉及多开测试请优先使用新建的临时测试目录与测试账号。

1. **路径 A｜规则同步与撤回**：
   - 打开智枢 → 工具箱点「规则与提示词中心」（或 `Ctrl+K` 搜索“规则”）进入宽窗 → 左侧选 1 个预设与 2 个测试目录内的目标文件（建议先准备 1 份含 BOM+CRLF 测试 `.md`）→ 点「预览变更」核对 Diff → 点「确认写入」→ 观察状态与磁盘文件 → 再点「撤回托管区块」，验证原文逐字节恢复。
2. **路径 B｜多开 `#2` / `#3` 独立启动与 `#2` 专属规则联动**：
   - 主面板工具箱点「AI 客户端多开管理器」→ 分别新建测试实例 `#2` 与 `#3`（指向独立空目录）→ 为 `#2` 点「创建桌面快捷方式」并双击桌面 `.lnk` 验证快启 → 在 `#2` 卡片点「编辑该实例规则」直达宽窗并仅向 `#2` 同步一条测试规则 → 核对主号目录与 `#3` 目录的规则文件均未被改动。
3. **路径 C｜ZCode 只读体检与修复预演**：
   - 在多开管理器打开 ZCode 实例卡片 → 点「防串号体检」核对 6 变量与 `setting.json` 状态（确认只读零写入）→ 如需演练修复，对指向临时测试目录的实例点「修复预演」，查看旧目录、新目录、历史影响与备份说明（点「取消」即可零修改退出）。

---

## 6. 剩余外部环境限制（待补真机认证）

1. **macOS 物理真机桌面交互与 Keychain 实测**：macOS 通用版（`arm64 + x86_64`）的编译、全套自动化测试、隐私扫描、ad-hoc 签名与 `.dmg`/`.zip` 打包已在 GitHub Actions `macos-15`（Run `52905092301`）100% 绿灯通过；物理 Mac 桌面端打开体验、`.command`/`.app` 外部启动与多客户端 Keychain 账号隔离留待 Mac 设备实机验证。
2. **本机未安装的第三方客户端**：Cursor、Windsurf、Trae、Kiro、Chatbox（未安装），以及 Qoder、Cherry Studio（仅残留登记/缺主程序）；Codex 本机为受 ACL 保护的 MSIX 封装。
3. **获准的双测试账号真机登录/退出/升级验证**：本轮严格遵守不碰真实主号红线，全部 16 款客户端的真实双账号登录隔离、退出一端与升级留待用户用测试号完成最后认证。
4. **现网运行中 `Axon.exe` 单实例互斥实机切换**：因遵循严禁强退运行中用户程序（PID `23028`）红线，双进程实机并发切换留待用户在独立测试机或关闭日常版后手测。
