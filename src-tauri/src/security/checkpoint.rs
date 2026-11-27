use crate::security::path_guard::CanonicalPath;
use crate::AppError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointEntry {
    id: String,
    workspace_id: String,
    ts_unix_secs: u64,
    op: String,
    target_path: PathBuf,
    existed_before: bool,
    blob_sha256: Option<String>,
    moved_from: Option<PathBuf>,
    undone: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct WorkspaceIndex {
    entries: Vec<CheckpointEntry>,
}

#[derive(Clone)]
pub struct CheckpointStore {
    root: PathBuf,
    blobs_dir: PathBuf,
    workspaces_dir: PathBuf,
    max_bytes: u64,
    lock: Arc<Mutex<()>>,
}

impl CheckpointStore {
    pub fn new(checkpoints_root: &Path, max_bytes: u64) -> Result<Self, AppError> {
        let blobs_dir = checkpoints_root.join("blobs");
        let workspaces_dir = checkpoints_root.join("workspaces");
        fs::create_dir_all(&blobs_dir)?;
        fs::create_dir_all(&workspaces_dir)?;
        Ok(Self {
            root: checkpoints_root.to_path_buf(),
            blobs_dir,
            workspaces_dir,
            max_bytes: max_bytes.max(1),
            lock: Arc::new(Mutex::new(())),
        })
    }

    pub fn snapshot_before_mutation(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
        op: &str,
        moved_from: Option<&Path>,
    ) -> Result<String, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let target = path.as_path();
        let existed_before = target.exists();
        let mut blob_sha256 = None;

        if existed_before && target.is_file() {
            let bytes = fs::read(target)?;
            let hash = hex::encode(Sha256::digest(&bytes));
            let blob_path = self.blobs_dir.join(&hash);
            if !blob_path.exists() {
                fs::write(&blob_path, &bytes)?;
            }
            blob_sha256 = Some(hash);
        }

        let id = format!("cp_{}", uuid::Uuid::new_v4().simple());
        let entry = CheckpointEntry {
            id: id.clone(),
            workspace_id: workspace_id.to_string(),
            ts_unix_secs: now_unix_secs(),
            op: op.to_string(),
            target_path: target.to_path_buf(),
            existed_before,
            blob_sha256,
            moved_from: moved_from.map(|p| p.to_path_buf()),
            undone: false,
        };

        let mut index = self.load_index(workspace_id)?;
        index.entries.push(entry);
        self.save_index(workspace_id, &index)?;
        self.enforce_lru_cap()?;

        Ok(id)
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
                "checkpoint {} not found in workspace {}",
                checkpoint_id, workspace_id
            )));
        };

        let restored = self.restore_entry(entry)?;
        entry.undone = true;
        self.save_index(workspace_id, &index)?;
        Ok(restored)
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

    pub fn delete_to_trash(
        &self,
        workspace_id: &str,
        path: &CanonicalPath,
    ) -> Result<String, AppError> {
        let cp_id = self.snapshot_before_mutation(workspace_id, path, "delete", None)?;
        trash::delete(path.as_path()).map_err(|e| {
            AppError::Io(format!("failed to move path to system trash: {}", e))
        })?;
        Ok(cp_id)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    fn restore_entry(&self, entry: &CheckpointEntry) -> Result<PathBuf, AppError> {
        if let Some(ref orig) = entry.moved_from {
            if entry.target_path.exists() {
                if let Some(parent) = orig.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&entry.target_path, orig)?;
                return Ok(orig.clone());
            }
        }

        if entry.existed_before {
            let Some(ref sha) = entry.blob_sha256 else {
                return Err(AppError::Io("checkpoint blob missing for file restore".into()));
            };
            let blob_path = self.blobs_dir.join(sha);
            if !blob_path.exists() {
                return Err(AppError::Io(format!("checkpoint blob {} was evicted", sha)));
            }
            let data = fs::read(&blob_path)?;
            if let Some(parent) = entry.target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&entry.target_path, data)?;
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
        Ok(serde_json::from_str(&raw)?)
    }

    fn save_index(&self, workspace_id: &str, index: &WorkspaceIndex) -> Result<(), AppError> {
        let p = self.index_path(workspace_id);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(index)?;
        fs::write(&p, bytes)?;
        Ok(())
    }

    fn enforce_lru_cap(&self) -> Result<(), AppError> {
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
                    if let Ok(idx) = serde_json::from_str::<WorkspaceIndex>(&raw) {
                        for e in idx.entries {
                            if let Some(sha) = e.blob_sha256 {
                                referenced.insert(sha.clone());
                                all_entries.push((e.ts_unix_secs, sha));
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

        // First evict unreferenced blobs oldest-first
        blobs.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, len, _) in &blobs {
            if total <= self.max_bytes {
                break;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !referenced.contains(name) && fs::remove_file(path).is_ok() {
                total = total.saturating_sub(*len);
            }
        }

        // If still over cap, evict oldest referenced blobs until strictly within max_bytes
        if total > self.max_bytes {
            let mut evicted = HashSet::new();
            for sha in ref_order {
                if total <= self.max_bytes {
                    break;
                }
                if !evicted.insert(sha.clone()) {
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

        // Fallback if any remaining blobs still exceed cap
        if total > self.max_bytes {
            for (path, len, _) in blobs {
                if total <= self.max_bytes {
                    break;
                }
                if path.exists() && fs::remove_file(&path).is_ok() {
                    total = total.saturating_sub(len);
                }
            }
        }

        Ok(())
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
