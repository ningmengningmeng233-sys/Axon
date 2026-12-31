//! 本地提示词预设库与有界可取消工作区扫描（P1-01）。
//!
//! - 默认预设目录 `<data_dir>/prompts/`，绝不内置任何用户私人提示词；
//! - 支持添加/撤销本地目录、导入 `.md/.txt/.mdc`、先取元数据再按页读正文、另存与托管目录安全删除；
//! - 工作区扫描默认深度 3（可调 1..=5）、上限 200 项、5 秒超时、支持 `AtomicBool` 取消、
//!   硬跳过 `node_modules`/`.git`/`target`/`dist`/`.venv` 与不安全链接；扫描命中不授予写权限。

use super::registry::{
    infer_format_from_path, is_allowed_rule_extension, is_protected_path, make_physical_key,
    path_starts_with_platform, strip_verbatim_prefix, validate_rule_target_path, RuleFormat,
    MAX_RULE_FILE_BYTES,
};
use crate::config::atomic_write_bytes;
use crate::crypto_util::sha256_hex;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

const PRESETS_CONFIG_FILE: &str = "agent_rules_presets.json";
pub const DEFAULT_PROMPTS_SUBDIR: &str = "prompts";
pub const DEFAULT_SCAN_DEPTH: usize = 3;
pub const MIN_SCAN_DEPTH: usize = 1;
pub const MAX_SCAN_DEPTH: usize = 5;
pub const MAX_SCAN_RESULTS: usize = 200;
pub const DEFAULT_SCAN_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_READ_PAGE_BYTES: usize = 32 * 1024;
const MAX_PRESETS_PER_DIR: usize = 500;

