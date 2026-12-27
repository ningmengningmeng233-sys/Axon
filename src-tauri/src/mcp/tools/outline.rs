//! 零外部依赖多语言代码大纲提取与受限项目摘要（融合借鉴 MIT `shamisen-dev/gemini-mcp-hub` 与 MIT `INK-Q/agy-fast`）。

use crate::fs_ops::{codec::read_text_lossless, edit_engine::DEFAULT_MAX_LINE_BYTES};
use crate::log_vault::ActivityStatus;
use crate::security::{approval_input::validate_path_input, path_guard::PathGuard};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{model::CallToolResult, schemars, ErrorData};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::{rel_display, short_name, truncate_utf8_bytes, AxonMcpService};

pub const MAX_OUTLINE_FILES: usize = 20;
pub const MAX_OUTLINE_OUTPUT_BYTES: usize = 8_800;
pub const DEFAULT_MAX_SYMBOLS_PER_FILE: usize = 80;
pub const MAX_BOOTSTRAP_TREE_ITEMS: usize = 50;
pub const MAX_BOOTSTRAP_TREE_DEPTH: usize = 2;
const MAX_MANIFEST_READ_BYTES: u64 = 64 * 1024;

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct CodeOutlineArgs {
    /// 单文件相对或已授权绝对路径（与 paths 二选一或合并，总上限 20 个文件）
    #[serde(default)]
    pub path: Option<String>,
    /// 批量文件路径列表（单次上限 20 个文件）
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// 单文件最多保留符号数（默认 80，上限 200；超限自动做 Head-Tail 折叠）
    #[serde(default)]
    pub max_symbols_per_file: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct ProjectBootstrapArgs {
    /// workspace_info 列出的已授权工作区根目录；留空使用当前主工作区
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineSymbol {
    pub kind: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileOutlineReport {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub total_lines: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<OutlineSymbol>,
    #[serde(skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted_symbols: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeOutlineResponse {
    pub count: usize,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted_files: usize,
    pub files: Vec<FileOutlineReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapGitSummary {
    pub is_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dirty_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapTreeEntry {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectBootstrapResponse {
    pub workspace_id: String,
    pub root_name: String,
    pub read_only: bool,
    pub tree_depth: usize,
    pub tree_truncated: bool,
    pub tree: Vec<BootstrapTreeEntry>,
    pub git: BootstrapGitSummary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manifests: Vec<ManifestSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineLang {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    Css,
    Html,
    Markdown,
    Json,
    Yaml,
}

impl OutlineLang {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::JavaScript => "javascript",
            Self::Python => "python",
            Self::Go => "go",
            Self::Css => "css",
            Self::Html => "html",
            Self::Markdown => "markdown",
            Self::Json => "json",
            Self::Yaml => "yaml",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())?;
        match ext.as_str() {
            "rs" => Some(Self::Rust),
            "ts" | "tsx" | "mts" | "cts" => Some(Self::TypeScript),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            "css" | "scss" | "less" => Some(Self::Css),
            "html" | "htm" | "vue" | "svelte" => Some(Self::Html),
            "md" | "mdx" | "markdown" => Some(Self::Markdown),
            "json" | "jsonc" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            _ => None,
        }
    }
}

impl AxonMcpService {
    pub(super) async fn handle_code_outline(
        &self,
        args: CodeOutlineArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let cur_ws = self.current_workspace();
        let mut raw_paths: Vec<String> = Vec::new();
        if let Some(ref single) = args.path {
            let trimmed = single.trim();
            if !trimmed.is_empty() {
                raw_paths.push(trimmed.to_string());
            }
        }
        if let Some(ref list) = args.paths {
            for item in list {
                let trimmed = item.trim();
                if !trimmed.is_empty() && !raw_paths.iter().any(|p| p == trimmed) {
                    raw_paths.push(trimmed.to_string());
                }
            }
        }

        let args_tokens: u64 = raw_paths.iter().map(|p| estimate_tokens(p)).sum();
        if raw_paths.is_empty() {
            return self.finish_err(
                &cur_ws,
                "code_outline",
                args_tokens,
                "请通过 path 或 paths 提供至少 1 个文件路径（单次最多 20 个文件）",
                Some(ActivityStatus::Failed),
            );
        }
        if raw_paths.len() > MAX_OUTLINE_FILES {
            return self.finish_err(
                &cur_ws,
                "code_outline",
                args_tokens,
                format!(
                    "code_outline 单次最多支持 {} 个文件（当前传入 {} 个）",
                    MAX_OUTLINE_FILES,
                    raw_paths.len()
                ),
                Some(ActivityStatus::Failed),
            );
        }

        let mut validated_targets = Vec::with_capacity(raw_paths.len());
        for raw in &raw_paths {
            if let Err(e) = validate_path_input(raw) {
                return self.finish_err(
                    &cur_ws,
                    "code_outline",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            let ws_for_file = cur_ws.for_path(raw);
            let target = match ws_for_file.path_guard.validate_read(raw) {
                Ok(p) => p,
                Err(e) => {
                    return self.finish_err(
                        &ws_for_file,
                        "code_outline",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
            };
            if let Err(e) = validate_path_input(&target.as_path().to_string_lossy()) {
                return self.finish_err(
                    &ws_for_file,
                    "code_outline",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            validated_targets.push((raw.clone(), target));
        }

        self.notify_legal_tool_call(&cur_ws, "code_outline");
        let per_file_cap = args
            .max_symbols_per_file
            .unwrap_or(DEFAULT_MAX_SYMBOLS_PER_FILE)
            .clamp(4, 200);

        let outline_res = tokio::task::spawn_blocking(move || {
            build_bounded_code_outline(&validated_targets, per_file_cap, MAX_OUTLINE_OUTPUT_BYTES)
        })
        .await;

        let resp = match outline_res {
            Ok(r) => r,
            Err(e) => {
                return self.finish_err(
                    &cur_ws,
                    "code_outline",
                    args_tokens,
                    format!("代码大纲任务执行异常: {}", e),
                    Some(ActivityStatus::Failed),
                );
            }
        };

        let first_label = raw_paths.first().map(|s| short_name(s)).unwrap_or("文件");
        self.record_activity(
            &cur_ws,
            "code_outline",
            format!(
                "outlined {} files (truncated={})",
                resp.count, resp.truncated
            ),
            ActivityStatus::Success,
            None,
            None,
        );
        self.emit_progress(format!("提取大纲 {}", first_label), "read", 2500);
        let val = serde_json::to_value(&resp).unwrap_or_default();
        self.finish_json("code_outline", args_tokens, val, false, 0)
    }

    pub(super) async fn handle_project_bootstrap(
        &self,
        args: ProjectBootstrapArgs,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(root) = args.workspace_root.as_deref() {
            let cur_ws = self.current_workspace();
            if let Err(e) = validate_path_input(root) {
                return self.finish_err(
                    &cur_ws,
                    "project_bootstrap",
                    0,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let ws = self
            .current_workspace()
            .for_path(args.workspace_root.as_deref().unwrap_or("."));
        if let Some(root) = args.workspace_root.as_deref() {
            if !ws.path_guard.matches_root(root) || ws.path_guard.validate_read(root).is_err() {
                return self.finish_err(
                    &ws,
                    "project_bootstrap",
                    0,
                    "请选择 workspace_info 中已授权的工作区根目录",
                    Some(ActivityStatus::Denied),
                );
            }
        }
        self.notify_legal_tool_call(&ws, "project_bootstrap");
        let args_tokens = args
            .workspace_root
            .as_deref()
            .map(estimate_tokens)
            .unwrap_or(0);
        let guard = Arc::clone(&ws.path_guard);
        let ws_id = ws.workspace_id.clone();
        let read_only = ws.read_only || self.is_current_request_read_only();

        let boot_res = tokio::task::spawn_blocking(move || {
            collect_project_bootstrap_summary(&guard, ws_id, read_only)
        })
        .await;

        let summary = match boot_res {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                return self.finish_err(
                    &ws,
                    "project_bootstrap",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                );
            }
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "project_bootstrap",
                    args_tokens,
                    format!("项目摘要任务执行异常: {}", e),
                    Some(ActivityStatus::Failed),
                );
            }
        };

        self.record_activity(
            &ws,
            "project_bootstrap",
            format!(
                "bootstrapped {} ({} tree entries, {} manifests)",
                summary.root_name,
                summary.tree.len(),
                summary.manifests.len()
            ),
            ActivityStatus::Success,
            None,
            None,
        );
        self.emit_progress("生成项目摘要", "read", 2500);
        let val = serde_json::to_value(&summary).unwrap_or_default();
        self.finish_json("project_bootstrap", args_tokens, val, false, 0)
    }
}

pub fn build_bounded_code_outline(
    targets: &[(String, crate::security::path_guard::CanonicalPath)],
    per_file_cap: usize,
    max_output_bytes: usize,
) -> CodeOutlineResponse {
    let mut reports = Vec::with_capacity(targets.len());
    let mut any_truncated = false;
    let mut reason: Option<String> = None;

    for (display_path, canonical) in targets.iter().take(MAX_OUTLINE_FILES) {
        if !canonical.as_path().exists() {
            reports.push(FileOutlineReport {
                path: display_path.clone(),
                language: None,
                total_lines: 0,
                symbols: Vec::new(),
                truncated: false,
                omitted_symbols: 0,
                error: Some("file not found".to_string()),
            });
            continue;
        }
        if canonical.as_path().is_dir() {
            reports.push(FileOutlineReport {
                path: display_path.clone(),
                language: None,
                total_lines: 0,
                symbols: Vec::new(),
                truncated: false,
                omitted_symbols: 0,
                error: Some("path is a directory".to_string()),
            });
            continue;
        }
        let lang = OutlineLang::from_path(canonical.as_path());
        match read_text_lossless(canonical, DEFAULT_MAX_LINE_BYTES) {
            Ok(decoded) => {
                let mut symbols = match lang {
                    Some(l) => extract_outline_symbols(&decoded.text, l),
                    None => Vec::new(),
                };
                let mut file_trunc = false;
                let mut omitted = 0usize;
                if symbols.len() > per_file_cap {
                    let orig = symbols.len();
                    symbols = fold_vec_head_tail(&symbols, per_file_cap);
                    omitted = orig.saturating_sub(symbols.len());
                    file_trunc = true;
                    any_truncated = true;
                    reason = Some("max_symbols_per_file".to_string());
                }
                reports.push(FileOutlineReport {
                    path: display_path.clone(),
                    language: lang.map(|l| l.as_str().to_string()),
                    total_lines: decoded.total_lines,
                    symbols,
                    truncated: file_trunc,
                    omitted_symbols: omitted,
                    error: if lang.is_none() {
                        Some("unsupported file extension for code_outline".to_string())
                    } else {
                        None
                    },
                });
            }
            Err(e) => {
                reports.push(FileOutlineReport {
                    path: display_path.clone(),
                    language: lang.map(|l| l.as_str().to_string()),
                    total_lines: 0,
                    symbols: Vec::new(),
                    truncated: false,
                    omitted_symbols: 0,
                    error: Some(e.to_string()),
                });
            }
        }
    }

    let mut resp = CodeOutlineResponse {
        count: reports.len(),
        truncated: any_truncated,
        truncated_reason: reason,
        omitted_files: targets.len().saturating_sub(reports.len()),
        files: reports,
    };
    if resp.omitted_files > 0 {
        resp.truncated = true;
        resp.truncated_reason = Some("max_files".to_string());
    }

    enforce_outline_byte_budget(&mut resp, max_output_bytes);
    resp
}

fn serialized_pretty_len<T: Serialize>(val: &T) -> usize {
    serde_json::to_string_pretty(val)
        .map(|s| s.len())
        .unwrap_or(usize::MAX)
}

fn fold_vec_head_tail<T: Clone>(items: &[T], cap: usize) -> Vec<T> {
    if items.len() <= cap {
        return items.to_vec();
    }
    if cap == 0 {
        return Vec::new();
    }
    if cap == 1 {
        return vec![items[0].clone()];
    }
    let head_count = (cap + 1) / 2;
    let tail_count = cap - head_count;
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(&items[..head_count]);
    out.extend_from_slice(&items[items.len() - tail_count..]);
    out
}

fn enforce_outline_byte_budget(resp: &mut CodeOutlineResponse, max_bytes: usize) {
    if serialized_pretty_len(resp) <= max_bytes {
        return;
    }
    resp.truncated = true;
    resp.truncated_reason = Some("output_byte_budget_head_tail".to_string());

    // Pass 1: Drop optional signature strings first while keeping full symbol intervals
    for f in &mut resp.files {
        for sym in &mut f.symbols {
            sym.signature = None;
        }
    }
    if serialized_pretty_len(resp) <= max_bytes {
        return;
    }

    // Pass 2: Progressively Head-Tail fold symbol arrays on the largest files
    for cap in [32usize, 16, 8, 4, 2, 1, 0] {
        for f in &mut resp.files {
            if f.symbols.len() > cap {
                let removed = f.symbols.len() - cap;
                f.symbols = fold_vec_head_tail(&f.symbols, cap);
                f.omitted_symbols = f.omitted_symbols.saturating_add(removed);
                f.truncated = true;
            }
        }
        if serialized_pretty_len(resp) <= max_bytes {
            return;
        }
    }

    // Pass 3: Head-Tail fold file entries if metadata alone still exceeds max_bytes
    while resp.files.len() > 1 && serialized_pretty_len(resp) > max_bytes {
        let next_cap = (resp.files.len() / 2).max(1);
        let removed = resp.files.len() - next_cap;
        resp.files = fold_vec_head_tail(&resp.files, next_cap);
        resp.omitted_files = resp.omitted_files.saturating_add(removed);
        resp.count = resp.files.len();
    }

    if serialized_pretty_len(resp) > max_bytes {
        resp.files.clear();
        resp.count = 0;
    }
}

pub fn extract_outline_symbols(text: &str, lang: OutlineLang) -> Vec<OutlineSymbol> {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.is_empty() || (lines.len() == 1 && lines[0].is_empty()) {
        return Vec::new();
    }
    match lang {
        OutlineLang::Rust => extract_rust_outline(&lines),
        OutlineLang::TypeScript | OutlineLang::JavaScript => extract_ts_js_outline(&lines),
        OutlineLang::Python => extract_python_outline(&lines),
        OutlineLang::Go => extract_go_outline(&lines),
        OutlineLang::Css => extract_css_outline(&lines),
        OutlineLang::Html => extract_html_outline(&lines),
        OutlineLang::Markdown => extract_markdown_outline(&lines),
        OutlineLang::Json => extract_json_outline(&lines),
        OutlineLang::Yaml => extract_yaml_outline(&lines),
    }
}

fn clean_sig(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_utf8_bytes(trimmed, 120))
    }
}

/// Scans brace deltas per line while ignoring line comments (`//`), block comments (`/* */`), and string literals.
fn compute_brace_line_deltas(lines: &[&str], hash_line_comment: bool) -> Vec<(i32, i32, bool)> {
    let mut out = Vec::with_capacity(lines.len());
    let mut in_block_comment = false;
    let mut str_delim: Option<u8> = None;

    for line in lines {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut opens = 0i32;
        let mut closes = 0i32;
        let mut saw_semi = false;

        while i < bytes.len() {
            let b = bytes[i];
            if in_block_comment {
                if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            if let Some(delim) = str_delim {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == delim {
                    str_delim = None;
                }
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'/' {
                    break;
                }
                if bytes[i + 1] == b'*' {
                    in_block_comment = true;
                    i += 2;
                    continue;
                }
            }
            if hash_line_comment && b == b'#' {
                break;
            }
            if matches!(b, b'"' | b'\'' | b'`') {
                // Avoid treating Rust lifetime `'a` as an unclosed char string
                if b == b'\'' {
                    let is_char_lit = (i + 2 < bytes.len() && bytes[i + 2] == b'\'')
                        || (i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'');
                    if !is_char_lit {
                        i += 1;
                        continue;
                    }
                }
                str_delim = Some(b);
                i += 1;
                continue;
            }
            match b {
                b'{' => opens += 1,
                b'}' => closes += 1,
                b';' => saw_semi = true,
                _ => {}
            }
            i += 1;
        }
        // Single-line strings (non-backtick) do not carry over across lines
        if matches!(str_delim, Some(b'"' | b'\'')) {
            str_delim = None;
        }
        out.push((opens, closes, saw_semi));
    }
    out
}

fn find_brace_block_end(deltas: &[(i32, i32, bool)], start_idx: usize) -> usize {
    let mut depth = 0i32;
    let mut opened = false;
    for (idx, &(opens, closes, saw_semi)) in deltas.iter().enumerate().skip(start_idx) {
        depth += opens;
        if opens > 0 {
            opened = true;
        }
        depth -= closes;
        if opened && depth <= 0 {
            return idx + 1;
        }
        if !opened && saw_semi {
            return idx + 1;
        }
        if !opened && idx > start_idx + 8 {
            return start_idx + 1;
        }
    }
    if opened {
        deltas.len()
    } else {
        start_idx + 1
    }
}

fn take_ident(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .find(|&(idx, c)| {
            if idx == 0 {
                !(c.is_ascii_alphabetic() || c == '_' || c == '$')
            } else {
                !(c.is_ascii_alphanumeric() || c == '_' || c == '$')
            }
        })
        .map(|(idx, _)| idx)
        .unwrap_or(s.len());
    (end > 0).then_some(&s[..end])
}

fn strip_rust_visibility_and_qualifiers(mut s: &str) -> &str {
    s = s.trim_start();
    if let Some(rest) = s.strip_prefix("pub") {
        let rest_trim = rest.trim_start();
        if let Some(after_paren) = rest_trim.strip_prefix('(') {
            if let Some(close_idx) = after_paren.find(')') {
                s = after_paren[close_idx + 1..].trim_start();
            }
        } else if rest.starts_with(char::is_whitespace) {
            s = rest_trim;
        }
    }
    loop {
        if let Some(rest) = s.strip_prefix("default ") {
            s = rest.trim_start();
        } else if let Some(rest) = s.strip_prefix("async ") {
            s = rest.trim_start();
        } else if let Some(rest) = s.strip_prefix("const ") {
            // Keep `const NAME:` if followed by uppercase ident + `:`!
            let candidate = rest.trim_start();
            if candidate.starts_with("fn ") || candidate.starts_with("unsafe ") {
                s = candidate;
            } else {
                break;
            }
        } else if let Some(rest) = s.strip_prefix("unsafe ") {
            s = rest.trim_start();
        } else if let Some(rest) = s.strip_prefix("extern ") {
            let candidate = rest.trim_start();
            if let Some(q) = candidate.strip_prefix('"') {
                if let Some(end_q) = q.find('"') {
                    s = q[end_q + 1..].trim_start();
                    continue;
                }
            }
            s = candidate;
        } else {
            break;
        }
    }
    s
}

fn extract_rust_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let deltas = compute_brace_line_deltas(lines, false);
    let mut out = Vec::new();
    let mut depth = 0i32;

    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        // Only extract top-level and impl/mod-level declarations (depth <= 1)
        if depth <= 1 && !trimmed.starts_with("//") && !trimmed.starts_with('#') {
            if let Some(rest) = trimmed.strip_prefix("macro_rules!") {
                if let Some(name) = take_ident(rest) {
                    let end_line = find_brace_block_end(&deltas, idx);
                    out.push(OutlineSymbol {
                        kind: "macro".to_string(),
                        name: name.to_string(),
                        start_line: idx + 1,
                        end_line,
                        signature: clean_sig(raw),
                    });
                }
            } else {
                let core = strip_rust_visibility_and_qualifiers(trimmed);
                for (kw, kind) in [
                    ("fn ", "fn"),
                    ("struct ", "struct"),
                    ("enum ", "enum"),
                    ("trait ", "trait"),
                    ("mod ", "mod"),
                    ("type ", "type"),
                    ("const ", "const"),
                    ("static ", "static"),
                ] {
                    if let Some(after_kw) = core.strip_prefix(kw) {
                        let after_mut = after_kw.strip_prefix("mut ").unwrap_or(after_kw);
                        if let Some(name) = take_ident(after_mut) {
                            let end_line = find_brace_block_end(&deltas, idx);
                            out.push(OutlineSymbol {
                                kind: kind.to_string(),
                                name: name.to_string(),
                                start_line: idx + 1,
                                end_line,
                                signature: clean_sig(raw),
                            });
                        }
                        break;
                    }
                }
                if core.starts_with("impl")
                    && core[4..].starts_with(|c: char| c.is_whitespace() || c == '<')
                {
                    let head = core.split('{').next().unwrap_or(core).trim();
                    let name = head
                        .strip_prefix("impl")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("impl");
                    let end_line = find_brace_block_end(&deltas, idx);
                    out.push(OutlineSymbol {
                        kind: "impl".to_string(),
                        name: truncate_utf8_bytes(name, 80),
                        start_line: idx + 1,
                        end_line,
                        signature: clean_sig(raw),
                    });
                }
            }
        }
        depth += deltas[idx].0 - deltas[idx].1;
        if depth < 0 {
            depth = 0;
        }
    }
    out
}

fn strip_ts_prefixes(mut s: &str) -> &str {
    s = s.trim_start();
    for prefix in [
        "export ",
        "default ",
        "declare ",
        "abstract ",
        "public ",
        "private ",
        "protected ",
        "readonly ",
        "static ",
        "override ",
        "async ",
    ] {
        while let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
        }
    }
    s
}

fn extract_ts_js_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let deltas = compute_brace_line_deltas(lines, false);
    let mut out = Vec::new();
    let mut depth = 0i32;

    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if depth <= 1
            && !trimmed.is_empty()
            && !trimmed.starts_with("//")
            && !trimmed.starts_with('*')
            && !trimmed.starts_with("/*")
        {
            let core = strip_ts_prefixes(trimmed);
            let mut matched = false;
            for (kw, kind) in [
                ("function*", "function"),
                ("function ", "function"),
                ("class ", "class"),
                ("interface ", "interface"),
                ("type ", "type"),
                ("enum ", "enum"),
                ("namespace ", "namespace"),
            ] {
                if let Some(rest) = core.strip_prefix(kw) {
                    if let Some(name) = take_ident(rest) {
                        let end_line = find_brace_block_end(&deltas, idx);
                        out.push(OutlineSymbol {
                            kind: kind.to_string(),
                            name: name.to_string(),
                            start_line: idx + 1,
                            end_line,
                            signature: clean_sig(raw),
                        });
                        matched = true;
                    }
                    break;
                }
            }
            if !matched && depth == 0 {
                for vkw in ["const ", "let ", "var "] {
                    if let Some(rest) = core.strip_prefix(vkw) {
                        if let Some(name) = take_ident(rest) {
                            let rhs = rest[name.len()..].trim_start();
                            if rhs.contains("=>")
                                || rhs.contains("= function")
                                || rhs.contains("= async")
                                || trimmed.starts_with("export ")
                            {
                                let kind = if rhs.contains("=>") || rhs.contains("function") {
                                    "function"
                                } else {
                                    "const"
                                };
                                let end_line = find_brace_block_end(&deltas, idx);
                                out.push(OutlineSymbol {
                                    kind: kind.to_string(),
                                    name: name.to_string(),
                                    start_line: idx + 1,
                                    end_line,
                                    signature: clean_sig(raw),
                                });
                            }
                        }
                        break;
                    }
                }
            } else if !matched && depth == 1 {
                let mcore = core
                    .strip_prefix("get ")
                    .or_else(|| core.strip_prefix("set "))
                    .unwrap_or(core);
                if let Some(name) = take_ident(mcore) {
                    if !matches!(
                        name,
                        "if" | "for" | "while" | "switch" | "catch" | "return" | "new"
                    ) {
                        let after = mcore[name.len()..].trim_start();
                        if (after.starts_with('(') || after.starts_with('<'))
                            && trimmed.contains('{')
                        {
                            let end_line = find_brace_block_end(&deltas, idx);
                            out.push(OutlineSymbol {
                                kind: "method".to_string(),
                                name: name.to_string(),
                                start_line: idx + 1,
                                end_line,
                                signature: clean_sig(raw),
                            });
                        }
                    }
                }
            }
        }
        depth += deltas[idx].0 - deltas[idx].1;
        if depth < 0 {
            depth = 0;
        }
    }
    out
}

fn line_indent_spaces(line: &str) -> usize {
    let mut cols = 0usize;
    for b in line.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4,
            _ => break,
        }
    }
    cols
}

fn extract_python_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let mut raw_syms: Vec<(usize, usize, String, String, Option<String>)> = Vec::new();
    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line_indent_spaces(raw);
        if let Some(rest) = trimmed.strip_prefix("class ") {
            if let Some(name) = take_ident(rest) {
                raw_syms.push((
                    idx,
                    indent,
                    "class".to_string(),
                    name.to_string(),
                    clean_sig(raw),
                ));
            }
        } else if let Some(rest) = trimmed
            .strip_prefix("async def ")
            .or_else(|| trimmed.strip_prefix("def "))
        {
            if let Some(name) = take_ident(rest) {
                let kind = if indent > 0 { "method" } else { "def" };
                raw_syms.push((
                    idx,
                    indent,
                    kind.to_string(),
                    name.to_string(),
                    clean_sig(raw),
                ));
            }
        }
    }

    let mut out = Vec::with_capacity(raw_syms.len());
    for (start_idx, base_indent, kind, name, signature) in raw_syms {
        let mut last_body_line = start_idx + 1;
        let mut header_open_parens = 0i32;
        for (idx, &line) in lines.iter().enumerate().skip(start_idx) {
            let t = line.trim();
            if idx == start_idx || header_open_parens > 0 {
                for ch in t.chars() {
                    if matches!(ch, '(' | '[' | '{') {
                        header_open_parens += 1;
                    } else if matches!(ch, ')' | ']' | '}') {
                        header_open_parens -= 1;
                    }
                }
                last_body_line = idx + 1;
                continue;
            }
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let ind = line_indent_spaces(line);
            if ind <= base_indent {
                break;
            }
            last_body_line = idx + 1;
        }
        out.push(OutlineSymbol {
            kind,
            name,
            start_line: start_idx + 1,
            end_line: last_body_line.max(start_idx + 1),
            signature,
        });
    }
    out
}

fn extract_go_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let deltas = compute_brace_line_deltas(lines, false);
    let mut out = Vec::new();
    let mut depth = 0i32;

    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if depth == 0 && !trimmed.is_empty() && !trimmed.starts_with("//") {
            if let Some(rest) = trimmed.strip_prefix("package ") {
                if let Some(name) = take_ident(rest) {
                    out.push(OutlineSymbol {
                        kind: "package".to_string(),
                        name: name.to_string(),
                        start_line: idx + 1,
                        end_line: idx + 1,
                        signature: clean_sig(raw),
                    });
                }
            } else if let Some(rest) = trimmed.strip_prefix("func ") {
                let rest_trim = rest.trim_start();
                let (kind, after_recv) = if let Some(r) = rest_trim.strip_prefix('(') {
                    if let Some(close) = r.find(')') {
                        ("method", r[close + 1..].trim_start())
                    } else {
                        ("func", rest_trim)
                    }
                } else {
                    ("func", rest_trim)
                };
                if let Some(name) = take_ident(after_recv) {
                    let end_line = find_brace_block_end(&deltas, idx);
                    out.push(OutlineSymbol {
                        kind: kind.to_string(),
                        name: name.to_string(),
                        start_line: idx + 1,
                        end_line,
                        signature: clean_sig(raw),
                    });
                }
            } else if let Some(rest) = trimmed.strip_prefix("type ") {
                if let Some(name) = take_ident(rest) {
                    let end_line = find_brace_block_end(&deltas, idx);
                    out.push(OutlineSymbol {
                        kind: "type".to_string(),
                        name: name.to_string(),
                        start_line: idx + 1,
                        end_line,
                        signature: clean_sig(raw),
                    });
                }
            } else if let Some(rest) = trimmed
                .strip_prefix("const ")
                .or_else(|| trimmed.strip_prefix("var "))
            {
                let kw = if trimmed.starts_with("const ") {
                    "const"
                } else {
                    "var"
                };
                let rest_trim = rest.trim_start();
                if rest_trim.starts_with('(') {
                    let mut end_line = idx + 1;
                    for (j, &l) in lines.iter().enumerate().skip(idx + 1) {
                        if l.trim().starts_with(')') {
                            end_line = j + 1;
                            break;
                        }
                    }
                    out.push(OutlineSymbol {
                        kind: kw.to_string(),
                        name: format!("{}()", kw),
                        start_line: idx + 1,
                        end_line,
                        signature: clean_sig(raw),
                    });
                } else if let Some(name) = take_ident(rest_trim) {
                    out.push(OutlineSymbol {
                        kind: kw.to_string(),
                        name: name.to_string(),
                        start_line: idx + 1,
                        end_line: idx + 1,
                        signature: clean_sig(raw),
                    });
                }
            }
        }
        depth += deltas[idx].0 - deltas[idx].1;
        if depth < 0 {
            depth = 0;
        }
    }
    out
}

