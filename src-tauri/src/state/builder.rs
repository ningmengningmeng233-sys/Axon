use super::ext::StateExt;
use super::{now_unix_secs, ActiveWorkspace, AppRuntimeState};
use crate::config::{
    compute_workspace_id, default_secrets_store, ensure_webquota_secrets, generate_mcp_token_192bit,
    load_or_rotate_secrets, AppConfig, AppDataPaths, CurrencyCode, SecretsBundle, SecretsStore,
    StoredLimitCredential, WorkspaceBookmark, WorkspaceSafetyPolicy,
};
use crate::config_writer::ConfigWriter;
use crate::fs_ops::jobs::JobManager;
use crate::log_vault::LogVault;
use crate::mcp::{
    auth::AuthContext,
    bridge_fingerprint::BridgeFingerprintEngine,
    owner_notes::OwnerNotesQueue,
    server::PinkyProxyRuntime,
    tools::{AxonMcpService, McpToolsPolicy},
};
use crate::monitor::MonitorEngine;
use crate::platform::registry::WindowRegistry;
use crate::platform::{default_driver, PlatformDriver};
use crate::security::{
    approval::{ApprovalGate, ApprovalRequest},
    checkpoint::CheckpointStore,
    path_guard::PathGuard,
    workspace_store::{build_guard, WorkspaceStore},
};
use crate::token_stats::TokenStatsEngine;
use crate::tunnel::TunnelManager;
use crate::AppError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU16;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::Mutex as AsyncMutex;

struct AssembleStateParams {
    paths: Option<AppDataPaths>,
    config: AppConfig,
    config_file: Option<PathBuf>,
    secrets_store: Option<Arc<dyn SecretsStore>>,
    secrets: Arc<Mutex<SecretsBundle>>,
    limit_credentials: Arc<Mutex<HashMap<String, StoredLimitCredential>>>,
    needs_reauth_notice: bool,
    workspace_id: String,
    guard: Arc<PathGuard>,
    read_only: bool,
    mcp_policy: McpToolsPolicy,
    approval_gate: ApprovalGate,
    approval_sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync>,
    checkpoints: CheckpointStore,
    jobs: JobManager,
    log_vault: LogVault,
    auth: Arc<AuthContext>,
    bridge_fp_root: Option<PathBuf>,
    data_bin_dir: Option<PathBuf>,
    hot_swap_guard: bool,
    mcp_port: u16,
    tunnel_manager: TunnelManager,
    token_stats: Arc<TokenStatsEngine>,
    monitor: Arc<MonitorEngine>,
    task_watchdog: Arc<crate::monitor::task_watchdog::TaskWatchdog>,
    remote_config: Arc<crate::remote_config::RemoteConfigManager>,
    updater: Arc<crate::updater::UpdateManager>,
    driver: Arc<dyn PlatformDriver>,
    pinky_proxy: Arc<PinkyProxyRuntime>,
    ext: StateExt,
    #[cfg(feature = "agent-rules")]
    agent_rules: Arc<crate::agent_rules::AgentRulesManager>,
    #[cfg(feature = "multi-instance")]
    multi_instance: Arc<crate::multi_instance::MultiInstanceManager>,
}