const SKIPPED_SCAN_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    ".venv",
    ".hg",
    ".svn",
    ".axon",
    ".lingo",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PresetConfig {
    #[serde(default)]
    extra_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetDirInfo {
    pub path: String,
    pub is_default: bool,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetMeta {
    pub preset_id: String,
    pub name: String,
    pub path: String,
    pub dir_path: String,
    pub is_default_dir: bool,
    pub byte_len: usize,
    pub modified_ms: u64,
    pub format: RuleFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetPageResult {
    pub preset_id: String,
    pub content_chunk: String,
    pub offset_bytes: usize,
    pub next_offset: usize,
    pub total_bytes: usize,
    pub has_more: bool,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PresetActionRequest {
    List,
    AddDir {
        dir_path: String,
    },
    RemoveDir {
        dir_path: String,
    },
    ImportFile {
        source_path: String,
        target_name: Option<String>,
        overwrite: Option<bool>,
    },
    ReadPage {
        preset_id: String,
        offset_bytes: Option<usize>,
        limit_bytes: Option<usize>,
    },
    SaveAs {
        file_name: String,
        content: String,
        dir_path: Option<String>,
        overwrite: Option<bool>,
    },
    Delete {
        preset_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetActionResponse {
    pub ok: bool,
    pub dirs: Vec<PresetDirInfo>,
    pub presets: Vec<PresetMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<PresetMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PresetPageResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedRuleItem {
    pub path: String,
    pub physical_key: String,
    pub file_name: String,
    pub byte_len: usize,
    pub depth: usize,
    pub format: RuleFormat,
    /// Scan hits NEVER grant write authorization; user must explicitly register the target.
    pub write_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceScanRequest {
    pub roots: Vec<String>,
    pub max_depth: Option<usize>,
    pub scan_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceScanResult {
    pub scan_id: String,
    pub items: Vec<ScannedRuleItem>,
    pub truncated_by_limit: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub scanned_dirs: usize,
    pub max_depth_used: usize,
}

pub fn default_prompts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DEFAULT_PROMPTS_SUBDIR)
}

fn load_preset_config(data_dir: &Path) -> PresetConfig {
    let p = data_dir.join(PRESETS_CONFIG_FILE);
    fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_preset_config(data_dir: &Path, cfg: &PresetConfig) -> Result<(), AppError> {
    let p = data_dir.join(PRESETS_CONFIG_FILE);
    let bytes = serde_json::to_vec_pretty(cfg)?;
    atomic_write_bytes(&p, &bytes)
}

fn validate_preset_dir(raw: &Path, data_dir: &Path) -> Result<PathBuf, AppError> {
    let s = raw.to_string_lossy();
    if s.trim().is_empty() || s.contains('\0') {
        return Err(AppError::Security("empty or invalid preset directory".into()));
    }
    let stripped = strip_verbatim_prefix(raw);
    if !stripped.is_absolute() {
        return Err(AppError::Security(
            "preset directory path must be absolute".into(),
        ));
    }
    for comp in stripped.components() {
        match comp {
            Component::ParentDir => {
                return Err(AppError::Security(
                    "path traversal ('..') forbidden in preset directory".into(),
                ));
            }
            Component::Normal(seg) if seg.to_string_lossy().contains(':') => {
                return Err(AppError::Security(
                    "colon / ADS component forbidden in preset directory".into(),
                ));
            }
            _ => {}
        }
    }
    let meta = fs::symlink_metadata(&stripped).map_err(|_| {
        AppError::Config(format!(
            "preset directory does not exist: {}",
            stripped.display()
        ))
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(AppError::Security(format!(
            "preset directory must be a real non-symlink directory: {}",
            stripped.display()
        )));
    }
    let canon = strip_verbatim_prefix(&fs::canonicalize(&stripped)?);
    if is_protected_path(&canon, data_dir) {
        return Err(AppError::Security(format!(
            "protected directory cannot be added as preset dir: {}",
            canon.display()
        )));
    }
    Ok(canon)
}

fn sanitize_preset_filename(raw: &str) -> Result<(String, RuleFormat), AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains(':')
        || trimmed.contains('\0')
    {
        return Err(AppError::Security("invalid preset file name".into()));
    }
    let fmt = infer_format_from_path(Path::new(trimmed)).ok_or_else(|| {
        AppError::Security("preset file name must end with .md, .txt, or .mdc".into())
    })?;
    Ok((trimmed.to_string(), fmt))
}

fn modified_ms_of(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn preset_id_for_path(canon: &Path) -> String {
    let key = make_physical_key(canon);
    format!("preset:{}", &sha256_hex(key.as_bytes())[..16])
}

fn scan_preset_dir(dir: &Path, is_default: bool, out: &mut Vec<PresetMeta>, seen: &mut HashSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut count = 0usize;
    let dir_str = strip_verbatim_prefix(dir).to_string_lossy().into_owned();
    for entry in entries.flatten() {
        if count >= MAX_PRESETS_PER_DIR {
            break;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
            continue;
        }
        let Some(fmt) = infer_format_from_path(&path) else {
            continue;
        };
        let byte_len = sym_meta.len() as usize;
        if byte_len > MAX_RULE_FILE_BYTES {
            continue;
        }
        let canon = fs::canonicalize(&path)
            .map(|p| strip_verbatim_prefix(&p))
            .unwrap_or_else(|_| strip_verbatim_prefix(&path));
        let key = make_physical_key(&canon);
        if !seen.insert(key) {
            continue;
        }
        let name = canon
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("preset.md")
            .to_string();
        out.push(PresetMeta {
            preset_id: preset_id_for_path(&canon),
            name,
            path: canon.to_string_lossy().into_owned(),
            dir_path: dir_str.clone(),
            is_default_dir: is_default,
            byte_len,
            modified_ms: modified_ms_of(&sym_meta),
            format: fmt,
        });
        count += 1;
    }
}

pub fn list_presets(data_dir: &Path) -> (Vec<PresetDirInfo>, Vec<PresetMeta>) {
    let def_dir = default_prompts_dir(data_dir);
    let _ = fs::create_dir_all(&def_dir);
    let def_canon = fs::canonicalize(&def_dir)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(&def_dir));

    let cfg = load_preset_config(data_dir);
    let mut dirs_info = Vec::new();
    let mut presets = Vec::new();
    let mut seen_keys = HashSet::new();

    dirs_info.push(PresetDirInfo {
        path: def_canon.to_string_lossy().into_owned(),
        is_default: true,
        exists: def_canon.is_dir(),
    });
    scan_preset_dir(&def_canon, true, &mut presets, &mut seen_keys);

    for extra in &cfg.extra_dirs {
        let p = PathBuf::from(extra);
        let exists = p.is_dir();
        dirs_info.push(PresetDirInfo {
            path: extra.clone(),
            is_default: false,
            exists,
        });
        if exists {
            scan_preset_dir(&p, false, &mut presets, &mut seen_keys);
        }
    }

    presets.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    (dirs_info, presets)
}

fn clamp_utf8_boundary_floor(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn clamp_utf8_boundary_ceil(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

pub fn handle_preset_action(
    data_dir: &Path,
    req: PresetActionRequest,
) -> Result<PresetActionResponse, AppError> {
    match req {
        PresetActionRequest::List => {
            let (dirs, presets) = list_presets(data_dir);
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item: None,
                page: None,
            })
        }
        PresetActionRequest::AddDir { dir_path } => {
            let canon = validate_preset_dir(Path::new(&dir_path), data_dir)?;
            let key = make_physical_key(&canon);
            let mut cfg = load_preset_config(data_dir);
            let already = cfg
                .extra_dirs
                .iter()
                .any(|d| make_physical_key(Path::new(d)) == key);
            if !already {
                cfg.extra_dirs.push(canon.to_string_lossy().into_owned());
                save_preset_config(data_dir, &cfg)?;
            }
            let (dirs, presets) = list_presets(data_dir);
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item: None,
                page: None,
            })
        }
        PresetActionRequest::RemoveDir { dir_path } => {
            let raw_key = make_physical_key(Path::new(&dir_path));
            let canon_key = fs::canonicalize(Path::new(&dir_path))
                .map(|p| make_physical_key(&p))
                .unwrap_or_else(|_| raw_key.clone());
            let def_dir = default_prompts_dir(data_dir);
            let def_key = make_physical_key(
                &fs::canonicalize(&def_dir).unwrap_or_else(|_| strip_verbatim_prefix(&def_dir)),
            );
            if raw_key == def_key || canon_key == def_key {
                return Err(AppError::Config(
                    "default prompts directory cannot be removed".into(),
                ));
            }
            let mut cfg = load_preset_config(data_dir);
            cfg.extra_dirs.retain(|d| {
                let dk = make_physical_key(Path::new(d));
                dk != raw_key && dk != canon_key
            });
            save_preset_config(data_dir, &cfg)?;
            let (dirs, presets) = list_presets(data_dir);
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item: None,
                page: None,
            })
        }
        PresetActionRequest::ImportFile {
            source_path,
            target_name,
            overwrite,
        } => {
            let norm = validate_rule_target_path(Path::new(&source_path), data_dir, true, false)?;
            let meta = fs::metadata(&norm.canonical_path)?;
            if !meta.is_file() {
                return Err(AppError::Config("import source is not a file".into()));
            }
            if (meta.len() as usize) > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config(format!(
                    "import file exceeds {} bytes limit",
                    MAX_RULE_FILE_BYTES
                )));
            }
            let raw = fs::read(&norm.canonical_path)?;
            let _ = std::str::from_utf8(
                raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw),
            )
            .map_err(|_| AppError::Config("import file is not valid UTF-8".into()))?;

            let raw_name = target_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    norm.canonical_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(ToString::to_string)
                })
                .ok_or_else(|| AppError::Config("cannot determine imported file name".into()))?;
            let (safe_name, _) = sanitize_preset_filename(&raw_name)?;

            let def_dir = default_prompts_dir(data_dir);
            fs::create_dir_all(&def_dir)?;
            let dest = def_dir.join(&safe_name);
            if dest.exists() && !overwrite.unwrap_or(false) {
                return Err(AppError::State(format!(
                    "preset '{}' already exists; set overwrite=true to replace",
                    safe_name
                )));
            }
            atomic_write_bytes(&dest, &raw)?;
            let dest_canon = strip_verbatim_prefix(&fs::canonicalize(&dest)?);
            let pid = preset_id_for_path(&dest_canon);
            let (dirs, presets) = list_presets(data_dir);
            let item = presets.iter().find(|p| p.preset_id == pid).cloned();
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item,
                page: None,
            })
        }
        PresetActionRequest::ReadPage {
            preset_id,
            offset_bytes,
            limit_bytes,
        } => {
            let (dirs, presets) = list_presets(data_dir);
            let target = presets
                .iter()
                .find(|p| p.preset_id == preset_id)
                .cloned()
                .ok_or_else(|| AppError::Config(format!("preset not found: {}", preset_id)))?;
            let path = Path::new(&target.path);
            let meta = fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(AppError::Security("preset target is not a safe regular file".into()));
            }
            if (meta.len() as usize) > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config("preset file exceeds 512 KiB limit".into()));
            }
            let raw = fs::read(path)?;
            let sha256 = sha256_hex(&raw);
            let text_bytes = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
            let text = std::str::from_utf8(text_bytes)
                .map_err(|_| AppError::Config("preset file is not valid UTF-8".into()))?;

            let total_bytes = text.len();
            let req_offset = offset_bytes.unwrap_or(0).min(total_bytes);
            let start = clamp_utf8_boundary_ceil(text, req_offset);
            let limit = limit_bytes
                .unwrap_or(DEFAULT_READ_PAGE_BYTES)
                .clamp(1, MAX_RULE_FILE_BYTES);
            let raw_end = start.saturating_add(limit).min(total_bytes);
            let mut end = clamp_utf8_boundary_floor(text, raw_end);
            if end == start && start < total_bytes {
                // Ensure progress across multi-byte UTF-8 char even when limit < char width.
                if let Some(ch) = text[start..].chars().next() {
                    end = start + ch.len_utf8();
                }
            }
            let chunk = text[start..end].to_string();
            let has_more = end < total_bytes;
            let page = PresetPageResult {
                preset_id,
                content_chunk: chunk,
                offset_bytes: start,
                next_offset: end,
                total_bytes,
                has_more,
                sha256,
            };
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item: Some(target),
                page: Some(page),
            })
        }
        PresetActionRequest::SaveAs {
            file_name,
            content,
            dir_path,
            overwrite,
        } => {
            if content.len() > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config(format!(
                    "preset content exceeds {} bytes limit",
                    MAX_RULE_FILE_BYTES
                )));
            }
            let (safe_name, _) = sanitize_preset_filename(&file_name)?;
            let def_dir = default_prompts_dir(data_dir);
            fs::create_dir_all(&def_dir)?;
            let def_canon = strip_verbatim_prefix(&fs::canonicalize(&def_dir)?);

            let dest_dir = match dir_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => def_canon.clone(),
                Some(raw_dir) => {
                    let want_raw_key = make_physical_key(Path::new(raw_dir));
                    let want_canon_key = fs::canonicalize(Path::new(raw_dir))
                        .map(|p| make_physical_key(&p))
                        .unwrap_or_else(|_| want_raw_key.clone());
                    let def_key = make_physical_key(&def_canon);
                    if want_raw_key == def_key || want_canon_key == def_key {
                        def_canon.clone()
                    } else {
                        let cfg = load_preset_config(data_dir);
                        let matched = cfg
                            .extra_dirs
                            .iter()
                            .find(|d| {
                                let dk = make_physical_key(Path::new(d));
                                dk == want_raw_key || dk == want_canon_key
                            })
                            .ok_or_else(|| {
                                AppError::Security(
                                    "save_as directory must be default prompts dir or a registered preset dir".into(),
                                )
                            })?;
                        validate_preset_dir(Path::new(matched), data_dir)?
                    }
                }
            };

            let dest = dest_dir.join(&safe_name);
            if dest.exists() && !overwrite.unwrap_or(false) {
                return Err(AppError::State(format!(
                    "preset '{}' already exists; set overwrite=true to overwrite",
                    safe_name
                )));
            }
            atomic_write_bytes(&dest, content.as_bytes())?;
            let dest_canon = strip_verbatim_prefix(&fs::canonicalize(&dest)?);
            let pid = preset_id_for_path(&dest_canon);
            let (dirs, presets) = list_presets(data_dir);
            let item = presets.iter().find(|p| p.preset_id == pid).cloned();
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets,
                item,
                page: None,
            })
        }
        PresetActionRequest::Delete { preset_id } => {
            let (_, presets) = list_presets(data_dir);
            let target = presets
                .iter()
                .find(|p| p.preset_id == preset_id)
                .cloned()
                .ok_or_else(|| AppError::Config(format!("preset not found: {}", preset_id)))?;
            if !target.is_default_dir {
                return Err(AppError::Security(
                    "delete is restricted to managed files inside <data_dir>/prompts/".into(),
                ));
            }
            let def_dir = default_prompts_dir(data_dir);
            let def_canon = strip_verbatim_prefix(&fs::canonicalize(&def_dir)?);
            let target_path = strip_verbatim_prefix(&fs::canonicalize(&target.path)?);
            if !path_starts_with_platform(&target_path, &def_canon) {
                return Err(AppError::Security(
                    "preset file escapes default prompts directory".into(),
                ));
            }
            fs::remove_file(&target_path)?;
            let (dirs, presets_after) = list_presets(data_dir);
            Ok(PresetActionResponse {
                ok: true,
                dirs,
                presets: presets_after,
                item: None,
                page: None,
            })
        }
    }
}

