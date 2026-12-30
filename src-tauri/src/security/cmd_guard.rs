use crate::security::approval_input::{
    validate_command_input, validate_decoded_command_input, ApprovalInputError,
};
use crate::security::path_guard::PathGuard;
use crate::security::write_policy::{
    classify_path_with_op, evaluate_target_with_tree, WriteOpKind, WritePolicyTier,
};
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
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

fn hard_red_patterns() -> &'static Vec<(Regex, &'static str)> {
    static PATS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            (Regex::new(r#"(?i)(?:^|[\s;&|("'`])format(?:\.com)?\s+(?:[a-z]:|/[a-z])|\b(format-volume|diskpart|bcdedit|cipher\s+/w)\b"#).unwrap(), "destructive disk/boot utility"),
            (Regex::new(r"(?i)\breg\s+(add|delete|import)\b").unwrap(), "Windows registry modification"),
            (Regex::new(r"(?i)\badd-mppreference\b|\bset-mppreference\b").unwrap(), "Defender exclusion/policy tampering"),
            (Regex::new(r"(?i)\b(shutdown|reboot|restart-computer|stop-computer)\b").unwrap(), "system power control"),
            (Regex::new(r"(?i)\b(curl|wget|iwr|invoke-webrequest|irm|invoke-restmethod)\b.*\|\s*(sh|bash|zsh|pwsh|powershell|iex|invoke-expression)\b").unwrap(), "remote script pipe execution"),
            (Regex::new(r"(?i)(~/\.ssh|\\\.ssh\\|/etc/passwd|/etc/shadow|appdata[\\/](?:roaming|local)[\\/](?:axon|lingohub|lingoball(?:-v2)?)(?:[\\/]|$)|(?:c:[\\/]windows[\\/]system32[\\/](?:drivers[\\/]etc|config|sam))|(?:%(?:appdata|localappdata)%[\\/](?:axon|lingohub|lingoball(?:-v2)?|microsoft[\\/]credentials|gnupg|ssh)))").unwrap(), "access to sensitive external system/credential path"),
        ]
    })
}

fn delete_red_patterns() -> &'static Vec<(Regex, &'static str)> {
    static PATS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            (Regex::new(r"(?i)\brm\s+-[a-z]*r[a-z]*f|\brm\s+-[a-z]*f[a-z]*r|\brm\s+-rf\b").unwrap(), "recursive force deletion (rm -rf)"),
            (Regex::new(r"(?i)\bremove-item\b.*\s-(recurse|force)\b").unwrap(), "PowerShell recursive/force Remove-Item"),
            (Regex::new(r"(?i)\b(del|erase|rmdir|rd)\b.*(/s|/q)").unwrap(), "recursive Windows deletion"),
        ]
    })
}

fn encoded_cmd_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s;|&(])['"]?-(?:ec|e|en|enc|enco|encod|encode|encoded|encodedc|encodedco|encodedcom|encodedcomm|encodedcomma|encodedcomman|encodedcommand)['"]?(?:\s+|[:=]\s*)['"]?([A-Za-z0-9+/=]{4,})['"]?"#).unwrap()
    })
}

fn ps_encoded_flag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b(?:powershell|pwsh)(?:\.exe)?\b.*(?:^|[\s;|&(])['"]?-(?:ec|e|en|enc|enco|encod|encode|encoded|encodedc|encodedco|encodedcom|encodedcomm|encodedcomma|encodedcomman|encodedcommand)(?:['"]?(?:\s|[:=]|$))"#).unwrap()
    })
}

fn quote_concat_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"['"](?:\s*\+\s*)?['"]"#).unwrap())
}

fn strip_obfuscation_escapes(raw: &str) -> String {
    raw.chars().filter(|&c| c != '`' && c != '^').collect()
}

fn split_raw_shell_tokens(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in cmd.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                cur.push(ch);
            }
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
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

fn strip_token_quotes_and_escapes(tok: &str) -> String {
    tok.chars()
        .filter(|&c| !matches!(c, '"' | '\'' | '`' | '^'))
        .collect()
}

fn collect_nested_quoted_commands(cmd: &str, max_depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();

    let push_queue = |q: &mut VecDeque<(String, usize)>, vis: &mut HashSet<String>, s: String, d: usize| {
        let trimmed = s.trim().to_string();
        if !trimmed.is_empty() && vis.insert(trimmed.clone()) {
            q.push_back((trimmed, d));
        }
    };

    push_queue(&mut queue, &mut visited, cmd.to_string(), 0);

    while let Some((cur, depth)) = queue.pop_front() {
        out.push(cur.clone());
        if depth >= max_depth {
            continue;
        }

        // Extract quoted substrings so outer wrappers like `powershell -c "powershell -e'c' b64"`
        // are unwrapped and scanned recursively without treating `"..."` as an opaque token.
        let mut quote: Option<char> = None;
        let mut start_byte: usize = 0;
        for (idx, ch) in cur.char_indices() {
            match quote {
                Some(q) if ch == q => {
                    let inner = &cur[start_byte..idx];
                    if inner.chars().any(char::is_whitespace)
                        || inner.contains([';', '|', '&'])
                    {
                        push_queue(&mut queue, &mut visited, inner.to_string(), depth + 1);
                        if inner.contains("\\\"") || inner.contains("\\'") {
                            let unescaped = inner.replace("\\\"", "\"").replace("\\'", "'");
                            push_queue(&mut queue, &mut visited, unescaped, depth + 1);
                        }
                    }
                    quote = None;
                }
                Some(_) => {}
                None if ch == '"' || ch == '\'' => {
                    quote = Some(ch);
                    start_byte = idx + ch.len_utf8();
                }
                None => {}
            }
        }
    }

    out
}

