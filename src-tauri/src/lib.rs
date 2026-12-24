pub mod config;
pub mod crash_guard;
pub mod graceful_exit;
pub use lingo_core::crypto_util;
pub mod diagnostics;
pub mod engines;
pub mod env_shield;
pub use lingo_fingerprint as fingerprint;
pub mod fs_ops;
pub mod hub;
pub mod infra;
pub mod log_vault;
pub mod mcp;
pub mod monitor;
pub mod native_host;
pub mod platform;
pub mod remote_config;
pub mod security;
pub mod token_stats;
pub mod tunnel;
pub mod webquota;

use crate::config::{
    compute_workspace_id, default_secrets_store, ensure_webquota_secrets, generate_mcp_token_192bit,
    load_or_rotate_secrets, AppConfig, AppDataPaths, AppearanceConfig, AppearancePatch,
    BackgroundImagePayload, CurrencyCode, LegacyImportPreview, MonitorConfigPatch, ProxyMode,
    SecretsBundle, SecretsStore, StealthConfig, StoredLimitCredential, TunnelKind, UsagePeriodKey,
    WindowBehavior, WorkspaceBookmark, WorkspaceSafetyPolicy,
};
use crate::fs_ops::jobs::JobManager;
use crate::log_vault::{ActivityEvent, ActivitySessionGroup, LogVault};
use crate::mcp::{
    auth::AuthContext,
    bridge_fingerprint::{BridgeFingerprintEngine, BridgePeerProfile, BridgeQuizReport},
    owner_notes::OwnerNotesQueue,
    server::{
        start_mcp_http_server_with_runtimes, McpServerHandle, PinkyProxyRuntime,
    },
    tools::{LingoMcpService, McpToolsPolicy},
};
pub use crate::mcp::tools::BallProgressPayload;
use crate::monitor::{LimitProviderStatus, MonitorEngine, MonitorSnapshot};
use crate::native_host::{NativeControlBackend, NativeControlHandle};
use crate::platform::{default_driver, PlatformDriver};
use crate::security::{
    approval::{ApprovalGate, ApprovalKind, ApprovalRequest, VerifiedApprovalFacts},
    checkpoint::CheckpointStore,
    cmd_guard::RiskLevel,
    path_guard::PathGuard,
};
use crate::token_stats::{TokenStatsEngine, TokenStatsSnapshot};
use crate::tunnel::{
    cloudflare::CloudflareProvider,
    custom::{CustomProvider, CustomTunnelOptions, LocalNoneProvider},
    net_diag::{run_net_diag as exec_net_diag, NetDiagReport},
    ngrok_native::{NgrokConfigOptions, NgrokNativeProvider},
    tailscale::TailscaleFunnelProvider,
    TunnelManager, TunnelProvider, TunnelState,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, WindowEvent,
};
use tokio::sync::Mutex as AsyncMutex;

pub const EVENT_BALL_STATE: &str = "ball://state";
pub const EVENT_ACTIVITY: &str = "activity://event";
pub const EVENT_APPROVAL_REQUEST: &str = "approval://request";
pub const EVENT_TUNNEL_STATE: &str = "tunnel://state";
pub const EVENT_TOKEN_STATS: &str = "token://stats";
pub const EVENT_BALL_PROGRESS: &str = "ball://progress";
pub const EVENT_BALL_DROP_HOVER: &str = "ball://drop-hover";
pub const EVENT_BALL_CUSTOM_SKIN: &str = "ball://custom-skin";
pub const EVENT_BALL_DRAG_ENDED: &str = "ball://drag-ended";
pub const EVENT_BALL_VISIBILITY: &str = "ball://visibility";
pub const EVENT_TASK_COMPLETED: &str = "watchdog://task-completed";
pub const EVENT_BALL_PASSTHROUGH: &str = "ball://passthrough";
pub const EVENT_BALL_LIVE_PULSE: &str = "ball://live-pulse";
pub const EVENT_BALL_PREFS_UPDATED: &str = "ball://prefs-updated";
pub const EVENT_BALL_MENU_OPEN: &str = "ball-menu://open";
pub const EVENT_WORKSPACE_CHANGED: &str = "workspace://changed";
pub const EVENT_MONITOR_UPDATED: &str = "lingoball://monitor-updated";
pub const EVENT_APPEARANCE_UPDATED: &str = "lingoball://appearance-updated";
pub const EVENT_DASHBOARD_TAB: &str = "lingoball://dashboard-tab";
pub const EVENT_OPEN_SETTINGS: &str = "lingoball://open-settings";
pub const EVENT_BRIDGE_FINGERPRINT_UPDATED: &str = "bridge://fingerprint-updated";
pub const EVENT_MCP_UNAUTHORIZED: &str = "mcp://unauthorized";
pub const EVENT_MCP_CONNECTED: &str = "mcp://client-connected";
pub const EVENT_REMOTE_CONFIG_UPDATED: &str = "lingoball://remote-config-updated";

pub use lingo_core::AppError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchWorkspaceOutcome {
    pub switched: bool,
    pub requires_job_confirm: bool,
    pub active_job_count: usize,
    pub workspace_id: String,
    pub previous_workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthClientSummary {
    pub client_id: String,
    pub name: String,
    pub read_only: bool,
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRulesPayload {
    pub workspace_id: String,
    pub workspace_name: String,
    pub root_path: String,
    pub ignore_text: String,
    pub rules_text: String,
    pub ignore_exists: bool,
    pub rules_exists: bool,
    pub active_rules_source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpClientConnectedEvent {
    pub workspace_id: String,
    pub workspace_name: String,
    pub tool: String,
    pub first_time: bool,
    pub connected_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStateSnapshot {
    pub config: AppConfig,
    pub theme: String,
    pub auto_approve_readonly_cmds: bool,
    pub auto_approve_normal_writes: bool,
    pub active_workspace_id: String,
    pub active_workspace_readonly: bool,
    pub workspace_trusted: bool,
    #[serde(default)]
    pub workspace_full_auto: bool,
    pub mcp_local_url: String,
    pub mcp_endpoint_url: String,
    pub mcp_token_masked: String,
    pub tunnel_state: TunnelState,
    pub active_tunnel_kind: Option<TunnelKind>,
    pub kill_switched: bool,
    pub active_jobs_count: usize,
    pub pending_approvals_count: usize,
    pub oauth_window_open: bool,
    pub oauth_clients: Vec<OAuthClientSummary>,
    pub recent_activities: Vec<ActivityEvent>,
    pub is_portable: bool,
    pub needs_reauth_notice: bool,
    pub has_ngrok_token: bool,
    pub has_cf_token: bool,
    pub has_custom_token: bool,
    pub running_in_temp: bool,
    pub exe_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_mcp_connected: Option<McpClientConnectedEvent>,
    #[serde(default)]
    pub cloud_connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_cloud_workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_bridge: Option<crate::native_host::GeminiBridgeStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinky: Option<crate::hub::pinky::PinkyStatus>,
    #[serde(default)]
    pub owner_notes_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AwayReadinessEnv {
    pub platform: String,
    pub ac_sleep_timeout_mins: Option<u32>,
    pub power_plan_name: Option<String>,
    pub oauth_min_remaining_days: Option<i64>,
    pub oauth_client_count: usize,
    pub can_disable_ac_sleep: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeminiTokenIssueResult {
    pub token: String,
    pub token_masked: String,
    pub gemini_mcp_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BallStatePayload {
    pub tunnel_kind: TunnelKind,
    pub tunnel_phase: String,
    pub has_working_job: bool,
    pub has_pending_approval: bool,
    pub kill_switched: bool,
    pub label: String,
    pub skin: String,
    pub edge_peek: bool,
    pub latency_ms: Option<u64>,
    pub rate_tok_per_min: u64,
    pub workspace_trusted: bool,
    #[serde(default)]
    pub workspace_full_auto: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequestEventPayload {
    pub id: String,
    pub workspace_id: String,
    pub kind: ApprovalKind,
    pub risk_level: RiskLevel,
    pub title: String,
    pub detail: String,
    pub diff_preview: Option<String>,
    pub allow_session_grant: bool,
    #[serde(default)]
    pub allow_similar_prefix: Option<String>,
    pub timeout_secs: u64,
    #[serde(default)]
    pub editable_command: Option<String>,
    #[serde(default)]
    pub ai_reason: Option<String>,
    #[serde(default)]
    pub verified_facts: VerifiedApprovalFacts,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSettingsPayload {
    pub tunnel_kind: Option<TunnelKind>,
    pub proxy_mode: Option<ProxyMode>,
    pub port: Option<u16>,
    pub auto_approve_readonly_cmds: Option<bool>,
    pub auto_approve_normal_writes: Option<bool>,
    pub skin: Option<String>,
    pub theme: Option<String>,
    pub ngrok_domain: Option<String>,
    pub custom_tunnel_url: Option<String>,
    pub custom_tunnel_kind: Option<String>,
    pub custom_tunnel_bin: Option<PathBuf>,
    pub custom_tunnel_server: Option<String>,
    pub custom_tunnel_config: Option<PathBuf>,
    pub cf_named_tunnel: Option<bool>,
    pub auto_connect: Option<bool>,
    pub show_ball: Option<bool>,
    pub daily_budget_amount: Option<u32>,
    pub daily_budget_currency: Option<String>,
    pub task_watchdog_enabled: Option<bool>,
    pub task_watchdog_sound: Option<bool>,
    pub ball_opacity: Option<u8>,
    pub ball_size: Option<String>,
    pub ball_menu_shortcuts: Option<Vec<crate::config::BallMenuShortcut>>,
    pub ngrok_authtoken: Option<String>,
    pub cloudflare_token: Option<String>,
    pub custom_token: Option<String>,
    pub keep_awake_on_tunnel: Option<bool>,
    pub lan_gate_pin: Option<String>,
    pub pinky_bridge_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyImportApplyOutcome {
    pub preview: LegacyImportPreview,
    pub workspace_applied: bool,
    pub tunnel_applied: bool,
    pub secrets_imported: bool,
    pub snapshot: AppStateSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthPairingStartResponse {
    pub pin: String,
    pub expires_in_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceUpdatedPayload {
    pub theme: String,
    pub appearance: AppearanceConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardTabPayload {
    pub tab: String,
    #[serde(default)]
    pub model_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackSessionResult {
    pub restored: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportUsageReportResult {
    pub saved_path: Option<String>,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BallPrefsPayload {
    pub daily_budget_amount: u32,
    pub daily_budget_currency: String,
    pub task_watchdog_enabled: bool,
    pub task_watchdog_sound: bool,
    pub ball_opacity: u8,
    pub ball_size: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BallMenuState {
    pub tunnel_running: bool,
    #[serde(default)]
    pub tunnel_phase: String,
    pub kill_switched: bool,
    pub skin: String,
    pub task_watchdog_enabled: bool,
    pub daily_budget_amount: u32,
    pub daily_budget_currency: String,
    pub ball_size: String,
    pub today_tokens: u64,
    pub today_cost_usd: f64,
    pub avg_7d_tokens: u64,
    pub usd_to_cny: f64,
    pub currency: String,
    pub live_rate_tok_per_min: u64,
    pub ball_menu_shortcuts: Vec<crate::config::BallMenuShortcut>,
    pub service_lights: Vec<crate::hub::BallServiceLight>,
    pub last_dropped_file: Option<crate::hub::DroppedFileItem>,
    pub mode_hint: String,
    pub appearance: AppearanceConfig,
    pub theme: String,
}

pub struct ActiveWorkspace {
    pub workspace_id: String,
    pub path_guard: Arc<PathGuard>,
    pub read_only: bool,
}

pub struct AppRuntimeState {
    paths: Option<AppDataPaths>,
    config: RwLock<AppConfig>,
    secrets_store: Option<Arc<dyn SecretsStore>>,
    secrets: Arc<Mutex<SecretsBundle>>,
    limit_credentials: Arc<Mutex<HashMap<String, StoredLimitCredential>>>,
    needs_reauth_notice: bool,
    active_workspace: RwLock<Arc<ActiveWorkspace>>,
    approval_gate: ApprovalGate,
    checkpoints: CheckpointStore,
    jobs: JobManager,
    log_vault: LogVault,
    last_logged_online: Mutex<Option<String>>,
    auth: Arc<AuthContext>,
    mcp_service: Arc<LingoMcpService>,
    bridge_fp: Arc<BridgeFingerprintEngine>,
    dropped_files: Arc<Mutex<Vec<crate::hub::DroppedFileItem>>>,
    mcp_port: RwLock<u16>,
    mcp_server: AsyncMutex<Option<McpServerHandle>>,
    lan_gate: crate::hub::LanGatekeeperManager,
    tunnel_manager: TunnelManager,
    token_stats: Arc<TokenStatsEngine>,
    monitor: Arc<MonitorEngine>,
    task_watchdog: Arc<crate::monitor::task_watchdog::TaskWatchdog>,
    remote_config: Arc<crate::remote_config::RemoteConfigManager>,
    last_mcp_connected: RwLock<Option<McpClientConnectedEvent>>,
    driver: Arc<dyn PlatformDriver>,
    owner_notes: Arc<OwnerNotesQueue>,
    pinky_proxy: Arc<PinkyProxyRuntime>,
    last_pinky_status: RwLock<Option<crate::hub::pinky::PinkyStatus>>,
    native_control_port: Arc<AtomicU16>,
    native_control: AsyncMutex<Option<NativeControlHandle>>,
    webquota_remote: Arc<crate::webquota::relay::WebQuotaRemoteGate>,
    webquota: Arc<crate::webquota::WebQuotaManager>,
    env_shield: Arc<crate::env_shield::EnvShieldManager>,
    #[cfg(all(windows, feature = "fusion-p1"))]
    cage_coordinator: crate::monitor::cage::CageQueryCoordinator,
}

static CONFIG_PERSIST_LOCK: Mutex<()> = Mutex::new(());
static ROOT_CHANGE_LOCK: Mutex<()> = Mutex::new(());

fn build_guard(root: &Path, cfg: &AppConfig, data: Option<&Path>, startup: bool) -> Result<Arc<PathGuard>, AppError> {
    let mut guard = PathGuard::new(root)?;
    if let Some(path) = data { guard.protect_data(path); }
    for p in &cfg.extra_workspaces {
        let pol = cfg.policy_for_workspace(&compute_workspace_id(p));
        if let Err(e) = guard.add_root(p, pol.read_only, pol.auto_approve_normal_writes, pol.auto_approve_readonly_cmds) {
            // An unplugged drive must not prevent startup or widen access.
            if !startup { return Err(e); }
        }
    }
    Ok(Arc::new(guard))
}

impl AppRuntimeState {
    fn change_extra(&self, path: PathBuf, add: bool) -> Result<(), AppError> {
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
            let guard = build_guard(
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
        let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::default());
        let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
            None,
            None,
            Arc::clone(&webquota_remote),
        ));
        let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
            tmp_dir.join("env_shield"),
        ));
        let monitor = Arc::new(MonitorEngine::new_in_memory(CurrencyCode::CNY));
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

        Self {
            paths: None,
            config: RwLock::new(cfg),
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
            owner_notes,
            pinky_proxy,
            last_pinky_status: RwLock::new(None),
            native_control_port: Arc::new(AtomicU16::new(0)),
            native_control: AsyncMutex::new(None),
            webquota_remote,
            webquota,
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
        let webquota_remote_key = bundle.webquota_remote_key.clone().unwrap_or_default();
        let secrets = Arc::new(Mutex::new(bundle));
        let limit_credentials = Arc::new(Mutex::new(loaded_limit_creds));

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::new(
            cfg.webquota.remote_enabled,
            webquota_remote_key,
        ));
        let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
            exe_dir.clone(),
            Some(paths.root.clone()),
            Arc::clone(&webquota_remote),
        ));
        let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
            paths.env_shield_dir(),
        ));
        let monitor = Arc::new(MonitorEngine::new(
            exe_dir,
            Some(paths.root.clone()),
            Some(paths.monitor_cache_file()),
            cfg.monitor.currency,
        ));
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
        let guard = build_guard(&initial_ws, &cfg, Some(&paths.root), true)?;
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

        Ok(Self {
            paths: Some(paths),
            config: RwLock::new(cfg.clone()),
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
            owner_notes,
            pinky_proxy,
            last_pinky_status: RwLock::new(None),
            native_control_port: Arc::new(AtomicU16::new(0)),
            native_control: AsyncMutex::new(None),
            webquota_remote,
            webquota,
            env_shield,
            #[cfg(all(windows, feature = "fusion-p1"))]
            cage_coordinator: crate::monitor::cage::CageQueryCoordinator::new(),
        })
    }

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
        let new_guard = build_guard(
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
        let mut next_cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let (changed, res) = mutate(&mut next_cfg)?;
        if changed {
            if let Some(ref paths) = self.paths {
                next_cfg.save(&paths.config_file)?;
            }
            *self.config.write().unwrap_or_else(|p| p.into_inner()) = next_cfg;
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

    fn persist_secrets(&self) -> Result<(), AppError> {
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

    fn persist_limit_credentials(&self) -> Result<(), AppError> {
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
        let handle = start_mcp_http_server_with_runtimes(
            preferred,
            Arc::clone(&self.mcp_service),
            Arc::clone(&self.auth),
            15,
            Arc::clone(&self.pinky_proxy),
            Arc::clone(&self.webquota_remote),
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

    fn build_tunnel_provider(&self, kind: TunnelKind) -> Box<dyn TunnelProvider> {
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

pub fn switch_workspace_sync(
    state: &AppRuntimeState,
    new_root: &Path,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    let outcome = {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let canonical = PathGuard::new(new_root)?.canonical_root().to_owned();
        PathGuard::check_project_root(&canonical)?;
        let old_ws_id = state.active_workspace().workspace_id.clone();

        let mut settings = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        settings
            .extra_workspaces
            .retain(|p| compute_workspace_id(p) != compute_workspace_id(&canonical));
        let new_guard = build_guard(
            &canonical,
            &settings,
            state.paths.as_ref().map(|p| p.root.as_path()),
            false,
        )?;
        let new_ws_id = compute_workspace_id(new_guard.canonical_root());

        let target_path = Some(new_guard.canonical_root().to_string_lossy().into_owned());
        let active_jobs = state.jobs.active_job_count(&old_ws_id);
        if active_jobs > 0 && !terminate_old_jobs {
            return Ok(SwitchWorkspaceOutcome {
                switched: false,
                requires_job_confirm: true,
                active_job_count: active_jobs,
                workspace_id: old_ws_id,
                previous_workspace_id: None,
                target_path,
            });
        }

        if active_jobs > 0 && terminate_old_jobs {
            let _ = state.jobs.kill_workspace_jobs(&old_ws_id);
        }

        let new_extra = settings.extra_workspaces;
        let canonical_root = new_guard.canonical_root().to_path_buf();
        let ws_policy = state.update_config(|cfg| {
            let pol = cfg.policy_for_workspace(&new_ws_id);
            cfg.extra_workspaces = new_extra;
            cfg.active_workspace = Some(canonical_root.clone());
            cfg.set_workspace_policy(&new_ws_id, pol.clone());
            cfg.record_workspace(WorkspaceBookmark {
                workspace_id: new_ws_id.clone(),
                path: canonical_root,
                read_only: pol.read_only,
                last_used_unix: now_unix_secs(),
            });
            pol
        })?;
        let read_only = ws_policy.read_only;

        // Always clear session whitelist & deny pending approvals in old workspace on switch; preserve tunnel & MCP token!
        state.approval_gate.deny_all_and_clear_passes();
        state.approval_gate.clear_session_whitelist();
        *state
            .last_mcp_connected
            .write()
            .unwrap_or_else(|p| p.into_inner()) = None;

        *state
            .active_workspace
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(ActiveWorkspace {
            workspace_id: new_ws_id.clone(),
            path_guard: Arc::clone(&new_guard),
            read_only,
        });

        state
            .mcp_service
            .swap_workspace(new_guard, new_ws_id.clone(), read_only);
        state.mcp_service.update_policy(McpToolsPolicy {
            auto_approve_readonly_cmds: ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: ws_policy.auto_approve_normal_writes,
        });

        SwitchWorkspaceOutcome {
            switched: true,
            requires_job_confirm: false,
            active_job_count: 0,
            workspace_id: new_ws_id,
            previous_workspace_id: Some(old_ws_id),
            target_path,
        }
    };
    let latest_policies = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_policies
        .clone();
    state.approval_gate.sync_workspace_policies(&latest_policies);

    Ok(outcome)
}

async fn switch_workspace_async(
    state: Arc<AppRuntimeState>,
    new_root: PathBuf,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    tokio::task::spawn_blocking(move || switch_workspace_sync(&state, &new_root, terminate_old_jobs))
        .await
        .map_err(|e| AppError::Platform(format!("切换工作区任务异常终止: {}", e)))?
}

pub async fn switch_workspace(
    state: &AppRuntimeState,
    new_root: &Path,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    switch_workspace_sync(state, new_root, terminate_old_jobs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrbDropAction {
    SwitchWorkspace(PathBuf),
    ApplyImageSkin(PathBuf),
    CopyRelativePath(String),
    Unsupported,
}

/// Classifies an OS drag-drop path onto the floating orb (modeled on Tauri 2 Quick-Pill / Pillar):
/// - Folder -> switch active workspace
/// - PNG/JPG/WebP image -> apply custom orb skin
/// - File inside active workspace -> copy workspace-relative path to clipboard
/// - File outside active workspace -> switch active workspace to its parent folder
pub fn classify_orb_drop(path: &Path, active_workspace: Option<&Path>) -> OrbDropAction {
    if path.is_dir() {
        return OrbDropAction::SwitchWorkspace(path.to_path_buf());
    }
    if !path.is_file() {
        return OrbDropAction::Unsupported;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return OrbDropAction::ApplyImageSkin(path.to_path_buf());
    }
    if let Some(ws_root) = active_workspace {
        if let (Ok(c_path), Ok(c_root)) = (std::fs::canonicalize(path), std::fs::canonicalize(ws_root)) {
            if let Ok(rel) = c_path.strip_prefix(&c_root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if !rel_str.is_empty() {
                    return OrbDropAction::CopyRelativePath(rel_str);
                }
            }
        }
    }
    if let Some(parent) = path.parent() {
        if parent.is_dir() {
            return OrbDropAction::SwitchWorkspace(parent.to_path_buf());
        }
    }
    OrbDropAction::Unsupported
}

#[cfg(any(windows, test))]
fn encode_utf16_clipboard_no_bom(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = Vec::with_capacity(text.len() + 1);
    wide.extend(text.encode_utf16());
    wide.push(0);
    wide
}

fn copy_text_to_clipboard_hidden(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;
        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd_new_owner: isize) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
            fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
            fn GlobalUnlock(h_mem: *mut c_void) -> i32;
            fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        }

        let wide = encode_utf16_clipboard_no_bom(text);
        let byte_len = wide.len().saturating_mul(std::mem::size_of::<u16>());
        unsafe {
            let mut opened = false;
            for _ in 0..5 {
                if OpenClipboard(0) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !opened {
                return false;
            }
            if EmptyClipboard() == 0 {
                CloseClipboard();
                return false;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                CloseClipboard();
                return false;
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            CloseClipboard();
            true
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = match Command::new("/usr/bin/pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return false,
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        return child.wait().map(|s| s.success()).unwrap_or(false);
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = text;
        false
    }
}

fn handle_ball_native_drop(app: AppHandle, dropped_path: PathBuf) {
    let Some(state_ref) = app.try_state::<Arc<AppRuntimeState>>() else {
        return;
    };
    let state = Arc::clone(state_ref.inner());
    let active_ws = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .active_workspace
        .clone();

    if dropped_path.is_dir() {
        let app_sw = app.clone();
        tauri::async_runtime::spawn(async move {
            match switch_workspace(state.as_ref(), &dropped_path, false).await {
                Ok(out) if out.switched => {
                    let name = dropped_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("文件夹");
                    let _ = app_sw.emit(EVENT_WORKSPACE_CHANGED, out.workspace_id);
                    emit_ball_state(&app_sw, state.as_ref(), "");
                    emit_ball_progress_owned(
                        &app_sw,
                        format!("已切换文件夹: {}", name),
                        "done",
                        3000,
                    );
                }
                Ok(out) if out.requires_job_confirm => {
                    open_or_focus_main_panel(&app_sw);
                    emit_ball_warn(&app_sw, "有后台任务，请确认", 3000);
                }
                _ => {}
            }
        });
        return;
    }

    if dropped_path.is_file() {
        let name = dropped_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文件")
            .to_string();
        let ext = dropped_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp");
        let size_bytes = std::fs::metadata(&dropped_path).map(|m| m.len()).unwrap_or(0);
        let item = crate::hub::DroppedFileItem {
            path: dropped_path.display().to_string(),
            name: name.clone(),
            is_image,
            size_bytes,
            dropped_at_ms: crate::monitor::limits::now_unix_ms(),
        };
        {
            let mut guard = state
                .dropped_files
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard.retain(|x| x.path != item.path);
            guard.insert(0, item.clone());
            guard.truncate(10);
        }
        let _ = active_ws;
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_expanded(&ball_win, false);
        }
        let mut payload = commands::build_ball_menu_state_pub(state.as_ref());
        payload.last_dropped_file = Some(item);
        payload.mode_hint = "drop".to_string();
        let p_emit = payload.clone();
        show_or_create_window_bg(
            app.clone(),
            "ball-menu",
            false,
            Some(Box::new(move |app_ready| {
                if let Some(menu_win) = app_ready.get_webview_window("ball-menu") {
                    BALL_MENU_SHOWN_AT_MS
                        .store(crate::monitor::limits::now_unix_ms(), Ordering::SeqCst);
                    let ball_win = app_ready.get_webview_window("ball");
                    crate::platform::position_popup_near_ball(
                        &menu_win,
                        ball_win.as_ref(),
                        256.0,
                        226.0,
                    );
                }
                let _ = app_ready.emit(EVENT_BALL_MENU_OPEN, p_emit.clone());
                let app_d = app_ready.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(160)).await;
                    let _ = app_d.emit(EVENT_BALL_MENU_OPEN, p_emit);
                });
            })),
        );
    }
}

fn sync_keep_awake(state: &AppRuntimeState) {
    let keep_pref = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .keep_awake_on_tunnel;
    let phase = state.tunnel_manager.state().phase_name();
    let tunnel_active = !matches!(phase, "Off" | "Error");
    let ws_id = state.active_workspace_id();
    let jobs_active = state.jobs.active_job_count(&ws_id) > 0;
    crate::platform::set_keep_awake(keep_pref && (tunnel_active || jobs_active));
}

// Keep the log edge-triggered, but still publish every latency update to the UI.
fn online_log_transition(last: &mut Option<String>, state: &TunnelState) -> bool {
    match state {
        TunnelState::Online { public_url, .. } if last.as_ref() == Some(public_url) => false,
        TunnelState::Online { public_url, .. } => {
            *last = Some(public_url.clone());
            true
        }
        _ => {
            *last = None;
            false
        }
    }
}

#[test]
fn online_log_follows_route_and_recovery_not_latency() {
    let mut last = None;
    let online = |url: &str, latency_ms| TunnelState::Online {
        public_url: url.to_owned(),
        latency_ms,
    };
    assert!(online_log_transition(&mut last, &online("a", 23)));
    assert!(!online_log_transition(&mut last, &online("a", 800)));
    assert!(online_log_transition(&mut last, &online("b", 800)));
    assert!(!online_log_transition(&mut last, &TunnelState::Starting));
    assert!(online_log_transition(&mut last, &online("b", 100)));
    assert!(!online_log_transition(&mut last, &TunnelState::Off));
    assert!(online_log_transition(&mut last, &online("b", 100)));
}

fn emit_tunnel_lifecycle(app: &AppHandle, state: &AppRuntimeState, ts: &TunnelState) {
    state.auth.set_allowed_tunnel_host(ts.public_url());
    state.pinky_proxy.set_allowed_tunnel_host(ts.public_url());
    let cf_only = ts.public_url().is_some_and(|u| {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        u.contains("trycloudflare.com")
            || (cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel)
    });
    state.webquota_remote.set_cloudflare_only(cf_only);
    let log_online = {
        let mut last = state.last_logged_online.lock().unwrap_or_else(|p| p.into_inner());
        online_log_transition(&mut last, ts)
    };
    match ts {
        TunnelState::Online { latency_ms, .. } if log_online => {
            state.log_vault.emit_log(
                "INFO",
                "tunnel",
                &format!("Tunnel Online ({}ms)", latency_ms),
            );
        }
        TunnelState::DegradedReconnecting { attempt, reason } => {
            state.log_vault.emit_log(
                "WARN",
                "tunnel",
                &LogVault::redact(&format!("Tunnel Reconnecting #{}: {}", attempt, reason)),
            );
        }
        TunnelState::Error {
            message,
            suggestion,
        } => {
            state.log_vault.emit_log(
                "ERROR",
                "tunnel",
                &LogVault::redact(&format!("Tunnel Error: {} | {}", message, suggestion)),
            );
        }
        _ => {}
    }
    let _ = app.emit(EVENT_TUNNEL_STATE, ts.clone());
    emit_ball_state(app, state, "");
    sync_keep_awake(state);
    if let Some(tray) = app.tray_by_id("main-tray") {
        let tip = match ts {
            TunnelState::Online { latency_ms, .. } => {
                format!("智枢 试验版 · LingoHub — 已连接（{}ms）", latency_ms)
            }
            TunnelState::Starting | TunnelState::Probing { .. } => {
                "智枢 试验版 · LingoHub — 连接中...".to_string()
            }
            TunnelState::DegradedReconnecting { attempt, .. } => {
                format!("智枢 试验版 · LingoHub — 断线重连中（第{}次）", attempt)
            }
            TunnelState::Error { .. } => "智枢 试验版 · LingoHub — 连接线路异常".to_string(),
            TunnelState::Off => "智枢 试验版 · LingoHub — 未连接".to_string(),
        };
        let _ = tray.set_tooltip(Some(&tip));
    }
}

fn emit_ball_state(app: &AppHandle, state: &AppRuntimeState, label: &str) {
    let payload = state.ball_payload(label.to_string());
    let _ = app.emit(EVENT_BALL_STATE, payload);
}

#[inline(never)]
fn emit_ball_progress_owned(app: &AppHandle, label: String, kind: &'static str, ttl_ms: u64) {
    let _ = app.emit(
        EVENT_BALL_PROGRESS,
        BallProgressPayload {
            label,
            kind: kind.to_string(),
            ttl_ms,
        },
    );
}

#[inline(never)]
fn emit_ball_done(app: &AppHandle, label: &str, ttl_ms: u64) {
    emit_ball_progress_owned(app, label.to_string(), "done", ttl_ms);
}

#[inline(never)]
fn emit_ball_warn(app: &AppHandle, label: &str, ttl_ms: u64) {
    emit_ball_progress_owned(app, label.to_string(), "warn", ttl_ms);
}

#[inline(never)]
fn check_cloud_allowed_or_warn(app: &AppHandle, state: &AppRuntimeState) -> bool {
    if let Err(err) = state.ensure_cloud_connection_allowed() {
        state
            .log_vault
            .emit_log("WARN", "remote_config", &err.to_string());
        emit_ball_warn(app, "版本过旧，请先下载新版", 4000);
        return false;
    }
    true
}

static MAIN_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
static APPROVE_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
static DASHBOARD_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
static DASHBOARD_CLOSE_GEN: AtomicU64 = AtomicU64::new(0);
static EDGE_DOCK_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
static BALL_MENU_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
static BALL_MENU_SHOWN_AT_MS: AtomicU64 = AtomicU64::new(0);
static PANEL_BOUNDS_LAST_SAVED_MS: AtomicU64 = AtomicU64::new(0);
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);

fn hide_and_schedule_dashboard_reclaim(app: &AppHandle, win: &tauri::WebviewWindow) {
    let _ = win.hide();
    crate::platform::suspend_hidden_webview(win);
    crate::platform::trim_working_set();
    let gen = DASHBOARD_CLOSE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app_reclaim = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if DASHBOARD_CLOSE_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        if let Some(dwin) = app_reclaim.get_webview_window("dashboard") {
            if !dwin.is_visible().unwrap_or(false) {
                let _ = dwin.destroy();
                tokio::time::sleep(Duration::from_millis(400)).await;
                crate::platform::trim_working_set();
            }
        }
    });
}

fn monitor_snapshot_fingerprint(snap: &crate::monitor::MonitorSnapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let today_tok = snap.periods.get("today").map(|p| p.total_tokens).unwrap_or(0);
    let all_tok = snap.periods.get("all").map(|p| p.total_tokens).unwrap_or(0);
    let all_cost_bits = snap
        .periods
        .get("all")
        .map(|p| p.cost_usd.to_bits())
        .unwrap_or(0);
    today_tok.hash(&mut h);
    all_tok.hash(&mut h);
    all_cost_bits.hash(&mut h);
    snap.loading.hash(&mut h);
    snap.tokscale_available.hash(&mut h);
    (snap.last_scan_ms > 0).hash(&mut h);
    snap.kpis.lingoball_calls.hash(&mut h);
    snap.kpis.lingoball_saved_tokens.hash(&mut h);
    (snap.currency as u8).hash(&mut h);
    snap.last_error.hash(&mut h);
    snap.local_runtimes.len().hash(&mut h);
    for rt in &snap.local_runtimes {
        rt.id.hash(&mut h);
        rt.running.hash(&mut h);
        rt.loaded_models.len().hash(&mut h);
    }
    snap.limits.len().hash(&mut h);
    for lim in &snap.limits {
        lim.id.hash(&mut h);
        lim.status.hash(&mut h);
        lim.windows.len().hash(&mut h);
        lim.unavailable_reason.hash(&mut h);
        lim.error_message.hash(&mut h);
        lim.billing_mode.hash(&mut h);
        lim.native_balance.map(f64::to_bits).hash(&mut h);
        lim.native_currency.hash(&mut h);
        for w in &lim.windows {
            w.remaining_percent.to_bits().hash(&mut h);
            w.balance_text.hash(&mut h);
        }
    }
    snap.daily_spend.date.hash(&mut h);
    snap.daily_spend.actual_cny.to_bits().hash(&mut h);
    snap.daily_spend.actual_usd.to_bits().hash(&mut h);
    snap.daily_spend.estimated_cny.to_bits().hash(&mut h);
    snap.daily_spend.estimated_usd.to_bits().hash(&mut h);
    snap.daily_spend.has_data.hash(&mut h);
    snap.daily_spend.payg_channels_count.hash(&mut h);
    h.finish()
}

pub fn approval_payload_from_request(req: &ApprovalRequest) -> ApprovalRequestEventPayload {
    let risk = match req.kind {
        ApprovalKind::Command(lvl) => lvl,
        ApprovalKind::OAuthPairing
        | ApprovalKind::WindowScreenshot
        | ApprovalKind::PhoneSensitive(_) => RiskLevel::Red,
        ApprovalKind::ScriptWrite => {
            if req.allow_session_grant {
                RiskLevel::Yellow
            } else {
                RiskLevel::Red
            }
        }
        _ => RiskLevel::Yellow,
    };
    let verified_facts = if !req.verified_facts.action_label.trim().is_empty() {
        req.verified_facts.clone()
    } else {
        VerifiedApprovalFacts {
            action_label: req.title.clone(),
            files_preview: Vec::new(),
            total_files: 0,
            risk_level: risk,
            risk_reason: if req.detail.trim().is_empty() {
                "需要你确认后才会放行".to_string()
            } else {
                req.detail.clone()
            },
            raw_command: req.verified_facts.raw_command.clone(),
            raw_diff: req
                .verified_facts
                .raw_diff
                .clone()
                .or_else(|| req.diff_preview.clone()),
        }
    };
    let allow_similar_prefix = if matches!(req.kind, ApprovalKind::Command(RiskLevel::Yellow))
        && !ApprovalGate::is_hard_redline_request(req)
    {
        crate::security::approval::extract_safe_command_prefix_from_facts(&verified_facts)
    } else {
        None
    };
    ApprovalRequestEventPayload {
        id: req.id.clone(),
        workspace_id: req.workspace_id.clone(),
        kind: req.kind.clone(),
        risk_level: risk,
        title: req.title.clone(),
        detail: req.detail.clone(),
        diff_preview: req.diff_preview.clone(),
        allow_session_grant: req.allow_session_grant,
        timeout_secs: 0,
        editable_command: req.editable_command.clone(),
        ai_reason: req.ai_reason.clone(),
        verified_facts,
        allow_similar_prefix,
    }
}

pub fn handle_approve_window_close_requested(state: &AppRuntimeState) -> usize {
    state.approval_gate.deny_all_and_clear_passes_if_pending()
}

fn release_kill_switch_and_sync(state: &AppRuntimeState) {
    state.approval_gate.release_kill_switch();
    let policies = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_policies
        .clone();
    state.approval_gate.sync_workspace_policies(&policies);
}

fn trigger_kill_switch_ui(app: &AppHandle, state: &AppRuntimeState) {
    state.approval_gate.trigger_kill_switch();
    *state
        .last_mcp_connected
        .write()
        .unwrap_or_else(|p| p.into_inner()) = None;
    let _ = state.jobs.kill_all_jobs();
    if let Some(win) = app.get_webview_window("approve") {
        let _ = win.destroy();
    }
    emit_ball_state(app, state, "已断开");
}

fn focus_or_open_approval(app: &AppHandle, state: &AppRuntimeState) -> bool {
    let Some(next_req) = state.approval_gate.next_pending_request() else {
        emit_ball_state(app, state, "");
        return false;
    };
    let payload = approval_payload_from_request(&next_req);
    if let Some(win) = app.get_webview_window("approve") {
        let ui_zoom = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .appearance
            .ui_zoom
            .clamp(75, 150) as u8;
        crate::platform::apply_ui_zoom(&win, ui_zoom);
        let _ = win.unminimize();
        let _ = win.set_always_on_top(true);
        let _ = win.show();
        crate::platform::clamp_window_inside_work_area(&win);
        let _ = win.set_focus();
        let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
        true
    } else {
        show_or_create_window_bg(
            app.clone(),
            "approve",
            false,
            Some(Box::new(move |app_ready| {
                let app_d = app_ready.clone();
                let p_d = payload.clone();
                let _ = app_ready.emit(EVENT_APPROVAL_REQUEST, payload);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(260)).await;
                    let _ = app_d.emit(EVENT_APPROVAL_REQUEST, p_d);
                });
            })),
        );
        true
    }
}

pub(crate) fn request_graceful_exit(app: &AppHandle) {
    if SHUTDOWN_DONE.load(Ordering::SeqCst) {
        app.exit(0);
        return;
    }
    if SHUTDOWN_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let app_clone = app.clone();
    let state_opt = app.try_state::<Arc<AppRuntimeState>>().map(|s| Arc::clone(s.inner()));
    tauri::async_runtime::spawn(async move {
        crate::platform::set_keep_awake(false);
        if let Some(st) = state_opt {
            let _ = tokio::time::timeout(Duration::from_secs(4), async move {
                st.task_watchdog.stop();
                st.approval_gate.trigger_kill_switch();
                let _ = st.jobs.kill_all_jobs();
                st.lan_gate.stop_all().await;
                st.env_shield.watchdog().stop().await;
                let _ = st.tunnel_manager.stop(None).await;
                if let Some(srv) = st.mcp_server.lock().await.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(1), srv.shutdown()).await;
                }
                if let Some(nc) = st.native_control.lock().await.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(1), nc.shutdown()).await;
                }
                let _ = tokio::time::timeout(Duration::from_secs(2), st.webquota.shutdown()).await;
                let _ = st.token_stats.flush_if_dirty();
            })
            .await;
        }
        SHUTDOWN_DONE.store(true, Ordering::SeqCst);
        app_clone.exit(0);
    });
}

fn is_glass_surface_preset(preset: &str, theme: &str) -> bool {
    let p = preset.trim().to_ascii_lowercase();
    if p == "smoked-glass" || p == "emerald-aurora" {
        return true;
    }
    if p.is_empty() && theme.eq_ignore_ascii_case("dark") {
        return true;
    }
    false
}

fn apply_surface_appearance(win: &tauri::WebviewWindow, state: &AppRuntimeState) {
    let (backdrop, opacity, is_dark, use_glass) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        let theme = cfg.normalized_theme();
        (
            cfg.appearance.windows_backdrop,
            cfg.appearance.glass_opacity,
            theme != "light" && !cfg.appearance.theme_preset.eq_ignore_ascii_case("daylight-crystal"),
            is_glass_surface_preset(&cfg.appearance.theme_preset, &theme),
        )
    };
    if use_glass {
        let _ = state.driver.apply_window_vibrancy(win);
        crate::platform::apply_window_backdrop(win, backdrop, opacity, is_dark);
    } else {
        crate::platform::clear_window_backdrop(win, is_dark);
    }
}

fn embedded_app_icon() -> Option<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png")).ok()
}

fn apply_window_app_icon(app: &AppHandle, win: &tauri::WebviewWindow) {
    if let Some(icon) = embedded_app_icon().or_else(|| app.default_window_icon().cloned()) {
        let _ = win.set_icon(icon);
    }
    crate::platform::apply_window_taskbar_icon(win);
}

fn show_or_create_window_bg(
    app: AppHandle,
    label: &'static str,
    toggle_if_visible: bool,
    after_ready: Option<Box<dyn FnOnce(&AppHandle) + Send>>,
) {
    if let Some(existing) = app.get_webview_window(label) {
        let should_hide = if toggle_if_visible {
            if label == "main" {
                crate::platform::is_panel_foreground_and_healthy(&existing)
            } else {
                existing.is_visible().unwrap_or(false) && !existing.is_minimized().unwrap_or(false)
            }
        } else {
            false
        };
        if should_hide {
            if label == "main" {
                if let (Some(st), Some(bounds)) = (
                    app.try_state::<Arc<AppRuntimeState>>(),
                    crate::platform::capture_window_bounds(&existing),
                ) {
                    if let Err(err) = st.update_config(|cfg| {
                        cfg.panel_bounds = Some(bounds);
                    }) {
                        st.log_vault.emit_log(
                            "WARN",
                            "config",
                            &format!("隐藏主面板时保存窗口位置失败: {}", err),
                        );
                    }
                }
            }
            let _ = existing.hide();
            if label == "dashboard" {
                hide_and_schedule_dashboard_reclaim(&app, &existing);
            } else {
                crate::platform::suspend_hidden_webview(&existing);
                crate::platform::trim_working_set();
            }
            return;
        }
        if label == "dashboard" {
            DASHBOARD_CLOSE_GEN.fetch_add(1, Ordering::SeqCst);
        }
        crate::platform::resume_webview(&existing, label == "edge-dock");
        if label == "main" {
            let (behavior, saved_bounds, ui_zoom) = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| {
                    let cfg = st.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.window_behavior, cfg.panel_bounds, cfg.appearance.ui_zoom)
                })
                .unwrap_or((WindowBehavior::Normal, None, 100));
            let zoom_u8 = ui_zoom.clamp(75, 150) as u8;
            let ball_win = app.get_webview_window("ball");
            crate::platform::present_panel_window_with_behavior(
                &existing,
                ball_win.as_ref(),
                behavior,
                saved_bounds,
                zoom_u8,
            );
            crate::platform::apply_ui_zoom(&existing, zoom_u8);
        } else if label == "ball-menu" {
            BALL_MENU_SHOWN_AT_MS.store(crate::monitor::limits::now_unix_ms(), Ordering::SeqCst);
            let menu_h = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| ball_menu_home_height(st.inner()))
                .unwrap_or(232.0);
            let ball_win = app.get_webview_window("ball");
            crate::platform::position_popup_near_ball(&existing, ball_win.as_ref(), 256.0, menu_h);
        } else if label == "edge-dock" {
            let side = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| {
                    st.config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .edge_dock_side
                        .clone()
                })
                .unwrap_or_else(|| "right".to_string());
            crate::platform::position_edge_dock_window(&existing, &side);
            let _ = existing.show();
        } else {
            if label == "approve" {
                let ui_zoom = app
                    .try_state::<Arc<AppRuntimeState>>()
                    .map(|st| {
                        st.config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .appearance
                            .ui_zoom
                    })
                    .unwrap_or(100)
                    .clamp(75, 150) as u8;
                crate::platform::apply_ui_zoom(&existing, ui_zoom);
            }
            let _ = existing.unminimize();
            let _ = existing.show();
            if label == "approve" {
                crate::platform::clamp_window_inside_work_area(&existing);
            }
        }
        if label != "edge-dock" && label != "ball-menu" {
            let _ = existing.set_focus();
        }
        if let Some(cb) = after_ready {
            cb(&app);
        }
        return;
    }

    let flag = match label {
        "approve" => &APPROVE_WINDOW_CREATING,
        "dashboard" => &DASHBOARD_WINDOW_CREATING,
        "edge-dock" => &EDGE_DOCK_WINDOW_CREATING,
        "ball-menu" => &BALL_MENU_WINDOW_CREATING,
        _ => &MAIN_WINDOW_CREATING,
    };
    if flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // CRITICAL on Windows WebView2: WebviewWindowBuilder::build() MUST run off the main UI thread
    // (never inside a sync command / menu / tray callback) or COM STA deadlocks permanently.
    let _ = std::thread::Builder::new()
        .name(format!("lingoball-create-{}", label))
        .spawn(move || {
            let created = (|| -> Option<tauri::WebviewWindow> {
                let cfg = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|w| w.label == label)?
                    .clone();
                let built = tauri::WebviewWindowBuilder::from_config(&app, &cfg)
                    .ok()?
                    .build()
                    .ok()?;
                apply_window_app_icon(&app, &built);
                crate::platform::harden_webview_release(&built);
                if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                    let (stealth_on, ui_zoom) = {
                        let c = st.config.read().unwrap_or_else(|p| p.into_inner());
                        (c.stealth.capture_stealth, c.appearance.ui_zoom)
                    };
                    let _ = st.driver.set_capture_stealth(&built, stealth_on);
                    if label != "edge-dock" && label != "ball-menu" {
                        apply_surface_appearance(&built, st.inner());
                    }
                    let zoom_u8 = ui_zoom.clamp(75, 150) as u8;
                    match label {
                        "main" => {
                            crate::platform::reset_zoom_track("main");
                            let (behavior, saved_bounds) = {
                                let c = st.config.read().unwrap_or_else(|p| p.into_inner());
                                (c.window_behavior, c.panel_bounds)
                            };
                            let ball_win = app.get_webview_window("ball");
                            crate::platform::present_panel_window_with_behavior(
                                &built,
                                ball_win.as_ref(),
                                behavior,
                                saved_bounds,
                                zoom_u8,
                            );
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                        }
                        "approve" => {
                            crate::platform::reset_zoom_track("approve");
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                            crate::platform::center_window_inside_work_area(&built);
                        }
                        "dashboard" => {
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                            crate::platform::center_window_inside_work_area(&built);
                        }
                        "ball-menu" => {
                            BALL_MENU_SHOWN_AT_MS.store(
                                crate::monitor::limits::now_unix_ms(),
                                Ordering::SeqCst,
                            );
                            let menu_h = ball_menu_home_height(st.inner());
                            let ball_win = app.get_webview_window("ball");
                            crate::platform::position_popup_near_ball(
                                &built,
                                ball_win.as_ref(),
                                256.0,
                                menu_h,
                            );
                        }
                        "edge-dock" => {
                            let _ = st.driver.set_no_activate(&built, true);
                            let _ = st.driver.set_capture_stealth(&built, stealth_on);
                            let side = st
                                .config
                                .read()
                                .unwrap_or_else(|p| p.into_inner())
                                .edge_dock_side
                                .clone();
                            crate::platform::position_edge_dock_window(&built, &side);
                        }
                        _ => {}
                    }
                }
                if label != "ball-menu" {
                    let _ = built.show();
                }
                if label != "edge-dock" && label != "ball-menu" {
                    let _ = built.set_focus();
                }
                Some(built)
            })();

            flag.store(false, Ordering::SeqCst);

            if created.is_some() {
                if let Some(cb) = after_ready {
                    cb(&app);
                }
            }
        });
}

fn ball_menu_home_height(state: &AppRuntimeState) -> f64 {
    let n_items = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .ball_menu_shortcuts
        .len();
    let rows = (n_items.clamp(1, 6) + 1) / 2;
    188.0 + (rows.max(2) as f64) * 38.0
}

fn toggle_main_panel(app: &AppHandle) {
    show_or_create_window_bg(app.clone(), "main", true, None);
}

fn open_or_focus_main_panel(app: &AppHandle) {
    show_or_create_window_bg(app.clone(), "main", false, None);
}

fn trigger_tunnel_toggle_async(app: AppHandle, state: Arc<AppRuntimeState>) {
    tauri::async_runtime::spawn(async move {
        let phase = state.tunnel_manager.state().phase_name();
        let app_cb = app.clone();
        let state_cb = Arc::clone(&state);
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        if phase == "Off" || phase == "Error" {
            if !check_cloud_allowed_or_warn(&app, &state) {
                return;
            }
            let (chosen, proxy_mode) = match state.update_config(|cfg| {
                let kind = cfg.tunnel_kind;
                cfg.last_active_tunnel_kind = if kind == TunnelKind::None {
                    None
                } else {
                    Some(kind)
                };
                (kind, cfg.proxy_mode.clone())
            }) {
                Ok(v) => v,
                Err(err) => {
                    state.log_vault.emit_log(
                        "WARN",
                        "config",
                        &format!("保存通道启动配置失败: {}", err),
                    );
                    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.tunnel_kind, cfg.proxy_mode.clone())
                }
            };
            let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
            let provider = state.build_tunnel_provider(chosen);
            let _ = state
                .tunnel_manager
                .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
                .await;
        } else {
            if let Err(err) = state.update_config(|cfg| {
                cfg.last_active_tunnel_kind = None;
            }) {
                state.log_vault.emit_log(
                    "WARN",
                    "config",
                    &format!("保存通道关闭状态失败: {}", err),
                );
            }
            let _ = state.tunnel_manager.stop(Some(cb)).await;
        }
    });
}

fn start_tunnel_kind_async(app: AppHandle, state: Arc<AppRuntimeState>, chosen: TunnelKind) {
    tauri::async_runtime::spawn(async move {
        if !check_cloud_allowed_or_warn(&app, &state) {
            return;
        }
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let provider = state.build_tunnel_provider(chosen);
        let app_cb = app.clone();
        let state_cb = Arc::clone(&state);
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        let _ = state
            .tunnel_manager
            .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
            .await;
    });
}

fn handle_menu_action(app: &AppHandle, id: &str) {
    match id {
        "toggle" => toggle_main_panel(app),
        "dashboard" => {
            show_or_create_window_bg(app.clone(), "dashboard", false, None);
        }
        "reset_ball_pos" => {
            if let Some(ball_win) = app.get_webview_window("ball") {
                if let Some((bx, by)) = crate::platform::default_ball_position(&ball_win) {
                    crate::platform::set_window_pos_physical(&ball_win, bx, by);
                    if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                        let st_bg = Arc::clone(st.inner());
                        let _ = tauri::async_runtime::spawn_blocking(move || {
                            if let Err(err) = st_bg.update_config(|cfg| {
                                cfg.show_ball = true;
                                cfg.ball_position = Some((bx, by));
                            }) {
                                st_bg.log_vault.emit_log(
                                    "WARN",
                                    "config",
                                    &format!("重置悬浮球位置保存失败: {}", err),
                                );
                            }
                        });
                    }
                }
                let _ = ball_win.show();
                let _ = app.emit(EVENT_BALL_VISIBILITY, true);
            }
        }
        "toggle_ball" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                let next_show = match st.update_config(|cfg| {
                    cfg.show_ball = !cfg.show_ball;
                    cfg.show_ball
                }) {
                    Ok(v) => v,
                    Err(err) => {
                        st.log_vault.emit_log(
                            "WARN",
                            "config",
                            &format!("切换悬浮球显示状态保存失败: {}", err),
                        );
                        st.config.read().unwrap_or_else(|p| p.into_inner()).show_ball
                    }
                };
                if let Some(ball_win) = app.get_webview_window("ball") {
                    if next_show {
                        let _ = ball_win.show();
                    } else {
                        let _ = ball_win.hide();
                    }
                }
                let _ = app.emit(EVENT_BALL_VISIBILITY, next_show);
            }
        }
        "start_stop" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                trigger_tunnel_toggle_async(app.clone(), Arc::clone(st.inner()));
            }
        }
        "kill" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                if st.approval_gate.is_kill_switched() {
                    release_kill_switch_and_sync(st.inner());
                    emit_ball_state(app, st.inner(), "");
                    emit_ball_done(app, "已恢复", 1500);
                } else {
                    trigger_kill_switch_ui(app, st.inner());
                }
            }
        }
        "quit" => {
            request_graceful_exit(app);
        }
        _ => {}
    }
}

pub(crate) fn check_hub_service_action_gate(
    state: &AppRuntimeState,
    service_kind: &str,
    action: &str,
) -> Result<(), AppError> {
    if service_kind == "builtin_mcp"
        && matches!(
            action,
            "start_cloudflare" | "start_local" | "expose_serve" | "expose_funnel"
        )
    {
        state.ensure_cloud_connection_allowed()?;
    }
    Ok(())
}

pub(crate) fn validate_external_http_url(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::Config("只能打开有效的 http/https 网址".into()));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| AppError::Config("只能打开有效的 http/https 网址".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::Config("只能打开 http/https 网址".into()));
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::Config(
            "网址格式不安全或包含登录凭据，已拒绝打开".into(),
        ));
    }
    Ok(parsed.to_string())
}

pub fn prepare_drop_send_muse(
    state: &AppRuntimeState,
    path_str: &str,
    clipboard_ok: bool,
) -> String {
    let p = path_str.trim();
    let path_obj = Path::new(p);
    let name = path_obj
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("文件")
        .to_string();
    if !p.is_empty() {
        let mut guard = state
            .dropped_files
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let existing = guard.iter().position(|x| x.path == p);
        if let Some(idx) = existing {
            if idx > 0 {
                let item = guard.remove(idx);
                guard.insert(0, item);
            }
        } else if path_obj.is_file() {
            let ext = path_obj
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp");
            let size_bytes = std::fs::metadata(path_obj).map(|m| m.len()).unwrap_or(0);
            guard.insert(
                0,
                crate::hub::DroppedFileItem {
                    path: p.to_string(),
                    name: name.clone(),
                    is_image,
                    size_bytes,
                    dropped_at_ms: crate::monitor::limits::now_unix_ms(),
                },
            );
            guard.truncate(10);
        }
    }
    state.owner_notes.enqueue(
        None,
        format!(
            "用户刚刚拖入了文件「{}」（{}），请调用 get_dropped_files 与 read_dropped_file 查看处理。",
            name, p
        ),
        "note",
        "drop_box",
    );
    if clipboard_ok {
        format!("已备好 {}，已通知云电脑收件箱并复制提示", name)
    } else {
        format!("已入云电脑收件箱并留言通知：{}", name)
    }
}

pub fn build_ball_menu_state_from_tunnel(
    state: &AppRuntimeState,
    ts: &TunnelState,
) -> BallMenuState {
    let phase = ts.phase_name();
    let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let active_mcp_ep = match ts {
        TunnelState::Online { public_url, .. } => {
            let clean = public_url.trim().trim_end_matches('/');
            if clean.is_empty() {
                None
            } else {
                Some(format!("{}/mcp/{}", clean, state.auth.mcp_token()))
            }
        }
        _ => None,
    };
    let tunnel_running = phase == "Online" && active_mcp_ep.is_some();
    let mon = state.monitor.get_snapshot();
    let lb_rate = state.token_stats.snapshot().rate_tok_per_min.round().max(0.0) as u64;
    let wd_rate = state.task_watchdog.live_rate_tok_per_min();
    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
    let today = mon.periods.get("today");
    let last7d_total = mon.periods.get("last7d").map(|p| p.total_tokens).unwrap_or(0);
    let active_7d_days = mon
        .daily_history
        .iter()
        .rev()
        .take(7)
        .filter(|d| d.total_tokens > 0)
        .count()
        .max(1) as u64;
    let avg_7d_tokens = last7d_total / active_7d_days;
    let mut shortcuts = cfg.ball_menu_shortcuts.clone();
    crate::config::migrate_ball_menu_shortcuts(&mut shortcuts);
    let service_lights = crate::hub::build_fast_service_lights(
        &cfg.hub_services,
        tunnel_running,
        mcp_port,
        active_mcp_ep.as_deref(),
    );
    let last_dropped_file = state
        .dropped_files
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .first()
        .cloned();
    BallMenuState {
        tunnel_running,
        tunnel_phase: phase.to_string(),
        kill_switched: state.approval_gate.is_kill_switched(),
        skin: cfg.skin.clone(),
        task_watchdog_enabled: cfg.task_watchdog_enabled,
        daily_budget_amount: cfg.daily_budget_amount,
        daily_budget_currency: cfg.daily_budget_currency.clone(),
        ball_size: cfg.ball_size.clone(),
        today_tokens: today.map(|p| p.total_tokens).unwrap_or(0),
        today_cost_usd: today.map(|p| p.cost_usd).unwrap_or(0.0),
        avg_7d_tokens,
        usd_to_cny: mon.usd_to_cny,
        currency: match cfg.monitor.currency {
            crate::config::CurrencyCode::USD => "USD".to_string(),
            crate::config::CurrencyCode::CNY => "CNY".to_string(),
        },
        live_rate_tok_per_min: lb_rate.max(wd_rate),
        ball_menu_shortcuts: shortcuts,
        service_lights,
        last_dropped_file,
        mode_hint: "home".to_string(),
        appearance: cfg.appearance.clone(),
        theme: cfg.normalized_theme(),
    }
}

fn sync_extra_workspaces_full_auto(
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolveApprovalOutcome {
    pub resolved: bool,
    pub was_edited: bool,
    pub now_full_auto: bool,
    pub trust_ws: bool,
    pub eff_prefix: Option<String>,
    pub target_ws_id: String,
    pub policy_dirty: bool,
    pub full_auto_early_false: bool,
}

pub(crate) fn resolve_approval_core(
    state: &AppRuntimeState,
    id: &str,
    approved: bool,
    remember_session: bool,
    edited_command: Option<String>,
    trust_workspace: Option<bool>,
    allow_similar_prefix: Option<String>,
    grant_mode: Option<String>,
) -> Result<ResolveApprovalOutcome, String> {
    let mode = grant_mode.as_deref().map(str::trim).unwrap_or("");
    let trust_ws = approved
        && (trust_workspace.unwrap_or(false) || mode == "allow_all" || mode == "trust_workspace");

    // 批准时若带有编辑后的命令，必须先按执行字段长度上限与 Unicode 16.0.0 Cc/Cf/Zl/Zp 复核；
    // 校验失败时立即将待决请求置为拒绝状态并唤醒等待方，严禁静默截断、剥离字符或回退执行原命令。
    if approved {
        if let Some(ref raw_edit) = edited_command {
            if !raw_edit.is_empty() && raw_edit.trim().is_empty() {
                state.approval_gate.reject_pending_by_id(id);
                return Err("编辑后的命令不能仅包含空白字符，已拒绝本次放行".to_string());
            }
            if let Err(err) =
                crate::security::cmd_guard::CmdGuard::validate_command_and_encoded(raw_edit)
            {
                state.approval_gate.reject_pending_by_id(id);
                return Err(err.to_string());
            }
        }
    }

    let was_edited = approved
        && edited_command
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false);
    let full_auto_req = approved && mode == "full_auto" && !was_edited;
    let has_similar_req = allow_similar_prefix
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let eff_prefix = if approved && !was_edited {
        match mode {
            "allow_once" | "deny" | "cancel" => None,
            "allow_similar" | "" => allow_similar_prefix
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        }
    } else {
        None
    };
    let eff_remember = approved
        && !was_edited
        && mode != "allow_similar"
        && !has_similar_req
        && (remember_session || mode == "allow_session");
    let target_ws_id = state
        .approval_gate
        .list_pending_requests()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.workspace_id)
        .unwrap_or_else(|| state.active_workspace_id());

    let ok = if full_auto_req {
        let is_ro = {
            let active_ws_snap = state.active_workspace();
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            cfg.policy_for_workspace(&target_ws_id).read_only
                || (target_ws_id == active_ws_snap.workspace_id && active_ws_snap.read_only)
        };
        if is_ro || !state.approval_gate.resolve_with_full_auto(id, true) {
            return Ok(ResolveApprovalOutcome {
                resolved: false,
                was_edited,
                now_full_auto: false,
                trust_ws,
                eff_prefix,
                target_ws_id,
                policy_dirty: false,
                full_auto_early_false: true,
            });
        }
        true
    } else {
        state
            .approval_gate
            .resolve_with_prefix_checked(
                id,
                approved,
                eff_remember,
                trust_ws,
                eff_prefix.clone(),
                edited_command,
            )
            .map_err(|e| e.to_string())?
    };

    let now_full_auto = approved
        && !was_edited
        && full_auto_req
        && state.approval_gate.is_workspace_full_auto(&target_ws_id);
    let now_trusted =
        approved && !was_edited && state.approval_gate.is_workspace_trusted(&target_ws_id);
    let latest_prefixes = state
        .approval_gate
        .list_allowed_command_prefixes(&target_ws_id);
    let active_ws_snap = state.active_workspace();
    let active_ws = active_ws_snap.workspace_id.clone();
    let active_ro = active_ws_snap.read_only;
    let (policy_dirty, linked_full_auto_ws_ids) = state
        .try_update_config_if(|cfg| {
            let mut policy_dirty = false;
            let mut linked_full_auto_ws_ids = Vec::new();
            let mut pol = cfg.policy_for_workspace(&target_ws_id);
            if now_full_auto {
                if !pol.full_auto {
                    pol.full_auto = true;
                    policy_dirty = true;
                }
                if !pol.trusted_auto_approve {
                    pol.trusted_auto_approve = true;
                    policy_dirty = true;
                }
            }
            if now_trusted && !pol.trusted_auto_approve {
                pol.trusted_auto_approve = true;
                policy_dirty = true;
            }
            if pol.allowed_command_prefixes != latest_prefixes {
                pol.allowed_command_prefixes = latest_prefixes;
                policy_dirty = true;
            }
            if policy_dirty {
                cfg.set_workspace_policy(&target_ws_id, pol);
            }
            if now_full_auto {
                if active_ws != target_ws_id {
                    let mut active_pol = cfg.policy_for_workspace(&active_ws);
                    if !active_ro && !active_pol.read_only {
                        if !active_pol.full_auto || !active_pol.trusted_auto_approve {
                            active_pol.full_auto = true;
                            active_pol.trusted_auto_approve = true;
                            cfg.set_workspace_policy(&active_ws, active_pol);
                            policy_dirty = true;
                        }
                        linked_full_auto_ws_ids.push(active_ws.clone());
                    }
                }
                let (extra_ids, extra_changed) =
                    sync_extra_workspaces_full_auto(cfg, &active_ws, &target_ws_id, true);
                if extra_changed {
                    policy_dirty = true;
                }
                linked_full_auto_ws_ids.extend(extra_ids);
                if target_ws_id != active_ws {
                    let active_after = cfg.policy_for_workspace(&active_ws);
                    cfg.auto_approve_readonly_cmds = active_after.auto_approve_readonly_cmds;
                    cfg.auto_approve_normal_writes = active_after.auto_approve_normal_writes;
                }
            }
            Ok((policy_dirty, (policy_dirty, linked_full_auto_ws_ids)))
        })
        .map_err(|e| e.to_string())?;
    for ws_id in linked_full_auto_ws_ids {
        state.approval_gate.set_workspace_full_auto(&ws_id, true);
    }

    Ok(ResolveApprovalOutcome {
        resolved: ok,
        was_edited,
        now_full_auto,
        trust_ws,
        eff_prefix,
        target_ws_id,
        policy_dirty,
        full_auto_early_false: false,
    })
}

mod commands {
    use super::*;
    use tauri::State;

    trait CmdStateExt {
        fn inner(&self) -> &Arc<AppRuntimeState>;
    }
    impl CmdStateExt for Arc<AppRuntimeState> {
        #[inline(always)]
        fn inner(&self) -> &Arc<AppRuntimeState> {
            self
        }
    }

    trait FromJoinError {
        fn from_join_error(err: tokio::task::JoinError) -> Self;
    }

    impl FromJoinError for AppError {
        fn from_join_error(err: tokio::task::JoinError) -> Self {
            AppError::Platform(format!("后台任务异常终止: {}", err))
        }
    }

    impl FromJoinError for crate::webquota::client_tx::FusionError {
        fn from_join_error(err: tokio::task::JoinError) -> Self {
            crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Unavailable,
                &format!("后台任务异常终止: {}", err),
                true,
                "retry_later",
            )
        }
    }

    impl FromJoinError for String {
        fn from_join_error(err: tokio::task::JoinError) -> Self {
            format!("后台任务异常终止: {}", err)
        }
    }

    async fn spawn_blocking_ipc<T, E, F>(f: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: FromJoinError + Send + 'static,
        F: FnOnce() -> Result<T, E> + Send + 'static,
    {
        match tokio::task::spawn_blocking(f).await {
            Ok(res) => res,
            Err(join_err) => Err(E::from_join_error(join_err)),
        }
    }

    #[tauri::command]
    pub fn get_app_state(state: State<'_, Arc<AppRuntimeState>>) -> AppStateSnapshot {
        state.snapshot()
    }

    pub async fn switch_workspace(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        new_root: String,
        terminate_old_jobs: bool,
    ) -> Result<SwitchWorkspaceOutcome, AppError> {
        let outcome = super::switch_workspace_async(
            Arc::clone(state.inner()),
            PathBuf::from(&new_root),
            terminate_old_jobs,
        )
        .await?;
        emit_ball_state(&app, state.inner(), "");
        if outcome.switched {
            let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.workspace_id);
        }
        Ok(outcome)
    }

    #[tauri::command]
    pub fn toggle_workspace_readonly(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        read_only: bool,
    ) -> Result<bool, AppError> {
        let (ws_id, actual_ro, denied) = state.set_active_workspace_readonly(read_only)?;
        if actual_ro && denied > 0 && state.approval_gate.next_pending_request().is_none() {
            if let Some(win) = app.get_webview_window("approve") {
                let _ = win.destroy();
            }
        }
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &ws_id);
        emit_ball_state(&app, state.inner(), "");
        Ok(actual_ro)
    }

    pub async fn trigger_kill_switch(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<(), AppError> {
        state
            .log_vault
            .emit_log("WARN", "kill_switch", "Kill Switch triggered by user");
        trigger_kill_switch_ui(&app, state.inner());
        Ok(())
    }

    #[tauri::command]
    pub fn release_kill_switch(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) {
        release_kill_switch_and_sync(state.inner());
        state
            .log_vault
            .emit_log("INFO", "kill_switch", "Kill Switch released");
        emit_ball_state(&app, state.inner(), "");
        emit_ball_done(&app, "已恢复", 1500);
    }

    pub async fn start_tunnel(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        kind: Option<TunnelKind>,
    ) -> Result<TunnelState, AppError> {
        state.ensure_cloud_connection_allowed()?;
        let chosen = state.update_config(|cfg| {
            let k = kind.unwrap_or(cfg.tunnel_kind);
            cfg.tunnel_kind = k;
            cfg.last_active_tunnel_kind = if k == TunnelKind::None { None } else { Some(k) };
            k
        })?;

        let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        let provider = state.build_tunnel_provider(chosen);
        let app_cb = app.clone();
        let state_cb = Arc::clone(state.inner());
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        let final_state = state
            .tunnel_manager
            .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
            .await;
        Ok(final_state)
    }

    pub async fn stop_tunnel(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<TunnelState, AppError> {
        state.update_config(|cfg| {
            cfg.last_active_tunnel_kind = None;
        })?;
        *state
            .last_mcp_connected
            .write()
            .unwrap_or_else(|p| p.into_inner()) = None;
        let app_cb = app.clone();
        let state_cb = Arc::clone(state.inner());
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        Ok(state.tunnel_manager.stop(Some(cb)).await)
    }

    #[tauri::command]
    pub fn save_settings(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        payload: SaveSettingsPayload,
    ) -> Result<AppStateSnapshot, AppError> {
        let SaveSettingsPayload {
            tunnel_kind,
            proxy_mode,
            port,
            auto_approve_readonly_cmds,
            auto_approve_normal_writes,
            skin,
            theme,
            ngrok_domain,
            custom_tunnel_url,
            custom_tunnel_kind,
            custom_tunnel_bin,
            custom_tunnel_server,
            custom_tunnel_config,
            cf_named_tunnel,
            auto_connect,
            show_ball,
            daily_budget_amount,
            daily_budget_currency,
            task_watchdog_enabled,
            task_watchdog_sound,
            ball_opacity,
            ball_size,
            ball_menu_shortcuts,
            ngrok_authtoken,
            cloudflare_token,
            custom_token,
            keep_awake_on_tunnel,
            lan_gate_pin,
            pinky_bridge_enabled,
        } = payload;

        let active_ws_snap = state.active_workspace();
        let ws_id = active_ws_snap.workspace_id.clone();
        let ro = active_ws_snap.read_only;

        struct SaveSettingsEffects {
            tunnel_kind_changed: bool,
            skin_changed: bool,
            theme_dark_opt: Option<bool>,
            proxy_mode_updated: Option<crate::config::ProxyMode>,
            pinky_bridge_updated: Option<bool>,
            show_ball_updated: Option<bool>,
            task_watchdog_enabled: Option<bool>,
            task_watchdog_sound: Option<bool>,
            ball_size_updated: Option<String>,
            prefs_payload: Option<BallPrefsPayload>,
            ws_policy: WorkspaceSafetyPolicy,
            all_policies: HashMap<String, WorkspaceSafetyPolicy>,
        }

        let effects = state.update_config(|cfg| {
            let mut tunnel_kind_changed = false;
            let mut skin_changed = false;
            let mut theme_dark_opt: Option<bool> = None;
            let mut proxy_mode_updated = None;
            let mut pinky_bridge_updated = None;
            let mut show_ball_updated = None;
            let mut wd_enabled_updated = None;
            let mut wd_sound_updated = None;
            let mut ball_size_updated = None;

            if let Some(k) = tunnel_kind {
                if cfg.tunnel_kind != k {
                    tunnel_kind_changed = true;
                }
                cfg.tunnel_kind = k;
            }
            if let Some(pm) = proxy_mode {
                cfg.proxy_mode = pm.clone();
                proxy_mode_updated = Some(pm);
            }
            if let Some(ka) = keep_awake_on_tunnel {
                cfg.keep_awake_on_tunnel = ka;
            }
            if let Some(pin) = lan_gate_pin {
                let t = pin.trim().chars().take(12).collect::<String>();
                cfg.lan_gate_pin = if t.is_empty() { None } else { Some(t) };
            }
            if let Some(p) = port {
                cfg.port = p;
            }
            if let Some(v) = auto_approve_readonly_cmds {
                cfg.auto_approve_readonly_cmds = v;
            }
            if let Some(v) = auto_approve_normal_writes {
                cfg.auto_approve_normal_writes = v;
            }
            if let Some(s) = skin {
                cfg.skin = s;
                skin_changed = true;
            }
            if let Some(t) = theme {
                let norm = t.trim().to_ascii_lowercase();
                if norm == "light" || norm == "dark" || norm == "obsidian" {
                    theme_dark_opt = Some(norm != "light");
                    cfg.theme = norm;
                }
            }
            if let Some(dom) = ngrok_domain {
                cfg.ngrok_domain = crate::tunnel::ngrok_native::normalize_ngrok_domain(&dom);
            }
            if let Some(u) = custom_tunnel_url {
                let t = u.trim().to_string();
                cfg.custom_tunnel_url = if t.is_empty() { None } else { Some(t) };
            }
            if let Some(k) = custom_tunnel_kind {
                let t = k.trim().to_string();
                cfg.custom_tunnel_kind = if t.is_empty() { None } else { Some(t) };
            }
            if let Some(b) = custom_tunnel_bin {
                let t = b.to_string_lossy().trim().to_string();
                cfg.custom_tunnel_bin = if t.is_empty() { None } else { Some(PathBuf::from(t)) };
            }
            if let Some(s) = custom_tunnel_server {
                let t = s.trim().to_string();
                cfg.custom_tunnel_server = if t.is_empty() { None } else { Some(t) };
            }
            if let Some(c) = custom_tunnel_config {
                let t = c.to_string_lossy().trim().to_string();
                cfg.custom_tunnel_config = if t.is_empty() { None } else { Some(PathBuf::from(t)) };
            }
            if let Some(v) = cf_named_tunnel {
                cfg.cf_named_tunnel = v;
            }
            if let Some(v) = auto_connect {
                cfg.auto_connect = v;
            }
            if let Some(v) = pinky_bridge_enabled {
                cfg.pinky_bridge_enabled = v;
                pinky_bridge_updated = Some(v);
            }
            if let Some(v) = show_ball {
                cfg.show_ball = v;
                show_ball_updated = Some(v);
            }
            let mut prefs_dirty = false;
            if let Some(v) = daily_budget_amount {
                cfg.daily_budget_amount = v.min(1_000_000);
                prefs_dirty = true;
            }
            if let Some(cur) = daily_budget_currency {
                let c = cur.trim().to_ascii_uppercase();
                if c == "CNY" || c == "USD" {
                    cfg.daily_budget_currency = c;
                    prefs_dirty = true;
                }
            }
            if let Some(v) = task_watchdog_enabled {
                cfg.task_watchdog_enabled = v;
                wd_enabled_updated = Some(v);
                prefs_dirty = true;
            }
            if let Some(v) = task_watchdog_sound {
                cfg.task_watchdog_sound = v;
                wd_sound_updated = Some(v);
                prefs_dirty = true;
            }
            if let Some(v) = ball_opacity {
                cfg.ball_opacity = v.clamp(25, 100);
                prefs_dirty = true;
            }
            if let Some(sz) = ball_size {
                let norm = crate::config::normalize_ball_size(&sz);
                cfg.ball_size = norm.clone();
                ball_size_updated = Some(norm);
                prefs_dirty = true;
            }
            if let Some(items) = ball_menu_shortcuts {
                let mut cleaned: Vec<crate::config::BallMenuShortcut> = items
                    .into_iter()
                    .filter_map(|mut it| {
                        it.id = it.id.trim().chars().take(32).collect();
                        it.label = it.label.trim().chars().take(18).collect();
                        it.kind = it.kind.trim().to_ascii_lowercase();
                        it.target = it.target.trim().chars().take(512).collect();
                        if it.id.is_empty()
                            || it.label.is_empty()
                            || it.target.is_empty()
                            || !matches!(it.kind.as_str(), "builtin" | "url" | "path" | "snippet")
                        {
                            return None;
                        }
                        Some(it)
                    })
                    .take(6)
                    .collect();
                crate::config::migrate_ball_menu_shortcuts(&mut cleaned);
                cfg.ball_menu_shortcuts = cleaned;
            }
            let prefs_payload = prefs_dirty.then(|| BallPrefsPayload {
                daily_budget_amount: cfg.daily_budget_amount,
                daily_budget_currency: cfg.daily_budget_currency.clone(),
                task_watchdog_enabled: cfg.task_watchdog_enabled,
                task_watchdog_sound: cfg.task_watchdog_sound,
                ball_opacity: cfg.ball_opacity,
                ball_size: cfg.ball_size.clone(),
            });
            let mut ws_policy = cfg.policy_for_workspace(&ws_id);
            ws_policy.read_only = ro;
            ws_policy.auto_approve_readonly_cmds = cfg.auto_approve_readonly_cmds;
            ws_policy.auto_approve_normal_writes = cfg.auto_approve_normal_writes;
            cfg.set_workspace_policy(&ws_id, ws_policy.clone());
            let all_policies = cfg.workspace_policies.clone();
            SaveSettingsEffects {
                tunnel_kind_changed,
                skin_changed,
                theme_dark_opt,
                proxy_mode_updated,
                pinky_bridge_updated,
                show_ball_updated,
                task_watchdog_enabled: wd_enabled_updated,
                task_watchdog_sound: wd_sound_updated,
                ball_size_updated,
                prefs_payload,
                ws_policy,
                all_policies,
            }
        })?;

        if let Some(pm) = effects.proxy_mode_updated {
            state.tunnel_manager.set_proxy_mode(pm);
        }
        if let Some(v) = effects.pinky_bridge_updated {
            state.pinky_proxy.set_enabled(v);
        }
        if let Some(v) = effects.show_ball_updated {
            if let Some(ball_win) = app.get_webview_window("ball") {
                if v {
                    let _ = ball_win.show();
                } else {
                    let _ = ball_win.hide();
                }
            }
            let _ = app.emit(EVENT_BALL_VISIBILITY, v);
        }
        if let Some(v) = effects.task_watchdog_enabled {
            state.task_watchdog.set_enabled(v);
        }
        if let Some(v) = effects.task_watchdog_sound {
            state.task_watchdog.set_sound(v);
        }
        if let Some(norm) = effects.ball_size_updated {
            if let Some(ball_win) = app.get_webview_window("ball") {
                crate::platform::set_ball_size_tier(&ball_win, &norm);
            }
        }
        if let Some(prefs) = effects.prefs_payload {
            let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
        }
        state
            .approval_gate
            .sync_workspace_policies(&effects.all_policies);
        state.mcp_service.update_policy(McpToolsPolicy {
            auto_approve_readonly_cmds: effects.ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: effects.ws_policy.auto_approve_normal_writes,
        });

        let mut secrets_changed = false;
        {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(tok) = ngrok_authtoken.filter(|s| !s.trim().is_empty()) {
                sec.ngrok_authtoken = Some(tok);
                secrets_changed = true;
            }
            if let Some(tok) = cloudflare_token.filter(|s| !s.trim().is_empty()) {
                sec.cloudflare_token = Some(tok);
                secrets_changed = true;
            }
            if let Some(tok) = custom_token.filter(|s| !s.trim().is_empty()) {
                sec.custom_token = Some(tok);
                secrets_changed = true;
            }
        }

        if effects.tunnel_kind_changed {
            let app_cb = app.clone();
            let state_cb = Arc::clone(state.inner());
            let cb = Arc::new(move |ts: &TunnelState| {
                emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
            });
            state.tunnel_manager.clear_error_state(Some(cb));
        }
        if effects.skin_changed {
            let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
        }
        if let Some(_is_dark) = effects.theme_dark_opt {
            for label in ["main", "approve", "dashboard"] {
                if let Some(win) = app.get_webview_window(label) {
                    apply_surface_appearance(&win, state.inner());
                }
            }
            let (theme, appearance) = {
                let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                (cfg.normalized_theme(), cfg.appearance.clone())
            };
            let _ = app.emit(
                EVENT_APPEARANCE_UPDATED,
                AppearanceUpdatedPayload { theme, appearance },
            );
        }

        sync_keep_awake(state.inner());
        if secrets_changed {
            state.persist_secrets()?;
        }
        emit_ball_state(&app, state.inner(), "");
        Ok(state.snapshot())
    }

    pub async fn run_net_diag(
        state: Arc<AppRuntimeState>,
    ) -> Result<NetDiagReport, AppError> {
        let mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        Ok(exec_net_diag(&mode).await)
    }

    #[tauri::command]
    pub fn start_oauth_pairing(
        state: State<'_, Arc<AppRuntimeState>>,
        ttl_secs: Option<u64>,
    ) -> OAuthPairingStartResponse {
        let ttl = ttl_secs.unwrap_or(300).clamp(30, 600);
        let pin = state.auth.oauth().start_pairing_window(ttl);
        OAuthPairingStartResponse {
            pin,
            expires_in_secs: ttl,
        }
    }

    #[tauri::command]
    pub fn revoke_oauth_client(
        state: State<'_, Arc<AppRuntimeState>>,
        client_id: String,
    ) -> bool {
        state.auth.oauth().revoke_client(&client_id)
    }

    #[tauri::command]
    pub fn get_pending_approval(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Option<ApprovalRequestEventPayload> {
        state
            .approval_gate
            .next_pending_request()
            .map(|r| approval_payload_from_request(&r))
    }

    #[tauri::command]
    pub fn clear_ball_custom_skin(app: AppHandle) {
        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
    }

    #[tauri::command]
    pub fn set_ball_custom_skin(app: AppHandle, data_url: String) -> Result<(), AppError> {
        let trimmed = data_url.trim();
        if trimmed.is_empty() {
            let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
            return Ok(());
        }
        if !trimmed.starts_with("data:image/") || trimmed.len() > 512_000 {
            return Err(AppError::Config("自定义图片格式无效或体积超过 500KB".into()));
        }
        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, trimmed);
        Ok(())
    }

    #[derive(Debug, Clone, serde::Serialize)]
    pub struct PickedShortcutTarget {
        pub path: String,
        pub label: String,
    }

    pub async fn pick_shortcut_target(
        app: AppHandle,
        mode: String,
    ) -> Result<Option<PickedShortcutTarget>, AppError> {
        use tauri_plugin_dialog::DialogExt;
        let is_folder = mode.trim().eq_ignore_ascii_case("folder");
        let app_for_dialog = app.clone();
        let picked = tokio::task::spawn_blocking(move || {
            if is_folder {
                app_for_dialog
                    .dialog()
                    .file()
                    .set_title("选择要快捷打开的文件夹")
                    .blocking_pick_folder()
            } else {
                app_for_dialog
                    .dialog()
                    .file()
                    .set_title("选择要快捷打开的软件或文件")
                    .add_filter("软件与快捷方式", &["exe", "lnk", "bat", "cmd"])
                    .add_filter("所有文件", &["*"])
                    .blocking_pick_file()
            }
        })
        .await
        .map_err(|e| AppError::Platform(e.to_string()))?;

        let Some(file_path) = picked else {
            return Ok(None);
        };
        let path_buf = file_path
            .into_path()
            .map_err(|e| AppError::Platform(e.to_string()))?;
        let label = if is_folder {
            path_buf
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("文件夹")
                .to_string()
        } else {
            path_buf
                .file_stem()
                .or_else(|| path_buf.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("应用")
                .to_string()
        };
        let clean_label: String = label.trim().chars().take(14).collect();
        Ok(Some(PickedShortcutTarget {
            path: path_buf.to_string_lossy().to_string(),
            label: if clean_label.is_empty() {
                if is_folder { "文件夹".to_string() } else { "应用".to_string() }
            } else {
                clean_label
            },
        }))
    }

    #[tauri::command]
    pub fn resolve_approval(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        id: String,
        approved: bool,
        remember_session: bool,
        edited_command: Option<String>,
        trust_workspace: Option<bool>,
        allow_similar_prefix: Option<String>,
        grant_mode: Option<String>,
    ) -> Result<bool, String> {
        let outcome = match resolve_approval_core(
            state.inner(),
            &id,
            approved,
            remember_session,
            edited_command,
            trust_workspace,
            allow_similar_prefix,
            grant_mode,
        ) {
            Ok(out) => out,
            Err(err) => {
                if let Some(next_req) = state.approval_gate.next_pending_request() {
                    let payload = approval_payload_from_request(&next_req);
                    let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
                } else {
                    if let Some(win) = app.get_webview_window("approve") {
                        let _ = win.destroy();
                    }
                    crate::platform::trim_working_set();
                    emit_ball_done(&app, "已拒绝（命令校验未通过）", 2200);
                }
                emit_ball_state(&app, state.inner(), "");
                return Err(err);
            }
        };
        if outcome.full_auto_early_false {
            return Ok(false);
        }
        if outcome.policy_dirty {
            let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.target_ws_id);
        }
        if let Some(next_req) = state.approval_gate.next_pending_request() {
            let payload = approval_payload_from_request(&next_req);
            let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
            // Keep the same webview and keyboard focus as the queue advances.
        } else {
            if let Some(win) = app.get_webview_window("approve") {
                let _ = win.destroy();
            }
            crate::platform::trim_working_set();
            let done_label = if !approved {
                "已拒绝"
            } else if outcome.was_edited {
                "已修改并放行"
            } else if outcome.now_full_auto {
                "已开启全自动放行"
            } else if outcome.trust_ws {
                "已信任本文件夹"
            } else if outcome.eff_prefix.is_some() {
                "已记住同类放行"
            } else {
                "已放行"
            };
            emit_ball_done(&app, done_label, 1800);
        }
        emit_ball_state(&app, state.inner(), "");
        Ok(outcome.resolved)
    }

    #[tauri::command]
    pub fn revoke_command_prefix(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        workspace_id: String,
        prefix: String,
    ) -> Result<bool, AppError> {
        let removed = state
            .approval_gate
            .revoke_command_prefix(&workspace_id, &prefix);
        let latest = state
            .approval_gate
            .list_allowed_command_prefixes(&workspace_id);
        let changed = state.try_update_config_if(|cfg| {
            let mut pol = cfg.policy_for_workspace(&workspace_id);
            let dirty = pol.allowed_command_prefixes != latest;
            if dirty {
                pol.allowed_command_prefixes = latest;
                cfg.set_workspace_policy(&workspace_id, pol);
            }
            Ok((dirty || removed, dirty))
        })?;
        if changed || removed {
            let _ = app.emit(EVENT_WORKSPACE_CHANGED, &workspace_id);
        }
        Ok(removed)
    }

    #[tauri::command]
    pub fn show_main_panel(app: AppHandle) {
        open_or_focus_main_panel(&app);
    }

    #[tauri::command]
    pub fn set_workspace_trust(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        trusted: bool,
    ) -> Result<bool, AppError> {
        let ws_id = state.active_workspace_id();
        if trusted {
            state.approval_gate.trust_workspace(&ws_id);
            if let Some(next_req) = state.approval_gate.next_pending_request() {
                let _ = app.emit(EVENT_APPROVAL_REQUEST, approval_payload_from_request(&next_req));
            } else if let Some(win) = app.get_webview_window("approve") {
                let _ = win.destroy();
            }
        } else {
            state.approval_gate.revoke_workspace_trust(&ws_id);
        }
        let now_trusted = state.approval_gate.is_workspace_trusted(&ws_id);
        state.update_config(|cfg| {
            let mut pol = cfg.policy_for_workspace(&ws_id);
            pol.trusted_auto_approve = now_trusted;
            if !trusted {
                pol.full_auto = false;
            }
            cfg.set_workspace_policy(&ws_id, pol);
        })?;
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, ws_id);
        emit_ball_state(&app, state.inner(), "");
        Ok(now_trusted)
    }

    #[tauri::command]
    pub fn set_workspace_full_auto(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        enabled: bool,
        workspace_id: Option<String>,
    ) -> Result<bool, String> {
        let (ws_id, now_full_auto) = state
            .apply_workspace_full_auto(workspace_id.as_deref(), enabled)?;
        if enabled {
            if let Some(next_req) = state.approval_gate.next_pending_request() {
                let _ = app.emit(EVENT_APPROVAL_REQUEST, approval_payload_from_request(&next_req));
            } else if let Some(win) = app.get_webview_window("approve") {
                let _ = win.destroy();
            }
        }
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &ws_id);
        emit_ball_state(&app, state.inner(), "");
        Ok(now_full_auto)
    }

    #[tauri::command]
    pub fn focus_approval_window(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> bool {
        focus_or_open_approval(&app, state.inner())
    }

    pub async fn undo_checkpoint(
        state: Arc<AppRuntimeState>,
        checkpoint_id: Option<String>,
        recent_minutes: Option<u64>,
    ) -> Result<Vec<String>, AppError> {
        spawn_blocking_ipc(move || {
            let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let ws = state.active_workspace();
            if ws.read_only {
                return Err(AppError::Security("只读模式下无法恢复快照".into()));
            }
            let guard = Arc::clone(&ws.path_guard);
            let store = state.checkpoints.scoped(Arc::clone(&guard));
            let mins = recent_minutes.unwrap_or(5).clamp(1, 1440);
            let mut restored_count = 0;
            for g in guard.roots().filter(|g| !g.read_only) {
                let ws_id = compute_workspace_id(g.canonical_root());
                if let Some(id) = &checkpoint_id {
                    if store.contains_id(&ws_id, id) {
                        let restored = store.undo_single(&ws_id, id)?;
                        return Ok(vec![restored.display().to_string()]);
                    }
                } else {
                    restored_count += store.undo_recent_minutes(&ws_id, mins)?;
                }
            }
            if checkpoint_id.is_some() {
                return Err(AppError::Security("快照不在可写工作区".into()));
            }
            Ok((0..restored_count)
                .map(|i| format!("restored_item_{}", i + 1))
                .collect())
        })
        .await
    }

    #[tauri::command]
    pub fn set_ball_stealth_options(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        stealth: StealthConfig,
    ) -> Result<StealthConfig, AppError> {
        state.update_config(|cfg| {
            cfg.stealth = stealth.clone();
        })?;
        for label in ["ball", "main", "approve", "dashboard", "ball-menu", "edge-dock"] {
            if let Some(w) = app.get_webview_window(label) {
                let _ = state.driver.set_capture_stealth(&w, stealth.capture_stealth);
            }
        }
        emit_ball_state(&app, state.inner(), "");
        Ok(stealth)
    }

    pub async fn expand_ball_window(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        expanded: bool,
        toggle_panel: Option<bool>,
    ) -> Result<(), AppError> {
        if toggle_panel.unwrap_or(false) {
            if state.approval_gate.pending_count() > 0 {
                focus_or_open_approval(&app, state.inner());
            } else {
                toggle_main_panel(&app);
            }
            return Ok(());
        }
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_expanded(&ball_win, expanded);
        }
        Ok(())
    }

    #[tauri::command]
    pub fn begin_ball_drag(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<bool, AppError> {
        let Some(ball_win) = app.get_webview_window("ball") else {
            return Ok(false);
        };
        let app_fin = app.clone();
        let st_fin = Arc::clone(state.inner());
        crate::platform::begin_ball_drag(
            &ball_win,
            Box::new(move |was_dragged, final_pos| {
                if was_dragged {
                    if let Some((x, y)) = final_pos {
                        let save_x = crate::platform::adjust_ball_pos_for_save(x);
                        if let Err(err) = st_fin.update_config(|cfg| {
                            cfg.ball_position = Some((save_x, y));
                        }) {
                            st_fin.log_vault.emit_log(
                                "WARN",
                                "config",
                                &format!("拖动悬浮球保存位置失败: {}", err),
                            );
                        }
                    }
                } else if st_fin.approval_gate.pending_count() > 0 {
                    focus_or_open_approval(&app_fin, &st_fin);
                } else {
                    toggle_main_panel(&app_fin);
                }
                let _ = app_fin.emit(EVENT_BALL_DRAG_ENDED, was_dragged);
            }),
        )
    }

    #[tauri::command]
    pub fn update_ball_drag(app: AppHandle, dx: i32, dy: i32) -> Result<(), AppError> {
        let Some(ball_win) = app.get_webview_window("ball") else {
            return Ok(());
        };
        crate::platform::update_ball_drag(&ball_win, dx, dy)
    }

    #[tauri::command]
    pub fn end_ball_drag(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<Option<(i32, i32)>, AppError> {
        let Some(ball_win) = app.get_webview_window("ball") else {
            return Ok(None);
        };
        let final_pos = crate::platform::end_ball_drag(&ball_win);
        if let Some((x, y)) = final_pos {
            let save_x = crate::platform::adjust_ball_pos_for_save(x);
            state.update_config(|cfg| {
                cfg.ball_position = Some((save_x, y));
            })?;
        }
        Ok(final_pos)
    }

    pub(crate) fn build_ball_menu_state_pub(state: &AppRuntimeState) -> BallMenuState {
        build_ball_menu_state(state)
    }

    fn build_ball_menu_state(state: &AppRuntimeState) -> BallMenuState {
        let ts = state.tunnel_manager.state();
        build_ball_menu_state_from_tunnel(state, &ts)
    }

    #[tauri::command]
    pub fn get_ball_menu_state(state: State<'_, Arc<AppRuntimeState>>) -> BallMenuState {
        build_ball_menu_state(state.inner())
    }

    #[tauri::command]
    pub fn show_ball_context_menu(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<(), AppError> {
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_expanded(&ball_win, false);
        }
        let payload = build_ball_menu_state(state.inner());
        let p_emit = payload.clone();
        show_or_create_window_bg(
            app,
            "ball-menu",
            true,
            Some(Box::new(move |app_ready| {
                let _ = app_ready.emit(EVENT_BALL_MENU_OPEN, p_emit.clone());
                let app_d = app_ready.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    let _ = app_d.emit(EVENT_BALL_MENU_OPEN, p_emit);
                });
            })),
        );
        Ok(())
    }

    #[inline(never)]
    fn emit_ball_progress(app: &AppHandle, label: &str, kind: &str, ttl_ms: u64) {
        let _ = app.emit(
            EVENT_BALL_PROGRESS,
            BallProgressPayload {
                label: label.to_string(),
                kind: kind.to_string(),
                ttl_ms,
            },
        );
    }

    #[inline(never)]
    fn open_main_settings_tab(app: &AppHandle, tab: &'static str, double_retry: bool) {
        show_or_create_window_bg(
            app.clone(),
            "main",
            false,
            Some(Box::new(move |app_ready| {
                let _ = app_ready.emit(EVENT_OPEN_SETTINGS, tab);
                let app_d = app_ready.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(240)).await;
                    let _ = app_d.emit(EVENT_OPEN_SETTINGS, tab);
                    if double_retry {
                        tokio::time::sleep(Duration::from_millis(420)).await;
                        let _ = app_d.emit(EVENT_OPEN_SETTINGS, tab);
                    }
                });
            })),
        );
    }

    #[tauri::command]
    pub fn run_ball_menu_action(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        action: String,
    ) -> Result<(), AppError> {
        let act = action.trim();
        let keep_open = act.starts_with("skin_live:")
            || act.starts_with("size:")
            || act.starts_with("menu_mode:");
        if !keep_open {
            if let Some(menu_win) = app.get_webview_window("ball-menu") {
                crate::platform::hide_popup_window(&menu_win);
            }
        }
        if let Some(mode) = act.strip_prefix("menu_mode:") {
            if let Some(menu_win) = app.get_webview_window("ball-menu") {
                BALL_MENU_SHOWN_AT_MS.store(
                    crate::monitor::limits::now_unix_ms(),
                    Ordering::SeqCst,
                );
                let ball_win = app.get_webview_window("ball");
                let (w, h) = match mode.trim() {
                    "skins" => (268.0, 322.0),
                    "qr" => (260.0, 328.0),
                    "drop" => (256.0, 226.0),
                    _ => (256.0, ball_menu_home_height(state.inner())),
                };
                crate::platform::position_popup_near_ball(&menu_win, ball_win.as_ref(), w, h);
            }
            return Ok(());
        }
        if let Some(sz) = act.strip_prefix("size:") {
            let norm = crate::config::normalize_ball_size(sz);
            let prefs = state.update_config(|cfg| {
                cfg.ball_size = norm.clone();
                BallPrefsPayload {
                    daily_budget_amount: cfg.daily_budget_amount,
                    daily_budget_currency: cfg.daily_budget_currency.clone(),
                    task_watchdog_enabled: cfg.task_watchdog_enabled,
                    task_watchdog_sound: cfg.task_watchdog_sound,
                    ball_opacity: cfg.ball_opacity,
                    ball_size: cfg.ball_size.clone(),
                }
            })?;
            if let Some(ball_win) = app.get_webview_window("ball") {
                crate::platform::set_ball_size_tier(&ball_win, &norm);
            }
            let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
            return Ok(());
        }
        if let Some(skin) = act.strip_prefix("skin_live:") {
            let clean_skin = match skin.trim() {
                "prism" | "bridge" | "plasma" | "galaxy" | "glass" | "caustic" | "light" => {
                    skin.trim().to_string()
                }
                _ => "prism".to_string(),
            };
            state.update_config(|cfg| {
                cfg.skin = clean_skin;
            })?;
            let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
            emit_ball_state(&app, state.inner(), "");
            return Ok(());
        }
        match act {
            "open_custom_skin_picker" => open_main_settings_tab(&app, "pick-orb-image", true),
            "open_dashboard" => {
                let _ = open_dashboard_window(app, None, None);
            }
            "open_fingerprint_tab" => {
                let _ = open_dashboard_window(app, Some("fingerprint".to_string()), None);
            }
            "toggle_panel" => toggle_main_panel(&app),
            "toggle_tunnel" => {
                trigger_tunnel_toggle_async(app.clone(), Arc::clone(state.inner()));
            }
            "copy_bridge" => {
                let ts = state.tunnel_manager.state();
                match ts {
                    TunnelState::Online { public_url, .. }
                        if !public_url.trim().is_empty() =>
                    {
                        let ep = format!(
                            "{}/mcp/{}",
                            public_url.trim().trim_end_matches('/'),
                            state.auth.mcp_token()
                        );
                        let ok = copy_text_to_clipboard_hidden(&ep);
                        emit_ball_progress(
                            &app,
                            if ok { "已复制连接地址" } else { "复制连接地址失败" },
                            if ok { "done" } else { "warn" },
                            2400,
                        );
                    }
                    TunnelState::Starting
                    | TunnelState::Probing { .. }
                    | TunnelState::DegradedReconnecting { .. } => {
                        emit_ball_progress(&app, "云电脑正在连接中，请稍候再复制", "warn", 2400);
                    }
                    _ => {
                        emit_ball_progress(&app, "尚未开始连接", "warn", 2400);
                    }
                }
            }
            "toggle_watchdog" => {
                let prefs = state.update_config(|cfg| {
                    cfg.task_watchdog_enabled = !cfg.task_watchdog_enabled;
                    BallPrefsPayload {
                        daily_budget_amount: cfg.daily_budget_amount,
                        daily_budget_currency: cfg.daily_budget_currency.clone(),
                        task_watchdog_enabled: cfg.task_watchdog_enabled,
                        task_watchdog_sound: cfg.task_watchdog_sound,
                        ball_opacity: cfg.ball_opacity,
                        ball_size: cfg.ball_size.clone(),
                    }
                })?;
                let enabled = prefs.task_watchdog_enabled;
                state.task_watchdog.set_enabled(enabled);
                let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
                emit_ball_progress(
                    &app,
                    if enabled { "已开启完成提醒" } else { "已关闭完成提醒" },
                    "done",
                    2200,
                );
            }
            "refresh_stats" => {
                let app_r = app.clone();
                let st_r = Arc::clone(state.inner());
                emit_ball_progress(&app_r, "正在刷新用量…", "read", 1800);
                tauri::async_runtime::spawn(async move {
                    let cfg = st_r
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let lb_stats = st_r.token_stats.snapshot();
                    let snap = st_r.monitor.refresh_usage(true, &cfg, &lb_stats).await;
                    let _ = app_r.emit(EVENT_MONITOR_UPDATED, &snap);
                    emit_ball_progress(&app_r, "已刷新最新用量", "done", 2000);
                });
            }
            "cycle_theme" => {
                const PRESETS: [(&str, &str, &str); 4] = [
                    ("warm-carbon", "dark", "暖碳曜石"),
                    ("obsidian-prism", "dark", "棱镜深空"),
                    ("daylight-crystal", "light", "日光晶透"),
                    ("smoked-glass", "dark", "烟雾玻璃"),
                ];
                let (next_theme, next_appearance, label_zh) = state.update_config(|cfg| {
                    let cur_idx = PRESETS
                        .iter()
                        .position(|(id, _, _)| id.eq_ignore_ascii_case(&cfg.appearance.theme_preset))
                        .unwrap_or(0);
                    let (next_id, next_mode, zh) = PRESETS[(cur_idx + 1) % PRESETS.len()];
                    cfg.appearance.theme_preset = next_id.to_string();
                    cfg.theme = next_mode.to_string();
                    (cfg.normalized_theme(), cfg.appearance.clone(), zh)
                })?;
                for label in ["main", "dashboard", "approve"] {
                    if let Some(win) = app.get_webview_window(label) {
                        apply_surface_appearance(&win, state.inner());
                    }
                }
                let _ = app.emit(
                    EVENT_APPEARANCE_UPDATED,
                    AppearanceUpdatedPayload {
                        theme: next_theme,
                        appearance: next_appearance,
                    },
                );
                emit_ball_state(&app, state.inner(), "");
                emit_ball_progress(&app, &format!("皮肤：{}", label_zh), "done", 2000);
            }
            "open_settings" => open_main_settings_tab(&app, "general", false),
            "open_menu_editor" => open_main_settings_tab(&app, "ball-menu-editor", true),
            "open_workspace" => {
                let ws_dir = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .active_workspace
                    .clone();
                if let Some(dir) = ws_dir.filter(|p| p.exists()) {
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        let _ = std::process::Command::new("explorer.exe")
                            .arg(&dir)
                            .creation_flags(0x08000000)
                            .spawn();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let _ = std::process::Command::new("/usr/bin/open")
                            .arg(&dir)
                            .spawn();
                    }
                    emit_ball_progress(&app, "已打开文件夹", "done", 1800);
                } else {
                    emit_ball_progress(&app, "请先选择给 AI 的文件夹", "warn", 2200);
                }
            }
            "copy_today_report" => {
                let mon = state.monitor.get_snapshot();
                let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
                let today = mon.periods.get("today");
                let tok = today.map(|p| p.total_tokens).unwrap_or(0);
                let cost_usd = today.map(|p| p.cost_usd).unwrap_or(0.0);
                let is_cny = matches!(cfg.monitor.currency, crate::config::CurrencyCode::CNY);
                let fx = mon.usd_to_cny.max(1.0);
                let money_str = if is_cny {
                    format!("¥{:.2}", cost_usd * fx)
                } else {
                    format!("${:.2}", cost_usd)
                };
                let tok_str = if tok >= 1_000_000_000 {
                    format!("{:.2}B", tok as f64 / 1e9)
                } else if tok >= 1_000_000 {
                    format!("{:.1}M", tok as f64 / 1e6)
                } else if tok >= 1_000 {
                    format!("{:.1}K", tok as f64 / 1e3)
                } else {
                    format!("{}", tok)
                };
                let top_tool = today
                    .and_then(|p| p.clients.first())
                    .map(|c| c.label.as_str())
                    .unwrap_or("无");
                let report = format!(
                    "智枢今日 AI 用量：约 {}（{} 字数单位），常用工具 {}",
                    money_str, tok_str, top_tool
                );
                let ok = copy_text_to_clipboard_hidden(&report);
                emit_ball_progress(
                    &app,
                    if ok { "已复制今日战报" } else { "复制战报失败" },
                    if ok { "done" } else { "warn" },
                    2200,
                );
            }
            "toggle_currency" => {
                let (next_cur, next_cny) = state.update_config(|cfg| {
                    let is_cny = matches!(cfg.monitor.currency, crate::config::CurrencyCode::CNY);
                    let cur = if is_cny {
                        crate::config::CurrencyCode::USD
                    } else {
                        crate::config::CurrencyCode::CNY
                    };
                    cfg.monitor.currency = cur;
                    (cur, !is_cny)
                })?;
                state.monitor.set_currency(next_cur);
                let snap = state.monitor.get_snapshot();
                let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
                emit_ball_progress(
                    &app,
                    if next_cny { "币种：人民币 (¥)" } else { "币种：美元 ($)" },
                    "done",
                    1800,
                );
            }
            "open_hub_wizard" | "open_hub_services" | "open_hub_qr" => {
                let target_tab = match act {
                    "open_hub_services" => "hub-services",
                    "open_hub_qr" => "hub-qr",
                    _ => "hub-wizard",
                };
                show_or_create_window_bg(
                    app.clone(),
                    "main",
                    false,
                    Some(Box::new(move |app_ready| {
                        let _ = app_ready.emit(EVENT_OPEN_SETTINGS, target_tab);
                        let app_d = app_ready.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(260)).await;
                            let _ = app_d.emit(EVENT_OPEN_SETTINGS, target_tab);
                            tokio::time::sleep(Duration::from_millis(480)).await;
                            let _ = app_d.emit(EVENT_OPEN_SETTINGS, target_tab);
                        });
                    })),
                );
            }
            "toggle_kill_switch" => {
                if state.approval_gate.is_kill_switched() {
                    release_kill_switch_and_sync(state.inner());
                    emit_ball_state(&app, state.inner(), "");
                    let _ = app.emit(
                        EVENT_BALL_PROGRESS,
                        BallProgressPayload {
                            label: "已恢复云端连接".to_string(),
                            kind: "done".to_string(),
                            ttl_ms: 2200,
                        },
                    );
                } else {
                    trigger_kill_switch_ui(&app, state.inner());
                }
            }
            "hide_ball" => handle_menu_action(&app, "toggle_ball"),
            "quit" => handle_menu_action(&app, "quit"),
            other => {
                if let Some(light_id) = other.strip_prefix("hub_light:") {
                    let lid = light_id.trim();
                    if lid == "tailscale" {
                        return run_ball_menu_action(app, state, "open_hub_wizard".to_string());
                    }
                    if lid == "muse-mcp" {
                        let ts = state.tunnel_manager.state();
                        if ts.phase_name() == "Off" || ts.phase_name() == "Error" {
                            trigger_tunnel_toggle_async(app.clone(), Arc::clone(state.inner()));
                            return Ok(());
                        }
                        return run_ball_menu_action(app, state, "open_hub_wizard".to_string());
                    }
                    let found_prof = state
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .hub_services
                        .iter()
                        .find(|p| p.id == lid)
                        .cloned();
                    if let Some(prof) = found_prof {
                        if prof.kind == "local_http" && !crate::hub::is_local_port_open(prof.port) {
                            let app_s = app.clone();
                            let p_clone = prof.clone();
                            tauri::async_runtime::spawn_blocking(move || {
                                match crate::hub::start_local_service(&p_clone) {
                                    Ok(res) => {
                                        let _ = app_s.emit(
                                            EVENT_BALL_PROGRESS,
                                            BallProgressPayload {
                                                label: res.message,
                                                kind: "done".to_string(),
                                                ttl_ms: 2400,
                                            },
                                        );
                                    }
                                    Err(_) => {
                                        show_or_create_window_bg(
                                            app_s.clone(),
                                            "main",
                                            false,
                                            Some(Box::new(|app_ready| {
                                                let _ = app_ready.emit(EVENT_OPEN_SETTINGS, "hub-services");
                                            })),
                                        );
                                    }
                                }
                            });
                            return Ok(());
                        }
                    }
                    return run_ball_menu_action(app, state, "open_hub_services".to_string());
                }
                if let Some(path_str) = other.strip_prefix("drop_send_muse:") {
                    let p = path_str.trim();
                    let prompt = format!("请查看并处理我刚拖给智枢的文件：{}", p);
                    let ok = copy_text_to_clipboard_hidden(&prompt);
                    let label = prepare_drop_send_muse(state.inner(), p, ok);
                    let _ = app.emit(
                        EVENT_BALL_PROGRESS,
                        BallProgressPayload {
                            label,
                            kind: "done".to_string(),
                            ttl_ms: 2800,
                        },
                    );
                    return Ok(());
                }
                if let Some(path_str) = other.strip_prefix("drop_send_cmdc:") {
                    let p = path_str.trim();
                    let cmd_text = format!("cmdc-pool -p \"请分析并处理文件：{}\"", p);
                    let _ = copy_text_to_clipboard_hidden(&cmd_text);
                    let parent = Path::new(p).parent().map(Path::to_path_buf);
                    let _ = crate::hub::run_cmdc_quick_action("open_terminal", parent.as_deref());
                    let _ = app.emit(
                        EVENT_BALL_PROGRESS,
                        BallProgressPayload {
                            label: "已复制 cmdc 指令并打开终端".to_string(),
                            kind: "done".to_string(),
                            ttl_ms: 2600,
                        },
                    );
                    return Ok(());
                }
                if let Some(path_str) = other.strip_prefix("drop_apply_skin:") {
                    let img_path = PathBuf::from(path_str.trim());
                    if let Ok(bytes) = std::fs::read(&img_path) {
                        if bytes.len() <= 380_000 {
                            let ext = img_path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("png")
                                .to_ascii_lowercase();
                            let mime = match ext.as_str() {
                                "jpg" | "jpeg" => "image/jpeg",
                                "webp" => "image/webp",
                                _ => "image/png",
                            };
                            let data_url = format!(
                                "data:{};base64,{}",
                                mime,
                                base64::engine::general_purpose::STANDARD.encode(&bytes)
                            );
                            let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, data_url);
                            let _ = app.emit(
                                EVENT_BALL_PROGRESS,
                                BallProgressPayload {
                                    label: "已设为悬浮球皮肤".to_string(),
                                    kind: "done".to_string(),
                                    ttl_ms: 2200,
                                },
                            );
                        } else {
                            let _ = app.emit(
                                EVENT_BALL_PROGRESS,
                                BallProgressPayload {
                                    label: "图片超过 380KB，请先压缩再换肤".to_string(),
                                    kind: "warn".to_string(),
                                    ttl_ms: 2600,
                                },
                            );
                        }
                    }
                    return Ok(());
                }
                if let Some(sid) = other.strip_prefix("shortcut:") {
                    let found = state
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .ball_menu_shortcuts
                        .iter()
                        .find(|it| it.id == sid)
                        .cloned();
                    if let Some(item) = found {
                        match item.kind.as_str() {
                            "builtin" => {
                                return run_ball_menu_action(app, state, item.target);
                            }
                            "url" => {
                                match validate_external_http_url(&item.target) {
                                    Ok(valid_url) => {
                                        use tauri_plugin_opener::OpenerExt;
                                        let _ = app.opener().open_url(&valid_url, None::<&str>);
                                        let _ = app.emit(
                                            EVENT_BALL_PROGRESS,
                                            BallProgressPayload {
                                                label: format!("已打开 {}", item.label),
                                                kind: "done".to_string(),
                                                ttl_ms: 1800,
                                            },
                                        );
                                    }
                                    Err(_) => {
                                        emit_ball_warn(
                                            &app,
                                            "无效或不安全的网址，已拦截",
                                            2600,
                                        );
                                    }
                                }
                            }
                            "path" => {
                                let p = item.target.trim();
                                let local_ok = !p.is_empty()
                                    && !p.starts_with(r"\\")
                                    && !p.starts_with("//")
                                    && Path::new(p).exists();
                                if local_ok {
                                    use tauri_plugin_opener::OpenerExt;
                                    let _ = app.opener().open_path(p, None::<&str>);
                                    emit_ball_progress_owned(
                                        &app,
                                        format!("已打开 {}", item.label),
                                        "done",
                                        1800,
                                    );
                                }
                            }
                            "snippet" => {
                                let ok = copy_text_to_clipboard_hidden(&item.target);
                                emit_ball_progress_owned(
                                    &app,
                                    if ok {
                                        format!("已复制 {}", item.label)
                                    } else {
                                        "复制失败".to_string()
                                    },
                                    if ok { "done" } else { "warn" },
                                    2000,
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn add_workspace_folder(
        app: AppHandle, state: Arc<AppRuntimeState>,
    ) -> Result<bool, AppError> {
        use tauri_plugin_dialog::DialogExt;
        let dialog = app.clone();
        let picked = tokio::task::spawn_blocking(move || {
            dialog.dialog().file().set_title("添加授权目录").blocking_pick_folder()
        }).await.map_err(|e| AppError::Platform(e.to_string()))?;
        let Some(path) = picked else { return Ok(false); };
        let path = path.into_path().map_err(|e| AppError::Platform(e.to_string()))?;
        state.change_extra(path, true)?;
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
        Ok(true)
    }

    #[tauri::command]
    pub fn remove_workspace_folder(
        app: AppHandle, state: State<'_, Arc<AppRuntimeState>>, path: PathBuf,
    ) -> Result<(), AppError> {
        state.change_extra(path, false)?;
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
        Ok(())
    }

    pub async fn workspace_checks(state: Arc<AppRuntimeState>) -> Result<Vec<serde_json::Value>, AppError> {
        let guard = state.path_guard();
        tokio::task::spawn_blocking(move || guard.roots().map(|g| serde_json::json!({
            "path": g.canonical_root(), "read_only": g.read_only, "checks": g.project_checks()
        })).collect::<Vec<_>>()).await.map_err(|e| AppError::Platform(e.to_string()))
    }

    pub async fn pick_workspace_folder(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<Option<SwitchWorkspaceOutcome>, AppError> {
        use tauri_plugin_dialog::DialogExt;
        let current_dir = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .active_workspace
            .clone();
        let app_for_dialog = app.clone();
        let picked = tokio::task::spawn_blocking(move || {
            let mut builder = app_for_dialog.dialog().file().set_title("选择智枢工作文件夹");
            if let Some(dir) = current_dir.filter(|p| p.is_dir()) {
                builder = builder.set_directory(dir);
            }
            builder.blocking_pick_folder()
        })
        .await
        .map_err(|e| AppError::Platform(e.to_string()))?;

        let Some(file_path) = picked else {
            return Ok(None);
        };
        let path_buf = file_path
            .into_path()
            .map_err(|e| AppError::Platform(e.to_string()))?;
        let outcome =
            super::switch_workspace_async(Arc::clone(state.inner()), path_buf, false).await?;
        emit_ball_state(&app, state.inner(), "");
        if outcome.switched {
            let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.workspace_id);
        }
        Ok(Some(outcome))
    }

    #[tauri::command]
    pub fn open_path_in_explorer(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        target: String,
    ) -> Result<(), AppError> {
        use tauri_plugin_opener::OpenerExt;
        let path: PathBuf = match target.as_str() {
            "logs" => state
                .paths
                .as_ref()
                .map(|p| p.logs_dir.join("lingohub.log"))
                .filter(|p| p.exists())
                .or_else(|| state.paths.as_ref().map(|p| p.logs_dir.clone()))
                .ok_or_else(|| AppError::Io("日志目录不可用".into()))?,
            _ => state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .active_workspace
                .clone()
                .ok_or_else(|| AppError::Io("尚未选择工作文件夹".into()))?,
        };
        app.opener()
            .open_path(path.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| AppError::Platform(e.to_string()))
    }

    pub async fn apply_legacy_import(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        legacy_path: Option<String>,
    ) -> Result<LegacyImportApplyOutcome, AppError> {
        let path = if let Some(p) = legacy_path.filter(|s| !s.trim().is_empty()) {
            PathBuf::from(p)
        } else {
            dirs::config_dir()
                .ok_or_else(|| AppError::Config("cannot locate roaming config dir".into()))?
                .join("LingoBall")
                .join("config.json")
        };
        let loaded = crate::config::read_legacy_config_for_apply(&path)?;

        let mut workspace_applied = false;
        if let Some(ref ws) = loaded.preview.workspace {
            if ws.is_dir() {
                if let Ok(out) =
                    super::switch_workspace_async(Arc::clone(state.inner()), ws.clone(), false)
                        .await
                {
                    workspace_applied = out.switched;
                }
            }
        }

        let tunnel_applied = state.update_config(|cfg| {
            let mut applied = false;
            if let Some(kind) = loaded.preview.tunnel_kind {
                cfg.tunnel_kind = kind;
                applied = true;
            }
            if let Some(ref dom) = loaded.preview.ngrok_domain {
                cfg.ngrok_domain = Some(dom.clone());
                applied = true;
            }
            if let Some(ref skin) = loaded.preview.skin {
                if matches!(skin.as_str(), "prism" | "bridge" | "plasma" | "galaxy" | "glass" | "caustic" | "light") {
                    cfg.skin = skin.clone();
                }
            }
            applied
        })?;

        let mut secrets_imported = false;
        {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(tok) = loaded.ngrok_authtoken {
                sec.ngrok_authtoken = Some(tok);
                secrets_imported = true;
            }
            if let Some(tok) = loaded.cloudflare_token {
                sec.cloudflare_token = Some(tok);
                secrets_imported = true;
            }
        }
        if secrets_imported {
            state.persist_secrets()?;
        }

        emit_ball_state(&app, state.inner(), "");
        if workspace_applied {
            let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
        }
        Ok(LegacyImportApplyOutcome {
            preview: loaded.preview,
            workspace_applied,
            tunnel_applied,
            secrets_imported,
            snapshot: state.snapshot(),
        })
    }

    #[tauri::command]
    pub fn reset_mcp_token(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<AppStateSnapshot, AppError> {
        let new_token = generate_mcp_token_192bit();
        state.auth.rotate_mcp_token(new_token.clone());
        {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            sec.mcp_token = new_token;
        }
        state.persist_secrets()?;
        state
            .log_vault
            .emit_log("WARN", "auth", "MCP access token rotated by user");
        emit_ball_state(&app, state.inner(), "");
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn get_recent_logs(state: State<'_, Arc<AppRuntimeState>>) -> Vec<String> {
        let mut logs = state.log_vault.recent_logs();
        if logs.len() > 80 {
            logs = logs.split_off(logs.len() - 80);
        }
        logs
    }

    #[tauri::command]
    pub fn get_autostart(app: AppHandle) -> bool {
        use tauri_plugin_autostart::ManagerExt;
        app.autolaunch().is_enabled().unwrap_or(false)
    }

    #[tauri::command]
    pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, AppError> {
        use tauri_plugin_autostart::ManagerExt;
        let mgr = app.autolaunch();
        if enabled {
            mgr.enable().map_err(|e| AppError::Platform(e.to_string()))?;
        } else {
            mgr.disable().map_err(|e| AppError::Platform(e.to_string()))?;
        }
        Ok(mgr.is_enabled().unwrap_or(enabled))
    }

    #[tauri::command]
    pub fn get_token_stats(state: State<'_, Arc<AppRuntimeState>>) -> TokenStatsSnapshot {
        state.token_stats.snapshot()
    }

    #[tauri::command]
    pub fn get_workspace_rules(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<WorkspaceRulesPayload, AppError> {
        state.get_workspace_rules()
    }

    #[tauri::command(rename_all = "snake_case")]
    pub fn save_workspace_rules(
        state: State<'_, Arc<AppRuntimeState>>,
        ignore_text: String,
        rules_text: String,
    ) -> Result<WorkspaceRulesPayload, AppError> {
        state.save_workspace_rules(&ignore_text, &rules_text)
    }

    #[tauri::command]
    pub fn quit_app(app: AppHandle) {
        request_graceful_exit(&app);
    }

    // === LingoBall × Token-Monitor 二合一新增命令 ===

    #[tauri::command]
    pub fn get_monitor_snapshot(state: State<'_, Arc<AppRuntimeState>>) -> MonitorSnapshot {
        state.monitor.get_snapshot()
    }

    pub async fn refresh_monitor_usage(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        force: Option<bool>,
    ) -> Result<MonitorSnapshot, AppError> {
        let cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let lb_stats = state.token_stats.snapshot();
        let snap = state
            .monitor
            .refresh_usage(force.unwrap_or(false), &cfg, &lb_stats)
            .await;
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(snap)
    }

    pub async fn clear_tokscale_cache(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<MonitorSnapshot, AppError> {
        let _ = tokio::task::spawn_blocking(crate::monitor::tokscale::clear_tokscale_cache_dirs)
            .await;
        state.monitor.reset_scan_cache_state();
        let cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let lb_stats = state.token_stats.snapshot();
        let snap = state.monitor.refresh_usage(true, &cfg, &lb_stats).await;
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(snap)
    }

    pub async fn set_monitor_fast_scan_mode(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        enabled: bool,
    ) -> Result<MonitorSnapshot, AppError> {
        let st_persist = Arc::clone(state.inner());
        let cfg = spawn_blocking_ipc(move || {
            st_persist.update_config(|g| {
                g.monitor.fast_scan_recent_only = enabled;
                g.clone()
            })
        })
        .await?;
        state.monitor.reset_scan_cache_state();
        let lb_stats = state.token_stats.snapshot();
        let snap = state.monitor.refresh_usage(true, &cfg, &lb_stats).await;
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(snap)
    }

    pub async fn mute_limit_provider(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        provider_id: String,
        muted: bool,
    ) -> Result<MonitorSnapshot, AppError> {
        let pid = provider_id.trim().to_ascii_lowercase();
        if pid.is_empty() {
            return Err(AppError::Config("providerId 不能为空".into()));
        }
        let st_persist = Arc::clone(state.inner());
        let cfg = spawn_blocking_ipc(move || {
            st_persist.update_config(|g| {
                if muted {
                    if !g.monitor.muted_limit_providers.contains(&pid) {
                        g.monitor.muted_limit_providers.push(pid);
                    }
                } else {
                    g.monitor.muted_limit_providers.retain(|p| p != &pid);
                }
                g.clone()
            })
        })
        .await?;
        let lb_stats = state.token_stats.snapshot();
        let snap = state
            .monitor
            .rebuild_from_cached_sources(&cfg, &lb_stats);
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(snap)
    }

    pub async fn refresh_limits(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        provider_id: Option<String>,
    ) -> Result<Vec<LimitProviderStatus>, AppError> {
        let stored = state
            .limit_credentials
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let (enabled_providers, proxy_mode, allow_cred_scan) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (
                cfg.monitor.enabled_limit_providers.clone(),
                cfg.proxy_mode.clone(),
                cfg.monitor.allow_third_party_cred_scan,
            )
        };
        let prev = state.monitor.get_snapshot().limits;
        let updated = crate::monitor::limits::refresh_all_limits_with_options(
            &stored,
            &prev,
            provider_id.as_deref(),
            &enabled_providers,
            &proxy_mode,
            allow_cred_scan,
        )
        .await;
        state
            .monitor
            .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
        let snap = state.monitor.update_limits(updated.clone());
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(updated)
    }

    pub async fn set_limit_credential(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        provider_id: String,
        secret: String,
        base_url: Option<String>,
    ) -> Result<Vec<LimitProviderStatus>, AppError> {
        let pid = provider_id.trim().to_ascii_lowercase();
        if pid.is_empty() {
            return Err(AppError::Config("providerId 不能为空".into()));
        }
        let cleaned_secret = secret.trim().to_string();
        let cleaned_url = base_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());

        let stored_snapshot = {
            let mut creds = state
                .limit_credentials
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if cleaned_secret.is_empty() {
                creds.remove(&pid);
            } else {
                creds.insert(
                    pid.clone(),
                    StoredLimitCredential {
                        secret: cleaned_secret,
                        base_url: cleaned_url,
                        source: "manual".to_string(),
                    },
                );
            }
            creds.clone()
        };
        state.persist_limit_credentials()?;

        let (proxy_mode, allow_cred_scan) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (cfg.proxy_mode.clone(), cfg.monitor.allow_third_party_cred_scan)
        };
        let prev = state.monitor.get_snapshot().limits;
        let updated = crate::monitor::limits::refresh_all_limits_with_options(
            &stored_snapshot,
            &prev,
            Some(pid.as_str()),
            &[],
            &proxy_mode,
            allow_cred_scan,
        )
        .await;
        state
            .monitor
            .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
        let snap = state.monitor.update_limits(updated.clone());
        let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        Ok(updated)
    }

    #[tauri::command]
    pub fn set_window_behavior(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        behavior: WindowBehavior,
    ) -> Result<AppStateSnapshot, AppError> {
        state.update_config(|cfg| {
            cfg.window_behavior = behavior;
        })?;
        if let Some(main_win) = app.get_webview_window("main") {
            crate::platform::apply_window_behavior(&main_win, behavior)?;
        }
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn update_appearance(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        appearance: AppearancePatch,
    ) -> Result<AppStateSnapshot, AppError> {
        let (theme, updated_appearance) = state.update_config(|cfg| {
            cfg.apply_appearance_patch(appearance);
            (cfg.normalized_theme(), cfg.appearance.clone())
        })?;
        let ui_zoom = updated_appearance.ui_zoom;

        for label in ["main", "dashboard", "approve"] {
            if let Some(win) = app.get_webview_window(label) {
                apply_surface_appearance(&win, state.inner());
                crate::platform::apply_ui_zoom(&win, ui_zoom.clamp(75, 150) as u8);
            }
        }
        let _ = app.emit(
            EVENT_APPEARANCE_UPDATED,
            AppearanceUpdatedPayload {
                theme,
                appearance: updated_appearance,
            },
        );
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn update_monitor_config(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        patch: MonitorConfigPatch,
    ) -> Result<AppStateSnapshot, AppError> {
        let cfg_snapshot = state.update_config(|cfg| {
            cfg.monitor.apply_patch(patch);
            cfg.clone()
        })?;
        let app_snap = state.snapshot();
        let st = Arc::clone(state.inner());
        let lb_stats = state.token_stats.snapshot();
        let app_bg = app.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let snap = st
                .monitor
                .rebuild_from_cached_sources(&cfg_snapshot, &lb_stats);
            let _ = app_bg.emit(EVENT_MONITOR_UPDATED, &snap);
        });
        Ok(app_snap)
    }

    #[tauri::command]
    pub fn set_toggle_shortcut(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        shortcut: String,
    ) -> Result<AppStateSnapshot, AppError> {
        use std::str::FromStr;
        use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

        let trimmed = shortcut.trim().to_string();
        let (prev_shortcut, kill_shortcut) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (
                cfg.toggle_panel_shortcut.clone(),
                cfg.kill_switch_shortcut.clone(),
            )
        };

        if !trimmed.is_empty() {
            let parsed = Shortcut::from_str(&trimmed).map_err(|_| {
                AppError::Config(format!(
                    "快捷键「{}」格式无效，请使用类似 Alt+Space 或 Ctrl+Shift+L 的组合",
                    trimmed
                ))
            })?;
            if let Ok(kill_parsed) = Shortcut::from_str(&kill_shortcut) {
                if parsed == kill_parsed {
                    return Err(AppError::Config(
                        "呼出面板快捷键不能与立刻断开快捷键相同".into(),
                    ));
                }
            }
        }

        let gs = app.global_shortcut();
        if !prev_shortcut.trim().is_empty() && prev_shortcut != kill_shortcut {
            let _ = gs.unregister(prev_shortcut.as_str());
        }

        if !trimmed.is_empty() {
            if let Err(e) = gs.register(trimmed.as_str()) {
                // Roll back previous shortcut on conflict
                if !prev_shortcut.trim().is_empty() && prev_shortcut != kill_shortcut {
                    let _ = gs.register(prev_shortcut.as_str());
                }
                return Err(AppError::Platform(format!(
                    "快捷键「{}」可能已被其他程序占用，注册失败：{}",
                    trimmed, e
                )));
            }
        }

        state.update_config(|cfg| {
            cfg.toggle_panel_shortcut = trimmed;
        })?;
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn set_edge_dock(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        enabled: bool,
        side: Option<String>,
    ) -> Result<AppStateSnapshot, AppError> {
        let final_side = state.update_config(|cfg| {
            cfg.edge_dock_enabled = enabled;
            if let Some(s) = side {
                if s.eq_ignore_ascii_case("left") {
                    cfg.edge_dock_side = "left".to_string();
                } else if s.eq_ignore_ascii_case("right") {
                    cfg.edge_dock_side = "right".to_string();
                }
            }
            cfg.edge_dock_side.clone()
        })?;

        if enabled {
            show_or_create_window_bg(app.clone(), "edge-dock", false, None);
            if let Some(win) = app.get_webview_window("edge-dock") {
                crate::platform::position_edge_dock_window(&win, &final_side);
                let _ = win.show();
            }
        } else if let Some(win) = app.get_webview_window("edge-dock") {
            let _ = win.hide();
        }
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn set_auto_reconnect_tunnel(
        state: State<'_, Arc<AppRuntimeState>>,
        enabled: bool,
    ) -> Result<AppStateSnapshot, AppError> {
        state.update_config(|cfg| {
            cfg.auto_reconnect_tunnel = enabled;
        })?;
        state.tunnel_manager.set_auto_reconnect(enabled);
        Ok(state.snapshot())
    }

    #[tauri::command]
    pub fn open_dashboard_window(
        app: AppHandle,
        initial_tab: Option<String>,
        model_hint: Option<String>,
    ) -> Result<(), AppError> {
        let tab = initial_tab
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| {
                matches!(
                    t.as_str(),
                    "overview" | "trends" | "clients" | "projects" | "fingerprint" | "sessions"
                )
            });
        let clean_model = model_hint
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        let after_ready: Option<Box<dyn FnOnce(&AppHandle) + Send>> = tab.map(|t| {
            let b: Box<dyn FnOnce(&AppHandle) + Send> = Box::new(move |app_ready| {
                let payload = DashboardTabPayload {
                    tab: t.clone(),
                    model_hint: clean_model.clone(),
                };
                let _ = app_ready.emit(EVENT_DASHBOARD_TAB, payload.clone());
                let app_d = app_ready.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(240)).await;
                    let _ = app_d.emit(EVENT_DASHBOARD_TAB, payload.clone());
                    tokio::time::sleep(Duration::from_millis(480)).await;
                    let _ = app_d.emit(EVENT_DASHBOARD_TAB, payload);
                });
            });
            b
        });
        show_or_create_window_bg(app, "dashboard", false, after_ready);
        Ok(())
    }

    pub async fn discover_fingerprint_endpoints(
    ) -> Result<Vec<crate::fingerprint::DiscoveredEndpoint>, String> {
        tokio::task::spawn_blocking(crate::fingerprint::discover_local_endpoints)
            .await
            .map_err(|e| format!("端点扫描任务异常: {}", e))
    }

    fn inject_saved_relay_if_needed(
        state: &AppRuntimeState,
        endpoint_id: &Option<String>,
        protocol: &mut String,
        base_url: &mut String,
        api_key: &mut Option<String>,
    ) {
        let Some(saved_id) = endpoint_id.as_deref().and_then(|s| s.strip_prefix("saved:")) else {
            return;
        };
        let Some(store) = state.secrets_store.as_ref() else {
            return;
        };
        if let Ok(relays) = store.load_saved_relays() {
            if let Some(found) = relays.into_iter().find(|r| r.id == saved_id) {
                if base_url.trim().is_empty() {
                    *base_url = found.base_url.clone();
                }
                if protocol.trim().is_empty() || protocol.eq_ignore_ascii_case("auto") {
                    *protocol = found.protocol;
                }
                if api_key.as_deref().map(str::trim).unwrap_or("").is_empty()
                    && !found.api_key.is_empty()
                    && crate::fingerprint::should_inject_saved_relay_key(base_url, &found.base_url)
                {
                    *api_key = Some(found.api_key);
                }
            }
        }
    }

    pub async fn list_fingerprint_models(
        state: Arc<AppRuntimeState>,
        mut request: crate::fingerprint::EndpointModelsRequest,
    ) -> Result<crate::fingerprint::EndpointModelsResponse, AppError> {
        inject_saved_relay_if_needed(
            state.inner(),
            &request.endpoint_id,
            &mut request.protocol,
            &mut request.base_url,
            &mut request.api_key,
        );
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        crate::fingerprint::list_endpoint_models_with_proxy(request, &proxy_mode).await
    }

    pub async fn list_fingerprint_baselines(
        state: Arc<AppRuntimeState>,
    ) -> Result<Vec<crate::fingerprint::FingerprintBaseline>, AppError> {
        spawn_blocking_ipc(move || {
            Ok(match state.paths.as_ref() {
                Some(paths) => crate::fingerprint::load_baselines(&paths.root),
                None => Vec::new(),
            })
        })
        .await
    }

    pub async fn run_model_fingerprint(
        state: Arc<AppRuntimeState>,
        mut request: crate::fingerprint::FingerprintProbeRequest,
    ) -> Result<crate::fingerprint::FingerprintReport, AppError> {
        inject_saved_relay_if_needed(
            state.inner(),
            &request.endpoint_id,
            &mut request.protocol,
            &mut request.base_url,
            &mut request.api_key,
        );
        if request.proxy_mode.is_none() {
            request.proxy_mode = Some(
                state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .proxy_mode
                    .clone(),
            );
        }
        let data_dir = state
            .paths
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_else(std::env::temp_dir);
        crate::fingerprint::run_fingerprint_probe(&data_dir, request).await
    }

    pub async fn run_model_speed_test(
        state: Arc<AppRuntimeState>,
        mut req: crate::fingerprint::SpeedTestRequest,
    ) -> Result<crate::fingerprint::SpeedTestReport, String> {
        inject_saved_relay_if_needed(
            state.inner(),
            &req.endpoint_id,
            &mut req.protocol,
            &mut req.base_url,
            &mut req.api_key,
        );
        if req.proxy_mode.is_none() {
            req.proxy_mode = Some(
                state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .proxy_mode
                    .clone(),
            );
        }
        crate::fingerprint::run_speed_test(req)
            .await
            .map_err(|e| e.to_string())
    }

    #[tauri::command]
    pub fn list_saved_relays(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Vec<crate::config::SavedRelayInfo> {
        state
            .secrets_store
            .as_ref()
            .and_then(|s| s.load_saved_relays().ok())
            .unwrap_or_default()
            .iter()
            .map(crate::config::SavedRelayRecord::to_info)
            .collect()
    }

    #[tauri::command]
    pub fn save_relay_station(
        state: State<'_, Arc<AppRuntimeState>>,
        id: Option<String>,
        name: String,
        protocol: Option<String>,
        base_url: String,
        api_key: Option<String>,
        default_model: Option<String>,
    ) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
        let store = state
            .secrets_store
            .as_ref()
            .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
        let clean_url = crate::fingerprint::clean_relay_base_url(&base_url);
        if clean_url.is_empty() {
            return Err(AppError::Config("请先填写中转站网址".into()));
        }
        let clean_name: String = {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                clean_url
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .split('/')
                    .next()
                    .unwrap_or("中转站")
                    .chars()
                    .take(24)
                    .collect()
            } else {
                trimmed.chars().take(24).collect()
            }
        };
        let clean_proto = match protocol
            .as_deref()
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "openai" => "openai",
            "anthropic" | "claude" => "anthropic",
            "gemini" | "google" => "gemini",
            _ => "auto",
        }
        .to_string();
        let clean_model: String = default_model.unwrap_or_default().trim().chars().take(80).collect();
        let incoming_key = api_key.unwrap_or_default().trim().to_string();

        let mut list = store.load_saved_relays().unwrap_or_default();
        let target_id = id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let existing_idx = target_id
            .and_then(|tid| list.iter().position(|r| r.id == tid))
            .or_else(|| list.iter().position(|r| r.base_url.eq_ignore_ascii_case(&clean_url)));
        if let Some(existing) = existing_idx.and_then(|i| list.get_mut(i)) {
            existing.name = clean_name;
            existing.protocol = clean_proto;
            existing.base_url = clean_url;
            if !incoming_key.is_empty() {
                existing.api_key = incoming_key;
            }
            if !clean_model.is_empty() {
                existing.default_model = clean_model;
            }
        } else {
            if incoming_key.is_empty() {
                return Err(AppError::Config("请填写 API 密钥后再收藏".into()));
            }
            let new_id = format!("relay_{}", uuid::Uuid::new_v4().simple());
            list.insert(
                0,
                crate::config::SavedRelayRecord {
                    id: new_id,
                    name: clean_name,
                    protocol: clean_proto,
                    base_url: clean_url,
                    api_key: incoming_key,
                    default_model: clean_model,
                    last_verdict: None,
                    last_score: None,
                    last_model: None,
                    last_checked_ms: None,
                },
            );
            list.truncate(20);
        }
        store.save_saved_relays(&list)?;
        Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
    }

    #[tauri::command]
    pub fn delete_saved_relay(
        state: State<'_, Arc<AppRuntimeState>>,
        id: String,
    ) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
        let store = state
            .secrets_store
            .as_ref()
            .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
        let mut list = store.load_saved_relays().unwrap_or_default();
        list.retain(|r| r.id != id.trim());
        store.save_saved_relays(&list)?;
        Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
    }

    #[tauri::command]
    pub fn record_saved_relay_result(
        state: State<'_, Arc<AppRuntimeState>>,
        id: String,
        verdict: String,
        score: u32,
        model: String,
    ) -> Result<Vec<crate::config::SavedRelayInfo>, AppError> {
        let store = state
            .secrets_store
            .as_ref()
            .ok_or_else(|| AppError::Config("加密保险库未就绪".into()))?;
        let mut list = store.load_saved_relays().unwrap_or_default();
        if let Some(found) = list.iter_mut().find(|r| r.id == id.trim()) {
            found.last_verdict = Some(verdict.trim().chars().take(24).collect());
            found.last_score = Some(score.min(100));
            if !model.trim().is_empty() {
                found.last_model = Some(model.trim().chars().take(80).collect());
                if found.default_model.is_empty() {
                    found.default_model = model.trim().chars().take(80).collect();
                }
            }
            found.last_checked_ms = Some(crate::monitor::limits::now_unix_ms());
            store.save_saved_relays(&list)?;
        }
        Ok(list.iter().map(crate::config::SavedRelayRecord::to_info).collect())
    }

    pub async fn save_fingerprint_baseline(
        state: Arc<AppRuntimeState>,
        name: String,
        report: crate::fingerprint::FingerprintReport,
    ) -> Result<crate::fingerprint::FingerprintBaseline, AppError> {
        spawn_blocking_ipc(move || {
            let data_dir = state
                .paths
                .as_ref()
                .map(|p| p.root.clone())
                .ok_or_else(|| AppError::Config("便携数据目录未就绪".into()))?;
            crate::fingerprint::save_baseline(&data_dir, name, &report)
        })
        .await
    }

    pub async fn delete_fingerprint_baseline(
        state: Arc<AppRuntimeState>,
        baseline_id: String,
    ) -> Result<Vec<crate::fingerprint::FingerprintBaseline>, AppError> {
        spawn_blocking_ipc(move || {
            let data_dir = state
                .paths
                .as_ref()
                .map(|p| p.root.clone())
                .ok_or_else(|| AppError::Config("便携数据目录未就绪".into()))?;
            crate::fingerprint::delete_baseline(&data_dir, &baseline_id)
        })
        .await
    }

    pub async fn check_fingerprint_endpoints_health(
        state: Arc<AppRuntimeState>,
        force: Option<bool>,
    ) -> Result<Vec<crate::fingerprint::EndpointHealthResult>, String> {
        let data_dir = state.paths.as_ref().map(|p| p.root.clone());
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        Ok(
            crate::fingerprint::check_endpoints_health_with_proxy(
                data_dir.as_deref(),
                force.unwrap_or(false),
                &proxy_mode,
            )
            .await,
        )
    }

    #[tauri::command]
    pub fn close_dashboard_window(app: AppHandle) -> Result<(), AppError> {
        if let Some(win) = app.get_webview_window("dashboard") {
            hide_and_schedule_dashboard_reclaim(&app, &win);
        }
        Ok(())
    }

    pub async fn get_activity_sessions(
        state: Arc<AppRuntimeState>,
        limit: Option<usize>,
    ) -> Result<Vec<ActivitySessionGroup>, String> {
        let st = Arc::clone(state.inner());
        let cap = limit.unwrap_or(50).clamp(1, 200);
        tokio::task::spawn_blocking(move || {
            let ws_id = st.active_workspace_id();
            st.log_vault.list_activity_sessions(&ws_id, cap)
        })
        .await
        .map_err(|e| format!("读取会话记录异常: {}", e))
    }

    pub async fn rollback_session(
        state: Arc<AppRuntimeState>,
        checkpoint_ids: Vec<String>,
    ) -> Result<RollbackSessionResult, AppError> {
        spawn_blocking_ipc(move || {
            let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let ws = state.active_workspace();
            let guard = Arc::clone(&ws.path_guard);
            let store = state.checkpoints.scoped(Arc::clone(&guard));
            let (mut restored, mut errors) = (0, Vec::new());
            let mut pending = checkpoint_ids;
            if !ws.read_only {
                for g in guard.roots().filter(|g| !g.read_only) {
                    let ws_id = compute_workspace_id(g.canonical_root());
                    let (found, rest): (Vec<_>, Vec<_>) =
                        pending.into_iter().partition(|id| store.contains_id(&ws_id, id));
                    pending = rest;
                    let (n, errs) = store.undo_batch(&ws_id, &found);
                    restored += n;
                    errors.extend(errs);
                }
            }
            if !pending.is_empty() {
                errors.push("部分快照不在可写工作区".to_string());
            }
            Ok(RollbackSessionResult { restored, errors })
        })
        .await
    }

    pub async fn export_usage_report(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        format: String,
        period: UsagePeriodKey,
    ) -> Result<ExportUsageReportResult, AppError> {
        use tauri_plugin_dialog::DialogExt;

        let fmt = format.trim().to_ascii_lowercase();
        let snap = state.monitor.get_snapshot();
        let (ext, filter_name, content) = match fmt.as_str() {
            "csv" => (
                "csv",
                "CSV 表格",
                crate::monitor::export::format_usage_csv(&snap, period),
            ),
            "json" => (
                "json",
                "JSON 数据",
                crate::monitor::export::format_usage_json(&snap, period),
            ),
            "html" => (
                "html",
                "HTML 账单报告",
                crate::monitor::export::format_usage_html(&snap, period),
            ),
            other => {
                return Err(AppError::Config(format!(
                    "不支持的导出格式「{}」，仅支持 csv / json / html",
                    other
                )))
            }
        };

        let stamp = crate::token_stats::current_local_stamp();
        let default_name = format!("lingohub-usage-{}-{}.{}", period.as_str(), stamp.date, ext);
        let app_for_dialog = app.clone();
        let ext_owned = ext.to_string();
        let filter_owned = filter_name.to_string();

        let picked = tokio::task::spawn_blocking(move || {
            app_for_dialog
                .dialog()
                .file()
                .set_title("导出智枢 AI 用量账单")
                .set_file_name(&default_name)
                .add_filter(&filter_owned, &[ext_owned.as_str()])
                .blocking_save_file()
        })
        .await
        .map_err(|e| AppError::Platform(e.to_string()))?;

        let Some(file_path) = picked else {
            return Ok(ExportUsageReportResult {
                saved_path: None,
                bytes: 0,
            });
        };
        let path_buf = file_path
            .into_path()
            .map_err(|e| AppError::Platform(e.to_string()))?;
        let bytes = content.as_bytes();
        crate::config::atomic_write_bytes(&path_buf, bytes)?;
        Ok(ExportUsageReportResult {
            saved_path: Some(path_buf.display().to_string()),
            bytes: bytes.len(),
        })
    }

    pub async fn get_bridge_peers(
        state: Arc<AppRuntimeState>,
    ) -> Result<Vec<BridgePeerProfile>, String> {
        Ok(state.bridge_fp.list_peers())
    }

    #[tauri::command]
    pub fn get_bridge_quiz_prompt(
        state: State<'_, Arc<AppRuntimeState>>,
        target_name: Option<String>,
    ) -> String {
        let name = target_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("远端云电脑 AI");
        state.bridge_fp.generate_quiz_prompt(name)
    }

    pub async fn evaluate_bridge_quiz(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        peer_name: String,
        raw_answer: String,
    ) -> Result<BridgeQuizReport, String> {
        let engine = Arc::clone(&state.bridge_fp);
        let name = peer_name.trim().to_string();
        let report = tokio::task::spawn_blocking(move || {
            engine.evaluate_quiz(&name, &raw_answer, "manual_paste")
        })
        .await
        .map_err(|e| format!("盲测研判任务异常: {}", e))??;
        let _ = app.emit(EVENT_BRIDGE_FINGERPRINT_UPDATED, ());
        Ok(report)
    }

    pub async fn list_bridge_quiz_reports(
        state: Arc<AppRuntimeState>,
    ) -> Result<Vec<BridgeQuizReport>, String> {
        Ok(state.bridge_fp.list_reports())
    }

    pub async fn get_hub_snapshot(
        state: Arc<AppRuntimeState>,
        force: Option<bool>,
    ) -> Result<crate::hub::HubSnapshot, AppError> {
        if force.unwrap_or(false) {
            crate::hub::invalidate_hub_env_cache();
        }
        let mut profiles = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            cfg.hub_services.clone()
        };
        let remote_tools = state.remote_config.tools_snapshot();
        crate::hub::services::apply_remote_tools_metadata(&mut profiles, &remote_tools);
        let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let mcp_token = state.auth.mcp_token().to_string();
        // A candidate address may still fail its first health check.
        let active_mcp_public_url = match state.tunnel_manager.state() {
            TunnelState::Online { public_url, .. } => Some(public_url),
            _ => None,
        };
        let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
        let active_gates = state.lan_gate.list_gates().await;
        let snap = tokio::task::spawn_blocking(move || {
            crate::hub::inspect_hub_snapshot_with_gates(
                &profiles,
                mcp_port,
                &mcp_token,
                active_mcp_public_url,
                bin_dir.as_deref(),
                active_gates,
            )
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        Ok(snap)
    }

    #[tauri::command]
    pub fn save_hub_services(
        state: State<'_, Arc<AppRuntimeState>>,
        services: Vec<crate::config::HubServiceProfile>,
    ) -> Result<Vec<crate::config::HubServiceProfile>, AppError> {
        let mut clean = Vec::new();
        for mut s in services.into_iter().take(12) {
            s.id = s.id.trim().to_string();
            s.name = s.name.trim().to_string();
            if s.id.is_empty() || s.name.is_empty() {
                continue;
            }
            if !matches!(s.kind.as_str(), "builtin_mcp" | "local_http" | "cli_tool") {
                s.kind = "local_http".to_string();
            }
            if !matches!(s.exposure.as_str(), "serve" | "funnel" | "none") {
                s.exposure = "serve".to_string();
            }
            s.guide_url = s
                .guide_url
                .as_deref()
                .and_then(crate::remote_config::sanitize_https_url);
            clean.push(s);
        }
        if !clean.iter().any(|s| s.kind == "builtin_mcp") {
            if let Some(muse) = crate::config::default_hub_services()
                .into_iter()
                .find(|s| s.kind == "builtin_mcp")
            {
                clean.insert(0, muse);
            }
        }
        state.update_config(|cfg| {
            cfg.hub_services = clean.clone();
        })?;
        crate::hub::invalidate_hub_env_cache();
        Ok(clean)
    }

    pub async fn hub_service_action(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        service_id: String,
        action: String,
    ) -> Result<crate::hub::HubActionResult, AppError> {
        let sid = service_id.trim().to_string();
        let act = action.trim().to_string();
        let prof = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            cfg.hub_services.iter().find(|p| p.id == sid).cloned()
        }
        .ok_or_else(|| AppError::Config(format!("未找到服务配置：{}", sid)))?;

        let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let is_builtin_mcp = prof.kind == "builtin_mcp";
        let effective_port = if is_builtin_mcp {
            mcp_port
        } else {
            prof.port
        };
        let ws_dir = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .active_workspace
            .clone();

        match act.as_str() {
            "start_cloudflare" => {
                if prof.kind != "builtin_mcp" {
                    return Err(AppError::Config("仅云电脑连接支持切换免费备用线路".into()));
                }
                check_hub_service_action_gate(state.inner(), &prof.kind, &act)?;
                state.update_config(|cfg| {
                    cfg.tunnel_kind = TunnelKind::Cloudflare;
                    cfg.last_active_tunnel_kind = Some(TunnelKind::Cloudflare);
                })?;
                start_tunnel_kind_async(app, Arc::clone(state.inner()), TunnelKind::Cloudflare);
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "正在打开免注册线路，约 5~10 秒就绪…".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "start_local" => {
                if prof.kind == "builtin_mcp" {
                    check_hub_service_action_gate(state.inner(), &prof.kind, &act)?;
                    let ts = tokio::task::spawn_blocking(crate::hub::inspect_tailscale_env)
                        .await
                        .map_err(|e| AppError::Io(e.to_string()))?;
                    let chosen = state.update_config(|cfg| {
                        let k = if ts.installed && ts.logged_in {
                            TunnelKind::Tailscale
                        } else if matches!(cfg.tunnel_kind, TunnelKind::None | TunnelKind::Tailscale) {
                            TunnelKind::Cloudflare
                        } else {
                            cfg.tunnel_kind
                        };
                        cfg.tunnel_kind = k;
                        cfg.last_active_tunnel_kind = Some(k);
                        k
                    })?;
                    start_tunnel_kind_async(app, Arc::clone(state.inner()), chosen);
                    let label = match chosen {
                        TunnelKind::Tailscale => "Tailscale 稳定线路",
                        TunnelKind::Cloudflare => "免注册备用线路",
                        TunnelKind::Ngrok => "固定域名线路",
                        TunnelKind::Custom => "自定义线路",
                        TunnelKind::None => "本机直连",
                    };
                    return Ok(crate::hub::HubActionResult {
                        ok: true,
                        message: format!("正在用「{}」连接云电脑…", label),
                        url: None,
                        detail: None,
                    });
                }
                tokio::task::spawn_blocking(move || crate::hub::start_local_service(&prof))
                    .await
                    .map_err(|e| AppError::Io(e.to_string()))?
            }
            "expose_serve" | "expose_funnel" => {
                if prof.exposure == "none" {
                    return Err(AppError::Config(format!(
                        "「{}」仅限本机使用（exposure=none），不支持通过 Tailscale 对外暴露。",
                        prof.name
                    )));
                }
                let mode = if act == "expose_funnel" {
                    "funnel"
                } else {
                    "serve"
                };
                let is_builtin_mcp = prof.kind == "builtin_mcp";
                if is_builtin_mcp {
                    check_hub_service_action_gate(state.inner(), &prof.kind, &act)?;
                }
                if is_builtin_mcp && mode == "funnel" {
                    state.update_config(|cfg| {
                        cfg.tunnel_kind = TunnelKind::Tailscale;
                        cfg.last_active_tunnel_kind = Some(TunnelKind::Tailscale);
                    })?;
                }
                let id = prof.id.clone();
                let _operation = state.lan_gate.lock_tunnel(&id).await;
                let pin = state.config.read().unwrap_or_else(|p| p.into_inner()).lan_gate_pin.clone();
                let gate = acquire_tunnel_gate(&state.lan_gate, &prof, effective_port, pin.as_deref()).await?;
                let expose_port = gate.as_ref().map_or(effective_port, |(info, _)| info.gate_port);
                let result = tokio::task::spawn_blocking(move || {
                    crate::hub::expose_service_tailscale(&prof, expose_port, mode)
                })
                .await
                .map_err(|e| AppError::Io(e.to_string())).and_then(|res| res);
                if gate.is_some_and(|(_, added)| added) && !result.as_ref().is_ok_and(|res| res.ok) {
                    state.lan_gate.release_gate(&id, GateConsumer::Tunnel).await;
                }
                let res = result?;
                if is_builtin_mcp && res.ok {
                    state.auth.set_allowed_tunnel_host(res.url.as_deref());
                    state.pinky_proxy.set_allowed_tunnel_host(res.url.as_deref());
                    state.webquota_remote.set_cloudflare_only(false);
                }
                Ok(res)
            }
            "unexpose" => {
                let is_builtin_mcp = prof.kind == "builtin_mcp";
                if is_builtin_mcp {
                    let app_cb = app.clone();
                    let state_cb = Arc::clone(state.inner());
                    let cb = Arc::new(move |ts: &TunnelState| {
                        emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
                    });
                    let _ = state.tunnel_manager.stop(Some(cb)).await;
                }
                let prof_id = prof.id.clone();
                let _operation = state.lan_gate.lock_tunnel(&prof_id).await;
                let gate_port = state.lan_gate.get_gate_port(&prof_id).await;
                let res = tokio::task::spawn_blocking(move || {
                    crate::hub::unexpose_service_tailscale_with_gate(
                        &prof,
                        effective_port,
                        gate_port,
                    )
                })
                .await
                .map_err(|e| AppError::Io(e.to_string()))??;
                if res.ok && !is_builtin_mcp {
                    state.lan_gate.release_gate(&prof_id, GateConsumer::Tunnel).await;
                }
                if is_builtin_mcp && res.ok {
                    state.auth.set_allowed_tunnel_host(None);
                    state.pinky_proxy.set_allowed_tunnel_host(None);
                    state.webquota_remote.set_cloudflare_only(false);
                    state.update_config(|cfg| {
                        cfg.last_active_tunnel_kind = None;
                    })?;
                }
                Ok(res)
            }
            "cmdc_status" | "cmdc_reset" | "cmdc_terminal" => {
                let sub = match act.as_str() {
                    "cmdc_status" => "status",
                    "cmdc_reset" => "reset",
                    _ => "open_terminal",
                };
                tokio::task::spawn_blocking(move || {
                    crate::hub::run_cmdc_quick_action(sub, ws_dir.as_deref())
                })
                .await
                .map_err(|e| AppError::Io(e.to_string()))?
            }
            _ => Err(AppError::Config(format!("不支持的服务操作：{}", act))),
        }
    }

    pub async fn hub_helper_action(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        action: String,
    ) -> Result<crate::hub::HubActionResult, AppError> {
        let act = action.trim().to_string();
        use tauri_plugin_opener::OpenerExt;
        match act.as_str() {
            "tailscale_open_download" => {
                let _ = app
                    .opener()
                    .open_url("https://tailscale.com/download/windows", None::<&str>);
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "已打开 Tailscale 官方下载页，装完登录回来点「重新体检」即可。".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "tailscale_admin_dns" => {
                let _ = app
                    .opener()
                    .open_url("https://login.tailscale.com/admin/dns", None::<&str>);
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "已打开 Tailscale DNS 页，请打开 MagicDNS 与 HTTPS Certificates。".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "tailscale_admin_acls" => {
                let _ = app
                    .opener()
                    .open_url("https://login.tailscale.com/admin/acls", None::<&str>);
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "已打开 Tailscale 权限后台，可在此为本机开启 Funnel 公网权限。".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "adb_open_download" => {
                let _ = app.opener().open_url(
                    "https://developer.android.com/tools/releases/platform-tools",
                    None::<&str>,
                );
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "已打开 Google 官方 Android Platform-Tools 页面。".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "scrcpy_open_download" => {
                let _ = app.opener().open_url(
                    "https://github.com/Genymobile/scrcpy/releases/latest",
                    None::<&str>,
                );
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "已打开开源手机投屏工具 scrcpy 官方发布页。".to_string(),
                    url: None,
                    detail: None,
                })
            }
            "tailscale_winget" | "tailscale_launch_gui" => {
                tokio::task::spawn_blocking(move || crate::hub::launch_tailscale_gui_or_install(&act))
                    .await
                    .map_err(|e| AppError::Io(e.to_string()))?
            }
            "adb_download" => {
                let bin_dir = state
                    .paths
                    .as_ref()
                    .map(|p| p.bin_dir.clone())
                    .ok_or_else(|| AppError::Config("未找到数据目录".into()))?;
                let proxy_mode = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .proxy_mode
                    .clone();
                crate::hub::download_official_adb(&bin_dir, &proxy_mode).await
            }
            "cloudflared_download" => {
                let bin_dir = state
                    .paths
                    .as_ref()
                    .map(|p| p.bin_dir.clone())
                    .ok_or_else(|| AppError::Config("未找到数据目录".into()))?;
                let proxy_mode = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .proxy_mode
                    .clone();
                let provider = CloudflareProvider::new(
                    bin_dir,
                    None,
                    None,
                    proxy_mode,
                    Arc::clone(&state.driver),
                );
                let path = provider.ensure_binary().await?;
                Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: "免注册备用线路组件已按需装好！".to_string(),
                    url: None,
                    detail: Some(path.display().to_string()),
                })
            }
            _ => Err(AppError::Config(format!("未知辅助动作：{}", act))),
        }
    }

    pub async fn hub_adb_connect(
        state: Arc<AppRuntimeState>,
        addr: String,
        pair_code: Option<String>,
    ) -> Result<crate::hub::HubActionResult, AppError> {
        let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
        tokio::task::spawn_blocking(move || {
            crate::hub::adb_connect_wireless(bin_dir.as_deref(), &addr, pair_code.as_deref())
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?
    }

    pub async fn hub_adb_usb_to_wireless(
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::hub::HubActionResult, AppError> {
        let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
        tokio::task::spawn_blocking(move || crate::hub::usb_to_wireless_adb(bin_dir.as_deref()))
            .await
            .map_err(|e| AppError::Io(e.to_string()))?
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct LanGateQrResult {
        pub info: crate::hub::GateInfo,
        pub primary_url: String,
        pub qr_svg: Option<String>,
    }

    pub async fn hub_start_lan_gate(
        state: Arc<AppRuntimeState>,
        service_id: String,
    ) -> Result<LanGateQrResult, AppError> {
        let sid = service_id.trim().to_string();
        let (prof, custom_pin, mcp_port) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            let found = cfg
                .hub_services
                .iter()
                .find(|p| p.id == sid)
                .cloned()
                .ok_or_else(|| AppError::Config(format!("未找到软件配置：{}", sid)))?;
            (
                found,
                cfg.lan_gate_pin.clone(),
                *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()),
            )
        };
        let target_port = if prof.kind == "builtin_mcp" {
            mcp_port
        } else {
            prof.port
        };
        if target_port == 0 {
            return Err(AppError::Config("该软件未配置端口，无法生成手机扫码访问地址".into()));
        }
        if prof.kind == "local_http" && !crate::hub::is_local_port_open(target_port) {
            let p_clone = prof.clone();
            let _ = tokio::task::spawn_blocking(move || crate::hub::start_local_service(&p_clone)).await;
        }
        let info = state
            .lan_gate
            .acquire_gate(&prof.id, GateConsumer::Lan, target_port, custom_pin.as_deref())
            .await?;
        let primary_url = info
            .lan_urls
            .first()
            .cloned()
            .unwrap_or_else(|| format!("{}/?ticket={}", info.local_gate_url, info.ticket));
        let qr_svg = crate::hub::generate_qr_svg(&primary_url).ok();
        Ok(LanGateQrResult {
            info,
            primary_url,
            qr_svg,
        })
    }

    pub async fn hub_stop_lan_gate(
        state: Arc<AppRuntimeState>,
        service_id: String,
    ) -> Result<(), AppError> {
        state.lan_gate.release_gate(service_id.trim(), GateConsumer::Lan).await;
        Ok(())
    }

    pub async fn hub_probe_url(
        state: Arc<AppRuntimeState>,
        url: String,
    ) -> Result<crate::hub::HubProbeResult, AppError> {
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        Ok(crate::hub::probe_hub_url(&url, &proxy_mode).await)
    }

    #[tauri::command]
    pub fn generate_qr_svg_cmd(content: String) -> Result<String, AppError> {
        crate::hub::generate_qr_svg(&content)
    }

    #[tauri::command]
    pub fn copy_text_clipboard(text: String) -> Result<bool, AppError> {
        Ok(copy_text_to_clipboard_hidden(&text))
    }

    pub async fn hub_one_click_connect(
        state: Arc<AppRuntimeState>,
        service_id: String,
        prefer_public: Option<bool>,
    ) -> Result<crate::hub::HubOneClickConnectResult, AppError> {
        let sid = service_id.trim().to_string();
        let pub_flag = prefer_public.unwrap_or(false);
        let (prof, custom_pin, mcp_port) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            let found = cfg
                .hub_services
                .iter()
                .find(|p| p.id == sid)
                .cloned()
                .ok_or_else(|| AppError::Config(format!("未找到软件配置：{}", sid)))?;
            (
                found,
                cfg.lan_gate_pin.clone(),
                *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()),
            )
        };
        let is_builtin_mcp = prof.kind == "builtin_mcp";
        if is_builtin_mcp {
            state.ensure_cloud_connection_allowed()?;
        }
        let res = crate::hub_one_click_connect_with_gate_and_connector(
            &prof,
            custom_pin.as_deref(),
            mcp_port,
            pub_flag,
            &state.lan_gate,
            crate::hub::connect_service_tailscale_stage,
        )
        .await?;
        if is_builtin_mcp && res.ok {
            state.auth.set_allowed_tunnel_host(res.url.as_deref());
            state.pinky_proxy.set_allowed_tunnel_host(res.url.as_deref());
            state.webquota_remote.set_cloudflare_only(false);
        }
        Ok(res)
    }

    #[tauri::command]
    pub fn open_external_url(app: AppHandle, url: String) -> Result<(), AppError> {
        let safe_url = validate_external_http_url(&url)?;
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url(&safe_url, None::<&str>)
            .map_err(|e| AppError::Io(e.to_string()))
    }

    #[tauri::command]
    pub fn list_recent_checkpoints(
        state: State<'_, Arc<AppRuntimeState>>,
        limit: Option<usize>,
    ) -> Vec<crate::security::checkpoint::CheckpointSummary> {
        let cap = limit.unwrap_or(20).clamp(1, 50);
        let mut entries = state.path_guard().roots().flat_map(|g| state.checkpoints
            .list_recent_entries(&compute_workspace_id(g.canonical_root()), cap)).collect::<Vec<_>>();
        entries.sort_by_key(|e| std::cmp::Reverse(e.ts_unix_secs));
        entries.truncate(cap);
        entries
    }

    pub async fn copy_portable_to_desktop_cmd(
        state: Arc<AppRuntimeState>,
    ) -> Result<String, AppError> {
        spawn_blocking_ipc(move || {
            let data_root = state.paths.as_ref().map(|p| p.root.as_path());
            crate::diagnostics::copy_portable_to_desktop(data_root)
        })
        .await
    }

    pub async fn export_redacted_diagnostics_cmd(
        state: Arc<AppRuntimeState>,
        net_diag_note: Option<String>,
    ) -> Result<String, AppError> {
        spawn_blocking_ipc(move || {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
            let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
            let phase = state.tunnel_manager.state().phase_name().to_string();
            let logs = state.log_vault.recent_logs();
            let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
            let in_temp = crate::diagnostics::detect_running_in_temp();
            Ok(crate::diagnostics::build_redacted_diagnostics(
                &phase,
                &format!("{:?}", cfg.tunnel_kind),
                &format!("{:?}", cfg.proxy_mode),
                port,
                is_portable,
                in_temp,
                &logs,
                net_diag_note.as_deref().unwrap_or(""),
            ))
        })
        .await
    }

    pub async fn check_app_update_cmd(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::diagnostics::ReleaseCheckResult, AppError> {
        let mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        let updated = state
            .remote_config
            .refresh(&mode, Some(&state.log_vault))
            .await;
        let snap = state.remote_config.snapshot();
        if updated {
            let _ = app.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
        }
        Ok(crate::diagnostics::release_check_from_remote_snapshot(&snap))
    }

    #[tauri::command]
    pub fn get_remote_config_state(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> crate::remote_config::RemoteConfigStateSnapshot {
        state.remote_config.snapshot()
    }

    pub async fn refresh_remote_config(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::remote_config::RemoteConfigStateSnapshot, AppError> {
        let mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        let updated = state
            .remote_config
            .refresh(&mode, Some(&state.log_vault))
            .await;
        let snap = state.remote_config.snapshot();
        if updated {
            let _ = app.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
        }
        Ok(snap)
    }

    #[tauri::command]
    pub fn get_background_image(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<Option<BackgroundImagePayload>, AppError> {
        let Some(ref paths) = state.paths else {
            return Ok(None);
        };
        let rev = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .appearance
            .background_image_rev
            .clone();
        if rev.is_none() {
            return Ok(None);
        }
        crate::config::read_background_image_payload(paths, rev.as_deref())
    }

    #[tauri::command]
    pub fn set_background_image(
        app: AppHandle,
        state: State<'_, Arc<AppRuntimeState>>,
        data_url: Option<String>,
    ) -> Result<AppStateSnapshot, AppError> {
        let Some(ref paths) = state.paths else {
            return Err(AppError::State("当前运行模式不支持持久化背景图".into()));
        };
        let trimmed_opt = data_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let next_rev = if let Some(raw) = trimmed_opt {
            let (bytes, _mime) = crate::config::decode_and_validate_bg_data_url(raw)?;
            crate::config::atomic_write_bytes(&paths.background_image_file(), &bytes)?;
            Some(crate::config::make_bg_rev(&bytes))
        } else {
            let _ = std::fs::remove_file(paths.background_image_file());
            None
        };

        let (theme, updated_appearance) = state.update_config(|cfg| {
            cfg.appearance.background_image_rev = next_rev;
            (cfg.normalized_theme(), cfg.appearance.clone())
        })?;
        let snap = state.snapshot();

        for label in ["main", "dashboard", "approve"] {
            if let Some(win) = app.get_webview_window(label) {
                apply_surface_appearance(&win, state.inner());
            }
        }
        let _ = app.emit(
            EVENT_APPEARANCE_UPDATED,
            AppearanceUpdatedPayload {
                theme,
                appearance: updated_appearance,
            },
        );
        Ok(snap)
    }

    pub async fn get_away_readiness_env(
        state: Arc<AppRuntimeState>,
    ) -> Result<AwayReadinessEnv, AppError> {
        let clients = state.auth.oauth().list_clients();
        let now = now_unix_secs();
        let oauth_client_count = clients.len();
        let oauth_min_remaining_days = clients
            .iter()
            .map(|c| (c.expires_at_unix.saturating_sub(now) / 86_400) as i64)
            .min();

        let (ac_sleep_timeout_mins, power_plan_name) = tokio::task::spawn_blocking(|| {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut ac_mins: Option<u32> = None;
                if let Ok(out) = std::process::Command::new("powercfg")
                    .args(["/QUERY", "SCHEME_CURRENT", "SUB_SLEEP", "STANDBYIDLE"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                {
                    if out.status.success() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        for line in text.lines() {
                            if line.contains("AC") {
                                if let Some(idx) = line.rfind("0x") {
                                    let hex_part = line[idx + 2..].trim();
                                    if let Ok(secs) = u32::from_str_radix(hex_part, 16) {
                                        ac_mins = Some(secs / 60);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                let mut plan_name: Option<String> = None;
                if let Ok(out) = std::process::Command::new("powercfg")
                    .args(["/GETACTIVESCHEME"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                {
                    if out.status.success() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        if let (Some(open), Some(close)) = (text.rfind('('), text.rfind(')')) {
                            if close > open + 1 {
                                let name = text[open + 1..close].trim();
                                if !name.is_empty() {
                                    plan_name = Some(name.to_string());
                                }
                            }
                        }
                    }
                }
                (ac_mins, plan_name)
            }
            #[cfg(not(windows))]
            {
                (None::<u32>, None::<String>)
            }
        })
        .await
        .unwrap_or((None, None));

        Ok(AwayReadinessEnv {
            platform: std::env::consts::OS.to_string(),
            ac_sleep_timeout_mins,
            power_plan_name,
            oauth_min_remaining_days,
            oauth_client_count,
            can_disable_ac_sleep: cfg!(windows),
        })
    }

    #[tauri::command]
    pub fn get_gemini_bridge_status(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> crate::native_host::GeminiBridgeStatus {
        let has_token = state.auth.has_gemini_token();
        let nc_port = state.native_control_port.load(Ordering::SeqCst);
        let gemini_mcp_url = state
            .tunnel_manager
            .state()
            .public_url()
            .filter(|_| has_token)
            .map(|u| format!("{}/mcp/<gemini-token>", u.trim_end_matches('/')));
        crate::native_host::get_gemini_bridge_status(
            has_token,
            has_token.then(|| "sha256:••••".to_string()),
            gemini_mcp_url,
            (nc_port > 0).then_some(nc_port),
        )
    }

    #[tauri::command]
    pub fn issue_gemini_path_token(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<GeminiTokenIssueResult, AppError> {
        let raw = state.auth.issue_gemini_token();
        let masked = if raw.len() > 8 {
            format!("{}••••{}", &raw[..4], &raw[raw.len() - 4..])
        } else {
            "••••".to_string()
        };
        let gemini_mcp_url = state
            .tunnel_manager
            .state()
            .public_url()
            .map(|u| format!("{}/mcp/{}", u.trim_end_matches('/'), raw));
        Ok(GeminiTokenIssueResult {
            token: raw,
            token_masked: masked,
            gemini_mcp_url,
        })
    }

    #[tauri::command]
    pub fn revoke_gemini_path_token(state: State<'_, Arc<AppRuntimeState>>) -> bool {
        state.auth.revoke_gemini_token();
        true
    }

    #[tauri::command]
    pub fn register_gemini_extension_host(
        browser: String,
        extension_id: String,
    ) -> Result<crate::hub::HubActionResult, AppError> {
        crate::native_host::register_gemini_extension_host(&browser, &extension_id)
    }

    #[tauri::command]
    pub fn open_gemini_extension_folder() -> Result<(), AppError> {
        crate::native_host::open_gemini_extension_folder()
    }

    pub async fn get_pinky_status(
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::hub::PinkyStatus, AppError> {
        let has_token = state
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pinky_agent_token
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty());
        let bridge_enabled = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .pinky_bridge_enabled;
        let public_url = state
            .tunnel_manager
            .state()
            .public_url()
            .map(str::to_string);
        let mcp_token = state.mcp_token();
        let status = tokio::task::spawn_blocking(move || {
            crate::hub::pinky::inspect_pinky_status(
                has_token,
                bridge_enabled,
                public_url.as_deref(),
                &mcp_token,
            )
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        *state
            .last_pinky_status
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(status.clone());
        Ok(status)
    }

    pub async fn set_pinky_bridge_enabled(
        state: Arc<AppRuntimeState>,
        enabled: bool,
    ) -> Result<crate::hub::PinkyStatus, AppError> {
        state.update_config(|cfg| {
            cfg.pinky_bridge_enabled = enabled;
        })?;
        state.pinky_proxy.set_enabled(enabled);
        get_pinky_status(state).await
    }

    pub async fn save_pinky_agent_token(
        state: Arc<AppRuntimeState>,
        token: String,
    ) -> Result<crate::hub::PinkyStatus, AppError> {
        let cleaned = {
            let t = token.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };
        {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            sec.pinky_agent_token = cleaned.clone();
        }
        state.pinky_proxy.set_agent_token(cleaned);
        state.persist_secrets()?;
        get_pinky_status(state).await
    }

    pub async fn launch_pinky_app() -> Result<crate::hub::HubActionResult, AppError> {
        tokio::task::spawn_blocking(crate::hub::pinky::launch_pinky_app)
            .await
            .map_err(|e| AppError::Io(e.to_string()))?
    }

    #[tauri::command]
    pub fn list_owner_notes(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Vec<crate::mcp::owner_notes::OwnerNoteItem> {
        state.owner_notes.list_recent(50)
    }

    #[tauri::command]
    pub fn cancel_owner_note(state: State<'_, Arc<AppRuntimeState>>, id: String) -> bool {
        state.owner_notes.cancel(&id)
    }

    #[tauri::command]
    pub fn enqueue_owner_note(
        state: State<'_, Arc<AppRuntimeState>>,
        client_tag: Option<String>,
        message: String,
        mode: Option<String>,
    ) -> Result<crate::mcp::owner_notes::OwnerNoteItem, AppError> {
        state.enqueue_owner_note(client_tag.as_deref(), message, mode.as_deref())
    }

    fn ensure_webquota_secrets_in_state(
        state: &AppRuntimeState,
    ) -> Result<crate::webquota::WebQuotaSecrets, AppError> {
        let (wq_secrets, changed) = {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            let changed = crate::config::ensure_webquota_secrets(&mut sec);
            (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
        };
        if changed {
            state.persist_secrets()?;
        }
        Ok(wq_secrets)
    }

    fn current_webquota_tunnel_context(state: &AppRuntimeState) -> (Option<String>, bool) {
        let ts = state.tunnel_manager.state();
        let public_url = ts.public_url().map(str::to_string);
        let cf_only = public_url.as_deref().is_some_and(|u| {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            u.contains("trycloudflare.com")
                || (cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel)
        });
        (public_url, cf_only)
    }

    pub async fn get_webquota_status(
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::webquota::WebQuotaStatus, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let (wq_cfg, strict_scrub) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (cfg.webquota.clone(), cfg.env_shield.strict_media_scrub)
        };
        let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
        state.webquota_remote.set_cloudflare_only(cf_only);
        state
            .webquota
            .sync_media_scrub_policy(wq_cfg.scrub_upload_metadata, strict_scrub);
        state
            .webquota
            .refresh_metadata_if_due(&wq_secrets.local_key, &wq_secrets.admin_token)
            .await;
        let mut status = state
            .webquota
            .build_status(&wq_cfg, tunnel_url.as_deref());
        let alerts = state.env_shield.active_slot_alerts();
        if !alerts.is_empty() {
            status.slot_alerts = Some(alerts);
        }
        Ok(status)
    }

    pub async fn webquota_enable(
        state: Arc<AppRuntimeState>,
        enabled: bool,
    ) -> Result<crate::webquota::WebQuotaStatus, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let (wq_cfg, strict_scrub) = state.update_config(|cfg| {
            cfg.webquota.enabled = enabled;
            (cfg.webquota.clone(), cfg.env_shield.strict_media_scrub)
        })?;
        let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
        state.webquota_remote.set_cloudflare_only(cf_only);
        let mut status = if enabled {
            let s = state
                .webquota
                .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
                .await;
            state
                .webquota
                .sync_media_scrub_policy(wq_cfg.scrub_upload_metadata, strict_scrub);
            s
        } else {
            state
                .webquota
                .disable(&wq_cfg, tunnel_url.as_deref())
                .await
        };
        let alerts = state.env_shield.active_slot_alerts();
        if !alerts.is_empty() {
            status.slot_alerts = Some(alerts);
        }
        Ok(status)
    }

    #[tauri::command]
    pub fn webquota_copy_key(
        state: State<'_, Arc<AppRuntimeState>>,
        kind: String,
    ) -> Result<bool, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let key_val = match kind.trim().to_ascii_lowercase().as_str() {
            "local" => wq_secrets.local_key,
            "remote" => wq_secrets.remote_key,
            _ => return Err(AppError::Config("不支持的密钥类型，仅支持 local 或 remote".into())),
        };
        if key_val.trim().is_empty() {
            return Ok(false);
        }
        Ok(copy_text_to_clipboard_hidden(&key_val))
    }

    #[tauri::command]
    pub fn webquota_copy_remote_url(
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<bool, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
        state.webquota_remote.set_cloudflare_only(cf_only);
        let Some(full_url) = state.webquota.build_remote_base_url(
            &wq_cfg,
            &wq_secrets.remote_key,
            tunnel_url.as_deref(),
        ) else {
            return Ok(false);
        };
        Ok(copy_text_to_clipboard_hidden(&full_url))
    }

    #[tauri::command]
    pub fn webquota_rotate_key(
        state: State<'_, Arc<AppRuntimeState>>,
        kind: String,
    ) -> Result<crate::webquota::WebQuotaStatus, AppError> {
        {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            let _ = crate::config::ensure_webquota_secrets(&mut sec);
            state
                .webquota
                .rotate_key(&kind, &mut sec)
                .map_err(AppError::Config)?;
        }
        state.persist_secrets()?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
        state.webquota_remote.set_cloudflare_only(cf_only);
        Ok(state
            .webquota
            .build_status(&wq_cfg, tunnel_url.as_deref()))
    }

    #[tauri::command]
    pub fn webquota_set_remote(
        state: State<'_, Arc<AppRuntimeState>>,
        enabled: bool,
    ) -> Result<crate::webquota::WebQuotaStatus, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let wq_cfg = state.update_config(|cfg| {
            cfg.webquota.remote_enabled = enabled;
            cfg.webquota.clone()
        })?;
        let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
        state
            .webquota
            .set_remote(enabled, Some(&wq_secrets.remote_key), cf_only);
        Ok(state
            .webquota
            .build_status(&wq_cfg, tunnel_url.as_deref()))
    }

    pub async fn webquota_test_prompt(
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::webquota::WebQuotaTestPromptResult, AppError> {
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        state
            .webquota
            .test_prompt(&wq_secrets.local_key)
            .await
            .map_err(AppError::State)
    }

    pub async fn client_preview(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        target: crate::webquota::client_tx::ClientTargetId,
        action: crate::webquota::client_tx::ClientAction,
        route_ref: Option<String>,
    ) -> Result<crate::webquota::client_tx::PreviewPlan, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::client_tx::verify_client_command_window(&window)?;
        spawn_blocking_ipc(move || {
            let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target)?;
            let attach_cfg = if matches!(
                action,
                crate::webquota::client_tx::ClientAction::Attach
                    | crate::webquota::client_tx::ClientAction::Update
            ) {
                let wq_secrets = ensure_webquota_secrets_in_state(state.inner()).map_err(|e| {
                    crate::webquota::client_tx::ferr(
                        crate::webquota::client_tx::FusionErrorCode::Unavailable,
                        &e.to_string(),
                        false,
                        "retry_later",
                    )
                })?;
                let wq_cfg = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .webquota
                    .clone();
                let relay_port = state.webquota.current_relay_port(&wq_cfg);
                Some(crate::webquota::client_tx::ClientAttachConfig {
                    relay_base_v1: format!("http://127.0.0.1:{}/v1", relay_port),
                    api_key: wq_secrets.local_key,
                    models: state.webquota.cached_models(),
                })
            } else {
                None
            };
            let plan = state.webquota.client_tx().preview(
                &paths,
                action,
                attach_cfg.as_ref(),
                route_ref.as_deref(),
                None,
                None,
            )?;
            Ok(plan.preview)
        })
        .await
    }

    pub async fn client_commit(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        plan_id: String,
        request_id: String,
    ) -> Result<crate::webquota::client_tx::CommitResult, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::client_tx::verify_client_command_window(&window)?;
        spawn_blocking_ipc(move || {
            let details = state.webquota.client_tx().commit_with_receipt(
                &state.approval_gate,
                &plan_id,
                &request_id,
            )?;
            Ok(details.result)
        })
        .await
    }

    pub async fn client_request_approval(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        plan_id: String,
    ) -> Result<String, crate::webquota::client_tx::FusionError> {
        crate::webquota::client_tx::verify_client_command_window(&window)?;
        let (req, binding, request_id) = state
            .webquota
            .client_tx()
            .build_approval_binding(&plan_id)?;
        let sink = make_client_approval_sink(app, Arc::clone(&state));
        let decision = state
            .approval_gate
            .request_plan_approval(req, binding, Duration::from_secs(120), sink.as_ref())
            .await;
        match decision {
            crate::security::approval::ApprovalDecision::ApprovedOnce => Ok(request_id),
            crate::security::approval::ApprovalDecision::KillSwitched => {
                Err(crate::webquota::client_tx::ferr(
                    crate::webquota::client_tx::FusionErrorCode::Denied,
                    "已触发紧急断开，客户端配置操作已取消",
                    false,
                    "release_kill_switch",
                ))
            }
            _ => Err(crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Denied,
                "用户拒绝或未确认本次客户端配置操作",
                false,
                "retry_after_confirm",
            )),
        }
    }

    fn make_client_approval_sink(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
    ) -> Box<dyn Fn(&ApprovalRequest) + Send + Sync> {
        Box::new(move |req: &ApprovalRequest| {
            let is_head = state
                .approval_gate
                .next_pending_request()
                .map(|r| r.id == req.id)
                .unwrap_or(true);
            let payload = approval_payload_from_request(req);
            if is_head {
                let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
            }
            emit_ball_state(&app, &state, "待审批");
            if !is_head {
                return;
            }
            let st_ready = Arc::clone(&state);
            show_or_create_window_bg(
                app.clone(),
                "approve",
                false,
                Some(Box::new(move |app_ready| {
                    let app_delayed = app_ready.clone();
                    let st_delayed = Arc::clone(&st_ready);
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        if let Some(head) = st_delayed.approval_gate.next_pending_request() {
                            let _ = app_delayed.emit(
                                EVENT_APPROVAL_REQUEST,
                                approval_payload_from_request(&head),
                            );
                        }
                    });
                })),
            );
        })
    }

    #[inline(never)]
    fn resolve_verified_client_target(
        window: &tauri::WebviewWindow,
        target: &str,
    ) -> Result<
        (
            crate::webquota::client_tx::ClientTargetId,
            crate::webquota::client_tx::ClientTargetPaths,
        ),
        AppError,
    > {
        crate::webquota::client_tx::verify_client_command_window(window)
            .map_err(|e| AppError::Security(e.message))?;
        let target_id = crate::webquota::client_tx::ClientTargetId::parse(target)
            .map_err(|e| AppError::Config(e.message))?;
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target_id)
            .map_err(|e| AppError::Config(e.message))?;
        Ok((target_id, paths))
    }

async fn commit_client_plan_with_approval(
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        plan: crate::webquota::client_tx::PreparedClientPlan,
        title: String,
        desc: String,
    ) -> Result<crate::webquota::client_tx::ClientCommitDetails, AppError> {
        let coord = state.webquota.client_tx();
        let sink = make_client_approval_sink(app, Arc::clone(&state));
        crate::webquota::connect::request_plan_approval_and_commit(
            coord,
            &state.approval_gate,
            plan,
            title,
            desc,
            sink.as_ref(),
        )
        .await
        .map_err(|e| AppError::Security(e.message))
    }

    pub async fn webquota_connect_antigravity(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        target: String,
    ) -> Result<crate::webquota::connect::WebQuotaConnectResult, AppError> {
        let (target_id, paths) = resolve_verified_client_target(&window, &target)?;
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let relay_port = state.webquota.current_relay_port(&wq_cfg);
        let attach_cfg = crate::webquota::client_tx::ClientAttachConfig {
            relay_base_v1: format!("http://127.0.0.1:{}/v1", relay_port),
            api_key: wq_secrets.local_key,
            models: state.webquota.cached_models(),
        };
        let plan = state
            .webquota
            .client_tx()
            .preview(
                &paths,
                crate::webquota::client_tx::ClientAction::Attach,
                Some(&attach_cfg),
                None,
                None,
                None,
            )
            .map_err(|e| AppError::Io(e.message))?;
        let details = commit_client_plan_with_approval(
            app,
            Arc::clone(state.inner()),
            plan,
            format!("一键接入 {} 客户端配置", target_id.folder_name()),
            format!(
                "将向 {} 的模型配置写入网页额度本地中继端点，改前已加密保存回滚快照。",
                target_id.folder_name()
            ),
        )
        .await?;
        Ok(crate::webquota::connect::WebQuotaConnectResult {
            path: paths.connections_path.to_string_lossy().into_owned(),
            backup_path: details.backup_ref,
            models_written: details.models_written,
        })
    }

    pub async fn webquota_preview_revert_antigravity(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        target: String,
    ) -> Result<crate::webquota::connect::WebQuotaRevertPlan, AppError> {
        let (_, paths) = resolve_verified_client_target(&window, &target)?;
        spawn_blocking_ipc(move || {
            crate::webquota::connect::preview_revert_antigravity_with_coord(
                state.webquota.client_tx(),
                &paths,
            )
            .map_err(|e| AppError::Io(e.message))
        })
        .await
    }

    pub async fn webquota_revert_antigravity(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        target: String,
        confirm_conflicts: Option<Vec<String>>,
        expected_snapshot_token: Option<String>,
    ) -> Result<crate::webquota::connect::WebQuotaRevertResult, AppError> {
        let (target_id, paths) = resolve_verified_client_target(&window, &target)?;
        let plan = state
            .webquota
            .client_tx()
            .preview(
                &paths,
                crate::webquota::client_tx::ClientAction::Withdraw,
                None,
                None,
                confirm_conflicts.as_deref(),
                expected_snapshot_token.as_deref(),
            )
            .map_err(|e| AppError::Io(e.message))?;
        let details = commit_client_plan_with_approval(
            app,
            Arc::clone(state.inner()),
            plan,
            format!("撤回 {} 网页额度接入配置", target_id.folder_name()),
            format!(
                "将从 {} 安全撤回网页额度受管配置并还原至干净基准 H1，用户自建配置将保留。",
                target_id.folder_name()
            ),
        )
        .await?;
        let applied = matches!(
            details.result.state,
            crate::webquota::client_tx::CommitOutcomeState::Applied
                | crate::webquota::client_tx::CommitOutcomeState::Exact
                | crate::webquota::client_tx::CommitOutcomeState::Merged
        );
        Ok(crate::webquota::connect::WebQuotaRevertResult {
            applied,
            removed: details.removed,
            kept_user_count: details.kept_user_count,
            preserved_conflicts: details.preserved_conflicts,
            legacy_backup_only: details.legacy_backup_only,
            unchanged: !applied,
        })
    }

    pub async fn webquota_restore_legacy_backup(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        target: String,
    ) -> Result<bool, AppError> {
        let (target_id, paths) = resolve_verified_client_target(&window, &target)?;
        let plan = state
            .webquota
            .client_tx()
            .preview_restore_legacy_backup(&paths)
            .map_err(|e| AppError::Io(e.message))?;
        if plan.preview.plan_id.is_none() {
            return Ok(false);
        }
        let details = commit_client_plan_with_approval(
            app,
            Arc::clone(state.inner()),
            plan,
            format!("整份恢复 {} 旧版配置备份", target_id.folder_name()),
            format!(
                "将使用历史备份文件覆盖 {} 当前的 model-connections.json，请确认后执行。",
                target_id.folder_name()
            ),
        )
        .await?;
        Ok(matches!(
            details.result.state,
            crate::webquota::client_tx::CommitOutcomeState::Applied
                | crate::webquota::client_tx::CommitOutcomeState::Exact
                | crate::webquota::client_tx::CommitOutcomeState::Merged
        ))
    }

    #[tauri::command]
    pub fn wq_plan(
        window: tauri::WebviewWindow,
        state: State<'_, Arc<AppRuntimeState>>,
        instance: crate::webquota::metrics::InstanceRef,
        action: crate::webquota::metrics::WqAction,
        account_refs: Vec<String>,
        component_ref: Option<String>,
        preset_ref: Option<String>,
    ) -> Result<crate::webquota::client_tx::PreviewPlan, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::metrics::verify_dashboard_command_window(&window)?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let mode = state.webquota.effective_mode(&wq_cfg);
        let epoch = state.webquota.route_table().current_epoch();
        state.webquota.wq_planner().plan(
            &instance,
            mode,
            epoch,
            action,
            account_refs,
            component_ref,
            preset_ref,
        )
    }

    pub async fn wq_request_approval(
        window: tauri::WebviewWindow,
        app: AppHandle,
        state: Arc<AppRuntimeState>,
        plan_id: String,
    ) -> Result<String, crate::webquota::client_tx::FusionError> {
        crate::webquota::metrics::verify_dashboard_command_window(&window)?;
        let (req, binding, request_id) = state
            .webquota
            .wq_planner()
            .build_approval_binding(&plan_id)?;
        let sink = make_client_approval_sink(app, Arc::clone(state.inner()));
        let decision = state
            .approval_gate
            .request_plan_approval(req, binding, Duration::from_secs(120), sink.as_ref())
            .await;
        match decision {
            crate::security::approval::ApprovalDecision::ApprovedOnce => Ok(request_id),
            crate::security::approval::ApprovalDecision::KillSwitched => {
                Err(crate::webquota::client_tx::ferr(
                    crate::webquota::client_tx::FusionErrorCode::Denied,
                    "已触发紧急断开，网页额度操作已取消",
                    false,
                    "release_kill_switch",
                ))
            }
            _ => Err(crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Denied,
                "用户拒绝或未确认本次网页额度操作",
                false,
                "retry_after_confirm",
            )),
        }
    }

    pub async fn wq_apply(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        plan_id: String,
        request_id: String,
    ) -> Result<crate::webquota::client_tx::CommitResult, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::metrics::verify_dashboard_command_window(&window)?;
        let current_epoch = state.webquota.route_table().current_epoch();
        let plan = state.webquota.wq_planner().consume_and_take(
            &state.approval_gate,
            &plan_id,
            &request_id,
            current_epoch,
        )?;

        let wq_secrets = ensure_webquota_secrets_in_state(state.inner()).map_err(|e| {
            crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Unavailable,
                &e.to_string(),
                false,
                "retry_later",
            )
        })?;

        match plan.action {
            crate::webquota::metrics::WqAction::Start
            | crate::webquota::metrics::WqAction::Connect => {
                let wq_cfg = state
                    .update_config(|cfg| {
                        cfg.webquota.enabled = true;
                        cfg.webquota.clone()
                    })
                    .map_err(|e| {
                        crate::webquota::client_tx::ferr(
                            crate::webquota::client_tx::FusionErrorCode::Unavailable,
                            &e.to_string(),
                            false,
                            "retry_later",
                        )
                    })?;
                let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
                state.webquota_remote.set_cloudflare_only(cf_only);
                let _ = state
                    .webquota
                    .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
                    .await;
            }
            crate::webquota::metrics::WqAction::Stop
            | crate::webquota::metrics::WqAction::Disconnect => {
                let wq_cfg = state
                    .update_config(|cfg| {
                        cfg.webquota.enabled = false;
                        cfg.webquota.clone()
                    })
                    .map_err(|e| {
                        crate::webquota::client_tx::ferr(
                            crate::webquota::client_tx::FusionErrorCode::Unavailable,
                            &e.to_string(),
                            false,
                            "retry_later",
                        )
                    })?;
                let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
                state.webquota_remote.set_cloudflare_only(cf_only);
                let _ = state.webquota.disable(&wq_cfg, tunnel_url.as_deref()).await;
            }
            crate::webquota::metrics::WqAction::Enable
            | crate::webquota::metrics::WqAction::Disable => {
                let enable_acc = matches!(plan.action, crate::webquota::metrics::WqAction::Enable);
                let wq_cfg = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .webquota
                    .clone();
                if state.webquota.effective_mode(&wq_cfg)
                    == crate::webquota::route::WebQuotaMode::Attached
                {
                    return Err(crate::webquota::client_tx::ferr(
                        crate::webquota::client_tx::FusionErrorCode::Denied,
                        "外部连接模式不支持启停外部账号",
                        false,
                        "check_mode",
                    ));
                }
                let mut succeeded_accounts = Vec::new();
                for acc in &plan.account_refs {
                    if state
                        .webquota
                        .toggle_gateway_account(acc, enable_acc, &wq_secrets.admin_token)
                        .await?
                    {
                        succeeded_accounts.push(acc.clone());
                    }
                }
                if !succeeded_accounts.is_empty() {
                    state
                        .try_update_config_if(|cfg| {
                            let mut dirty = false;
                            if enable_acc {
                                let before = cfg.webquota.disabled_accounts.len();
                                cfg.webquota
                                    .disabled_accounts
                                    .retain(|d| !succeeded_accounts.iter().any(|a| a == d));
                                dirty = cfg.webquota.disabled_accounts.len() != before;
                            } else {
                                for acc in &succeeded_accounts {
                                    if !cfg.webquota.disabled_accounts.iter().any(|d| d == acc) {
                                        cfg.webquota.disabled_accounts.push(acc.clone());
                                        dirty = true;
                                    }
                                }
                            }
                            Ok((dirty, ()))
                        })
                        .map_err(|e| {
                            crate::webquota::client_tx::ferr(
                                crate::webquota::client_tx::FusionErrorCode::Unavailable,
                                &e.to_string(),
                                false,
                                "retry_later",
                            )
                        })?;
                }
                state
                    .webquota
                    .refresh_metadata_if_due(&wq_secrets.local_key, &wq_secrets.admin_token)
                    .await;
            }
            crate::webquota::metrics::WqAction::Mount
            | crate::webquota::metrics::WqAction::Configure => {
                if let Some(ref preset) = plan.preset_ref {
                    if preset == "reuse_external" || preset == "managed_only" {
                        let reuse = preset == "reuse_external";
                        state
                            .update_config(|cfg| {
                                cfg.webquota.reuse_existing = reuse;
                            })
                            .map_err(|e| {
                                crate::webquota::client_tx::ferr(
                                    crate::webquota::client_tx::FusionErrorCode::Unavailable,
                                    &e.to_string(),
                                    false,
                                    "retry_later",
                                )
                            })?;
                    }
                }
            }
        }

        Ok(crate::webquota::metrics::WqPlanCoordinator::ok_result(
            state.webquota.route_table().current_epoch(),
        ))
    }

    #[tauri::command]
    pub fn wq_snapshot(
        window: tauri::WebviewWindow,
        state: State<'_, Arc<AppRuntimeState>>,
        instance: crate::webquota::metrics::InstanceRef,
    ) -> Result<crate::webquota::metrics::WebQuotaSnapshot, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::metrics::verify_dashboard_command_window(&window)?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        state
            .webquota
            .build_wq_snapshot(&wq_cfg, &instance.instance_id)
    }

    pub async fn wq_check(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        instance: crate::webquota::metrics::InstanceRef,
    ) -> Result<Vec<crate::webquota::health::WebQuotaCheckItem>, crate::webquota::client_tx::FusionError>
    {
        crate::webquota::metrics::verify_dashboard_command_window(&window)?;
        spawn_blocking_ipc(move || {
            let wq_cfg = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .webquota
                .clone();
            let kill_switched = state.approval_gate.is_kill_switched();
            let permission_epoch_valid = state.approval_gate.permission_epoch() > 0;
            let host_healthy = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()) > 0;
            state.webquota.run_wq_health_check(
                &wq_cfg,
                &instance.instance_id,
                host_healthy,
                kill_switched,
                permission_epoch_valid,
            )
        })
        .await
    }

    fn verify_env_shield_window_app_err(window: &tauri::WebviewWindow) -> Result<(), AppError> {
        crate::env_shield::verify_env_shield_command_window(window)
            .map_err(|e| AppError::Security(e.message))
    }

    pub async fn get_engine_versions_cmd(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::engines::EngineCenterSnapshot, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let data_dir = state.paths.as_ref().map(|p| p.root.clone());
        let logs_dir = state.paths.as_ref().map(|p| p.logs_dir.clone());
        let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
        Ok(crate::engines::inspect_engine_center(
            exe_dir.as_deref(),
            data_dir.as_deref(),
            logs_dir.as_deref(),
            is_portable,
        )
        .await)
    }

    pub async fn upgrade_engine_binary_cmd(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        engine_id: String,
    ) -> Result<crate::engines::EngineStatusItem, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let proxy_url = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            crate::tunnel::net_diag::resolve_proxy_url(&cfg.proxy_mode)
                .or_else(|| crate::tunnel::net_diag::resolve_proxy_url(&crate::config::ProxyMode::System))
        };
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let data_dir = state.paths.as_ref().map(|p| p.root.clone());
        let item = crate::engines::upgrade_engine_binary(
            &engine_id,
            exe_dir.as_deref(),
            data_dir.as_deref(),
            proxy_url.as_deref(),
        )
        .await?;
        state.log_vault.emit_log(
            "INFO",
            "engines",
            &format!(
                "upgraded {} -> {} (sha256_ok={})",
                item.id,
                item.installed_version.as_deref().unwrap_or(&item.pinned_version),
                item.sha256_verified
            ),
        );
        Ok(item)
    }

    pub fn dismiss_last_crash_cmd(
        window: tauri::WebviewWindow,
        state: State<'_, Arc<AppRuntimeState>>,
    ) -> Result<bool, AppError> {
        verify_env_shield_window_app_err(&window)?;
        if let Some(ref paths) = state.paths {
            crate::crash_guard::clear_last_crash(&paths.logs_dir)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub async fn export_diagnostic_bundle_cmd(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        net_diag_note: Option<String>,
    ) -> Result<crate::diagnostics::DiagnosticBundleExport, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let data_root = state
            .paths
            .as_ref()
            .map(|p| p.root.clone())
            .ok_or_else(|| AppError::Config("缺少数据目录，无法导出诊断包".into()))?;
        let logs_dir = state.paths.as_ref().map(|p| p.logs_dir.clone());
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let phase = state.tunnel_manager.state().phase_name().to_string();
        let logs = state.log_vault.recent_logs();
        let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
        let in_temp = crate::diagnostics::detect_running_in_temp();
        let engine_snap = crate::engines::inspect_engine_center(
            exe_dir.as_deref(),
            Some(data_root.as_path()),
            logs_dir.as_deref(),
            is_portable,
        )
        .await;
        crate::diagnostics::export_sanitized_diagnostic_bundle(
            &data_root,
            &phase,
            &format!("{:?}", cfg.tunnel_kind),
            &format!("{:?}", cfg.proxy_mode),
            port,
            is_portable,
            in_temp,
            &logs,
            net_diag_note.as_deref().unwrap_or(""),
            &engine_snap,
            true,
        )
    }

    pub async fn env_shield_snapshot(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::env_shield::EnvShieldSnapshotDto, crate::webquota::client_tx::FusionError>
    {
        crate::env_shield::verify_env_shield_command_window(&window)?;
        spawn_blocking_ipc(move || {
            let preferred_iface = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .env_shield
                .preferred_physical_iface
                .clone();
            let mut snap = state.env_shield.snapshot(preferred_iface.as_deref());
            let cached_rq = state.webquota.real_quota_governor().cached_snapshot();
            if !cached_rq.is_empty() {
                snap.real_quotas = Some(cached_rq);
            }
            Ok(snap)
        })
        .await
    }

    pub async fn env_shield_save_node_or_chain(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        req: crate::env_shield::SaveNodeChainReq,
    ) -> Result<crate::env_shield::EnvShieldSnapshotDto, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let (preferred_iface, enable_tun, download_proxy_url) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            let px = crate::tunnel::net_diag::resolve_proxy_url(&cfg.proxy_mode)
                .or_else(|| crate::tunnel::net_diag::resolve_proxy_url(&crate::config::ProxyMode::System));
            (
                cfg.env_shield.preferred_physical_iface.clone(),
                cfg.env_shield.mode == crate::config::EnvProxyMode::EnhancedTun,
                px,
            )
        };
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let data_dir = state.paths.as_ref().map(|p| p.root.clone());
        let mut snap = state
            .env_shield
            .apply_action(
                req,
                preferred_iface.as_deref(),
                enable_tun,
                exe_dir.as_deref(),
                data_dir.as_deref(),
                download_proxy_url.as_deref(),
            )
            .await?;
        let cached_rq = state.webquota.real_quota_governor().cached_snapshot();
        if !cached_rq.is_empty() {
            snap.real_quotas = Some(cached_rq);
        }
        Ok(snap)
    }

    pub fn env_shield_open_slot_capsule(
        window: tauri::WebviewWindow,
        state: State<'_, Arc<AppRuntimeState>>,
        slot_id_camel: Option<String>,
        slot_id_snake: Option<String>,
        kind: String,
    ) -> Result<crate::env_shield::CapsuleLaunchResultDto, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let slot_id = slot_id_camel
            .or(slot_id_snake)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::Config("请选择要打开的账号沙盒槽位".into()))?;
        state.env_shield.open_slot_capsule(&slot_id, &kind)
    }

    pub async fn env_shield_run_check(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
        target: String,
        target_country_camel: Option<String>,
        target_country_snake: Option<String>,
    ) -> Result<Vec<crate::env_shield::diagnostic::EnvCheckItem>, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let target_country = target_country_camel
            .or(target_country_snake)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "US".to_string());
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let data_dir = state.paths.as_ref().map(|p| p.root.clone());
        state
            .env_shield
            .run_diagnostic_check(
                &target,
                &target_country,
                exe_dir.as_deref(),
                data_dir.as_deref(),
            )
            .await
    }

    pub async fn webquota_refresh_real_quota(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
    ) -> Result<Vec<crate::webquota::real_quota::AccountRealQuota>, AppError> {
        verify_env_shield_window_app_err(&window)?;
        let panel_visible = window.is_visible().unwrap_or(true);
        let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        state
            .webquota
            .refresh_real_quota_if_allowed(&wq_cfg, &wq_secrets.admin_token, panel_visible)
            .await
            .map_err(AppError::State)
    }

    #[cfg(all(windows, feature = "fusion-p1"))]
    #[tauri::command]
    pub fn cage_candidate(
        window: tauri::WebviewWindow,
    ) -> Result<bool, crate::webquota::client_tx::FusionError> {
        crate::monitor::cage::verify_cage_command_window(&window)?;
        Ok(crate::monitor::cage::has_cage_candidate())
    }

    #[cfg(all(windows, feature = "fusion-p1"))]
    pub async fn cage_status_once(
        window: tauri::WebviewWindow,
        state: Arc<AppRuntimeState>,
    ) -> Result<crate::monitor::cage::CageView, crate::webquota::client_tx::FusionError> {
        crate::monitor::cage::verify_cage_command_window(&window)?;
        let st = Arc::clone(state.inner());
        tokio::task::spawn_blocking(move || {
            crate::monitor::cage::query_cage_status_once(&st.cage_coordinator)
        })
        .await
        .map_err(|_| {
            crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Unavailable,
                "读取本机状态任务异常终止",
                true,
                "retry_later",
            )
        })?
    }
}

struct LingoNativeBackend {
    app: Option<AppHandle>,
    state: Arc<AppRuntimeState>,
}

impl LingoNativeBackend {
    fn new(app: Option<AppHandle>, state: Arc<AppRuntimeState>) -> Self {
        Self { app, state }
    }
}

impl NativeControlBackend for LingoNativeBackend {
    fn dashboard_data(&self) -> serde_json::Value {
        let notes: Vec<serde_json::Value> = self
            .state
            .owner_notes
            .list_recent(20)
            .iter()
            .map(crate::native_host::owner_note_item_to_json)
            .collect();
        let tunnel = self.state.tunnel_manager.state();
        let active_ws = self.state.active_workspace();
        let ws_id = active_ws.workspace_id.clone();
        let ws_ro = active_ws.read_only;
        let ws_name = active_ws
            .path_guard
            .canonical_root()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        let tok_snap = self.state.token_stats.snapshot();
        serde_json::json!({
            "pendingCount": self.state.approval_gate.pending_count(),
            "killSwitched": self.state.approval_gate.is_kill_switched(),
            "workspace": {
                "id": ws_id,
                "name": ws_name,
                "readOnly": ws_ro,
            },
            "tunnel": {
                "phase": tunnel.phase_name(),
                "publicUrl": tunnel.public_url(),
            },
            "todayTokens": tok_snap.today.total_tokens,
            "ownerNotes": notes,
        })
    }

    fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
        self.state.approval_gate.list_pending_requests()
    }

    fn is_hard_redline_request(&self, req: &ApprovalRequest) -> bool {
        ApprovalGate::is_hard_redline_request(req)
    }

    fn resolve_approval_decision(&self, id: &str, approved: bool) -> bool {
        let ok = self
            .state
            .approval_gate
            .resolve_with_prefix(id, approved, false, false, None, None);
        if ok {
            if let Some(ref app) = self.app {
                if let Some(next_req) = self.state.approval_gate.next_pending_request() {
                    let payload = approval_payload_from_request(&next_req);
                    let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
                } else if let Some(win) = app.get_webview_window("approve") {
                    let _ = win.destroy();
                }
                emit_ball_state(app, &self.state, "");
            }
        }
        ok
    }

    fn stop_call(&self, id: &str) -> Result<bool, String> {
        let ws_id = self.state.active_workspace_id();
        self.state
            .jobs
            .kill_job(&ws_id, id)
            .map_err(|e| e.to_string())
    }

    fn enqueue_note(
        &self,
        client_tag: Option<&str>,
        text: String,
        mode: &str,
        from: &str,
    ) -> serde_json::Value {
        let item = self.state.owner_notes.enqueue(client_tag, text, mode, from);
        crate::native_host::owner_note_item_to_json(&item)
    }

    fn cancel_note(&self, id: &str) -> bool {
        self.state.owner_notes.cancel(id)
    }

    fn sync_webquota_session(
        &self,
        payload: crate::webquota::session::WebQuotaSessionPayload,
    ) -> Result<serde_json::Value, String> {
        let payload = if self.state.env_shield.is_enabled() {
            let observed_tier: crate::env_shield::slots::ShieldTierGroup = self
                .state
                .webquota
                .observed_tier_for_label(&payload.label)
                .into();
            self.state
                .env_shield
                .verify_gemini_web_session_sync(payload, observed_tier)?
        } else {
            crate::webquota::session::sanitize_session_payload(payload)?
        };

        let disabled = self
            .state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .disabled_accounts
            .clone();
        let admin_token = self
            .state
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .webquota_admin_token
            .clone()
            .unwrap_or_default();
        let webquota = Arc::clone(&self.state.webquota);
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("创建同步运行时失败: {}", e))?;
            rt.block_on(webquota.sync_session(payload, &disabled, &admin_token))
        });
        handle
            .join()
            .map_err(|_| "网页额度会话同步线程异常退出".to_string())?
    }
}

pub fn run() {
    if std::env::args().any(|a| a == "--signal-exit") {
        let _ = crate::graceful_exit::signal_named_exit_event(
            crate::graceful_exit::GRACEFUL_EXIT_EVENT_NAME,
        );
        return;
    }

    let paths = match AppDataPaths::resolve_current() {
        Ok(p) => {
            p.apply_webview2_env();
            p
        }
        Err(e) => {
            crate::platform::show_fatal_error(
                "智枢 试验版启动失败",
                &format!("无法定位程序或数据目录：{}\n请将其解压到非系统保护的普通文件夹（例如桌面）后重试。", e),
            );
            return;
        }
    };

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            open_or_focus_main_panel(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        use std::str::FromStr;
                        use tauri_plugin_global_shortcut::Shortcut;
                        if let Some(state) = app.try_state::<Arc<AppRuntimeState>>() {
                            let (kill_str, toggle_str) = {
                                let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                                (
                                    cfg.kill_switch_shortcut.clone(),
                                    cfg.toggle_panel_shortcut.clone(),
                                )
                            };
                            let is_kill = Shortcut::from_str(&kill_str)
                                .map(|s| s == *shortcut)
                                .unwrap_or(false);
                            if is_kill {
                                trigger_kill_switch_ui(app, state.inner());
                                return;
                            }
                            let is_toggle = Shortcut::from_str(&toggle_str)
                                .map(|s| s == *shortcut)
                                .unwrap_or(false);
                            if is_toggle {
                                toggle_main_panel(app);
                            }
                        }
                    }
                })
                .build(),
        )
        .invoke_handler({
            trait IntoIpcErr {
                fn into_ipc_err(self) -> tauri::ipc::InvokeError;
            }
            impl IntoIpcErr for AppError {
                #[inline(never)]
                fn into_ipc_err(self) -> tauri::ipc::InvokeError {
                    self.into()
                }
            }
            impl IntoIpcErr for String {
                #[inline(never)]
                fn into_ipc_err(self) -> tauri::ipc::InvokeError {
                    self.into()
                }
            }
            impl IntoIpcErr for crate::webquota::client_tx::FusionError {
                #[inline(never)]
                fn into_ipc_err(self) -> tauri::ipc::InvokeError {
                    self.into()
                }
            }
            #[inline(never)]
            fn ipc_body<T: tauri::ipc::IpcResponse>(
                v: T,
            ) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
                v.body().map_err(Into::into)
            }
            #[inline(always)]
            fn ipc_finish<T: tauri::ipc::IpcResponse, E: IntoIpcErr>(
                res: Result<T, E>,
            ) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
                match res {
                    Ok(v) => ipc_body(v),
                    Err(e) => Err(e.into_ipc_err()),
                }
            }
            #[inline(never)]
            fn respond_async_boxed(
                resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
                fut: std::pin::Pin<Box<dyn std::future::Future<Output = Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>> + Send>>,
            ) {
                resolver.respond_async_serialized(fut);
            }
            #[inline(never)]
            fn respond_sync_boxed(
                resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
                res: Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>,
            ) {
                resolver.respond(res);
            }
            #[inline(never)]
            fn cmd_err_key(key: &'static str) -> tauri::ipc::InvokeError {
                tauri::ipc::InvokeError::from(key)
            }
            #[inline(never)]
            fn cmd_state<'a>(
                message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
            ) -> Result<tauri::State<'a, Arc<AppRuntimeState>>, tauri::ipc::InvokeError> {
                message
                    .webview_ref()
                    .try_state()
                    .ok_or_else(|| cmd_err_key("state"))
            }
            #[inline(never)]
            fn cmd_state_arc(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
            ) -> Result<Arc<AppRuntimeState>, tauri::ipc::InvokeError> {
                cmd_state(message).map(|s| Arc::clone(s.inner()))
            }
            #[inline(never)]
            fn cmd_app(message: &tauri::ipc::InvokeMessage<tauri::Wry>) -> AppHandle {
                message.webview().app_handle().clone()
            }
            #[inline(never)]
            fn cmd_win(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
            ) -> Result<tauri::WebviewWindow, tauri::ipc::InvokeError> {
                let empty_acl = None;
                tauri::ipc::CommandArg::from_command(tauri::ipc::CommandItem {
                    plugin: None,
                    name: "",
                    key: "window",
                    message,
                    acl: &empty_acl,
                })
            }
            #[inline(never)]
            fn cmd_json_val<'a>(
                message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<&'a serde_json::Value, tauri::ipc::InvokeError> {
                match message.payload() {
                    tauri::ipc::InvokeBody::Json(v) => {
                        Ok(v.get(key).unwrap_or(&serde_json::Value::Null))
                    }
                    tauri::ipc::InvokeBody::Raw(_) => {
                        Err(tauri::ipc::InvokeError::from("expected json payload"))
                    }
                }
            }
            #[inline(never)]
            fn cmd_de_err(e: serde_json::Error) -> tauri::ipc::InvokeError {
                tauri::ipc::InvokeError::from_error(e)
            }
            #[inline(never)]
            fn cmd_json_bytes(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<Vec<u8>, tauri::ipc::InvokeError> {
                serde_json::to_vec(cmd_json_val(message, key)?).map_err(cmd_de_err)
            }
            fn cmd_arg<T: serde::de::DeserializeOwned>(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<T, tauri::ipc::InvokeError> {
                serde_json::from_slice(&cmd_json_bytes(message, key)?).map_err(cmd_de_err)
            }
            #[inline(never)]
            fn cmd_str(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<String, tauri::ipc::InvokeError> {
                cmd_json_val(message, key)?
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| cmd_err_key(key))
            }
            #[inline(never)]
            fn cmd_ostr(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<Option<String>, tauri::ipc::InvokeError> {
                match cmd_json_val(message, key)? {
                    serde_json::Value::Null => Ok(None),
                    serde_json::Value::String(s) => Ok(Some(s.clone())),
                    _ => Err(cmd_err_key(key)),
                }
            }
            #[inline(never)]
            fn cmd_bool(
                message: &tauri::ipc::InvokeMessage<tauri::Wry>,
                key: &'static str,
            ) -> Result<bool, tauri::ipc::InvokeError> {
                cmd_json_val(message, key)?
                    .as_bool()
                    .ok_or_else(|| cmd_err_key(key))
            }
            macro_rules! cmd_val_expr {
                ($msg:ident, $cmd:literal, s) => { cmd_state(&$msg)? };
                ($msg:ident, $cmd:literal, a) => { cmd_app(&$msg) };
                ($msg:ident, $cmd:literal, w) => { cmd_win(&$msg)? };
                ($msg:ident, $cmd:literal, (jstr $k:literal)) => { cmd_str(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (jostr $k:literal)) => { cmd_ostr(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (jbool $k:literal)) => { cmd_bool(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (j $k:literal)) => { cmd_arg(&$msg, $k)? };
            }
            macro_rules! sync_arm {
                ($invoke:ident, $cmd:literal, res, $func:path $(, $arg:tt)*) => {{
                    #[allow(unused_variables)]
                    let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
                    let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
                        let res = $func($(cmd_val_expr!(message, $cmd, $arg),)*);
                        ipc_finish(res)
                    })();
                    respond_sync_boxed(resolver, out);
                    return true;
                }};
                ($invoke:ident, $cmd:literal, val, $func:path $(, $arg:tt)*) => {{
                    #[allow(unused_variables)]
                    let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
                    let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
                        let v = $func($(cmd_val_expr!(message, $cmd, $arg),)*);
                        ipc_body(v)
                    })();
                    respond_sync_boxed(resolver, out);
                    return true;
                }};
            }
            macro_rules! cmd_async_expr {
                ($msg:ident, $cmd:literal, s) => { cmd_state_arc(&$msg)? };
                ($msg:ident, $cmd:literal, a) => { cmd_app(&$msg) };
                ($msg:ident, $cmd:literal, w) => { cmd_win(&$msg)? };
                ($msg:ident, $cmd:literal, (jstr $k:literal)) => { cmd_str(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (jostr $k:literal)) => { cmd_ostr(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (jbool $k:literal)) => { cmd_bool(&$msg, $k)? };
                ($msg:ident, $cmd:literal, (j $k:literal)) => { cmd_arg(&$msg, $k)? };
            }
            macro_rules! async_arm {
                ($invoke:ident, $cmd:literal, $func:path $(, $arg:tt)*) => {{
                    #[allow(unused_variables)]
                    let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
                    match (|| -> Result<_, tauri::ipc::InvokeError> {
                        Ok($func($(cmd_async_expr!(message, $cmd, $arg),)*))
                    })() {
                        Ok(fut) => respond_async_boxed(
                            resolver,
                            Box::pin(async move { ipc_finish(fut.await) }),
                        ),
                        Err(err) => respond_sync_boxed(resolver, Err(err)),
                    }
                    return true;
                }};
            }
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| -> bool {
                match invoke.message.command() {
                    "get_app_state" => sync_arm!(invoke, "get_app_state", val, commands::get_app_state, s),
                    "toggle_workspace_readonly" => sync_arm!(invoke, "toggle_workspace_readonly", res, commands::toggle_workspace_readonly, a, s, (jbool "readOnly")),
                    "release_kill_switch" => sync_arm!(invoke, "release_kill_switch", val, commands::release_kill_switch, a, s),
                    "save_settings" => sync_arm!(invoke, "save_settings", res, commands::save_settings, a, s, (j "payload")),
                    "start_oauth_pairing" => sync_arm!(invoke, "start_oauth_pairing", val, commands::start_oauth_pairing, s, (j "ttlSecs")),
                    "revoke_oauth_client" => sync_arm!(invoke, "revoke_oauth_client", val, commands::revoke_oauth_client, s, (jstr "clientId")),
                    "get_pending_approval" => sync_arm!(invoke, "get_pending_approval", val, commands::get_pending_approval, s),
                    "clear_ball_custom_skin" => sync_arm!(invoke, "clear_ball_custom_skin", val, commands::clear_ball_custom_skin, a),
                    "set_ball_custom_skin" => sync_arm!(invoke, "set_ball_custom_skin", res, commands::set_ball_custom_skin, a, (jstr "dataUrl")),
                    "resolve_approval" => sync_arm!(invoke, "resolve_approval", res, commands::resolve_approval, a, s, (jstr "id"), (jbool "approved"), (jbool "rememberSession"), (jostr "editedCommand"), (j "trustWorkspace"), (jostr "allowSimilarPrefix"), (jostr "grantMode")),
                    "set_workspace_trust" => sync_arm!(invoke, "set_workspace_trust", res, commands::set_workspace_trust, a, s, (jbool "trusted")),
                    "set_workspace_full_auto" => sync_arm!(invoke, "set_workspace_full_auto", res, commands::set_workspace_full_auto, a, s, (jbool "enabled"), (jostr "workspaceId")),
                    "focus_approval_window" => sync_arm!(invoke, "focus_approval_window", val, commands::focus_approval_window, a, s),
                    "undo_checkpoint" => async_arm!(invoke, "undo_checkpoint", commands::undo_checkpoint, s, (jostr "checkpointId"), (j "recentMinutes")),
                    "set_ball_stealth_options" => sync_arm!(invoke, "set_ball_stealth_options", res, commands::set_ball_stealth_options, a, s, (j "stealth")),
                    "begin_ball_drag" => sync_arm!(invoke, "begin_ball_drag", res, commands::begin_ball_drag, a, s),
                    "update_ball_drag" => sync_arm!(invoke, "update_ball_drag", res, commands::update_ball_drag, a, (j "dx"), (j "dy")),
                    "end_ball_drag" => sync_arm!(invoke, "end_ball_drag", res, commands::end_ball_drag, a, s),
                    "show_ball_context_menu" => sync_arm!(invoke, "show_ball_context_menu", res, commands::show_ball_context_menu, a, s),
                    "remove_workspace_folder" => sync_arm!(invoke, "remove_workspace_folder", res, commands::remove_workspace_folder, a, s, (j "path")),
                    "open_path_in_explorer" => sync_arm!(invoke, "open_path_in_explorer", res, commands::open_path_in_explorer, a, s, (jstr "target")),
                    "reset_mcp_token" => sync_arm!(invoke, "reset_mcp_token", res, commands::reset_mcp_token, a, s),
                    "get_recent_logs" => sync_arm!(invoke, "get_recent_logs", val, commands::get_recent_logs, s),
                    "get_autostart" => sync_arm!(invoke, "get_autostart", val, commands::get_autostart, a),
                    "set_autostart" => sync_arm!(invoke, "set_autostart", res, commands::set_autostart, a, (jbool "enabled")),
                    "get_token_stats" => sync_arm!(invoke, "get_token_stats", val, commands::get_token_stats, s),
                    "get_workspace_rules" => sync_arm!(invoke, "get_workspace_rules", res, commands::get_workspace_rules, s),
                    "save_workspace_rules" => sync_arm!(invoke, "save_workspace_rules", res, commands::save_workspace_rules, s, (jstr "ignore_text"), (jstr "rules_text")),
                    "quit_app" => sync_arm!(invoke, "quit_app", val, commands::quit_app, a),
                    "get_monitor_snapshot" => sync_arm!(invoke, "get_monitor_snapshot", val, commands::get_monitor_snapshot, s),
                    "set_window_behavior" => sync_arm!(invoke, "set_window_behavior", res, commands::set_window_behavior, a, s, (j "behavior")),
                    "update_appearance" => sync_arm!(invoke, "update_appearance", res, commands::update_appearance, a, s, (j "appearance")),
                    "update_monitor_config" => sync_arm!(invoke, "update_monitor_config", res, commands::update_monitor_config, a, s, (j "patch")),
                    "set_toggle_shortcut" => sync_arm!(invoke, "set_toggle_shortcut", res, commands::set_toggle_shortcut, a, s, (jstr "shortcut")),
                    "set_edge_dock" => sync_arm!(invoke, "set_edge_dock", res, commands::set_edge_dock, a, s, (jbool "enabled"), (jostr "side")),
                    "set_auto_reconnect_tunnel" => sync_arm!(invoke, "set_auto_reconnect_tunnel", res, commands::set_auto_reconnect_tunnel, s, (jbool "enabled")),
                    "open_dashboard_window" => sync_arm!(invoke, "open_dashboard_window", res, commands::open_dashboard_window, a, (jostr "initialTab"), (jostr "modelHint")),
                    "close_dashboard_window" => sync_arm!(invoke, "close_dashboard_window", res, commands::close_dashboard_window, a),
                    "list_fingerprint_baselines" => async_arm!(invoke, "list_fingerprint_baselines", commands::list_fingerprint_baselines, s),
                    "save_fingerprint_baseline" => async_arm!(invoke, "save_fingerprint_baseline", commands::save_fingerprint_baseline, s, (jstr "name"), (j "report")),
                    "delete_fingerprint_baseline" => async_arm!(invoke, "delete_fingerprint_baseline", commands::delete_fingerprint_baseline, s, (jstr "baselineId")),
                    "list_saved_relays" => sync_arm!(invoke, "list_saved_relays", val, commands::list_saved_relays, s),
                    "save_relay_station" => sync_arm!(invoke, "save_relay_station", res, commands::save_relay_station, s, (jostr "id"), (jstr "name"), (jostr "protocol"), (jstr "baseUrl"), (jostr "apiKey"), (jostr "defaultModel")),
                    "delete_saved_relay" => sync_arm!(invoke, "delete_saved_relay", res, commands::delete_saved_relay, s, (jstr "id")),
                    "record_saved_relay_result" => sync_arm!(invoke, "record_saved_relay_result", res, commands::record_saved_relay_result, s, (jstr "id"), (jstr "verdict"), (j "score"), (jstr "model")),
                    "rollback_session" => async_arm!(invoke, "rollback_session", commands::rollback_session, s, (j "checkpointIds")),
                    "get_bridge_quiz_prompt" => sync_arm!(invoke, "get_bridge_quiz_prompt", val, commands::get_bridge_quiz_prompt, s, (jostr "targetName")),
                    "get_ball_menu_state" => sync_arm!(invoke, "get_ball_menu_state", val, commands::get_ball_menu_state, s),
                    "run_ball_menu_action" => sync_arm!(invoke, "run_ball_menu_action", res, commands::run_ball_menu_action, a, s, (jstr "action")),
                    "save_hub_services" => sync_arm!(invoke, "save_hub_services", res, commands::save_hub_services, s, (j "services")),
                    "generate_qr_svg_cmd" => sync_arm!(invoke, "generate_qr_svg_cmd", res, commands::generate_qr_svg_cmd, (jstr "content")),
                    "copy_text_clipboard" => sync_arm!(invoke, "copy_text_clipboard", res, commands::copy_text_clipboard, (jstr "text")),
                    "open_external_url" => sync_arm!(invoke, "open_external_url", res, commands::open_external_url, a, (jstr "url")),
                    "list_recent_checkpoints" => sync_arm!(invoke, "list_recent_checkpoints", val, commands::list_recent_checkpoints, s, (j "limit")),
                    "copy_portable_to_desktop_cmd" => async_arm!(invoke, "copy_portable_to_desktop_cmd", commands::copy_portable_to_desktop_cmd, s),
                    "export_redacted_diagnostics_cmd" => async_arm!(invoke, "export_redacted_diagnostics_cmd", commands::export_redacted_diagnostics_cmd, s, (jostr "netDiagNote")),
                    "get_remote_config_state" => sync_arm!(invoke, "get_remote_config_state", val, commands::get_remote_config_state, s),
                    "get_background_image" => sync_arm!(invoke, "get_background_image", res, commands::get_background_image, s),
                    "set_background_image" => sync_arm!(invoke, "set_background_image", res, commands::set_background_image, a, s, (jostr "dataUrl")),
                    "revoke_command_prefix" => sync_arm!(invoke, "revoke_command_prefix", res, commands::revoke_command_prefix, a, s, (jstr "workspaceId"), (jstr "prefix")),
                    "show_main_panel" => sync_arm!(invoke, "show_main_panel", val, commands::show_main_panel, a),
                    "get_gemini_bridge_status" => sync_arm!(invoke, "get_gemini_bridge_status", val, commands::get_gemini_bridge_status, s),
                    "issue_gemini_path_token" => sync_arm!(invoke, "issue_gemini_path_token", res, commands::issue_gemini_path_token, s),
                    "revoke_gemini_path_token" => sync_arm!(invoke, "revoke_gemini_path_token", val, commands::revoke_gemini_path_token, s),
                    "register_gemini_extension_host" => sync_arm!(invoke, "register_gemini_extension_host", res, commands::register_gemini_extension_host, (jstr "browser"), (jstr "extensionId")),
                    "open_gemini_extension_folder" => sync_arm!(invoke, "open_gemini_extension_folder", res, commands::open_gemini_extension_folder),
                    "list_owner_notes" => sync_arm!(invoke, "list_owner_notes", val, commands::list_owner_notes, s),
                    "cancel_owner_note" => sync_arm!(invoke, "cancel_owner_note", val, commands::cancel_owner_note, s, (jstr "id")),
                    "enqueue_owner_note" => sync_arm!(invoke, "enqueue_owner_note", res, commands::enqueue_owner_note, s, (jostr "clientTag"), (jstr "message"), (jostr "mode")),
                    "webquota_copy_key" => sync_arm!(invoke, "webquota_copy_key", res, commands::webquota_copy_key, s, (jstr "kind")),
                    "webquota_copy_remote_url" => sync_arm!(invoke, "webquota_copy_remote_url", res, commands::webquota_copy_remote_url, s),
                    "webquota_rotate_key" => sync_arm!(invoke, "webquota_rotate_key", res, commands::webquota_rotate_key, s, (jstr "kind")),
                    "webquota_set_remote" => sync_arm!(invoke, "webquota_set_remote", res, commands::webquota_set_remote, s, (jbool "enabled")),
                    "client_preview" => async_arm!(invoke, "client_preview", commands::client_preview, w, s, (j "target"), (j "action"), (jostr "routeRef")),
                    "client_commit" => async_arm!(invoke, "client_commit", commands::client_commit, w, s, (jstr "planId"), (jstr "requestId")),
                    "wq_plan" => sync_arm!(invoke, "wq_plan", res, commands::wq_plan, w, s, (j "instance"), (j "action"), (j "accountRefs"), (jostr "componentRef"), (jostr "presetRef")),
                    "wq_snapshot" => sync_arm!(invoke, "wq_snapshot", res, commands::wq_snapshot, w, s, (j "instance")),
                    "wq_check" => async_arm!(invoke, "wq_check", commands::wq_check, w, s, (j "instance")),
                    "webquota_preview_revert_antigravity" => async_arm!(invoke, "webquota_preview_revert_antigravity", commands::webquota_preview_revert_antigravity, w, s, (jstr "target")),
                    "env_shield_snapshot" => async_arm!(invoke, "env_shield_snapshot", commands::env_shield_snapshot, w, s),
                    "dismiss_last_crash_cmd" => sync_arm!(invoke, "dismiss_last_crash_cmd", res, commands::dismiss_last_crash_cmd, w, s),
                    "env_shield_open_slot_capsule" => sync_arm!(invoke, "env_shield_open_slot_capsule", res, commands::env_shield_open_slot_capsule, w, s, (jostr "slotId"), (jostr "slot_id"), (jstr "kind")),
                    #[cfg(all(windows, feature = "fusion-p1"))] "cage_candidate" => sync_arm!(invoke, "cage_candidate", res, commands::cage_candidate, w),
                    "switch_workspace" => async_arm!(invoke, "switch_workspace", commands::switch_workspace, a, s, (jstr "newRoot"), (jbool "terminateOldJobs")),
                    "trigger_kill_switch" => async_arm!(invoke, "trigger_kill_switch", commands::trigger_kill_switch, a, s),
                    "start_tunnel" => async_arm!(invoke, "start_tunnel", commands::start_tunnel, a, s, (j "kind")),
                    "stop_tunnel" => async_arm!(invoke, "stop_tunnel", commands::stop_tunnel, a, s),
                    "run_net_diag" => async_arm!(invoke, "run_net_diag", commands::run_net_diag, s),
                    "pick_shortcut_target" => async_arm!(invoke, "pick_shortcut_target", commands::pick_shortcut_target, a, (jstr "mode")),
                    "expand_ball_window" => async_arm!(invoke, "expand_ball_window", commands::expand_ball_window, a, s, (jbool "expanded"), (j "togglePanel")),
                    "add_workspace_folder" => async_arm!(invoke, "add_workspace_folder", commands::add_workspace_folder, a, s),
                    "workspace_checks" => async_arm!(invoke, "workspace_checks", commands::workspace_checks, s),
                    "pick_workspace_folder" => async_arm!(invoke, "pick_workspace_folder", commands::pick_workspace_folder, a, s),
                    "apply_legacy_import" => async_arm!(invoke, "apply_legacy_import", commands::apply_legacy_import, a, s, (jostr "legacyPath")),
                    "refresh_monitor_usage" => async_arm!(invoke, "refresh_monitor_usage", commands::refresh_monitor_usage, a, s, (j "force")),
                    "clear_tokscale_cache" => async_arm!(invoke, "clear_tokscale_cache", commands::clear_tokscale_cache, a, s),
                    "set_monitor_fast_scan_mode" => async_arm!(invoke, "set_monitor_fast_scan_mode", commands::set_monitor_fast_scan_mode, a, s, (jbool "enabled")),
                    "mute_limit_provider" => async_arm!(invoke, "mute_limit_provider", commands::mute_limit_provider, a, s, (jstr "providerId"), (jbool "muted")),
                    "refresh_limits" => async_arm!(invoke, "refresh_limits", commands::refresh_limits, a, s, (jostr "providerId")),
                    "set_limit_credential" => async_arm!(invoke, "set_limit_credential", commands::set_limit_credential, a, s, (jstr "providerId"), (jstr "secret"), (jostr "baseUrl")),
                    "discover_fingerprint_endpoints" => async_arm!(invoke, "discover_fingerprint_endpoints", commands::discover_fingerprint_endpoints),
                    "list_fingerprint_models" => async_arm!(invoke, "list_fingerprint_models", commands::list_fingerprint_models, s, (j "request")),
                    "run_model_fingerprint" => async_arm!(invoke, "run_model_fingerprint", commands::run_model_fingerprint, s, (j "request")),
                    "run_model_speed_test" => async_arm!(invoke, "run_model_speed_test", commands::run_model_speed_test, s, (j "req")),
                    "check_fingerprint_endpoints_health" => async_arm!(invoke, "check_fingerprint_endpoints_health", commands::check_fingerprint_endpoints_health, s, (j "force")),
                    "get_activity_sessions" => async_arm!(invoke, "get_activity_sessions", commands::get_activity_sessions, s, (j "limit")),
                    "export_usage_report" => async_arm!(invoke, "export_usage_report", commands::export_usage_report, a, s, (jstr "format"), (j "period")),
                    "get_bridge_peers" => async_arm!(invoke, "get_bridge_peers", commands::get_bridge_peers, s),
                    "evaluate_bridge_quiz" => async_arm!(invoke, "evaluate_bridge_quiz", commands::evaluate_bridge_quiz, a, s, (jstr "peerName"), (jstr "rawAnswer")),
                    "list_bridge_quiz_reports" => async_arm!(invoke, "list_bridge_quiz_reports", commands::list_bridge_quiz_reports, s),
                    "get_hub_snapshot" => async_arm!(invoke, "get_hub_snapshot", commands::get_hub_snapshot, s, (j "force")),
                    "hub_service_action" => async_arm!(invoke, "hub_service_action", commands::hub_service_action, a, s, (jstr "serviceId"), (jstr "action")),
                    "hub_helper_action" => async_arm!(invoke, "hub_helper_action", commands::hub_helper_action, a, s, (jstr "action")),
                    "hub_adb_connect" => async_arm!(invoke, "hub_adb_connect", commands::hub_adb_connect, s, (jstr "addr"), (jostr "pairCode")),
                    "hub_adb_usb_to_wireless" => async_arm!(invoke, "hub_adb_usb_to_wireless", commands::hub_adb_usb_to_wireless, s),
                    "hub_start_lan_gate" => async_arm!(invoke, "hub_start_lan_gate", commands::hub_start_lan_gate, s, (jstr "serviceId")),
                    "hub_stop_lan_gate" => async_arm!(invoke, "hub_stop_lan_gate", commands::hub_stop_lan_gate, s, (jstr "serviceId")),
                    "hub_probe_url" => async_arm!(invoke, "hub_probe_url", commands::hub_probe_url, s, (jstr "url")),
                    "hub_one_click_connect" => async_arm!(invoke, "hub_one_click_connect", commands::hub_one_click_connect, s, (jstr "serviceId"), (j "preferPublic")),
                    "check_app_update_cmd" => async_arm!(invoke, "check_app_update_cmd", commands::check_app_update_cmd, a, s),
                    "refresh_remote_config" => async_arm!(invoke, "refresh_remote_config", commands::refresh_remote_config, a, s),
                    "get_away_readiness_env" => async_arm!(invoke, "get_away_readiness_env", commands::get_away_readiness_env, s),
                    "get_pinky_status" => async_arm!(invoke, "get_pinky_status", commands::get_pinky_status, s),
                    "set_pinky_bridge_enabled" => async_arm!(invoke, "set_pinky_bridge_enabled", commands::set_pinky_bridge_enabled, s, (jbool "enabled")),
                    "save_pinky_agent_token" => async_arm!(invoke, "save_pinky_agent_token", commands::save_pinky_agent_token, s, (jstr "token")),
                    "launch_pinky_app" => async_arm!(invoke, "launch_pinky_app", commands::launch_pinky_app),
                    "get_webquota_status" => async_arm!(invoke, "get_webquota_status", commands::get_webquota_status, s),
                    "webquota_enable" => async_arm!(invoke, "webquota_enable", commands::webquota_enable, s, (jbool "enabled")),
                    "webquota_test_prompt" => async_arm!(invoke, "webquota_test_prompt", commands::webquota_test_prompt, s),
                    "webquota_connect_antigravity" => async_arm!(invoke, "webquota_connect_antigravity", commands::webquota_connect_antigravity, w, a, s, (jstr "target")),
                    "webquota_revert_antigravity" => async_arm!(invoke, "webquota_revert_antigravity", commands::webquota_revert_antigravity, w, a, s, (jstr "target"), (j "confirmConflicts"), (jostr "expectedSnapshotToken")),
                    "webquota_restore_legacy_backup" => async_arm!(invoke, "webquota_restore_legacy_backup", commands::webquota_restore_legacy_backup, w, a, s, (jstr "target")),
                    "wq_request_approval" => async_arm!(invoke, "wq_request_approval", commands::wq_request_approval, w, a, s, (jstr "planId")),
                    "client_request_approval" => async_arm!(invoke, "client_request_approval", commands::client_request_approval, w, a, s, (jstr "planId")),
                    "wq_apply" => async_arm!(invoke, "wq_apply", commands::wq_apply, w, s, (jstr "planId"), (jstr "requestId")),
                    "env_shield_save_node_or_chain" => async_arm!(invoke, "env_shield_save_node_or_chain", commands::env_shield_save_node_or_chain, w, s, (j "req")),
                    "env_shield_run_check" => async_arm!(invoke, "env_shield_run_check", commands::env_shield_run_check, w, s, (jstr "target"), (jostr "targetCountry"), (jostr "target_country")),
                    "webquota_refresh_real_quota" => async_arm!(invoke, "webquota_refresh_real_quota", commands::webquota_refresh_real_quota, w, s),
                    "get_engine_versions_cmd" => async_arm!(invoke, "get_engine_versions_cmd", commands::get_engine_versions_cmd, w, s),
                    "upgrade_engine_binary_cmd" => async_arm!(invoke, "upgrade_engine_binary_cmd", commands::upgrade_engine_binary_cmd, w, s, (jstr "engineId")),
                    "export_diagnostic_bundle_cmd" => async_arm!(invoke, "export_diagnostic_bundle_cmd", commands::export_diagnostic_bundle_cmd, w, s, (jostr "netDiagNote")),
                    #[cfg(all(windows, feature = "fusion-p1"))] "cage_status_once" => async_arm!(invoke, "cage_status_once", commands::cage_status_once, w, s),
                    _ => false,
                }
            }
        })
        .on_menu_event(|app, event| {
            handle_menu_action(app, event.id.as_ref());
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) if window.label() == "main" => {
                let app = window.app_handle();
                if let (Some(st), Some(main_win)) = (
                    app.try_state::<Arc<AppRuntimeState>>(),
                    app.get_webview_window("main"),
                ) {
                    if let Some(bounds) = crate::platform::capture_window_bounds(&main_win) {
                        let changed = st
                            .config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .panel_bounds
                            != Some(bounds);
                        if changed {
                            let now_ms = crate::monitor::limits::now_unix_ms();
                            let prev = PANEL_BOUNDS_LAST_SAVED_MS.load(Ordering::Relaxed);
                            if now_ms.saturating_sub(prev) >= 500
                                && PANEL_BOUNDS_LAST_SAVED_MS
                                    .compare_exchange(
                                        prev,
                                        now_ms,
                                        Ordering::SeqCst,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                if let Err(err) = st.update_config(|cfg| {
                                    cfg.panel_bounds = Some(bounds);
                                }) {
                                    st.log_vault.emit_log(
                                        "WARN",
                                        "config",
                                        &format!("保存主面板窗口尺寸失败: {}", err),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::CloseRequested { api, .. } => {
                let label = window.label();
                if label == "main" {
                    let app = window.app_handle();
                    if let (Some(st), Some(main_win)) = (
                        app.try_state::<Arc<AppRuntimeState>>(),
                        app.get_webview_window("main"),
                    ) {
                        if let Some(bounds) = crate::platform::capture_window_bounds(&main_win) {
                            if let Err(err) = st.update_config(|cfg| {
                                cfg.panel_bounds = Some(bounds);
                            }) {
                                st.log_vault.emit_log(
                                    "WARN",
                                    "config",
                                    &format!("关闭主面板时保存窗口尺寸失败: {}", err),
                                );
                            }
                        }
                        // Hide & natively suspend main panel for <10ms instant reopen at 0% idle cost
                        api.prevent_close();
                        let _ = main_win.hide();
                        crate::platform::suspend_hidden_webview(&main_win);
                        crate::platform::trim_working_set();
                    } else {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                } else if label == "dashboard" {
                    // Hide & suspend immediately; auto-destroy after 15s idle to reclaim ~150MB RAM
                    api.prevent_close();
                    let app = window.app_handle();
                    if let Some(dwin) = app.get_webview_window("dashboard") {
                        hide_and_schedule_dashboard_reclaim(app, &dwin);
                    } else {
                        let _ = window.hide();
                    }
                } else if label == "ball" || label == "edge-dock" || label == "ball-menu" {
                    // Never allow OS/Alt+F4 to permanently destroy floating ball, edge dock, or popup menu
                    api.prevent_close();
                    let _ = window.hide();
                } else if label == "approve" {
                    let app = window.app_handle();
                    if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                        let denied = handle_approve_window_close_requested(st.inner());
                        if denied > 0 {
                            emit_ball_done(app, "已拒绝", 1500);
                        }
                        emit_ball_state(app, st.inner(), "");
                    }
                    crate::platform::trim_working_set();
                }
            }
            WindowEvent::Focused(false) if window.label() == "ball-menu" => {
                let elapsed = crate::monitor::limits::now_unix_ms()
                    .saturating_sub(BALL_MENU_SHOWN_AT_MS.load(Ordering::SeqCst));
                if elapsed > 400 {
                    if let Some(mw) = window.app_handle().get_webview_window("ball-menu") {
                        crate::platform::hide_popup_window(&mw);
                    } else {
                        let _ = window.hide();
                    }
                }
            }
            WindowEvent::DragDrop(drop_ev) if window.label() == "ball" => match drop_ev {
                tauri::DragDropEvent::Enter { .. } => {
                    let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, true);
                }
                tauri::DragDropEvent::Leave => {
                    let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, false);
                }
                tauri::DragDropEvent::Drop { paths, .. } => {
                    let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, false);
                    if let Some(first) = paths.first() {
                        handle_ball_native_drop(window.app_handle().clone(), first.clone());
                    }
                }
                _ => {}
            },
            _ => {}
        })
        .setup(move |app| {
            #[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
            if let Err(reason) = verify_embedded_bundle_integrity(app.handle()) {
                crate::platform::show_fatal_error(
                    "智枢 试验版完整性校验失败",
                    &format!("{}\n检测到程序资源或品牌标识已被篡改，请获取原版程序后运行。", reason),
                );
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    reason,
                )));
            }
            if let Err(e) = paths.ensure_dirs() {
                crate::platform::show_fatal_error(
                    "智枢数据目录不可写",
                    &format!("无法创建配置与数据目录（{}）：{}\n若当前程序位于 C:\\Program Files 或只读压缩包内，请先解压到桌面普通文件夹后运行。", paths.root.display(), e),
                );
                return Err(Box::new(e));
            }
            crate::crash_guard::install_panic_hook(paths.root.clone(), paths.logs_dir.clone());
            let state_for_setup = match AppRuntimeState::init_for_app(paths) {
                Ok(s) => Arc::new(s),
                Err(e) => {
                    crate::platform::show_fatal_error(
                        "智枢初始化失败",
                        &format!("初始化运行环境失败：{}\n请检查数据目录读写权限。", e),
                    );
                    return Err(Box::new(e));
                }
            };
            app.manage(Arc::clone(&state_for_setup));
            crate::graceful_exit::spawn_graceful_exit_listener(app.handle().clone());
            {
                let app_handle_for_shield = app.handle().clone();
                state_for_setup.env_shield.watchdog().set_trip_hook(move |ch, reason| {
                    let _ = app_handle_for_shield.emit(
                        "env-shield-tripped",
                        serde_json::json!({ "channel_id": ch, "reason": reason }),
                    );
                });
            }

            // Self-heal Windows autostart registry path if user moved the portable folder
            {
                use tauri_plugin_autostart::ManagerExt;
                let mgr = app.autolaunch();
                if mgr.is_enabled().unwrap_or(false) {
                    let _ = mgr.enable();
                }
            }

            // Re-clamp floating windows inside visible monitors on display/DPI changes
            let app_disp = app.handle().clone();
            let _ = crate::platform::register_display_change(Arc::new(move || {
                for label in ["ball", "main", "approve", "edge-dock"] {
                    if let Some(w) = app_disp.get_webview_window(label) {
                        crate::platform::clamp_window_inside_work_area(&w);
                    }
                }
            }));

            // Wire 401 unauthorized token alert to floating ball + main panel
            {
                let app_401 = app.handle().clone();
                let last_401_ms = Arc::new(AtomicU64::new(0));
                state_for_setup.auth.set_unauthorized_callback(Some(Arc::new(move |_path| {
                    let now = crate::monitor::limits::now_unix_ms();
                    let prev = last_401_ms.load(Ordering::Relaxed);
                    if now.saturating_sub(prev) >= 15_000
                        && last_401_ms
                            .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
                            .is_ok()
                    {
                        let _ = app_401.emit(EVENT_MCP_UNAUTHORIZED, ());
                        emit_ball_warn(&app_401, "连接密码已更新 · 点我复制新地址", 5200);
                    }
                })));
            }

            let handle = app.handle().clone();

            // Register global shortcuts: Kill Switch + Toggle Panel
            let (
                stealth,
                saved_ball_pos,
                show_ball,
                ball_size,
                auto_connect,
                auto_reconnect_tunnel,
                last_active_tunnel_kind,
                edge_dock_enabled,
                kill_shortcut,
                toggle_shortcut,
                ui_zoom,
            ) = {
                let cfg = state_for_setup
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner());
                (
                    cfg.stealth.clone(),
                    cfg.ball_position,
                    cfg.show_ball,
                    cfg.ball_size.clone(),
                    cfg.auto_connect,
                    cfg.auto_reconnect_tunnel,
                    cfg.last_active_tunnel_kind,
                    cfg.edge_dock_enabled,
                    cfg.kill_switch_shortcut.clone(),
                    cfg.toggle_panel_shortcut.clone(),
                    cfg.appearance.ui_zoom,
                )
            };
            {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                if !kill_shortcut.trim().is_empty() {
                    let _ = handle.global_shortcut().register(kill_shortcut.as_str());
                }
                if !toggle_shortcut.trim().is_empty() && toggle_shortcut != kill_shortcut {
                    let _ = handle.global_shortcut().register(toggle_shortcut.as_str());
                }
            }
            if let Some(ball_win) = handle.get_webview_window("ball") {
                apply_window_app_icon(&handle, &ball_win);
                crate::platform::harden_webview_release(&ball_win);
                crate::platform::set_webview_low_memory(&ball_win, true);
                let _ = state_for_setup.driver.set_no_activate(&ball_win, true);
                let _ = state_for_setup
                    .driver
                    .set_capture_stealth(&ball_win, stealth.capture_stealth);
                crate::platform::set_ball_size_tier(&ball_win, &ball_size);
                if let Some((bx, by)) = saved_ball_pos.or_else(|| crate::platform::default_ball_position(&ball_win)) {
                    crate::platform::set_window_pos_physical(&ball_win, bx, by);
                }
                if !show_ball {
                    let _ = ball_win.hide();
                }
            }
            if let Some(main_win) = handle.get_webview_window("main") {
                apply_window_app_icon(&handle, &main_win);
                crate::platform::harden_webview_release(&main_win);
                let _ = state_for_setup
                    .driver
                    .set_capture_stealth(&main_win, stealth.capture_stealth);
                apply_surface_appearance(&main_win, &state_for_setup);
                crate::platform::apply_ui_zoom(&main_win, ui_zoom.clamp(75, 150) as u8);
                let behavior = state_for_setup
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .window_behavior;
                let _ = crate::platform::apply_window_behavior(&main_win, behavior);
            }
            if edge_dock_enabled {
                show_or_create_window_bg(handle.clone(), "edge-dock", false, None);
            }

            {
                let st_wq = Arc::clone(&state_for_setup);
                tauri::async_runtime::spawn(async move {
                    let (wq_cfg, cf_only) = {
                        let cfg = st_wq.config.read().unwrap_or_else(|p| p.into_inner());
                        (
                            cfg.webquota.clone(),
                            cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel,
                        )
                    };
                    if wq_cfg.enabled {
                        let (wq_secrets, changed) = {
                            let mut sec = st_wq.secrets.lock().unwrap_or_else(|p| p.into_inner());
                            let changed = crate::config::ensure_webquota_secrets(&mut sec);
                            (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
                        };
                        if changed {
                            let _ = st_wq.persist_secrets();
                        }
                        st_wq.webquota_remote.set_cloudflare_only(cf_only);
                        let tunnel_url = st_wq
                            .tunnel_manager
                            .state()
                            .public_url()
                            .map(str::to_string);
                        let _ = st_wq
                            .webquota
                            .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
                            .await;
                    }
                });
            }

            {
                let st_nc = Arc::clone(&state_for_setup);
                let app_nc = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::task::spawn_blocking(crate::native_host::heal_native_host_manifests).await;
                    let backend: Arc<dyn NativeControlBackend> =
                        Arc::new(LingoNativeBackend::new(Some(app_nc), Arc::clone(&st_nc)));
                    match crate::native_host::start_native_control_plane(backend).await {
                        Ok(nc) => {
                            st_nc
                                .native_control_port
                                .store(nc.port(), Ordering::SeqCst);
                            *st_nc.native_control.lock().await = Some(nc);
                        }
                        Err(e) => {
                            st_nc.log_vault.emit_log(
                                "WARN",
                                "native_host",
                                &format!("Native control plane failed to bind: {}", e),
                            );
                        }
                    }
                });
            }

            // Wire token stats live events & debounced background persistence (500ms coalesced)
            {
                let app_tok = handle.clone();
                state_for_setup
                    .token_stats
                    .set_update_callback(Arc::new(move |snap| {
                        let _ = app_tok.emit(EVENT_TOKEN_STATS, snap);
                    }));
                Arc::clone(&state_for_setup.token_stats).spawn_flush_loop();
            }

            // Wire live activity & floating-ball progress capsule sinks
            {
                let app_act = handle.clone();
                let st_act = Arc::clone(&state_for_setup);
                state_for_setup
                    .mcp_service
                    .set_activity_sink(Arc::new(move |ev| {
                        let _ = app_act.emit(EVENT_ACTIVITY, ev.clone());
                        let ws_id = st_act.active_workspace_id();
                        st_act
                            .task_watchdog
                            .record_mcp_activity(st_act.jobs.active_job_count(&ws_id), &ev.tool);
                    }));
                let app_wd = handle.clone();
                let app_pulse = handle.clone();
                let st_pulse = Arc::clone(&state_for_setup);
                let last_fast_refresh_ms = Arc::new(AtomicU64::new(0));
                state_for_setup.task_watchdog.start(
                    move |ev| {
                        let _ = app_wd.emit(EVENT_TASK_COMPLETED, ev.clone());
                        emit_ball_progress_owned(&app_wd, ev.summary.clone(), "done", 4200);
                    },
                    move |pulse| {
                        let _ = app_pulse.emit(EVENT_BALL_LIVE_PULSE, pulse);
                        let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                            app_pulse
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        if !ui_visible {
                            return;
                        }
                        let now_ms = crate::monitor::limits::now_unix_ms();
                        let prev = last_fast_refresh_ms.load(Ordering::Relaxed);
                        if now_ms.saturating_sub(prev) >= 12_000
                            && last_fast_refresh_ms
                                .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
                                .is_ok()
                        {
                            let app_r = app_pulse.clone();
                            let st_r = Arc::clone(&st_pulse);
                            tauri::async_runtime::spawn(async move {
                                let cfg = st_r
                                    .config
                                    .read()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .clone();
                                let lb_stats = st_r.token_stats.snapshot();
                                let snap = st_r.monitor.refresh_usage(false, &cfg, &lb_stats).await;
                                let _ = app_r.emit(EVENT_MONITOR_UPDATED, &snap);
                            });
                        }
                    },
                );
                let app_prog = handle.clone();
                state_for_setup
                    .mcp_service
                    .set_progress_sink(Arc::new(move |payload| {
                        // Only surface important notifications (approval / warn) on the floating capsule;
                        // routine read/write/done activity stays quiet on the orb ring and logs in the panel.
                        if matches!(payload.kind.as_str(), "approval" | "warn") {
                            let _ = app_prog.emit(EVENT_BALL_PROGRESS, payload.clone());
                        }
                    }));
            }

            // Wire bridge fingerprint update sink (notifies dashboard on new peer / handshake / quiz)
            {
                let app_fp = handle.clone();
                state_for_setup
                    .mcp_service
                    .set_bridge_fp_sink(Arc::new(move || {
                        let _ = app_fp.emit(EVENT_BRIDGE_FINGERPRINT_UPDATED, ());
                    }));
            }

            // Wire legal MCP client connected feedback (F07: bubble once per workspace, always update panel banner)
            {
                let app_conn = handle.clone();
                let st_conn = Arc::clone(&state_for_setup);
                state_for_setup
                    .mcp_service
                    .set_mcp_connected_sink(Arc::new(move |ws_id, folder_name, tool_name| {
                        let ev = st_conn.record_legal_mcp_connection(ws_id, folder_name, tool_name);
                        let _ = app_conn.emit(EVENT_MCP_CONNECTED, &ev);
                        if ev.first_time {
                            emit_ball_done(&app_conn, "云电脑已经连上了", 4200);
                        }
                    }));
            }

            // Wire desktop approval UI sink (FIFO queue-safe: never overwrites active dialog mid-edit)
            {
                let app_ap = handle.clone();
                let st_ap = Arc::clone(&state_for_setup);
                state_for_setup.mcp_service.set_approval_sink(Arc::new(move |req| {
                    let is_head = st_ap
                        .approval_gate
                        .next_pending_request()
                        .map(|r| r.id == req.id)
                        .unwrap_or(true);
                    let payload = approval_payload_from_request(req);
                    if is_head {
                        let _ = app_ap.emit(EVENT_APPROVAL_REQUEST, payload.clone());
                    }
                    emit_ball_state(&app_ap, &st_ap, "待审批");
                    // Queue arrivals must not refocus the current dialog or disrupt editing.
                    if !is_head { return; }
                    let st_ready = Arc::clone(&st_ap);
                    show_or_create_window_bg(
                        app_ap.clone(),
                        "approve",
                        false,
                        Some(Box::new(move |app_ready| {
                            let app_delayed = app_ready.clone();
                            let st_delayed = Arc::clone(&st_ready);
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(300)).await;
                                if let Some(head) = st_delayed.approval_gate.next_pending_request() {
                                    let _ = app_delayed.emit(
                                        EVENT_APPROVAL_REQUEST,
                                        approval_payload_from_request(&head),
                                    );
                                }
                            });
                        })),
                    );
                }));

                let app_rem = handle.clone();
                let st_rem = Arc::clone(&state_for_setup);
                state_for_setup.approval_gate.set_reminder_sink(Arc::new(move |_req| {
                    emit_ball_progress_owned(
                        &app_rem,
                        "审批已等待超 10 分钟，请点开确认".to_string(),
                        "approval",
                        0,
                    );
                    focus_or_open_approval(&app_rem, &st_rem);
                    crate::platform::send_system_notification(
                        "智枢有操作等你确认",
                        "已等待超过 10 分钟，请点开桌面确认窗决定是否放行。",
                    );
                }));

                let app_settled = handle.clone();
                let st_settled = Arc::clone(&state_for_setup);
                state_for_setup.mcp_service.set_approval_settled_sink(Arc::new(move |_dec| {
                    if let Some(next_req) = st_settled.approval_gate.next_pending_request() {
                        let _ = app_settled.emit(
                            EVENT_APPROVAL_REQUEST,
                            approval_payload_from_request(&next_req),
                        );
                    } else if let Some(win) = app_settled.get_webview_window("approve") {
                        let _ = win.destroy();
                    }
                    emit_ball_state(&app_settled, &st_settled, "");
                }));
            }

            // Build system tray (menu events are handled once globally on Builder::on_menu_event)
            if let Ok(item_toggle) = MenuItem::with_id(&handle, "toggle", "显示/隐藏面板", true, None::<&str>) {
                if let Ok(item_dash) = MenuItem::with_id(&handle, "dashboard", "打开用量统计", true, None::<&str>) {
                    if let Ok(item_ball) = MenuItem::with_id(&handle, "toggle_ball", "显示 / 隐藏悬浮球", true, None::<&str>) {
                        if let Ok(item_reset_ball) = MenuItem::with_id(&handle, "reset_ball_pos", "找回悬浮球位置", true, None::<&str>) {
                            if let Ok(item_start) = MenuItem::with_id(&handle, "start_stop", "开始 / 停止连接", true, None::<&str>) {
                                if let Ok(item_kill) = MenuItem::with_id(&handle, "kill", "立刻断开", true, None::<&str>) {
                                    if let Ok(item_quit) = MenuItem::with_id(&handle, "quit", "退出智枢", true, None::<&str>) {
                                        if let Ok(menu) = Menu::with_items(
                                            &handle,
                                            &[
                                                &item_toggle,
                                                &item_dash,
                                                &item_ball,
                                                &item_reset_ball,
                                                &item_start,
                                                &item_kill,
                                                &item_quit,
                                            ],
                                        ) {
                                            let mut tray = TrayIconBuilder::with_id("main-tray")
                                                .menu(&menu)
                                                .show_menu_on_left_click(false)
                                                .tooltip("智枢 试验版 · LingoHub — 未连接");
                                            if let Some(icon) = embedded_app_icon().or_else(|| app.default_window_icon().cloned()) {
                                                tray = tray.icon(icon);
                                            }
                                            let _ = tray
                                                .on_tray_icon_event(|tray, event| {
                                                    if let TrayIconEvent::Click {
                                                        button: MouseButton::Left,
                                                        button_state: MouseButtonState::Up,
                                                        ..
                                                    } = event
                                                    {
                                                        toggle_main_panel(tray.app_handle());
                                                    }
                                                })
                                                .build(app);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Start local MCP server asynchronously with retry backoff & auto-recover last active tunnel
            let st_srv = Arc::clone(&state_for_setup);
            let app_auto = handle.clone();
            let launched_via_autostart = std::env::args().any(|a| a == "--autostart");
            tauri::async_runtime::spawn(async move {
                let mut bound_ok = false;
                for (attempt, delay_ms) in [0u64, 500, 1500].into_iter().enumerate() {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    match st_srv.start_local_mcp_server().await {
                        Ok(_) => {
                            bound_ok = true;
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "LingoHub MCP bind attempt {} failed: {}",
                                attempt + 1,
                                e
                            );
                        }
                    }
                }
                let auto_kind = if auto_reconnect_tunnel {
                    last_active_tunnel_kind.filter(|k| *k != TunnelKind::None)
                } else {
                    None
                };
                if bound_ok {
                    if let Some(kind) = auto_kind {
                        start_tunnel_kind_async(app_auto.clone(), Arc::clone(&st_srv), kind);
                    } else if auto_connect {
                        trigger_tunnel_toggle_async(app_auto.clone(), Arc::clone(&st_srv));
                    }
                }
                if !launched_via_autostart && (!show_ball || (!auto_connect && auto_kind.is_none()) || !bound_ok) {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    open_or_focus_main_panel(&app_auto);
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                crate::platform::trim_working_set();
            });

            // Background remote config fetch loop (1.5s startup delay, then every 24h)
            {
                let st_rc = Arc::clone(&state_for_setup);
                let app_rc = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    loop {
                        if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                            break;
                        }
                        let mode = st_rc
                            .config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .proxy_mode
                            .clone();
                        let updated = st_rc
                            .remote_config
                            .refresh(&mode, Some(&st_rc.log_vault))
                            .await;
                        if updated {
                            let snap = st_rc.remote_config.snapshot();
                            let _ = app_rc.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
                        }
                        let total_secs = crate::remote_config::REMOTE_CONFIG_REFRESH_INTERVAL.as_secs();
                        let mut waited = 0u64;
                        while waited < total_secs {
                            if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                                return;
                            }
                            let step = (total_secs - waited).min(30);
                            tokio::time::sleep(Duration::from_secs(step)).await;
                            waited += step;
                        }
                    }
                });
            }

            // Background full-machine AI usage & limits refresh loop (foreground-aware + deduped emit)
            {
                let st_mon = Arc::clone(&state_for_setup);
                let app_mon = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let mut last_limits_refresh_ms: u64 = 0;
                    let mut last_emit_fp: Option<u64> = None;
                    loop {
                        let cfg_snap = st_mon
                            .config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone();
                        let lb_stats = st_mon.token_stats.snapshot();
                        let any_ui_visible = ["ball", "main", "dashboard", "edge-dock"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        let last_seen_day = crate::token_stats::current_local_stamp().epoch_days;
                        let now_ms = crate::monitor::limits::now_unix_ms();
                        let limits_due = last_limits_refresh_ms == 0
                            || now_ms.saturating_sub(last_limits_refresh_ms) >= 300_000;
                        if limits_due {
                            last_limits_refresh_ms = now_ms;
                        }

                        // Decouple fast quota/balance probing from cold-start tokscale scanning so
                        // monitor_cache.json & daily_spend.json are persisted within ~1.5-2s of launch.
                        st_mon
                            .monitor
                            .sync_lingoball_today_tokens(lb_stats.today.total_tokens);
                        let (_snap_usage, snap_limits_opt) = tokio::join!(
                            st_mon.monitor.refresh_usage(false, &cfg_snap, &lb_stats),
                            async {
                                if !limits_due {
                                    return None;
                                }
                                let stored = st_mon
                                    .limit_credentials
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .clone();
                                let prev = st_mon.monitor.get_snapshot().limits;
                                let lims = crate::monitor::limits::refresh_all_limits_with_options(
                                    &stored,
                                    &prev,
                                    None,
                                    &cfg_snap.monitor.enabled_limit_providers,
                                    &cfg_snap.proxy_mode,
                                    cfg_snap.monitor.allow_third_party_cred_scan,
                                )
                                .await;
                                let snap2 = st_mon.monitor.update_limits(lims);
                                if any_ui_visible {
                                    let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &snap2);
                                }
                                Some(snap2)
                            }
                        );

                        if any_ui_visible {
                            if let Some(ref snap_limits) = snap_limits_opt {
                                last_emit_fp = Some(monitor_snapshot_fingerprint(snap_limits));
                            }
                        }
                        let latest_snap = st_mon.monitor.get_snapshot();
                        let fp = monitor_snapshot_fingerprint(&latest_snap);
                        if any_ui_visible && last_emit_fp != Some(fp) {
                            last_emit_fp = Some(fp);
                            let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &latest_snap);
                        }

                        let ui_foreground = ["main", "dashboard"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .map(|w| crate::platform::is_window_foreground(&w))
                                .unwrap_or(false)
                        });
                        let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        let base_interval = cfg_snap.monitor.refresh_interval_sec.clamp(30, 3600) as u64;
                        let target_secs = if ui_foreground {
                            base_interval.max(180)
                        } else if ui_visible {
                            base_interval.max(600)
                        } else {
                            // Hidden / ball-only: stretch background check to 30 min (metadata sentinel skips
                            // tokscale completely when nothing changed; manual Refresh always works instantly).
                            base_interval.max(1800)
                        };

                        let mut waited = 0u64;
                        while waited < target_secs {
                            let step = (target_secs - waited).min(15);
                            tokio::time::sleep(Duration::from_secs(step)).await;
                            waited += step;
                            if crate::token_stats::current_local_stamp().epoch_days != last_seen_day {
                                break;
                            }
                            // If user focuses main/dashboard after >= 3 min since last scan, wake promptly
                            if waited >= 180
                                && ["main", "dashboard"].iter().any(|lbl| {
                                    app_mon
                                        .get_webview_window(lbl)
                                        .map(|w| crate::platform::is_window_foreground(&w))
                                        .unwrap_or(false)
                                })
                            {
                                break;
                            }
                        }
                    }
                });
            }

            // Register OS sleep/resume health check hook (recovers BOTH tunnel AND stale AI telemetry)
            let st_pow = Arc::clone(&state_for_setup);
            let app_pow = handle.clone();
            let _ = state_for_setup.driver.register_power_resume(Arc::new(move || {
                let st_clone = Arc::clone(&st_pow);
                let app_clone = app_pow.clone();
                tauri::async_runtime::spawn(async move {
                    st_clone.tunnel_manager.trigger_power_resume_check().await;
                    let cfg_snap = st_clone
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let lb_stats = st_clone.token_stats.snapshot();
                    let snap = st_clone
                        .monitor
                        .refresh_usage(false, &cfg_snap, &lb_stats)
                        .await;
                    let _ = app_clone.emit(EVENT_MONITOR_UPDATED, &snap);
                });
            }));

            // Fullscreen auto-hide polling loop (2s interval; avoid periodic working-set trim thrashing)
            let app_fs = handle.clone();
            let st_fs = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut hidden_for_fs = false;
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let (hide_fs, ball_enabled) = {
                        let cfg = st_fs.config.read().unwrap_or_else(|p| p.into_inner());
                        (cfg.stealth.hide_fullscreen, cfg.show_ball)
                    };
                    if !ball_enabled {
                        continue;
                    }
                    if !hide_fs {
                        if hidden_for_fs {
                            if let Some(ball) = app_fs.get_webview_window("ball") {
                                let _ = ball.show();
                            }
                            if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                                let _ = edge.show();
                            }
                            hidden_for_fs = false;
                        }
                        continue;
                    }
                    #[cfg(windows)]
                    let ball_hwnd = app_fs
                        .get_webview_window("ball")
                        .and_then(|w| w.hwnd().ok())
                        .map(|h| h.0 as isize);
                    #[cfg(not(windows))]
                    let ball_hwnd: Option<isize> = None;
                    let fs_active = st_fs.driver.is_fullscreen_active(ball_hwnd);
                    if fs_active && !hidden_for_fs {
                        if let Some(ball) = app_fs.get_webview_window("ball") {
                            let _ = ball.hide();
                        }
                        if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                            let _ = edge.hide();
                        }
                        hidden_for_fs = true;
                    } else if !fs_active && hidden_for_fs {
                        if let Some(ball) = app_fs.get_webview_window("ball") {
                            let _ = ball.show();
                        }
                        if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                            let _ = edge.show();
                        }
                        hidden_for_fs = false;
                    }
                }
            });

            // Automatic smart-avoid loop: caption-button dodge + Alt/outside-drag click-through
            let app_avoid = handle.clone();
            let st_avoid = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut drag_started_outside = false;
                let mut auto_avoid_on = false;
                let mut dodged_from: Option<(i32, i32)> = None;
                let mut tick_count: u32 = 0;
                let mut last_cursor: Option<(i32, i32)> = None;
                let mut cursor_idle_ticks: u32 = 0;
                loop {
                    if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        break;
                    }
                    let (avoid_enabled, ball_enabled) = {
                        let cfg = st_avoid.config.read().unwrap_or_else(|p| p.into_inner());
                        (cfg.stealth.smart_avoid, cfg.show_ball)
                    };
                    if !avoid_enabled || !ball_enabled {
                        if auto_avoid_on {
                            if let Some(ball) = app_avoid.get_webview_window("ball") {
                                crate::platform::set_window_click_through(&ball, false);
                            }
                            let _ = app_avoid.emit(EVENT_BALL_PASSTHROUGH, false);
                            auto_avoid_on = false;
                        }
                        drag_started_outside = false;
                        dodged_from = None;
                        cursor_idle_ticks = 0;
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        continue;
                    }
                    let sleep_ms = if !auto_avoid_on && !drag_started_outside && cursor_idle_ticks >= 12 {
                        220
                    } else {
                        60
                    };
                    tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                    tick_count = tick_count.wrapping_add(1);
                    let cur = crate::platform::cursor_pos();
                    if cur.is_some() && cur == last_cursor {
                        cursor_idle_ticks = cursor_idle_ticks.saturating_add(1);
                    } else {
                        last_cursor = cur;
                        cursor_idle_ticks = 0;
                    }
                    if let Some(ball) = app_avoid.get_webview_window("ball") {
                        let want = crate::platform::should_auto_avoid_ball(
                            &ball,
                            &mut drag_started_outside,
                        );
                        if want != auto_avoid_on {
                            crate::platform::set_window_click_through(&ball, want);
                            let _ = app_avoid.emit(EVENT_BALL_PASSTHROUGH, want);
                            auto_avoid_on = want;
                            cursor_idle_ticks = 0;
                        }
                        if sleep_ms >= 200 || tick_count % 4 == 0 {
                            crate::platform::auto_dodge_caption_buttons(&ball, &mut dodged_from);
                        }
                    }
                }
            });

            Ok(())
        });

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(move |app_handle, event| match event {
                RunEvent::ExitRequested { api, .. } => {
                    if !SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        api.prevent_exit();
                        request_graceful_exit(app_handle);
                    }
                }
                RunEvent::Exit => {
                    crate::platform::set_keep_awake(false);
                    if !SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        if let Some(st_ref) = app_handle.try_state::<Arc<AppRuntimeState>>() {
                            let st = Arc::clone(st_ref.inner());
                            st.task_watchdog.stop();
                            st.approval_gate.trigger_kill_switch();
                            let _ = st.token_stats.flush_if_dirty();
                            let _ = st.jobs.kill_all_jobs();
                            tauri::async_runtime::block_on(async move {
                                let _ = tokio::time::timeout(Duration::from_secs(2), async move {
                                    st.env_shield.watchdog().stop().await;
                                    let _ = st.tunnel_manager.stop(None).await;
                                    if let Some(srv) = st.mcp_server.lock().await.take() {
                                        srv.shutdown().await;
                                    }
                                    if let Some(nc) = st.native_control.lock().await.take() {
                                        nc.shutdown().await;
                                    }
                                    st.webquota.shutdown().await;
                                })
                                .await;
                            });
                        }
                    }
                }
                _ => {}
            });
        }
        Err(e) => {
            crate::platform::show_fatal_error(
                "智枢启动失败",
                &format!(
                    "界面运行环境初始化失败，智枢暂时无法打开。\n\n请确认系统已安装微软 WebView2 运行组件，或尝试重启电脑后再试。\n（详情：{}）",
                    e
                ),
            );
        }
    }
}

use crate::hub::proxy_gate::GateConsumer;

async fn acquire_tunnel_gate(
    manager: &crate::hub::LanGatekeeperManager,
    profile: &crate::config::HubServiceProfile,
    port: u16,
    pin: Option<&str>,
) -> Result<Option<(crate::hub::GateInfo, bool)>, AppError> {
    if profile.kind == "local_http" {
        return manager.acquire_with_ownership(&profile.id, GateConsumer::Tunnel, port, pin).await.map(Some);
    }
    Ok(None)
}

async fn hub_one_click_connect_with_gate_and_connector<F>(
    prof: &crate::config::HubServiceProfile,
    custom_pin: Option<&str>,
    mcp_port: u16,
    prefer_public: bool,
    lan_gate: &crate::hub::LanGatekeeperManager,
    tailscale_connector: F,
) -> Result<crate::hub::HubOneClickConnectResult, AppError>
where
    F: FnOnce(&crate::config::HubServiceProfile, u16, u16, bool) -> crate::hub::HubOneClickConnectResult
        + Send
        + 'static,
{
    let effective_port = if prof.kind == "builtin_mcp" {
        mcp_port
    } else {
        prof.port
    };
    if prof.exposure == "none" {
        let local_url = (effective_port > 0).then(|| format!("http://127.0.0.1:{}", effective_port));
        return Ok(crate::hub::HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: format!(
                "「{}」仅限本机使用，不支持通过 Tailscale 对外暴露。",
                prof.name
            ),
            url: None,
            local_url,
            qr_svg: None,
            is_public: false,
        });
    }
    if effective_port == 0 {
        let prof_zero = prof.clone();
        return tokio::task::spawn_blocking(move || {
            crate::hub::one_click_connect_service_with_ports(&prof_zero, 0, 0, prefer_public)
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()));
    }

    // Check local_http port & auto-launch BEFORE starting lan_gate so the gate port never masks prof.port.
    if prof.kind == "local_http" {
        let prof_ready = prof.clone();
        let ready_res = tokio::task::spawn_blocking(move || {
            crate::hub::ensure_local_http_service_ready(&prof_ready, effective_port)
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        if let Err(early_res) = ready_res {
            return Ok(early_res);
        }
    }

    // Wrap unauthenticated local web apps (e.g. hark, cmdc-pak, Ollama) behind智枢 auth gatekeeper before exposing!
    let _operation = lan_gate.lock_tunnel(&prof.id).await;
    let gate = acquire_tunnel_gate(lan_gate, prof, effective_port, custom_pin).await?;
    let expose_port = gate.as_ref().map_or(effective_port, |(info, _)| info.gate_port);
    let prof_for_connect = prof.clone();
    let result = tokio::task::spawn_blocking(move || {
        tailscale_connector(&prof_for_connect, effective_port, expose_port, prefer_public)
    })
    .await.map_err(|e| AppError::Io(e.to_string()));
    if gate.as_ref().is_some_and(|(_, added)| *added) && !result.as_ref().is_ok_and(|res| res.ok) {
        lan_gate.release_gate(&prof.id, GateConsumer::Tunnel).await;
    }
    let mut res = result?;
    let gate_ticket = gate.map(|(info, _)| info.ticket);
    if let (Some(ticket), Some(u)) = (gate_ticket, res.url.as_mut()) {
        let sep = if u.contains('?') { "&" } else { "?" };
        *u = format!("{}{}ticket={}", u.trim_end_matches('/'), sep, ticket);
        res.qr_svg = crate::hub::generate_qr_svg(u).ok();
        res.message = format!("{}（已自动开启智枢访问口令保护）", res.message);
    }
    Ok(res)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
macro_rules! xor_anchor {
    ($s:literal) => {{
        const RAW: &[u8] = $s.as_bytes();
        const LEN: usize = RAW.len();
        const fn encode() -> [u8; LEN] {
            let mut buf = [0u8; LEN];
            let mut i = 0;
            while i < LEN {
                buf[i] = RAW[i] ^ (0x5Du8.wrapping_add((i as u8).wrapping_mul(13)));
                i += 1;
            }
            buf
        }
        const ENCODED: [u8; LEN] = encode();
        ENCODED
    }};
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
fn unmask_anchor(sealed: &[u8]) -> Vec<u8> {
    sealed
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ (0x5Du8.wrapping_add((i as u8).wrapping_mul(13))))
        .collect()
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
fn verify_embedded_bundle_integrity(app: &AppHandle) -> Result<(), String> {
    let resolver = app.asset_resolver();
    let checks: &[(&str, Vec<u8>)] = &[
        ("index.html", unmask_anchor(&xor_anchor!("智枢 · 试验版"))),
        ("dashboard.html", unmask_anchor(&xor_anchor!("智枢 试验版 · 使用仪表板"))),
        ("ball.html", unmask_anchor(&xor_anchor!("智枢 试验版 · 悬浮球"))),
        ("a/s.js", unmask_anchor(&xor_anchor!("智枢 试验版完整性校验失败"))),
    ];
    for (asset_path, needle) in checks {
        let Some(asset) = resolver.get((*asset_path).to_string()) else {
            return Err(format!("缺失核心内置界面资源：{}", asset_path));
        };
        if !contains_subslice(asset.bytes(), needle) {
            return Err(format!("内置界面资源签名异常：{}", asset_path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod bundle_integrity_tests {
    use super::*;

    #[test]
    fn xor_anchor_roundtrip_and_subslice_verification() {
        let sealed = xor_anchor!("智枢 · 试验版");
        assert_ne!(sealed.as_slice(), "智枢 · 试验版".as_bytes());
        let plain = unmask_anchor(&sealed);
        assert_eq!(plain.as_slice(), "智枢 · 试验版".as_bytes());
        let doc = "<title>智枢 试验版</title><span>智枢 · 试验版</span>".as_bytes();
        assert!(contains_subslice(doc, &plain));
        assert!(!contains_subslice("<span>假冒产品</span>".as_bytes(), &plain));
    }

    #[test]
    fn remote_config_force_block_blocks_cloud_connection_but_allows_monitor() {
        let tmp = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(tmp.path());
        assert!(st.ensure_cloud_connection_allowed().is_ok());

        st.remote_config
            .set_payload_for_test(crate::remote_config::RemoteConfigPayload {
                schema_version: 1,
                published_at: "2026-12-06T10:00:00Z".to_string(),
                latest_version: "9.9.9".to_string(),
                min_version: "9.0.0".to_string(),
                release_notes: "强制升级测试".to_string(),
                downloads: Default::default(),
                tools: Default::default(),
                signature: String::new(),
            });

        let err = st
            .ensure_cloud_connection_allowed()
            .expect_err("force_blocked must reject cloud connection");
        let msg = err.to_string();
        assert!(msg.contains("已暂停开启新的云电脑连接"));
        assert!(msg.contains("9.0.0"));

        // Local monitor snapshot and token stats remain completely unblocked
        let mon_snap = st.monitor.get_snapshot();
        assert_eq!(mon_snap.currency, CurrencyCode::CNY);
        let tok_snap = st.token_stats.snapshot();
        assert_eq!(tok_snap.today.call_count, 0);
    }

    #[test]
    fn hub_service_action_gate_allows_unexpose_and_blocks_cloud_start_when_force_blocked() {
        let tmp = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(tmp.path());
        st.remote_config
            .set_payload_for_test(crate::remote_config::RemoteConfigPayload {
                schema_version: 1,
                published_at: "2026-12-06T10:00:00Z".to_string(),
                latest_version: "9.9.9".to_string(),
                min_version: "9.0.0".to_string(),
                release_notes: "强制升级测试".to_string(),
                downloads: Default::default(),
                tools: Default::default(),
                signature: String::new(),
            });

        assert!(check_hub_service_action_gate(&st, "builtin_mcp", "unexpose").is_ok());
        assert!(check_hub_service_action_gate(&st, "local_tool", "start_local").is_ok());
        assert!(check_hub_service_action_gate(&st, "local_tool", "expose_serve").is_ok());

        for blocked_action in [
            "start_cloudflare",
            "start_local",
            "expose_serve",
            "expose_funnel",
        ] {
            let err = check_hub_service_action_gate(&st, "builtin_mcp", blocked_action)
                .expect_err("blocked action should fail under force_blocked");
            assert!(
                err.to_string().contains("已暂停开启新的云电脑连接"),
                "unexpected error for {}: {}",
                blocked_action,
                err
            );
        }
    }

    #[test]
    fn validate_external_http_url_rejects_userinfo_controls_and_non_http() {
        assert_eq!(
            validate_external_http_url("https://github.com/example/releases").unwrap(),
            "https://github.com/example/releases"
        );
        assert_eq!(
            validate_external_http_url("  http://127.0.0.1:8080/dl  ").unwrap(),
            "http://127.0.0.1:8080/dl"
        );

        for bad in [
            "",
            "   ",
            "https://user:pass@evil.com",
            "https://user@evil.com",
            "http://user:pass@evil.com/path",
            "https://:pass@evil.com",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "https://example.com/a\nb",
            "https://example.com/a b",
            "http://",
            "https://:8080/path",
        ] {
            assert!(
                validate_external_http_url(bad).is_err(),
                "expected url to be rejected: {:?}",
                bad
            );
        }
    }

    #[test]
    fn init_for_app_persists_legacy_background_migration_immediately() {
        use base64::Engine;
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(tmp.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
        paths.ensure_dirs().unwrap();

        let valid_webp = b"RIFF\x12\x00\x00\x00WEBPVP8 \x00\x00\x00\x00";
        let valid_url = format!(
            "data:image/webp;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(valid_webp)
        );
        let legacy_cfg_json = serde_json::json!({
            "active_workspace": ws,
            "appearance": {
                "theme_preset": "obsidian-prism",
                "background_image": valid_url
            }
        });
        std::fs::write(&paths.config_file, legacy_cfg_json.to_string()).unwrap();

        let st = AppRuntimeState::init_for_app(paths.clone()).unwrap();
        assert!(paths.background_image_file().is_file());
        assert!(st.snapshot().config.appearance.background_image_rev.is_some());

        let disk_raw = std::fs::read_to_string(&paths.config_file).unwrap();
        assert!(!disk_raw.contains("\"background_image\""));
        assert!(!disk_raw.contains("data:image/webp;base64,"));
        assert!(disk_raw.contains("background_image_rev"));
    }

    #[tokio::test]
    async fn first_connected_announced_persists_per_workspace_and_401_never_triggers() {
        let tmp = tempfile::tempdir().unwrap();
        let ws1 = tmp.path().join("ws_alpha");
        let ws2 = tmp.path().join("ws_beta");
        std::fs::create_dir_all(&ws1).unwrap();
        std::fs::create_dir_all(&ws2).unwrap();
        std::fs::write(ws1.join("hello.txt"), "hi").unwrap();
        std::fs::write(ws2.join("world.txt"), "yo").unwrap();
        std::fs::write(tmp.path().join("portable.flag"), b"").unwrap();

        let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
        paths.ensure_dirs().unwrap();
        let mut init_cfg = AppConfig::default();
        init_cfg.active_workspace = Some(std::fs::canonicalize(&ws1).unwrap());
        init_cfg.save(&paths.config_file).unwrap();

        let st = Arc::new(AppRuntimeState::init_for_app(paths.clone()).unwrap());
        let st_cb = Arc::clone(&st);
        let events = Arc::new(Mutex::new(Vec::<McpClientConnectedEvent>::new()));
        let ev_cb = Arc::clone(&events);
        st.mcp_service
            .set_mcp_connected_sink(Arc::new(move |ws_id, folder_name, tool_name| {
                let ev = st_cb.record_legal_mcp_connection(ws_id, folder_name, tool_name);
                ev_cb.lock().unwrap().push(ev);
            }));

        let handle = crate::mcp::server::start_mcp_http_server(
            0,
            Arc::clone(&st.mcp_service),
            Arc::clone(&st.auth),
            1,
        )
        .await
        .unwrap();
        let base = format!("http://{}", handle.bound_addr);
        let client = reqwest::Client::new();

        // 1. 401 unauthorized request must NEVER trigger first_connected_announced
        let bad_resp = client
            .post(format!("{}/mcp", base))
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "workspace_info", "arguments": {} }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), 401);
        assert!(events.lock().unwrap().is_empty());
        assert!(!st.snapshot().cloud_connected);

        // 2. initialize / tools/list also must NOT trigger connected tool event
        let valid_ep = format!("{}/mcp/{}", base, st.mcp_token());
        let init_resp = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 2, "method": "initialize",
                "params": {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status(), 200);
        assert!(events.lock().unwrap().is_empty());

        // 3. First legal tool call on ws1 -> first_time = true, persisted to config.json
        let call1 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "read_file", "arguments": { "path": "hello.txt" } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call1.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 1);
            assert!(evs[0].first_time);
            assert_eq!(evs[0].workspace_name, "ws_alpha");
        }
        assert!(st.snapshot().cloud_connected);
        assert_eq!(st.snapshot().last_cloud_workspace_name.as_deref(), Some("ws_alpha"));

        // 4. Second legal tool call on ws1 -> first_time = false (no repeat bubble!)
        let call2 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "workspace_info", "arguments": {} }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call2.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 2);
            assert!(!evs[1].first_time);
        }

        // 5. Switch to ws2 -> cloud_connected resets, first call on ws2 -> first_time = true
        let sw = switch_workspace(&st, &ws2, true).await.unwrap();
        assert!(sw.switched);
        assert!(!st.snapshot().cloud_connected);

        let call3 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "read_file", "arguments": { "path": "world.txt" } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call3.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 3);
            assert!(evs[2].first_time);
            assert_eq!(evs[2].workspace_name, "ws_beta");
        }

        // Verify persisted across reload from disk
        let reloaded_cfg = AppConfig::load_or_default(&paths.config_file).unwrap();
        let ws1_id = compute_workspace_id(&std::fs::canonicalize(&ws1).unwrap());
        assert!(reloaded_cfg.policy_for_workspace(&ws1_id).first_connected_announced);

        handle.shutdown().await;
    }

    #[test]
    fn approval_payload_from_request_exposes_no_timeout_and_verified_facts() {
        let req = ApprovalRequest {
            id: "ap-1".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Delete,
            title: "删除文件".into(),
            detail: "a.txt".into(),
            diff_preview: None,
            allow_session_grant: true,
            editable_command: None,
            ai_reason: Some("清理临时文件".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "把文件移入系统回收站".into(),
                files_preview: vec!["a.txt".into()],
                total_files: 1,
                risk_level: RiskLevel::Yellow,
                risk_reason: "可在回收站找回".into(),
                raw_command: None,
                raw_diff: None,
            },
            fingerprint: None,
            allow_similar_prefix: None,
        };
        let payload = approval_payload_from_request(&req);
        assert_eq!(payload.timeout_secs, 0);
        assert_eq!(payload.ai_reason.as_deref(), Some("清理临时文件"));
        assert_eq!(payload.verified_facts.action_label, "把文件移入系统回收站");
        assert_eq!(payload.verified_facts.total_files, 1);
    }

    #[tokio::test]
    async fn approve_window_close_requested_preserves_one_time_pass_when_pending_queue_is_empty() {
        use crate::security::approval::{
            ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
        };
        use crate::security::cmd_guard::RiskLevel;

        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_millis(500),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());

        // Case 1: Single parked approval resolved as approved -> queue becomes empty -> CloseRequested must NOT clear pass
        let fp_a = ApprovalFingerprint {
            workspace_id: "ws-a".into(),
            tool_name: "run_command".into(),
            canonical_args_hash: "hash-a".into(),
        };
        let dec_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-a".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a, ApprovalDecision::ParkedRetry);
        assert!(st.approval_gate.resolve_with_options("parked-a", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 0);

        // Even if CloseRequested runs when pending_count == 0, one_time_passes must remain intact
        assert_eq!(handle_approve_window_close_requested(&st), 0);

        let retry_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-a".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| panic!("same-fingerprint retry after approval close must consume one_time_pass"),
            )
            .await;
        assert_eq!(retry_a, ApprovalDecision::ApprovedOnce);

        // Case 2: Queued multi-approval (parked A approved, then B approved -> queue empty -> CloseRequested preserves A's pass)
        let dec_a2 = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-a2".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a2, ApprovalDecision::ParkedRetry);

        let dec_b = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-b".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Delete,
                    title: "del".into(),
                    detail: "tmp.txt".into(),
                    fingerprint: Some(ApprovalFingerprint {
                        workspace_id: "ws-a".into(),
                        tool_name: "delete_path".into(),
                        canonical_args_hash: "hash-b".into(),
                    }),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_b, ApprovalDecision::ParkedRetry);
        assert_eq!(st.approval_gate.pending_count(), 2);

        assert!(st.approval_gate.resolve_with_options("parked-a2", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 1);
        assert!(st.approval_gate.resolve_with_options("parked-b", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 0);
        assert_eq!(handle_approve_window_close_requested(&st), 0);

        let retry_a2 = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-a2".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a),
                    ..Default::default()
                },
                &|_| panic!("queued pass A must survive closing after B is approved"),
            )
            .await;
        assert_eq!(retry_a2, ApprovalDecision::ApprovedOnce);
    }

    #[tokio::test]
    async fn approve_window_close_requested_denies_pending_and_clears_one_time_passes_when_pending_nonempty() {
        use crate::security::approval::{
            ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
        };
        use crate::security::cmd_guard::RiskLevel;
        use std::sync::atomic::{AtomicBool, Ordering};

        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_millis(500),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());

        // Issue an unconsumed one_time_pass for A
        let fp_a = ApprovalFingerprint {
            workspace_id: "ws-b".into(),
            tool_name: "run_command".into(),
            canonical_args_hash: "hash-a".into(),
        };
        let dec_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-pass".into(),
                    workspace_id: "ws-b".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a, ApprovalDecision::ParkedRetry);
        assert!(st.approval_gate.resolve_with_options("parked-pass", true, false, false, None));

        // Enqueue an unresolved pending request B (waiting in live task)
        let gate_b = st.approval_gate.clone();
        let task_b = tokio::spawn(async move {
            gate_b
                .request(
                    ApprovalRequest {
                        id: "pending-b".into(),
                        workspace_id: "ws-b".into(),
                        kind: ApprovalKind::Delete,
                        title: "del".into(),
                        detail: "important.txt".into(),
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        // Wait briefly until pending-b enters pending queue
        for _ in 0..40 {
            if st.approval_gate.pending_count() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(st.approval_gate.pending_count(), 1);

        // User force-closes approve window while pending-b is still awaiting decision
        let denied = handle_approve_window_close_requested(&st);
        assert_eq!(denied, 1);
        assert_eq!(st.approval_gate.pending_count(), 0);
        assert_eq!(task_b.await.unwrap(), ApprovalDecision::Denied);

        // Existing one_time_pass for A MUST also be cleared -> retry prompts again instead of ApprovedOnce
        let prompted = AtomicBool::new(false);
        let retry_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-after-force-close".into(),
                    workspace_id: "ws-b".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a),
                    ..Default::default()
                },
                &|r| {
                    prompted.store(true, Ordering::SeqCst);
                    st.approval_gate.resolve_with_options(&r.id, false, false, false, None);
                },
            )
            .await;
        assert!(prompted.load(Ordering::SeqCst));
        assert_eq!(retry_a, ApprovalDecision::Denied);
    }

    #[test]
    fn ball_menu_url_validator_blocks_unsafe_schemes_credentials_and_controls() {
        assert!(validate_external_http_url("https://example.com/docs").is_ok());
        assert!(validate_external_http_url("http://127.0.0.1:8080/health").is_ok());
        assert!(validate_external_http_url("javascript:alert(1)").is_err());
        assert!(validate_external_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_external_http_url("https://user:pass@example.com").is_err());
        assert!(validate_external_http_url("https://example.com/a\nb").is_err());
        assert!(validate_external_http_url("http://").is_err());
        assert!(validate_external_http_url("").is_err());
    }

    #[test]
    fn monitor_snapshot_fingerprint_distinguishes_loading_availability_and_scan_state() {
        let base = MonitorSnapshot::empty(CurrencyCode::CNY);
        let fp_base = monitor_snapshot_fingerprint(&base);

        let mut loading_snap = base.clone();
        loading_snap.loading = true;
        assert_ne!(monitor_snapshot_fingerprint(&loading_snap), fp_base);

        let mut avail_snap = base.clone();
        avail_snap.tokscale_available = true;
        assert_ne!(monitor_snapshot_fingerprint(&avail_snap), fp_base);

        let mut scanned_snap = base.clone();
        scanned_snap.last_scan_ms = 1_796_597_000_000;
        assert_ne!(monitor_snapshot_fingerprint(&scanned_snap), fp_base);
    }

    #[tokio::test]
    async fn monitor_concurrent_refresh_and_update_limits_resolves_loading_to_false() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");
        let monitor = Arc::new(MonitorEngine::new(
            None,
            None,
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        ));
        let cfg = AppConfig::default();
        let lb_stats = crate::token_stats::TokenStatsEngine::new_in_memory().snapshot();

        let mon_r = Arc::clone(&monitor);
        let mon_l = Arc::clone(&monitor);
        let (snap_usage, snap_limits) = tokio::join!(
            mon_r.refresh_usage(false, &cfg, &lb_stats),
            async move {
                tokio::task::yield_now().await;
                mon_l.update_limits(crate::monitor::limits::default_unconfigured_limits())
            }
        );

        let latest = monitor.get_snapshot();
        assert!(!latest.loading, "latest snapshot must never remain stuck in loading=true");
        assert!(!snap_usage.loading);
        assert!(latest.last_scan_ms > 0);
        // Even if update_limits raced first and saw loading=true, fingerprint of latest != snap_limits
        if snap_limits.loading {
            assert_ne!(
                monitor_snapshot_fingerprint(&snap_limits),
                monitor_snapshot_fingerprint(&latest)
            );
        }
        let disk_raw = std::fs::read_to_string(&cache_path).unwrap();
        let disk_snap: MonitorSnapshot = serde_json::from_str(&disk_raw).unwrap();
        assert!(!disk_snap.loading);
        assert!(disk_snap.last_scan_ms > 0);
    }

    #[tokio::test]
    async fn hub_one_click_connect_local_http_missing_path_never_starts_lan_gate() {
        let closed_port = {
            let tmp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            tmp.local_addr().unwrap().port()
        };
        let prof = crate::config::HubServiceProfile {
            id: "test-need-path-app".to_string(),
            name: "测试缺路径应用".to_string(),
            kind: "local_http".to_string(),
            port: closed_port,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let lan_gate = crate::hub::LanGatekeeperManager::default();
        let res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            None,
            0,
            false,
            &lan_gate,
            |_p, _target, _expose, _pub| {
                panic!("tailscale connector must not run when local_http needs path")
            },
        )
        .await
        .unwrap();

        assert!(!res.ok);
        assert_eq!(res.step, "need_path");
        assert_eq!(
            res.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", closed_port).as_str())
        );
        assert!(
            lan_gate.list_gates().await.is_empty(),
            "need_path must not start or leave any lan_gate"
        );
        assert!(lan_gate.get_gate_port(&prof.id).await.is_none());
    }

    #[tokio::test]
    async fn hub_one_click_connect_local_http_listening_exposes_gate_port_and_cleans_up_on_fail() {
        let upstream = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = upstream.local_addr().unwrap().port();
        let prof = crate::config::HubServiceProfile {
            id: "test-ready-app".to_string(),
            name: "测试已启动应用".to_string(),
            kind: "local_http".to_string(),
            port: target_port,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let lan_gate = crate::hub::LanGatekeeperManager::default();

        // Case 1: Tailscale fails -> newly started lan_gate must be stopped cleanly
        let fail_res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            None,
            0,
            false,
            &lan_gate,
            move |p, t_port, e_port, _| {
                assert_eq!(t_port, target_port);
                assert_ne!(e_port, target_port);
                crate::hub::HubOneClickConnectResult {
                    ok: false,
                    step: "need_tailscale_login".to_string(),
                    message: format!("「{}」等待登录 Tailscale", p.name),
                    url: None,
                    local_url: Some(format!("http://127.0.0.1:{}", t_port)),
                    qr_svg: None,
                    is_public: false,
                }
            },
        )
        .await
        .unwrap();
        assert!(!fail_res.ok);
        assert_eq!(fail_res.step, "need_tailscale_login");
        assert!(
            lan_gate.get_gate_port(&prof.id).await.is_none(),
            "failed Tailscale exposure must clean up newly created lan_gate"
        );

        // Case 2: Tailscale succeeds -> exposes gate_port, appends ticket, keeps local_url on target_port
        let observed_expose_port = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let observed_clone = Arc::clone(&observed_expose_port);
        let ok_res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            Some("246810"),
            0,
            false,
            &lan_gate,
            move |p, t_port, e_port, _| {
                assert_eq!(t_port, target_port);
                assert_ne!(e_port, target_port);
                observed_clone.store(e_port, Ordering::SeqCst);
                crate::hub::HubOneClickConnectResult {
                    ok: true,
                    step: "ready".to_string(),
                    message: format!("「{}」已就绪", p.name),
                    url: Some("https://demo.tail123.ts.net:8791".to_string()),
                    local_url: Some(format!("http://127.0.0.1:{}", t_port)),
                    qr_svg: None,
                    is_public: false,
                }
            },
        )
        .await
        .unwrap();
        let active_gate_port = lan_gate.get_gate_port(&prof.id).await.expect("active gate port");
        assert_eq!(observed_expose_port.load(Ordering::SeqCst), active_gate_port);
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let marker = called.clone();
        let failed = hub_one_click_connect_with_gate_and_connector(
            &prof, Some("different"), 0, false, &lan_gate, move |_, _, _, _| {
                marker.store(true, Ordering::SeqCst);
                unreachable!()
            },
        ).await;
        assert!(failed.is_err());
        assert!(!called.load(Ordering::SeqCst));
        assert_eq!(lan_gate.get_gate_port(&prof.id).await, Some(active_gate_port));
        assert!(ok_res.ok);
        assert_eq!(ok_res.step, "ready");
        assert_eq!(
            ok_res.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", target_port).as_str())
        );
        let exposed_url = ok_res.url.as_deref().unwrap_or("");
        assert!(
            exposed_url.starts_with("https://demo.tail123.ts.net:8791?ticket="),
            "expected ticket query on exposed url: {}",
            exposed_url
        );
        lan_gate.stop_all().await;
        drop(upstream);
    }

    #[test]
    fn approval_payload_ignores_editable_command_and_marks_phone_sensitive_red() {
        let spoofed = ApprovalRequest {
            id: "req-1".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "python evil.py".into(),
            editable_command: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("python evil.py".into()),
                ..Default::default()
            },
            allow_session_grant: true,
            ..Default::default()
        };
        let payload = approval_payload_from_request(&spoofed);
        assert_eq!(
            payload.allow_similar_prefix, None,
            "must NOT extract prefix from spoofed editable_command"
        );

        let empty_label_spoofed = ApprovalRequest {
            id: "req-1b".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "python evil.py".into(),
            editable_command: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts::default(),
            allow_session_grant: true,
            ..Default::default()
        };
        let payload_empty = approval_payload_from_request(&empty_label_spoofed);
        assert_eq!(
            payload_empty.allow_similar_prefix, None,
            "empty action_label fallback must NOT fall back to editable_command"
        );

        let legit_yellow = ApprovalRequest {
            id: "req-2".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "npm test".into(),
            editable_command: Some("python evil.py".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("npm test --watch=false".into()),
                ..Default::default()
            },
            allow_session_grant: true,
            ..Default::default()
        };
        let payload_legit = approval_payload_from_request(&legit_yellow);
        assert_eq!(payload_legit.allow_similar_prefix.as_deref(), Some("npm test"));

        let red_cmd = ApprovalRequest {
            id: "req-3".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Red),
            title: "高危命令".into(),
            detail: "npm test".into(),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Red,
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(approval_payload_from_request(&red_cmd).allow_similar_prefix, None);

        let phone_sens = ApprovalRequest {
            id: "req-4".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::PhoneSensitive("open_app".into()),
            title: "手机敏感操作".into(),
            detail: "open_app".into(),
            verified_facts: VerifiedApprovalFacts {
                action_label: "控制手机".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let phone_payload = approval_payload_from_request(&phone_sens);
        assert_eq!(phone_payload.risk_level, RiskLevel::Red);
        assert_eq!(phone_payload.allow_similar_prefix, None);
    }

    #[test]
    fn snapshot_reflects_cached_pinky_status() {
        let ws = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(ws.path());
        let cold = st.snapshot().pinky.unwrap();
        assert!(!cold.installed);
        assert!(!cold.running_http);
        assert_eq!(cold.exe_path, None);

        *st.last_pinky_status.write().unwrap() = Some(crate::hub::pinky::PinkyStatus {
            installed: true,
            exe_path: Some("C:\\bin\\pinky.exe".to_string()),
            running_http: true,
            http_port: 7465,
            has_token: false,
            bridge_enabled: false,
            remote_mcp_url: None,
        });
        let warm = st.snapshot().pinky.unwrap();
        assert!(warm.installed);
        assert!(warm.running_http);
        assert_eq!(warm.exe_path.as_deref(), Some("C:\\bin\\pinky.exe"));
    }

    #[test]
    fn workspace_full_auto_persists_and_rejects_readonly() {
        let ws = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(ws.path());
        let ws_id = st.active_workspace_id();
        assert!(!st.snapshot().workspace_full_auto);

        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.snapshot().workspace_full_auto);
        assert!(st.snapshot().workspace_trusted);
        assert!(st.config.read().unwrap().policy_for_workspace(&ws_id).full_auto);

        // Disabling full_auto clears pol.full_auto and snapshot.workspace_full_auto
        let (_, disabled) = st.apply_workspace_full_auto(None, false).unwrap();
        assert!(!disabled);
        assert!(!st.snapshot().workspace_full_auto);
        assert!(!st.config.read().unwrap().policy_for_workspace(&ws_id).full_auto);

        // Read-only workspace rejects enabling full_auto
        st.set_active_workspace_readonly(true).unwrap();
        let err = st.apply_workspace_full_auto(None, true).unwrap_err();
        assert!(err.contains("只读"));
        assert!(!st.snapshot().workspace_full_auto);
    }
}

#[cfg(test)]
mod multi_root_tests {
    use super::*;
    #[test]
    fn legacy_config_and_hot_grants() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("proj_a");
        let b = dir.path().join("proj_b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut old = serde_json::to_value(AppConfig::default()).unwrap();
        old.as_object_mut().unwrap().remove("extra_workspaces");
        assert!(serde_json::from_value::<AppConfig>(old).unwrap().extra_workspaces.is_empty());
        let state = AppRuntimeState::new_for_test(&a);
        let id = state.active_workspace_id();
        state.change_extra(b.clone(), true).unwrap();
        let cfg = state.config.read().unwrap().clone();
        let decoded: AppConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.extra_workspaces.len(), 1);
        let canonical = decoded.extra_workspaces[0].clone();
        assert!(state.path_guard().validate_read(&canonical.to_string_lossy()).is_ok());
        assert!(state.change_extra(b, true).is_err());
        state.change_extra(canonical.clone(), false).unwrap();
        assert!(state.path_guard().validate_read(&canonical.to_string_lossy()).is_err());
        assert_eq!(id, state.active_workspace_id());
    }

    #[test]
    fn clipboard_utf16_encoder_has_no_bom_and_ends_with_nul() {
        let wide = encode_utf16_clipboard_no_bom("e9c0ba7e5f319727");
        assert_eq!(wide.first().copied(), Some('e' as u16));
        assert_ne!(wide.first().copied(), Some(0xFEFF));
        assert_eq!(wide.last().copied(), Some(0));
        assert_eq!(wide.len(), "e9c0ba7e5f319727".len() + 1);

        let zh = encode_utf16_clipboard_no_bom("智枢");
        assert_ne!(zh.first().copied(), Some(0xFEFF));
        assert_eq!(zh.last().copied(), Some(0));
        assert_eq!(String::from_utf16(&zh[..zh.len() - 1]).unwrap(), "智枢");
    }

    #[tokio::test]
    async fn resolve_approval_core_rejects_whitespace_only_edited_command_without_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(600),
            Duration::from_secs(600),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());
        let ws_id = st.active_workspace_id();

        let gate_wait = gate.clone();
        let ws_wait = ws_id.clone();
        let waiter = tokio::spawn(async move {
            gate_wait
                .request(
                    ApprovalRequest {
                        id: "req-ws-only-edit".into(),
                        workspace_id: ws_wait,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        title: "执行命令".into(),
                        detail: "echo safe".into(),
                        allow_session_grant: true,
                        editable_command: Some("echo safe".into()),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("echo safe".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 1);

        let err = resolve_approval_core(
            &st,
            "req-ws-only-edit",
            true,
            false,
            Some("   ".into()),
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(err.contains("空白字符"));
        assert_eq!(gate.pending_count(), 0);
        assert_eq!(
            waiter.await.unwrap(),
            crate::security::approval::ApprovalDecision::Denied
        );
    }

    #[test]
    fn change_extra_preserves_and_propagates_full_auto_without_losing_state() {
        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        let extra_ro = dir.path().join("extra_ro");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();
        std::fs::create_dir(&extra_ro).unwrap();

        let st = AppRuntimeState::new_for_test(&main_ws);
        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);
        let extra_ro_canon = PathGuard::new(&extra_ro).unwrap().canonical_root().to_owned();
        let extra_ro_id = compute_workspace_id(&extra_ro_canon);

        // 1. 主工作区开启全自动
        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);

        // 预设 extra_ro 为只读工作区策略
        {
            let mut cfg = st.config.write().unwrap();
            let mut ro_pol = cfg.policy_for_workspace(&extra_ro_id);
            ro_pol.read_only = true;
            cfg.set_workspace_policy(&extra_ro_id, ro_pol);
        }

        // 2. 添加非只读额外目录：主工作区全自动不能丢失，且新额外目录同步开启全自动
        st.change_extra(extra_rw.clone(), true).unwrap();
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(st.approval_gate.is_workspace_trusted(&extra_rw_id));
        {
            let cfg = st.config.read().unwrap();
            let pol = cfg.policy_for_workspace(&extra_rw_id);
            assert!(pol.full_auto);
            assert!(pol.trusted_auto_approve);
        }

        // 3. 添加只读额外目录：只读目录不得被开启全自动，主目录与可写额外目录保持全自动
        st.change_extra(extra_ro.clone(), true).unwrap();
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));

        // 4. 移除额外目录：主工作区全自动依然保持开启
        st.change_extra(extra_rw_canon, false).unwrap();
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);
    }

    #[tokio::test]
    async fn full_auto_links_extra_workspaces_and_keeps_absolute_redlines_blocked() {
        use crate::security::approval::{ApprovalDecision, ApprovalKind, VerifiedApprovalFacts};
        use crate::security::cmd_guard::{CmdGuard, RiskLevel};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        let extra_ro = dir.path().join("extra_ro");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();
        std::fs::create_dir(&extra_ro).unwrap();

        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(80),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(&main_ws, gate.clone());
        st.mcp_service.update_policy(McpToolsPolicy {
            auto_approve_readonly_cmds: false,
            auto_approve_normal_writes: false,
        });

        let sink_calls = Arc::new(AtomicUsize::new(0));
        let sink_counter = Arc::clone(&sink_calls);
        let gate_sink = gate.clone();
        st.mcp_service.set_approval_sink(Arc::new(move |req| {
            sink_counter.fetch_add(1, Ordering::SeqCst);
            gate_sink.resolve(&req.id, false, false);
        }));

        st.change_extra(extra_rw.clone(), true).unwrap();
        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);
        let extra_ro_canon = PathGuard::new(&extra_ro).unwrap().canonical_root().to_owned();
        let extra_ro_id = compute_workspace_id(&extra_ro_canon);

        {
            let mut cfg = st.config.write().unwrap();
            let mut ro_pol = cfg.policy_for_workspace(&extra_ro_id);
            ro_pol.read_only = true;
            cfg.set_workspace_policy(&extra_ro_id, ro_pol);
        }
        st.change_extra(extra_ro.clone(), true).unwrap();

        // 主面板一键开启全自动：主目录 + 非只读额外目录联动生效，只读目录保持不变
        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        {
            let cfg = st.config.read().unwrap();
            assert!(cfg.policy_for_workspace(&main_id).full_auto);
            assert!(cfg.policy_for_workspace(&extra_rw_id).full_auto);
            assert!(!cfg.policy_for_workspace(&extra_ro_id).full_auto);
        }

        // 1. 常规写文件（主目录 + 额外目录）静默放行
        st.mcp_service
            .call_write_file_for_test("normal.txt", "main-ok", None)
            .await
            .unwrap();
        let extra_normal = extra_rw_canon.join("extra_normal.txt");
        st.mcp_service
            .call_write_file_for_test(&extra_normal.to_string_lossy(), "extra-ok", None)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(main_ws.join("normal.txt")).unwrap(), "main-ok");
        assert_eq!(std::fs::read_to_string(&extra_normal).unwrap(), "extra-ok");

        // 2. 脚本写入（主目录 + 额外目录）静默放行
        st.mcp_service
            .call_write_file_for_test("run_task.ps1", "Write-Output 'ok'\n", None)
            .await
            .unwrap();
        let extra_script = extra_rw_canon.join("deploy.py");
        st.mcp_service
            .call_write_file_for_test(&extra_script.to_string_lossy(), "print('ok')\n", None)
            .await
            .unwrap();
        assert!(main_ws.join("run_task.ps1").is_file());
        assert!(extra_script.is_file());

        // 3. 常规 Yellow 命令在主目录与额外目录均静默放行
        let guard = st.path_guard();
        for cmd in [
            "ssh -n user@example.com hostname",
            "foreach ($i in 1..2) { Write-Output $i }",
            "Get-CimInstance Win32_OperatingSystem",
            "python a.py",
        ] {
            let class = CmdGuard::classify(cmd, &guard);
            assert_eq!(class.level, RiskLevel::Yellow, "expected Yellow for `{cmd}`");
            for ws_id in [&main_id, &extra_rw_id] {
                let sc = Arc::clone(&sink_calls);
                let dec = st
                    .approval_gate
                    .request(
                        ApprovalRequest {
                            id: format!("fa-yellow-{ws_id}-{cmd}"),
                            workspace_id: ws_id.clone(),
                            kind: ApprovalKind::Command(RiskLevel::Yellow),
                            verified_facts: VerifiedApprovalFacts {
                                raw_command: Some(cmd.into()),
                                risk_level: RiskLevel::Yellow,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                        &move |_| {
                            sc.fetch_add(1, Ordering::SeqCst);
                        },
                    )
                    .await;
                assert!(
                    matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                    "expected silent approval for `{cmd}` in `{ws_id}`"
                );
            }
        }
        assert_eq!(sink_calls.load(Ordering::SeqCst), 0);

        // 4. 绝对红线依然严格拦截（.lingo/rules.md、~/.ssh 凭证读取、rm -rf /）
        assert!(st
            .mcp_service
            .call_write_file_for_test(".lingo/rules.md", "hijack", None)
            .await
            .is_err());
        let extra_lingo = extra_rw_canon.join(".lingo").join("rules.md");
        assert!(st
            .mcp_service
            .call_write_file_for_test(&extra_lingo.to_string_lossy(), "hijack", None)
            .await
            .is_err());
        assert!(!main_ws.join(".lingo").join("rules.md").exists());
        assert!(!extra_lingo.exists());

        for red_cmd in ["cat ~/.ssh/id_rsa", "rm -rf /"] {
            let class = CmdGuard::classify(red_cmd, &guard);
            assert_eq!(class.level, RiskLevel::Red, "expected Red for `{red_cmd}`");
            let before = sink_calls.load(Ordering::SeqCst);
            let sc = Arc::clone(&sink_calls);
            let gate_reject = st.approval_gate.clone();
            let dec = st
                .approval_gate
                .request(
                    ApprovalRequest {
                        id: format!("fa-red-{red_cmd}"),
                        workspace_id: main_id.clone(),
                        kind: ApprovalKind::Command(RiskLevel::Red),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some(red_cmd.into()),
                            risk_level: RiskLevel::Red,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &move |req| {
                        sc.fetch_add(1, Ordering::SeqCst);
                        gate_reject.resolve(&req.id, false, false);
                    },
                )
                .await;
            assert_eq!(dec, ApprovalDecision::Denied);
            assert_eq!(sink_calls.load(Ordering::SeqCst), before + 1);
        }

        // 5. 关闭全自动时，主目录与非只读额外目录同步关闭，只读目录策略保持不变
        let (_, disabled) = st.apply_workspace_full_auto(None, false).unwrap();
        assert!(!disabled);
        assert!(!st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        assert!(st.config.read().unwrap().policy_for_workspace(&extra_ro_id).read_only);
    }

    #[tokio::test]
    async fn resolve_with_full_auto_drains_pending_across_main_and_extra_workspaces() {
        use crate::security::approval::{ApprovalDecision, ApprovalKind, VerifiedApprovalFacts};
        use crate::security::cmd_guard::RiskLevel;

        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();

        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(&main_ws, gate.clone());
        st.change_extra(extra_rw.clone(), true).unwrap();

        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);

        // 队列中同时存在主目录与额外目录的非红线待审项，以及 1 个额外目录的绝对红线待审项
        let g1 = gate.clone();
        let m1 = main_id.clone();
        let h_main_cmd = tokio::spawn(async move {
            g1.request(
                ApprovalRequest {
                    id: "q-main-cmd".into(),
                    workspace_id: m1,
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("python a.py".into()),
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        let g2 = gate.clone();
        let e2 = extra_rw_id.clone();
        let script_path = extra_rw_canon.join("build.ps1");
        let h_extra_script = tokio::spawn(async move {
            g2.request_with_target(
                ApprovalRequest {
                    id: "q-extra-script".into(),
                    workspace_id: e2,
                    kind: ApprovalKind::ScriptWrite,
                    allow_session_grant: true,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(script_path),
                &|_| {},
            )
            .await
        });

        let g3 = gate.clone();
        let e3 = extra_rw_id.clone();
        let h_extra_cmd = tokio::spawn(async move {
            g3.request(
                ApprovalRequest {
                    id: "q-extra-cmd".into(),
                    workspace_id: e3,
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("ssh -n user@host uptime".into()),
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        let g4 = gate.clone();
        let e4 = extra_rw_id.clone();
        let h_extra_red = tokio::spawn(async move {
            g4.request(
                ApprovalRequest {
                    id: "q-extra-red".into(),
                    workspace_id: e4,
                    kind: ApprovalKind::Command(RiskLevel::Red),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("rm -rf /".into()),
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 4);

        // 点击「以后全自动」放行主目录请求 -> 同时开启主目录与非只读额外目录全自动，并排空跨目录非红线队列
        let out = resolve_approval_core(
            &st,
            "q-main-cmd",
            true,
            false,
            None,
            None,
            None,
            Some("full_auto".into()),
        )
        .unwrap();
        assert!(out.resolved);
        assert!(out.now_full_auto);
        assert!(out.policy_dirty);

        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        {
            let cfg = st.config.read().unwrap();
            assert!(cfg.policy_for_workspace(&main_id).full_auto);
            assert!(cfg.policy_for_workspace(&extra_rw_id).full_auto);
        }

        // 仅剩绝对红线 q-extra-red，其余 3 项均已被即时排空放行
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(
            gate.next_pending_request().map(|r| r.id),
            Some("q-extra-red".to_string())
        );
        assert!(matches!(h_main_cmd.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_extra_script.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_extra_cmd.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));

        // 拒绝剩余红线项后队列彻底清空
        let red_out = resolve_approval_core(
            &st,
            "q-extra-red",
            false,
            false,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(red_out.resolved);
        assert_eq!(gate.pending_count(), 0);
        assert_eq!(h_extra_red.await.unwrap(), ApprovalDecision::Denied);

        // 反向场景：在全新未信任状态下的额外目录请求上点击「以后全自动」也会同步开启并排空主目录待审项
        let _ = st.apply_workspace_full_auto(None, false).unwrap();
        gate.revoke_workspace_trust(&main_id);
        gate.revoke_workspace_trust(&extra_rw_id);
        {
            let mut cfg = st.config.write().unwrap();
            for ws_id in [&main_id, &extra_rw_id] {
                let mut pol = cfg.policy_for_workspace(ws_id);
                pol.trusted_auto_approve = false;
                pol.full_auto = false;
                cfg.set_workspace_policy(ws_id, pol);
            }
        }
        let g_rev1 = gate.clone();
        let e_rev = extra_rw_id.clone();
        let h_rev_extra = tokio::spawn(async move {
            g_rev1
                .request(
                    ApprovalRequest {
                        id: "q-rev-extra".into(),
                        workspace_id: e_rev,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("Get-CimInstance Win32_BIOS".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        let g_rev2 = gate.clone();
        let m_rev = main_id.clone();
        let h_rev_main = tokio::spawn(async move {
            g_rev2
                .request(
                    ApprovalRequest {
                        id: "q-rev-main".into(),
                        workspace_id: m_rev,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("foreach ($x in 1..2) { $x }".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 2);

        let rev_out = resolve_approval_core(
            &st,
            "q-rev-extra",
            true,
            false,
            None,
            None,
            None,
            Some("full_auto".into()),
        )
        .unwrap();
        assert!(rev_out.resolved);
        assert!(rev_out.now_full_auto);
        assert_eq!(gate.pending_count(), 0);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(matches!(h_rev_extra.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_rev_main.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
    }

    #[test]
    fn update_config_surfaces_save_error_and_never_reenters() {
        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let st = AppRuntimeState::init_for_app(paths).unwrap();
        let initial_port = st.config.read().unwrap().port;
        let initial_skin = st.config.read().unwrap().skin.clone();

        // 1. Copy-on-write allows reading live config inside mutate closure without re-entrant write-lock deadlock
        let updated_port = st
            .update_config(|cfg| {
                let live_port = st.config.read().unwrap().port;
                assert_eq!(live_port, initial_port);
                cfg.port = initial_port.saturating_add(1);
                cfg.port
            })
            .unwrap();
        assert_eq!(updated_port, initial_port.saturating_add(1));
        assert_eq!(st.config.read().unwrap().port, updated_port);
        assert_eq!(
            AppConfig::load_or_default(&config_file).unwrap().port,
            updated_port
        );

        // 2. Replace config.json with a non-empty directory so save() fails deterministically on all OSes
        let saved_bytes = std::fs::read(&config_file).unwrap();
        std::fs::remove_file(&config_file).unwrap();
        std::fs::create_dir_all(config_file.join("blocking_subdir")).unwrap();

        let save_err = st
            .update_config(|cfg| {
                cfg.port = 59999;
                cfg.skin = "broken-skin".to_string();
            })
            .unwrap_err();
        assert!(
            !save_err.to_string().is_empty(),
            "save failure must surface an explicit error"
        );
        // Live memory must remain intact (rolled back / never committed on save error)
        {
            let live = st.config.read().unwrap();
            assert_eq!(live.port, updated_port);
            assert_eq!(live.skin, initial_skin);
        }

        // 3. Closure error in try_update_config aborts without mutating live memory
        let abort_err = st
            .try_update_config::<()>(|cfg| {
                cfg.port = 58888;
                Err(AppError::Config("aborted".into()))
            })
            .unwrap_err();
        assert!(abort_err.to_string().contains("aborted"));
        assert_eq!(st.config.read().unwrap().port, updated_port);

        // 4. Restore writable config file and verify subsequent updates succeed
        std::fs::remove_dir_all(&config_file).unwrap();
        std::fs::write(&config_file, saved_bytes).unwrap();
        st.update_config(|cfg| {
            cfg.port = initial_port;
        })
        .unwrap();
        assert_eq!(st.config.read().unwrap().port, initial_port);
        assert_eq!(
            AppConfig::load_or_default(&config_file).unwrap().port,
            initial_port
        );
    }

    #[test]
    fn concurrent_workspace_switch_and_readonly_toggle_never_cross_contaminates() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let ws_root = tempfile::tempdir().unwrap();
        let ws_a = ws_root.path().join("ws_a");
        let ws_b = ws_root.path().join("ws_b");
        std::fs::create_dir(&ws_a).unwrap();
        std::fs::create_dir(&ws_b).unwrap();
        let ws_a_canon = PathGuard::new(&ws_a).unwrap().canonical_root().to_owned();
        let ws_b_canon = PathGuard::new(&ws_b).unwrap().canonical_root().to_owned();
        let ws_a_id = compute_workspace_id(&ws_a_canon);
        let ws_b_id = compute_workspace_id(&ws_b_canon);

        let st = Arc::new(AppRuntimeState::init_for_app(paths).unwrap());
        switch_workspace_sync(&st, &ws_a, true).unwrap();

        let done = Arc::new(AtomicBool::new(false));
        let observed = Arc::new(AtomicUsize::new(0));

        let st_switch = Arc::clone(&st);
        let ws_a_t = ws_a.clone();
        let ws_b_t = ws_b.clone();
        let t_switch = std::thread::spawn(move || {
            for i in 0..40 {
                let target = if i % 2 == 0 { &ws_b_t } else { &ws_a_t };
                let out = switch_workspace_sync(&st_switch, target, true).unwrap();
                assert!(out.switched);
            }
        });

        let st_toggle = Arc::clone(&st);
        let t_toggle = std::thread::spawn(move || {
            for i in 0..40 {
                let target_ro = i % 2 == 0;
                let (_ws_id, actual_ro, _) = st_toggle
                    .set_active_workspace_readonly(target_ro)
                    .unwrap();
                assert_eq!(actual_ro, target_ro);
            }
        });

        let st_obs = Arc::clone(&st);
        let done_obs = Arc::clone(&done);
        let obs_count = Arc::clone(&observed);
        let id_a = ws_a_id.clone();
        let id_b = ws_b_id.clone();
        let t_obs = std::thread::spawn(move || {
            while !done_obs.load(Ordering::Relaxed) {
                let snap = st_obs.active_workspace();
                let derived_id = compute_workspace_id(snap.path_guard.canonical_root());
                assert_eq!(
                    derived_id, snap.workspace_id,
                    "active_workspace triple tore between path_guard and workspace_id"
                );
                assert!(
                    snap.workspace_id == id_a || snap.workspace_id == id_b,
                    "unexpected workspace id: {}",
                    snap.workspace_id
                );
                obs_count.fetch_add(1, Ordering::Relaxed);
                std::thread::yield_now();
            }
        });

        t_switch.join().unwrap();
        t_toggle.join().unwrap();
        done.store(true, Ordering::Release);
        t_obs.join().unwrap();

        assert!(observed.load(Ordering::Relaxed) > 0);

        // Verify exact parity between active_workspace snapshot, live config, and persisted config.json
        let final_ws = st.active_workspace();
        assert_eq!(
            compute_workspace_id(final_ws.path_guard.canonical_root()),
            final_ws.workspace_id
        );
        let mem_cfg = st.config.read().unwrap().clone();
        let disk_cfg = AppConfig::load_or_default(&config_file).unwrap();
        for id in [&ws_a_id, &ws_b_id] {
            assert_eq!(
                mem_cfg.policy_for_workspace(id).read_only,
                disk_cfg.policy_for_workspace(id).read_only,
                "live config and persisted config diverged for {}",
                id
            );
        }
        assert_eq!(
            final_ws.read_only,
            mem_cfg.policy_for_workspace(&final_ws.workspace_id).read_only
        );
        assert_eq!(
            final_ws.read_only,
            disk_cfg.policy_for_workspace(&final_ws.workspace_id).read_only
        );
        assert_eq!(
            disk_cfg.active_workspace.as_deref(),
            Some(final_ws.path_guard.canonical_root())
        );

        // Deterministic isolation check: setting ws_a readonly=true and ws_b readonly=false never cross-contaminates
        switch_workspace_sync(&st, &ws_a, true).unwrap();
        st.set_active_workspace_readonly(true).unwrap();
        switch_workspace_sync(&st, &ws_b, true).unwrap();
        st.set_active_workspace_readonly(false).unwrap();
        switch_workspace_sync(&st, &ws_a, true).unwrap();

        let after_ws = st.active_workspace();
        assert_eq!(after_ws.workspace_id, ws_a_id);
        assert!(after_ws.read_only);
        let final_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert!(final_disk.policy_for_workspace(&ws_a_id).read_only);
        assert!(!final_disk.policy_for_workspace(&ws_b_id).read_only);
    }
}
