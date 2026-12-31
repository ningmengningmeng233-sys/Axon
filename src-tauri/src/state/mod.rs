mod builder;
mod config_ops;
mod ext;
mod runtime_ops;
#[cfg(test)]
mod tests;

pub use crate::security::workspace_store::ActiveWorkspace;

use crate::config::{AppConfig, AppDataPaths, SecretsBundle, SecretsStore, StoredLimitCredential, TunnelKind};
use crate::config_writer::ConfigWriter;
use crate::dto::McpClientConnectedEvent;
use crate::fs_ops::jobs::JobManager;
use crate::log_vault::LogVault;
use crate::mcp::{
    auth::AuthContext,
    bridge_fingerprint::BridgeFingerprintEngine,
    owner_notes::OwnerNotesQueue,
    server::{McpServerHandle, PinkyProxyRuntime},
    tools::AxonMcpService,
};
use crate::monitor::MonitorEngine;
use crate::native_host::NativeControlHandle;
use crate::platform::registry::WindowRegistry;
use crate::platform::PlatformDriver;
use crate::security::{
    approval::ApprovalGate,
    checkpoint::CheckpointStore,
    path_guard::PathGuard,
    workspace_store::WorkspaceStore,
};
use crate::token_stats::TokenStatsEngine;
use crate::tunnel::TunnelManager;
use crate::AppError;
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::AtomicU16;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use tokio::sync::Mutex as AsyncMutex;

pub struct AppRuntimeState {
    pub(crate) paths: Option<AppDataPaths>,
    pub(crate) config: Arc<RwLock<AppConfig>>,
    pub(crate) config_writer: ConfigWriter,
    pub(crate) secrets_store: Option<Arc<dyn SecretsStore>>,
    pub(crate) secrets: Arc<Mutex<SecretsBundle>>,
    pub(crate) limit_credentials: Arc<Mutex<HashMap<String, StoredLimitCredential>>>,
    pub(crate) needs_reauth_notice: bool,
    pub(crate) workspace_store: WorkspaceStore,
    pub(crate) approval_gate: ApprovalGate,
    pub(crate) checkpoints: CheckpointStore,
    pub(crate) jobs: JobManager,
    pub(crate) log_vault: LogVault,
    pub(crate) last_logged_online: Mutex<Option<String>>,
    pub(crate) auth: Arc<AuthContext>,
    pub(crate) mcp_service: Arc<AxonMcpService>,
    pub(crate) bridge_fp: Arc<BridgeFingerprintEngine>,
    pub(crate) dropped_files: Arc<Mutex<Vec<crate::hub::DroppedFileItem>>>,
    pub(crate) mcp_port: RwLock<u16>,
    pub(crate) mcp_server: AsyncMutex<Option<McpServerHandle>>,
    pub(crate) lan_gate: crate::hub::LanGatekeeperManager,
    pub(crate) tunnel_manager: TunnelManager,
    pub(crate) token_stats: Arc<TokenStatsEngine>,
    pub(crate) monitor: Arc<MonitorEngine>,
    pub(crate) task_watchdog: Arc<crate::monitor::task_watchdog::TaskWatchdog>,
    pub(crate) remote_config: Arc<crate::remote_config::RemoteConfigManager>,
    pub(crate) updater: Arc<crate::updater::UpdateManager>,
    pub(crate) last_mcp_connected: RwLock<Option<McpClientConnectedEvent>>,
    pub(crate) driver: Arc<dyn PlatformDriver>,
    pub(crate) windows: Arc<WindowRegistry>,
    pub(crate) owner_notes: Arc<OwnerNotesQueue>,
    pub(crate) pinky_proxy: Arc<PinkyProxyRuntime>,
    pub(crate) last_pinky_status: RwLock<Option<crate::hub::pinky::PinkyStatus>>,
    pub(crate) native_control_port: Arc<AtomicU16>,
    pub(crate) native_control: AsyncMutex<Option<NativeControlHandle>>,
    pub(crate) ext: ext::StateExt,
    #[cfg(feature = "agent-rules")]
    pub agent_rules: Arc<crate::agent_rules::AgentRulesManager>,
    #[cfg(feature = "agent-rules")]
    pub(crate) active_rules_session_id: Mutex<Option<String>>,
    #[cfg(feature = "agent-rules")]
    pub(crate) pending_rules_close_req: Mutex<Option<String>>,
    #[cfg(feature = "multi-instance")]
    pub multi_instance: Arc<crate::multi_instance::MultiInstanceManager>,
    #[cfg(all(windows, feature = "fusion-p1"))]
    pub(crate) cage_coordinator: crate::monitor::cage::CageQueryCoordinator,
}

impl Deref for AppRuntimeState {
    type Target = ext::StateExt;