fn extract_css_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let deltas = compute_brace_line_deltas(lines, false);
    let mut out = Vec::new();
    let mut depth = 0i32;

    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if depth <= 1
            && !trimmed.is_empty()
            && !trimmed.starts_with("/*")
            && !trimmed.starts_with('*')
            && !trimmed.starts_with("//")
            && deltas[idx].0 > 0
        {
            let head = trimmed.split('{').next().unwrap_or("").trim();
            if !head.is_empty() {
                let kind = if head.starts_with('@') {
                    "at-rule"
                } else {
                    "rule"
                };
                let end_line = find_brace_block_end(&deltas, idx);
                out.push(OutlineSymbol {
                    kind: kind.to_string(),
                    name: truncate_utf8_bytes(head, 80),
                    start_line: idx + 1,
                    end_line,
                    signature: None,
                });
            }
        }
        depth += deltas[idx].0 - deltas[idx].1;
        if depth < 0 {
            depth = 0;
        }
    }
    out
}

fn extract_html_attr(tag_text: &str, attr_name: &str) -> Option<String> {
    let lower = tag_text.to_ascii_lowercase();
    let pat = format!("{}=", attr_name);
    let pos = lower.find(&pat)?;
    let rest = tag_text[pos + pat.len()..].trim_start();
    let first = rest.as_bytes().first().copied()?;
    if first == b'"' || first == b'\'' {
        let inner = &rest[1..];
        let end = inner.find(first as char)?;
        let val = inner[..end].trim();
        (!val.is_empty()).then(|| val.to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let val = rest[..end].trim();
        (!val.is_empty()).then(|| val.to_string())
    }
}

fn extract_html_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    const LANDMARKS: &[&str] = &[
        "html", "head", "body", "header", "nav", "main", "section", "article", "aside", "footer",
        "form", "dialog", "template", "script", "style",
    ];
    const VOID_TAGS: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];

    let mut stack: Vec<(String, Option<usize>)> = Vec::new();
    let mut out: Vec<OutlineSymbol> = Vec::new();

    for (idx, &raw) in lines.iter().enumerate() {
        let mut rest = raw;
        while let Some(lt) = rest.find('<') {
            let after_lt = &rest[lt + 1..];
            if after_lt.starts_with("!--") {
                if let Some(end_c) = after_lt.find("-->") {
                    rest = &after_lt[end_c + 3..];
                    continue;
                } else {
                    break;
                }
            }
            if after_lt.starts_with('!') || after_lt.starts_with('?') {
                if let Some(gt) = after_lt.find('>') {
                    rest = &after_lt[gt + 1..];
                    continue;
                } else {
                    break;
                }
            }
            if let Some(close_rest) = after_lt.strip_prefix('/') {
                let Some(gt) = close_rest.find('>') else {
                    break;
                };
                let tag = close_rest[..gt].trim().to_ascii_lowercase();
                if let Some(pos) = stack.iter().rposition(|(t, _)| *t == tag) {
                    let (_, sym_idx) = stack.remove(pos);
                    if let Some(si) = sym_idx {
                        if let Some(sym) = out.get_mut(si) {
                            sym.end_line = idx + 1;
                        }
                    }
                }
                rest = &close_rest[gt + 1..];
                continue;
            }

            let gt_opt = after_lt.find('>');
            let tag_chunk = match gt_opt {
                Some(gt) => &after_lt[..gt],
                None => after_lt,
            };
            let self_closing = tag_chunk.trim_end().ends_with('/');
            let tag_name = tag_chunk
                .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            if !tag_name.is_empty() && tag_name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                let elem_id = extract_html_attr(tag_chunk, "id");
                let is_landmark = LANDMARKS.contains(&tag_name.as_str());
                let sym_idx = if is_landmark || elem_id.is_some() {
                    let label = match elem_id {
                        Some(id) => format!("{}#{}", tag_name, id),
                        None => tag_name.clone(),
                    };
                    let si = out.len();
                    out.push(OutlineSymbol {
                        kind: "element".to_string(),
                        name: truncate_utf8_bytes(&label, 80),
                        start_line: idx + 1,
                        end_line: idx + 1,
                        signature: None,
                    });
                    Some(si)
                } else {
                    None
                };

                if !self_closing && !VOID_TAGS.contains(&tag_name.as_str()) {
                    stack.push((tag_name, sym_idx));
                }
            }

            match gt_opt {
                Some(gt) => rest = &after_lt[gt + 1..],
                None => break,
            }
        }
    }
    out
}