/// Manages cancellation flags for active bounded workspace scans.
#[derive(Default)]
pub struct ScanCancelHub {
    active: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl ScanCancelHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, scan_id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.active.lock() {
            guard.insert(scan_id.to_string(), Arc::clone(&flag));
        }
        flag
    }

    pub fn cancel(&self, scan_id: &str) -> bool {
        if let Ok(guard) = self.active.lock() {
            if let Some(flag) = guard.get(scan_id) {
                flag.store(true, Ordering::SeqCst);
                return true;
            }
        }
        false
    }

    pub fn unregister(&self, scan_id: &str) {
        if let Ok(mut guard) = self.active.lock() {
            guard.remove(scan_id);
        }
    }
}

fn is_skipped_dir_name(name: &str) -> bool {
    SKIPPED_SCAN_DIRS
        .iter()
        .any(|skip| skip.eq_ignore_ascii_case(name))
}

fn is_rule_candidate_file(path: &Path) -> Option<RuleFormat> {
    let fname = path.file_name()?.to_str()?;
    let lower = fname.to_ascii_lowercase();

    // Well-known root/dotfile rule filenames
    if matches!(
        lower.as_str(),
        "agents.md"
            | "agents.override.md"
            | "claude.md"
            | "claude.local.md"
            | "gemini.md"
            | "copilot-instructions.md"
            | ".cursorrules"
            | ".windsurfrules"
            | ".clinerules"
            | ".roorules"
    ) {
        return Some(infer_format_from_path(path).unwrap_or(RuleFormat::Markdown));
    }

    // Files inside dedicated agent rules subdirectories with allowed extensions
    if !is_allowed_rule_extension(path) {
        return None;
    }
    let parent_lower = path
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
        .unwrap_or_default();
    let in_rules_dir = parent_lower.ends_with("/.cursor/rules")
        || parent_lower.ends_with("/.agents/rules")
        || parent_lower.ends_with("/.windsurf/rules")
        || parent_lower.ends_with("/.clinerules")
        || parent_lower.ends_with("/.roo/rules")
        || parent_lower.ends_with("/.kilocode/rules")
        || parent_lower.ends_with("/.trae/rules")
        || parent_lower.ends_with("/.kiro/steering")
        || parent_lower.ends_with("/.claude")
        || parent_lower.ends_with("/.zcode")
        || parent_lower.ends_with("/.github");
    if in_rules_dir {
        return infer_format_from_path(path);
    }
    None
}