fn split_unquoted_cmd_segments(cmd: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in cmd.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                cur.push(ch);
            }
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            None if matches!(ch, ';' | '|' | '&' | '\n' | '\r' | '(' | ')' | '{' | '}') => {
                if !cur.trim().is_empty() {
                    segments.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        segments.push(cur);
    }
    segments
}

fn is_ps_program_token(tok: &str) -> bool {
    let leaf = tok
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = leaf.strip_suffix(".exe").unwrap_or(&leaf);
    matches!(stem, "powershell" | "pwsh")
}

fn is_ps_encoded_flag_name(flag_lower: &str, allow_short_e: bool) -> bool {
    const ENCODED_FLAGS: &[&str] = &[
        "-ec",
        "-en",
        "-enc",
        "-enco",
        "-encod",
        "-encode",
        "-encoded",
        "-encodedc",
        "-encodedco",
        "-encodedcom",
        "-encodedcomm",
        "-encodedcomma",
        "-encodedcomman",
        "-encodedcommand",
    ];
    if allow_short_e && flag_lower == "-e" {
        return true;
    }
    ENCODED_FLAGS.contains(&flag_lower)
}

fn extract_ps_encoded_payloads(command: &str) -> (bool, Vec<String>) {
    let mut saw_flag = false;
    let mut payloads: Vec<String> = Vec::new();
    let mut push_unique = |val: &str| {
        let trimmed = val.trim();
        if !trimmed.is_empty() && !payloads.iter().any(|existing| existing == trimmed) {
            payloads.push(trimmed.to_string());
        }
    };

    for layer in collect_nested_quoted_commands(command, 4) {
        let deobf = strip_obfuscation_escapes(&layer);
        let deobf_concat = quote_concat_regex().replace_all(&deobf, "").into_owned();

        if ps_encoded_flag_regex().is_match(&layer)
            || ps_encoded_flag_regex().is_match(&deobf)
            || ps_encoded_flag_regex().is_match(&deobf_concat)
        {
            saw_flag = true;
        }

        for candidate in [layer.as_str(), deobf.as_str(), deobf_concat.as_str()] {
            for caps in encoded_cmd_regex().captures_iter(candidate) {
                saw_flag = true;
                if let Some(b64) = caps.get(1).map(|m| m.as_str()) {
                    push_unique(b64);
                }
            }

            for seg in split_unquoted_cmd_segments(candidate) {
                let raw_tokens = split_raw_shell_tokens(&seg);
                let mut norm_tokens = Vec::with_capacity(raw_tokens.len() * 2);
                for rt in &raw_tokens {
                    let stripped = strip_token_quotes_and_escapes(rt);
                    if !stripped.is_empty() {
                        norm_tokens.push(stripped);
                    }
                }
                let seg_has_ps = norm_tokens.iter().any(|t| is_ps_program_token(t));
                for (idx, tok) in norm_tokens.iter().enumerate() {
                    let lower = tok.to_ascii_lowercase();
                    if is_ps_encoded_flag_name(&lower, seg_has_ps) {
                        saw_flag = true;
                        if let Some(next_tok) = norm_tokens.get(idx + 1) {
                            if !next_tok.starts_with('-') {
                                push_unique(next_tok);
                            }
                        }
                        continue;
                    }
                    if let Some((flag_part, val_part)) =
                        tok.split_once(':').or_else(|| tok.split_once('='))
                    {
                        let flag_lower = flag_part.to_ascii_lowercase();
                        if is_ps_encoded_flag_name(&flag_lower, seg_has_ps) {
                            saw_flag = true;
                            if !val_part.is_empty() {
                                push_unique(val_part);
                            }
                        }
                    }
                }
            }
        }
    }

    (saw_flag, payloads)
}

fn try_decode_ps_utf16le(b64: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return None;
    }
    let utf16: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&utf16).ok()
}

fn decode_ps_encoded_command(b64: &str) -> Result<String, String> {
    let Some(decoded) = try_decode_ps_utf16le(b64) else {
        return Err("obfuscated or dangerous PowerShell -EncodedCommand".to_string());
    };
    if let Err(err) = validate_decoded_command_input(&decoded) {
        return Err(format!("PowerShell -EncodedCommand {}", err));
    }
    Ok(decoded.trim().to_string())
}

