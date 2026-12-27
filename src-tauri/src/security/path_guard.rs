use crate::security::write_policy::{CheckedTarget, WriteOpKind};
use crate::AppError;
use std::fs;
use std::sync::Arc;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalPath(PathBuf);

impl CanonicalPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn rel_to(&self, root: &Path) -> PathBuf {
        rel_path_ci(&self.0, root)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathGuardError {
    #[error("path escapes workspace root: {0}")]
    OutsideWorkspace(String),
    #[error("symlink or junction escapes workspace root: {0}")]
    SymlinkEscape(String),
    #[error("hard-linked file is disallowed for protected mutation: {0}")]
    HardLinkDisallowed(String),
    #[error("Windows reserved device name or NTFS ADS forbidden: {0}")]
    WindowsReservedOrAds(String),
    #[error("UNC or verbatim device prefix disallowed: {0}")]
    UncDisallowed(String),
    #[error("path blocked by .axon/ignore sensitive protection: {0}")]
    AxonIgnored(String),
    #[error("deleting workspace root is forbidden")]
    RootDeleteForbidden,
}

#[derive(Debug, Clone)]
struct IgnoreRule {
    raw: String,
    core: String,
    anchored: bool,
    has_slash: bool,
    globstar: bool,
    negated: bool,
    leaf_only: bool,
}

#[derive(Debug, Clone)]
pub struct PathGuard {
    canonical_root: PathBuf,
    display_root: PathBuf,
    default_rules: Vec<IgnoreRule>,
    custom_rules: Vec<IgnoreRule>,
    extras: Vec<Arc<PathGuard>>,
    generation: Arc<()>,
    protected: Option<PathBuf>,
    pub read_only: bool,
    pub auto_writes: bool,
    pub auto_checks: bool,
}

const RESERVED_WIN_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub(crate) fn strip_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

pub(crate) fn rel_path_ci(candidate: &Path, root: &Path) -> PathBuf {
    let p = strip_verbatim(candidate);
    let r = strip_verbatim(root);
    let mut p_iter = p.components();
    for r_comp in r.components() {
        let Some(p_comp) = p_iter.next() else {
            return p;
        };
        #[cfg(windows)]
        {
            if p_comp.as_os_str().to_string_lossy().to_ascii_lowercase()
                != r_comp.as_os_str().to_string_lossy().to_ascii_lowercase()
            {
                return p;
            }
        }
        #[cfg(not(windows))]
        {
            if p_comp != r_comp {
                return p;
            }
        }
    }
    let mut rel = PathBuf::new();
    for comp in p_iter {
        rel.push(comp.as_os_str());
    }
    rel
}

pub(crate) fn path_starts_with_ci(candidate: &Path, root: &Path) -> bool {
    let c_clean = strip_verbatim(candidate);
    let r_clean = strip_verbatim(root);
    let mut c_iter = c_clean.components();
    for r_comp in r_clean.components() {
        let Some(c_comp) = c_iter.next() else {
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

fn paths_equal_ci(a: &Path, b: &Path) -> bool {
    path_starts_with_ci(a, b) && path_starts_with_ci(b, a)
}

fn parse_ignore_rule(raw_line: &str) -> Option<IgnoreRule> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (negated, rest) = if let Some(neg) = trimmed.strip_prefix('!') {
        (true, neg.trim())
    } else {
        (false, trimmed)
    };
    if rest.is_empty() {
        return None;
    }
    let raw = rest.to_string();
    let mut pat = rest.replace('\\', "/");
    while let Some(stripped) = pat.strip_prefix("./") {
        pat = stripped.to_string();
    }
    let (anchored, globstar, pat_no_prefix) = if let Some(rest_gs) = pat.strip_prefix("**/") {
        (false, true, rest_gs.to_string())
    } else if let Some(rest_root) = pat.strip_prefix('/') {
        (true, false, rest_root.to_string())
    } else {
        (false, false, pat)
    };
    let core = pat_no_prefix.trim_end_matches('/').to_ascii_lowercase();
    if core.is_empty() {
        return None;
    }
    let has_slash = core.contains('/');
    Some(IgnoreRule {
        raw,
        core,
        anchored,
        has_slash,
        globstar,
        negated,
        leaf_only: false,
    })
}

fn default_ignore_rules() -> Vec<IgnoreRule> {
    let patterns = [
        "*secret*",
        "*credential*",
        "*password*",
        "!*.rs",
        "!*.ts",
        "!*.tsx",
        "!*.js",
        "!*.jsx",
        "!*.py",
        "!*.go",
        "!*.java",
        "!*.md",
        "!*.css",
        "!*.html",
        "!*.vue",
        "!*.svelte",
        ".env",
        ".env.*",
        "!.env.example",
        "!.env.sample",
        "!.env.template",
        "*.enc",
        "release-portable/data",
        "*.pem",
        "*.key",
        "*.p12",
        "*.pfx",
        "*.kdbx",
        "*.ppk",
        "*.ovpn",
        "*.jks",
        "*.keystore",
        "id_rsa",
        "id_rsa*",
        "id_ed25519",
        "id_ed25519*",
        ".git/config",
        ".npmrc",
        ".pypirc",
        ".netrc",
        ".docker/config.json",
        "kubeconfig",
        "auth.json",
        "tokens.json",
        "credentials.json",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secrets.toml",
        "secrets.enc",
    ];
    patterns
        .into_iter()
        .filter_map(|p| {
            let mut rule = parse_ignore_rule(p)?;
            if rule.negated {
                rule.leaf_only = true;
            }
            Some(rule)
        })
        .collect()
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn normalize_macos_os_alias(p: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(s) = p.to_str() {
            for prefix in ["/var/", "/tmp/", "/etc/"] {
                if s.starts_with(prefix) || s == &prefix[..prefix.len() - 1] {
                    return PathBuf::from(format!("/private{}", s));
                }
            }
        }
    }
    p.to_path_buf()
}

impl PathGuard {
    pub fn new(workspace_root: &Path) -> Result<Self, AppError> {
        let canonical = fs::canonicalize(workspace_root)
            .map_err(|e| AppError::Security(format!("cannot canonicalize workspace root: {}", e)))?;
        if !canonical.is_dir() {
            return Err(AppError::Security("workspace root is not a directory".into()));
        }
        let display_root = strip_verbatim(&canonical);
        let default_rules = default_ignore_rules();
        let mut custom_rules = Vec::new();

        let axon_ignore = canonical.join(".axon").join("ignore");
        let legacy_ignore = canonical.join(".lingo").join("ignore");
        let active_ignore = if axon_ignore.exists() {
            Some(axon_ignore)
        } else if legacy_ignore.exists() {
            Some(legacy_ignore)
        } else {
            None
        };
        if let Some(custom_ignore) = active_ignore {
            let resolved = fs::canonicalize(&custom_ignore)?;
            if !path_starts_with_ci(&resolved, &canonical) {
                return Err(AppError::Security("忽略规则文件位于授权目录外".into()));
            }
            let content = fs::read_to_string(&resolved)?;
            for line in content.lines() {
                if let Some(rule) = parse_ignore_rule(line) {
                    custom_rules.push(rule);
                }
            }
        }

        Ok(Self {
            canonical_root: canonical,
            display_root,
            default_rules,
            custom_rules,
            extras: Vec::new(),
            generation: Arc::new(()),
            protected: None,
            read_only: false,
            auto_writes: true,
            auto_checks: true,
        })
    }

    /// Fixed metadata checks, never evaluates repository scripts or opens a shell.
    pub fn project_checks(&self) -> serde_json::Value {
        let files: Vec<_> = ["package.json", "Cargo.toml", "src-tauri/Cargo.toml",
            "pyproject.toml", "go.mod", "pom.xml", "tsconfig.json", "tests", "src"]
            .into_iter().filter(|name| self.validate_read(name)
                .is_ok_and(|p| p.as_path().exists())).collect();
        let ready = self.validate_read(".").is_ok_and(|p| p.as_path().is_dir());
        serde_json::json!({"available": ready, "detected": files, "custom_rules": self.custom_rules.len()})
    }

    pub fn protect_data(&mut self, path: &Path) {
        self.protected = Some(strip_verbatim(&fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())));
    }

    pub fn roots(&self) -> impl Iterator<Item = &PathGuard> {
        std::iter::once(self).chain(self.extras.iter().map(Arc::as_ref))
    }

    pub fn same_grants(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.generation, &other.generation)
    }

    pub fn add_root(&mut self, path: &Path, read_only: bool, writes: bool, checks: bool) -> Result<(), AppError> {
        let raw = path.to_string_lossy();
        if !path.is_absolute() || raw.starts_with(r"\\") || raw.starts_with("//") {
            return Err(AppError::Security("请选择本机项目的绝对路径".into()));
        }
        let mut next = Self::new(path)?;
        let p = next.canonical_root();
        Self::check_project_root(p)?;
        if self.protected.as_ref().is_some_and(|data| path_starts_with_ci(p, data)) {
            return Err(AppError::Security("不能授权运行数据目录".into()));
        }
        if self.roots().any(|g| path_starts_with_ci(p, g.canonical_root()) || path_starts_with_ci(g.canonical_root(), p)) {
            return Err(AppError::Security("目录已授权，或与已授权目录存在包含关系。请选择独立的项目目录".into()));
        }
        next.read_only = read_only;
        next.auto_writes = writes;
        next.auto_checks = checks;
        next.protected = self.protected.clone();
        next.generation = Arc::clone(&self.generation);
        self.extras.push(Arc::new(next));
        Ok(())
    }

    pub fn check_project_root(p: &Path) -> Result<(), AppError> {
        let system = if cfg!(windows) {
            ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"].iter()
                .filter_map(std::env::var_os)
                .any(|dir| path_starts_with_ci(p, Path::new(&dir)))
        } else {
            ["/etc", "/private/etc", "/usr", "/System", "/bin", "/sbin", "/proc", "/sys", "/dev"].iter()
                .any(|dir| path_starts_with_ci(p, Path::new(dir)))
        };
        if p.parent().is_none() || system || p.to_string_lossy().starts_with(r"\\") {
            return Err(AppError::Security("不能授权整个磁盘、网络共享或系统目录".into()));
        }
        Ok(())
    }

    pub fn extra_for(&self, raw: &str) -> Option<Arc<Self>> {
        let p = normalize_macos_os_alias(Path::new(raw.trim()));
        if !p.is_absolute() { return None; }
        self.extras.iter().find(|g| path_starts_with_ci(&p, g.canonical_root())).cloned()
    }

    pub fn matches_root(&self, raw: &str) -> bool {
        let path = normalize_macos_os_alias(Path::new(raw.trim()));
        path.is_absolute() && paths_equal_ci(&path, self.canonical_root())
            && !raw.trim().starts_with(r"\\") && !raw.trim().starts_with("//")
    }

    pub fn canonical_root(&self) -> &Path {
        &self.display_root
    }

    pub fn ignore_patterns(&self) -> Vec<String> {
        self.default_rules
            .iter()
            .chain(self.custom_rules.iter())
            .map(|r| {
                if r.negated {
                    format!("!{}", r.raw)
                } else {
                    r.raw.clone()
                }
            })
            .collect()
    }

    pub fn validate_read(&self, raw: &str) -> Result<CanonicalPath, PathGuardError> {
        self.resolve_read_checked(raw).map(CheckedTarget::into_canonical)
    }

    pub fn validate_write(&self, raw: &str) -> Result<CanonicalPath, PathGuardError> {
        self.resolve_checked(raw, WriteOpKind::CreateOrOverwrite)
            .map(CheckedTarget::into_canonical)
    }

    pub fn validate_delete(&self, raw: &str) -> Result<CanonicalPath, PathGuardError> {
        self.resolve_checked(raw, WriteOpKind::Delete)
            .map(CheckedTarget::into_canonical)
    }

    pub fn resolve_read_checked(&self, raw: &str) -> Result<CheckedTarget, PathGuardError> {
        if let Some(extra) = self.extra_for(raw) {
            return extra.resolve_read_checked(raw);
        }
        self.resolve_checked_inner(raw, false, false, false)
    }

    pub fn resolve_checked(
        &self,
        raw: &str,
        op: WriteOpKind,
    ) -> Result<CheckedTarget, PathGuardError> {
        if let Some(extra) = self.extra_for(raw) {
            return extra.resolve_checked(raw, op);
        }
        let allow_missing_tail = !matches!(op, WriteOpKind::Delete | WriteOpKind::MoveSrc);
        let check_hardlinks = !matches!(op, WriteOpKind::Delete | WriteOpKind::MoveSrc);
        let check_root_delete = matches!(op, WriteOpKind::Delete | WriteOpKind::MoveSrc);
        self.resolve_checked_inner(raw, allow_missing_tail, check_hardlinks, check_root_delete)
    }

    pub(crate) fn lexical_segments(rel: &Path) -> Vec<String> {
        let norm_raw = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let mut stack: Vec<String> = Vec::new();
        for raw_seg in norm_raw.split('/') {
            if raw_seg.is_empty() || raw_seg == "." {
                continue;
            }
            if raw_seg == ".." {
                let keep_drive = stack.len() == 1 && {
                    let b = stack[0].as_bytes();
                    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
                };
                if !keep_drive {
                    stack.pop();
                }
                continue;
            }
            let cleaned = normalize_win_segment(raw_seg);
            if !cleaned.is_empty() {
                stack.push(cleaned.to_string());
            }
        }
        stack
    }

    pub fn is_ignored(&self, rel: &Path) -> bool {
        if let Some(ref data) = self.protected {
            if path_starts_with_ci(&self.display_root.join(rel), data) { return true; }
        }
        let segments_owned = Self::lexical_segments(rel);
        if segments_owned.is_empty() {
            return false;
        }
        let segments: Vec<&str> = segments_owned.iter().map(String::as_str).collect();
        let clean_norm = segments.join("/");
        if eval_rules(&self.default_rules, &clean_norm, &segments) {
            return true;
        }
        eval_rules(&self.custom_rules, &clean_norm, &segments)
    }

    pub fn is_axon_config(rel: &Path) -> bool {
        let segments = Self::lexical_segments(rel);
        matches!(segments.first().map(String::as_str), Some(".axon" | ".lingo"))
    }

    pub fn is_git_hook(rel: &Path) -> bool {
        let segments = Self::lexical_segments(rel);
        if segments.is_empty() {
            return false;
        }
        let clean_norm = segments.join("/");
        clean_norm == ".git/hooks"
            || clean_norm.ends_with("/.git/hooks")
            || clean_norm.starts_with(".git/hooks/")
            || clean_norm.contains("/.git/hooks/")
    }

    pub fn is_git_dir_or_subpath(rel: &Path) -> bool {
        Self::lexical_segments(rel)
            .iter()
            .any(|seg| seg == ".git")
    }

    pub fn is_executable_script_or_hook(rel: &Path) -> bool {
        if Self::is_git_hook(rel) {
            return true;
        }
        let segments = Self::lexical_segments(rel);
        if segments.is_empty() {
            return false;
        }
        let clean_norm = segments.join("/");
        matches!(
            Path::new(&clean_norm).extension().and_then(|e| e.to_str()),
            Some("ps1" | "psm1" | "psd1" | "bat" | "cmd" | "sh" | "bash" | "zsh" | "vbs")
        )
    }

    fn resolve_checked_inner(
        &self,
        raw: &str,
        allow_missing_tail: bool,
        check_hardlinks: bool,
        check_root_delete: bool,
    ) -> Result<CheckedTarget, PathGuardError> {
        let trimmed = raw.trim();
        let raw_input = if trimmed.is_empty() { "." } else { trimmed };

        // Block UNC & verbatim device paths immediately
        if raw_input.starts_with(r"\\") || raw_input.starts_with("//") {
            return Err(PathGuardError::UncDisallowed(raw_input.to_string()));
        }

        // Check NTFS ADS & Windows reserved device names on raw segments
        Self::check_ads_and_reserved(raw_input)?;

        let input_path = Path::new(raw_input);
        let lexical_candidate = if input_path.is_absolute() {
            normalize_lexical_checked(&normalize_macos_os_alias(input_path))
        } else {
            normalize_lexical_checked(&self.display_root.join(input_path))
        };

        // First: lexical boundary check (catches ../proj_secret or direct external absolute path)
        if !path_starts_with_ci(&lexical_candidate, &self.display_root) {
            return Err(PathGuardError::OutsideWorkspace(raw_input.to_string()));
        }
        let raw_rel = rel_path_ci(&lexical_candidate, &self.display_root);

        // Second: walk from deepest existing ancestor and canonicalize to defeat symlinks / junctions
        let mut cursor = lexical_candidate.clone();
        let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
        while !cursor.exists() {
            if fs::symlink_metadata(&cursor).is_ok() {
                return Err(PathGuardError::SymlinkEscape(raw_input.to_string()));
            }
            if !allow_missing_tail && missing_tail.is_empty() {
                // Still check parent chain for symlink escapes even on non-existent reads
            }
            let Some(name) = cursor.file_name().map(|n| n.to_os_string()) else {
                return Err(PathGuardError::OutsideWorkspace(raw_input.to_string()));
            };
            missing_tail.push(name);
            let Some(parent) = cursor.parent() else {
                return Err(PathGuardError::OutsideWorkspace(raw_input.to_string()));
            };
            cursor = parent.to_path_buf();
        }

        let canonical_ancestor = fs::canonicalize(&cursor)
            .map_err(|_| PathGuardError::OutsideWorkspace(raw_input.to_string()))?;

        if !path_starts_with_ci(&canonical_ancestor, &self.canonical_root) {
            return Err(PathGuardError::SymlinkEscape(raw_input.to_string()));
        }

        let mut final_path = strip_verbatim(&canonical_ancestor);
        for seg in missing_tail.into_iter().rev() {
            final_path.push(seg);
        }

        if !path_starts_with_ci(&final_path, &self.display_root) {
            return Err(PathGuardError::SymlinkEscape(raw_input.to_string()));
        }

        if fs::symlink_metadata(&final_path).is_ok() {
            if is_reparse_point(&final_path) {
                return Err(PathGuardError::SymlinkEscape(raw_input.to_string()));
            }
            if check_hardlinks && has_multiple_hard_links(&final_path).unwrap_or(true) {
                return Err(PathGuardError::HardLinkDisallowed(raw_input.to_string()));
            }
        }

        if check_root_delete && paths_equal_ci(&final_path, &self.canonical_root) {
            return Err(PathGuardError::RootDeleteForbidden);
        }

        let canonical = CanonicalPath(final_path);
        let canonical_rel = canonical.rel_to(&self.canonical_root);
        if self.is_ignored(&raw_rel) {
            return Err(PathGuardError::AxonIgnored(
                raw_rel.to_string_lossy().into_owned(),
            ));
        }
        if self.is_ignored(&canonical_rel) {
            return Err(PathGuardError::AxonIgnored(
                canonical_rel.to_string_lossy().into_owned(),
            ));
        }

        Ok(CheckedTarget::from_path_guard(
            canonical,
            self.display_root.clone(),
            raw_rel,
            canonical_rel,
            raw_input.to_string(),
        ))
    }

    pub(crate) fn check_ads_and_reserved(raw: &str) -> Result<(), PathGuardError> {
        let normalized_slashes = raw.replace('\\', "/");
        for (idx, seg) in normalized_slashes.split('/').enumerate() {
            if seg.is_empty() || seg == "." || seg == ".." {
                continue;
            }
            let stripped = seg.trim_end_matches(['.', ' ']);
            if stripped.is_empty() || stripped == "." || stripped == ".." {
                return Err(PathGuardError::WindowsReservedOrAds(raw.to_string()));
            }
            // Drive letter like "C:" is only valid as index 0 on Windows; on Unix it must not pass as a relative workspace filename
            let is_drive = cfg!(windows)
                && idx == 0
                && seg.len() == 2
                && seg.as_bytes()[0].is_ascii_alphabetic()
                && seg.as_bytes()[1] == b':';
            if !is_drive && seg.contains(':') {
                return Err(PathGuardError::WindowsReservedOrAds(raw.to_string()));
            }
            let stem = stripped
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            if RESERVED_WIN_NAMES.contains(&stem.as_str()) {
                return Err(PathGuardError::WindowsReservedOrAds(raw.to_string()));
            }
        }
        Ok(())
    }
}

pub(crate) fn is_reparse_point(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

pub(crate) fn has_multiple_hard_links(path: &Path) -> std::io::Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let file = fs::File::open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe {
            GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
        }
        Ok(info.nNumberOfLinks > 1)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(meta.nlink() > 1)
    }
    #[cfg(not(any(windows, unix)))]
    {
        Ok(false)
    }
}

