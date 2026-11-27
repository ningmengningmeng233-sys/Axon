use crate::security::path_guard::PathGuard;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Green,
    Yellow,
    Red,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CmdClassification {
    pub level: RiskLevel,
    pub reason: String,
    pub allow_session_whitelist: bool,
}

pub struct CmdGuard;

fn red_patterns() -> &'static Vec<(Regex, &'static str)> {
    static PATS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            (Regex::new(r"(?i)\brm\s+-[a-z]*r[a-z]*f|\brm\s+-[a-z]*f[a-z]*r|\brm\s+-rf\b").unwrap(), "recursive force deletion (rm -rf)"),
            (Regex::new(r"(?i)\bremove-item\b.*\s-(recurse|force)\b").unwrap(), "PowerShell recursive/force Remove-Item"),
            (Regex::new(r"(?i)\b(del|erase|rmdir|rd)\b.*(/s|/q)").unwrap(), "recursive Windows deletion"),
            (Regex::new(r#"(?i)(?:^|[\s;&|("'`])format(?:\.com)?\s+(?:[a-z]:|/[a-z])|\b(format-volume|diskpart|bcdedit|cipher\s+/w)\b"#).unwrap(), "destructive disk/boot utility"),
            (Regex::new(r"(?i)\breg\s+(add|delete|import)\b").unwrap(), "Windows registry modification"),
            (Regex::new(r"(?i)\badd-mppreference\b|\bset-mppreference\b").unwrap(), "Defender exclusion/policy tampering"),
            (Regex::new(r"(?i)\b(shutdown|reboot|restart-computer|stop-computer)\b").unwrap(), "system power control"),
            (Regex::new(r"(?i)\b(curl|wget|iwr|invoke-webrequest|irm|invoke-restmethod)\b.*\|\s*(sh|bash|zsh|pwsh|powershell|iex|invoke-expression)\b").unwrap(), "remote script pipe execution"),
            (Regex::new(r"(?i)\b(powershell|pwsh)(\.exe)?\b.*\s-(e|en|enc|enco|encod|encode|encoded|encodedc|encodedco|encodedcom|encodedcomm|encodedcomma|encodedcomman|encodedcommand)\b").unwrap(), "obfuscated PowerShell -EncodedCommand"),
            (Regex::new(r"(?i)(^|\s)-(encodedcommand|enc)\s+[A-Za-z0-9+/=]{4,}").unwrap(), "obfuscated -EncodedCommand flag"),
            (Regex::new(r"(?i)(~/\.ssh|%appdata%|%localappdata%|\\\.ssh\\|c:\\windows\\|c:/windows/|/etc/passwd|/etc/shadow|appdata[\\/](?:roaming|local)[\\/]lingoball[\\/])").unwrap(), "access to sensitive external system/credential path"),
        ]
    })
}

fn green_whitelist_prefixes() -> &'static [&'static str] {
    &[
        "git status",
        "git log",
        "git diff",
        "git branch",
        "git show",
        "git rev-parse",
        "ls",
        "dir",
        "pwd",
        "echo",
        "where",
        "which",
        "node -v",
        "node --version",
        "python --version",
        "python3 --version",
        "rustc --version",
        "cargo --version",
        "npm -v",
        "npm --version",
        "pnpm -v",
        "pnpm --version",
        "tsc --version",
        "go version",
        "java -version",
        "dotnet --version",
    ]
}

fn forbidden_green_read_cmds() -> &'static [&'static str] {
    &[
        "cat",
        "type",
        "get-content",
        "gc",
        "more",
        "less",
        "head",
        "tail",
        "select-string",
        "sls",
    ]
}

impl CmdGuard {
    pub fn classify(command: &str, path_guard: &PathGuard) -> CmdClassification {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return CmdClassification {
                level: RiskLevel::Yellow,
                reason: "empty command".into(),
                allow_session_whitelist: true,
            };
        }

        // 1. Check Red patterns first (never allow session whitelist)
        for (re, reason) in red_patterns() {
            if re.is_match(trimmed) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: (*reason).to_string(),
                    allow_session_whitelist: false,
                };
            }
        }

        // Check if any token or compound/quoted subtoken references a .lingoignore sensitive file
        for sub_tok in extract_guard_subtokens(trimmed) {
            let candidate = strip_ws_root_prefix(&sub_tok, path_guard.canonical_root());
            if path_guard.is_ignored(Path::new(candidate)) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: format!("references sensitive .lingoignore path: {}", sub_tok),
                    allow_session_whitelist: false,
                };
            }
        }

        // 2. Check Green strict read-only whitelist
        let has_shell_meta = ["|", ">", ">>", "<", ";", "&&", "||", "`", "$(", "\n", "\r"]
            .iter()
            .any(|op| trimmed.contains(op));

        let tokens = split_shell_tokens(trimmed);
        let first_word = tokens
            .first()
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        let has_read_cmd = tokens.iter().any(|t| {
            let lower = t.to_ascii_lowercase();
            forbidden_green_read_cmds().contains(&lower.as_str())
        });

        if !has_shell_meta && !has_read_cmd && !forbidden_green_read_cmds().contains(&first_word.as_str()) {
            let lower_cmd = trimmed.to_ascii_lowercase();
            let matched_green = green_whitelist_prefixes().iter().any(|prefix| {
                lower_cmd == *prefix || lower_cmd.starts_with(&format!("{} ", prefix))
            });
            if matched_green && !has_external_or_traversal_arg(&first_word, &tokens, path_guard) {
                return CmdClassification {
                    level: RiskLevel::Green,
                    reason: "strict read-only whitelisted command".into(),
                    allow_session_whitelist: true,
                };
            }
        }

        // 3. Default Yellow
        CmdClassification {
            level: RiskLevel::Yellow,
            reason: "standard development/execution command".into(),
            allow_session_whitelist: true,
        }
    }
}