fn is_single_workspace_subpath_delete(seg: &str, path_guard: &PathGuard) -> bool {
    let trimmed = seg.trim();
    if trimmed.is_empty()
        || ["|", ">", "<", "`", "$(", "\n", "\r"]
            .iter()
            .any(|op| trimmed.contains(op))
    {
        return false;
    }
    let tokens = split_shell_tokens(trimmed);
    let Some(first) = tokens.first().map(|s| s.to_ascii_lowercase()) else {
        return false;
    };
    if !matches!(first.as_str(), "rm" | "remove-item" | "del" | "erase" | "rmdir" | "rd") {
        return false;
    }
    let mut targets = Vec::new();
    for raw_tok in tokens.iter().skip(1) {
        let tok: &str = if raw_tok.starts_with('-') {
            if let Some((_, val)) = raw_tok.split_once(':').or_else(|| raw_tok.split_once('=')) {
                let v = val.trim();
                if v.is_empty() {
                    continue;
                }
                v
            } else {
                continue;
            }
        } else if matches!(first.as_str(), "del" | "erase" | "rmdir" | "rd") && is_win_dir_switch(raw_tok) {
            continue;
        } else {
            raw_tok.as_str()
        };
        let lower = tok.to_ascii_lowercase();
        if matches!(lower.as_str(), "." | "./" | ".\\" | ".." | "/" | "\\" | "*" | ".*")
            || tok.contains('*')
            || tok.contains('?')
            || tok.starts_with('~')
            || tok.starts_with('$')
            || tok.contains('%')
            || has_parent_traversal_segment(tok)
        {
            return false;
        }
        let norm = tok.replace('\\', "/").to_ascii_lowercase();
        if norm == ".git" || norm.starts_with(".git/") || norm.contains("/.git/")
            || norm == ".axon" || norm.starts_with(".axon/") || norm.contains("/.axon/")
            || norm == ".lingo" || norm.starts_with(".lingo/") || norm.contains("/.lingo/")
            || classify_path_with_op(Path::new(&norm), WriteOpKind::Delete).tier != WritePolicyTier::Normal
        {
            return false;
        }
        let Ok(checked) = path_guard.resolve_checked(tok, WriteOpKind::Delete) else {
            return false;
        };
        let tree_scan = evaluate_target_with_tree(&checked, WriteOpKind::Delete);
        if tree_scan.decision.tier != WritePolicyTier::Normal || tree_scan.contains_executable_script {
            return false;
        }
        if checked.as_path() == path_guard.canonical_root() {
            return false;
        }
        targets.push(checked);
    }
    !targets.is_empty()
}

fn is_workspace_scoped_subpath_delete(trimmed: &str, path_guard: &PathGuard) -> bool {
    if ["|", ">", "<", "`", "$(", "\n", "\r"]
        .iter()
        .any(|op| trimmed.contains(op))
    {
        return false;
    }
    // Support simple chained commands like `rm -rf dist && npm run build` or `Remove-Item -Recurse -Force tmp; echo ok`
    // by checking every delete sub-segment independently while rejecting piped/subshell/unsafe chains.
    let mut saw_delete = false;
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = trimmed.chars().collect();
    let mut segments: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match quote {
            Some(q) if ch == q => {
                quote = None;
                current.push(ch);
                i += 1;
            }
            Some(_) => {
                current.push(ch);
                i += 1;
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                current.push(ch);
                i += 1;
            }
            None if ch == ';' => {
                segments.push(std::mem::take(&mut current));
                i += 1;
            }
            None if (ch == '&' && chars.get(i + 1) == Some(&'&'))
                || (ch == '|' && chars.get(i + 1) == Some(&'|')) =>
            {
                segments.push(std::mem::take(&mut current));
                i += 2;
            }
            None => {
                current.push(ch);
                i += 1;
            }
        }
    }
    if !current.trim().is_empty() {
        segments.push(current);
    }
    for seg in segments {
        let s = seg.trim();
        if s.is_empty() {
            continue;
        }
        if delete_red_patterns().iter().any(|(re, _)| re.is_match(s)) {
            saw_delete = true;
            if !is_single_workspace_subpath_delete(s, path_guard) {
                return false;
            }
        }
    }
    saw_delete
}

fn is_generic_keyword_only_token(candidate: &str, path_guard: &PathGuard) -> bool {
    let low = candidate.to_ascii_lowercase();
    let matches_generic = low.contains("secret") || low.contains("credential") || low.contains("password");
    if !matches_generic {
        return false;
    }
    // Normal source code files containing "secret/credential/password" in their filename
    // (e.g. `src/security/secrets.rs`, `auth_password.ts`, `credentials.test.py`) are dev code,
    // NOT credential vaults (`.env`, `secrets.json`, `secrets.enc`, `*.pem`, `*.key`, `id_rsa`).
    if let Some(ext) = Path::new(&low).extension().and_then(|e| e.to_str()) {
        if matches!(
            ext,
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "java"
                | "cs" | "cpp" | "cc" | "c" | "h" | "hpp" | "vue" | "svelte" | "md"
                | "css" | "scss" | "html" | "txt"
        ) {
            return true;
        }
    }
    if candidate.contains('/') || candidate.contains('\\') || candidate.contains('.') {
        return false;
    }
    !path_guard.canonical_root().join(candidate).exists()
}

