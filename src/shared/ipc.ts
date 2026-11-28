import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export type TunnelKind = 'ngrok' | 'cloudflare' | 'tailscale' | 'custom' | 'none';
export type ProxyMode = 'auto' | 'direct' | 'system' | { custom: string };
export type RiskLevel = 'Green' | 'Yellow' | 'Red';
export type ThemeMode = 'dark' | 'obsidian' | 'light';

export interface StealthConfig {
  edge_peek: boolean;
  hide_fullscreen: boolean;
  capture_stealth: boolean;
}

export interface WorkspaceBookmark {
  workspace_id: string;
  path: string;
  read_only: boolean;
  last_used_unix: number;
}

export interface WorkspaceSafetyPolicy {
  read_only: boolean;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
}

export interface AppConfig {
  active_workspace: string | null;
  recent_workspaces: WorkspaceBookmark[];
  tunnel_kind: TunnelKind;
  proxy_mode: ProxyMode;
  port: number;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
  kill_switch_shortcut: string;
  stealth: StealthConfig;
  skin: string;
  theme: ThemeMode;
  workspace_policies: Record<string, WorkspaceSafetyPolicy>;
  ngrok_domain: string | null;
  custom_tunnel_url: string | null;
  custom_tunnel_kind: string | null;
  custom_tunnel_bin: string | null;
  custom_tunnel_server: string | null;
  custom_tunnel_config: string | null;
  cf_named_tunnel: boolean;
  auto_connect: boolean;
  show_ball: boolean;
  ball_position: [number, number] | null;
}

export type TunnelState =
  | { phase: 'Off' }
  | { phase: 'Starting' }
  | { phase: 'Probing'; public_url: string }
  | { phase: 'Online'; public_url: string; latency_ms: number }
  | { phase: 'DegradedReconnecting'; attempt: number; reason: string }
  | { phase: 'Error'; message: string; suggestion: string };

export interface ActivityEvent {
  id: string;
  ts_unix_ms: number;
  workspace_id: string;
  tool: string;
  summary: string;
  status: 'Running' | 'Success' | 'Denied' | 'Unchanged' | 'Failed';
  checkpoint_id: string | null;
  diff_preview: string | null;
}

export interface OAuthClientSummary {
  client_id: string;
  name: string;
  read_only: boolean;
  expires_at_unix: number;
}

export interface AppStateSnapshot {
  config: AppConfig;
  theme: ThemeMode;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
  active_workspace_id: string;
  active_workspace_readonly: boolean;
  workspace_trusted?: boolean;
  mcp_local_url: string;
  mcp_endpoint_url: string;
  mcp_token_masked: string;
  tunnel_state: TunnelState;
  active_tunnel_kind?: TunnelKind | null;
  kill_switched: boolean;
  active_jobs_count: number;
  pending_approvals_count: number;
  oauth_window_open: boolean;
  oauth_clients: OAuthClientSummary[];
  recent_activities: ActivityEvent[];
  is_portable: boolean;
  needs_reauth_notice: boolean;
  has_ngrok_token: boolean;
  has_cf_token: boolean;
  has_custom_token: boolean;
}

export interface TokenToolEntry {
  name: string;
  calls: number;
  tokens: number;
  saved_tokens: number;
  share: number;
  read_context?: number;
  cmd_output?: number;
  tool_args?: number;
}

export interface TokenHeatmapDay {
  date: string;
  tokens: number;
  saved_tokens: number;
  calls: number;
  weekday: number;
}

export interface TokenTrendPoint {
  label: string;
  tokens: number;
  saved_tokens: number;
}

export interface TokenScopeStats {
  total_tokens: number;
  read_context: number;
  cmd_output: number;
  tool_args: number;
  saved_tokens: number;
  call_count: number;
  tools: TokenToolEntry[];
  trend: TokenTrendPoint[];
}

export interface TokenStatsSnapshot {
  session: TokenScopeStats;
  today: TokenScopeStats;
  total: TokenScopeStats;
  heatmap?: TokenHeatmapDay[];
  rate_tok_per_min: number;
  updated_at_ms: number;
}

