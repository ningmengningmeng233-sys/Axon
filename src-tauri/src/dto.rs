use crate::config::model::{default_ui_locale, UpdatePolicy};
use crate::config::{
    AppConfig, AppearanceConfig, LegacyImportPreview, ProxyMode, TunnelKind,
};
use crate::log_vault::ActivityEvent;
use crate::security::{
    approval::{ApprovalKind, VerifiedApprovalFacts},
    cmd_guard::RiskLevel,
};
use crate::tunnel::TunnelState;
pub use crate::updater::{UpdateStateKind, UpdateStatusDto};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
    #[serde(default)]
    pub onboarding_profile: Option<String>,
    #[serde(default)]
    pub update_policy: UpdatePolicy,
    #[serde(default = "default_ui_locale")]
    pub ui_locale: String,
    #[serde(default)]
    pub build_edition: String,
    #[serde(default)]
    pub feat_agent_rules: bool,
    #[serde(default)]
    pub feat_multi_instance: bool,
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
    #[serde(default)]
    pub cloudflare_protocol: Option<String>,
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
    #[serde(default)]
    pub onboarding_profile: Option<String>,
    #[serde(default)]
    pub update_policy: Option<UpdatePolicy>,
    #[serde(default)]
    pub ui_locale: Option<String>,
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
pub struct DashboardCloseCheckPayload {
    pub close_req_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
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
    #[serde(default)]
    pub available_update_version: Option<String>,
}