fn assemble_state(p: AssembleStateParams) -> Result<AppRuntimeState, AppError> {
    p.ext.attach_monitor(&p.monitor);

    let mcp_service = Arc::new(AxonMcpService::new_with_token_stats(
        p.guard.canonical_root(),
        p.read_only,
        p.mcp_policy,
        p.approval_gate.clone(),
        p.approval_sink,
        p.checkpoints.clone(),
        p.jobs.clone(),
        p.log_vault.clone(),
        Arc::clone(&p.token_stats),
    )?);

    if p.hot_swap_guard {
        mcp_service.hot_swap_path_guard(Arc::clone(&p.guard));
    }
    let bridge_fp = Arc::new(BridgeFingerprintEngine::new(p.bridge_fp_root));
    mcp_service.set_bridge_fp(Arc::clone(&bridge_fp));
    let dropped_files = Arc::new(Mutex::new(Vec::new()));
    mcp_service.set_dropped_files(Arc::clone(&dropped_files));
    if p.data_bin_dir.is_some() {
        mcp_service.set_data_bin_dir(p.data_bin_dir);
    }
    let owner_notes = Arc::new(OwnerNotesQueue::new());
    mcp_service.set_owner_notes(Arc::clone(&owner_notes));

    let config = Arc::new(RwLock::new(p.config));
    let config_writer = ConfigWriter::new(
        Arc::clone(&config),
        p.config_file,
        Some(p.log_vault.clone()),
    );
    let workspace_store = WorkspaceStore::new(ActiveWorkspace {
        workspace_id: p.workspace_id,
        path_guard: p.guard,
        read_only: p.read_only,
    });

    Ok(AppRuntimeState {
        paths: p.paths,
        config,
        config_writer,
        secrets_store: p.secrets_store,
        secrets: p.secrets,
        limit_credentials: p.limit_credentials,
        needs_reauth_notice: p.needs_reauth_notice,
        workspace_store,
        approval_gate: p.approval_gate,
        checkpoints: p.checkpoints,
        jobs: p.jobs,
        log_vault: p.log_vault,
        last_logged_online: Mutex::new(None),
        auth: p.auth,
        mcp_service,
        bridge_fp,
        dropped_files,
        mcp_port: RwLock::new(p.mcp_port),
        mcp_server: AsyncMutex::new(None),
        lan_gate: crate::hub::LanGatekeeperManager::default(),
        tunnel_manager: p.tunnel_manager,
        token_stats: p.token_stats,
        monitor: p.monitor,
        task_watchdog: p.task_watchdog,
        remote_config: p.remote_config,
        updater: p.updater,
        last_mcp_connected: RwLock::new(None),
        driver: p.driver,
        windows: Arc::new(WindowRegistry::new()),
        owner_notes,
        pinky_proxy: p.pinky_proxy,
        last_pinky_status: RwLock::new(None),
        native_control_port: Arc::new(AtomicU16::new(0)),
        native_control: AsyncMutex::new(None),
        ext: p.ext,
        #[cfg(feature = "agent-rules")]
        agent_rules: p.agent_rules,
        #[cfg(feature = "agent-rules")]
        active_rules_session_id: Mutex::new(None),
        #[cfg(feature = "agent-rules")]
        pending_rules_close_req: Mutex::new(None),
        #[cfg(feature = "multi-instance")]
        multi_instance: p.multi_instance,
        #[cfg(all(windows, feature = "fusion-p1"))]
        cage_coordinator: crate::monitor::cage::CageQueryCoordinator::new(),
    })
}

impl AppRuntimeState {
    pub fn new_for_test(initial_root: &Path) -> Self {
        Self::new_for_test_with_approval(initial_root, ApprovalGate::new_default())
    }

