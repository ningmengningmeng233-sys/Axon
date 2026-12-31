//! 草稿会话保护与 15 秒窗口回收守护（P0-07 / 裁决 6）。
//!
//! - 默认仅后端内存保护；仅当用户显式开启 `persist_enabled` 才原子保存至 `<data_dir>/agent_rules_draft.json`；
//! - 关闭持久化时立即清除磁盘明文草稿文件；
//! - 按 `session_id` + `target_key` + 严格递增 `version` 管理，旧版本/过期回执绝不覆盖新版本或清空脏态；
//! - `has_protected_draft()` 供 `windows/ops.rs` 阻止 15s 隐藏销毁；无未保存内容时恢复正常 15s 回收。

use super::registry::MAX_RULE_FILE_BYTES;
use crate::config::atomic_write_bytes;
use crate::infra::time::now_unix_ms;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DRAFT_PERSIST_FILENAME: &str = "agent_rules_draft.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftRecord {
    pub session_id: String,
    pub target_key: String,
    pub version: u64,
    pub content: String,
    pub dirty: bool,
    pub ime_composing: bool,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSyncRequest {
    pub session_id: String,
    pub target_key: String,
    pub version: u64,
    pub content: String,
    pub dirty: bool,
    pub ime_composing: bool,
    #[serde(default)]
    pub persist_enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSyncResult {
    pub accepted: bool,
    pub stale_rejected: bool,
    pub current_version: u64,
    pub dirty: bool,
    pub ime_composing: bool,
    pub persist_enabled: bool,
    pub protected_from_reclaim: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftCloseAckRequest {
    pub close_req_id: String,
    pub session_id: String,
    pub ack_version: u64,
    pub allow_hide: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftCloseAckResult {
    pub close_req_id: String,
    pub can_hide: bool,
    pub latest_version: u64,
    pub protected_from_reclaim: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftClearResult {
    pub cleared: bool,
    pub stale_rejected: bool,
    pub remaining_protected: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedDraftFile {
    persist_enabled: bool,
    records: Vec<DraftRecord>,
}

#[derive(Debug, Default)]
struct DraftInner {
    persist_enabled: bool,
    records: HashMap<String, DraftRecord>,
    last_persist_failed: bool,
}

pub struct DraftStore {
    data_dir: PathBuf,
    inner: Mutex<DraftInner>,
}

impl DraftStore {
    pub fn new(data_dir: PathBuf) -> Self {
        let mut inner = DraftInner::default();
        let persist_path = data_dir.join(DRAFT_PERSIST_FILENAME);
        if let Ok(bytes) = fs::read(&persist_path) {
            if let Ok(saved) = serde_json::from_slice::<PersistedDraftFile>(&bytes) {
                if saved.persist_enabled {
                    inner.persist_enabled = true;
                    for rec in saved.records {
                        if rec.content.len() <= MAX_RULE_FILE_BYTES {
                            inner.records.insert(rec.session_id.clone(), rec);
                        }
                    }
                } else {
                    // Ensure no stray plaintext draft file lingers when persistence is disabled.
                    let _ = fs::remove_file(&persist_path);
                }
            }
        }
        Self {
            data_dir,
            inner: Mutex::new(inner),
        }
    }

    pub fn persist_file_path(&self) -> PathBuf {
        self.data_dir.join(DRAFT_PERSIST_FILENAME)
    }

    fn flush_disk_locked(&self, inner: &mut DraftInner) -> Result<(), AppError> {
        let path = self.persist_file_path();
        if !inner.persist_enabled {
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            inner.last_persist_failed = false;
            return Ok(());
        }
        let payload = PersistedDraftFile {
            persist_enabled: true,
            records: inner.records.values().cloned().collect(),
        };
        let bytes = serde_json::to_vec(&payload)?;
        match atomic_write_bytes(&path, &bytes) {
            Ok(()) => {
                inner.last_persist_failed = false;
                Ok(())
            }
            Err(e) => {
                inner.last_persist_failed = true;
                Err(e)
            }
        }
    }

    fn compute_protected_locked(inner: &DraftInner) -> bool {
        inner.last_persist_failed
            || inner
                .records
                .values()
                .any(|r| r.dirty || r.ime_composing)
    }

    pub fn is_persist_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.persist_enabled)
            .unwrap_or(false)
    }

    pub fn list_records(&self) -> Vec<DraftRecord> {
        self.inner
            .lock()
            .map(|g| {
                let mut v: Vec<DraftRecord> = g.records.values().cloned().collect();
                v.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
                v
            })
            .unwrap_or_default()
    }

    /// Checked by `windows/ops.rs` before the 15-second hidden dashboard reclaim.
    pub fn has_protected_draft(&self) -> bool {
        self.inner
            .lock()
            .map(|g| Self::compute_protected_locked(&g))
            .unwrap_or(true)
    }

    pub fn sync_draft(&self, req: DraftSyncRequest) -> Result<DraftSyncResult, AppError> {
        if req.session_id.trim().is_empty() {
            return Err(AppError::Config("draft session_id must not be empty".into()));
        }
        if req.content.len() > MAX_RULE_FILE_BYTES {
            return Err(AppError::Config(format!(
                "draft content exceeds {} bytes limit",
                MAX_RULE_FILE_BYTES
            )));
        }

        let mut inner = self
            .inner
            .lock()
            .map_err(|_| AppError::State("draft store lock poisoned".into()))?;

        // Apply explicit persistence toggle first (toggling off immediately removes plaintext file).
        let mut persist_toggled = false;
        if let Some(flag) = req.persist_enabled {
            if inner.persist_enabled != flag {
                inner.persist_enabled = flag;
                persist_toggled = true;
            }
        }

        // Monotonic version guard: stale updates NEVER overwrite newer drafts or clear dirty state.
        if let Some(existing) = inner.records.get(&req.session_id) {
            let is_older_version = req.version < existing.version;
            let same_ver_clears_dirty =
                req.version == existing.version && existing.dirty && !req.dirty;
            if is_older_version || same_ver_clears_dirty {
                let cur_ver = existing.version;
                let cur_dirty = existing.dirty;
                let cur_ime = existing.ime_composing;
                if persist_toggled {
                    self.flush_disk_locked(&mut inner)?;
                }
                let protected = Self::compute_protected_locked(&inner);
                return Ok(DraftSyncResult {
                    accepted: false,
                    stale_rejected: true,
                    current_version: cur_ver,
                    dirty: cur_dirty,
                    ime_composing: cur_ime,
                    persist_enabled: inner.persist_enabled,
                    protected_from_reclaim: protected,
                });
            }
        }

        let rec = DraftRecord {
            session_id: req.session_id.clone(),
            target_key: req.target_key,
            version: req.version,
            content: req.content,
            dirty: req.dirty,
            ime_composing: req.ime_composing,
            updated_at_ms: now_unix_ms(),
        };
        inner.records.insert(req.session_id, rec);

        // Flush to disk if persist_enabled is true or just toggled off.
        if inner.persist_enabled || persist_toggled {
            self.flush_disk_locked(&mut inner)?;
        }

        let protected = Self::compute_protected_locked(&inner);
        Ok(DraftSyncResult {
            accepted: true,
            stale_rejected: false,
            current_version: req.version,
            dirty: req.dirty,
            ime_composing: req.ime_composing,
            persist_enabled: inner.persist_enabled,
            protected_from_reclaim: protected,
        })
    }

    pub fn ack_close(&self, req: DraftCloseAckRequest) -> DraftCloseAckResult {
        let Ok(inner) = self.inner.lock() else {
            return DraftCloseAckResult {
                close_req_id: req.close_req_id,
                can_hide: false,
                latest_version: 0,
                protected_from_reclaim: true,
                reason: Some("draft store lock poisoned".into()),
            };
        };

        let protected = Self::compute_protected_locked(&inner);
        let rec = inner.records.get(&req.session_id);
        let latest_version = rec.map(|r| r.version).unwrap_or(0);

        if inner.last_persist_failed {
            return DraftCloseAckResult {
                close_req_id: req.close_req_id,
                can_hide: false,
                latest_version,
                protected_from_reclaim: true,
                reason: Some("draft persistence failed; keep window recoverable".into()),
            };
        }

        if let Some(r) = rec {
            if r.ime_composing {
                return DraftCloseAckResult {
                    close_req_id: req.close_req_id,
                    can_hide: false,
                    latest_version,
                    protected_from_reclaim: true,
                    reason: Some("ime_composing_active".into()),
                };
            }
            if req.ack_version < r.version {
                return DraftCloseAckResult {
                    close_req_id: req.close_req_id,
                    can_hide: false,
                    latest_version,
                    protected_from_reclaim: protected,
                    reason: Some(format!(
                        "stale_close_ack: ack_version {} < latest {}",
                        req.ack_version, r.version
                    )),
                };
            }
        }

        if !req.allow_hide {
            return DraftCloseAckResult {
                close_req_id: req.close_req_id,
                can_hide: false,
                latest_version,
                protected_from_reclaim: protected,
                reason: req.reason.or_else(|| Some("frontend_denied_hide".into())),
            };
        }

        DraftCloseAckResult {
            close_req_id: req.close_req_id,
            can_hide: true,
            latest_version,
            protected_from_reclaim: protected,
            reason: None,
        }
    }

    pub fn clear_draft(&self, session_id: &str, version: u64) -> Result<DraftClearResult, AppError> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| AppError::State("draft store lock poisoned".into()))?;

        if let Some(existing) = inner.records.get(session_id) {
            if version < existing.version {
                let remaining = Self::compute_protected_locked(&inner);
                return Ok(DraftClearResult {
                    cleared: false,
                    stale_rejected: true,
                    remaining_protected: remaining,
                });
            }
        }

        let removed = inner.records.remove(session_id).is_some();
        if inner.persist_enabled {
            self.flush_disk_locked(&mut inner)?;
        }
        let remaining = Self::compute_protected_locked(&inner);
        Ok(DraftClearResult {
            cleared: removed,
            stale_rejected: false,
            remaining_protected: remaining,
        })
    }

    pub fn persist_file_exists_in(data_dir: &Path) -> bool {
        data_dir.join(DRAFT_PERSIST_FILENAME).is_file()
    }
}
