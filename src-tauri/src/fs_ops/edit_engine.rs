use crate::fs_ops::codec::{read_text_lossless, write_text_atomic_lossless};
use crate::security::path_guard::CanonicalPath;
use crate::AppError;
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use strsim::normalized_levenshtein;

pub const DEFAULT_MAX_LINE_BYTES: usize = 20 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditHunk {
    pub old_string: String,
    pub new_string: String,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditOutcome {
    pub diff: String,
    pub new_etag: String,
    pub matcher_used: String,
    pub applied: bool,
}

pub struct EditEngine;

impl EditEngine {
    pub fn preview_and_apply(
        path: &CanonicalPath,
        old_string: &str,
        new_string: &str,
        expected_etag: Option<&str>,
        dry_run: bool,
    ) -> Result<EditOutcome, AppError> {
        Self::preview_and_apply_opts(path, old_string, new_string, expected_etag, dry_run, false)
    }

    pub fn preview_and_apply_opts(
        path: &CanonicalPath,
        old_string: &str,
        new_string: &str,
        expected_etag: Option<&str>,
        dry_run: bool,
        replace_all: bool,
    ) -> Result<EditOutcome, AppError> {
        let hunk = EditHunk {
            old_string: old_string.to_string(),
            new_string: new_string.to_string(),
            replace_all,
        };
        Self::preview_and_apply_hunks(path, &[hunk], expected_etag, dry_run)
    }

    /// Atomically applies one or more sequential hunks in memory using the 9-tier fuzzy engine
    /// (modeled on `@modelcontextprotocol/server-filesystem` & `rust-mcp-filesystem` multi-edit),
    /// generating a single unified diff and committing once losslessly.
    pub fn preview_and_apply_hunks(
        path: &CanonicalPath,
        hunks: &[EditHunk],
        expected_etag: Option<&str>,
        dry_run: bool,
    ) -> Result<EditOutcome, AppError> {
        if hunks.is_empty() {
            return Err(AppError::Mcp("edits list must not be empty".into()));
        }
        for (idx, h) in hunks.iter().enumerate() {
            if h.old_string.is_empty() {
                return Err(AppError::Mcp(format!(
                    "edit hunk #{} old_string must not be empty",
                    idx + 1
                )));
            }
        }
        let decoded = read_text_lossless(path, DEFAULT_MAX_LINE_BYTES)
            .map_err(|e| AppError::Io(e.to_string()))?;

        if let Some(exp) = expected_etag {
            if exp != decoded.etag {
                return Err(AppError::State(format!(
                    "ETag mismatch: expected {}, actual {}",
                    exp, decoded.etag
                )));
            }
        }

        let mut working = decoded.text.clone();
        let mut matchers = Vec::with_capacity(hunks.len());
        for (idx, h) in hunks.iter().enumerate() {
            let norm_old = h.old_string.replace("\r\n", "\n");
            let norm_new = h.new_string.replace("\r\n", "\n");
            let (next_text, matcher) =
                apply_9_tier_replacer(&working, &norm_old, &norm_new, h.replace_all).map_err(
                    |e| {
                        if hunks.len() > 1 {
                            AppError::Mcp(format!("edit hunk #{} failed: {}", idx + 1, e))
                        } else {
                            e
                        }
                    },
                )?;
            working = next_text;
            if !matchers.contains(&matcher) {
                matchers.push(matcher);
            }
        }
        let matcher_used = matchers.join("+");

        let diff = TextDiff::from_lines(&decoded.text, &working)
            .unified_diff()
            .context_radius(3)
            .header("before", "after")
            .to_string();

        if dry_run {
            return Ok(EditOutcome {
                diff,
                new_etag: decoded.etag,
                matcher_used,
                applied: false,
            });
        }

        let new_etag = write_text_atomic_lossless(
            path,
            &working,
            decoded.encoding,
            decoded.line_ending,
            Some(&decoded.etag),
        )
        .map_err(|e| AppError::Io(e.to_string()))?;

        Ok(EditOutcome {
            diff,
            new_etag,
            matcher_used,
            applied: true,
        })
    }
}

type CandidateFinder = fn(&str, &str) -> Vec<String>;

fn apply_9_tier_replacer(
    content: &str,
    find: &str,
    replace: &str,
    replace_all: bool,
) -> Result<(String, String), AppError> {
    let tiers: [(&str, CandidateFinder); 9] = [
        ("SimpleReplacer", simple_replacer),
        ("LineTrimmedReplacer", line_trimmed_replacer),
        ("BlockAnchorReplacer", block_anchor_replacer),
        ("WhitespaceNormalizedReplacer", whitespace_normalized_replacer),
        ("IndentationFlexibleReplacer", indentation_flexible_replacer),
        ("EscapeNormalizedReplacer", escape_normalized_replacer),
        ("TrimmedBoundaryReplacer", trimmed_boundary_replacer),
        ("ContextAwareReplacer", context_aware_replacer),
        ("MultiOccurrenceReplacer", multi_occurrence_replacer),
    ];

    let mut ambiguous = false;

    for (name, finder) in tiers {
        let candidates = finder(content, find);
        for candidate in candidates {
            if candidate.is_empty() {
                continue;
            }
            let Some(first_idx) = content.find(&candidate) else {
                continue;
            };
            if replace_all {
                return Ok((content.replace(&candidate, replace), name.to_string()));
            }
            let last_idx = content.rfind(&candidate).unwrap_or(first_idx);
            if first_idx != last_idx {
                ambiguous = true;
                continue;
            }
            let mut out = String::with_capacity(content.len() + replace.len());
            out.push_str(&content[..first_idx]);
            out.push_str(replace);
            out.push_str(&content[first_idx + candidate.len()..]);
            return Ok((out, name.to_string()));
        }
    }

    if ambiguous {
        Err(AppError::Mcp(
            "Found multiple matches for old_string; provide more surrounding context or set replace_all=true".into(),
        ))
    } else {
        Err(AppError::Mcp(
            "old_string not found in file after 9-tier fuzzy matching".into(),
        ))
    }
}

// Tier 1: Exact substring
fn simple_replacer(_content: &str, find: &str) -> Vec<String> {
    vec![find.to_string()]
}

// Tier 2: Line-trimmed comparison
fn line_trimmed_replacer(content: &str, find: &str) -> Vec<String> {
    let orig_lines: Vec<&str> = content.split('\n').collect();
    let mut search_lines: Vec<&str> = find.split('\n').collect();
    if search_lines.last() == Some(&"") {
        search_lines.pop();
    }
    if search_lines.is_empty() || search_lines.len() > orig_lines.len() {
        return vec![];
    }

    let mut out = Vec::new();
    for i in 0..=(orig_lines.len() - search_lines.len()) {
        let all_match = (0..search_lines.len())
            .all(|j| orig_lines[i + j].trim() == search_lines[j].trim());
        if all_match {
            out.push(slice_lines(content, &orig_lines, i, search_lines.len()));
        }
    }
    out
}

// Tier 3: First/last line anchor + Levenshtein similarity on middle lines
fn block_anchor_replacer(content: &str, find: &str) -> Vec<String> {
    let orig_lines: Vec<&str> = content.split('\n').collect();
    let mut search_lines: Vec<&str> = find.split('\n').collect();
    if search_lines.last() == Some(&"") {
        search_lines.pop();
    }
    if search_lines.len() < 3 || orig_lines.len() < 3 {
        return vec![];
    }
    let first_line = search_lines[0].trim();
    let last_line = search_lines[search_lines.len() - 1].trim();

    let max_span = search_lines.len().saturating_mul(3).max(8);
    let mut anchors: Vec<(usize, usize)> = Vec::new();
    for i in 0..orig_lines.len() {
        if orig_lines[i].trim() != first_line {
            continue;
        }
        let end_bound = (i + max_span).min(orig_lines.len());
        let mut matched_for_i = 0usize;
        for j in (i + 2)..end_bound {
            if orig_lines[j].trim() == last_line {
                anchors.push((i, j));
                matched_for_i += 1;
                if matched_for_i >= 6 {
                    break;
                }
            }
        }
    }
    if anchors.is_empty() {
        return vec![];
    }

    let threshold = 0.35;
    let mut best: Option<(f64, usize, usize)> = None;

    for (start, end) in anchors {
        let actual_len = end - start + 1;
        let search_len = search_lines.len();
        let mid_check = (actual_len.saturating_sub(2)).min(search_len.saturating_sub(2));
        let sim = if mid_check == 0 {
            1.0
        } else {
            let sum: f64 = (1..=mid_check)
                .map(|k| {
                    normalized_levenshtein(orig_lines[start + k].trim(), search_lines[k].trim())
                })
                .sum();
            sum / (mid_check as f64)
        };
        let len_penalty = (actual_len as isize - search_len as isize).unsigned_abs() as f64 * 0.01;
        let score = sim - len_penalty;
        if sim >= threshold && best.map_or(true, |(b_score, _, _)| score > b_score) {
            best = Some((score, start, end));
        }
    }

    match best {
        Some((_, start, end)) => vec![slice_lines(content, &orig_lines, start, end - start + 1)],
        None => vec![],
    }
}

// Tier 4: Collapsed whitespace comparison
fn whitespace_normalized_replacer(content: &str, find: &str) -> Vec<String> {
    let normalize_ws = |s: &str| -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let norm_find = normalize_ws(find);
    let orig_lines: Vec<&str> = content.split('\n').collect();
    let mut search_lines: Vec<&str> = find.split('\n').collect();
    if search_lines.last() == Some(&"") {
        search_lines.pop();
    }
    if search_lines.is_empty() {
        return vec![];
    }

    let mut out = Vec::new();
    if search_lines.len() == 1 {
        for line in &orig_lines {
            if normalize_ws(line) == norm_find {
                out.push((*line).to_string());
            }
        }
    } else if search_lines.len() <= orig_lines.len() {
        for i in 0..=(orig_lines.len() - search_lines.len()) {
            let block = orig_lines[i..i + search_lines.len()].join("\n");
            if normalize_ws(&block) == norm_find {
                out.push(block);
            }
        }
    }
    out
}

// Tier 5: Indentation-flexible comparison (dedented blocks)
fn indentation_flexible_replacer(content: &str, find: &str) -> Vec<String> {
    let dedent = |s: &str| -> String {
        let lines: Vec<&str> = s.split('\n').collect();
        let min_indent = lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        lines
            .iter()
            .map(|l| {
                if l.len() >= min_indent && l.is_char_boundary(min_indent) {
                    &l[min_indent..]
                } else {
                    l.trim_start()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let norm_find = dedent(find);
    let orig_lines: Vec<&str> = content.split('\n').collect();
    let search_lines: Vec<&str> = find.split('\n').collect();
    if search_lines.is_empty() || search_lines.len() > orig_lines.len() {
        return vec![];
    }

    let mut out = Vec::new();
    for i in 0..=(orig_lines.len() - search_lines.len()) {
        let block = orig_lines[i..i + search_lines.len()].join("\n");
        if dedent(&block) == norm_find {
            out.push(block);
        }
    }
    out
}

// Tier 6: Unescaped literal escape sequences (\n, \t, \", \\) in single pass
fn escape_normalized_replacer(content: &str, find: &str) -> Vec<String> {
    let mut unescaped = String::with_capacity(find.len());
    let mut chars = find.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => unescaped.push('\n'),
                Some('t') => unescaped.push('\t'),
                Some('r') => unescaped.push('\r'),
                Some('"') => unescaped.push('"'),
                Some('\'') => unescaped.push('\''),
                Some('\\') => unescaped.push('\\'),
                Some(other) => {
                    unescaped.push('\\');
                    unescaped.push(other);
                }
                None => unescaped.push('\\'),
            }
        } else {
            unescaped.push(c);
        }
    }
    let mut out = Vec::new();
    if unescaped != find && content.contains(&unescaped) {
        out.push(unescaped);
    }
    out
}

// Tier 7: Trimmed outer boundary
fn trimmed_boundary_replacer(content: &str, find: &str) -> Vec<String> {
    let trimmed = find.trim();
    if trimmed == find || trimmed.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    if content.contains(trimmed) {
        out.push(trimmed.to_string());
    }
    out
}

// Tier 8: Context-aware anchor with >= 50% middle line similarity
fn context_aware_replacer(content: &str, find: &str) -> Vec<String> {
    let mut search_lines: Vec<&str> = find.split('\n').collect();
    if search_lines.last() == Some(&"") {
        search_lines.pop();
    }
    if search_lines.len() < 3 {
        return vec![];
    }
    let orig_lines: Vec<&str> = content.split('\n').collect();
    if search_lines.len() > orig_lines.len() {
        return vec![];
    }
    let first = search_lines[0].trim();
    let last = search_lines[search_lines.len() - 1].trim();

    let mut out = Vec::new();
    for i in 0..=(orig_lines.len() - search_lines.len()) {
        if orig_lines[i].trim() != first || orig_lines[i + search_lines.len() - 1].trim() != last {
            continue;
        }
        let mut non_empty = 0usize;
        let mut matched = 0usize;
        for k in 1..(search_lines.len() - 1) {
            let a = orig_lines[i + k].trim();
            let b = search_lines[k].trim();
            if !a.is_empty() || !b.is_empty() {
                non_empty += 1;
                if a == b || normalized_levenshtein(a, b) >= 0.75 {
                    matched += 1;
                }
            }
        }
        if non_empty == 0 || (matched as f64 / non_empty as f64) >= 0.5 {
            out.push(slice_lines(content, &orig_lines, i, search_lines.len()));
        }
    }
    out
}

// Tier 9: Multi-occurrence exact fallback
fn multi_occurrence_replacer(content: &str, find: &str) -> Vec<String> {
    let mut out = Vec::new();
    if content.contains(find) {
        out.push(find.to_string());
    }
    out
}

fn slice_lines(_content: &str, lines: &[&str], start: usize, len: usize) -> String {
    lines[start..start + len].join("\n")
}