fn extract_markdown_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    let mut fence: Option<&'static str> = None;

    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") {
            if fence == Some("```") {
                fence = None;
            } else if fence.is_none() {
                fence = Some("```");
            }
            continue;
        }
        if trimmed.starts_with("~~~") {
            if fence == Some("~~~") {
                fence = None;
            } else if fence.is_none() {
                fence = Some("~~~");
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &trimmed[hashes..];
            if after.starts_with(' ') || after.starts_with('\t') {
                let title = after.trim().trim_end_matches('#').trim();
                if !title.is_empty() {
                    headings.push((idx + 1, hashes, truncate_utf8_bytes(title, 100)));
                }
            }
        }
    }

    let total = lines.len();
    let mut out = Vec::with_capacity(headings.len());
    for (i, (start_line, level, title)) in headings.iter().enumerate() {
        let next_same_or_higher = headings
            .iter()
            .skip(i + 1)
            .find(|(_, next_lvl, _)| *next_lvl <= *level)
            .map(|(next_line, _, _)| next_line.saturating_sub(1))
            .unwrap_or(total);
        out.push(OutlineSymbol {
            kind: format!("h{}", level),
            name: title.clone(),
            start_line: *start_line,
            end_line: next_same_or_higher.max(*start_line),
            signature: None,
        });
    }
    out
}

