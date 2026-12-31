# AXON v2.6.0 客户端多开与规则适配能力矩阵（实现后终版 · P0-02 / P2-03）

- **更新日期**：2026-12-31（分支 `feat/v2.6.0-rules-multi-instance`，目标候选版本 `2.6.0`，对照基线 `v2.5.1 / d456bf7`）
- **当前主机环境**：`Microsoft Windows 11 专业版`（`10.0.26300`，Build `26300`，`64-bit`）；工具链 `rustc 1.100.0` / `cargo 1.100.0` / `node v24.19.0` / `npm 10.8.2`
- **核验原则（遵循总工单 §4 & 裁决 8）**：
  - 状态严格取 `通过` / `受限` / `不支持` / `未测`。
  - **实现** / **编译** / **模拟** / **真机** / **账号验证**五列分开汇报，绝不以“模拟测试通过”或“目录存在”冒充真机并发或账号隔离通过。
  - 全程未触碰本机运行中的生产版 `Axon.exe`（PID `23028`），未强退真实客户端，未读写或迁移用户主号凭据。
- **真实外部环境缺口（仅限客观条件）**：
  1. **macOS 云端编译与全套测试已通过，真机桌面交互待补**：已通过 GitHub Actions `macos-15` 云端构建机（Run `52905092301`，commit `fcf6643`）跑通全部 macOS 前端门禁、617+ 项 Rust 单元/E2E/安全测试（含默认/精简/公开完整三档）、Apple Silicon + Intel 双架构通用 `.app` 编译、隐私 0 泄漏扫描、`AXON_BUILD_EDITION=full` 标记核验、ad-hoc 深度签名校验与 `.dmg`/`.zip` 打包（产物 `axon-mac-dist`，`28,565,418 B`，`sha256:a7646d491a6de13e5ebc18e089563adb8d88cf6a49709d7f17692f08a63c2671`）。因本机无物理 Mac，macOS 桌面 GUI 启动与 Keychain 双号实测仍诚实保留为**真机未测**。
  2. **部分客户端未在本机安装**：Cursor、Windsurf、Trae、Kiro、Chatbox 未安装；Qoder 与 Cherry Studio 仅见残留登记/启动器桩（主程序缺失）。
  3. **未提供获准的双测试账号**：严禁在开发阶段操作用户真实主号登录或退出，故全部 16 款客户端的“真实双号登录/退出/重启/升级账号隔离”均诚实保留为 **未测**，留待用户按验收步骤使用测试身份实机认证。
- **路径脱敏约定**：以 `%LOCALAPPDATA%`、`%APPDATA%`、`%USERPROFILE%`、`<ALT_DRIVE>`、`<NPM_GLOBAL>` 代替本机真实盘符与用户名。

---

## 1. 16 款客户端多开与规则联动能力矩阵