fn green_exact_only_prefixes() -> &'static [&'static str] {
    &[
        "git --version",
        "gh --version",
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
        "uv --version",
        "bun --version",
        "tsc --version",
        "go version",
        "java -version",
        "dotnet --version",
    ]
}

fn green_whitelist_prefixes() -> &'static [&'static str] {
    &[
        "git status",
        "git log",
        "git diff",
        "git branch",
        "git show",
        "git rev-parse",
        "git remote",
        "git tag",
        "git stash list",
        "ls",
        "dir",
        "pwd",
        "get-location",
        "get-date",
        "test-path",
        "where",
        "which",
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
    pub fn validate_command_and_encoded(command: &str) -> Result<(), ApprovalInputError> {
        validate_command_input(command)?;
        let (_saw_flag, payloads) = extract_ps_encoded_payloads(command);
        for b64 in payloads {
            if let Some(decoded) = try_decode_ps_utf16le(&b64) {
                validate_decoded_command_input(&decoded)?;
            }
        }
        Ok(())
    }

    pub fn classify(command: &str, path_guard: &PathGuard) -> CmdClassification {
        if let Err(err) = validate_command_input(command) {
            return CmdClassification {
                level: RiskLevel::Red,
                reason: err.to_string(),
                allow_session_whitelist: false,
            };
        }
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return CmdClassification {
                level: RiskLevel::Yellow,
                reason: "empty command".into(),
                allow_session_whitelist: true,
            };
        }

        // 1. Check hard Red patterns first (never allow session whitelist)
        for (re, reason) in hard_red_patterns() {
            if re.is_match(trimmed) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: (*reason).to_string(),
                    allow_session_whitelist: false,
                };
            }
        }

        // 1b. Recursive/force delete: safe workspace subpath cleanups downgrade to Yellow;
        // root/wildcard/outside/chained deletes remain strictly Red.
        for (re, reason) in delete_red_patterns() {
            if re.is_match(trimmed) && !is_workspace_scoped_subpath_delete(trimmed, path_guard) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: (*reason).to_string(),
                    allow_session_whitelist: false,
                };
            }
        }

        // 1c. PowerShell -EncodedCommand / -ec: inspect ALL decoded UTF-16LE segments across original & deobfuscated command
        let (saw_encoded_flag, encoded_payloads) = extract_ps_encoded_payloads(trimmed);
        if saw_encoded_flag || !encoded_payloads.is_empty() {
            let mut decoded_count = 0usize;
            let mut all_safe = true;
            let mut encoded_err_reason: Option<String> = None;
            for b64 in encoded_payloads {
                let decoded = match decode_ps_encoded_command(&b64) {
                    Ok(s) => s,
                    Err(reason) => {
                        encoded_err_reason = Some(reason);
                        all_safe = false;
                        break;
                    }
                };
                decoded_count += 1;
                let inner = Self::classify_without_encoded_recursion(&decoded, path_guard);
                if inner.level == RiskLevel::Red {
                    all_safe = false;
                    break;
                }
            }
            if decoded_count == 0 || !all_safe {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: encoded_err_reason
                        .unwrap_or_else(|| "obfuscated or dangerous PowerShell -EncodedCommand".into()),
                    allow_session_whitelist: false,
                };
            }
        }

        // Check if any token or compound/quoted subtoken references an .axon/ignore sensitive file, .axon/.lingo config, or .git/hooks
        if let Some(red) = classify_sensitive_subtokens(trimmed, path_guard) {
            return red;
        }

        // 2. Check Green strict read-only whitelist (also block PowerShell/cmd expansion & call metacharacters)
        let has_shell_meta = [
            "|", ">", ">>", "<", ";", "&&", "||", "`", "$(", "@(", "${", "$", "%", "&", "{", "}",
            "(", ")", "[", "]", "\n", "\r",
        ]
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
            let matched_exact = green_exact_only_prefixes()
                .iter()
                .any(|exact| lower_cmd == *exact);
            let matched_prefix = green_whitelist_prefixes().iter().any(|prefix| {
                lower_cmd == *prefix || lower_cmd.starts_with(&format!("{} ", prefix))
            });
            let matched_green = matched_exact || matched_prefix;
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

    fn classify_without_encoded_recursion(command: &str, path_guard: &PathGuard) -> CmdClassification {
        let trimmed = command.trim();
        for (re, reason) in hard_red_patterns() {
            if re.is_match(trimmed) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: (*reason).to_string(),
                    allow_session_whitelist: false,
                };
            }
        }
        for (re, reason) in delete_red_patterns() {
            if re.is_match(trimmed) && !is_workspace_scoped_subpath_delete(trimmed, path_guard) {
                return CmdClassification {
                    level: RiskLevel::Red,
                    reason: (*reason).to_string(),
                    allow_session_whitelist: false,
                };
            }
        }
        let (saw_encoded_flag, encoded_payloads) = extract_ps_encoded_payloads(trimmed);
        if saw_encoded_flag || !encoded_payloads.is_empty() {
            return CmdClassification {
                level: RiskLevel::Red,
                reason: "nested PowerShell -EncodedCommand".into(),
                allow_session_whitelist: false,
            };
        }
        if let Some(red) = classify_sensitive_subtokens(trimmed, path_guard) {
            return red;
        }
        CmdClassification {
            level: RiskLevel::Yellow,
            reason: "decoded safe PowerShell command".into(),
            allow_session_whitelist: true,
        }
    }
}