fn extract_json_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Container {
        Object,
        Array,
    }
    struct PendingKey {
        sym_idx: usize,
        parent_depth: usize,
    }

    let mut stack: Vec<Container> = Vec::new();
    let mut active_keys: Vec<PendingKey> = Vec::new();
    let mut out: Vec<OutlineSymbol> = Vec::new();

    for (line_idx, &raw) in lines.iter().enumerate() {
        let line_no = line_idx + 1;
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            }
            if b == b'"' {
                let start = i + 1;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
                let end = i.min(bytes.len());
                let lit = String::from_utf8_lossy(&bytes[start..end]).to_string();
                i += 1;

                // Check if followed by ':' -> object property key
                let mut k = i;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < bytes.len()
                    && bytes[k] == b':'
                    && matches!(stack.last(), Some(Container::Object))
                    && stack.len() <= 2
                {
                    // Close any prior sibling key at the same or deeper object depth
                    while let Some(pk) = active_keys.last() {
                        if pk.parent_depth >= stack.len() {
                            let Some(finished) = active_keys.pop() else {
                                break;
                            };
                            if let Some(sym) = out.get_mut(finished.sym_idx) {
                                sym.end_line = line_no.saturating_sub(1).max(sym.start_line);
                            }
                        } else {
                            break;
                        }
                    }
                    let si = out.len();
                    out.push(OutlineSymbol {
                        kind: if stack.len() == 1 {
                            "key".to_string()
                        } else {
                            "subkey".to_string()
                        },
                        name: truncate_utf8_bytes(&lit, 80),
                        start_line: line_no,
                        end_line: line_no,
                        signature: None,
                    });
                    active_keys.push(PendingKey {
                        sym_idx: si,
                        parent_depth: stack.len(),
                    });
                    i = k + 1;
                    continue;
                }
                continue;
            }
            match b {
                b'{' => stack.push(Container::Object),
                b'[' => stack.push(Container::Array),
                b'}' | b']' => {
                    while let Some(pk) = active_keys.last() {
                        if pk.parent_depth >= stack.len() {
                            let Some(finished) = active_keys.pop() else {
                                break;
                            };
                            if let Some(sym) = out.get_mut(finished.sym_idx) {
                                sym.end_line = line_no.max(sym.start_line);
                            }
                        } else {
                            break;
                        }
                    }
                    let _ = stack.pop();
                    if let Some(pk) = active_keys.last() {
                        if pk.parent_depth == stack.len() {
                            if let Some(finished) = active_keys.pop() {
                                if let Some(sym) = out.get_mut(finished.sym_idx) {
                                    sym.end_line = line_no.max(sym.start_line);
                                }
                            }
                        }
                    }
                }
                b',' => {
                    while let Some(pk) = active_keys.last() {
                        if pk.parent_depth == stack.len() {
                            let Some(finished) = active_keys.pop() else {
                                break;
                            };
                            if let Some(sym) = out.get_mut(finished.sym_idx) {
                                sym.end_line = line_no.max(sym.start_line);
                            }
                        } else {
                            break;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    let last_line = lines.len().max(1);
    for pk in active_keys {
        if let Some(sym) = out.get_mut(pk.sym_idx) {
            sym.end_line = last_line.max(sym.start_line);
        }
    }
    out
}

fn extract_yaml_outline(lines: &[&str]) -> Vec<OutlineSymbol> {
    let mut keys: Vec<(usize, usize, String)> = Vec::new();
    for (idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed == "---"
            || trimmed == "..."
            || trimmed.starts_with("- ")
            || trimmed == "-"
        {
            continue;
        }
        let indent = line_indent_spaces(raw);
        if indent > 4 {
            continue;
        }
        if let Some(colon_pos) = trimmed.find(':') {
            let key_raw = trimmed[..colon_pos].trim();
            let after_colon = &trimmed[colon_pos + 1..];
            if !key_raw.is_empty()
                && (after_colon.is_empty()
                    || after_colon.starts_with(' ')
                    || after_colon.starts_with('\t'))
            {
                let unquoted = key_raw.trim_matches(['"', '\'']);
                if !unquoted.is_empty() && !unquoted.contains("://") {
                    keys.push((idx, indent, truncate_utf8_bytes(unquoted, 80)));
                }
            }
        }
    }

    let mut out = Vec::with_capacity(keys.len());
    for (start_idx, base_indent, name) in keys {
        let mut last_line = start_idx + 1;
        for (idx, &raw) in lines.iter().enumerate().skip(start_idx + 1) {
            let t = raw.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if t == "---" || t == "..." {
                break;
            }
            let ind = line_indent_spaces(raw);
            if ind <= base_indent && !(t.starts_with("- ") && ind == base_indent) {
                break;
            }
            last_line = idx + 1;
        }
        out.push(OutlineSymbol {
            kind: if base_indent == 0 {
                "key".to_string()
            } else {
                "subkey".to_string()
            },
            name,
            start_line: start_idx + 1,
            end_line: last_line.max(start_idx + 1),
            signature: None,
        });
    }
    out
}

pub fn is_excluded_bootstrap_dir_name(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "dist-public"
            | ".next"
            | ".vite"
            | "__pycache__"
            | "build"
            | "out"
            | "coverage"
            | ".venv"
            | "venv"
            | "vendor"
            | "release-portable"
            | "release-dist"
            | "release-dist-mac"
            | ".pnpm-store"
            | ".cargo"
            | ".cache"
            | ".turbo"
            | "Pods"
            | "DerivedData"
            | ".gradle"
    )
}

pub fn collect_project_bootstrap_summary(
    guard: &PathGuard,
    workspace_id: String,
    read_only: bool,
) -> Result<ProjectBootstrapResponse, AppError> {
    let root = guard.canonical_root();
    let root_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("workspace")
        .to_string();

    let mut tree = Vec::new();
    let mut tree_truncated = false;
    collect_bootstrap_tree_2level(
        guard,
        root,
        0,
        MAX_BOOTSTRAP_TREE_DEPTH,
        MAX_BOOTSTRAP_TREE_ITEMS,
        &mut tree,
        &mut tree_truncated,
    );

    let git = probe_bootstrap_git_summary_sync(root);
    let manifests = collect_bootstrap_manifests(guard);

    Ok(ProjectBootstrapResponse {
        workspace_id,
        root_name,
        read_only,
        tree_depth: MAX_BOOTSTRAP_TREE_DEPTH,
        tree_truncated,
        tree,
        git,
        manifests,
    })
}

fn collect_bootstrap_tree_2level(
    guard: &PathGuard,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    cap: usize,
    out: &mut Vec<BootstrapTreeEntry>,
    truncated: &mut bool,
) {
    if depth >= max_depth {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if ft.is_dir() && is_excluded_bootstrap_dir_name(&name_str) {
            continue;
        }
        let rel_path = path.strip_prefix(guard.canonical_root()).unwrap_or(&path);
        if guard.is_ignored(rel_path) || guard.validate_read(&path.to_string_lossy()).is_err() {
            continue;
        }
        if out.len() >= cap {
            *truncated = true;
            return;
        }
        let rel_str = rel_display(guard.canonical_root(), &path);
        if ft.is_dir() {
            out.push(BootstrapTreeEntry {
                path: format!("{}/", rel_str.trim_end_matches('/')),
                kind: "dir".to_string(),
            });
            if depth + 1 < max_depth {
                collect_bootstrap_tree_2level(
                    guard,
                    &path,
                    depth + 1,
                    max_depth,
                    cap,
                    out,
                    truncated,
                );
                if *truncated {
                    return;
                }
            }
        } else if ft.is_file() {
            out.push(BootstrapTreeEntry {
                path: rel_str,
                kind: "file".to_string(),
            });
        }
    }
}

fn probe_bootstrap_git_summary_sync(root: &Path) -> BootstrapGitSummary {
    if !root.join(".git").exists() {
        return BootstrapGitSummary {
            is_repo: false,
            branch: None,
            dirty_count: 0,
        };
    }
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v1", "-b"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd.output() else {
        return BootstrapGitSummary {
            is_repo: true,
            branch: None,
            dirty_count: 0,
        };
    };
    if !out.status.success() {
        return BootstrapGitSummary {
            is_repo: true,
            branch: None,
            dirty_count: 0,
        };
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut branch = None;
    let mut dirty_count = 0usize;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let clean = rest
                .split("...")
                .next()
                .unwrap_or(rest)
                .trim()
                .to_string();
            if !clean.is_empty() {
                branch = Some(clean);
            }
        } else if !line.trim().is_empty() {
            dirty_count += 1;
        }
    }
    BootstrapGitSummary {
        is_repo: true,
        branch,
        dirty_count,
    }
}

