import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export type TunnelKind = 'ngrok' | 'cloudflare' | 'tailscale' | 'custom' | 'none';
export type ProxyMode = 'auto' | 'direct' | 'system' | { custom: string };
export type RiskLevel = 'Green' | 'Yellow' | 'Red';
export type ThemeMode = 'dark' | 'obsidian' | 'light';

export type WindowBehavior = 'topmost' | 'normal' | 'desktop';
export type WindowsBackdrop = 'acrylic' | 'blur';
export type CurrencyCode = 'CNY' | 'USD';
export type UsagePeriodKey = 'today' | 'week' | 'last7d' | 'month' | 'last30d' | 'all';
export type HomeModuleId = 'overview' | 'limits' | 'clients' | 'heatmap' | 'sessions';
export type DashboardTab = 'overview' | 'trends' | 'clients' | 'sessions';
export type ExportFormat = 'csv' | 'json' | 'html';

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

export interface AppearanceConfig {
  theme_preset: string;
  glass_opacity: number;
  glass_blur: number;
  ui_zoom: number;
  windows_backdrop: WindowsBackdrop;
  accent_color: string | null;
  background_image: string | null;
  background_opacity: number;
}

export interface HomeModulePref {
  id: HomeModuleId;
  visible: boolean;
}

export interface MonitorConfig {
  currency: CurrencyCode;
  default_period: UsagePeriodKey;
  refresh_interval_sec: number;
  enabled_clients: string[];
  enabled_limit_providers: string[];
  home_modules: HomeModulePref[];
  dismissed_tm_import: boolean;
  imported_tm_at_unix: number | null;
}

export const DEFAULT_APPEARANCE_CONFIG: AppearanceConfig = {
  theme_preset: 'smoked-glass',
  glass_opacity: 68,
  glass_blur: 32,
  ui_zoom: 100,
  windows_backdrop: 'acrylic',
  accent_color: null,
  background_image: null,
  background_opacity: 28,
};

export const DEFAULT_HOME_MODULE_PREFS: HomeModulePref[] = [
  { id: 'overview', visible: true },
  { id: 'limits', visible: true },
  { id: 'clients', visible: true },
  { id: 'heatmap', visible: true },
  { id: 'sessions', visible: true },
];

export const DEFAULT_MONITOR_CONFIG: MonitorConfig = {
  currency: 'CNY',
  default_period: 'today',
  refresh_interval_sec: 60,
  enabled_clients: [],
  enabled_limit_providers: [],
  home_modules: DEFAULT_HOME_MODULE_PREFS.map((item) => ({ ...item })),
  dismissed_tm_import: false,
  imported_tm_at_unix: null,
};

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
  window_behavior: WindowBehavior;
  toggle_panel_shortcut: string;
  edge_dock_enabled: boolean;
  edge_dock_side: 'left' | 'right';
  auto_reconnect_tunnel: boolean;
  last_active_tunnel_kind: TunnelKind | null;
  panel_bounds: [number, number, number, number] | null;
  appearance: AppearanceConfig;
  monitor: MonitorConfig;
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

export interface ModelUsageItem {
  model: string;
  provider: string;
  client_id: string;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  reasoning_tokens: number;
  total_tokens: number;
  cost_usd: number;
  message_count: number;
  ms_per_1k_tokens: number | null;
}

export interface ClientUsageItem {
  id: string;
  label: string;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  total_tokens: number;
  cost_usd: number;
  message_count: number;
  ms_per_1k_tokens: number | null;
  source: 'tokscale' | 'local_runtime' | 'lingoball' | 'imported';
  models: ModelUsageItem[];
}

export interface DailyUsageBucket {
  date: string;
  weekday: number;
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cost_usd: number;
  message_count: number;
  by_client: Record<string, number>;
  by_client_cost: Record<string, number>;
}