| # | 客户端（Tier） | 探测版本（Windows） | 平台 | 核心隔离机制与规则挂点 | 并发启动 | 配置隔离 | 账号隔离 | 实现 | 编译 | 模拟 | 真机 | 账号验证 | 主要缺口与已知约束 |
|---:|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | **VS Code**（Tier 1） | `1.147.0`（commit `8a14f0cc1b`） | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir` + 同级 `data/` 便携模式检测；规则挂点 `user-data/User/prompts/copilot-instructions.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（便携拦截、参数、双实例隔离单测） | 未测 | 未测 | 检测到便携 `data/` 时自动阻断并告警；缺双测试号与 macOS 实机；首次窗口可交互耗时需真机实测。 |
| 2 | **Cursor**（Tier 1） | 未安装 | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `.cursor/rules/axon-rules.mdc`（含 MDC Frontmatter 保真） | 未测 | 未测 | 未测 | 已实现（`adapters.rs` + `mdc.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（配置、挂点、MDC 保真与 `.md`/`.mdc` 格式区分单测） | 未测 | 未测 | 本机未安装 Cursor；无双测试号；macOS 未编译、未实机验证。 |
| 3 | **Windsurf**（Tier 1） | 未安装 | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `user-data/User/global_rules.md`（12 KiB 软上限告警） | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（参数与软上限提示单测） | 未测 | 未测 | 本机未安装 Windsurf；无双测试号；macOS 未编译、未实机验证。 |
| 4 | **Trae**（Tier 1） | 未安装 | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `user-data/User/rules/AGENTS.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（适配器单测） | 未测 | 未测 | 本机未安装 Trae；需真机核验系统凭据库/单实例锁；macOS 未编译、未实机验证。 |
| 5 | **Kiro**（Tier 1） | 未安装 | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `user-data/User/steering/AGENTS.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（适配器单测） | 未测 | 未测 | 本机未安装 Kiro；无双测试号；macOS 未编译、未实机验证。 |
| 6 | **Qoder**（Tier 1） | 注册表 `0.4.4`（主程序缺失） | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `user-data/User/rules/AGENTS.md`；健康检查自动识别缺失主程序并支持重定位 | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（缺失二进制与重定位体检单测） | 受限（本机主程序缺失） | 未测 | 本机仅残留 Launcher 桩（缺 `Qoder.exe`），已验证健康体检报错与重新定位流程；macOS 未编译、未实机验证。 |
| 7 | **Antigravity**（Tier 1） | 桌面 `2.43.1`；CLI `agy` `1.6.5` | Win x64<br>macOS | `--user-data-dir` + `--extensions-dir`；规则挂点 `user-data/User/AGENTS.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（适配器与规则挂载单测） | 未测 | 未测 | 需真机双测试号验证 `DevToolsActivePort` 与语言服务并发；macOS 未编译、未实机验证。 |
| 8 | **AGY Lab**（Tier 1） | Electron `44.9.1`（宿主运行中） | Win x64<br>macOS | `--user-data-dir` + `--remote-debugging-port` 独立端口 + `AGY_LAB_DATA_DIR` 隔离；规则挂点 `user-data/User/AGENTS.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（独立调试端口与适配器单测） | 未测 | 未测 | 宿主环境正在运行，开发阶段严禁强退或污染主配置；缺独立双测试号；macOS 未编译、未实机验证。 |
| 9 | **ZCode**（Tier 2） | `4.2.1`（`4.2.1.11467`） | Win x64<br>macOS | 六变量组合：`ZCODE_DESKTOP_USER_DATA_DIR`、`ZCODE_DESKTOP_SESSION_DATA_DIR`、`ZCODE_DATA_BASE_DIR`、`ZCODE_DESKTOP_HOME_DIR`、`ZCODE_DESKTOP_APPLICATION_NAME`、`HOME`；直接绑定真实 `ZCode.exe`（全档位统一拒绝 `.lnk`/`.url` 快捷方式）；内置只读体检与独立修复预演/回滚；规则挂点 `data-base/.zcode/AGENTS.md` | 未测 | 未测 | 未测 | 已实现（`adapters.rs` + `zcode.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（6 变量体检、异常 JSON、目录重定向阻断、`.lnk` 拒绝、修复预演/回滚/还原单测全绿） | 未测 | 未测 | 开发阶段严禁改真实 `%USERPROFILE%\.zcode` 或强退 ZCode；缺双测试号；macOS 未编译、未实机验证。 |
| 10 | **Cherry Studio**（Tier 2） | 注册表 `2.1.6`（主程序缺失） | Win x64<br>macOS | `--user-data-dir` + `APPDATA`（Windows）/ `XDG_*`（非 Windows）隔离；健康检查自动拦截缺失 EXE | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（适配器与缺失检测单测） | 受限（本机主程序缺失） | 未测 | 本机仅剩注册表与 AppData 残留、无主程序；macOS 未编译、未实机验证。 |
| 11 | **Chatbox**（Tier 2） | 未安装 | Win x64<br>macOS | `--user-data-dir` + `APPDATA`（Windows）/ `XDG_*`（非 Windows）隔离 | 未测 | 未测 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（适配器单测） | 未测 | 未测 | 本机未安装 Chatbox；无双测试号；macOS 未编译、未实机验证。 |
| 12 | **Claude Code**（Tier 3） | `2.1.321`（原生 + npm 双装） | Win x64<br>macOS | `CLAUDE_CONFIG_DIR` 隔离（独立 CLI 二进制，拒绝绑定 `WindowsApps`/`ClaudeST` MSIX 封装与 `.lnk`）；规则挂点 `.claude/CLAUDE.md`（支持 `@相对路径` 存在性校验） | 未测 | 未测 | 未测 | 已实现（`adapters.rs` + `agent_rules`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（MSIX/ClaudeST 拦截单测 + **E2E Flow 2** 实测 `#2`/`#3` 创建、隔离启动、仅向 `#2` 同步规则且主号与 `#3` 零改动） | 未测 | 未测 | 模拟可执行文件全流程端到端通过；真实双账号登录/退出/重启留待获准测试账号验证；macOS 未编译、未实机验证。 |
| 13 | **Codex CLI / App**（Tier 3） | MSIX `26.1218.6710.0` | Win x64<br>macOS | `CODEX_HOME` 隔离；预检自动识别 `WindowsApps` MSIX 封装路径并输出 `CODEX_MSIX_RESTRICTED` 受限告警（严禁复制二进制或拆容器）；规则挂点 `.codex/AGENTS.md` + `AGENTS.override.md` 遮蔽检测 | 受限 | 未测 | 未测 | 已实现（`adapters.rs` + `agent_rules`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（MSIX 预检告警单测、override 遮蔽与预算检测单测） | 受限（MSIX 封装待测） | 未测 | 本机 Codex 为 MSIX 封装且无独立 CLI；缺双测试号；macOS 未编译、未实机验证。 |
| 14 | **Gemini CLI**（Tier 3） | `0.68.0` | Win x64<br>macOS | `HOME` + `USERPROFILE` 隔离；规则挂点 `home/.gemini/GEMINI.md`（解析 `settings.json` 的 `context.fileName` 单字符串与数组） | 未测 | 未测 | 未测 | 已实现（`adapters.rs` + `agent_rules`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（`context.fileName` 解析与隔离环境单测） | 未测 | 未测 | 缺双测试号实机验证；macOS 未编译、未实机验证。 |
| 15 | **OpenCode**（Tier 3 + 桌面） | 桌面 `1.18.33`；CLI `1.18.33` | Win x64<br>macOS | CLI 形态用 `XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME` 独立终端拉起；桌面端（检测 `resources/app.asar` / `.app` / `opencode-desktop`）额外附加 `--user-data-dir` 与独立 `APPDATA`；规则挂点 `config/opencode/AGENTS.md` + 回退来源提示 | 未测 | 未测 | 未测 | 已实现（`adapters.rs` + `agent_rules`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（CLI 与 Desktop 双形态启动计划、参数/环境与回退检测单测） | 未测 | 未测 | 缺双测试号实机验证；macOS 未编译、未实机验证。 |
| 16 | **受限自定义 `.exe`/`.app` 模板**（Tier 4） | 不适用（通用模板） | Win x64<br>macOS | 白名单参数（`--profile` / `--user-data-dir` / `--data-dir` / `--config` / `--locale` / `--disable-gpu` / `--new-window`），拒绝任意 shell 注入、危险环境变量（`PATH`/`SystemRoot`/`LD_PRELOAD`/`DYLD_INSERT_LIBRARIES` 等）与 `cmd.exe`/`powershell.exe`/`bash`/`sh` 等壳程序 | 受限 | 受限 | 未测 | 已实现（`adapters.rs`） | Win 通过<br>macOS 云端编译与测试通过 | 通过（安全拒绝 shell/危险变量/非法参数单测） | 受限（视目标软件自身锁机制而定） | 未测 | 若目标软件内置命名互斥锁、固定端口或系统凭据库共用，仍可能受限；不改第三方程序包；macOS `.app` 外部入口未在 macOS 实机验证。 |