pub(crate) fn normalize_win_segment(seg: &str) -> &str {
    if seg == "." || seg == ".." {
        seg
    } else {
        seg.trim_end_matches(['.', ' '])
    }
}

fn eval_rules(rules: &[IgnoreRule], clean_norm: &str, segments: &[&str]) -> bool {
    let mut ignored = false;
    for rule in rules {
        let matched = if rule.has_slash {
            if rule.globstar {
                matches_path_prefixes(clean_norm, &rule.core)
                    || clean_norm
                        .match_indices('/')
                        .any(|(idx, _)| matches_path_prefixes(&clean_norm[idx + 1..], &rule.core))
            } else {
                matches_path_prefixes(clean_norm, &rule.core)
            }
        } else if rule.leaf_only {
            segments
                .last()
                .is_some_and(|seg| wildcard_match(&rule.core, seg))
        } else if rule.anchored {
            segments
                .first()
                .is_some_and(|seg| wildcard_match(&rule.core, seg))
        } else {
            segments.iter().any(|seg| wildcard_match(&rule.core, seg))
        };
        if matched {
            ignored = !rule.negated;
        }
    }
    ignored
}

fn matches_path_prefixes(norm: &str, core: &str) -> bool {
    if wildcard_match(core, norm) {
        return true;
    }
    for (idx, _) in norm.match_indices('/') {
        if wildcard_match(core, &norm[..idx]) {
            return true;
        }
    }
    false
}

fn normalize_lexical_checked(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let mut out = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::Prefix(p) => out.push(p.as_os_str()),
                Component::RootDir => out.push(comp.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(seg) => {
                    if let Some(s) = seg.to_str() {
                        let cleaned = normalize_win_segment(s);
                        if !cleaned.is_empty() {
                            out.push(cleaned);
                        }
                    } else {
                        out.push(seg);
                    }
                }
            }
        }
        out
    }
    #[cfg(not(windows))]
    {
        normalize_lexical(path)
    }
}

#[cfg(not(windows))]
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}