fn extract_guard_subtokens(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_tok in split_shell_tokens(cmd) {
        for part in raw_tok.split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\'' | ';' | ',' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '&' | '<' | '>' | '=' | '`'
                )
        }) {
            let cleaned = part.trim();
            if !cleaned.is_empty() && !cleaned.starts_with('-') {
                out.push(cleaned.to_string());
            }
        }
    }
    out
}

fn strip_ws_root_prefix<'a>(tok: &'a str, ws_root: &Path) -> &'a str {
    let root_str = ws_root.to_string_lossy();
    let root_norm = root_str.trim_end_matches(['\\', '/']);
    if root_norm.is_empty() {
        return tok;
    }
    #[cfg(windows)]
    let matches_root = {
        let tok_norm = tok.replace('/', "\\");
        let r_norm = root_norm.replace('/', "\\");
        tok_norm.len() > r_norm.len()
            && tok_norm.is_char_boundary(r_norm.len())
            && tok.is_char_boundary(root_norm.len())
            && tok_norm.as_bytes()[..r_norm.len()].eq_ignore_ascii_case(r_norm.as_bytes())
            && matches!(tok_norm.as_bytes().get(r_norm.len()), Some(b'\\'))
    };
    #[cfg(not(windows))]
    let matches_root = tok.len() > root_norm.len()
        && tok.starts_with(root_norm)
        && matches!(tok.as_bytes().get(root_norm.len()), Some(b'/'));

    if matches_root {
        let rest = &tok[root_norm.len()..];
        rest.trim_start_matches(['\\', '/'])
    } else {
        tok
    }
}

fn has_parent_traversal_segment(arg: &str) -> bool {
    let norm = arg.replace('\\', "/");
    norm.split('/').any(|seg| seg == "..")
}

fn is_win_dir_switch(arg: &str) -> bool {
    arg.starts_with('/')
        && !arg[1..].contains(['/', '\\'])
        && (arg.len() == 2
            || arg.as_bytes().get(2) == Some(&b':')
            || arg.starts_with("/-"))
}

fn looks_like_drive_path(arg: &str) -> bool {
    let b = arg.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_unsafe_arg_for_guard(arg: &str, path_guard: &PathGuard, strict_path: bool) -> bool {
    if arg.is_empty() {
        return false;
    }
    if arg.starts_with('~') || arg.starts_with('$') || arg.contains('%') {
        return true;
    }
    if has_parent_traversal_segment(arg) {
        return true;
    }
    if strict_path {
        return path_guard.validate_read(arg).is_err();
    }
    // For git: check path-like tokens and rev:path specs without breaking rev ranges like HEAD~1..HEAD
    if arg.starts_with('/') || arg.starts_with('\\') || arg.contains('\\') || looks_like_drive_path(arg) {
        return path_guard.validate_read(arg).is_err();
    }
    if let Some((_, path_part)) = arg.split_once(':') {
        if !path_part.is_empty() {
            return has_parent_traversal_segment(path_part)
                || path_part.starts_with('/')
                || path_part.starts_with('\\')
                || looks_like_drive_path(path_part)
                || path_guard.validate_read(path_part).is_err();
        }
    }
    if arg.contains('/') {
        return path_guard.validate_read(arg).is_err();
    }
    false
}

fn has_external_or_traversal_arg(first_word: &str, tokens: &[String], path_guard: &PathGuard) -> bool {
    if !matches!(first_word, "ls" | "dir" | "git") {
        return false;
    }
    for arg in tokens.iter().skip(1) {
        let lower = arg.to_ascii_lowercase();
        if first_word == "git"
            && (lower == "-c"
                || lower.starts_with("-c")
                || lower == "--git-dir"
                || lower.starts_with("--git-dir=")
                || lower == "--work-tree"
                || lower.starts_with("--work-tree="))
        {
            return true;
        }
        if arg.starts_with('-') {
            if let Some((_, val)) = arg.split_once('=') {
                if is_unsafe_arg_for_guard(val, path_guard, first_word != "git") {
                    return true;
                }
            }
            continue;
        }
        if first_word == "dir" && is_win_dir_switch(arg) {
            continue;
        }
        if is_unsafe_arg_for_guard(arg, path_guard, first_word != "git") {
            return true;
        }
    }
    false
}

fn split_shell_tokens(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in cmd.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}