export interface WorkspaceRulesPayload {
  workspace_id: string;
  workspace_name: string;
  root_path: string;
  ignore_text: string;
  rules_text: string;
  ignore_exists: boolean;
  rules_exists: boolean;
  active_rules_source: string | null;
}

export interface SwitchWorkspaceOutcome {
  switched: boolean;
  requires_job_confirm: boolean;
  active_job_count: number;
  workspace_id: string;
  previous_workspace_id: string | null;
  target_path?: string | null;
}

export interface NetDiagReport {
  system_proxy: string | null;
  clash_fake_ip_detected: boolean;
  dns_samples: [string, string][];
  tcp_443_direct_ms: number | null;
  tcp_443_proxy_ms: number | null;
  suggested_clash_rules: string;
}

export interface LegacyImportPreview {
  workspace: string | null;
  tunnel_kind: TunnelKind | null;
  ngrok_domain: string | null;
  skin: string | null;
  has_ngrok_token: boolean;
  has_cf_token: boolean;
}

export interface LegacyImportApplyOutcome {
  preview: LegacyImportPreview;
  workspace_applied: boolean;
  tunnel_applied: boolean;
  secrets_imported: boolean;
  snapshot: AppStateSnapshot;
}

export interface ApprovalRequestPayload {
  id: string;
  workspace_id: string;
  kind: unknown;
  risk_level: RiskLevel;
  title: string;
  detail: string;
  diff_preview: string | null;
  allow_session_grant: boolean;
  timeout_secs: number;
  editable_command?: string | null;
}

export interface BallStateEvent {
  tunnel_kind: TunnelKind;
  tunnel_phase: string;
  has_working_job: boolean;
  has_pending_approval: boolean;
  kill_switched: boolean;
  label: string;
  skin: string;
  edge_peek: boolean;
  latency_ms?: number | null;
  rate_tok_per_min?: number;
  workspace_trusted?: boolean;
}

export type BallProgressKind = 'read' | 'write' | 'done' | 'approval' | 'warn';

export interface BallProgressEvent {
  label: string;
  kind: BallProgressKind | string;
  ttl_ms: number;
}

export interface SaveSettingsPayload {
  tunnel_kind?: TunnelKind;
  proxy_mode?: ProxyMode;
  port?: number;
  auto_approve_readonly_cmds?: boolean;
  auto_approve_normal_writes?: boolean;
  skin?: string;
  theme?: ThemeMode;
  ngrok_domain?: string | null;
  custom_tunnel_url?: string | null;
  custom_tunnel_kind?: string | null;
  custom_tunnel_bin?: string | null;
  custom_tunnel_server?: string | null;
  custom_tunnel_config?: string | null;
  cf_named_tunnel?: boolean;
  auto_connect?: boolean;
  show_ball?: boolean;
  ngrok_authtoken?: string | null;
  cloudflare_token?: string | null;
  custom_token?: string | null;
}

export const TAURI_EVENTS = {
  BALL_STATE: 'ball://state',
  ACTIVITY_EVENT: 'activity://event',
  APPROVAL_REQUEST: 'approval://request',
  TUNNEL_STATE: 'tunnel://state',
  TOKEN_STATS: 'token://stats',
  BALL_PROGRESS: 'ball://progress',
  BALL_DROP_HOVER: 'ball://drop-hover',
  BALL_CUSTOM_SKIN: 'ball://custom-skin',
  BALL_DRAG_ENDED: 'ball://drag-ended',
  WORKSPACE_CHANGED: 'workspace://changed',
} as const;

export function formatIpcError(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e instanceof Error) return e.message;
  if (e && typeof e === 'object') {
    const vals = Object.values(e as Record<string, unknown>).filter(
      (v): v is string => typeof v === 'string' && v.trim().length > 0,
    );
    if (vals.length > 0) return vals.join('：');
  }
  return String(e);
}

async function invokeCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (typeof window === 'undefined') throw new Error(`IPC ${cmd} outside browser`);
  return invoke<T>(cmd, args);
}

export function warmIpc(): void {}

export async function listenEvent<T>(eventName: string, handler: (payload: T) => void): Promise<() => void> {
  if (typeof window === 'undefined') return () => {};
  return listen<T>(eventName, (ev) => handler(ev.payload));
}