export interface PeriodMonitorStats {
  period: UsagePeriodKey;
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  reasoning_tokens: number;
  cost_usd: number;
  message_count: number;
  cache_hit_ratio: number;
  clients: ClientUsageItem[];
  models: ModelUsageItem[];
}

export interface LimitWindowItem {
  label: string;
  used_percent: number;
  remaining_percent: number;
  reset_at_unix: number | null;
  reset_text: string;
  balance_text: string | null;
  burn_rate_per_hour: number | null;
}

export interface LimitProviderStatus {
  id: string;
  label: string;
  status: 'ok' | 'cached' | 'unconfigured' | 'error';
  plan_label: string | null;
  windows: LimitWindowItem[];
  error_message: string | null;
  updated_at_ms: number;
  has_credential: boolean;
  credential_source: 'local_auto' | 'imported' | 'manual' | 'none';
}

export interface MonitorSummaryKpis {
  active_days: number;
  current_streak: number;
  longest_streak: number;
  peak_day_date: string | null;
  peak_day_tokens: number;
  top_client_id: string | null;
  top_client_label: string | null;
  top_model: string | null;
  lingoball_saved_tokens: number;
  lingoball_calls: number;
}

export interface LocalRuntimeInfo {
  id: string;
  label: string;
  running: boolean;
  loaded_models: string[];
}

export interface MonitorSnapshot {
  loading: boolean;
  tokscale_available: boolean;
  tokscale_version: string | null;
  currency: CurrencyCode;
  usd_to_cny: number;
  rate_source: 'live' | 'cached' | 'fallback';
  periods: Record<UsagePeriodKey, PeriodMonitorStats>;
  daily_history: DailyUsageBucket[];
  limits: LimitProviderStatus[];
  kpis: MonitorSummaryKpis;
  local_runtimes: LocalRuntimeInfo[];
  last_scan_ms: number;
  last_error: string | null;
}

export interface TokenMonitorImportInfo {
  detected: boolean;
  source_dir: string | null;
  history_days: number;
  credentials_count: number;
  has_settings: boolean;
  already_imported: boolean;
  dismissed: boolean;
}

export interface TokenMonitorImportResult {
  imported_days: number;
  imported_credentials: number;
  imported_settings: boolean;
  message: string;
}

export interface ActivitySessionGroup {
  session_id: string;
  workspace_id: string;
  started_at_ms: number;
  ended_at_ms: number;
  total_steps: number;
  mutating_steps: number;
  failed_steps: number;
  checkpoint_ids: string[];
  files_touched: string[];
  events: ActivityEvent[];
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

export interface AppearanceUpdatedPayload {
  theme: ThemeMode;
  appearance: AppearanceConfig;
}

export interface DashboardTabPayload {
  tab: DashboardTab;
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
  MONITOR_UPDATED: 'lingoball://monitor-updated',
  APPEARANCE_UPDATED: 'lingoball://appearance-updated',
  DASHBOARD_TAB: 'lingoball://dashboard-tab',
} as const;

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function formatIpcError(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e instanceof Error) return e.message;
  if (e && typeof e === 'object') {
    const vals = Object.values(e).filter(
      (v): v is string => typeof v === 'string' && v.trim().length > 0,
    );
    if (vals.length > 0) return vals.join('：');
  }
  return String(e);
}

async function invokeCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error(`IPC ${cmd} 仅在桌面运行时可用`);
  }
  return invoke<T>(cmd, args);
}

export function warmIpc(): void {}

export async function listenEvent<T>(eventName: string, handler: (payload: T) => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<T>(eventName, (ev) => handler(ev.payload));
}

const z = <T>(cmd: string) => () => invokeCmd<T>(cmd);
const c = invokeCmd;

export function createEmptyPeriodStats(period: UsagePeriodKey): PeriodMonitorStats {
  return {
    period,
    total_tokens: 0,
    input_tokens: 0,
    output_tokens: 0,
    cache_read_tokens: 0,
    reasoning_tokens: 0,
    cost_usd: 0,
    message_count: 0,
    cache_hit_ratio: 0,
    clients: [],
    models: [],
  };
}