    pub fn new_for_test_with_approval(initial_root: &Path, gate: ApprovalGate) -> Self {
        let driver = default_driver();
        let guard = Arc::new(PathGuard::new(initial_root).expect("PathGuard::new"));
        let ws_id = compute_workspace_id(guard.canonical_root());
        let token = generate_mcp_token_192bit();
        let secrets = Arc::new(Mutex::new(SecretsBundle {
            mcp_token: token.clone(),
            ..Default::default()
        }));

        let tmp_dir = std::env::temp_dir().join(format!(
            "axon_desktop_runtime_{}",
            uuid::Uuid::new_v4()
        ));
        let log_vault = LogVault::new(&tmp_dir.join("logs"), 200).expect("LogVault");
        let checkpoints =
            CheckpointStore::new(&tmp_dir.join("checkpoints"), 20 * 1024 * 1024).expect("Checkpoint");
        let jobs = JobManager::new(Arc::clone(&driver));
        let auth = Arc::new(AuthContext::new(token, Vec::new(), None, None));
        let token_stats = Arc::new(TokenStatsEngine::new_in_memory());
        let gate_sink = gate.clone();
        let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(move |req| {
            gate_sink.resolve(&req.id, false, false);
        });

        let ext = StateExt::for_test(&tmp_dir);
        #[cfg(feature = "agent-rules")]
        let agent_rules = Arc::new(crate::agent_rules::AgentRulesManager::new(tmp_dir.clone()));
        #[cfg(feature = "multi-instance")]
        let multi_instance = Arc::new(crate::multi_instance::MultiInstanceManager::new(
            tmp_dir.clone(),
        ));
        let monitor = Arc::new(MonitorEngine::new_in_memory(CurrencyCode::CNY));

        let mut cfg = AppConfig::default();
        cfg.active_workspace = Some(guard.canonical_root().to_path_buf());
        cfg.set_workspace_policy(&ws_id, WorkspaceSafetyPolicy::default());
        cfg.record_workspace(WorkspaceBookmark {
            workspace_id: ws_id.clone(),
            path: guard.canonical_root().to_path_buf(),
            read_only: false,
            last_used_unix: now_unix_secs(),
        });

        assemble_state(AssembleStateParams {
            paths: None,
            config: cfg,
            config_file: None,
            secrets_store: None,
            secrets,
            limit_credentials: Arc::new(Mutex::new(HashMap::new())),
            needs_reauth_notice: false,
            workspace_id: ws_id,
            guard,
            read_only: false,
            mcp_policy: McpToolsPolicy::default(),
            approval_gate: gate,
            approval_sink: sink,
            checkpoints,
            jobs,
            log_vault,
            auth,
            bridge_fp_root: None,
            data_bin_dir: None,
            hot_swap_guard: false,
            mcp_port: 3927,
            tunnel_manager: TunnelManager::new(),
            token_stats,
            monitor,
            task_watchdog: Arc::new(crate::monitor::task_watchdog::TaskWatchdog::new(
                false, false,
            )),
            remote_config: Arc::new(crate::remote_config::RemoteConfigManager::new_in_memory()),
            updater: Arc::new(crate::updater::UpdateManager::new_in_memory()),
            driver,
            pinky_proxy: Arc::new(PinkyProxyRuntime::default()),
            ext,
            #[cfg(feature = "agent-rules")]
            agent_rules,
            #[cfg(feature = "multi-instance")]
            multi_instance,
        })
        .expect("AxonMcpService")
    }

