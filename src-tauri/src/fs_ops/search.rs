use crate::security::path_guard::PathGuard;
use crate::AppError;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DEFAULT_WALK_TIMEOUT: Duration = Duration::from_secs(12);
pub const DEFAULT_WALK_MAX_DIRS: usize = 20_000;
pub const DEFAULT_WALK_MAX_FILES: usize = 100_000;

pub const TRUNCATE_REASON_MAX_ITEMS: &str = "max_items";
pub const TRUNCATE_REASON_WALK_TIMEOUT: &str = "walk_timeout";
pub const TRUNCATE_REASON_WALK_MAX_DIRS: &str = "walk_max_dirs";
pub const TRUNCATE_REASON_WALK_MAX_FILES: &str = "walk_max_files";
pub const TRUNCATE_REASON_CANCELLED: &str = "cancelled";

#[derive(Debug, Clone)]
pub struct WalkBudget {
    pub timeout: Duration,
    pub max_dirs: usize,
    pub max_files: usize,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for WalkBudget {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_WALK_TIMEOUT,
            max_dirs: DEFAULT_WALK_MAX_DIRS,
            max_files: DEFAULT_WALK_MAX_FILES,
            cancel: None,
        }
    }
}

impl WalkBudget {
    pub fn with_cancel(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel: Some(cancel),
            ..Self::default()
        }
    }
}

struct WalkBudgetTracker<'a> {
    budget: &'a WalkBudget,
    started_at: Instant,
    scanned_dirs: usize,
    scanned_files: usize,
}

impl<'a> WalkBudgetTracker<'a> {
    fn new(budget: &'a WalkBudget) -> Self {
        Self {
            budget,
            started_at: Instant::now(),
            scanned_dirs: 0,
            scanned_files: 0,
        }
    }

    fn check_cancelled_or_timeout(&self) -> Option<&'static str> {
        if self
            .budget
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
        {
            return Some(TRUNCATE_REASON_CANCELLED);
        }
        if self.started_at.elapsed() >= self.budget.timeout {
            return Some(TRUNCATE_REASON_WALK_TIMEOUT);
        }
        None
    }

    fn record_dir(&mut self) -> Option<&'static str> {
        self.scanned_dirs = self.scanned_dirs.saturating_add(1);
        if self.scanned_dirs > self.budget.max_dirs {
            return Some(TRUNCATE_REASON_WALK_MAX_DIRS);
        }
        None
    }

    fn record_file(&mut self) -> Option<&'static str> {
        self.scanned_files = self.scanned_files.saturating_add(1);
        if self.scanned_files > self.budget.max_files {
            return Some(TRUNCATE_REASON_WALK_MAX_FILES);
        }
        None
    }
}

fn should_descend_dir(ent: &ignore::DirEntry) -> bool {
    if ent.depth() == 0 {
        return true;
    }
    if !ent.file_type().is_some_and(|ft| ft.is_dir()) {
        return true;
    }
    let name = ent.file_name().to_string_lossy();
    !matches!(
        name.as_ref(),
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

fn build_workspace_walker(root: &Path) -> ignore::Walk {
    WalkBuilder::new(root)
        .hidden(false)
        .ignore(true)
        .git_ignore(true)
        .require_git(false)
        .parents(false)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(should_descend_dir)
        .build()
}

struct ContextSearchSink<'a> {
    rel_str: &'a str,
    files_only: bool,
    remaining_budget: usize,
    file_hit: bool,
    local_lines: Vec<String>,
}

impl<'a> Sink for ContextSearchSink<'a> {
    type Error = io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.file_hit = true;
        if self.files_only {
            return Ok(false);
        }
        let raw = String::from_utf8_lossy(mat.bytes());
        if raw.len() > 4096 {
            return Ok(true);
        }
        let lnum = mat.line_number().unwrap_or(0);
        let clean = raw.trim_end_matches(&['\r', '\n'][..]);
        let clipped: String = clean.chars().take(300).collect();
        self.local_lines
            .push(format!("{}:{}: {}", self.rel_str, lnum, clipped));
        Ok(self.local_lines.len() < self.remaining_budget)
    }

    fn context(
        &mut self,
        _searcher: &Searcher,
        ctx: &SinkContext<'_>,
    ) -> Result<bool, Self::Error> {
        if self.files_only {
            return Ok(false);
        }
        let raw = String::from_utf8_lossy(ctx.bytes());
        if raw.len() > 4096 {
            return Ok(true);
        }
        let lnum = ctx.line_number().unwrap_or(0);
        let clean = raw.trim_end_matches(&['\r', '\n'][..]);
        let clipped: String = clean.chars().take(300).collect();
        self.local_lines
            .push(format!("{}:{}- {}", self.rel_str, lnum, clipped));
        Ok(self.local_lines.len() < self.remaining_budget)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub rel_path: String,
    pub size: u64,
    pub modified_unix: u64,
}

/// 排序契约 wrapper：`a > b` 表示 `a` 排在更前面（`modified_unix` 降序，`rel_path` 升序）。
/// 配合 `BinaryHeap<Reverse<BestFirstFile>>` 形成有界最小堆，堆顶始终为当前保留集合中排名最靠后的项。
#[derive(Debug, Clone, PartialEq, Eq)]
struct BestFirstFile(FileEntry);

impl Ord for BestFirstFile {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .modified_unix
            .cmp(&other.0.modified_unix)
            .then_with(|| other.0.rel_path.cmp(&self.0.rel_path))
    }
}