fn has_write_or_redirect_intent(deobf: &str) -> bool {
    if deobf.contains('>') || deobf.to_ascii_lowercase().contains("--output") {
        return true;
    }
    const WRITE_VERBS: &[&str] = &[
        "mv",
        "move",
        "ren",
        "rename",
        "cp",
        "copy",
        "xcopy",
        "robocopy",
        "move-item",
        "copy-item",
        "rename-item",
        "new-item",
        "set-content",
        "add-content",
        "out-file",
        "tee",
        "tee-object",
        "chmod",
        "chown",
        "attrib",
        "icacls",
        "ln",
        "mklink",
        "mi",
        "cpi",
        "rni",
        "ni",
        "sc",
        "ac",
        "touch",
        "truncate",
    ];
    for tok in deobf.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                ';' | '&' | '|' | '(' | ')' | '"' | '\'' | '\n' | '\r'
            )
    }) {
        let lower = tok.trim().to_ascii_lowercase();
        let norm = lower
            .strip_suffix(".exe")
            .or_else(|| lower.strip_suffix(".cmd"))
            .unwrap_or(&lower);
        if WRITE_VERBS.contains(&norm) {
            return true;
        }
    }
    false
}

fn has_delete_verb_intent(deobf: &str) -> bool {
    const DELETE_VERBS: &[&str] = &[
        "del",
        "erase",
        "rm",
        "rmdir",
        "rd",
        "remove-item",
        "ri",
        "unlink",
        "shred",
    ];
    for tok in deobf.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                ';' | '&' | '|' | '(' | ')' | '"' | '\'' | '\n' | '\r'
            )
    }) {
        let lower = tok.trim().to_ascii_lowercase();
        let norm = lower
            .strip_suffix(".exe")
            .or_else(|| lower.strip_suffix(".cmd"))
            .unwrap_or(&lower);
        if DELETE_VERBS.contains(&norm) {
            return true;
        }
    }
    false
}

fn classify_sensitive_subtokens(trimmed: &str, path_guard: &PathGuard) -> Option<CmdClassification> {
    let deobf = strip_obfuscation_escapes(trimmed);
    let write_redirect_intent = has_write_or_redirect_intent(&deobf);
    let delete_intent = has_delete_verb_intent(&deobf);
    let git_dir_mutation = write_redirect_intent || delete_intent;
    for sub_tok in extract_guard_subtokens(trimmed) {
        let candidate = strip_ws_root_prefix(&sub_tok, path_guard.canonical_root());
        let collapsed_segs = PathGuard::lexical_segments(Path::new(candidate));
        let collapsed_str = collapsed_segs.join("/");
        let collapsed_path = Path::new(&collapsed_str);
        if PathGuard::is_git_hook(collapsed_path) {
            return Some(CmdClassification {
                level: RiskLevel::Red,
                reason: format!("references sensitive .git/hooks path: {}", sub_tok),
                allow_session_whitelist: false,
            });
        }
        if PathGuard::is_axon_config(collapsed_path)
            || collapsed_segs.iter().any(|seg| seg == ".axon" || seg == ".lingo")
        {
            return Some(CmdClassification {
                level: RiskLevel::Red,
                reason: format!("references sensitive .axon config path: {}", sub_tok),
                allow_session_whitelist: false,
            });
        }
        if git_dir_mutation && PathGuard::is_git_dir_or_subpath(collapsed_path) {
            return Some(CmdClassification {
                level: RiskLevel::Red,
                reason: format!("mutates sensitive .git directory path: {}", sub_tok),
                allow_session_whitelist: false,
            });
        }
        if write_redirect_intent || delete_intent {
            let op = if write_redirect_intent {
                WriteOpKind::CreateOrOverwrite
            } else {
                WriteOpKind::Delete
            };
            let policy = classify_path_with_op(collapsed_path, op);
            if policy.tier != WritePolicyTier::Normal {
                return Some(CmdClassification {
                    level: RiskLevel::Red,
                    reason: format!(
                        "mutates or deletes protected config/shell path ({}): {}",
                        policy.matched_rule.unwrap_or("protected"),
                        sub_tok
                    ),
                    allow_session_whitelist: false,
                });
            }
            if let Ok(checked) = path_guard.resolve_checked(candidate, op) {
                let tree_scan = evaluate_target_with_tree(&checked, op);
                if tree_scan.decision.tier != WritePolicyTier::Normal {
                    return Some(CmdClassification {
                        level: RiskLevel::Red,
                        reason: format!(
                            "mutates or deletes directory containing protected config ({}): {}",
                            tree_scan.decision.matched_rule.unwrap_or("protected"),
                            sub_tok
                        ),
                        allow_session_whitelist: false,
                    });
                }
            }
        }
        if path_guard.is_ignored(collapsed_path)
            && !is_generic_keyword_only_token(&collapsed_str, path_guard)
        {
            return Some(CmdClassification {
                level: RiskLevel::Red,
                reason: format!("references sensitive .axonignore path: {}", sub_tok),
                allow_session_whitelist: false,
            });
        }
    }
    None
}

