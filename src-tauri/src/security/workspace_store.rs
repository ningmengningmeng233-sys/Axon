use crate::config::{compute_workspace_id, AppConfig};
use crate::security::path_guard::PathGuard;
use crate::AppError;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

pub struct ActiveWorkspace {
    pub workspace_id: String,
    pub path_guard: Arc<PathGuard>,
    pub read_only: bool,
}

/// 实例级工作区状态与变更锁容器。
///
/// 使多个独立 `AppRuntimeState` 实例（包括并发测试）拥有完全隔离的
/// 工作区切换与策略变更串行锁，彻底消除进程级全局静态锁竞争。
pub struct WorkspaceStore {
    active: RwLock<Arc<ActiveWorkspace>>,
    change_lock: Mutex<()>,
}

impl WorkspaceStore {
    pub fn new(initial: ActiveWorkspace) -> Self {
        Self {
            active: RwLock::new(Arc::new(initial)),
            change_lock: Mutex::new(()),
        }
    }

    pub fn active(&self) -> Arc<ActiveWorkspace> {
        Arc::clone(&self.active.read().unwrap_or_else(|p| p.into_inner()))
    }

    pub fn swap_active(&self, next: ActiveWorkspace) {
        *self.active.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(next);
    }

    pub fn lock_change(&self) -> MutexGuard<'_, ()> {
        self.change_lock.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub(crate) fn build_guard(
    root: &Path,
    cfg: &AppConfig,
    data: Option<&Path>,
    startup: bool,
) -> Result<Arc<PathGuard>, AppError> {
    let mut guard = PathGuard::new(root)?;
    if let Some(path) = data {
        guard.protect_data(path);
    }
    for p in &cfg.extra_workspaces {
        let pol = cfg.policy_for_workspace(&compute_workspace_id(p));
        if let Err(e) = guard.add_root(
            p,
            pol.read_only,
            pol.auto_approve_normal_writes,
            pol.auto_approve_readonly_cmds,
        ) {
            // An unplugged drive must not prevent startup or widen access.
            if !startup {
                return Err(e);
            }
        }
    }
    Ok(Arc::new(guard))
}

pub(crate) fn sync_extra_workspaces_full_auto(
    cfg: &mut AppConfig,
    active_ws: &str,
    exclude_ws: &str,
    enabled: bool,
) -> (Vec<String>, bool) {
    let mut synced_ids = Vec::new();
    let mut changed = false;
    let extra_paths = cfg.extra_workspaces.clone();
    for extra_path in extra_paths {
        let extra_id = compute_workspace_id(&extra_path);
        if extra_id == exclude_ws || extra_id == active_ws {
            continue;
        }
        let mut extra_pol = cfg.policy_for_workspace(&extra_id);
        if extra_pol.read_only {
            continue;
        }
        if extra_pol.full_auto != enabled || (enabled && !extra_pol.trusted_auto_approve) {
            extra_pol.full_auto = enabled;
            if enabled {
                extra_pol.trusted_auto_approve = true;
            }
            cfg.set_workspace_policy(&extra_id, extra_pol);
            changed = true;
        }
        synced_ids.push(extra_id);
    }
    if changed {
        let active_pol = cfg.policy_for_workspace(active_ws);
        cfg.auto_approve_readonly_cmds = active_pol.auto_approve_readonly_cmds;
        cfg.auto_approve_normal_writes = active_pol.auto_approve_normal_writes;
    }
    (synced_ids, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn workspace_store_isolates_change_locks_and_swaps_active_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let a_dir = dir.path().join("a");
        let b_dir = dir.path().join("b");
        std::fs::create_dir(&a_dir).unwrap();
        std::fs::create_dir(&b_dir).unwrap();

        let guard_a = Arc::new(PathGuard::new(&a_dir).unwrap());
        let guard_b = Arc::new(PathGuard::new(&b_dir).unwrap());
        let id_a = compute_workspace_id(guard_a.canonical_root());
        let id_b = compute_workspace_id(guard_b.canonical_root());

        let store_a = Arc::new(WorkspaceStore::new(ActiveWorkspace {
            workspace_id: id_a.clone(),
            path_guard: Arc::clone(&guard_a),
            read_only: false,
        }));
        let store_b = Arc::new(WorkspaceStore::new(ActiveWorkspace {
            workspace_id: id_b.clone(),
            path_guard: Arc::clone(&guard_b),
            read_only: false,
        }));

        let _lock_a = store_a.lock_change();
        let store_b_thread = Arc::clone(&store_b);
        let guard_a_thread = Arc::clone(&guard_a);
        let id_a_thread = id_a.clone();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _lock_b = store_b_thread.lock_change();
            store_b_thread.swap_active(ActiveWorkspace {
                workspace_id: id_a_thread,
                path_guard: guard_a_thread,
                read_only: true,
            });
            tx.send(()).unwrap();
        });

        rx.recv_timeout(Duration::from_secs(2))
            .expect("independent WorkspaceStore change_lock must not block");
        handle.join().unwrap();

        assert_eq!(store_a.active().workspace_id, id_a);
        assert!(!store_a.active().read_only);
        assert_eq!(store_b.active().workspace_id, id_a);
        assert!(store_b.active().read_only);
    }
}
