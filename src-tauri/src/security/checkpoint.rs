use crate::security::path_guard::CanonicalPath;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BeforeTargetState {
    Absent,
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointConflict {
    pub code: String,
    pub checkpoint_id: String,
    pub target_path: String,
    pub expected_sha256: Option<String>,
    pub actual_sha256: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointSummary {
    pub id: String,
    pub ts_unix_secs: u64,
    pub op: String,
    pub target_name: String,
    pub target_path: String,
    pub existed_before: bool,
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointEntry {
    id: String,
    workspace_id: String,
    ts_unix_secs: u64,
    op: String,
    target_path: PathBuf,
    existed_before: bool,
    #[serde(default)]
    before_state: Option<BeforeTargetState>,
    blob_sha256: Option<String>,
    moved_from: Option<PathBuf>,
    #[serde(default)]
    moved_from_sha256: Option<String>,
    #[serde(default)]
    post_write_sha256: Option<String>,
    #[serde(default)]
    post_write_absent: bool,
    undone: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct WorkspaceIndex {
    entries: Vec<CheckpointEntry>,
}

#[derive(Clone)]
pub struct CheckpointStore {
    guard: Option<Arc<crate::security::path_guard::PathGuard>>,
    blobs_dir: PathBuf,
    workspaces_dir: PathBuf,
    max_bytes: u64,
    lock: Arc<Mutex<()>>,
    in_flight_tx: Arc<Mutex<HashMap<String, Vec<String>>>>,
}

impl CheckpointStore {
    pub fn new(checkpoints_root: &Path, max_bytes: u64) -> Result<Self, AppError> {
        let blobs_dir = checkpoints_root.join("blobs");
        let workspaces_dir = checkpoints_root.join("workspaces");
        fs::create_dir_all(&blobs_dir)?;
        fs::create_dir_all(&workspaces_dir)?;
        Ok(Self {
            guard: None,
            blobs_dir,
            workspaces_dir,
            max_bytes: max_bytes.max(1),
            lock: Arc::new(Mutex::new(())),
            in_flight_tx: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn snapshot_before_mutation(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
        op: &str,
        moved_from: Option<&Path>,
    ) -> Result<String, AppError> {
        self.snapshot_before_mutation_inner(workspace_id, path, op, moved_from, false)
    }

    /// 供完整写/改/删/移事务使用：在写前锁定并保护本次快照哈希，直到 `record_post_write` / `record_post_move` / `discard_checkpoint` 释放。
    pub fn snapshot_tx_before_mutation(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
        op: &str,
        moved_from: Option<&Path>,
    ) -> Result<String, AppError> {
        self.snapshot_before_mutation_inner(workspace_id, path, op, moved_from, true)
    }

    fn persist_and_verify_blob(&self, file_path: &Path) -> Result<String, AppError> {
        let bytes = fs::read(file_path)?;
        let hash = crate::crypto_util::sha256_hex(&bytes);
        let blob_path = self.blobs_dir.join(&hash);
        let mut need_write = !blob_path.exists();
        if !need_write {
            match fs::read(&blob_path) {
                Ok(existing) if crate::crypto_util::sha256_hex(&existing) == hash => {}
                _ => {
                    need_write = true;
                }
            }
        }
        if need_write {
            crate::config::atomic_write_bytes(&blob_path, &bytes)?;
        }
        let verified_bytes = fs::read(&blob_path).map_err(|e| {
            AppError::Io(format!(
                "写入前快照校验读取失败，已阻止修改原文件\n[技术详情] pre-write blob readback failed: {}",
                e
            ))
        })?;
        let verified_hash = crate::crypto_util::sha256_hex(&verified_bytes);
        if verified_hash != hash {
            return Err(AppError::Io(
                "写入前快照哈希校验不一致，已阻止修改原文件\n[技术详情] pre-write blob sha256 mismatch".into(),
            ));
        }
        Ok(hash)
    }

    fn snapshot_before_mutation_inner(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
        op: &str,
        moved_from: Option<&Path>,
        pin_in_flight: bool,
    ) -> Result<String, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let target = path.as_path();
        let existed_before = target.exists();
        let before_state = if !existed_before {
            Some(BeforeTargetState::Absent)
        } else if target.is_file() {
            Some(BeforeTargetState::File)
        } else {
            Some(BeforeTargetState::Directory)
        };
        let mut blob_sha256 = None;
        let mut protected_hashes = Vec::new();

        if existed_before && target.is_file() {
            let hash = self.persist_and_verify_blob(target)?;
            protected_hashes.push(hash.clone());
            blob_sha256 = Some(hash);
        }

        let moved_from_sha256 = if let Some(src) = moved_from {
            if src.exists() && src.is_file() {
                let src_hash = self.persist_and_verify_blob(src)?;
                protected_hashes.push(src_hash.clone());
                Some(src_hash)
            } else {
                None
            }
        } else {
            None
        };

        let id = format!("cp_{}", uuid::Uuid::new_v4().simple());
        if pin_in_flight && !protected_hashes.is_empty() {
            let mut tx_map = self.in_flight_tx.lock().unwrap_or_else(|p| p.into_inner());
            tx_map.insert(id.clone(), protected_hashes.clone());
        }

        let entry = CheckpointEntry {
            id: id.clone(),
            workspace_id: workspace_id.to_string(),
            ts_unix_secs: now_unix_secs(),
            op: op.to_string(),
            target_path: target.to_path_buf(),
            existed_before,
            before_state,
            blob_sha256: blob_sha256.clone(),
            moved_from: moved_from.map(|p| p.to_path_buf()),
            moved_from_sha256: moved_from_sha256.clone(),
            post_write_sha256: None,
            post_write_absent: false,
            undone: false,
        };

        let mut index = self.load_index(workspace_id)?;
        index.entries.push(entry);
        self.save_index(workspace_id, &index)?;
        let pin_set: HashSet<String> = protected_hashes.iter().cloned().collect();
        self.enforce_lru_cap_excluding(&pin_set)?;

        // 写前再次确认当前事务快照仍在磁盘可读且未被 LRU 淘汰
        for hash in &protected_hashes {
            let blob_path = self.blobs_dir.join(hash);
            let bytes = fs::read(&blob_path).map_err(|_| {
                if pin_in_flight {
                    self.in_flight_tx
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&id);
                }
                AppError::Io(
                    "写入前快照已被淘汰或不可读，已中止修改原文件\n[技术详情] pre-write snapshot evicted before commit"
                        .into(),
                )
            })?;
            if crate::crypto_util::sha256_hex(&bytes) != *hash {
                if pin_in_flight {
                    self.in_flight_tx
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&id);
                }
                return Err(AppError::Io(
                    "写入前快照内容损坏，已中止修改原文件\n[技术详情] pre-write snapshot hash mismatch"
                        .into(),
                ));
            }
        }

        Ok(id)
    }

    pub fn record_post_write(
        &self,
        workspace_id: &str,
        checkpoint_id: &str,
        path: &CanonicalPath,
    ) -> Result<Option<String>, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut tx_map = self.in_flight_tx.lock().unwrap_or_else(|p| p.into_inner());
            tx_map.remove(checkpoint_id);
        }
        let mut index = self.load_index(workspace_id)?;
        let Some(entry) = index
            .entries
            .iter_mut()
            .find(|e| e.id == checkpoint_id && e.workspace_id == workspace_id)
        else {
            return Err(AppError::Security(format!(
                "找不到对应检查点记录: {}",
                checkpoint_id
            )));
        };

        let target = path.as_path();
        if target.is_file() {
            let sha = sha256_file(target)?;
            entry.post_write_sha256 = Some(sha.clone());
            entry.post_write_absent = false;
            self.save_index(workspace_id, &index)?;
            self.enforce_lru_cap()?;
            Ok(Some(sha))
        } else if !target.exists() {
            entry.post_write_sha256 = None;
            entry.post_write_absent = true;
            self.save_index(workspace_id, &index)?;
            self.enforce_lru_cap()?;
            Ok(None)
        } else {
            entry.post_write_sha256 = None;
            entry.post_write_absent = false;
            self.save_index(workspace_id, &index)?;
            self.enforce_lru_cap()?;
            Ok(None)
        }
    }

    pub fn record_post_move(
        &self,
        workspace_id: &str,
        checkpoint_id: &str,
        moved_from: &Path,
        dst: &CanonicalPath,
    ) -> Result<Option<String>, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut tx_map = self.in_flight_tx.lock().unwrap_or_else(|p| p.into_inner());
            tx_map.remove(checkpoint_id);
        }
        let mut index = self.load_index(workspace_id)?;
        let Some(entry) = index
            .entries
            .iter_mut()
            .find(|e| e.id == checkpoint_id && e.workspace_id == workspace_id)
        else {
            return Err(AppError::Security(format!(
                "找不到对应检查点记录: {}",
                checkpoint_id
            )));
        };

        entry.post_write_absent = !moved_from.exists();
        if dst.as_path().is_file() {
            let sha = sha256_file(dst.as_path())?;
            entry.post_write_sha256 = Some(sha);
        } else {
            entry.post_write_sha256 = None;
        }
        let out = entry.post_write_sha256.clone();
        self.save_index(workspace_id, &index)?;
        self.enforce_lru_cap()?;
        Ok(out)
    }

    pub fn check_restore_conflict(
        &self,
        workspace_id: &str,
        checkpoint_id: &str,
    ) -> Result<Option<CheckpointConflict>, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.load_index(workspace_id)?;
        let Some(entry) = index
            .entries
            .iter()
            .find(|e| e.id == checkpoint_id && e.workspace_id == workspace_id)
        else {
            return Err(AppError::Security(format!(
                "找不到这条变更快照记录\n[技术详情] checkpoint {} not found in workspace {}",
                checkpoint_id, workspace_id
            )));
        };
        detect_restore_conflict(entry)
    }

    pub fn undo_single(&self, workspace_id: &str, checkpoint_id: &str) -> Result<PathBuf, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.load_index(workspace_id)?;
        let Some(entry) = index
            .entries
            .iter_mut()
            .find(|e| e.id == checkpoint_id && e.workspace_id == workspace_id)
        else {
            return Err(AppError::Security(format!(
                "找不到这条变更快照记录\n[技术详情] checkpoint {} not found in workspace {}",
                checkpoint_id, workspace_id
            )));
        };

        if entry.undone {
            return Err(AppError::Security(
                "该修改记录已经还原过了，不能重复覆盖".into(),
            ));
        }

        let restored = self.restore_entry(entry)?;
        entry.undone = true;
        self.save_index(workspace_id, &index)?;
        Ok(restored)
    }

    /// Rolls back a batch of checkpoint IDs strictly from newest to oldest
    /// in the workspace index so multi-step edits to the same file restore cleanly.
    pub fn undo_batch(&self, workspace_id: &str, checkpoint_ids: &[String]) -> (usize, Vec<String>) {
        if checkpoint_ids.is_empty() {
            return (0, Vec::new());
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = match self.load_index(workspace_id) {
            Ok(i) => i,
            Err(e) => return (0, vec![e.to_string()]),
        };

        let wanted: HashSet<&str> = checkpoint_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let mut matched: HashSet<String> = HashSet::new();
        let mut restored = 0usize;
        let mut errors: Vec<String> = Vec::new();

        for entry in index.entries.iter_mut().rev() {
            if entry.workspace_id != workspace_id || !wanted.contains(entry.id.as_str()) {
                continue;
            }
            matched.insert(entry.id.clone());
            if entry.undone {
                continue;
            }
            match self.restore_entry(entry) {
                Ok(_) => {
                    entry.undone = true;
                    restored += 1;
                }
                Err(e) => {
                    errors.push(format!("{}: {}", entry.id, e));
                }
            }
        }

        for id in &wanted {
            if !matched.contains(*id) {
                errors.push(format!("未找到变更快照记录 {}", id));
            }
        }

        if restored > 0 {
            if let Err(e) = self.save_index(workspace_id, &index) {
                errors.push(format!("保存变更快照记录失败: {}", e));
            }
        }

        (restored, errors)
    }

    pub fn undo_recent_minutes(
        &self,
        workspace_id: &str,
        minutes: u64,
    ) -> Result<usize, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = now_unix_secs().saturating_sub(minutes.saturating_mul(60));
        let mut index = self.load_index(workspace_id)?;
        let mut count = 0usize;

        for entry in index.entries.iter_mut().rev() {
            if entry.undone || entry.ts_unix_secs < cutoff {
                continue;
            }
            self.restore_entry(entry)?;
            entry.undone = true;
            count += 1;
        }
        self.save_index(workspace_id, &index)?;
        Ok(count)
    }

    pub fn list_recent_entries(&self, workspace_id: &str, limit: usize) -> Vec<CheckpointSummary> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(index) = self.load_index(workspace_id) else {
            return Vec::new();
        };
        let cap = limit.clamp(1, 50);
        index
            .entries
            .into_iter()
            .rev()
            .take(cap)
            .map(|e| {
                let target_name = e
                    .target_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("文件")
                    .to_string();
                CheckpointSummary {
                    id: e.id,
                    ts_unix_secs: e.ts_unix_secs,
                    op: e.op,
                    target_name,
                    target_path: e.target_path.display().to_string(),
                    existed_before: e.existed_before,
                    undone: e.undone,
                }
            })
            .collect()
    }

    pub fn delete_to_trash(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
    ) -> Result<String, AppError> {
        let cp_id = self.snapshot_tx_before_mutation(workspace_id, path, "delete", None)?;
        if let Err(e) = trash::delete(path.as_path()) {
            let _ = self.discard_checkpoint(workspace_id, &cp_id);
            return Err(AppError::Io(format!(
                "移入系统回收站失败，请检查文件是否被其他程序占用\n[技术详情] failed to move path to system trash: {}",
                e
            )));
        }
        let _ = self.record_post_write(workspace_id, &cp_id, path);
        Ok(cp_id)
    }

    pub fn discard_checkpoint(
        &self,
        workspace_id: &str,
        checkpoint_id: &str,
    ) -> Result<bool, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut tx_map = self.in_flight_tx.lock().unwrap_or_else(|p| p.into_inner());
            tx_map.remove(checkpoint_id);
        }
        let mut index = self.load_index(workspace_id)?;
        let before = index.entries.len();
        index
            .entries
            .retain(|e| !(e.id == checkpoint_id && e.workspace_id == workspace_id));
        if index.entries.len() < before {
            self.save_index(workspace_id, &index)?;
            let _ = self.enforce_lru_cap();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn scoped(&self, guard: Arc<crate::security::path_guard::PathGuard>) -> Self {
        Self { guard: Some(guard), ..self.clone() }
    }

    pub fn contains_id(&self, ws: &str, id: &str) -> bool {
        let _lock = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.load_index(ws).is_ok_and(|index| index.entries.iter()
            .any(|entry| entry.workspace_id == ws && entry.id == id))
    }

    fn restore_entry(&self, entry: &CheckpointEntry) -> Result<PathBuf, AppError> {
        // 禁止利用恢复功能重建 HardBlocked 系统快捷方式或外壳文件
        if (entry.existed_before
            && crate::security::write_policy::is_hard_blocked_target_path(&entry.target_path))
            || entry
                .moved_from
                .as_deref()
                .is_some_and(crate::security::write_policy::is_hard_blocked_target_path)
        {
            return Err(AppError::Security(
                "安全策略禁止通过历史快照还原或重建系统快捷方式/外壳文件\n[技术详情] CHECKPOINT_HARDBLOCKED_RESTORE_FORBIDDEN".into(),
            ));
        }

        if let Some(guard) = &self.guard {
            for target in std::iter::once(&entry.target_path).chain(entry.moved_from.iter()) {
                let raw = target.to_string_lossy();
                let scoped = guard.extra_for(&raw).unwrap_or_else(|| Arc::clone(guard));
                let checked = scoped.validate_delete(&raw).map_err(|e| AppError::Security(e.to_string()))?;
                if scoped.read_only || checked.as_path() != target || !target.is_absolute()
                    || crate::config::compute_workspace_id(scoped.canonical_root()) != entry.workspace_id {
                    return Err(AppError::Security("目标已更改或不在可写工作区".into()));
                }
            }
        }

        // 恢复前检测人工修改漂移冲突，绝不静默覆盖用户改动
        if let Some(conflict) = detect_restore_conflict(entry)? {
            let detail = serde_json::to_string(&conflict).unwrap_or_default();
            return Err(AppError::State(format!(
                "{}\n[技术详情] CHECKPOINT_DRIFT_CONFLICT: {}",
                conflict.reason, detail
            )));
        }

        if let Some(ref orig) = entry.moved_from {
            if entry.target_path.exists() {
                if entry.existed_before {
                    if let Some(ref sha) = entry.blob_sha256 {
                        let blob_path = self.blobs_dir.join(sha);
                        if !blob_path.exists() {
                            return Err(AppError::Io(format!(
                                "目标覆盖前快照已被清理，无法安全还原\n[技术详情] checkpoint blob {} was evicted",
                                sha
                            )));
                        }
                        let bytes = fs::read(&blob_path)?;
                        if crate::crypto_util::sha256_hex(&bytes) != *sha {
                            return Err(AppError::Io(
                                "快照内容校验失败，已中止还原\n[技术详情] checkpoint blob hash mismatch".into(),
                            ));
                        }
                        if let Some(parent) = orig.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::rename(&entry.target_path, orig)?;
                        crate::config::atomic_write_bytes(&entry.target_path, &bytes)?;
                        return Ok(orig.clone());
                    }
                }
                if let Some(parent) = orig.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&entry.target_path, orig)?;
                return Ok(orig.clone());
            }
        }

        if entry.existed_before {
            let Some(ref sha) = entry.blob_sha256 else {
                if entry.op == "delete" {
                    return Err(AppError::Io(
                        "这个被删文件夹当时已直接移入系统回收站，请打开电脑「回收站」右键还原\n[技术详情] whole-directory delete has no file blob; target was moved to OS trash".into(),
                    ));
                }
                return Err(AppError::Io("快照内容缺失，无法还原\n[技术详情] checkpoint blob missing for file restore".into()));
            };
            let blob_path = self.blobs_dir.join(sha);
            if !blob_path.exists() {
                return Err(AppError::Io(format!("快照已被清理，无法还原\n[技术详情] checkpoint blob {} was evicted", sha)));
            }
            let data = fs::read(&blob_path)?;
            if crate::crypto_util::sha256_hex(&data) != *sha {
                return Err(AppError::Io(
                    "快照内容校验失败，已中止还原\n[技术详情] checkpoint blob hash mismatch".into(),
                ));
            }
            if let Some(parent) = entry.target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            crate::config::atomic_write_bytes(&entry.target_path, &data)?;
        } else if entry.target_path.exists() {
            if entry.target_path.is_dir() {
                fs::remove_dir_all(&entry.target_path)?;
            } else {
                fs::remove_file(&entry.target_path)?;
            }
        }
        Ok(entry.target_path.clone())
    }

    fn index_path(&self, workspace_id: &str) -> PathBuf {
        self.workspaces_dir.join(workspace_id).join("index.json")
    }

    fn load_index(&self, workspace_id: &str) -> Result<WorkspaceIndex, AppError> {
        let p = self.index_path(workspace_id);
        if !p.exists() {
            return Ok(WorkspaceIndex::default());
        }
        let raw = fs::read_to_string(&p)?;
        Ok(serde_json::from_slice(raw.as_bytes())?)
    }

    fn save_index(&self, workspace_id: &str, index: &WorkspaceIndex) -> Result<(), AppError> {
        let p = self.index_path(workspace_id);
        let bytes = serde_json::to_vec(index)?;
        crate::config::atomic_write_bytes(&p, &bytes)
    }

    fn enforce_lru_cap(&self) -> Result<(), AppError> {
        self.enforce_lru_cap_excluding(&HashSet::new())
    }

    fn enforce_lru_cap_excluding(&self, current_tx_protected: &HashSet<String>) -> Result<(), AppError> {
        let mut protected = current_tx_protected.clone();
        {
            let tx_map = self.in_flight_tx.lock().unwrap_or_else(|p| p.into_inner());
            for hashes in tx_map.values() {
                for h in hashes {
                    protected.insert(h.clone());
                }
            }
        }

        let mut blobs: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total: u64 = 0;

        for ent in fs::read_dir(&self.blobs_dir)? {
            let ent = ent?;
            let meta = ent.metadata()?;
            if meta.is_file() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                total = total.saturating_add(len);
                blobs.push((ent.path(), len, mtime));
            }
        }

        if total <= self.max_bytes {
            return Ok(());
        }

        // Collect all active references ordered oldest -> newest across workspaces
        let mut ref_order: Vec<String> = Vec::new();
        let mut referenced: HashSet<String> = HashSet::new();
        if let Ok(ws_dirs) = fs::read_dir(&self.workspaces_dir) {
            let mut all_entries: Vec<(u64, String)> = Vec::new();
            for d in ws_dirs.flatten() {
                let idx_path = d.path().join("index.json");
                if let Ok(raw) = fs::read_to_string(&idx_path) {
                    if let Ok(idx) = serde_json::from_slice::<WorkspaceIndex>(raw.as_bytes()) {
                        for e in idx.entries {
                            if let Some(sha) = e.blob_sha256 {
                                referenced.insert(sha.clone());
                                all_entries.push((e.ts_unix_secs, sha));
                            }
                            if let Some(src_sha) = e.moved_from_sha256 {
                                referenced.insert(src_sha.clone());
                                all_entries.push((e.ts_unix_secs, src_sha));
                            }
                        }
                    }
                }
            }
            all_entries.sort_by_key(|(ts, _)| *ts);
            for (_, sha) in all_entries {
                ref_order.push(sha);
            }
        }

        // First evict unreferenced blobs oldest-first (never evict active tx protected blobs)
        blobs.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, len, _) in &blobs {
            if total <= self.max_bytes {
                break;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !protected.contains(name) && !referenced.contains(name) && fs::remove_file(path).is_ok() {
                total = total.saturating_sub(*len);
            }
        }

        // If still over cap, evict oldest referenced blobs (never evict active tx protected blobs)
        if total > self.max_bytes {
            let mut evicted = HashSet::new();
            for sha in ref_order {
                if total <= self.max_bytes {
                    break;
                }
                if protected.contains(&sha) || !evicted.insert(sha.clone()) {
                    continue;
                }
                let p = self.blobs_dir.join(&sha);
                if let Ok(meta) = fs::metadata(&p) {
                    let len = meta.len();
                    if fs::remove_file(&p).is_ok() {
                        total = total.saturating_sub(len);
                    }
                }
            }
        }

        // Fallback for non-protected remaining blobs if any still exceed cap
        if total > self.max_bytes {
            for (path, len, _) in blobs {
                if total <= self.max_bytes {
                    break;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !protected.contains(name) && path.exists() && fs::remove_file(&path).is_ok() {
                    total = total.saturating_sub(len);
                }
            }
        }

        Ok(())
    }
}