---

## 2. 规则中心全目标适配清单（15 内置 + 自定义 `.md/.txt/.mdc`）

除上表 16 款多开适配器外，规则与提示词中心（`src-tauri/src/agent_rules/registry.rs`）完整内置以下目标格式、根目录来源、软预算与加载优先级语义（全部采用**静态与配置验证**，遵循裁决 7，不调用收费模型 API）：

| 目标家族 | 典型规则文件 | 特殊加载语义与状态口径 | 自动化验证 |
|---|---|---|---|
| Claude Code | `~/.claude/CLAUDE.md`、工作区 `CLAUDE.md`、`CLAUDE.local.md` | 解析 `@相对路径` 引用存在性（仅授权根目录内检查，不展开正文） | `agent_rules::tests` + `v260_e2e_flows_test` 通过 |
| Codex CLI / App | `~/.codex/AGENTS.md`、工作区 `AGENTS.md` / `AGENTS.override.md` | 检测 `AGENTS.override.md` 遮蔽并标记“可能被遮蔽”，核验项目合并软预算（32 KiB） | `agent_rules::tests` 通过 |
| Gemini CLI | `~/.gemini/GEMINI.md`、工作区 `GEMINI.md` | 读取 `settings.json` 中 `context.fileName`（支持单字符串与数组）；兼容字段仅标“预计加载” | `agent_rules::tests` 通过 |
| ZCode | `~/.zcode/AGENTS.md`、实例专属 `<instance_home>/.zcode/AGENTS.md` | 与多开实例归属精确联动；区分全局、工作区与实例专属 | `agent_rules::tests` + `multi_instance::tests` 通过 |
| Cursor | `.cursor/rules/*.mdc`、`.cursorrules` | 最小无损 MDC 解析（保留原始 Frontmatter 字节、注释、未知键、顺序、BOM 与换行；歧义时停写改只读预览，不强制 `alwaysApply: true`） | `agent_rules::tests` 通过 |
| Windsurf | `.windsurf/rules/global_rules.md` / `.windsurfrules` | 12 KiB 软上限提示 | `agent_rules::tests` 通过 |
| OpenCode | `~/.config/opencode/AGENTS.md`、工作区 `AGENTS.md` | 记录回退来源（`CLAUDE.md` 等）与预计加载顺序 | `agent_rules::tests` 通过 |
| Antigravity / AGY Lab | `gemini/config/AGENTS.md` | 全局与实例隔离根严格分列，不覆盖运行中宿主目录 | `agent_rules::tests` 通过 |
| Cline / Roo / Kilo / GitHub Copilot | `.clinerules`、`.roorules`、`.kilorules`、`.github/copilot-instructions.md` | 标注工作区共享文件，严禁标为实例专属 | `agent_rules::tests` 通过 |
| 自定义目标 | 用户显式添加的 `.md` / `.txt` / `.mdc` | 受保护系统路径与路径穿越拦截，物理路径规范化 3 别名去重 | `agent_rules::tests` + `v260_security_and_edition_test` 通过 |

