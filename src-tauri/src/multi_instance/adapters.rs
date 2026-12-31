//! 16 款 AI 客户端多开适配器（Tier 1–4），采用紧凑数据驱动表减少二进制膨胀。

use super::types::{
    AdapterCatalogItem, AdapterTier, CompatibilityMatrixEntry, HealthIssue, InstallMode,
    InstanceRecord, InstanceRuleTarget, IsolationLayout, IssueSeverity, LandingCheck,
    SupportStatus,
};
use crate::infra::exec::find_in_path;
use crate::AppError;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 绝对禁止由用户自定义环境变量覆写的系统与代码注入敏感键（大小写不敏感匹配）。
pub const FORBIDDEN_ENV_KEYS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PSMODULEPATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "NODE_OPTIONS",
    "ELECTRON_RUN_AS_NODE",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "RUBYOPT",
    "PERL5OPT",
    "JAVA_TOOL_OPTIONS",
    "IFS",
    "ENV",
    "BASH_ENV",
    "PROMPT_COMMAND",
    "ZCODE_CREDENTIAL_SECRET",
    "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
];

/// Tier 4 受限自定义模板禁止指向的 Shell、脚本宿主或提权程序名（小写）。
const FORBIDDEN_CUSTOM_BINARIES: &[&str] = &[
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "wscript",
    "wscript.exe",
    "cscript",
    "cscript.exe",
    "mshta",
    "mshta.exe",
    "runas",
    "runas.exe",
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "osascript",
    "sudo",
    "su",
    "doas",
    "pkexec",
];

/// 参数中禁止出现的提权或 Shell 拼接片段。
const FORBIDDEN_ARG_TOKENS: &[&str] = &[
    "&&",
    "||",
    ";",
    "|",
    "`",
    "$(",
    "--as-admin",
    "--elevate",
    "-encodedcommand",
    "-enc",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdapterKind {
    VscodeStandard,
    VscodeFork,
    AgyLab,
    Zcode,
    ElectronEnv,
    CliClaude,
    CliCodex,
    CliGemini,
    CliOpencode,
    CustomTemplate,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AdapterSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub tier: AdapterTier,
    pub kind: AdapterKind,
    pub cli_names: &'static [&'static str],
    pub win_rel_paths: &'static [&'static str],
    #[allow(dead_code)]
    pub mac_apps: &'static [&'static str],
    pub config_rel: &'static str,
    pub extensions_rel: Option<&'static str>,
    pub session_rel: Option<&'static str>,
    pub cache_rel: Option<&'static str>,
    pub auth_rel: Option<&'static str>,
    pub rules_rel: Option<&'static str>,
    pub allowed_arg_prefixes: &'static [&'static str],
    pub allowed_env_keys: &'static [&'static str],
    pub supports_workspace_arg: bool,
    pub win_concurrent: SupportStatus,
    pub win_config: SupportStatus,
    pub win_account: SupportStatus,
    pub mac_concurrent: SupportStatus,
    pub mac_config: SupportStatus,
    pub mac_account: SupportStatus,
    pub limitation_note: &'static str,
    pub risk_note: &'static str,
}

const VSCODE_ARGS: &[&str] = &[
    "--new-window",
    "--disable-gpu",
    "--disable-extensions",
    "--locale=",
    "--profile=",
    "--log=",
];
const ELECTRON_ARGS: &[&str] = &["--disable-gpu", "--lang=", "--proxy-server="];
const CLI_ARGS: &[&str] = &["--model", "--model=", "--profile", "--profile=", "--verbose"];
const AGY_ARGS: &[&str] = &[
    "--new-window",
    "--disable-gpu",
    "--locale=",
    "--remote-debugging-port=",
];

