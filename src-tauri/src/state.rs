use crate::config::{
    compute_workspace_id, default_secrets_store, ensure_webquota_secrets, generate_mcp_token_192bit,
    load_or_rotate_secrets, AppConfig, AppDataPaths, CurrencyCode, SecretsBundle, SecretsStore,
    StoredLimitCredential, TunnelKind, WorkspaceBookmark, WorkspaceSafetyPolicy,
};
use crate::config_writer::ConfigWriter;
use crate::dto::{
    AppStateSnapshot, BallStatePayload, McpClientConnectedEvent, OAuthClientSummary,
    WorkspaceRulesPayload,
};
use crate::fs_ops::jobs::JobManager;
use crate::log_vault::LogVault;
use crate::mcp::{
    auth::AuthContext,
    bridge_fingerprint::BridgeFingerprintEngine,
    owner_notes::OwnerNotesQueue,
    server::{start_mcp_http_server_with_runtimes, McpServerHandle, PinkyProxyRuntime},
    tools::{LingoMcpService, McpToolsPolicy},
};
use crate::monitor::MonitorEngine;
use crate::native_host::NativeControlHandle;
use crate::platform::{default_driver, PlatformDriver};
use crate::security::{
    approval::{ApprovalGate, ApprovalRequest},
    checkpoint::CheckpointStore,
    path_guard::PathGuard,
};
use crate::token_stats::TokenStatsEngine;
use crate::tunnel::{
    cloudflare::CloudflareProvider,
    custom::{CustomProvider, CustomTunnelOptions, LocalNoneProvider},
    ngrok_native::{NgrokConfigOptions, NgrokNativeProvider},
    tailscale::TailscaleFunnelProvider,
    TunnelManager, TunnelProvider, TunnelState,
};
use crate::workspace::sync_extra_workspaces_full_auto;
use crate::AppError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

pub struct ActiveWorkspace {
    pub workspace_id: String,
    pub path_guard: Arc<PathGuard>,
    pub read_only: bool,
}

pub struct AppRuntimeState {
    pub(crate) paths: Option<AppDataPaths>,
    pub(crate) config: Arc<RwLock<AppConfig>>,
    pub(crate) config_writer: ConfigWriter,
    pub(crate) secrets_store: Option<Arc<dyn SecretsStore>>,
    pub(crate) secrets: Arc<Mutex<SecretsBundle>>,
    pub(crate) limit_credentials: Arc<Mutex<HashMap<String, StoredLimitCredential>>>,
    pub(crate) needs_reauth_notice: bool,
    pub(crate) active_workspace: RwLock<Arc<ActiveWorkspace>>,
    pub(crate) approval_gate: ApprovalGate,
    pub(crate) checkpoints: CheckpointStore,
    pub(crate) jobs: JobManager,
    pub(crate) log_vault: LogVault,
    pub(crate) last_logged_online: Mutex<Option<String>>,
    pub(crate) auth: Arc<AuthContext>,
    pub(crate) mcp_service: Arc<LingoMcpService>,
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
    pub(crate) last_mcp_connected: RwLock<Option<McpClientConnectedEvent>>,
    pub(crate) driver: Arc<dyn PlatformDriver>,
    pub(crate) windows: Arc<crate::windows::WindowRegistry>,
    pub(crate) owner_notes: Arc<OwnerNotesQueue>,
    pub(crate) pinky_proxy: Arc<PinkyProxyRuntime>,
    pub(crate) last_pinky_status: RwLock<Option<crate::hub::pinky::PinkyStatus>>,
    pub(crate) native_control_port: Arc<AtomicU16>,
    pub(crate) native_control: AsyncMutex<Option<NativeControlHandle>>,
    #[cfg(feature = "private-ext")]
    pub(crate) webquota_remote: Arc<crate::webquota::relay::WebQuotaRemoteGate>,
    #[cfg(feature = "private-ext")]
    pub(crate) webquota: Arc<crate::webquota::WebQuotaManager>,
    #[cfg(feature = "private-ext")]
    pub(crate) env_shield: Arc<crate::env_shield::EnvShieldManager>,
    #[cfg(all(windows, feature = "fusion-p1"))]
    pub(crate) cage_coordinator: crate::monitor::cage::CageQueryCoordinator,
}