    pub fn init_for_app(paths: AppDataPaths) -> Result<Self, AppError> {
        paths.ensure_dirs()?;
        let mut cfg = AppConfig::load_or_default(&paths.config_file)?;
        if crate::config::migrate_legacy_background_image(&mut cfg, &paths) {
            if let Err(err) = cfg.save(&paths.config_file) {
                eprintln!("Axon legacy background migration save failed: {}", err);
            }
        }
        let remote_config = Arc::new(crate::remote_config::RemoteConfigManager::load_cached(
            paths.remote_config_file(),
            cfg.remote_config_url.as_deref(),
            cfg.remote_config_fallback_url.as_deref(),
        ));
        let token_stats = Arc::new(TokenStatsEngine::load_or_init(Some(
            paths.token_stats_file.clone(),
        )));
        let secrets_store = default_secrets_store(&paths);
        let (mut bundle, needs_reauth) = load_or_rotate_secrets(secrets_store.as_ref())?;
        if ensure_webquota_secrets(&mut bundle) {
            if let Err(err) = secrets_store.save(&bundle) {
                eprintln!("Axon webquota secrets persist failed: {}", err);
            }
        }
        let loaded_limit_creds = secrets_store
            .load_limit_credentials()
            .unwrap_or_default();
        let token = bundle.mcp_token.clone();
        let oauth_clients = bundle.oauth_clients.clone();
        let gemini_token_hash = bundle.gemini_token_hash.clone();
        let pinky_agent_token = bundle.pinky_agent_token.clone();

        let exe_path = std::env::current_exe().ok();
        let exe_dir = exe_path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let updater = Arc::new(crate::updater::UpdateManager::new_for_app(exe_path));
        let ext = StateExt::for_app(&cfg, &bundle, exe_dir.as_deref(), &paths);
        let secrets = Arc::new(Mutex::new(bundle));
        let limit_credentials = Arc::new(Mutex::new(loaded_limit_creds));

        let monitor = Arc::new(MonitorEngine::new(
            exe_dir,
            Some(paths.root.clone()),
            Some(paths.monitor_cache_file()),
            cfg.monitor.currency,
        ));
        monitor.sync_axon_today_tokens(token_stats.snapshot().today.total_tokens);
        let tunnel_manager = TunnelManager::new();
        tunnel_manager.set_auto_reconnect(cfg.auto_reconnect_tunnel);

        let driver = default_driver();
        let log_vault = LogVault::new(&paths.logs_dir, 500)?;
        let checkpoints = CheckpointStore::new(&paths.checkpoints_dir, 100 * 1024 * 1024)?;
        let gate = ApprovalGate::new_default();
        let jobs = JobManager::new(Arc::clone(&driver));

        let initial_ws = cfg
            .active_workspace
            .clone()
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| paths.root.clone())
            });
        let guard = build_guard(&initial_ws, &cfg, Some(&paths.root), true)?;
        cfg.extra_workspaces = guard
            .roots()
            .skip(1)
            .map(|g| g.canonical_root().to_owned())
            .collect();
        let ws_id = compute_workspace_id(guard.canonical_root());
        let ws_policy = cfg.policy_for_workspace(&ws_id);
        let read_only = ws_policy.read_only;

        cfg.active_workspace = Some(guard.canonical_root().to_path_buf());
        cfg.set_workspace_policy(&ws_id, ws_policy.clone());
        cfg.record_workspace(WorkspaceBookmark {
            workspace_id: ws_id.clone(),
            path: guard.canonical_root().to_path_buf(),
            read_only,
            last_used_unix: now_unix_secs(),
        });
        if let Err(err) = cfg.save(&paths.config_file) {
            log_vault.emit_log("WARN", "config", &format!("启动初始化配置落盘失败: {}", err));
        }
        gate.sync_workspace_policies(&cfg.workspace_policies);

        let auth = Arc::new(AuthContext::new(
            token,
            oauth_clients,
            Some(Arc::clone(&secrets_store)),
            Some(Arc::clone(&secrets)),
        ));
        auth.set_gemini_token_hash(gemini_token_hash);
        let policy = McpToolsPolicy {
            auto_approve_readonly_cmds: ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: ws_policy.auto_approve_normal_writes,
        };
        let gate_sink = gate.clone();
        let default_sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(move |req| {
            let _ = req;
            let _ = &gate_sink;
        });

        let pinky_proxy = Arc::new(PinkyProxyRuntime::new(
            cfg.pinky_bridge_enabled,
            pinky_agent_token,
            crate::hub::PINKY_DEFAULT_HTTP_PORT,
        ));
        let task_watchdog = Arc::new(crate::monitor::task_watchdog::TaskWatchdog::new(
            cfg.task_watchdog_enabled,
            cfg.task_watchdog_sound,
        ));

        let config_file = paths.config_file.clone();
        let bridge_fp_root = Some(paths.root.clone());
        let data_bin_dir = Some(paths.bin_dir.clone());
        let mcp_port = cfg.port;
        #[cfg(feature = "agent-rules")]
        let agent_rules = Arc::new(crate::agent_rules::AgentRulesManager::new(
            paths.root.clone(),
        ));
        #[cfg(feature = "multi-instance")]
        let multi_instance = Arc::new(crate::multi_instance::MultiInstanceManager::new(
            paths.root.clone(),
        ));

        assemble_state(AssembleStateParams {
            paths: Some(paths),
            config: cfg,
            config_file: Some(config_file),
            secrets_store: Some(secrets_store),
            secrets,
            limit_credentials,
            needs_reauth_notice: needs_reauth,
            workspace_id: ws_id,
            guard,
            read_only,
            mcp_policy: policy,
            approval_gate: gate,
            approval_sink: default_sink,
            checkpoints,
            jobs,
            log_vault,
            auth,
            bridge_fp_root,
            data_bin_dir,
            hot_swap_guard: true,
            mcp_port,
            tunnel_manager,
            token_stats,
            monitor,
            task_watchdog,
            remote_config,
            updater,
            driver,
            pinky_proxy,
            ext,
            #[cfg(feature = "agent-rules")]
            agent_rules,
            #[cfg(feature = "multi-instance")]
            multi_instance,
        })
    }
}