const ADAPTER_SPECS: &[AdapterSpec] = &[
    // --- Tier 1: VS Code / Electron 参数级 (8 款) ---
    AdapterSpec {
        id: "vscode",
        display_name: "Visual Studio Code",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeStandard,
        cli_names: &["code.cmd", "code.exe", "code"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe",
            r"PROGRAMFILES\Microsoft VS Code\Code.exe",
        ],
        mac_apps: &["Visual Studio Code.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/prompts/copilot-instructions.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "VSCODE_CLI_USE_FILE_KEYCHAIN"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Limited,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "若安装目录同级存在 data/ 便携目录，VS Code 会静默忽略 --user-data-dir 参数导致串号；任务栏 AppUserModelId 与 vscode:// 协议回调仍归默认实例，自动更新会锁安装目录。",
        risk_note: "Windows DPAPI 凭据随 user-data 隔离，但 macOS 钥匙串服务名共享可能引起账号互踢；部分语言服务固定本地端口时可能争抢。",
    },
    AdapterSpec {
        id: "cursor",
        display_name: "Cursor",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["cursor.cmd", "cursor.exe", "cursor"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\cursor\Cursor.exe",
            r"LOCALAPPDATA\Programs\Cursor\Cursor.exe",
            r"PROGRAMFILES\Cursor\Cursor.exe",
        ],
        mac_apps: &["Cursor.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some(".cursor/rules/axon-rules.mdc"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "cursor:// 协议登录回调默认拉起主安装注册实例；多开并发时避免同时触发自动更新，任务栏图标可能按同一 AppUserModelId 合并。",
        risk_note: "macOS Keychain 可能共享凭据项；部分 AI 补全/索引守护进程共用机器级临时端口或状态缓存。",
    },
    AdapterSpec {
        id: "windsurf",
        display_name: "Windsurf",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["windsurf.cmd", "windsurf.exe", "windsurf"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Windsurf\Windsurf.exe",
            r"PROGRAMFILES\Windsurf\Windsurf.exe",
        ],
        mac_apps: &["Windsurf.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/global_rules.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "Cascade 语言服务与协议回调在部分版本下共享系统级回调端点；多实例并行更新会导致安装目录锁冲突。",
        risk_note: "macOS 钥匙串存在共享风险；请先用测试账号验证退出单实例是否影响主号。",
    },
    AdapterSpec {
        id: "trae",
        display_name: "Trae",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["trae.cmd", "trae.exe", "trae"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Trae\Trae.exe",
            r"LOCALAPPDATA\Programs\Trae CN\Trae CN.exe",
            r"PROGRAMFILES\Trae\Trae.exe",
        ],
        mac_apps: &["Trae.app", "Trae CN.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/rules/AGENTS.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "trae:// 协议回调与任务栏分组归属系统注册的主安装实例；自动更新期间请先关闭全部隔离实例。",
        risk_note: "如客户端使用系统级钥匙串/共享本地代理端口，可能产生账号串流或端口争抢。",
    },
    AdapterSpec {
        id: "kiro",
        display_name: "Kiro",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["kiro.cmd", "kiro.exe", "kiro"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Kiro\Kiro.exe",
            r"PROGRAMFILES\Kiro\Kiro.exe",
        ],
        mac_apps: &["Kiro.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/steering/AGENTS.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "OAuth 浏览器协议回调默认唤醒主注册实例；自动更新与语言服务共享主安装目录。",
        risk_note: "若 Kiro 登录态写入系统级 SSO 缓存或 macOS Keychain，可能需额外手工核验账号隔离。",
    },
    AdapterSpec {
        id: "qoder",
        display_name: "Qoder",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["qoder.cmd", "qoder.exe", "qoder"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Qoder\Qoder.exe",
            r"PROGRAMFILES\Qoder\Qoder.exe",
        ],
        mac_apps: &["Qoder.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/rules/AGENTS.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "协议回调与任务栏分组共享系统注册信息；请避免多实例同时执行内建自动更新。",
        risk_note: "语言服务或登录凭据如写入系统凭据库，多开账号隔离可能受限。",
    },
    AdapterSpec {
        id: "antigravity",
        display_name: "Antigravity",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::VscodeFork,
        cli_names: &["antigravity.cmd", "antigravity.exe", "antigravity"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Antigravity\Antigravity.exe",
            r"PROGRAMFILES\Antigravity\Antigravity.exe",
        ],
        mac_apps: &["Antigravity.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/User/workspaceStorage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/AGENTS.md"),
        allowed_arg_prefixes: VSCODE_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "语言服务与本地回调端口在部分版本使用固定绑定；协议回调与更新器指向主安装目录。",
        risk_note: "macOS Keychain 共用同一服务名时可能引发账号互踢；Windows DPAPI 随 user-data 分离。",
    },
    AdapterSpec {
        id: "agy-lab",
        display_name: "AGY Lab",
        tier: AdapterTier::Tier1VscodeElectron,
        kind: AdapterKind::AgyLab,
        cli_names: &["agylab.exe", "agy-lab"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\AGY Lab\AGY Lab.exe",
            r"PROGRAMFILES\AGY Lab\AGY Lab.exe",
        ],
        mac_apps: &["AGY Lab.app"],
        config_rel: "user-data",
        extensions_rel: Some("extensions"),
        session_rel: Some("user-data/Session Storage"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/User/globalStorage"),
        rules_rel: Some("user-data/User/AGENTS.md"),
        allowed_arg_prefixes: AGY_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "AGY_LAB_DATA_DIR"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "自动为每实例分配独立调试端口（--remote-debugging-port）与独立 AGY_LAB_DATA_DIR，防止 DevToolsActivePort 冲突；任务栏分组与更新器仍共用主安装包。",
        risk_note: "若手工覆写相同调试端口或共用同一工作区扩展目录，可能造成 DevTools 与语言服务争抢。",
    },
    // --- Tier 2: 专用环境变量级 (3 款) ---
    AdapterSpec {
        id: "zcode",
        display_name: "ZCode",
        tier: AdapterTier::Tier2DedicatedEnv,
        kind: AdapterKind::Zcode,
        cli_names: &["ZCode.exe", "zcode"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\ZCode\ZCode.exe",
            r"LOCALAPPDATA\ZCode\ZCode.exe",
            r"PROGRAMFILES\ZCode\ZCode.exe",
        ],
        mac_apps: &["ZCode.app"],
        config_rel: "user-data",
        extensions_rel: None,
        session_rel: Some("session-data"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("data-base/.zcode/v2"),
        rules_rel: Some("data-base/.zcode/AGENTS.md"),
        allowed_arg_prefixes: ELECTRON_ARGS,
        allowed_env_keys: &[
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "ZCODE_DESKTOP_USER_DATA_DIR",
            "ZCODE_DESKTOP_SESSION_DATA_DIR",
            "ZCODE_DATA_BASE_DIR",
            "ZCODE_DESKTOP_HOME_DIR",
            "ZCODE_DESKTOP_APPLICATION_NAME",
            "HOME",
        ],
        supports_workspace_arg: false,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Limited,
        limitation_note: "依赖 6 个专用环境变量完全隔离；若主号 setting.json 的 dataBaseDir 重定向到其他目录，会触发跨号串号并被自动拦截。",
        risk_note: "切勿在隔离实例设置页中手动改写数据目录指向主号；自动更新可能锁定主程序安装包。",
    },
    AdapterSpec {
        id: "cherry-studio",
        display_name: "Cherry Studio",
        tier: AdapterTier::Tier2DedicatedEnv,
        kind: AdapterKind::ElectronEnv,
        cli_names: &["Cherry Studio.exe", "cherry-studio"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Cherry Studio\Cherry Studio.exe",
            r"PROGRAMFILES\Cherry Studio\Cherry Studio.exe",
        ],
        mac_apps: &["Cherry Studio.app"],
        config_rel: "user-data",
        extensions_rel: None,
        session_rel: Some("appdata"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/Local Storage"),
        rules_rel: None,
        allowed_arg_prefixes: ELECTRON_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: false,
        win_concurrent: SupportStatus::Limited,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Limited,
        mac_account: SupportStatus::Limited,
        limitation_note: "使用 --user-data-dir 与进程级 APPDATA/XDG 目录隔离；若某版本内置固定名称单实例锁或固定本地服务端口，第二次启动可能聚焦旧窗口。",
        risk_note: "系统托盘与任务栏分组可能合并；请勿在多开时同时触发客户端自动更新。",
    },
    AdapterSpec {
        id: "chatbox",
        display_name: "Chatbox",
        tier: AdapterTier::Tier2DedicatedEnv,
        kind: AdapterKind::ElectronEnv,
        cli_names: &["Chatbox.exe", "chatbox"],
        win_rel_paths: &[
            r"LOCALAPPDATA\Programs\Chatbox\Chatbox.exe",
            r"PROGRAMFILES\Chatbox\Chatbox.exe",
        ],
        mac_apps: &["Chatbox.app", "chatbox.app"],
        config_rel: "user-data",
        extensions_rel: None,
        session_rel: Some("appdata"),
        cache_rel: Some("user-data/Cache"),
        auth_rel: Some("user-data/Local Storage"),
        rules_rel: None,
        allowed_arg_prefixes: ELECTRON_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: false,
        win_concurrent: SupportStatus::Limited,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Limited,
        mac_config: SupportStatus::Limited,
        mac_account: SupportStatus::Limited,
        limitation_note: "通过 --user-data-dir 与进程级 APPDATA/XDG 隔离数据；若版本带全局命名单实例锁，Axon 不会强行破锁或修改程序包。",
        risk_note: "系统凭据库或协议回调可能与主安装实例共享。",
    },
    // --- Tier 3: CLI 终端级 (4 款) ---
    AdapterSpec {
        id: "claude-code",
        display_name: "Claude Code",
        tier: AdapterTier::Tier3CliTerminal,
        kind: AdapterKind::CliClaude,
        cli_names: &["claude.cmd", "claude.exe", "claude"],
        win_rel_paths: &[
            r"APPDATA\npm\claude.cmd",
            r"LOCALAPPDATA\Programs\claude\claude.exe",
        ],
        mac_apps: &[],
        config_rel: ".claude",
        extensions_rel: None,
        session_rel: Some(".claude/projects"),
        cache_rel: Some(".claude/cache"),
        auth_rel: Some(".claude"),
        rules_rel: Some(".claude/CLAUDE.md"),
        allowed_arg_prefixes: CLI_ARGS,
        allowed_env_keys: &[
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_BASE_URL",
        ],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Pass,
        mac_concurrent: SupportStatus::Pass,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Pass,
        limitation_note: "通过 CLAUDE_CONFIG_DIR 注入独立配置根并拉起独立终端；请确认工作目录有效，避免复用到外部已设 CLAUDE_CONFIG_DIR 的终端标签页。",
        risk_note: "仅隔离进程环境与配置目录，不复制主号凭据文件；若 macOS 登录使用共享 Keychain 项需先核验。",
    },
    AdapterSpec {
        id: "codex-cli",
        display_name: "Codex CLI",
        tier: AdapterTier::Tier3CliTerminal,
        kind: AdapterKind::CliCodex,
        cli_names: &["codex.cmd", "codex.exe", "codex"],
        win_rel_paths: &[r"APPDATA\npm\codex.cmd"],
        mac_apps: &[],
        config_rel: ".codex",
        extensions_rel: None,
        session_rel: Some(".codex/sessions"),
        cache_rel: Some(".codex/cache"),
        auth_rel: Some(".codex"),
        rules_rel: Some(".codex/AGENTS.md"),
        allowed_arg_prefixes: CLI_ARGS,
        allowed_env_keys: &[
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "CODEX_HOME",
            "OPENAI_BASE_URL",
        ],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Pass,
        mac_concurrent: SupportStatus::Pass,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Pass,
        limitation_note: "通过 CODEX_HOME 隔离配置、会话与专属 AGENTS.md，拉起独立终端进入指定工作区。",
        risk_note: "不复制主号 auth.json；若使用 OAuth 本地回调端口，请错峰完成多号首次登录。",
    },
    AdapterSpec {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        tier: AdapterTier::Tier3CliTerminal,
        kind: AdapterKind::CliGemini,
        cli_names: &["gemini.cmd", "gemini.exe", "gemini"],
        win_rel_paths: &[r"APPDATA\npm\gemini.cmd"],
        mac_apps: &[],
        config_rel: "home/.gemini",
        extensions_rel: None,
        session_rel: Some("home/.gemini/tmp"),
        cache_rel: Some("home/.gemini/cache"),
        auth_rel: Some("home/.gemini"),
        rules_rel: Some("home/.gemini/GEMINI.md"),
        allowed_arg_prefixes: CLI_ARGS,
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "HOME", "USERPROFILE"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Pass,
        mac_concurrent: SupportStatus::Pass,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Pass,
        limitation_note: "通过独立 HOME/USERPROFILE 隔离 .gemini 配置与专属 GEMINI.md；独立终端拉起防止环境污染当前 Shell。",
        risk_note: "OAuth 登录回调端口如并发触发可能冲突，请逐个实例完成登录；不复制主号凭据。",
    },
    AdapterSpec {
        id: "opencode",
        display_name: "OpenCode",
        tier: AdapterTier::Tier3CliTerminal,
        kind: AdapterKind::CliOpencode,
        cli_names: &["opencode.exe", "opencode.cmd", "opencode"],
        win_rel_paths: &[
            r"APPDATA\npm\opencode.cmd",
            r"LOCALAPPDATA\Programs\opencode\opencode.exe",
            r"LOCALAPPDATA\Programs\opencode-desktop\OpenCode.exe",
        ],
        mac_apps: &["OpenCode.app"],
        config_rel: "config/opencode",
        extensions_rel: None,
        session_rel: Some("data/opencode"),
        cache_rel: Some("cache/opencode"),
        auth_rel: Some("data/opencode"),
        rules_rel: Some("config/opencode/AGENTS.md"),
        allowed_arg_prefixes: &[
            "--profile",
            "--profile=",
            "--model",
            "--model=",
            "--no-update-check",
            "--disable-gpu",
            "--locale",
            "--locale=",
            "--new-window",
        ],
        allowed_env_keys: &[
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
        ],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Pass,
        win_config: SupportStatus::Pass,
        win_account: SupportStatus::Pass,
        mac_concurrent: SupportStatus::Pass,
        mac_config: SupportStatus::Pass,
        mac_account: SupportStatus::Pass,
        limitation_note: "CLI 形态通过 XDG_CONFIG_HOME/XDG_DATA_HOME/XDG_CACHE_HOME 独立终端拉起；桌面端（含 resources/app.asar 或 OpenCode.app）同时附加 --user-data-dir 与独立 APPDATA 隔离。",
        risk_note: "不复制主号配置与令牌；如启动本地服务端口请避免与已有实例重复。",
    },
    // --- Tier 4: 受限自定义模板 (1 款) ---
    AdapterSpec {
        id: "custom-app",
        display_name: "自定义应用模板（受限）",
        tier: AdapterTier::Tier4CustomTemplate,
        kind: AdapterKind::CustomTemplate,
        cli_names: &[],
        win_rel_paths: &[],
        mac_apps: &[],
        config_rel: "data",
        extensions_rel: None,
        session_rel: Some("session"),
        cache_rel: Some("cache"),
        auth_rel: None,
        rules_rel: None,
        allowed_arg_prefixes: &[
            "--profile",
            "--profile=",
            "--user-data-dir",
            "--user-data-dir=",
            "--data-dir",
            "--data-dir=",
            "--config",
            "--config=",
            "--locale",
            "--locale=",
            "--disable-gpu",
            "--new-window",
        ],
        allowed_env_keys: &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        supports_workspace_arg: true,
        win_concurrent: SupportStatus::Untested,
        win_config: SupportStatus::Limited,
        win_account: SupportStatus::Untested,
        mac_concurrent: SupportStatus::Untested,
        mac_config: SupportStatus::Limited,
        mac_account: SupportStatus::Untested,
        limitation_note: "仅支持用户手选的 .exe / .app；严格参数数组传递，禁止任意 Shell 字符串、危险环境变量、提权或强破目标单实例锁。",
        risk_note: "若目标软件存在内核级命名互斥锁、固定端口或全局系统凭据库，多开可能被原程序拦截回单窗。",
    },
];

pub(crate) fn find_spec(adapter_id: &str) -> Option<&'static AdapterSpec> {
    let clean = adapter_id.trim();
    ADAPTER_SPECS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(clean))
}

pub fn adapter_count() -> usize {
    ADAPTER_SPECS.len()
}

/// 生成单个适配器的完整目录视图（含本机程序探测与安装模式识别）。
pub fn build_catalog() -> Vec<AdapterCatalogItem> {
    ADAPTER_SPECS.iter().map(spec_to_catalog_item).collect()
}

fn spec_to_catalog_item(spec: &'static AdapterSpec) -> AdapterCatalogItem {
    let detected = detect_binary(spec);
    let install_mode = detect_install_mode(spec, detected.as_deref());
    let portable_trap = detected
        .as_deref()
        .is_some_and(|p| has_vscode_portable_trap(spec.id, p));

    AdapterCatalogItem {
        adapter_id: spec.id.to_string(),
        display_name: spec.display_name.to_string(),
        tier: spec.tier,
        install_mode,
        detected_binary_path: detected.map(|p| p.to_string_lossy().into_owned()),
        detected_portable_trap: portable_trap,
        rules_capable: spec.rules_rel.is_some(),
        supports_workspace_arg: spec.supports_workspace_arg,
        isolation_layout: IsolationLayout {
            config_rel: spec.config_rel.to_string(),
            extensions_rel: spec.extensions_rel.map(str::to_string),
            session_rel: spec.session_rel.map(str::to_string),
            cache_rel: spec.cache_rel.map(str::to_string),
            auth_rel: spec.auth_rel.map(str::to_string),
            rules_rel: spec.rules_rel.map(str::to_string),
        },
        allowed_arg_prefixes: spec
            .allowed_arg_prefixes
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        allowed_env_keys: spec
            .allowed_env_keys
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        known_limitations: vec![spec.limitation_note.to_string()],
        risk_notes: vec![spec.risk_note.to_string()],
        win_compat: CompatibilityMatrixEntry {
            concurrent_launch: spec.win_concurrent,
            config_isolation: spec.win_config,
            account_isolation: spec.win_account,
            notes: spec.limitation_note.to_string(),
        },
        mac_compat: CompatibilityMatrixEntry {
            concurrent_launch: spec.mac_concurrent,
            config_isolation: spec.mac_config,
            account_isolation: spec.mac_account,
            notes: spec.risk_note.to_string(),
        },
    }
}

/// 纯文件系统探测本机客户端程序位置（绝不硬编码私人路径，绝不执行外部进程）。
pub(crate) fn detect_binary(spec: &AdapterSpec) -> Option<PathBuf> {
    if spec.kind == AdapterKind::CustomTemplate {
        return None;
    }

    #[cfg(windows)]
    {
        for rel in spec.win_rel_paths {
            if let Some(candidate) = expand_win_rel_path(rel) {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for app in spec.mac_apps {
            let sys_app = PathBuf::from("/Applications").join(app);
            if sys_app.is_dir() {
                return Some(sys_app);
            }
            if let Some(home) = dirs::home_dir() {
                let user_app = home.join("Applications").join(app);
                if user_app.is_dir() {
                    return Some(user_app);
                }
            }
        }
    }

    if !spec.cli_names.is_empty() {
        if let Some(found) = find_in_path(spec.cli_names) {
            return Some(found);
        }
    }

    #[cfg(target_os = "macos")]
    {
        for base in ["/opt/homebrew/bin", "/usr/local/bin"] {
            for name in spec.cli_names {
                let p = Path::new(base).join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    None
}

#[cfg(windows)]
fn expand_win_rel_path(template: &str) -> Option<PathBuf> {
    let (prefix, rest) = template.split_once('\\')?;
    let base = match prefix {
        "LOCALAPPDATA" => std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        "APPDATA" => std::env::var_os("APPDATA").map(PathBuf::from),
        "PROGRAMFILES" => std::env::var_os("ProgramFiles").map(PathBuf::from),
        _ => None,
    }?;
    Some(base.join(rest))
}

/// 判断给定程序路径的安装形态（Standard / Portable / Cli / AppBundle / Missing）。
pub(crate) fn detect_install_mode(spec: &AdapterSpec, binary: Option<&Path>) -> InstallMode {
    let Some(path) = binary else {
        return InstallMode::Missing;
    };
    if !path.exists() {
        return InstallMode::Missing;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && path.is_dir()
    {
        return InstallMode::AppBundle;
    }
    if spec.kind == AdapterKind::CliOpencode && is_opencode_desktop_binary(path) {
        return InstallMode::Standard;
    }
    if spec.tier == AdapterTier::Tier3CliTerminal {
        return InstallMode::Cli;
    }
    if has_vscode_portable_trap(spec.id, path) {
        return InstallMode::Portable;
    }
    if let Some(parent) = path.parent() {
        if parent.join("portable.flag").exists() {
            return InstallMode::Portable;
        }
    }
    InstallMode::Standard
}

/// 检测 VS Code（及兼容分支）同级 `data/` 便携模式目录陷阱：
/// 当 `Code.exe` 同级存在 `data/`（或 macOS `.app` 同级存在 `code-portable-data/`）时，
/// VS Code 会强制忽略 `--user-data-dir` 与 `--extensions-dir`，导致多开串号！
pub fn has_vscode_portable_trap(adapter_id: &str, binary_path: &Path) -> bool {
    if !adapter_id.eq_ignore_ascii_case("vscode") {
        return false;
    }
    let Some(parent) = binary_path.parent() else {
        return false;
    };
    if parent.join("data").is_dir() || parent.join("code-portable-data").is_dir() {
        return true;
    }
    // 兼容 `bin/code.cmd` 位于安装目录子目录 `bin/` 下的情况
    if parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
    {
        if let Some(grandparent) = parent.parent() {
            if grandparent.join("data").is_dir() {
                return true;
            }
        }
    }
    false
}

/// 校验环境变量名是否安全合法，严格拒绝系统核心变量与代码注入变量。
pub(crate) fn validate_custom_env(
    spec: &AdapterSpec,
    custom_env: &BTreeMap<String, String>,
) -> Result<(), AppError> {
    for (raw_key, val) in custom_env {
        let key = raw_key.trim();
        if key.is_empty() || key.len() > 64 {
            return Err(AppError::Security(format!(
                "非法环境变量名（长度必须在 1..=64）: {:?}",
                raw_key
            )));
        }
        let mut chars = key.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !first_ok || !rest_ok {
            return Err(AppError::Security(format!(
                "非法环境变量名（仅允许 ASCII 字母/数字/下划线）: {}",
                key
            )));
        }
        if key.to_ascii_uppercase().starts_with("AXON_") {
            return Err(AppError::Security(format!(
                "禁止覆写智枢内部环境变量: {}",
                key
            )));
        }
        if FORBIDDEN_ENV_KEYS
            .iter()
            .any(|blocked| blocked.eq_ignore_ascii_case(key))
        {
            return Err(AppError::Security(format!(
                "禁止覆写受保护的系统或注入敏感环境变量: {}",
                key
            )));
        }
        if val.contains('\0') || val.contains('\r') || val.contains('\n') {
            return Err(AppError::Security(format!(
                "环境变量 {} 的值包含非法控制字符",
                key
            )));
        }
        // Tier 1-3 额外要求落在适配器允许列表内；Tier 4 要求通过黑名单 + 键格式校验
        if spec.kind != AdapterKind::CustomTemplate
            && !spec
                .allowed_env_keys
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(key))
        {
            return Err(AppError::Security(format!(
                "适配器 {} 不允许自定义环境变量: {}",
                spec.id, key
            )));
        }
    }
    Ok(())
}

/// 校验用户提供的额外参数数组：
/// - 严禁空参、控制字符、Shell 拼接元字符与提权标志；
/// - Tier 1–3 必须命中适配器允许列表；
/// - Tier 4 禁止非受控 Shell 串（例如 `-c` / `/c` 后跟命令或管道拼接）。
pub(crate) fn validate_custom_args(spec: &AdapterSpec, custom_args: &[String]) -> Result<(), AppError> {
    if custom_args.len() > 32 {
        return Err(AppError::Security("自定义启动参数数量不能超过 32 项".into()));
    }
    let mut expect_flag_value = false;
    for arg in custom_args {
        let trimmed = arg.trim();
        if trimmed.is_empty() || trimmed.len() > 512 {
            return Err(AppError::Security("启动参数不能为空且长度不得超过 512".into()));
        }
        if trimmed.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
            return Err(AppError::Security("启动参数包含非法控制字符".into()));
        }
        let lower = trimmed.to_ascii_lowercase();
        for forbidden in FORBIDDEN_ARG_TOKENS {
            if lower.contains(forbidden) {
                return Err(AppError::Security(format!(
                    "启动参数包含被禁止的 Shell 拼接或提权片段 ({})",
                    forbidden
                )));
            }
        }
        if lower == "runas" || lower == "sudo" || lower == "/c" || lower == "-c" || lower == "-command" {
            return Err(AppError::Security(format!(
                "禁止向适配器传入 Shell 执行或提权参数: {}",
                trimmed
            )));
        }

        if spec.kind == AdapterKind::CustomTemplate {
            if expect_flag_value && !trimmed.starts_with('-') {
                expect_flag_value = false;
                continue;
            }
            let allowed = spec
                .allowed_arg_prefixes
                .iter()
                .any(|prefix| trimmed == *prefix || (prefix.ends_with('=') && trimmed.starts_with(prefix)));
            if !allowed {
                return Err(AppError::Security(format!(
                    "自定义模板不允许该启动参数（仅放行安全隔离/界面白名单参数）: {}",
                    trimmed
                )));
            }
            expect_flag_value = !trimmed.contains('=')
                && matches!(
                    trimmed,
                    "--profile" | "--user-data-dir" | "--data-dir" | "--config" | "--locale"
                );
        } else {
            if expect_flag_value && !trimmed.starts_with('-') {
                expect_flag_value = false;
                continue;
            }
            let allowed = spec
                .allowed_arg_prefixes
                .iter()
                .any(|prefix| trimmed == *prefix || (prefix.ends_with('=') && trimmed.starts_with(prefix)));
            if !allowed {
                return Err(AppError::Security(format!(
                    "适配器 {} 不允许启动参数: {}",
                    spec.id, trimmed
                )));
            }
            expect_flag_value = !trimmed.contains('=')
                && matches!(trimmed, "--model" | "--profile");
        }
    }
    Ok(())
}

/// 识别 Windows `WindowsApps` / MSIX 封装路径（只读路径判定，绝不触碰或拆解容器）。
pub fn is_windows_apps_msix_path(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("WindowsApps")
    })
}

/// 识别 OpenCode 桌面端（Electron `resources/app.asar`、`.app` 包或 `opencode-desktop` 路径）与纯 CLI 形态。
pub fn is_opencode_desktop_binary(binary_path: &Path) -> bool {
    if binary_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        return true;
    }
    if let Some(parent) = binary_path.parent() {
        if parent.join("resources").join("app.asar").exists() {
            return true;
        }
        if parent
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().contains("desktop"))
        {
            return true;
        }
    }
    binary_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("opencode-desktop"))
}

/// 校验所有适配器所选目标程序路径（全档位统一拒绝 `.lnk`/`.url` 快捷方式、Claude MSIX 封装与 Tier 4 Shell/脚本宿主）。
pub(crate) fn validate_binary_for_adapter(spec: &AdapterSpec, binary_path: &Path) -> Result<(), AppError> {
    if binary_path.as_os_str().is_empty() {
        return Err(AppError::Config("目标程序路径不能为空".into()));
    }
    let raw = binary_path.to_string_lossy();
    if raw.contains('\0') || raw.contains('\r') || raw.contains('\n') {
        return Err(AppError::Security("目标程序路径包含非法控制字符".into()));
    }
    if !binary_path.is_absolute() {
        return Err(AppError::Security("目标程序路径必须为绝对路径".into()));
    }
    let ext = binary_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "lnk" | "url") {
        return Err(AppError::Security(format!(
            "禁止绑定快捷方式文件（.{}），请直接选择真实客户端可执行程序（避免绑定第三方皮肤启动脚本）",
            ext
        )));
    }
    let file_name = binary_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if spec.kind == AdapterKind::CliClaude
        && (is_windows_apps_msix_path(binary_path)
            || file_name.contains("claudest")
            || raw.to_ascii_lowercase().contains("claudest"))
    {
        return Err(AppError::Security(
            "检测到 MSIX / ClaudeST 封装路径：Claude Code 多开必须绑定独立 CLI（如 claude.exe / claude.cmd），禁止误绑 MSIX 封装".into(),
        ));
    }
    if spec.kind == AdapterKind::CustomTemplate {
        if FORBIDDEN_CUSTOM_BINARIES.contains(&file_name.as_str()) {
            return Err(AppError::Security(format!(
                "自定义模板禁止直接绑定系统 Shell、脚本宿主或提权程序: {}",
                file_name
            )));
        }
        #[cfg(windows)]
        {
            if ext != "exe" {
                return Err(AppError::Security(
                    "Windows 自定义模板仅允许选择 .exe 可执行文件（禁止脚本与批处理）".into(),
                ));
            }
        }
        #[cfg(target_os = "macos")]
        {
            let is_app = ext == "app" && binary_path.is_dir();
            if !is_app && !binary_path.is_file() {
                return Err(AppError::Security(
                    "macOS 自定义模板仅允许选择 .app 应用包或可执行二进制文件".into(),
                ));
            }
        }
    }
    Ok(())
}

/// 为实例规划需要创建的隔离目录清单（绝不复制任何主号凭据、令牌或数据库）。
pub(crate) fn planned_isolation_dirs(spec: &AdapterSpec, root_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    dirs.push(root_dir.join(spec.config_rel));
    if let Some(ext) = spec.extensions_rel {
        dirs.push(root_dir.join(ext));
    }
    if let Some(sess) = spec.session_rel {
        dirs.push(root_dir.join(sess));
    }
    if let Some(cache) = spec.cache_rel {
        dirs.push(root_dir.join(cache));
    }
    if spec.kind == AdapterKind::Zcode {
        dirs.push(root_dir.join("data-base"));
        dirs.push(root_dir.join("home"));
    }
    if spec.kind == AdapterKind::CliGemini {
        dirs.push(root_dir.join("home"));
    }
    if spec.kind == AdapterKind::ElectronEnv {
        dirs.push(root_dir.join("appdata"));
        dirs.push(root_dir.join("config"));
        dirs.push(root_dir.join("data"));
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

/// 计算 AGY Lab 专属独立调试端口，避免多实例争抢同一 `DevToolsActivePort`。
pub fn agy_lab_debug_port(display_index: u32) -> u16 {
    19222u16.saturating_add((display_index % 500) as u16)
}

/// 生成 ZCode 完整 6 环境变量映射。
pub fn build_zcode_env_map(root_dir: &Path, display_index: u32) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let user_data = root_dir.join("user-data");
    let session_data = root_dir.join("session-data");
    let data_base = root_dir.join("data-base");
    let home_dir = root_dir.join("home");
    env.insert(
        "ZCODE_DESKTOP_USER_DATA_DIR".into(),
        user_data.to_string_lossy().into_owned(),
    );
    env.insert(
        "ZCODE_DESKTOP_SESSION_DATA_DIR".into(),
        session_data.to_string_lossy().into_owned(),
    );
    env.insert(
        "ZCODE_DATA_BASE_DIR".into(),
        data_base.to_string_lossy().into_owned(),
    );
    env.insert(
        "ZCODE_DESKTOP_HOME_DIR".into(),
        home_dir.to_string_lossy().into_owned(),
    );
    env.insert(
        "ZCODE_DESKTOP_APPLICATION_NAME".into(),
        format!("ZCode-Instance-{}", display_index),
    );
    env.insert("HOME".into(), home_dir.to_string_lossy().into_owned());
    env
}

/// 组装单个实例的实际启动参数与环境变量（纯函数，便于预检与启动复用）。
#[derive(Debug, Clone)]
pub(crate) struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub envs: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub is_terminal_cli: bool,
}

pub(crate) fn build_launch_plan(
    spec: &AdapterSpec,
    record: &InstanceRecord,
    workspace_dir: Option<&Path>,
) -> Result<LaunchPlan, AppError> {
    validate_custom_args(spec, &record.custom_args)?;
    validate_custom_env(spec, &record.custom_env)?;

    let root = Path::new(&record.root_dir);
    let mut args: Vec<String> = Vec::new();
    let mut envs: BTreeMap<String, String> = BTreeMap::new();
    let mut is_terminal_cli = false;

    match spec.kind {
        AdapterKind::VscodeStandard | AdapterKind::VscodeFork => {
            args.push("--user-data-dir".into());
            args.push(root.join(spec.config_rel).to_string_lossy().into_owned());
            if let Some(ext) = spec.extensions_rel {
                args.push("--extensions-dir".into());
                args.push(root.join(ext).to_string_lossy().into_owned());
            }
            args.push("--new-window".into());
        }
        AdapterKind::AgyLab => {
            let user_data = root.join(spec.config_rel);
            args.push("--user-data-dir".into());
            args.push(user_data.to_string_lossy().into_owned());
            if let Some(ext) = spec.extensions_rel {
                args.push("--extensions-dir".into());
                args.push(root.join(ext).to_string_lossy().into_owned());
            }
            let has_custom_port = record
                .custom_args
                .iter()
                .any(|a| a.starts_with("--remote-debugging-port="));
            if !has_custom_port {
                args.push(format!(
                    "--remote-debugging-port={}",
                    agy_lab_debug_port(record.display_index)
                ));
            }
            envs.insert(
                "AGY_LAB_DATA_DIR".into(),
                user_data.to_string_lossy().into_owned(),
            );
        }
        AdapterKind::Zcode => {
            envs.extend(build_zcode_env_map(root, record.display_index));
        }
        AdapterKind::ElectronEnv => {
            args.push(format!(
                "--user-data-dir={}",
                root.join(spec.config_rel).to_string_lossy()
            ));
            #[cfg(windows)]
            {
                envs.insert(
                    "APPDATA".into(),
                    root.join("appdata").to_string_lossy().into_owned(),
                );
            }
            #[cfg(not(windows))]
            {
                envs.insert(
                    "XDG_CONFIG_HOME".into(),
                    root.join("config").to_string_lossy().into_owned(),
                );
                envs.insert(
                    "XDG_DATA_HOME".into(),
                    root.join("data").to_string_lossy().into_owned(),
                );
            }
        }
        AdapterKind::CliClaude => {
            is_terminal_cli = true;
            envs.insert(
                "CLAUDE_CONFIG_DIR".into(),
                root.join(".claude").to_string_lossy().into_owned(),
            );
        }
        AdapterKind::CliCodex => {
            is_terminal_cli = true;
            envs.insert(
                "CODEX_HOME".into(),
                root.join(".codex").to_string_lossy().into_owned(),
            );
        }
        AdapterKind::CliGemini => {
            is_terminal_cli = true;
            let home_str = root.join("home").to_string_lossy().into_owned();
            envs.insert("HOME".into(), home_str.clone());
            envs.insert("USERPROFILE".into(), home_str);
        }
        AdapterKind::CliOpencode => {
            envs.insert(
                "XDG_CONFIG_HOME".into(),
                root.join("config").to_string_lossy().into_owned(),
            );
            envs.insert(
                "XDG_DATA_HOME".into(),
                root.join("data").to_string_lossy().into_owned(),
            );
            envs.insert(
                "XDG_CACHE_HOME".into(),
                root.join("cache").to_string_lossy().into_owned(),
            );
            if is_opencode_desktop_binary(Path::new(&record.binary_path)) {
                is_terminal_cli = false;
                args.push(format!(
                    "--user-data-dir={}",
                    root.join("user-data").to_string_lossy()
                ));
                #[cfg(windows)]
                {
                    envs.insert(
                        "APPDATA".into(),
                        root.join("appdata").to_string_lossy().into_owned(),
                    );
                }
            } else {
                is_terminal_cli = true;
            }
        }
        AdapterKind::CustomTemplate => {
            envs.insert(
                "XDG_CONFIG_HOME".into(),
                root.join("data").to_string_lossy().into_owned(),
            );
        }
    }

    // 追加通过白名单验证的用户自定义参数与环境变量（不得覆写适配器核心隔离变量）
    for extra in &record.custom_args {
        if !args.contains(extra) {
            args.push(extra.clone());
        }
    }
    for (k, v) in &record.custom_env {
        if !envs.keys().any(|existing| existing.eq_ignore_ascii_case(k)) {
            envs.insert(k.clone(), v.clone());
        }
    }

    let mut cwd = None;
    if let Some(ws) = workspace_dir {
        if !ws.is_dir() {
            return Err(AppError::Config(format!(
                "指定的工作区目录不存在: {}",
                ws.display()
            )));
        }
        cwd = Some(ws.to_path_buf());
        if matches!(
            spec.kind,
            AdapterKind::VscodeStandard | AdapterKind::VscodeFork | AdapterKind::AgyLab
        ) {
            args.push(ws.to_string_lossy().into_owned());
        }
    }

    Ok(LaunchPlan {
        program: PathBuf::from(&record.binary_path),
        args,
        envs,
        cwd,
        is_terminal_cli,
    })
}

/// 核验实例的实际隔离目录落点（只读，不修改磁盘）。
pub(crate) fn verify_actual_landing(spec: &AdapterSpec, record: &InstanceRecord) -> Vec<LandingCheck> {
    let root = Path::new(&record.root_dir);
    let mut checks = Vec::new();
    let mut add = |label: &str, rel: &str| {
        let p = root.join(rel);
        checks.push(LandingCheck {
            label: label.to_string(),
            path: p.to_string_lossy().into_owned(),
            exists: p.exists(),
        });
    };
    add("配置目录", spec.config_rel);
    if let Some(ext) = spec.extensions_rel {
        add("扩展目录", ext);
    }
    if let Some(sess) = spec.session_rel {
        add("会话目录", sess);
    }
    if let Some(cache) = spec.cache_rel {
        add("缓存目录", cache);
    }
    if let Some(auth) = spec.auth_rel {
        add("认证目录", auth);
    }
    if let Some(rules) = spec.rules_rel {
        add("专属规则文件", rules);
    }
    checks
}

/// 按适配器规范解析实例专属规则目标（供规则中心 `agent_rules` 联动读取）。
pub(crate) fn resolve_rules_target_for_record(
    spec: &AdapterSpec,
    record: &InstanceRecord,
) -> Option<InstanceRuleTarget> {
    let rules_rel = spec.rules_rel?;
    let root = PathBuf::from(&record.root_dir);
    let rules_file_path = root.join(rules_rel);
    let rules_root_dir = rules_file_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.clone());
    Some(InstanceRuleTarget {
        instance_id: record.instance_id.clone(),
        adapter_id: record.adapter_id.clone(),
        display_index: record.display_index,
        rules_file_path,
        rules_root_dir,
    })
}

/// 为 CLI/IDE 适配器附加预检提示（VS Code 便携陷阱、CLI 终端复用说明、硬限制提示）。
pub(crate) fn collect_adapter_preflight_issues(
    spec: &AdapterSpec,
    binary_path: &Path,
) -> Vec<HealthIssue> {
    let mut issues = Vec::new();
    if has_vscode_portable_trap(spec.id, binary_path) {
        issues.push(HealthIssue::new(
            "VSCODE_PORTABLE_DATA_TRAP",
            IssueSeverity::Error,
            "检测到 VS Code 安装目录同级存在 data/ 便携目录：VS Code 会静默忽略 --user-data-dir 参数，无法隔离多开",
            Some(binary_path.to_string_lossy().into_owned()),
        ));
    }
    if spec.kind == AdapterKind::CliCodex && is_windows_apps_msix_path(binary_path) {
        issues.push(HealthIssue::new(
            "CODEX_MSIX_RESTRICTED",
            IssueSeverity::Warning,
            "检测到 Codex 位于受 ACL 保护的 WindowsApps/MSIX 封装目录：多开与并发隔离受限，智枢严禁复制二进制或拆解 MSIX 容器，建议优先使用独立 Codex CLI",
            Some(binary_path.to_string_lossy().into_owned()),
        ));
    }
    if spec.tier == AdapterTier::Tier3CliTerminal
        && !(spec.kind == AdapterKind::CliOpencode && is_opencode_desktop_binary(binary_path))
    {
        issues.push(HealthIssue::new(
            "CLI_TERMINAL_ISOLATION_INFO",
            IssueSeverity::Info,
            "CLI 实例将以独立终端进程与干净配置环境变量拉起，避免与当前终端会话变量串用",
            None,
        ));
    }
    if spec.kind == AdapterKind::CustomTemplate {
        issues.push(HealthIssue::new(
            "CUSTOM_TEMPLATE_LIMITATION",
            IssueSeverity::Warning,
            spec.limitation_note,
            Some(spec.risk_note.to_string()),
        ));
    }
    issues
}