impl PartialOrd for BestFirstFile {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindFilesOutcome {
    pub files: Vec<FileEntry>,
    pub truncated: bool,
    pub truncated_reason: Option<String>,
    pub scanned_files: usize,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOutcome {
    pub matches_text: String,
    pub match_count: usize,
    pub truncated: bool,
    pub truncated_reason: Option<String>,
    pub scanned_files: usize,
    pub complete: bool,
}

pub struct SearchEngine;

impl SearchEngine {
    pub fn find_files(
        guard: &PathGuard,
        pattern: Option<&str>,
        limit: usize,
    ) -> Result<Vec<FileEntry>, AppError> {
        Ok(Self::find_files_with_budget(guard, pattern, limit, &WalkBudget::default())?.files)
    }

    pub fn find_files_with_budget(
        guard: &PathGuard,
        pattern: Option<&str>,
        limit: usize,
        budget: &WalkBudget,
    ) -> Result<FindFilesOutcome, AppError> {
        let root = guard.canonical_root();
        let max_items = limit.clamp(1, 2000);
        let pat_lower = pattern.map(|p| p.trim().to_ascii_lowercase());

        let mut heap: BinaryHeap<Reverse<BestFirstFile>> = BinaryHeap::with_capacity(max_items);
        let mut overflowed_max_items = false;
        let mut stop_reason: Option<&'static str> = None;
        let mut tracker = WalkBudgetTracker::new(budget);

        let walker = build_workspace_walker(root);

        for dent in walker.flatten() {
            if let Some(reason) = tracker.check_cancelled_or_timeout() {
                stop_reason = Some(reason);
                break;
            }
            let Some(ft) = dent.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if dent.depth() > 0 {
                    if let Some(reason) = tracker.record_dir() {
                        stop_reason = Some(reason);
                        break;
                    }
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            if let Some(reason) = tracker.record_file() {
                stop_reason = Some(reason);
                break;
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
                if !pat.is_empty()
                    && pat != "*"
                    && pat != "**/*"
                    && !glob_match(pat, &rel_str.to_ascii_lowercase())
                {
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
            let candidate = BestFirstFile(FileEntry {
                rel_path: rel_str,
                size: meta.len(),
                modified_unix,
            });
            if heap.len() < max_items {
                heap.push(Reverse(candidate));
            } else {
                overflowed_max_items = true;
                if let Some(worst) = heap.peek() {
                    if candidate > worst.0 {
                        heap.pop();
                        heap.push(Reverse(candidate));
                    }
                }
            }
        }

        let mut files: Vec<FileEntry> = heap.into_iter().map(|Reverse(item)| item.0).collect();
        files.sort_by(|a, b| {
            b.modified_unix
                .cmp(&a.modified_unix)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });

        let complete = stop_reason.is_none();
        let (truncated, truncated_reason) = if let Some(reason) = stop_reason {
            (true, Some(reason.to_string()))
        } else if overflowed_max_items {
            (true, Some(TRUNCATE_REASON_MAX_ITEMS.to_string()))
        } else {
            (false, None)
        };

        Ok(FindFilesOutcome {
            files,
            truncated,
            truncated_reason,
            scanned_files: tracker.scanned_files.min(budget.max_files),
            complete,
        })
    }

    pub fn search_text(
        guard: &PathGuard,
        query: &str,
        include_glob: Option<&str>,
        is_regex: bool,
        context_lines: usize,
        files_only: bool,
    ) -> Result<SearchOutcome, AppError> {
        Self::search_text_bounded(
            guard,
            query,
            include_glob,
            is_regex,
            context_lines,
            files_only,
            300,
        )
    }

    pub fn search_text_bounded(
        guard: &PathGuard,
        query: &str,
        include_glob: Option<&str>,
        is_regex: bool,
        context_lines: usize,
        files_only: bool,
        max_matches_limit: usize,
    ) -> Result<SearchOutcome, AppError> {
        Self::search_text_with_budget(
            guard,
            query,
            include_glob,
            is_regex,
            context_lines,
            files_only,
            max_matches_limit,
            &WalkBudget::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn search_text_with_budget(
        guard: &PathGuard,
        query: &str,
        include_glob: Option<&str>,
        is_regex: bool,
        context_lines: usize,
        files_only: bool,
        max_matches_limit: usize,
        budget: &WalkBudget,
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
        let max_matches = max_matches_limit.clamp(1, 500);
        let max_chars = 80_000usize;

        let mut lines_out: Vec<String> = Vec::new();
        let mut match_count = 0usize;
        let mut total_chars = 0usize;
        let mut stop_reason: Option<&'static str> = None;
        let mut tracker = WalkBudgetTracker::new(budget);

        let walker = build_workspace_walker(root);

        for dent in walker.flatten() {
            if let Some(reason) = tracker.check_cancelled_or_timeout() {
                stop_reason = Some(reason);
                break;
            }
            if match_count >= max_matches || total_chars >= max_chars {
                stop_reason = Some(TRUNCATE_REASON_MAX_ITEMS);
                break;
            }
            let Some(ft) = dent.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if dent.depth() > 0 {
                    if let Some(reason) = tracker.record_dir() {
                        stop_reason = Some(reason);
                        break;
                    }
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            if let Some(reason) = tracker.record_file() {
                stop_reason = Some(reason);
                break;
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
                if !inc.is_empty()
                    && inc != "*"
                    && inc != "**/*"
                    && !glob_match(inc, &rel_str.to_ascii_lowercase())
                {
                    continue;
                }
            }
            if let Ok(meta) = dent.metadata() {
                if meta.len() > 4 * 1024 * 1024 {
                    continue;
                }
            }

            let mut sink = ContextSearchSink {
                rel_str: &rel_str,
                files_only,
                remaining_budget: max_matches.saturating_sub(match_count).max(1),
                file_hit: false,
                local_lines: Vec::new(),
            };

            let _ = searcher.search_path(&matcher, dent.path(), &mut sink);
            let file_hit = sink.file_hit;
            let local_lines = sink.local_lines;

            if file_hit {
                if files_only {
                    match_count += 1;
                    total_chars += rel_str.len() + 1;
                    lines_out.push(rel_str);
                } else {
                    for l in local_lines {
                        if match_count >= max_matches || total_chars >= max_chars {
                            stop_reason = Some(TRUNCATE_REASON_MAX_ITEMS);
                            break;
                        }
                        match_count += 1;
                        total_chars += l.len() + 1;
                        lines_out.push(l);
                    }
                    if stop_reason.is_some() {
                        break;
                    }
                }
            }
        }

        let truncated = stop_reason.is_some();
        let complete = stop_reason.is_none();
        Ok(SearchOutcome {
            matches_text: lines_out.join("\n"),
            match_count,
            truncated,
            truncated_reason: stop_reason.map(str::to_string),
            scanned_files: tracker.scanned_files.min(budget.max_files),
            complete,
        })
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p_trimmed = pattern.trim_start_matches("./");
    let file_name = Path::new(text)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(text);
    if !p_trimmed.contains('/') {
        return wildcard_match(p_trimmed, text) || wildcard_match(p_trimmed, file_name);
    }
    if let Some((prefix, rest)) = p_trimmed.split_once("**/") {
        if prefix.is_empty() {
            // Leading `**/foo`: match root-level `foo` OR `anything/foo`
            return glob_match(rest, text)
                || text
                    .match_indices('/')
                    .any(|(i, _)| glob_match(rest, &text[i + 1..]));
        }
        // `a/**/b`: match `a/b` OR `a/.../b` (prefix ends with `/`)
        let dir_prefix = prefix.trim_end_matches('/');
        if let Some(after) = text.strip_prefix(dir_prefix) {
            if let Some(sub) = after.strip_prefix('/') {
                return glob_match(rest, sub)
                    || sub
                        .match_indices('/')
                        .any(|(i, _)| glob_match(rest, &sub[i + 1..]));
            }
        }
        return false;
    }
    wildcard_match(p_trimmed, text)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::thread;

    #[test]
    fn non_git_root_respects_local_gitignore_and_ignores_parent_gitignore() {
        let parent = tempfile::tempdir().unwrap();
        // Parent directory has a .gitignore that would swallow `kept.txt` if parents(true) leaked in
        fs::write(parent.path().join(".gitignore"), "kept.txt\n").unwrap();

        let ws = parent.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        // Workspace itself is NOT a git repo (no .git), yet its own .gitignore must work
        fs::write(ws.join(".gitignore"), "ignored_local.log\n").unwrap();
        fs::write(ws.join("kept.txt"), "NEEDLE_KEEP\n").unwrap();
        fs::write(ws.join("ignored_local.log"), "NEEDLE_IGNORED\n").unwrap();

        let guard = PathGuard::new(&ws).unwrap();
        let files = SearchEngine::find_files(&guard, None, 100).unwrap();
        let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(rels.contains(&"kept.txt"), "parent .gitignore must not hide kept.txt: {:?}", rels);
        assert!(
            !rels.contains(&"ignored_local.log"),
            "workspace .gitignore must apply even without .git: {:?}",
            rels
        );

        let search = SearchEngine::search_text(&guard, "NEEDLE", None, false, 0, false).unwrap();
        assert!(search.matches_text.contains("kept.txt"));
        assert!(!search.matches_text.contains("ignored_local.log"));
        assert!(search.complete);
        assert!(!search.truncated);
    }

    #[test]
    fn git_root_respects_gitignore_and_skips_excluded_dirs_but_keeps_regular_files_named_build() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "gen_ignored.txt\n").unwrap();
        fs::write(root.join("gen_ignored.txt"), "NEEDLE_GEN\n").unwrap();
        // Regular files named `build` and `vendor` MUST NOT be skipped by should_descend_dir
        fs::write(root.join("build"), "NEEDLE_BUILD_FILE\n").unwrap();
        fs::write(root.join("vendor"), "NEEDLE_VENDOR_FILE\n").unwrap();
        // Directories named `dist-public`, `coverage`, `release-portable`, `.venv` MUST be skipped
        for skip_dir in ["dist-public", "coverage", "release-portable", ".venv", "out"] {
            let p = root.join(skip_dir);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("hidden.txt"), "NEEDLE_SKIP_DIR\n").unwrap();
        }
        let sub = root.join("src");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("main.rs"), "NEEDLE_MAIN\n").unwrap();

        let guard = PathGuard::new(root).unwrap();
        let outcome =
            SearchEngine::find_files_with_budget(&guard, None, 100, &WalkBudget::default())
                .unwrap();
        let rels: Vec<&str> = outcome.files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(rels.contains(&"build"), "regular file `build` must be kept: {:?}", rels);
        assert!(rels.contains(&"vendor"), "regular file `vendor` must be kept: {:?}", rels);
        assert!(rels.contains(&"src/main.rs"));
        assert!(!rels.contains(&"gen_ignored.txt"));
        assert!(!rels.iter().any(|r| r.contains("hidden.txt")));

        let search = SearchEngine::search_text(&guard, "NEEDLE", None, false, 0, false).unwrap();
        assert!(search.matches_text.contains("build:1:"));
        assert!(search.matches_text.contains("vendor:1:"));
        assert!(!search.matches_text.contains("NEEDLE_SKIP_DIR"));
        assert!(!search.matches_text.contains("NEEDLE_GEN"));
    }

    #[test]
    fn find_files_bounded_heap_preserves_mtime_desc_path_asc_contract_and_max_items_reason() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("older_a.txt"), "1").unwrap();
        fs::write(root.join("older_b.txt"), "2").unwrap();
        // Ensure distinct mtime on filesystems with 1s granularity
        thread::sleep(Duration::from_millis(1100));
        fs::write(root.join("z_new.txt"), "3").unwrap();
        fs::write(root.join("a_new.txt"), "4").unwrap();
        fs::write(root.join("m_new.txt"), "5").unwrap();

        let guard = PathGuard::new(root).unwrap();
        let outcome =
            SearchEngine::find_files_with_budget(&guard, Some("*.txt"), 2, &WalkBudget::default())
                .unwrap();

        assert_eq!(outcome.files.len(), 2);
        assert!(outcome.truncated);
        assert_eq!(
            outcome.truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_MAX_ITEMS)
        );
        assert!(outcome.complete);
        assert!(outcome.scanned_files >= 5);
        // The two newest files, tie-broken by rel_path asc (`a_new.txt` before `m_new.txt`)
        assert_eq!(outcome.files[0].rel_path, "a_new.txt");
        assert_eq!(outcome.files[1].rel_path, "m_new.txt");
    }

