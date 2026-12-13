use crate::AppError;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalPath(PathBuf);

impl CanonicalPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn rel_to(&self, root: &Path) -> PathBuf {
        let p = strip_verbatim(&self.0);
        let r = strip_verbatim(root);
        p.strip_prefix(&r).map(|s| s.to_path_buf()).unwrap_or(p)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathGuardError {
    #[error("path escapes workspace root: {0}")]
    OutsideWorkspace(String),
    #[error("symlink or junction escapes workspace root: {0}")]
    SymlinkEscape(String),
    #[error("Windows reserved device name or NTFS ADS forbidden: {0}")]
    WindowsReservedOrAds(String),
    #[error("UNC or verbatim device prefix disallowed: {0}")]
    UncDisallowed(String),
    #[error("path blocked by .lingoignore sensitive protection: {0}")]
    LingoIgnored(String),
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
}

const RESERVED_WIN_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn strip_verbatim(path: &Path) -> PathBuf {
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

fn path_starts_with_ci(candidate: &Path, root: &Path) -> bool {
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

        let custom_ignore = canonical.join(".lingo").join("ignore");
        if let Ok(content) = fs::read_to_string(&custom_ignore) {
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
        })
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
        let cp = self.resolve_checked(raw, false)?;
        let rel = cp.rel_to(&self.canonical_root);
        if self.is_ignored(&rel) {
            return Err(PathGuardError::LingoIgnored(rel.to_string_lossy().into_owned()));
        }
        Ok(cp)
    }

    pub fn validate_write(&self, raw: &str) -> Result<CanonicalPath, PathGuardError> {
        let cp = self.resolve_checked(raw, true)?;
        let rel = cp.rel_to(&self.canonical_root);
        if self.is_ignored(&rel) {
            return Err(PathGuardError::LingoIgnored(rel.to_string_lossy().into_owned()));
        }
        Ok(cp)
    }

    pub fn validate_delete(&self, raw: &str) -> Result<CanonicalPath, PathGuardError> {
        let cp = self.resolve_checked(raw, false)?;
        if paths_equal_ci(cp.as_path(), &self.canonical_root) {
            return Err(PathGuardError::RootDeleteForbidden);
        }
        let rel = cp.rel_to(&self.canonical_root);
        if self.is_ignored(&rel) {
            return Err(PathGuardError::LingoIgnored(rel.to_string_lossy().into_owned()));
        }
        Ok(cp)
    }

    pub fn is_ignored(&self, rel: &Path) -> bool {
        let norm_raw = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let mut norm = norm_raw.as_str();
        while let Some(stripped) = norm.strip_prefix("./") {
            norm = stripped;
        }
        norm = norm.trim_matches('/');
        if norm.is_empty() || norm == "." {
            return false;
        }
        let segments: Vec<&str> = norm
            .split('/')
            .map(normalize_win_segment)
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        if segments.is_empty() {
            return false;
        }
        let clean_norm = segments.join("/");
        if eval_rules(&self.default_rules, &clean_norm, &segments) {
            return true;
        }
        eval_rules(&self.custom_rules, &clean_norm, &segments)
    }

    pub fn is_lingo_config(rel: &Path) -> bool {
        let norm_raw = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let mut segments = norm_raw
            .split('/')
            .map(normalize_win_segment)
            .filter(|s| !s.is_empty() && *s != ".");
        matches!(segments.next(), Some(".lingo"))
    }

    pub fn is_git_hook(rel: &Path) -> bool {
        let norm_raw = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let segments: Vec<&str> = norm_raw
            .split('/')
            .map(normalize_win_segment)
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        if segments.is_empty() {
            return false;
        }
        let clean_norm = segments.join("/");
        clean_norm == ".git/hooks"
            || clean_norm.ends_with("/.git/hooks")
            || clean_norm.starts_with(".git/hooks/")
            || clean_norm.contains("/.git/hooks/")
    }

    pub fn is_executable_script_or_hook(rel: &Path) -> bool {
        if Self::is_git_hook(rel) {
            return true;
        }
        let norm_raw = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let segments: Vec<&str> = norm_raw
            .split('/')
            .map(normalize_win_segment)
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        if segments.is_empty() {
            return false;
        }
        let clean_norm = segments.join("/");
        matches!(
            Path::new(&clean_norm).extension().and_then(|e| e.to_str()),
            Some("ps1" | "psm1" | "psd1" | "bat" | "cmd" | "sh" | "bash" | "zsh" | "vbs")
        )
    }

    fn resolve_checked(&self, raw: &str, allow_missing_tail: bool) -> Result<CanonicalPath, PathGuardError> {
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
            normalize_lexical_checked(input_path)
        } else {
            normalize_lexical_checked(&self.display_root.join(input_path))
        };

        // First: lexical boundary check (catches ../proj_secret or direct external absolute path)
        if !path_starts_with_ci(&lexical_candidate, &self.display_root) {
            return Err(PathGuardError::OutsideWorkspace(raw_input.to_string()));
        }

        // Second: walk from deepest existing ancestor and canonicalize to defeat symlinks / junctions
        let mut cursor = lexical_candidate.clone();
        let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
        while !cursor.exists() {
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

        Ok(CanonicalPath(final_path))
    }

    fn check_ads_and_reserved(raw: &str) -> Result<(), PathGuardError> {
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

fn normalize_win_segment(seg: &str) -> &str {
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
