#[cfg(all(windows, test))]
#[link(name = "resource", kind = "static", modifiers = "+whole-archive")]
extern "C" {}

#[cfg(feature = "agent-rules")]
pub mod agent_rules;
pub mod config;
pub mod crash_guard;
pub mod diagnostics;
pub mod engines;
#[cfg(feature = "private-ext")]
pub mod env_shield;
pub mod fs_ops;
pub mod graceful_exit;
pub mod hub;
pub mod i18n;
pub mod infra;
pub mod log_vault;
pub mod mcp;
pub mod monitor;
#[cfg(feature = "multi-instance")]
pub mod multi_instance;
pub mod native_host;
pub mod platform;
pub mod remote_config;
pub mod security;
pub mod token_stats;
pub mod tunnel;
pub mod updater;
#[cfg(feature = "private-ext")]
pub mod webquota;

mod approval_flow;
mod ball;
mod bootstrap;
mod commands;
mod config_writer;
mod dto;
mod events;
pub(crate) mod ext;
mod integrity;
mod ipc;
mod native_backend;
mod state;
mod tray;
mod windows;
mod workspace;

pub use crate::mcp::tools::delegate_gemini::{
    DelegateOverviewDto, DelegateTaskState, DelegateTaskSummaryDto,
};
pub use crate::mcp::tools::worktree_sandbox::{
    WorktreeActionResultDto, WorktreeMergePreviewDto, WorktreeSandboxItemDto,
};
pub use crate::mcp::tools::BallProgressPayload;
pub use axon_core::crypto_util;
pub use axon_core::AppError;
pub use axon_fingerprint as fingerprint;

pub use approval_flow::{approval_payload_from_request, handle_approve_window_close_requested};
pub use ball::{
    build_ball_menu_state_from_tunnel, classify_orb_drop, prepare_drop_send_muse, OrbDropAction,
};
pub use config::model::UpdatePolicy;
pub use dto::{
    AppStateSnapshot, AppearanceUpdatedPayload, ApprovalRequestEventPayload, AwayReadinessEnv,
    BallMenuState, BallPrefsPayload, BallStatePayload, DashboardCloseCheckPayload,
    DashboardTabPayload, ExportUsageReportResult, GeminiTokenIssueResult, LegacyImportApplyOutcome,
    McpClientConnectedEvent, OAuthClientSummary, OAuthPairingStartResponse, RollbackSessionResult,
    SaveSettingsPayload, SwitchWorkspaceOutcome, UpdateStateKind, UpdateStatusDto,
    WorkspaceRulesPayload,
};
pub use events::{
    EVENT_ACTIVITY, EVENT_APPEARANCE_UPDATED, EVENT_APPROVAL_REQUEST, EVENT_BALL_CUSTOM_SKIN,
    EVENT_BALL_DRAG_ENDED, EVENT_BALL_DROP_HOVER, EVENT_BALL_LIVE_PULSE, EVENT_BALL_MENU_OPEN,
    EVENT_BALL_PASSTHROUGH, EVENT_BALL_PREFS_UPDATED, EVENT_BALL_PROGRESS, EVENT_BALL_STATE,
    EVENT_BALL_VISIBILITY, EVENT_BRIDGE_FINGERPRINT_UPDATED, EVENT_DASHBOARD_CLOSE_CHECK,
    EVENT_DASHBOARD_RULES_NAV, EVENT_DASHBOARD_TAB, EVENT_LOCALE_CHANGED, EVENT_MCP_CONNECTED,
    EVENT_MCP_UNAUTHORIZED, EVENT_MONITOR_UPDATED, EVENT_OPEN_SETTINGS,
    EVENT_REMOTE_CONFIG_UPDATED, EVENT_TASK_COMPLETED, EVENT_TOKEN_STATS, EVENT_TUNNEL_STATE,
    EVENT_UPDATE_STATUS, EVENT_WORKSPACE_CHANGED,
};
pub use state::{ActiveWorkspace, AppRuntimeState};
pub use workspace::{switch_workspace, switch_workspace_sync};

#[cfg(test)]
pub(crate) use approval_flow::resolve_approval_core;
pub(crate) use windows::request_graceful_exit;

pub fn run() {
    bootstrap::run();
}