const z = <T>(cmd: string) => () => invokeCmd<T>(cmd);
const c = invokeCmd;

export const ipc = {
  getAppState: z<AppStateSnapshot>('get_app_state'),
  switchWorkspace: (newRoot: string, terminateOldJobs: boolean) => c<SwitchWorkspaceOutcome>('switch_workspace', { newRoot, terminateOldJobs }),
  toggleWorkspaceReadonly: (readOnly: boolean) => c<boolean>('toggle_workspace_readonly', { readOnly }),
  triggerKillSwitch: z<void>('trigger_kill_switch'),
  releaseKillSwitch: z<void>('release_kill_switch'),
  startTunnel: (kind?: TunnelKind) => c<TunnelState>('start_tunnel', { kind: kind ?? null }),
  stopTunnel: z<TunnelState>('stop_tunnel'),
  saveSettings: (payload: SaveSettingsPayload) => c<AppStateSnapshot>('save_settings', { payload }),
  runNetDiag: z<NetDiagReport>('run_net_diag'),
  startOAuthPairing: (ttlSecs = 300) => c<{ pin: string; expires_in_secs: number }>('start_oauth_pairing', { ttlSecs }),
  revokeOAuthClient: (clientId: string) => c<boolean>('revoke_oauth_client', { clientId }),
  getPendingApproval: z<ApprovalRequestPayload | null>('get_pending_approval'),
  clearBallCustomSkin: z<void>('clear_ball_custom_skin'),
  resolveApproval: (
    id: string,
    approved: boolean,
    rememberSession: boolean,
    editedCommand?: string | null,
    trustWorkspace = false,
  ) => c<boolean>('resolve_approval', { id, approved, rememberSession, editedCommand: editedCommand ?? null, trustWorkspace }),
  setWorkspaceTrust: (trusted: boolean) => c<boolean>('set_workspace_trust', { trusted }),
  focusApprovalWindow: z<boolean>('focus_approval_window'),
  undoCheckpoint: (checkpointId?: string, recentMinutes?: number) =>
    c<string[]>('undo_checkpoint', { checkpointId: checkpointId ?? null, recentMinutes: recentMinutes ?? null }),
  setBallStealthOptions: (stealth: StealthConfig) => c<StealthConfig>('set_ball_stealth_options', { stealth }),
  expandBallWindow: (expanded: boolean, togglePanel = false) => c<void>('expand_ball_window', { expanded, togglePanel }),
  beginBallDrag: z<boolean>('begin_ball_drag'),
  updateBallDrag: (dx: number, dy: number) => c<void>('update_ball_drag', { dx, dy }),
  endBallDrag: z<[number, number] | null>('end_ball_drag'),
  showBallContextMenu: z<void>('show_ball_context_menu'),
  pickWorkspaceFolder: z<SwitchWorkspaceOutcome | null>('pick_workspace_folder'),
  openPathInExplorer: (target: 'workspace' | 'logs') => c<void>('open_path_in_explorer', { target }),
  applyLegacyImport: (legacyPath?: string) => c<LegacyImportApplyOutcome>('apply_legacy_import', { legacyPath: legacyPath ?? null }),
  resetMcpToken: z<AppStateSnapshot>('reset_mcp_token'),
  getRecentLogs: z<string[]>('get_recent_logs'),
  getAutostart: z<boolean>('get_autostart'),
  setAutostart: (enabled: boolean) => c<boolean>('set_autostart', { enabled }),
  getTokenStats: z<TokenStatsSnapshot>('get_token_stats'),
  getWorkspaceRules: z<WorkspaceRulesPayload>('get_workspace_rules'),
  saveWorkspaceRules: (ignoreText: string, rulesText: string) =>
    c<WorkspaceRulesPayload>('save_workspace_rules', { ignore_text: ignoreText, rules_text: rulesText }),
  hideMainWindow: () => c<void>('plugin:window|hide', { label: 'main' }),
  hideApproveWindow: () => c<void>('plugin:window|hide', { label: 'approve' }),
  quitApp: z<void>('quit_app'),
};