    #[test]
    fn walk_budget_reports_max_files_max_dirs_timeout_and_cancel_distinction() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for d in 0..4 {
            let sub = root.join(format!("dir_{}", d));
            fs::create_dir_all(&sub).unwrap();
            for f in 0..3 {
                fs::write(sub.join(format!("f_{}.txt", f)), "MATCH_ME\n").unwrap();
            }
        }
        let guard = PathGuard::new(root).unwrap();

        // 1. max_files budget
        let b_files = WalkBudget {
            timeout: Duration::from_secs(10),
            max_dirs: 100,
            max_files: 3,
            cancel: None,
        };
        let res_files = SearchEngine::find_files_with_budget(&guard, None, 100, &b_files).unwrap();
        assert!(res_files.truncated);
        assert!(!res_files.complete);
        assert_eq!(
            res_files.truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_WALK_MAX_FILES)
        );
        assert_eq!(res_files.scanned_files, 3);

        // 2. max_dirs budget
        let b_dirs = WalkBudget {
            timeout: Duration::from_secs(10),
            max_dirs: 1,
            max_files: 100,
            cancel: None,
        };
        let res_dirs = SearchEngine::search_text_with_budget(
            &guard, "MATCH_ME", None, false, 0, false, 100, &b_dirs,
        )
        .unwrap();
        assert!(res_dirs.truncated);
        assert!(!res_dirs.complete);
        assert_eq!(
            res_dirs.truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_WALK_MAX_DIRS)
        );

        // 3. zero timeout budget
        let b_timeout = WalkBudget {
            timeout: Duration::ZERO,
            max_dirs: 100,
            max_files: 100,
            cancel: None,
        };
        let res_timeout =
            SearchEngine::find_files_with_budget(&guard, None, 100, &b_timeout).unwrap();
        assert!(res_timeout.truncated);
        assert!(!res_timeout.complete);
        assert_eq!(
            res_timeout.truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_WALK_TIMEOUT)
        );

        // 4. pre-cancelled flag
        let flag = Arc::new(AtomicBool::new(true));
        let b_cancel = WalkBudget::with_cancel(flag);
        let res_cancel = SearchEngine::search_text_with_budget(
            &guard, "MATCH_ME", None, false, 0, false, 100, &b_cancel,
        )
        .unwrap();
        assert!(res_cancel.truncated);
        assert!(!res_cancel.complete);
        assert_eq!(
            res_cancel.truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_CANCELLED)
        );
    }
}