fn read_bounded_utf8_file(guard: &PathGuard, rel: &str) -> Option<String> {
    let target = guard.validate_read(rel).ok()?;
    let meta = fs::metadata(target.as_path()).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_READ_BYTES {
        return None;
    }
    let bytes = fs::read(target.as_path()).ok()?;
    String::from_utf8(bytes).ok()
}

fn parse_toml_section_kv(content: &str, wanted_sections: &[&str]) -> (Option<String>, Option<String>) {
    let wanted: HashSet<&str> = wanted_sections.iter().copied().collect();
    let mut in_wanted = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;

    for raw in content.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let sec = trimmed[1..trimmed.len() - 1].trim();
            in_wanted = wanted.contains(sec);
            continue;
        }
        if !in_wanted {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.split('#').next().unwrap_or(v).trim();
        let unquoted = val
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .map(str::trim);
        if key == "name" && name.is_none() {
            if let Some(u) = unquoted.filter(|s| !s.is_empty()) {
                name = Some(truncate_utf8_bytes(u, 80));
            }
        } else if key == "version" && version.is_none() {
            if let Some(u) = unquoted.filter(|s| !s.is_empty()) {
                version = Some(truncate_utf8_bytes(u, 48));
            }
        }
    }
    (name, version)
}

fn parse_go_mod_summary(content: &str) -> (Option<String>, Option<String>) {
    let mut module_name = None;
    let mut go_ver = None;
    for raw in content.lines() {
        let line = raw.split("//").next().unwrap_or(raw).trim();
        if let Some(rest) = line.strip_prefix("module ") {
            let m = rest.trim().trim_matches('"');
            if !m.is_empty() && module_name.is_none() {
                module_name = Some(truncate_utf8_bytes(m, 100));
            }
        } else if let Some(rest) = line.strip_prefix("go ") {
            let v = rest.trim();
            if !v.is_empty() && go_ver.is_none() {
                go_ver = Some(truncate_utf8_bytes(v, 32));
            }
        }
    }
    (module_name, go_ver)
}