export function createEmptyMonitorSnapshot(currency: CurrencyCode = 'CNY'): MonitorSnapshot {
  return {
    loading: false,
    tokscale_available: false,
    tokscale_version: null,
    currency,
    usd_to_cny: 7.2,
    rate_source: 'fallback',
    periods: {
      today: createEmptyPeriodStats('today'),
      week: createEmptyPeriodStats('week'),
      last7d: createEmptyPeriodStats('last7d'),
      month: createEmptyPeriodStats('month'),
      last30d: createEmptyPeriodStats('last30d'),
      all: createEmptyPeriodStats('all'),
    },
    daily_history: [],
    limits: [],
    kpis: {
      active_days: 0,
      current_streak: 0,
      longest_streak: 0,
      peak_day_date: null,
      peak_day_tokens: 0,
      top_client_id: null,
      top_client_label: null,
      top_model: null,
      lingoball_saved_tokens: 0,
      lingoball_calls: 0,
    },
    local_runtimes: [],
    last_scan_ms: 0,
    last_error: null,
  };
}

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
  minimizeMainWindow: () => c<void>('plugin:window|minimize', { label: 'main' }),
  hideApproveWindow: () => c<void>('plugin:window|hide', { label: 'approve' }),
  quitApp: z<void>('quit_app'),

  // 二合一新增命令
  getMonitorSnapshot: z<MonitorSnapshot>('get_monitor_snapshot'),
  refreshMonitorUsage: (force = false) => c<MonitorSnapshot>('refresh_monitor_usage', { force }),
  refreshLimits: (providerId?: string | null) => c<LimitProviderStatus[]>('refresh_limits', { providerId: providerId ?? null }),
  setLimitCredential: (providerId: string, secret: string, baseUrl?: string | null) =>
    c<LimitProviderStatus[]>('set_limit_credential', { providerId, secret, baseUrl: baseUrl ?? null }),
  detectTokenMonitorImport: z<TokenMonitorImportInfo>('detect_token_monitor_import'),
  importTokenMonitorData: (includeSettings = true, includeCredentials = true) =>
    c<TokenMonitorImportResult>('import_token_monitor_data', { includeSettings, includeCredentials }),
  dismissTokenMonitorImport: z<void>('dismiss_token_monitor_import'),
  setWindowBehavior: (behavior: WindowBehavior) => c<AppStateSnapshot>('set_window_behavior', { behavior }),
  updateAppearance: (appearance: Partial<AppearanceConfig>) => c<AppStateSnapshot>('update_appearance', { appearance }),
  updateMonitorConfig: (patch: Partial<MonitorConfig>) => c<AppStateSnapshot>('update_monitor_config', { patch }),
  setToggleShortcut: (shortcut: string) => c<AppStateSnapshot>('set_toggle_shortcut', { shortcut }),
  setEdgeDock: (enabled: boolean, side?: 'left' | 'right') => c<AppStateSnapshot>('set_edge_dock', { enabled, side: side ?? null }),
  setAutoReconnectTunnel: (enabled: boolean) => c<AppStateSnapshot>('set_auto_reconnect_tunnel', { enabled }),
  openDashboardWindow: (initialTab?: DashboardTab) => c<void>('open_dashboard_window', { initialTab: initialTab ?? null }),
  closeDashboardWindow: z<void>('close_dashboard_window'),
  getActivitySessions: (limit = 50) => c<ActivitySessionGroup[]>('get_activity_sessions', { limit }),
  rollbackSession: (checkpointIds: string[]) => c<{ restored: number; errors: string[] }>('rollback_session', { checkpointIds }),
  exportUsageReport: (format: ExportFormat, period: UsagePeriodKey) =>
    c<{ saved_path: string | null; bytes: number }>('export_usage_report', { format, period }),
};
