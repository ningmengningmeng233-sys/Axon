//! 15+ 客户端声明式规则目标注册表、严格路径规范化、物理去重与加载优先级分析（P0-04 / P2-01）。

use crate::config::atomic_write_bytes;
use crate::crypto_util::sha256_hex;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const MAX_RULE_FILE_BYTES: usize = 512 * 1024;
pub const DEFAULT_SOFT_BUDGET_BYTES: usize = 32 * 1024;
pub const WINDSURF_SOFT_BUDGET_BYTES: usize = 12 * 1024;
pub const CODEX_PROJECT_DOC_MAX_BYTES: usize = 32 * 1024;

const CUSTOM_TARGETS_FILE: &str = "agent_rules_custom.json";

const RESERVED_WIN_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetScope {
    Global,
    Workspace,
    Instance,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleFormat {
    Markdown,
    PlainText,
    Mdc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadStatus {
    Written,
    ExpectedLoad,
    PossiblyShadowed,
    UnverifiedRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeImportCheck {
    pub raw_ref: String,
    pub resolved_path: Option<String>,
    pub exists: bool,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTargetDto {
    pub target_id: String,
    pub client_id: String,
    pub client_name: String,
    pub label: String,
    pub scope: TargetScope,
    pub format: RuleFormat,
    pub path: String,
    pub physical_key: String,
    pub exists: bool,
    pub byte_len: usize,
    pub soft_budget_bytes: usize,
    pub priority: u8,
    pub load_status: LoadStatus,
    pub load_notes: Vec<String>,
    /// Populated ONLY for genuine instance-isolated files; shared workspace files MUST remain `None`.
    pub instance_id: Option<String>,
    pub display_index: Option<u32>,
    pub is_custom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRuleMount {
    pub instance_id: String,
    pub adapter_id: String,
    pub display_index: u32,
    pub root_dir: PathBuf,
    #[serde(default)]
    pub rules_file_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTargetEntry {
    pub target_id: String,
    pub label: String,
    pub path: String,
    pub format: RuleFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedPath {
    pub canonical_path: PathBuf,
    pub physical_key: String,
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ClientRuleSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub global_rel: Option<&'static str>,
    pub workspace_rels: &'static [&'static str],
    pub format: RuleFormat,
    pub soft_budget_bytes: usize,
    pub priority: u8,
    pub version_note: &'static str,
}

/// Compact declarative registry covering 15 built-in clients (+ custom targets = 16).
pub const CLIENT_SPECS: &[ClientRuleSpec] = &[
    ClientRuleSpec {
        id: "claude-code",
        name: "Claude Code",
        global_rel: Some(".claude/CLAUDE.md"),
        workspace_rels: &["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 10,
        version_note: "Supports relative @import existence checks within authorized roots",
    },
    ClientRuleSpec {
        id: "codex",
        name: "Codex",
        global_rel: Some(".codex/AGENTS.md"),
        workspace_rels: &["AGENTS.override.md", "AGENTS.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: CODEX_PROJECT_DOC_MAX_BYTES,
        priority: 12,
        version_note: "AGENTS.override.md shadows AGENTS.md in same directory; merged project budget 32 KiB",
    },
    ClientRuleSpec {
        id: "zcode",
        name: "ZCode",
        global_rel: Some(".zcode/AGENTS.md"),
        workspace_rels: &["AGENTS.md", ".zcode/AGENTS.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 14,
        version_note: "Resolves ZCODE_DATA_BASE_DIR and isolated multi-instance directories",
    },
    ClientRuleSpec {
        id: "gemini-cli",
        name: "Gemini CLI",
        global_rel: Some(".gemini/GEMINI.md"),
        workspace_rels: &["GEMINI.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 16,
        version_note: "Prefers ~/.gemini/settings.json context.fileName (string/array); legacy contextFileName only when compatible",
    },
    ClientRuleSpec {
        id: "antigravity",
        name: "Antigravity",
        global_rel: Some(".gemini/GEMINI.md"),
        workspace_rels: &[".agents/rules/axon-rules.md", "GEMINI.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 18,
        version_note: "Uses global GEMINI.md and workspace .agents/rules/*.md",
    },
    ClientRuleSpec {
        id: "agy-lab",
        name: "AGY Lab",
        global_rel: None, // Resolved platform-specifically via config_dir()/AGY Lab/gemini/config/AGENTS.md
        workspace_rels: &[".agents/rules/axon-rules.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 20,
        version_note: "Platform AppData AGY Lab/gemini/config/AGENTS.md + workspace .agents/rules",
    },
    ClientRuleSpec {
        id: "cursor",
        name: "Cursor",
        global_rel: Some(".cursor/rules/axon-global.mdc"),
        workspace_rels: &[".cursor/rules/axon-rules.mdc", ".cursorrules"],
        format: RuleFormat::Mdc,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 22,
        version_note: "Lossless MDC frontmatter; .cursor/rules/*.mdc takes precedence over legacy .cursorrules",
    },
    ClientRuleSpec {
        id: "windsurf",
        name: "Windsurf",
        global_rel: Some(".codeium/windsurf/memories/global_rules.md"),
        workspace_rels: &[".windsurfrules", ".windsurf/rules/axon-rules.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: WINDSURF_SOFT_BUDGET_BYTES,
        priority: 24,
        version_note: "Soft budget 12 KiB per rule file",
    },
    ClientRuleSpec {
        id: "opencode",
        name: "OpenCode",
        global_rel: Some(".config/opencode/AGENTS.md"),
        workspace_rels: &["AGENTS.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 26,
        version_note: "Primary AGENTS.md; falls back to CLAUDE.md / ~/.claude/CLAUDE.md when AGENTS.md absent",
    },
    ClientRuleSpec {
        id: "cline",
        name: "Cline",
        global_rel: Some("Documents/Cline/Rules/axon-rules.md"),
        workspace_rels: &[".clinerules/axon-rules.md", ".clinerules"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 28,
        version_note: "Workspace .clinerules preferred over global Documents/Cline/Rules",
    },
    ClientRuleSpec {
        id: "roo",
        name: "Roo Code",
        global_rel: Some(".roo/rules/axon-rules.md"),
        workspace_rels: &[".roo/rules/axon-rules.md", ".roorules"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 30,
        version_note: "Workspace .roo/rules/*.md and .roorules",
    },
    ClientRuleSpec {
        id: "kilo",
        name: "Kilo Code",
        global_rel: Some(".kilocode/rules/axon-rules.md"),
        workspace_rels: &[".kilocode/rules/axon-rules.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 32,
        version_note: "Workspace and global .kilocode/rules/*.md",
    },
    ClientRuleSpec {
        id: "copilot",
        name: "GitHub Copilot",
        global_rel: None,
        workspace_rels: &[".github/copilot-instructions.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 34,
        version_note: "Workspace-only .github/copilot-instructions.md",
    },
    ClientRuleSpec {
        id: "trae",
        name: "Trae",
        global_rel: Some(".trae/user_rules.md"),
        workspace_rels: &[".trae/rules/project_rules.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 36,
        version_note: "Workspace .trae/rules/project_rules.md and global ~/.trae/user_rules.md",
    },
    ClientRuleSpec {
        id: "kiro",
        name: "Kiro",
        global_rel: Some(".kiro/steering/axon-rules.md"),
        workspace_rels: &[".kiro/steering/axon-rules.md"],
        format: RuleFormat::Markdown,
        soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
        priority: 38,
        version_note: "Workspace and global .kiro/steering/*.md",
    },
];

pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

pub fn make_physical_key(canonical: &Path) -> String {
    let cleaned = strip_verbatim_prefix(canonical);
    let raw = cleaned.to_string_lossy();
    #[cfg(windows)]
    {
        raw.replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.into_owned()
    }
}

pub fn infer_format_from_path(path: &Path) -> Option<RuleFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "md" => Some(RuleFormat::Markdown),
        "txt" => Some(RuleFormat::PlainText),
        "mdc" => Some(RuleFormat::Mdc),
        _ => None,
    }
}

fn is_allowed_known_dotfile(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".cursorrules" | ".windsurfrules" | ".clinerules" | ".roorules"
    )
}

pub fn is_allowed_rule_extension(path: &Path) -> bool {
    infer_format_from_path(path).is_some()
}

fn has_ads_or_reserved_component(path: &Path) -> Result<(), AppError> {
    let raw_str = path.to_string_lossy();
    if raw_str.trim().is_empty() {
        return Err(AppError::Security("empty path rejected".into()));
    }
    if raw_str.contains('\0') {
        return Err(AppError::Security("NUL byte in path rejected".into()));
    }
    if raw_str.starts_with(r"\\.\") || raw_str.to_ascii_uppercase().starts_with(r"\\?\GLOBALROOT") {
        return Err(AppError::Security("device or GLOBALROOT path rejected".into()));
    }
    if raw_str.starts_with(r"\\") && !raw_str.starts_with(r"\\?\") {
        return Err(AppError::Security("UNC network path rejected".into()));
    }
    if raw_str.starts_with(r"\\?\UNC\") {
        return Err(AppError::Security("verbatim UNC path rejected".into()));
    }

    // Strip leading verbatim prefix for component inspection (`\\?\C:\...` -> `C:\...`).
    let stripped = strip_verbatim_prefix(path);
    for comp in stripped.components() {
        match comp {
            Component::ParentDir => {
                return Err(AppError::Security(
                    "path traversal ('..') is forbidden".into(),
                ));
            }
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains(':') {
                    return Err(AppError::Security(format!(
                        "NTFS alternate data stream / colon in path component rejected: {}",
                        s
                    )));
                }
                let trimmed = s.trim_end_matches([' ', '.']);
                let stem = trimmed.split('.').next().unwrap_or(trimmed);
                if RESERVED_WIN_NAMES
                    .iter()
                    .any(|res| res.eq_ignore_ascii_case(stem))
                {
                    return Err(AppError::Security(format!(
                        "reserved device filename rejected: {}",
                        s
                    )));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn path_starts_with_platform(candidate: &Path, root: &Path) -> bool {
    let c = strip_verbatim_prefix(candidate);
    let r = strip_verbatim_prefix(root);
    let mut c_it = c.components();
    for r_comp in r.components() {
        let Some(c_comp) = c_it.next() else {
            return false;
        };
        #[cfg(windows)]
        {
            if c_comp.as_os_str().to_string_lossy().to_ascii_lowercase()
                != r_comp.as_os_str().to_string_lossy().to_ascii_lowercase()
            {
                return false;
            }
        }
        #[cfg(not(windows))]
        {
            if c_comp != r_comp {
                return false;
            }
        }
    }
    true
}

fn is_filesystem_root(path: &Path) -> bool {
    let cleaned = strip_verbatim_prefix(path);
    cleaned.parent().is_none()
}

pub fn is_protected_path(candidate: &Path, data_dir: &Path) -> bool {
    let cleaned = strip_verbatim_prefix(candidate);
    if is_filesystem_root(&cleaned) {
        return true;
    }

    // Protect Axon's own data_dir (including backups, tx logs, drafts, config, secrets).
    let data_canon = fs::canonicalize(data_dir)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(data_dir));
    if path_starts_with_platform(&cleaned, &data_canon)
        || path_starts_with_platform(&cleaned, data_dir)
    {
        return true;
    }

    // Reject internal sensitive segments anywhere in path.
    for comp in cleaned.components() {
        if let Component::Normal(seg) = comp {
            let lower = seg.to_string_lossy().to_ascii_lowercase();
            if matches!(lower.as_str(), ".axon" | ".lingo" | ".git") {
                return true;
            }
        }
    }

    #[cfg(windows)]
    {
        let mut protected_roots: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Windows"),
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
            PathBuf::from(r"C:\ProgramData"),
        ];
        for env_key in ["SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Ok(v) = std::env::var(env_key) {
                let t = v.trim();
                if !t.is_empty() {
                    protected_roots.push(PathBuf::from(t));
                }
            }
        }
        for root in &protected_roots {
            if path_starts_with_platform(&cleaned, root) {
                return true;
            }
        }
    }

    #[cfg(not(windows))]
    {
        const UNIX_PROTECTED: &[&str] = &[
            "/System",
            "/usr",
            "/bin",
            "/sbin",
            "/etc",
            "/private/etc",
            "/Library/System",
            "/dev",
            "/proc",
            "/sys",
        ];
        for root in UNIX_PROTECTED {
            if path_starts_with_platform(&cleaned, Path::new(root)) {
                return true;
            }
        }
    }

    false
}

fn is_macos_system_root_symlink(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        matches!(path.to_str(), Some("/var" | "/tmp" | "/etc"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

fn path_chain_has_symlink(path: &Path) -> bool {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if !is_macos_system_root_symlink(p) {
            if let Ok(meta) = fs::symlink_metadata(p) {
                if meta.file_type().is_symlink() {
                    return true;
                }
            }
        }
        cur = p.parent();
    }
    false
}

/// Canonicalize an existing or not-yet-existing path by resolving the deepest existing ancestor.
pub fn resolve_canonical_preserving_tail(path: &Path) -> Result<(PathBuf, bool), AppError> {
    let stripped = strip_verbatim_prefix(path);
    if !stripped.is_absolute() {
        return Err(AppError::Security("target path must be absolute".into()));
    }

    let chain_symlink = path_chain_has_symlink(&stripped);

    // Check symlink status on the leaf itself if it exists as a link.
    if let Ok(meta) = fs::symlink_metadata(&stripped) {
        if meta.file_type().is_symlink() && !is_macos_system_root_symlink(&stripped) {
            // Dangling or cyclic symlinks fail canonicalize -> rejected as unsafe symlink.
            let real = fs::canonicalize(&stripped).map_err(|_| {
                AppError::Security(format!(
                    "unsafe or dangling symlink rejected: {}",
                    stripped.display()
                ))
            })?;
            return Ok((strip_verbatim_prefix(&real), true));
        }
        let real = fs::canonicalize(&stripped)?;
        return Ok((strip_verbatim_prefix(&real), chain_symlink));
    }

    // Walk ancestors until one exists on disk.
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = stripped.as_path();
    loop {
        if let Ok(meta) = fs::symlink_metadata(cur) {
            let is_symlink =
                chain_symlink || (meta.file_type().is_symlink() && !is_macos_system_root_symlink(cur));
            let base = fs::canonicalize(cur).map_err(|_| {
                AppError::Security(format!(
                    "unsafe or broken symlink ancestor rejected: {}",
                    cur.display()
                ))
            })?;
            let mut full = strip_verbatim_prefix(&base);
            for part in tail.into_iter().rev() {
                full.push(part);
            }
            return Ok((full, is_symlink));
        }
        let Some(name) = cur.file_name() else {
            return Err(AppError::Security(format!(
                "no existing ancestor directory for path: {}",
                stripped.display()
            )));
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return Err(AppError::Security(format!(
                "invalid path root: {}",
                stripped.display()
            )));
        };
        cur = parent;
    }
}

/// Validate and normalize a rule target path.
/// - `reject_symlinks`: when true (e.g. custom target registration), any symlink along the leaf/ancestor is rejected.
/// - `allow_known_dotfiles`: when true (built-in targets like `.cursorrules`), permits known rule dotfiles without `.md/.txt/.mdc`.
pub fn validate_rule_target_path(
    raw: &Path,
    data_dir: &Path,
    reject_symlinks: bool,
    allow_known_dotfiles: bool,
) -> Result<NormalizedPath, AppError> {
    has_ads_or_reserved_component(raw)?;

    let (canonical_path, is_symlink) = resolve_canonical_preserving_tail(raw)?;
    if reject_symlinks && is_symlink {
        return Err(AppError::Security(format!(
            "symlink target is disallowed: {}",
            raw.display()
        )));
    }

    // Re-check ADS/reserved names on the resolved target as well.
    has_ads_or_reserved_component(&canonical_path)?;

    if is_protected_path(&canonical_path, data_dir) {
        return Err(AppError::Security(format!(
            "protected path is forbidden: {}",
            canonical_path.display()
        )));
    }

    // Reject directories or non-regular files if target already exists.
    if let Ok(meta) = fs::metadata(&canonical_path) {
        if !meta.is_file() {
            return Err(AppError::Security(format!(
                "target path is not a regular file: {}",
                canonical_path.display()
            )));
        }
    }

    let ext_ok = is_allowed_rule_extension(&canonical_path)
        || (allow_known_dotfiles && is_allowed_known_dotfile(&canonical_path));
    if !ext_ok {
        return Err(AppError::Security(format!(
            "unsupported rule file extension (allowed: .md, .txt, .mdc): {}",
            canonical_path.display()
        )));
    }

    let physical_key = make_physical_key(&canonical_path);
    Ok(NormalizedPath {
        canonical_path,
        physical_key,
        is_symlink,
    })
}

/// Deduplicate multiple logical targets that resolve to the same physical file.
/// - Identical expected final content -> merged into a single write entry (written once).
/// - Divergent expected final content for the same physical file -> returns `Err` (zero writes!).
#[derive(Debug, Clone)]
pub struct PhysicalWriteCandidate {
    pub target_id: String,
    pub canonical_path: PathBuf,
    pub physical_key: String,
    pub final_bytes: Vec<u8>,
    pub final_sha256: String,
}

#[derive(Debug, Clone)]
pub struct DeduplicatedPhysicalWrite {
    pub target_ids: Vec<String>,
    pub canonical_path: PathBuf,
    pub physical_key: String,
    pub final_bytes: Vec<u8>,
    pub final_sha256: String,
}

pub fn deduplicate_physical_writes(
    candidates: Vec<PhysicalWriteCandidate>,
) -> Result<Vec<DeduplicatedPhysicalWrite>, AppError> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, DeduplicatedPhysicalWrite> = HashMap::new();

    for cand in candidates {
        if let Some(existing) = map.get_mut(&cand.physical_key) {
            if existing.final_sha256 != cand.final_sha256 || existing.final_bytes != cand.final_bytes
            {
                return Err(AppError::State(format!(
                    "physical_target_conflict: targets {:?} and '{}' resolve to the same file '{}' with different expected contents; aborted with zero writes",
                    existing.target_ids,
                    cand.target_id,
                    existing.canonical_path.display()
                )));
            }
            if !existing.target_ids.contains(&cand.target_id) {
                existing.target_ids.push(cand.target_id);
            }
        } else {
            let key = cand.physical_key.clone();
            order.push(key.clone());
            map.insert(
                key,
                DeduplicatedPhysicalWrite {
                    target_ids: vec![cand.target_id],
                    canonical_path: cand.canonical_path,
                    physical_key: cand.physical_key,
                    final_bytes: cand.final_bytes,
                    final_sha256: cand.final_sha256,
                },
            );
        }
    }

    let mut out = Vec::with_capacity(order.len());
    for key in order {
        if let Some(entry) = map.remove(&key) {
            out.push(entry);
        }
    }
    Ok(out)
}

/// Gemini CLI context filename resolution (`~/.gemini/settings.json`):
/// 1) Prefer `context.fileName` (supports both single string and array of strings).
/// 2) Only parse legacy top-level `contextFileName` when `context.fileName` is absent
///    AND `allow_legacy_compat` is true (verified compatible version).
/// 3) Fallback to `["GEMINI.md"]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiFileNameConfig {
    pub file_names: Vec<String>,
    pub source_note: String,
    pub used_legacy_compat: bool,
}

fn sanitize_gemini_filename(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.contains('/') || t.contains('\\') || t.contains("..") || t.contains(':') {
        return None;
    }
    if is_allowed_rule_extension(Path::new(t)) {
        Some(t.to_string())
    } else {
        None
    }
}

fn parse_string_or_array(val: &serde_json::Value) -> Vec<String> {
    match val {
        serde_json::Value::String(s) => sanitize_gemini_filename(s).into_iter().collect(),
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .filter_map(sanitize_gemini_filename)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn parse_gemini_settings_filenames(
    settings_json: &serde_json::Value,
    allow_legacy_compat: bool,
) -> GeminiFileNameConfig {
    if let Some(ctx_fn) = settings_json.pointer("/context/fileName") {
        let names = parse_string_or_array(ctx_fn);
        if !names.is_empty() {
            return GeminiFileNameConfig {
                file_names: names,
                source_note: "Resolved from settings.json context.fileName".into(),
                used_legacy_compat: false,
            };
        }
    }

    if allow_legacy_compat {
        if let Some(legacy) = settings_json.get("contextFileName") {
            let names = parse_string_or_array(legacy);
            if !names.is_empty() {
                return GeminiFileNameConfig {
                    file_names: names,
                    source_note: "Resolved from legacy settings.json contextFileName (compatible version)".into(),
                    used_legacy_compat: true,
                };
            }
        }
    }

    GeminiFileNameConfig {
        file_names: vec!["GEMINI.md".to_string()],
        source_note: "Default Gemini CLI context file (GEMINI.md)".into(),
        used_legacy_compat: false,
    }
}

pub fn load_gemini_filenames_from_dir(
    gemini_dir: &Path,
    allow_legacy_compat: bool,
) -> GeminiFileNameConfig {
    let settings_path = gemini_dir.join("settings.json");
    if let Ok(raw) = fs::read(&settings_path) {
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) {
            return parse_gemini_settings_filenames(&val, allow_legacy_compat);
        }
    }
    GeminiFileNameConfig {
        file_names: vec!["GEMINI.md".to_string()],
        source_note: "Default Gemini CLI context file (GEMINI.md)".into(),
        used_legacy_compat: false,
    }
}

/// Claude Code `@relative/path` import existence check.
/// Resolves strictly relative to the referencing document's parent directory,
/// checks containment within `authorized_root` (no symlink/traversal escape, no protected path),
/// and NEVER expands or returns imported file contents.
pub fn check_claude_relative_imports(
    doc_path: &Path,
    doc_text: &str,
    authorized_root: &Path,
    data_dir: &Path,
) -> Vec<ClaudeImportCheck> {
    let Some(doc_parent_raw) = doc_path.parent() else {
        return Vec::new();
    };
    let doc_parent = fs::canonicalize(doc_parent_raw)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(doc_parent_raw));
    let auth_canon = fs::canonicalize(authorized_root)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(authorized_root));

    let mut out = Vec::new();
    let mut in_fence = false;
    for line in doc_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Match standalone `@path` tokens (skip email addresses like `user@example.com`).
        for token in trimmed.split_whitespace() {
            let Some(rest) = token.strip_prefix('@') else {
                continue;
            };
            let cleaned = rest.trim_matches(|c: char| {
                matches!(c, '`' | ',' | ';' | ')' | '(' | '[' | ']' | '"' | '\'')
            });
            if cleaned.is_empty()
                || cleaned.contains("://")
                || cleaned.starts_with('/')
                || cleaned.starts_with('\\')
                || cleaned.contains(':')
            {
                continue;
            }
            // Only inspect plausible relative file paths (must contain a dot extension or slash).
            if !cleaned.contains('.') && !cleaned.contains('/') && !cleaned.contains('\\') {
                continue;
            }
            let rel_path = Path::new(cleaned);
            if rel_path
                .components()
                .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            {
                out.push(ClaudeImportCheck {
                    raw_ref: format!("@{}", cleaned),
                    resolved_path: None,
                    exists: false,
                    status: "rejected_non_relative".into(),
                });
                continue;
            }

            // Manually resolve `..` relative to doc_parent, then enforce authorized_root containment.
            let candidate = doc_parent.join(rel_path);
            let mut normalized = PathBuf::new();
            let mut escaped_root = false;
            for comp in strip_verbatim_prefix(&candidate).components() {
                match comp {
                    Component::ParentDir => {
                        if !normalized.pop() {
                            escaped_root = true;
                            break;
                        }
                    }
                    Component::CurDir => {}
                    other => normalized.push(other.as_os_str()),
                }
            }
            if escaped_root || !path_starts_with_platform(&normalized, &auth_canon) {
                out.push(ClaudeImportCheck {
                    raw_ref: format!("@{}", cleaned),
                    resolved_path: None,
                    exists: false,
                    status: "blocked_outside_authorized_root".into(),
                });
                continue;
            }
            if is_protected_path(&normalized, data_dir) {
                out.push(ClaudeImportCheck {
                    raw_ref: format!("@{}", cleaned),
                    resolved_path: None,
                    exists: false,
                    status: "blocked_protected_path".into(),
                });
                continue;
            }
            match fs::symlink_metadata(&normalized) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        match fs::canonicalize(&normalized) {
                            Ok(real) => {
                                let real_clean = strip_verbatim_prefix(&real);
                                if !path_starts_with_platform(&real_clean, &auth_canon)
                                    || is_protected_path(&real_clean, data_dir)
                                {
                                    out.push(ClaudeImportCheck {
                                        raw_ref: format!("@{}", cleaned),
                                        resolved_path: None,
                                        exists: false,
                                        status: "blocked_unsafe_symlink".into(),
                                    });
                                } else {
                                    let is_file = fs::metadata(&real_clean)
                                        .map(|m| m.is_file())
                                        .unwrap_or(false);
                                    out.push(ClaudeImportCheck {
                                        raw_ref: format!("@{}", cleaned),
                                        resolved_path: Some(
                                            real_clean.to_string_lossy().into_owned(),
                                        ),
                                        exists: is_file,
                                        status: if is_file {
                                            "exists_verified_no_expansion".into()
                                        } else {
                                            "not_a_regular_file".into()
                                        },
                                    });
                                }
                            }
                            Err(_) => {
                                out.push(ClaudeImportCheck {
                                    raw_ref: format!("@{}", cleaned),
                                    resolved_path: None,
                                    exists: false,
                                    status: "blocked_dangling_symlink".into(),
                                });
                            }
                        }
                    } else {
                        let is_file = meta.is_file();
                        out.push(ClaudeImportCheck {
                            raw_ref: format!("@{}", cleaned),
                            resolved_path: Some(normalized.to_string_lossy().into_owned()),
                            exists: is_file,
                            status: if is_file {
                                "exists_verified_no_expansion".into()
                            } else {
                                "not_a_regular_file".into()
                            },
                        });
                    }
                }
                Err(_) => {
                    out.push(ClaudeImportCheck {
                        raw_ref: format!("@{}", cleaned),
                        resolved_path: Some(normalized.to_string_lossy().into_owned()),
                        exists: false,
                        status: "missing".into(),
                    });
                }
            }
        }
    }
    out
}

/// Compute Codex merged project doc bytes from `workspace_root` down to `target_dir`
/// (preferring `AGENTS.override.md` over `AGENTS.md` at each directory level).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexBudgetAnalysis {
    pub total_bytes: usize,
    pub budget_bytes: usize,
    pub exceeds_budget: bool,
    pub target_shadowed_by_override: bool,
    pub active_files: Vec<PathBuf>,
}

pub fn analyze_codex_project_budget(
    workspace_root: &Path,
    target_path: &Path,
) -> CodexBudgetAnalysis {
    let ws = strip_verbatim_prefix(workspace_root);
    let tgt = strip_verbatim_prefix(target_path);
    let target_dir = tgt.parent().unwrap_or(&ws);

    let mut dirs_chain: Vec<PathBuf> = Vec::new();
    if path_starts_with_platform(target_dir, &ws) {
        let mut cur = target_dir.to_path_buf();
        loop {
            dirs_chain.push(cur.clone());
            if make_physical_key(&cur) == make_physical_key(&ws) {
                break;
            }
            let Some(p) = cur.parent() else {
                break;
            };
            cur = p.to_path_buf();
        }
        dirs_chain.reverse();
    } else {
        dirs_chain.push(ws.clone());
    }

    let mut total_bytes = 0usize;
    let mut active_files = Vec::new();
    for dir in &dirs_chain {
        let override_p = dir.join("AGENTS.override.md");
        let agents_p = dir.join("AGENTS.md");
        let chosen = if override_p.is_file() {
            Some(override_p)
        } else if agents_p.is_file() {
            Some(agents_p)
        } else {
            None
        };
        if let Some(p) = chosen {
            if let Ok(meta) = fs::metadata(&p) {
                total_bytes = total_bytes.saturating_add(meta.len() as usize);
                active_files.push(p);
            }
        }
    }

    let is_agents_md = tgt
        .file_name()
        .and_then(|s| s.to_str())
        .map(|n| n.eq_ignore_ascii_case("AGENTS.md"))
        .unwrap_or(false);
    let target_shadowed_by_override = is_agents_md && target_dir.join("AGENTS.override.md").is_file();

    CodexBudgetAnalysis {
        total_bytes,
        budget_bytes: CODEX_PROJECT_DOC_MAX_BYTES,
        exceeds_budget: total_bytes > CODEX_PROJECT_DOC_MAX_BYTES,
        target_shadowed_by_override,
        active_files,
    }
}

pub fn load_custom_targets(data_dir: &Path) -> Vec<CustomTargetEntry> {
    let path = data_dir.join(CUSTOM_TARGETS_FILE);
    let Ok(bytes) = fs::read(&path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_custom_targets(data_dir: &Path, items: &[CustomTargetEntry]) -> Result<(), AppError> {
    let path = data_dir.join(CUSTOM_TARGETS_FILE);
    let json = serde_json::to_vec_pretty(items)?;
    atomic_write_bytes(&path, &json)
}

pub fn register_custom_target_entry(
    data_dir: &Path,
    raw_path: &Path,
    label: Option<String>,
    format_hint: Option<RuleFormat>,
) -> Result<CustomTargetEntry, AppError> {
    let norm = validate_rule_target_path(raw_path, data_dir, true, false)?;
    let inferred = infer_format_from_path(&norm.canonical_path)
        .ok_or_else(|| AppError::Security("custom target must be .md, .txt, or .mdc".into()))?;
    let format = format_hint.unwrap_or(inferred);

    let mut existing = load_custom_targets(data_dir);
    let target_id = format!("custom:{}", &sha256_hex(norm.physical_key.as_bytes())[..12]);
    let display_label = label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            norm.canonical_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("custom-rule")
                .to_string()
        });

    let entry = CustomTargetEntry {
        target_id: target_id.clone(),
        label: display_label,
        path: norm.canonical_path.to_string_lossy().into_owned(),
        format,
    };

    if let Some(slot) = existing.iter_mut().find(|e| e.target_id == target_id) {
        *slot = entry.clone();
    } else {
        existing.push(entry.clone());
    }
    save_custom_targets(data_dir, &existing)?;
    Ok(entry)
}

pub fn remove_custom_target_entry(data_dir: &Path, target_id: &str) -> Result<bool, AppError> {
    let mut existing = load_custom_targets(data_dir);
    let before = existing.len();
    existing.retain(|e| e.target_id != target_id);
    if existing.len() == before {
        return Ok(false);
    }
    save_custom_targets(data_dir, &existing)?;
    Ok(true)
}

fn agy_lab_global_rules_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("AGY Lab").join("gemini").join("config").join("AGENTS.md"))
}

fn zcode_global_base_dir(home: &Path) -> PathBuf {
    if let Ok(v) = std::env::var("ZCODE_DATA_BASE_DIR") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    home.to_path_buf()
}

fn resolve_instance_rule_file(mount: &InstanceRuleMount) -> Option<(&'static str, PathBuf, RuleFormat, usize)> {
    let adapter = mount.adapter_id.as_str();
    let (name, default_fmt, budget) = match adapter {
        "zcode" => ("ZCode", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "claude-code" => ("Claude Code", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "codex" | "codex-cli" => ("Codex", RuleFormat::Markdown, CODEX_PROJECT_DOC_MAX_BYTES),
        "gemini-cli" => ("Gemini CLI", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "opencode" => ("OpenCode", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "cursor" => ("Cursor", RuleFormat::Mdc, DEFAULT_SOFT_BUDGET_BYTES),
        "windsurf" => ("Windsurf", RuleFormat::Markdown, WINDSURF_SOFT_BUDGET_BYTES),
        "vscode" => ("VS Code", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "trae" => ("Trae", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "kiro" => ("Kiro", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "qoder" => ("Qoder", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "antigravity" => ("Antigravity", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        "agy-lab" => ("AGY Lab", RuleFormat::Markdown, DEFAULT_SOFT_BUDGET_BYTES),
        _ => return None,
    };
    if let Some(ref explicit_file) = mount.rules_file_path {
        let ext = explicit_file
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        let fmt = match ext.as_deref() {
            Some("mdc") => RuleFormat::Mdc,
            Some("txt") => RuleFormat::PlainText,
            Some("md") | Some("markdown") => RuleFormat::Markdown,
            _ => default_fmt,
        };
        return Some((name, explicit_file.clone(), fmt, budget));
    }
    let root = &mount.root_dir;
    let fallback_path = match adapter {
        "zcode" => root.join("data-base").join(".zcode").join("AGENTS.md"),
        "claude-code" => root.join(".claude").join("CLAUDE.md"),
        "codex" | "codex-cli" => root.join(".codex").join("AGENTS.md"),
        "gemini-cli" => root.join("home").join(".gemini").join("GEMINI.md"),
        "opencode" => root.join("config").join("opencode").join("AGENTS.md"),
        "cursor" => root.join(".cursor").join("rules").join("axon-rules.mdc"),
        "windsurf" => root
            .join("user-data")
            .join("User")
            .join("global_rules.md"),
        "vscode" => root
            .join("user-data")
            .join("User")
            .join("prompts")
            .join("copilot-instructions.md"),
        "trae" | "qoder" => root.join("user-data").join("User").join("rules").join("AGENTS.md"),
        "kiro" => root
            .join("user-data")
            .join("User")
            .join("steering")
            .join("AGENTS.md"),
        "antigravity" => root.join("user-data").join("User").join("AGENTS.md"),
        "agy-lab" => root.join("user-data").join("User").join("AGENTS.md"),
        _ => return None,
    };
    Some((name, fallback_path, default_fmt, budget))
}

fn build_target_dto(
    target_id: String,
    client_id: &str,
    client_name: &str,
    label: String,
    scope: TargetScope,
    format: RuleFormat,
    raw_path: PathBuf,
    soft_budget_bytes: usize,
    priority: u8,
    load_status: LoadStatus,
    load_notes: Vec<String>,
    instance_id: Option<String>,
    display_index: Option<u32>,
    is_custom: bool,
) -> RuleTargetDto {
    let cleaned = strip_verbatim_prefix(&raw_path);
    let canonical = fs::canonicalize(&cleaned)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| cleaned.clone());
    let physical_key = make_physical_key(&canonical);
    let (exists, byte_len) = match fs::metadata(&canonical) {
        Ok(m) if m.is_file() => (true, m.len() as usize),
        _ => (false, 0),
    };
    RuleTargetDto {
        target_id,
        client_id: client_id.to_string(),
        client_name: client_name.to_string(),
        label,
        scope,
        format,
        path: canonical.to_string_lossy().into_owned(),
        physical_key,
        exists,
        byte_len,
        soft_budget_bytes,
        priority,
        load_status,
        load_notes,
        instance_id,
        display_index,
        is_custom,
    }
}

/// Discover all registered global, workspace, instance-isolated, and custom rule targets.
pub fn discover_targets(
    data_dir: &Path,
    home_dir: Option<&Path>,
    workspace_root: Option<&Path>,
    instances: &[InstanceRuleMount],
) -> Vec<RuleTargetDto> {
    let owned_home;
    let home: Option<&Path> = match home_dir {
        Some(h) => Some(h),
        None => {
            owned_home = dirs::home_dir();
            owned_home.as_deref()
        }
    };

    let gemini_cfg = home
        .map(|h| load_gemini_filenames_from_dir(&h.join(".gemini"), false))
        .unwrap_or_else(|| GeminiFileNameConfig {
            file_names: vec!["GEMINI.md".into()],
            source_note: "Default Gemini CLI context file (GEMINI.md)".into(),
            used_legacy_compat: false,
        });

    let mut targets: BTreeMap<String, RuleTargetDto> = BTreeMap::new();

    // 1. Global targets
    if let Some(h) = home {
        for spec in CLIENT_SPECS {
            if spec.id == "gemini-cli" {
                for (idx, fname) in gemini_cfg.file_names.iter().enumerate() {
                    let p = h.join(".gemini").join(fname);
                    let tid = format!("global:gemini-cli:{}", idx);
                    let mut notes = vec![spec.version_note.to_string(), gemini_cfg.source_note.clone()];
                    if idx > 0 {
                        notes.push(format!("Configured as context.fileName[{}]", idx));
                    }
                    let status = if p.is_file() {
                        LoadStatus::ExpectedLoad
                    } else {
                        LoadStatus::UnverifiedRuntime
                    };
                    targets.insert(
                        tid.clone(),
                        build_target_dto(
                            tid,
                            spec.id,
                            spec.name,
                            format!("{} Global ({})", spec.name, fname),
                            TargetScope::Global,
                            infer_format_from_path(&p).unwrap_or(spec.format),
                            p,
                            spec.soft_budget_bytes,
                            spec.priority,
                            status,
                            notes,
                            None,
                            None,
                            false,
                        ),
                    );
                }
                continue;
            }

            let global_path = if spec.id == "agy-lab" {
                agy_lab_global_rules_path()
            } else if spec.id == "zcode" {
                Some(zcode_global_base_dir(h).join(".zcode").join("AGENTS.md"))
            } else {
                spec.global_rel.map(|rel| h.join(rel))
            };

            if let Some(p) = global_path {
                let tid = format!("global:{}", spec.id);
                let mut notes = vec![spec.version_note.to_string()];
                let mut status = if p.is_file() {
                    LoadStatus::ExpectedLoad
                } else {
                    LoadStatus::UnverifiedRuntime
                };
                if spec.id == "codex" && h.join(".codex").join("AGENTS.override.md").is_file() {
                    status = LoadStatus::PossiblyShadowed;
                    notes.push("Shadowed by ~/.codex/AGENTS.override.md".into());
                }
                if spec.id == "opencode" && !p.is_file() && h.join(".claude").join("CLAUDE.md").is_file() {
                    notes.push("OpenCode fallback source present: ~/.claude/CLAUDE.md".into());
                }
                targets.insert(
                    tid.clone(),
                    build_target_dto(
                        tid,
                        spec.id,
                        spec.name,
                        format!("{} Global", spec.name),
                        TargetScope::Global,
                        spec.format,
                        p,
                        spec.soft_budget_bytes,
                        spec.priority,
                        status,
                        notes,
                        None,
                        None,
                        false,
                    ),
                );
            }
        }
    }

    // 2. Shared workspace targets (NEVER marked as instance-exclusive!)
    if let Some(ws) = workspace_root {
        let ws_clean = strip_verbatim_prefix(ws);
        for spec in CLIENT_SPECS {
            if spec.id == "gemini-cli" {
                for (idx, fname) in gemini_cfg.file_names.iter().enumerate() {
                    let p = ws_clean.join(fname);
                    let tid = format!("workspace:gemini-cli:{}", idx);
                    let status = if p.is_file() {
                        LoadStatus::ExpectedLoad
                    } else {
                        LoadStatus::UnverifiedRuntime
                    };
                    let notes = vec![
                        spec.version_note.to_string(),
                        gemini_cfg.source_note.clone(),
                        "Shared workspace file (not instance-exclusive)".into(),
                    ];
                    targets.insert(
                        tid.clone(),
                        build_target_dto(
                            tid,
                            spec.id,
                            spec.name,
                            format!("{} Workspace ({})", spec.name, fname),
                            TargetScope::Workspace,
                            infer_format_from_path(&p).unwrap_or(spec.format),
                            p,
                            spec.soft_budget_bytes,
                            spec.priority,
                            status,
                            notes,
                            None,
                            None,
                            false,
                        ),
                    );
                }
                continue;
            }

            for (idx, rel) in spec.workspace_rels.iter().enumerate() {
                let p = ws_clean.join(rel);
                let tid = format!("workspace:{}:{}", spec.id, idx);
                let mut notes = vec![
                    spec.version_note.to_string(),
                    "Shared workspace file (not instance-exclusive)".into(),
                ];
                let mut status = if p.is_file() {
                    LoadStatus::ExpectedLoad
                } else {
                    LoadStatus::UnverifiedRuntime
                };

                if spec.id == "codex" {
                    let budget = analyze_codex_project_budget(&ws_clean, &p);
                    if budget.target_shadowed_by_override {
                        status = LoadStatus::PossiblyShadowed;
                        notes.push("Possibly shadowed by AGENTS.override.md in same directory".into());
                    }
                    notes.push(format!(
                        "Codex merged project budget: {}/{} bytes",
                        budget.total_bytes, budget.budget_bytes
                    ));
                    if budget.exceeds_budget {
                        notes.push("Codex merged project budget exceeded (32 KiB soft limit)".into());
                    }
                } else if spec.id == "cursor" && *rel == ".cursorrules" {
                    if ws_clean.join(".cursor").join("rules").is_dir() {
                        status = LoadStatus::PossiblyShadowed;
                        notes.push("Legacy .cursorrules may be superseded by .cursor/rules/*.mdc".into());
                    }
                } else if spec.id == "opencode" && !p.is_file() && ws_clean.join("CLAUDE.md").is_file() {
                    notes.push("OpenCode workspace fallback source present: CLAUDE.md".into());
                }

                let fmt = infer_format_from_path(&p).unwrap_or(spec.format);
                targets.insert(
                    tid.clone(),
                    build_target_dto(
                        tid,
                        spec.id,
                        spec.name,
                        format!("{} Workspace ({})", spec.name, rel),
                        TargetScope::Workspace,
                        fmt,
                        p,
                        spec.soft_budget_bytes,
                        spec.priority,
                        status,
                        notes,
                        None, // Shared workspace file MUST NOT have instance_id
                        None,
                        false,
                    ),
                );
            }
        }
    }

    // 3. Instance-exclusive isolated targets (strictly under each instance's isolated root_dir)
    for mount in instances {
        if let Some((cname, p, fmt, budget)) = resolve_instance_rule_file(mount) {
            let tid = format!("instance:{}", mount.instance_id);
            let status = if p.is_file() {
                LoadStatus::ExpectedLoad
            } else {
                LoadStatus::UnverifiedRuntime
            };
            let notes = vec![format!(
                "Isolated instance #{} rule file under dedicated root",
                mount.display_index
            )];
            targets.insert(
                tid.clone(),
                build_target_dto(
                    tid,
                    &mount.adapter_id,
                    cname,
                    format!("{} #{} Rules", cname, mount.display_index),
                    TargetScope::Instance,
                    fmt,
                    p,
                    budget,
                    5,
                    status,
                    notes,
                    Some(mount.instance_id.clone()),
                    Some(mount.display_index),
                    false,
                ),
            );
        }
    }

    // 4. User-registered custom targets
    for custom in load_custom_targets(data_dir) {
        let p = PathBuf::from(&custom.path);
        let status = LoadStatus::UnverifiedRuntime;
        let notes = vec!["User-registered custom rule target (runtime loading unverified)".into()];
        targets.insert(
            custom.target_id.clone(),
            build_target_dto(
                custom.target_id,
                "custom",
                "Custom",
                custom.label,
                TargetScope::Custom,
                custom.format,
                p,
                DEFAULT_SOFT_BUDGET_BYTES,
                90,
                status,
                notes,
                None,
                None,
                true,
            ),
        );
    }

    let mut list: Vec<RuleTargetDto> = targets.into_values().collect();
    list.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.target_id.cmp(&b.target_id)));
    list
}