fn sha256_file(path: &Path) -> Result<String, AppError> {
    let bytes = fs::read(path)?;
    Ok(crate::crypto_util::sha256_hex(&bytes))
}

fn detect_restore_conflict(entry: &CheckpointEntry) -> Result<Option<CheckpointConflict>, AppError> {
    if let Some(ref orig) = entry.moved_from {
        if entry.post_write_absent && (orig.exists() || fs::symlink_metadata(orig).is_ok()) {
            let actual = if orig.is_file() {
                sha256_file(orig).ok()
            } else {
                None
            };
            return Ok(Some(CheckpointConflict {
                code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                checkpoint_id: entry.id.clone(),
                target_path: orig.display().to_string(),
                expected_sha256: None,
                actual_sha256: actual,
                reason: "原路径在移动后已被人工新建或修改，继续还原将覆盖当前文件".to_string(),
            }));
        }
        if let Some(ref expected_dst) = entry.post_write_sha256 {
            match fs::symlink_metadata(&entry.target_path) {
                Err(_) => {
                    return Ok(Some(CheckpointConflict {
                        code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                        checkpoint_id: entry.id.clone(),
                        target_path: entry.target_path.display().to_string(),
                        expected_sha256: Some(expected_dst.clone()),
                        actual_sha256: None,
                        reason: "移动后的目标文件已被人工删除或移走，无法安全还原".to_string(),
                    }));
                }
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                    return Ok(Some(CheckpointConflict {
                        code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                        checkpoint_id: entry.id.clone(),
                        target_path: entry.target_path.display().to_string(),
                        expected_sha256: Some(expected_dst.clone()),
                        actual_sha256: None,
                        reason: "移动后的目标文件已被人工替换为目录或符号链接，为防误删已拒绝还原"
                            .to_string(),
                    }));
                }
                Ok(_) => {
                    let actual = sha256_file(&entry.target_path)?;
                    if &actual != expected_dst {
                        return Ok(Some(CheckpointConflict {
                            code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                            checkpoint_id: entry.id.clone(),
                            target_path: entry.target_path.display().to_string(),
                            expected_sha256: Some(expected_dst.clone()),
                            actual_sha256: Some(actual),
                            reason: "移动后的目标文件在操作后已被人工修改，已阻止静默覆盖"
                                .to_string(),
                        }));
                    }
                }
            }
        }
        return Ok(None);
    }

    if entry.op == "delete" && entry.post_write_absent {
        if entry.target_path.exists() || fs::symlink_metadata(&entry.target_path).is_ok() {
            let actual = if entry.target_path.is_file() {
                sha256_file(&entry.target_path).ok()
            } else {
                None
            };
            return Ok(Some(CheckpointConflict {
                code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                checkpoint_id: entry.id.clone(),
                target_path: entry.target_path.display().to_string(),
                expected_sha256: None,
                actual_sha256: actual,
                reason: "文件在删除后已被人工重新创建，继续还原会覆盖你的后续改动".to_string(),
            }));
        }
        return Ok(None);
    }

    if let Some(ref expected_post) = entry.post_write_sha256 {
        match fs::symlink_metadata(&entry.target_path) {
            Err(_) => {
                return Ok(Some(CheckpointConflict {
                    code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                    checkpoint_id: entry.id.clone(),
                    target_path: entry.target_path.display().to_string(),
                    expected_sha256: Some(expected_post.clone()),
                    actual_sha256: None,
                    reason: "文件在 AI 写入后已被人工删除或移走，无法按原快照安全还原".to_string(),
                }));
            }
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Ok(Some(CheckpointConflict {
                    code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                    checkpoint_id: entry.id.clone(),
                    target_path: entry.target_path.display().to_string(),
                    expected_sha256: Some(expected_post.clone()),
                    actual_sha256: None,
                    reason: "原文件在 AI 写入后已被人工替换为目录或符号链接，为防误删用户目录已拒绝还原"
                        .to_string(),
                }));
            }
            Ok(_) => {
                let actual = sha256_file(&entry.target_path)?;
                if &actual != expected_post {
                    return Ok(Some(CheckpointConflict {
                        code: "CHECKPOINT_DRIFT_CONFLICT".to_string(),
                        checkpoint_id: entry.id.clone(),
                        target_path: entry.target_path.display().to_string(),
                        expected_sha256: Some(expected_post.clone()),
                        actual_sha256: Some(actual),
                        reason: "文件在 AI 写入后已被人工修改，为防静默覆盖已拒绝还原".to_string(),
                    }));
                }
            }
        }
    }

    Ok(None)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod batch_undo_tests {
    use super::*;
    use crate::security::path_guard::PathGuard;

    #[test]
    fn undo_batch_restores_multi_step_edits_newest_to_oldest() {
        let ws = tempfile::tempdir().unwrap();
        let cp_dir = tempfile::tempdir().unwrap();
        let file = ws.path().join("demo.txt");
        fs::write(&file, "v0").unwrap();

        let guard = PathGuard::new(ws.path()).unwrap();
        let store = CheckpointStore::new(cp_dir.path(), 4 * 1024 * 1024).unwrap();
        let canon = guard.validate_write("demo.txt").unwrap();

        let cp1 = store
            .snapshot_before_mutation("ws_batch", &canon, "edit", None)
            .unwrap();
        fs::write(&file, "v1").unwrap();
        let cp2 = store
            .snapshot_before_mutation("ws_batch", &canon, "edit", None)
            .unwrap();
        fs::write(&file, "v2").unwrap();

        // Pass in chronological order [cp1, cp2]: undo_batch must restore cp2 -> cp1 -> "v0"
        let (restored, errors) =
            store.undo_batch("ws_batch", &[cp1, cp2, "cp_nonexistent".to_string()]);
        assert_eq!(restored, 2);
        assert_eq!(errors.len(), 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "v0");
    }

    #[test]
    fn undo_whole_directory_delete_returns_trash_guidance_without_marking_undone() {
        let ws = tempfile::tempdir().unwrap();
        let cp_dir = tempfile::tempdir().unwrap();
        let subdir = ws.path().join("dir_delete_e09");
        fs::create_dir_all(&subdir).unwrap();
        fs::write(subdir.join("inner.txt"), "hello").unwrap();

        let guard = PathGuard::new(ws.path()).unwrap();
        let store = CheckpointStore::new(cp_dir.path(), 4 * 1024 * 1024).unwrap();
        let canon = guard.validate_write("dir_delete_e09").unwrap();

        let cp_id = store
            .snapshot_before_mutation("ws_dir_del", &canon, "delete", None)
            .unwrap();
        fs::remove_dir_all(&subdir).unwrap();

        let err = store.undo_single("ws_dir_del", &cp_id).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("回收站"), "expected trash guidance, got: {}", msg);
        assert!(msg.contains("\n[技术详情]"), "expected tech details split, got: {}", msg);

        let recent = store.list_recent_entries("ws_dir_del", 10);
        let item = recent.iter().find(|e| e.id == cp_id).unwrap();
        assert!(!item.undone, "failed dir undo must keep undone = false");
    }

    #[test]
    fn discard_checkpoint_removes_failed_mutation_ghost_entry() {
        let ws = tempfile::tempdir().unwrap();
        let cp_dir = tempfile::tempdir().unwrap();
        let file = ws.path().join("ghost.txt");
        fs::write(&file, "content").unwrap();

        let guard = PathGuard::new(ws.path()).unwrap();
        let store = CheckpointStore::new(cp_dir.path(), 4 * 1024 * 1024).unwrap();
        let canon = guard.validate_write("ghost.txt").unwrap();

        let cp_id = store
            .snapshot_before_mutation("ws_discard", &canon, "move", None)
            .unwrap();
        assert_eq!(store.list_recent_entries("ws_discard", 10).len(), 1);

        assert!(store.discard_checkpoint("ws_discard", &cp_id).unwrap());
        assert!(!store.discard_checkpoint("ws_discard", &cp_id).unwrap());
        assert!(store.list_recent_entries("ws_discard", 10).is_empty());
    }
}