---

## 3. Windows 原生快捷方式与 macOS 入口验证说明

- **Windows 原生 `.lnk`（P1-05，裁决 4）**：通过 `windows = "0.62"` 增加 `Win32_System_Com` 特性（`Cargo.lock` 第三方包数量 **0 新增**），使用 `IShellLinkW` + `IPersistFile` 在独立 COM 初始化/释放边界内原生读写快捷方式；目标固定为当前 `Axon.exe` 绝对路径，参数固定为 `--launch-instance <UUID>`。已在自动化测试中验证中文与空格路径、搬家后目标失效检测与一键重建、主程序开/关两态、重复双击按 ID 跨进程互斥锁及非法/过期 UUID 明确报错。
- **macOS 入口（P1-06 / P2-03）**：已在 `src-tauri/src/multi_instance/shortcut.rs` 与 `adapters.rs` 实现应用内启动与 `.command` / `.app` 外部启动入口生成与单测夹具，并同步升级 `scripts/package_release_mac.sh` 及 `.github/workflows/{build-mac,release}.yml` 至 v2.6.0 Full；已于 GitHub Actions `macos-15`（Run `52905092301`，commit `fcf6643`）完成 **Apple Silicon + Intel 通用版编译、全套 macOS Rust 测试、隐私扫描、ad-hoc 深度签名校验与 `.dmg`/`.zip` 打包（`axon-mac-dist`，`28,565,418 B`）**；物理 Mac 桌面 GUI 交互与双号 Keychain 隔离仍诚实保留为**真机未测**。