fn collect_subtokens_from_str(src: &str, out: &mut Vec<String>) {
    for raw_tok in split_shell_tokens(src) {
        for part in raw_tok.split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\'' | ';' | ',' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '&' | '<' | '>' | '='
                )
        }) {
            let cleaned = part.trim();
            if cleaned.is_empty() {
                continue;
            }
            if !cleaned.starts_with('-') {
                out.push(cleaned.to_string());
            } else {
                if let Some((_, val)) = cleaned.split_once(':') {
                    let v = val.trim();
                    if !v.is_empty() {
                        out.push(v.to_string());
                    }
                }
                if !cleaned.starts_with("--") && cleaned.len() > 2 {
                    let rest = cleaned[2..].trim();
                    if !rest.is_empty()
                        && (rest.starts_with('.') || rest.contains('/') || rest.contains('\\'))
                    {
                        out.push(rest.to_string());
                    }
                }
            }
        }
    }
}

fn extract_guard_subtokens(cmd: &str) -> Vec<String> {
    let deobf = strip_obfuscation_escapes(cmd);
    let deobf_concat = quote_concat_regex().replace_all(&deobf, "").into_owned();
    let mut out = Vec::new();
    collect_subtokens_from_str(&deobf, &mut out);
    if deobf_concat != deobf {
        collect_subtokens_from_str(&deobf_concat, &mut out);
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
    arg.split(',').any(|part| {
        let norm = part.trim().replace('\\', "/");
        norm.split('/').any(|seg| seg == "..")
    })
}

fn is_win_dir_switch(arg: &str) -> bool {
    arg.starts_with('/')
        && !arg.contains(',')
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
    if arg.contains(',') {
        return arg
            .split(',')
            .any(|part| is_unsafe_arg_for_guard(part.trim(), path_guard, strict_path));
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

fn is_git_branch_mutating_flag(arg: &str) -> bool {
    let lower = arg.to_ascii_lowercase();
    let long_key = lower.split_once('=').map(|(k, _)| k).unwrap_or(lower.as_str());
    if matches!(
        long_key,
        "--delete"
            | "--move"
            | "--copy"
            | "--force"
            | "--edit-description"
            | "--set-upstream-to"
            | "--unset-upstream"
            | "--track"
            | "--no-track"
            | "--create-reflog"
    ) {
        return true;
    }
    if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
        // 区分大小写检查单短标志及组合短标志（如 -D/-d/-m/-M/-c/-C/-f/-u/-t/-l 或 -vD）
        let chars_part = arg[1..].split('=').next().unwrap_or("");
        if chars_part.chars().any(|ch| {
            matches!(
                ch,
                'd' | 'D' | 'm' | 'M' | 'c' | 'C' | 'f' | 'u' | 't' | 'l'
            )
        }) {
            return true;
        }
    }
    false
}

fn is_unsafe_git_branch_args(args: &[String], path_guard: &PathGuard) -> bool {
    // 先硬阻断全部写/变更标志，确保绝不因组合参数或位置误判放行只读免批。
    if args.iter().any(|a| is_git_branch_mutating_flag(a)) {
        return true;
    }
    // Allowlist read-only query flags only.
    // Note: in `git branch`, `-l` is `--create-reflog` (NOT `--list`) and MUST NOT be treated as read-only.
    let has_list = args.iter().any(|a| a == "--list");
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let lower = arg.to_ascii_lowercase();
        if arg == "--" {
            return true;
        }
        if arg.starts_with('-') {
            if matches!(
                arg.as_str(),
                "-a" | "-r" | "-v" | "-vv" | "-i"
            ) || matches!(
                lower.as_str(),
                "--all"
                    | "--remotes"
                    | "--verbose"
                    | "--list"
                    | "--show-current"
                    | "--merged" | "--no-merged"
                    | "--abbrev" | "--no-abbrev"
                    | "--color" | "--no-color"
                    | "--column" | "--no-column"
                    | "--ignore-case"
            ) {
                i += 1;
                continue;
            }
            if !arg.starts_with("--")
                && arg.len() > 1
                && arg
                    .chars()
                    .skip(1)
                    .all(|ch| matches!(ch, 'a' | 'r' | 'v' | 'i'))
            {
                i += 1;
                continue;
            }
            if let Some((flag_lower, _)) = lower.split_once('=') {
                if matches!(
                    flag_lower,
                    "--merged"
                        | "--no-merged"
                        | "--contains"
                        | "--no-contains"
                        | "--points-at"
                        | "--abbrev"
                        | "--sort"
                        | "--color"
                        | "--column"
                        | "--format"
                ) {
                    let raw_val = arg.split_once('=').map(|(_, v)| v).unwrap_or("");
                    if is_unsafe_arg_for_guard(raw_val, path_guard, false) {
                        return true;
                    }
                    i += 1;
                    continue;
                }
                return true;
            }
            if matches!(
                lower.as_str(),
                "--contains" | "--no-contains" | "--points-at" | "--sort" | "--format"
            ) {
                let Some(next_val) = args.get(i + 1) else {
                    return true;
                };
                if next_val.starts_with('-') || is_unsafe_arg_for_guard(next_val, path_guard, false)
                {
                    return true;
                }
                i += 2;
                continue;
            }
            return true;
        } else {
            if !has_list || is_unsafe_arg_for_guard(arg, path_guard, false) {
                return true;
            }
            i += 1;
        }
    }
    false
}

fn is_git_tag_mutating_flag(arg: &str) -> bool {
    let lower = arg.to_ascii_lowercase();
    let long_key = lower.split_once('=').map(|(k, _)| k).unwrap_or(lower.as_str());
    if matches!(
        long_key,
        "--delete"
            | "--annotate"
            | "--sign"
            | "--force"
            | "--local-user"
            | "--message"
            | "--file"
            | "--edit"
            | "--cleanup"
            | "--create-reflog"
    ) {
        return true;
    }
    if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
        // 区分大小写检查单短标志及组合短标志（如 -d/-a/-s/-f/-u/-m/-F/-e 或 -af/-ds）
        let chars_part = arg[1..].split('=').next().unwrap_or("");
        if chars_part.chars().any(|ch| {
            matches!(ch, 'd' | 'a' | 's' | 'f' | 'u' | 'm' | 'F' | 'e')
        }) {
            return true;
        }
    }
    false
}