pub fn scan_workspace_bounded(
    req: &WorkspaceScanRequest,
    data_dir: &Path,
    cancel_flag: &AtomicBool,
    timeout_ms: u64,
) -> Result<WorkspaceScanResult, AppError> {
    if req.roots.is_empty() {
        return Err(AppError::Config("at least one scan root is required".into()));
    }
    let max_depth = req
        .max_depth
        .unwrap_or(DEFAULT_SCAN_DEPTH)
        .clamp(MIN_SCAN_DEPTH, MAX_SCAN_DEPTH);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    let mut queue: VecDeque<(PathBuf, usize, PathBuf)> = VecDeque::new();
    let mut visited_dirs: HashSet<String> = HashSet::new();
    for raw_root in &req.roots {
        let root_path = Path::new(raw_root);
        let validated = validate_preset_dir(root_path, data_dir)?;
        let key = make_physical_key(&validated);
        if visited_dirs.insert(key) {
            queue.push_back((validated.clone(), 0, validated));
        }
    }

    let mut items: Vec<ScannedRuleItem> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut truncated_by_limit = false;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut scanned_dirs = 0usize;

    while let Some((dir, depth, root_bound)) = queue.pop_front() {
        if cancel_flag.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        if items.len() >= MAX_SCAN_RESULTS {
            truncated_by_limit = true;
            break;
        }

        scanned_dirs += 1;
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            if cancel_flag.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            if items.len() >= MAX_SCAN_RESULTS {
                truncated_by_limit = true;
                break;
            }

            let path = entry.path();
            let Ok(sym_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            // Hard-skip all symlinked directories & unsafe symlinks.
            if sym_meta.file_type().is_symlink() {
                continue;
            }

            if sym_meta.is_dir() {
                if depth >= max_depth {
                    continue;
                }
                let Some(dir_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if is_skipped_dir_name(dir_name) {
                    continue;
                }
                if is_protected_path(&path, data_dir) {
                    continue;
                }
                let key = make_physical_key(&path);
                if visited_dirs.insert(key) {
                    queue.push_back((path, depth + 1, root_bound.clone()));
                }
                continue;
            }

            if !sym_meta.is_file() {
                continue;
            }
            let Some(fmt) = is_rule_candidate_file(&path) else {
                continue;
            };
            let byte_len = sym_meta.len() as usize;
            if byte_len > MAX_RULE_FILE_BYTES {
                continue;
            }
            let canon = match fs::canonicalize(&path) {
                Ok(c) => strip_verbatim_prefix(&c),
                Err(_) => continue,
            };
            if !path_starts_with_platform(&canon, &root_bound)
                || is_protected_path(&canon, data_dir)
            {
                continue;
            }
            let pkey = make_physical_key(&canon);
            if !seen_files.insert(pkey.clone()) {
                continue;
            }
            let file_name = canon
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("rule")
                .to_string();
            items.push(ScannedRuleItem {
                path: canon.to_string_lossy().into_owned(),
                physical_key: pkey,
                file_name,
                byte_len,
                depth,
                format: fmt,
                write_authorized: false,
            });
        }
        if cancelled || timed_out || truncated_by_limit {
            break;
        }
    }

    Ok(WorkspaceScanResult {
        scan_id: req.scan_id.clone(),
        items,
        truncated_by_limit,
        timed_out,
        cancelled,
        scanned_dirs,
        max_depth_used: max_depth,
    })
}