/// 全局配置与工作区加锁顺序（严禁逆序获取，否则可能引发死锁）：
///   `ROOT_CHANGE_LOCK -> CONFIG_PERSIST_LOCK -> config(RwLock)`
///
/// 持锁纪律：
/// - 持有 `config` 写锁期间严禁执行任何磁盘 IO；
/// - 同步写盘路径（`try_update_config_if` / `try_update_config` / `update_config`）先持
///   `CONFIG_PERSIST_LOCK`，读克隆配置并在释放读锁后执行修改与原子写盘，最后极短持有
///   `config` 写锁提交；
/// - 延迟写盘路径（`update_config_deferred`）不抢 `CONFIG_PERSIST_LOCK`，仅极短持有
///   `config` 写锁更新内存并触发 `ConfigWriter` 400ms 尾缘防抖；后台落盘时按上述锁序先持
///   `CONFIG_PERSIST_LOCK` 再实时读取最新 `config` 快照落盘。
pub(crate) static CONFIG_PERSIST_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static ROOT_CHANGE_LOCK: Mutex<()> = Mutex::new(());

impl AppRuntimeState {
    pub(crate) fn change_extra(&self, path: PathBuf, add: bool) -> Result<(), AppError> {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let current_ws = self.active_workspace();
        let active_ws = current_ws.workspace_id.clone();
        let active_ro = current_ws.read_only;
        let current_root = current_ws.path_guard.canonical_root().to_path_buf();
        let active_full_auto_gate = self.approval_gate.is_workspace_full_auto(&active_ws);
        let (guard, policies) = self.try_update_config(|next| {
            if add {
                if !path.is_absolute() {
                    return Err(AppError::Security("请选择本机项目目录".into()));
                }
                let canonical = PathGuard::new(&path)?.canonical_root().to_owned();
                let extra_ws_id = compute_workspace_id(&canonical);
                next.extra_workspaces.push(canonical);
                let active_pol = next.policy_for_workspace(&active_ws);
                let active_full_auto = (active_pol.full_auto || active_full_auto_gate)
                    && !active_pol.read_only
                    && !active_ro;
                if active_full_auto {
                    if !active_pol.full_auto || !active_pol.trusted_auto_approve {
                        let mut p = active_pol;
                        p.full_auto = true;
                        p.trusted_auto_approve = true;
                        next.set_workspace_policy(&active_ws, p);
                    }
                    let mut extra_pol = next.policy_for_workspace(&extra_ws_id);
                    if !extra_pol.read_only {
                        extra_pol.full_auto = true;
                        extra_pol.trusted_auto_approve = true;
                        next.set_workspace_policy(&extra_ws_id, extra_pol);
                        let active_after = next.policy_for_workspace(&active_ws);
                        next.auto_approve_readonly_cmds = active_after.auto_approve_readonly_cmds;
                        next.auto_approve_normal_writes = active_after.auto_approve_normal_writes;
                    }
                }
            } else {
                let Some((idx, path)) = next.extra_workspaces.iter().enumerate().find(|&(_, p)| p == &path || compute_workspace_id(p) == compute_workspace_id(&path)) else {
                    return Err(AppError::Security("目录未授权".into()));
                };
                if self.jobs.active_job_count(&compute_workspace_id(&path)) > 0 {
                    return Err(AppError::Security("目录中仍有任务运行，请先停止任务或等待完成".into()));
                }
                next.extra_workspaces.remove(idx);
            }
            let guard = crate::workspace::build_guard(
                &current_root,
                next,
                self.paths.as_ref().map(|p| p.root.as_path()),
                false,
            )?;
            let policies = next.workspace_policies.clone();
            Ok((guard, policies))
        })?;
        *self
            .active_workspace
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(ActiveWorkspace {
            workspace_id: active_ws,
            path_guard: Arc::clone(&guard),
            read_only: active_ro,
        });
        self.mcp_service.hot_swap_path_guard(guard);
        self.approval_gate.deny_all_and_clear_passes();
        self.approval_gate.clear_session_whitelist();
        self.approval_gate.sync_workspace_policies(&policies);
        Ok(())
    }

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
            "lingoball_v2_runtime_{}",
            uuid::Uuid::new_v4()
        ));
        let log_vault = LogVault::new(&tmp_dir.join("logs"), 200).expect("LogVault");
        let checkpoints =
            CheckpointStore::new(&tmp_dir.join("checkpoints"), 20 * 1024 * 1024).expect("Checkpoint");
        let jobs = JobManager::new(Arc::clone(&driver));
        let auth = Arc::new(AuthContext::new(token.clone(), Vec::new(), None, None));

        let token_stats = Arc::new(TokenStatsEngine::new_in_memory());
        let gate_sink = gate.clone();
        let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(move |req| {
            gate_sink.resolve(&req.id, false, false);
        });
        let mcp_service = Arc::new(
            LingoMcpService::new_with_token_stats(
                guard.canonical_root(),
                false,
                McpToolsPolicy::default(),
                gate.clone(),
                sink,
                checkpoints.clone(),
                jobs.clone(),
                log_vault.clone(),
                Arc::clone(&token_stats),
            )
            .expect("LingoMcpService"),
        );

        let bridge_fp = Arc::new(BridgeFingerprintEngine::new(None));
        mcp_service.set_bridge_fp(Arc::clone(&bridge_fp));
        let dropped_files = Arc::new(Mutex::new(Vec::new()));
        mcp_service.set_dropped_files(Arc::clone(&dropped_files));
        let owner_notes = Arc::new(OwnerNotesQueue::new());
        mcp_service.set_owner_notes(Arc::clone(&owner_notes));
        let pinky_proxy = Arc::new(PinkyProxyRuntime::default());
        #[cfg(feature = "private-ext")]
        let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::default());
        #[cfg(feature = "private-ext")]
        let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
            None,
            None,
            Arc::clone(&webquota_remote),
        ));
        #[cfg(feature = "private-ext")]
        let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
            tmp_dir.join("env_shield"),
        ));
        let monitor = Arc::new(MonitorEngine::new_in_memory(CurrencyCode::CNY));
        #[cfg(feature = "private-ext")]
        monitor.set_webquota_usage(webquota.usage_store());

        let mut cfg = AppConfig::default();
        cfg.active_workspace = Some(guard.canonical_root().to_path_buf());
        cfg.set_workspace_policy(&ws_id, WorkspaceSafetyPolicy::default());
        cfg.record_workspace(WorkspaceBookmark {
            workspace_id: ws_id.clone(),
            path: guard.canonical_root().to_path_buf(),
            read_only: false,
            last_used_unix: now_unix_secs(),
        });

        let config = Arc::new(RwLock::new(cfg));
        let config_writer = ConfigWriter::new(Arc::clone(&config), None, Some(log_vault.clone()));

        Self {
            paths: None,
            config,
            config_writer,
            secrets_store: None,
            secrets,
            limit_credentials: Arc::new(Mutex::new(HashMap::new())),
            needs_reauth_notice: false,
            active_workspace: RwLock::new(Arc::new(ActiveWorkspace {
                workspace_id: ws_id,
                path_guard: guard,
                read_only: false,
            })),
            approval_gate: gate,
            checkpoints,
            jobs,
            log_vault,
            last_logged_online: Mutex::new(None),
            auth,
            mcp_service,
            bridge_fp,
            dropped_files,
            mcp_port: RwLock::new(3927),
            mcp_server: AsyncMutex::new(None),
            lan_gate: crate::hub::LanGatekeeperManager::default(),
            tunnel_manager: TunnelManager::new(),
            token_stats,
            monitor,
            task_watchdog: Arc::new(crate::monitor::task_watchdog::TaskWatchdog::new(false, false)),
            remote_config: Arc::new(crate::remote_config::RemoteConfigManager::new_in_memory()),
            last_mcp_connected: RwLock::new(None),
            driver,
            windows: Arc::new(crate::windows::WindowRegistry::new()),
            owner_notes,
            pinky_proxy,
            last_pinky_status: RwLock::new(None),
            native_control_port: Arc::new(AtomicU16::new(0)),
            native_control: AsyncMutex::new(None),
            #[cfg(feature = "private-ext")]
            webquota_remote,
            #[cfg(feature = "private-ext")]
            webquota,
            #[cfg(feature = "private-ext")]
            env_shield,
            #[cfg(all(windows, feature = "fusion-p1"))]
            cage_coordinator: crate::monitor::cage::CageQueryCoordinator::new(),
        }
    }

    pub fn init_for_app(paths: AppDataPaths) -> Result<Self, AppError> {
        paths.ensure_dirs()?;
        let mut cfg = AppConfig::load_or_default(&paths.config_file)?;
        if crate::config::migrate_legacy_background_image(&mut cfg, &paths) {
            if let Err(err) = cfg.save(&paths.config_file) {
                eprintln!("LingoHub legacy background migration save failed: {}", err);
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
                eprintln!("LingoHub webquota secrets persist failed: {}", err);
            }
        }
        let loaded_limit_creds = secrets_store
            .load_limit_credentials()
            .unwrap_or_default();
        let token = bundle.mcp_token.clone();
        let oauth_clients = bundle.oauth_clients.clone();
        let gemini_token_hash = bundle.gemini_token_hash.clone();
        let pinky_agent_token = bundle.pinky_agent_token.clone();
        #[cfg(feature = "private-ext")]
        let webquota_remote_key = bundle.webquota_remote_key.clone().unwrap_or_default();
        let secrets = Arc::new(Mutex::new(bundle));
        let limit_credentials = Arc::new(Mutex::new(loaded_limit_creds));

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        #[cfg(feature = "private-ext")]
        let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::new(
            cfg.webquota.remote_enabled,
            webquota_remote_key,
        ));
        #[cfg(feature = "private-ext")]
        let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
            exe_dir.clone(),
            Some(paths.root.clone()),
            Arc::clone(&webquota_remote),
        ));
        #[cfg(feature = "private-ext")]
        let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
            paths.env_shield_dir(),
        ));
        let monitor = Arc::new(MonitorEngine::new(
            exe_dir,
            Some(paths.root.clone()),
            Some(paths.monitor_cache_file()),
            cfg.monitor.currency,
        ));
        #[cfg(feature = "private-ext")]
        monitor.set_webquota_usage(webquota.usage_store());
        monitor.sync_lingoball_today_tokens(token_stats.snapshot().today.total_tokens);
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
        let guard = crate::workspace::build_guard(&initial_ws, &cfg, Some(&paths.root), true)?;
        cfg.extra_workspaces = guard.roots().skip(1).map(|g| g.canonical_root().to_owned()).collect();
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
            token.clone(),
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
        let mcp_service = Arc::new(LingoMcpService::new_with_token_stats(
            guard.canonical_root(),
            read_only,
            policy,
            gate.clone(),
            default_sink,
            checkpoints.clone(),
            jobs.clone(),
            log_vault.clone(),
            Arc::clone(&token_stats),
        )?);

        mcp_service.hot_swap_path_guard(Arc::clone(&guard));
        let bridge_fp = Arc::new(BridgeFingerprintEngine::new(Some(paths.root.clone())));
        mcp_service.set_bridge_fp(Arc::clone(&bridge_fp));
        let dropped_files = Arc::new(Mutex::new(Vec::new()));
        mcp_service.set_dropped_files(Arc::clone(&dropped_files));
        mcp_service.set_data_bin_dir(Some(paths.bin_dir.clone()));
        let owner_notes = Arc::new(OwnerNotesQueue::new());
        mcp_service.set_owner_notes(Arc::clone(&owner_notes));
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
        let config = Arc::new(RwLock::new(cfg.clone()));
        let config_writer =
            ConfigWriter::new(Arc::clone(&config), Some(config_file), Some(log_vault.clone()));

        Ok(Self {
            paths: Some(paths),
            config,
            config_writer,
            secrets_store: Some(secrets_store),
            secrets,
            limit_credentials,
            needs_reauth_notice: needs_reauth,
            active_workspace: RwLock::new(Arc::new(ActiveWorkspace {
                workspace_id: ws_id,
                path_guard: guard,
                read_only,
            })),
            approval_gate: gate,
            checkpoints,
            jobs,
            log_vault,
            last_logged_online: Mutex::new(None),
            auth,
            mcp_service,
            bridge_fp,
            dropped_files,
            mcp_port: RwLock::new(cfg.port),
            mcp_server: AsyncMutex::new(None),
            lan_gate: crate::hub::LanGatekeeperManager::default(),
            tunnel_manager,
            token_stats,
            monitor,
            task_watchdog,
            remote_config,
            last_mcp_connected: RwLock::new(None),
            driver,
            windows: Arc::new(crate::windows::WindowRegistry::new()),
            owner_notes,
            pinky_proxy,
            last_pinky_status: RwLock::new(None),
            native_control_port: Arc::new(AtomicU16::new(0)),
            native_control: AsyncMutex::new(None),
            #[cfg(feature = "private-ext")]
            webquota_remote,
            #[cfg(feature = "private-ext")]
            webquota,
            #[cfg(feature = "private-ext")]
            env_shield,
            #[cfg(all(windows, feature = "fusion-p1"))]
            cage_coordinator: crate::monitor::cage::CageQueryCoordinator::new(),
        })
    }

    #[cfg(feature = "private-ext")]
    pub fn env_shield(&self) -> &Arc<crate::env_shield::EnvShieldManager> {
        &self.env_shield
    }

    pub fn record_legal_mcp_connection(
        &self,
        ws_id: &str,
        folder_name: &str,
        tool: &str,
    ) -> McpClientConnectedEvent {
        let is_first = match self.try_update_config_if(|cfg| {
            let mut pol = cfg.policy_for_workspace(ws_id);
            let first = !pol.first_connected_announced;
            if first {
                pol.first_connected_announced = true;
                cfg.set_workspace_policy(ws_id, pol);
            }
            Ok((first, first))
        }) {
            Ok(first) => first,
            Err(err) => {
                self.log_vault.emit_log(
                    "WARN",
                    "config",
                    &format!("记录首次 MCP 连接状态保存失败: {}", err),
                );
                false
            }
        };
        let ev = McpClientConnectedEvent {
            workspace_id: ws_id.to_string(),
            workspace_name: folder_name.to_string(),
            tool: tool.to_string(),
            first_time: is_first,
            connected_at_ms: crate::monitor::limits::now_unix_ms(),
        };
        *self
            .last_mcp_connected
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(ev.clone());
        ev
    }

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
        Arc::clone(
            &self
                .active_workspace
                .read()
                .unwrap_or_else(|p| p.into_inner()),
        )
    }

    pub fn active_workspace_id(&self) -> String {
        self.active_workspace().workspace_id.clone()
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

    pub fn mcp_service(&self) -> &Arc<LingoMcpService> {
        &self.mcp_service
    }

    pub fn tunnel_manager(&self) -> &TunnelManager {
        &self.tunnel_manager
    }

    pub fn token_stats(&self) -> &Arc<TokenStatsEngine> {
        &self.token_stats
    }

    pub fn get_workspace_rules(&self) -> Result<WorkspaceRulesPayload, AppError> {
        let ws = self.active_workspace();
        let ws_id = ws.workspace_id.clone();
        let root = ws.path_guard.canonical_root().to_path_buf();
        let workspace_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| root.display().to_string());
        let lingo_dir = root.join(".lingo");
        let ignore_path = lingo_dir.join("ignore");
        let rules_path = lingo_dir.join("rules.md");
        let ignore_exists = ignore_path.is_file();
        let rules_exists = rules_path.is_file();
        let ignore_text = if ignore_exists {
            std::fs::read_to_string(&ignore_path).unwrap_or_default()
        } else {
            String::new()
        };
        let rules_text = if rules_exists {
            std::fs::read_to_string(&rules_path).unwrap_or_default()
        } else {
            String::new()
        };
        let active_rules_source = [
            (".lingo/rules.md", rules_path),
            ("AGENTS.md", root.join("AGENTS.md")),
            ("CLAUDE.md", root.join("CLAUDE.md")),
        ]
        .into_iter()
        .find(|(_, p)| p.is_file())
        .map(|(label, _)| label.to_string());

        Ok(WorkspaceRulesPayload {
            workspace_id: ws_id,
            workspace_name,
            root_path: root.display().to_string(),
            ignore_text,
            rules_text,
            ignore_exists,
            rules_exists,
            active_rules_source,
        })
    }

    pub fn save_workspace_rules(
        &self,
        ignore_text: &str,
        rules_text: &str,
    ) -> Result<WorkspaceRulesPayload, AppError> {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let current_ws = self.active_workspace();
        let root = current_ws.path_guard.canonical_root().to_path_buf();
        let lingo_dir = root.join(".lingo");
        std::fs::create_dir_all(&lingo_dir)?;
        crate::config::atomic_write_bytes(&lingo_dir.join("ignore"), ignore_text.as_bytes())?;
        let new_guard = crate::workspace::build_guard(
            &root,
            &self.config.read().unwrap_or_else(|p| p.into_inner()),
            self.paths.as_ref().map(|p| p.root.as_path()),
            false,
        )?;
        *self
            .active_workspace
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(ActiveWorkspace {
            workspace_id: current_ws.workspace_id.clone(),
            path_guard: Arc::clone(&new_guard),
            read_only: current_ws.read_only,
        });
        self.mcp_service.hot_swap_path_guard(new_guard);

        crate::config::atomic_write_bytes(&lingo_dir.join("rules.md"), rules_text.as_bytes())?;
        self.log_vault
            .emit_log("INFO", "rules", "Updated .lingo/ignore and .lingo/rules.md");
        self.get_workspace_rules()
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let active_ws = self.active_workspace();
        let ws_id = active_ws.workspace_id.clone();
        let ro = active_ws.read_only;
        let theme = cfg.normalized_theme();
        let ws_policy = cfg.policy_for_workspace(&ws_id);
        let port = *self.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let tunnel_state = self.tunnel_manager.state();
        let token = self.auth.mcp_token();
        let mcp_local_url = format!("http://127.0.0.1:{}/mcp/{}", port, token);
        let mcp_endpoint_url = tunnel_state
            .public_url()
            .map(|u| format!("{}/mcp/{}", u.trim_end_matches('/'), token))
            .unwrap_or_else(|| mcp_local_url.clone());

        let masked = if token.len() > 8 {
            format!("{}...{}", &token[..4], &token[token.len() - 4..])
        } else {
            "[REDACTED]".to_string()
        };

        let oauth_clients = self
            .auth
            .oauth()
            .list_clients()
            .into_iter()
            .map(|c| OAuthClientSummary {
                client_id: c.client_id,
                name: c.name,
                read_only: c.read_only,
                expires_at_unix: c.expires_at_unix,
            })
            .collect();

        let sec = self.secrets.lock().unwrap_or_else(|p| p.into_inner());
        let kill_switched = self.approval_gate.is_kill_switched();
        let last_mcp_connected = if kill_switched {
            None
        } else {
            self.last_mcp_connected
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .filter(|c| c.workspace_id == ws_id)
        };
        let cloud_connected = last_mcp_connected.is_some();
        let last_cloud_workspace_name = last_mcp_connected
            .as_ref()
            .map(|c| c.workspace_name.clone());
        let nc_port = self.native_control_port.load(Ordering::SeqCst);
        let has_gemini_tok = self.auth.has_gemini_token();
        let gemini_bridge = Some(crate::native_host::get_gemini_bridge_status(
            has_gemini_tok,
            has_gemini_tok.then(|| "sha256:••••".to_string()),
            tunnel_state
                .public_url()
                .filter(|_| has_gemini_tok)
                .map(|u| format!("{}/mcp/<gemini-token>", u.trim_end_matches('/'))),
            (nc_port > 0).then_some(nc_port),
        ));
        let has_pinky_tok = sec
            .pinky_agent_token
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty());
        let pinky_enabled = cfg.pinky_bridge_enabled;
        let pinky_remote_url = if pinky_enabled && has_pinky_tok {
            tunnel_state
                .public_url()
                .map(|u| format!("{}/pinky-mcp/{}", u.trim_end_matches('/'), token))
        } else {
            None
        };
        let cached_pinky = self
            .last_pinky_status
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let pinky = Some(crate::hub::pinky::PinkyStatus {
            installed: cached_pinky.as_ref().is_some_and(|s| s.installed),
            exe_path: cached_pinky.as_ref().and_then(|s| s.exe_path.clone()),
            running_http: cached_pinky.as_ref().is_some_and(|s| s.running_http),
            http_port: cached_pinky
                .as_ref()
                .map(|s| s.http_port)
                .unwrap_or(crate::hub::PINKY_DEFAULT_HTTP_PORT),
            has_token: has_pinky_tok,
            bridge_enabled: pinky_enabled,
            remote_mcp_url: pinky_remote_url,
        });
        let owner_notes_count = self.owner_notes.pending_count();
        AppStateSnapshot {
            config: cfg,
            theme,
            auto_approve_readonly_cmds: ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: ws_policy.auto_approve_normal_writes,
            active_workspace_id: ws_id.clone(),
            active_workspace_readonly: ro,
            workspace_trusted: self.approval_gate.is_workspace_trusted(&ws_id),
            workspace_full_auto: self.approval_gate.is_workspace_full_auto(&ws_id),
            mcp_local_url,
            mcp_endpoint_url,
            mcp_token_masked: masked,
            tunnel_state,
            active_tunnel_kind: self.tunnel_manager.active_kind(),
            kill_switched,
            active_jobs_count: self.jobs.active_job_count(&ws_id),
            pending_approvals_count: self.approval_gate.pending_count(),
            oauth_window_open: self.auth.oauth().is_window_open(),
            oauth_clients,
            recent_activities: self
                .log_vault
                .list_activities(&ws_id)
                .into_iter()
                .rev()
                .take(50)
                .collect(),
            is_portable: self.paths.as_ref().is_some_and(|p| p.is_portable),
            needs_reauth_notice: self.needs_reauth_notice,
            has_ngrok_token: sec
                .ngrok_authtoken
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_cf_token: sec
                .cloudflare_token
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_custom_token: sec
                .custom_token
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            running_in_temp: crate::diagnostics::detect_running_in_temp(),
            exe_dir: crate::diagnostics::current_exe_dir_string(),
            last_mcp_connected,
            cloud_connected,
            last_cloud_workspace_name,
            gemini_bridge,
            pinky,
            owner_notes_count,
        }
    }

    pub fn ball_payload(&self, label: String) -> BallStatePayload {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let ws_id = self.active_workspace_id();
        let st = self.tunnel_manager.state();
        let latency_ms = match &st {
            TunnelState::Online { latency_ms, .. } => Some(*latency_ms),
            _ => None,
        };
        let rate_tok_per_min = self
            .token_stats
            .snapshot()
            .rate_tok_per_min
            .round()
            .max(0.0) as u64;
        BallStatePayload {
            tunnel_kind: cfg.tunnel_kind,
            tunnel_phase: st.phase_name().to_string(),
            has_working_job: self.jobs.active_job_count(&ws_id) > 0,
            has_pending_approval: self.approval_gate.pending_count() > 0,
            kill_switched: self.approval_gate.is_kill_switched(),
            label,
            skin: cfg.skin,
            edge_peek: cfg.stealth.edge_peek,
            latency_ms,
            rate_tok_per_min,
            workspace_trusted: self.approval_gate.is_workspace_trusted(&ws_id),
            workspace_full_auto: self.approval_gate.is_workspace_full_auto(&ws_id),
        }
    }

    pub fn apply_workspace_full_auto(
        &self,
        workspace_id: Option<&str>,
        enabled: bool,
    ) -> Result<(String, bool), String> {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let current_ws = self.active_workspace();
        let active_ws = current_ws.workspace_id.clone();
        let explicit_ws = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let sync_all_extra = explicit_ws.is_none();
        let ws_id = explicit_ws.unwrap_or_else(|| active_ws.clone());
        let is_active_ro = ws_id == active_ws && current_ws.read_only;
        let extra_ws_ids = self
            .try_update_config(|cfg| {
                let mut pol = cfg.policy_for_workspace(&ws_id);
                if enabled && (pol.read_only || is_active_ro) {
                    return Err(AppError::State(
                        "当前工作区为只读模式，无法开启全自动审批".to_string(),
                    ));
                }
                pol.full_auto = enabled;
                if enabled {
                    pol.trusted_auto_approve = true;
                }
                let extra_ws_ids = if sync_all_extra {
                    sync_extra_workspaces_full_auto(cfg, &active_ws, &ws_id, enabled).0
                } else {
                    Vec::new()
                };
                cfg.set_workspace_policy(&ws_id, pol);
                Ok(extra_ws_ids)
            })
            .map_err(|e| e.to_string())?;
        self.approval_gate.set_workspace_full_auto(&ws_id, enabled);
        for extra_id in extra_ws_ids {
            self.approval_gate.set_workspace_full_auto(&extra_id, enabled);
        }
        let now_full_auto = self.approval_gate.is_workspace_full_auto(&ws_id);
        Ok((ws_id, now_full_auto))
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

    pub fn enqueue_owner_note(
        &self,
        client_tag: Option<&str>,
        message: String,
        mode: Option<&str>,
    ) -> Result<crate::mcp::owner_notes::OwnerNoteItem, AppError> {
        if message.trim().is_empty() {
            return Err(AppError::Config("留言内容不能为空".into()));
        }
        let clean_tag = client_tag
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mode_str = mode.unwrap_or("note");
        Ok(self.owner_notes.enqueue(clean_tag, message, mode_str, "owner"))
    }

    pub fn try_update_config_if<R>(
        &self,
        mutate: impl FnOnce(&mut AppConfig) -> Result<(bool, R), AppError>,
    ) -> Result<R, AppError> {
        let _persist = CONFIG_PERSIST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let gen_before = self.config_writer.current_dirty_gen();
        let mut next_cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let orig_panel_bounds = next_cfg.panel_bounds;
        let (changed, res) = mutate(&mut next_cfg)?;
        if changed {
            if let Some(ref paths) = self.paths {
                next_cfg.save(&paths.config_file)?;
            }
            {
                let mut live = self.config.write().unwrap_or_else(|p| p.into_inner());
                // 若同步写盘期间发生并发延迟窗口坐标更新且本次同步修改未触碰 panel_bounds，
                // 保留内存最新坐标，且 gen_before 低于新 dirty_gen，后台防抖会随后补落盘。
                if next_cfg.panel_bounds == orig_panel_bounds
                    && live.panel_bounds != orig_panel_bounds
                {
                    next_cfg.panel_bounds = live.panel_bounds;
                }
                *live = next_cfg;
            }
            self.config_writer.mark_persisted_up_to(gen_before);
        }
        Ok(res)
    }

    pub fn try_update_config<R>(
        &self,
        mutate: impl FnOnce(&mut AppConfig) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        self.try_update_config_if(|cfg| mutate(cfg).map(|res| (true, res)))
    }

    pub fn update_config<R>(&self, mutate: impl FnOnce(&mut AppConfig) -> R) -> Result<R, AppError> {
        self.try_update_config(|cfg| Ok(mutate(cfg)))
    }

    /// 延迟落盘档：极短持有 `config` 写锁更新内存（零磁盘 IO、不抢 `CONFIG_PERSIST_LOCK`），
    /// 交由后台 `ConfigWriter` 按 400ms 尾缘防抖合并落盘。
    pub(crate) fn update_config_deferred<F>(&self, f: F)
    where
        F: FnOnce(&mut AppConfig),
    {
        {
            let mut cfg = self.config.write().unwrap_or_else(|p| p.into_inner());
            f(&mut cfg);
        }
        self.config_writer.schedule_save();
    }

    /// 阻塞刷新所有未落盘的延迟配置（优雅退出前与测试调用）。
    pub(crate) fn flush_deferred_config(&self) -> Result<(), AppError> {
        self.config_writer.flush()
    }

    pub fn set_active_workspace_readonly(
        &self,
        read_only: bool,
    ) -> Result<(String, bool, usize), AppError> {
        let ws_id = {
            let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let current = self.active_workspace();
            let ws_id = current.workspace_id.clone();
            self.update_config(|cfg| {
                let mut pol = cfg.policy_for_workspace(&ws_id);
                pol.read_only = read_only;
                if read_only {
                    pol.full_auto = false;
                }
                cfg.set_workspace_policy(&ws_id, pol);
                if let Some(bm) = cfg
                    .recent_workspaces
                    .iter_mut()
                    .find(|b| b.workspace_id == ws_id)
                {
                    bm.read_only = read_only;
                }
            })?;
            *self
                .active_workspace
                .write()
                .unwrap_or_else(|p| p.into_inner()) = Arc::new(ActiveWorkspace {
                workspace_id: ws_id.clone(),
                path_guard: Arc::clone(&current.path_guard),
                read_only,
            });
            self.mcp_service.set_read_only(read_only);
            ws_id
        };
        let denied = if read_only {
            self.approval_gate.deny_all_and_clear_passes()
        } else {
            0
        };
        let latest_policies = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .workspace_policies
            .clone();
        self.approval_gate.sync_workspace_policies(&latest_policies);
        Ok((ws_id, read_only, denied))
    }

    pub(crate) fn persist_secrets(&self) -> Result<(), AppError> {
        if let Some(ref store) = self.secrets_store {
            let bundle = self
                .secrets
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            store.save(&bundle)?;
        }
        Ok(())
    }

    pub(crate) fn persist_limit_credentials(&self) -> Result<(), AppError> {
        if let Some(ref store) = self.secrets_store {
            let creds = self
                .limit_credentials
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            store.save_limit_credentials(&creds)?;
        }
        Ok(())
    }

    pub async fn start_local_mcp_server(&self) -> Result<u16, AppError> {
        let preferred = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .port;
        #[cfg(feature = "private-ext")]
        let http_extension: Option<Arc<dyn crate::mcp::server::HttpExtension>> = Some(Arc::new(
            crate::webquota::relay::WebQuotaRemoteExtension::new(
                Arc::clone(&self.webquota_remote),
                Arc::clone(&self.auth),
                Arc::clone(&self.mcp_service),
            ),
        ));
        #[cfg(not(feature = "private-ext"))]
        let http_extension: Option<Arc<dyn crate::mcp::server::HttpExtension>> = None;
        let handle = start_mcp_http_server_with_runtimes(
            preferred,
            Arc::clone(&self.mcp_service),
            Arc::clone(&self.auth),
            15,
            Arc::clone(&self.pinky_proxy),
            http_extension,
        )
        .await?;
        let bound_port = handle.bound_addr.port();
        *self.mcp_port.write().unwrap_or_else(|p| p.into_inner()) = bound_port;
        *self.mcp_server.lock().await = Some(handle);
        self.log_vault.emit_log(
            "INFO",
            "mcp_server",
            &format!("MCP Streamable HTTP server bound on 127.0.0.1:{}", bound_port),
        );
        Ok(bound_port)
    }

    pub(crate) fn build_tunnel_provider(&self, kind: TunnelKind) -> Box<dyn TunnelProvider> {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let sec = self
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let bin_dir = self
            .paths
            .as_ref()
            .map(|p| p.bin_dir.clone())
            .unwrap_or_else(|| std::env::temp_dir().join("lingoball-v2-bin"));

        match kind {
            TunnelKind::Ngrok => Box::new(NgrokNativeProvider::new(
                sec.ngrok_authtoken.unwrap_or_default(),
                cfg.ngrok_domain,
                cfg.proxy_mode,
                NgrokConfigOptions::default(),
            )),
            TunnelKind::Cloudflare => Box::new(
                CloudflareProvider::new(
                    bin_dir,
                    if cfg.cf_named_tunnel {
                        sec.cloudflare_token
                    } else {
                        None
                    },
                    cfg.custom_tunnel_url,
                    cfg.proxy_mode,
                    Arc::clone(&self.driver),
                )
                .with_log_vault(Arc::new(self.log_vault.clone())),
            ),
            TunnelKind::Tailscale => Box::new(TailscaleFunnelProvider::new()),
            TunnelKind::Custom => {
                let inferred_kind = cfg
                    .custom_tunnel_kind
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        if cfg.custom_tunnel_config.is_some() {
                            "frpc".into()
                        } else {
                            "url".into()
                        }
                    });
                Box::new(CustomProvider::new(
                    CustomTunnelOptions {
                        kind: inferred_kind,
                        public_url: cfg.custom_tunnel_url,
                        bin_path: cfg.custom_tunnel_bin,
                        server_addr: cfg.custom_tunnel_server,
                        config_path: cfg.custom_tunnel_config,
                        token: sec.custom_token,
                        bin_dir,
                    },
                    Arc::clone(&self.driver),
                ))
            }
            TunnelKind::None => Box::new(LocalNoneProvider),
        }
    }
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