fn is_unsafe_git_tag_args(args: &[String], path_guard: &PathGuard) -> bool {
    // 先硬阻断全部写/变更标志，确保绝不放行只读免批。
    if args.iter().any(|a| is_git_tag_mutating_flag(a)) {
        return true;
    }
    // Allowlist read-only query flags only; positional tag names are only allowed with `-l`/`--list`/`-v`/`--verify`.
    let has_list_or_verify = args
        .iter()
        .any(|a| matches!(a.as_str(), "-l" | "--list" | "-v" | "--verify"));
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let lower = arg.to_ascii_lowercase();
        if arg == "--" {
            return true;
        }
        if arg.starts_with('-') {
            if matches!(arg.as_str(), "-l" | "-v" | "-i" | "-n")
                || matches!(
                    lower.as_str(),
                    "--list"
                        | "--verify"
                        | "--merged" | "--no-merged"
                        | "--color" | "--no-color"
                        | "--column" | "--no-column"
                        | "--ignore-case"
                )
            {
                i += 1;
                continue;
            }
            if let Some(digits) = arg.strip_prefix("-n") {
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    i += 1;
                    continue;
                }
            }
            if let Some((flag_lower, _)) = lower.split_once('=') {
                if matches!(
                    flag_lower,
                    "--merged"
                        | "--no-merged"
                        | "--contains"
                        | "--no-contains"
                        | "--points-at"
                        | "--sort"
                        | "--color"
                        | "--column"
                        | "--format"
                        | "-n"
                ) {
                    let raw_val = arg.split_once('=').map(|(_, v)| v).unwrap_or("");
                    if is_unsafe_arg_for_guard(raw_val, path_guard, false) {
                        return true;
                    }
                    i += 1;
                    continue;
                }
                return true;
            }
            if matches!(
                lower.as_str(),
                "--contains" | "--no-contains" | "--points-at" | "--sort" | "--format"
            ) {
                let Some(next_val) = args.get(i + 1) else {
                    return true;
                };
                if next_val.starts_with('-') || is_unsafe_arg_for_guard(next_val, path_guard, false)
                {
                    return true;
                }
                i += 2;
                continue;
            }
            return true;
        } else {
            if !has_list_or_verify || is_unsafe_arg_for_guard(arg, path_guard, false) {
                return true;
            }
            i += 1;
        }
    }
    false
}