    fn deref(&self) -> &Self::Target {
        &self.ext
    }
}

/// 配置与工作区加锁顺序（严禁逆序获取，否则可能引发死锁）：
///   `workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config(RwLock)`
///
/// 持锁纪律：
/// - `workspace_store.change_lock` 为实例级互斥锁，保护工作区切换、额外目录增删、
///   只读/全自动策略变更与快照恢复，不同 `AppRuntimeState` 实例之间互不阻塞；
/// - 持有 `config` 写锁期间严禁执行任何磁盘 IO；
/// - 同步写盘路径（`try_update_config_if` / `try_update_config` / `update_config`）先持
///   `CONFIG_PERSIST_LOCK`，读克隆配置并在释放读锁后执行修改与原子写盘，最后极短持有
///   `config` 写锁提交；
/// - 延迟写盘路径（`update_config_deferred`）不抢 `CONFIG_PERSIST_LOCK`，仅极短持有
///   `config` 写锁更新内存并触发 `ConfigWriter` 400ms 尾缘防抖；后台落盘时按上述锁序先持
///   `CONFIG_PERSIST_LOCK` 再实时读取最新 `config` 快照落盘。
pub(crate) static CONFIG_PERSIST_LOCK: Mutex<()> = Mutex::new(());

impl AppRuntimeState {
    pub fn ensure_cloud_connection_allowed(&self) -> Result<(), AppError> {
        if let Some(msg) = self.remote_config.cloud_block_reason() {
            return Err(AppError::State(msg));
        }
        Ok(())
    }

    pub fn mcp_token(&self) -> String {
        self.auth.mcp_token()
    }

    pub fn tunnel_kind(&self) -> TunnelKind {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .tunnel_kind
    }

    pub fn active_workspace(&self) -> Arc<ActiveWorkspace> {
        self.workspace_store.active()
    }

    pub fn active_workspace_id(&self) -> String {
        self.active_workspace().workspace_id.clone()
    }

    pub(crate) fn swap_active_workspace(&self, next: ActiveWorkspace) {
        self.workspace_store.swap_active(next);
    }

    pub(crate) fn lock_workspace_change(&self) -> MutexGuard<'_, ()> {
        self.workspace_store.lock_change()
    }

    pub fn approval_gate(&self) -> &ApprovalGate {
        &self.approval_gate
    }

    pub fn job_manager(&self) -> &JobManager {
        &self.jobs
    }

    pub fn path_guard(&self) -> Arc<PathGuard> {
        Arc::clone(&self.active_workspace().path_guard)
    }

    pub fn auth(&self) -> &Arc<AuthContext> {
        &self.auth
    }

    pub fn mcp_service(&self) -> &Arc<AxonMcpService> {
        &self.mcp_service
    }

    pub fn tunnel_manager(&self) -> &TunnelManager {
        &self.tunnel_manager
    }

    pub fn token_stats(&self) -> &Arc<TokenStatsEngine> {
        &self.token_stats
    }

    pub fn owner_notes(&self) -> &Arc<OwnerNotesQueue> {
        &self.owner_notes
    }

    pub fn dropped_files(&self) -> &Arc<Mutex<Vec<crate::hub::DroppedFileItem>>> {
        &self.dropped_files
    }

    pub fn bridge_fp(&self) -> &Arc<BridgeFingerprintEngine> {
        &self.bridge_fp
    }

    pub fn updater(&self) -> &Arc<crate::updater::UpdateManager> {
        &self.updater
    }

    pub fn delegate_manager(&self) -> &Arc<crate::mcp::tools::delegate_gemini::DelegateManager> {
        self.mcp_service.delegate_manager()
    }

    pub fn worktree_sandboxes(
        &self,
    ) -> &Arc<crate::mcp::tools::worktree_sandbox::WorktreeSandboxManager> {
        self.mcp_service.worktree_sandboxes()
    }

    #[cfg(feature = "agent-rules")]
    pub fn sync_agent_rules_instance_mounts(&self) {
        #[cfg(feature = "multi-instance")]
        {
            if let Ok(targets) = self.multi_instance.list_instance_rule_targets() {
                let mounts = targets
                    .into_iter()
                    .map(|t| crate::agent_rules::registry::InstanceRuleMount {
                        instance_id: t.instance_id,
                        adapter_id: t.adapter_id,
                        display_index: t.display_index,
                        root_dir: t.rules_root_dir,
                        rules_file_path: Some(t.rules_file_path),
                    })
                    .collect();
                self.agent_rules.set_instance_mounts(mounts);
            }
        }
    }
}

pub(crate) fn now_unix_secs() -> u64 {
    crate::infra::time::now_unix_secs()
}
