use crate::security::path_guard::PathGuard;
use crate::AppError;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub rel_path: String,
    pub size: u64,
    pub modified_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOutcome {
    pub matches_text: String,
    pub match_count: usize,
    pub truncated: bool,
}

pub struct SearchEngine;

impl SearchEngine {
    pub fn find_files(
        guard: &PathGuard,
        pattern: Option<&str>,
        limit: usize,
    ) -> Result<Vec<FileEntry>, AppError> {
        let root = guard.canonical_root();
        let max_items = limit.clamp(1, 2000);
        let pat_lower = pattern.map(|p| p.trim().to_ascii_lowercase());

        let mut results: Vec<FileEntry> = Vec::new();
        let walker = WalkBuilder::new(root)
            .hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .filter_entry(|ent| ent.file_name() != ".git")
            .build();

        for dent in walker.flatten() {
            if !dent.file_type().map_or(false, |ft| ft.is_file()) {
                continue;
            }
            let rel = match dent.path().strip_prefix(root) {
                Ok(r) => r,
                Err(_) => continue,
            };
            if guard.is_ignored(rel) {
                continue;
            }
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if let Some(ref pat) = pat_lower {
                if !pat.is_empty() && pat != "*" && pat != "**/*" && !glob_match(pat, &rel_str.to_ascii_lowercase()) {
                    continue;
                }
            }
            let meta = match dent.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let modified_unix = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            results.push(FileEntry {
                rel_path: rel_str,
                size: meta.len(),
                modified_unix,
            });
        }

        results.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix).then_with(|| a.rel_path.cmp(&b.rel_path)));
        results.truncate(max_items);
        Ok(results)
    }

    pub fn search_text(
        guard: &PathGuard,
        query: &str,
        include_glob: Option<&str>,
        is_regex: bool,
        context_lines: usize,
        files_only: bool,
    ) -> Result<SearchOutcome, AppError> {
        if query.is_empty() {
            return Err(AppError::Mcp("search query must not be empty".into()));
        }

        let matcher = RegexMatcherBuilder::new()
            .fixed_strings(!is_regex)
            .case_smart(true)
            .build(query)
            .map_err(|e| AppError::Mcp(format!("invalid search pattern: {}", e)))?;

        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(b'\x00'))
            .line_number(true)
            .before_context(context_lines.min(5))
            .after_context(context_lines.min(5))
            .build();

        let root = guard.canonical_root();
        let include_lower = include_glob.map(|g| g.trim().to_ascii_lowercase());
        let max_matches = 300usize;
        let max_chars = 80_000usize;

        let mut lines_out: Vec<String> = Vec::new();
        let mut match_count = 0usize;
        let mut total_chars = 0usize;
        let mut truncated = false;

        let walker = WalkBuilder::new(root)
            .hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .filter_entry(|ent| ent.file_name() != ".git")
            .build();

        for dent in walker.flatten() {
            if match_count >= max_matches || total_chars >= max_chars {
                truncated = true;
                break;
            }
            if !dent.file_type().map_or(false, |ft| ft.is_file()) {
                continue;
            }
            let rel = match dent.path().strip_prefix(root) {
                Ok(r) => r,
                Err(_) => continue,
            };
            if guard.is_ignored(rel) {
                continue;
            }
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if let Some(ref inc) = include_lower {
                if !inc.is_empty() && inc != "*" && inc != "**/*" && !glob_match(inc, &rel_str.to_ascii_lowercase()) {
                    continue;
                }
            }
            if let Ok(meta) = dent.metadata() {
                if meta.len() > 4 * 1024 * 1024 {
                    continue;
                }
            }

            let mut file_hit = false;
            let mut local_lines: Vec<String> = Vec::new();

            let _ = searcher.search_path(
                &matcher,
                dent.path(),
                UTF8(|lnum, line| {
                    if line.len() > 4096 {
                        return Ok(true);
                    }
                    file_hit = true;
                    if files_only {
                        return Ok(false);
                    }
                    let clean = line.trim_end_matches(&['\r', '\n'][..]);
                    let clipped: String = clean.chars().take(300).collect();
                    local_lines.push(format!("{}:{}: {}", rel_str, lnum, clipped));
                    Ok(local_lines.len() + match_count < max_matches)
                }),
            );

            if file_hit {
                if files_only {
                    match_count += 1;
                    total_chars += rel_str.len() + 1;
                    lines_out.push(rel_str);
                } else {
                    for l in local_lines {
                        if match_count >= max_matches || total_chars >= max_chars {
                            truncated = true;
                            break;
                        }
                        match_count += 1;
                        total_chars += l.len() + 1;
                        lines_out.push(l);
                    }
                }
            }
        }

        Ok(SearchOutcome {
            matches_text: lines_out.join("\n"),
            match_count,
            truncated,
        })
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p_norm = pattern.replace("**/", "*");
    let file_name = Path::new(text)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(text);
    wildcard_match(&p_norm, text) || (!pattern.contains('/') && wildcard_match(&p_norm, file_name))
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