fn collect_bootstrap_manifests(guard: &PathGuard) -> Vec<ManifestSummary> {
    let mut out = Vec::new();

    if let Some(pkg_raw) = read_bounded_utf8_file(guard, "package.json") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&pkg_raw) {
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8_bytes(s, 80));
            let version = val
                .get("version")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8_bytes(s, 48));
            out.push(ManifestSummary {
                file: "package.json".to_string(),
                name,
                version,
            });
        }
    }

    if let Some(cargo_raw) = read_bounded_utf8_file(guard, "Cargo.toml") {
        let (mut name, mut version) = parse_toml_section_kv(&cargo_raw, &["package"]);
        if version.is_none() || name.is_none() {
            let (ws_name, ws_ver) = parse_toml_section_kv(&cargo_raw, &["workspace.package"]);
            if name.is_none() {
                name = ws_name;
            }
            if version.is_none() {
                version = ws_ver;
            }
        }
        out.push(ManifestSummary {
            file: "Cargo.toml".to_string(),
            name,
            version,
        });
    }

    if let Some(py_raw) = read_bounded_utf8_file(guard, "pyproject.toml") {
        let (name, version) = parse_toml_section_kv(&py_raw, &["project", "tool.poetry"]);
        out.push(ManifestSummary {
            file: "pyproject.toml".to_string(),
            name,
            version,
        });
    }

    if let Some(go_raw) = read_bounded_utf8_file(guard, "go.mod") {
        let (name, version) = parse_go_mod_summary(&go_raw);
        out.push(ManifestSummary {
            file: "go.mod".to_string(),
            name,
            version,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::handler::server::wrapper::Parameters;

    #[test]
    fn outline_extracts_line_intervals_across_all_10_languages() {
        // 1. Rust
        let rs = "pub struct Engine {\n    pub id: u32,\n}\n\npub async fn run_task() -> bool {\n    true\n}\n";
        let rs_syms = extract_outline_symbols(rs, OutlineLang::Rust);
        assert_eq!(rs_syms.len(), 2);
        assert_eq!(rs_syms[0].kind, "struct");
        assert_eq!(rs_syms[0].name, "Engine");
        assert_eq!((rs_syms[0].start_line, rs_syms[0].end_line), (1, 3));
        assert_eq!(rs_syms[1].kind, "fn");
        assert_eq!(rs_syms[1].name, "run_task");
        assert_eq!((rs_syms[1].start_line, rs_syms[1].end_line), (5, 7));

        // 2. TypeScript & 3. JavaScript
        let ts = "export interface User {\n  id: string;\n}\nexport const greet = (u: User) => {\n  return u.id;\n};\n";
        let ts_syms = extract_outline_symbols(ts, OutlineLang::TypeScript);
        assert_eq!(ts_syms.len(), 2);
        assert_eq!(ts_syms[0].name, "User");
        assert_eq!((ts_syms[0].start_line, ts_syms[0].end_line), (1, 3));
        assert_eq!(ts_syms[1].name, "greet");
        assert_eq!((ts_syms[1].start_line, ts_syms[1].end_line), (4, 6));

        let js = "class Worker {\n  start() {\n    return 1;\n  }\n}\n";
        let js_syms = extract_outline_symbols(js, OutlineLang::JavaScript);
        assert!(js_syms.iter().any(|s| s.kind == "class" && s.name == "Worker" && s.end_line == 5));
        assert!(js_syms.iter().any(|s| s.kind == "method" && s.name == "start" && s.start_line == 2 && s.end_line == 4));

        // 4. Python
        let py = "class Store:\n    def load(self):\n        x = 1\n        return x\n\nasync def main():\n    pass\n";
        let py_syms = extract_outline_symbols(py, OutlineLang::Python);
        assert_eq!(py_syms.len(), 3);
        assert_eq!(py_syms[0].name, "Store");
        assert_eq!((py_syms[0].start_line, py_syms[0].end_line), (1, 4));
        assert_eq!(py_syms[1].name, "load");
        assert_eq!((py_syms[1].start_line, py_syms[1].end_line), (2, 4));
        assert_eq!(py_syms[2].name, "main");
        assert_eq!((py_syms[2].start_line, py_syms[2].end_line), (6, 7));

        // 5. Go
        let go_src = "package hub\n\ntype Server struct {\n\tPort int\n}\n\nfunc (s *Server) Start() error {\n\treturn nil\n}\n";
        let go_syms = extract_outline_symbols(go_src, OutlineLang::Go);
        assert_eq!(go_syms.len(), 3);
        assert_eq!(go_syms[1].name, "Server");
        assert_eq!((go_syms[1].start_line, go_syms[1].end_line), (3, 5));
        assert_eq!(go_syms[2].name, "Start");
        assert_eq!((go_syms[2].start_line, go_syms[2].end_line), (7, 9));

        // 6. CSS
        let css = ":root {\n  --bg: #fff;\n}\n@media (min-width: 768px) {\n  .card {\n    padding: 8px;\n  }\n}\n";
        let css_syms = extract_outline_symbols(css, OutlineLang::Css);
        assert!(css_syms.iter().any(|s| s.name == ":root" && s.start_line == 1 && s.end_line == 3));
        assert!(css_syms.iter().any(|s| s.kind == "at-rule" && s.start_line == 4 && s.end_line == 8));

        // 7. HTML
        let html = "<main id=\"app\">\n  <section id=\"hero\">\n    <p>Hi</p>\n  </section>\n</main>\n";
        let html_syms = extract_outline_symbols(html, OutlineLang::Html);
        assert_eq!(html_syms.len(), 2);
        assert_eq!(html_syms[0].name, "main#app");
        assert_eq!((html_syms[0].start_line, html_syms[0].end_line), (1, 5));
        assert_eq!(html_syms[1].name, "section#hero");
        assert_eq!((html_syms[1].start_line, html_syms[1].end_line), (2, 4));

        // 8. Markdown (ignores `#` inside code fences)
        let md = "# Title\nIntro\n```bash\n# not a heading\necho 1\n```\n## Sub A\nText\n## Sub B\nEnd";
        let md_syms = extract_outline_symbols(md, OutlineLang::Markdown);
        assert_eq!(md_syms.len(), 3);
        assert_eq!(md_syms[0].name, "Title");
        assert_eq!((md_syms[0].start_line, md_syms[0].end_line), (1, 10));
        assert_eq!(md_syms[1].name, "Sub A");
        assert_eq!((md_syms[1].start_line, md_syms[1].end_line), (7, 8));
        assert_eq!(md_syms[2].name, "Sub B");
        assert_eq!((md_syms[2].start_line, md_syms[2].end_line), (9, 10));

        // 9. JSON
        let json_src = "{\n  \"name\": \"axon\",\n  \"scripts\": {\n    \"build\": \"tsc\"\n  }\n}";
        let json_syms = extract_outline_symbols(json_src, OutlineLang::Json);
        assert!(json_syms.iter().any(|s| s.kind == "key" && s.name == "name" && s.start_line == 2));
        assert!(json_syms.iter().any(|s| s.kind == "key" && s.name == "scripts" && s.start_line == 3 && s.end_line == 5));
        assert!(json_syms.iter().any(|s| s.kind == "subkey" && s.name == "build"));

        // 10. YAML
        let yaml_src = "name: axon\nservices:\n  web:\n    port: 8080\nversion: 2\n";
        let yaml_syms = extract_outline_symbols(yaml_src, OutlineLang::Yaml);
        assert!(yaml_syms.iter().any(|s| s.kind == "key" && s.name == "name" && s.start_line == 1 && s.end_line == 1));
        assert!(yaml_syms.iter().any(|s| s.kind == "key" && s.name == "services" && s.start_line == 2 && s.end_line == 4));
        assert!(yaml_syms.iter().any(|s| s.kind == "key" && s.name == "version" && s.start_line == 5));
    }

    #[tokio::test]
    async fn code_outline_enforces_path_guard_20_file_cap_and_8800_byte_head_tail_budget() {
        let ws = tempfile::tempdir().unwrap();
        let mut huge_rs = String::new();
        for i in 0..260 {
            huge_rs.push_str(&format!(
                "pub fn very_descriptive_symbol_handler_number_{:03}(arg_alpha: usize, arg_beta: &str) -> usize {{\n    arg_alpha + {}\n}}\n",
                i, i
            ));
        }
        for f_idx in 0..5 {
            std::fs::write(ws.path().join(format!("mod_{}.rs", f_idx)), &huge_rs).unwrap();
        }
        std::fs::write(ws.path().join(".env"), "SECRET=1").unwrap();

        let svc = AxonMcpService::new_for_test(ws.path());

        // 1. > 20 files rejected
        let over_20: Vec<String> = (0..21).map(|i| format!("f_{}.rs", i)).collect();
        let res_many = svc
            .code_outline(Parameters(CodeOutlineArgs {
                path: None,
                paths: Some(over_20),
                max_symbols_per_file: None,
            }))
            .await
            .unwrap();
        assert_eq!(res_many.is_error, Some(true));

        // 2. PathGuard escape & ignored .env rejected
        for bad in ["../outside.rs", ".env"] {
            let res_bad = svc
                .code_outline(Parameters(CodeOutlineArgs {
                    path: Some(bad.to_string()),
                    paths: None,
                    max_symbols_per_file: None,
                }))
                .await
                .unwrap();
            assert_eq!(res_bad.is_error, Some(true), "must reject {}", bad);
        }

        // 3. Large multi-file outline strictly capped <= 8,800 bytes with Head-Tail preservation
        let paths: Vec<String> = (0..5).map(|i| format!("mod_{}.rs", i)).collect();
        let res_ok = svc
            .code_outline(Parameters(CodeOutlineArgs {
                path: None,
                paths: Some(paths),
                max_symbols_per_file: Some(200),
            }))
            .await
            .unwrap();
        assert_ne!(res_ok.is_error, Some(true));
        let text = &res_ok.content[0].as_text().unwrap().text;
        assert!(
            text.len() <= MAX_OUTLINE_OUTPUT_BYTES,
            "code_outline output {} bytes exceeded 8,800 byte cap",
            text.len()
        );
        let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["truncated"], true);
        let syms0 = parsed["files"][0]["symbols"].as_array().unwrap();
        assert!(!syms0.is_empty());
        // Head-Tail check: first symbol is 000, last symbol is 259
        assert_eq!(
            syms0.first().unwrap()["name"],
            "very_descriptive_symbol_handler_number_000"
        );
        assert_eq!(
            syms0.last().unwrap()["name"],
            "very_descriptive_symbol_handler_number_259"
        );
    }

    #[tokio::test]
    async fn project_bootstrap_returns_bounded_2level_tree_and_manifest_meta_without_file_bodies() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"axon-demo","version":"1.2.3","private_secret_body":"DO_NOT_LEAK_PACKAGE_BODY"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"axon-rust\"\nversion = \"2.4.0\"\ndescription = \"DO_NOT_LEAK_CARGO_BODY\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = \"axon-py\"\nversion = \"0.9.1\"\n",
        )
        .unwrap();
        std::fs::write(root.join("go.mod"), "module example.com/axon\n\ngo 1.24\n").unwrap();
        std::fs::write(root.join(".env"), "API_KEY=TOP_SECRET_ENV").unwrap();

        // Excluded directories and depth-3 files must never appear
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::create_dir_all(root.join("src/deep/level3")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}").unwrap();
        std::fs::write(root.join("src/deep/mod.rs"), "pub fn d2() {}").unwrap();
        std::fs::write(root.join("src/deep/level3/hidden_d3.rs"), "pub fn d3() {}").unwrap();

        // Create > 50 files to verify the 50-item cap
        for i in 0..55 {
            std::fs::write(root.join(format!("item_{:02}.txt", i)), "BODY_MUST_NOT_APPEAR").unwrap();
        }

        let svc = AxonMcpService::new_for_test(root);
        let res = svc
            .project_bootstrap(Parameters(ProjectBootstrapArgs {
                workspace_root: None,
            }))
            .await
            .unwrap();
        assert_ne!(res.is_error, Some(true));
        let text = &res.content[0].as_text().unwrap().text;
        assert!(!text.contains("DO_NOT_LEAK_PACKAGE_BODY"));
        assert!(!text.contains("DO_NOT_LEAK_CARGO_BODY"));
        assert!(!text.contains("BODY_MUST_NOT_APPEAR"));
        assert!(!text.contains("TOP_SECRET_ENV"));
        assert!(!text.contains("node_modules"));
        assert!(!text.contains("hidden_d3.rs"));

        let parsed: ProjectBootstrapResponse = serde_json::from_str(text).unwrap();
        assert!(parsed.tree_truncated);
        assert_eq!(parsed.tree.len(), MAX_BOOTSTRAP_TREE_ITEMS);
        assert!(!parsed.tree.iter().any(|e| e.path.contains(".env")));
        assert_eq!(parsed.manifests.len(), 4);
        assert_eq!(
            parsed.manifests[0],
            ManifestSummary {
                file: "package.json".into(),
                name: Some("axon-demo".into()),
                version: Some("1.2.3".into()),
            }
        );
        assert_eq!(
            parsed.manifests[1],
            ManifestSummary {
                file: "Cargo.toml".into(),
                name: Some("axon-rust".into()),
                version: Some("2.4.0".into()),
            }
        );
        assert_eq!(
            parsed.manifests[2],
            ManifestSummary {
                file: "pyproject.toml".into(),
                name: Some("axon-py".into()),
                version: Some("0.9.1".into()),
            }
        );
        assert_eq!(
            parsed.manifests[3],
            ManifestSummary {
                file: "go.mod".into(),
                name: Some("example.com/axon".into()),
                version: Some("1.24".into()),
            }
        );
    }
}