fn is_unsafe_where_args(args: &[String], path_guard: &PathGuard) -> bool {
    if args.is_empty() {
        return true;
    }
    let mut has_valid_workspace_r = false;
    let mut has_wildcard = false;
    let mut has_target = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let lower = arg.to_ascii_lowercase();
        if lower == "/r" {
            let Some(dir_arg) = args.get(i + 1) else {
                return true;
            };
            if dir_arg.starts_with('/')
                || dir_arg.starts_with('-')
                || dir_arg.contains('*')
                || dir_arg.contains('?')
                || is_unsafe_arg_for_guard(dir_arg, path_guard, true)
            {
                return true;
            }
            has_valid_workspace_r = true;
            i += 2;
            continue;
        }
        if matches!(lower.as_str(), "/q" | "/f" | "/t") {
            i += 1;
            continue;
        }
        if arg.starts_with('/') || arg.starts_with('-') {
            return true;
        }
        if arg.contains('*') || arg.contains('?') {
            has_wildcard = true;
        }
        if is_unsafe_arg_for_guard(arg, path_guard, true) {
            return true;
        }
        has_target = true;
        i += 1;
    }
    !has_target || (has_wildcard && !has_valid_workspace_r)
}

fn has_external_or_traversal_arg(first_word: &str, tokens: &[String], path_guard: &PathGuard) -> bool {
    if matches!(first_word, "pwd" | "get-location") {
        return tokens.len() > 1;
    }
    if !matches!(
        first_word,
        "ls" | "dir" | "git" | "test-path" | "where" | "which" | "get-date"
    ) {
        return false;
    }
    if first_word == "where" {
        return is_unsafe_where_args(&tokens[1..], path_guard);
    }
    let git_sub = if first_word == "git" {
        tokens.get(1).map(|s| s.to_ascii_lowercase())
    } else {
        None
    };
    if first_word == "git" {
        if let Some(rest) = tokens.get(2..) {
            match git_sub.as_deref() {
                Some("branch") => {
                    if is_unsafe_git_branch_args(rest, path_guard) {
                        return true;
                    }
                }
                Some("tag") => {
                    if is_unsafe_git_tag_args(rest, path_guard) {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    for (idx, arg) in tokens.iter().enumerate().skip(1) {
        let lower = arg.to_ascii_lowercase();
        if first_word == "git"
            && (lower == "-c"
                || lower.starts_with("-c")
                || lower == "--git-dir"
                || lower.starts_with("--git-dir=")
                || lower == "--work-tree"
                || lower.starts_with("--work-tree=")
                || lower == "--output"
                || lower.starts_with("--output="))
        {
            return true;
        }
        if idx >= 2 && git_sub.as_deref() == Some("remote") {
            if matches!(
                lower.as_str(),
                "add" | "remove" | "rm" | "rename" | "set-url" | "set-head"
                    | "prune" | "update" | "set-branches"
            ) {
                return true;
            }
        }
        if first_word == "which" && (arg.contains('*') || arg.contains('?')) {
            return true;
        }
        if arg.starts_with('-') {
            if let Some((_, val)) = arg.split_once('=') {
                if is_unsafe_arg_for_guard(val, path_guard, first_word != "git") {
                    return true;
                }
            }
            if let Some((_, val)) = arg.split_once(':') {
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

#[cfg(test)]
mod git_branch_tag_write_guard_tests {
    use super::*;

    #[test]
    fn git_branch_and_tag_write_flags_are_never_classified_green() {
        let ws = tempfile::tempdir().unwrap();
        let guard = PathGuard::new(ws.path()).unwrap();

        let branch_write_cmds = [
            "git branch -D feat",
            "git branch -d feat",
            "git branch -m old new",
            "git branch -M old new",
            "git branch -c old new",
            "git branch -C old new",
            "git branch -f main HEAD~1",
            "git branch --delete feat",
            "git branch --move old new",
            "git branch --copy old new",
            "git branch --edit-description main",
            "git branch --list --delete feat",
            "git branch -vD feat",
            "git branch -a -d feat",
        ];
        for cmd in branch_write_cmds {
            let cls = CmdGuard::classify(cmd, &guard);
            assert_ne!(
                cls.level,
                RiskLevel::Green,
                "git branch write command must never be Green: {}",
                cmd
            );
        }

        let tag_write_cmds = [
            "git tag -d v1.0",
            "git tag -a v1.0 -m release",
            "git tag -s v1.0 -m signed",
            "git tag -f v1.0",
            "git tag -u keyid v1.0",
            "git tag --delete v1.0",
            "git tag --annotate v1.0",
            "git tag --sign v1.0",
            "git tag --list --delete v1.0",
            "git tag -af v1.0",
        ];
        for cmd in tag_write_cmds {
            let cls = CmdGuard::classify(cmd, &guard);
            assert_ne!(
                cls.level,
                RiskLevel::Green,
                "git tag write command must never be Green: {}",
                cmd
            );
        }

        for safe_cmd in [
            "git branch",
            "git branch -a",
            "git branch -vv",
            "git branch --list",
            "git branch --show-current",
            "git tag",
            "git tag -l",
            "git tag --list",
            "git tag -v v1.0",
        ] {
            let cls = CmdGuard::classify(safe_cmd, &guard);
            assert_eq!(
                cls.level,
                RiskLevel::Green,
                "readonly git command should remain Green: {}",
                safe_cmd
            );
        }
    }
}
