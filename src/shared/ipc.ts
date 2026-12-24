import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

declare global {
  const __FUSION_ENABLE_B04__: boolean | undefined;
  const __FUSION_ENABLE_P1__: boolean | undefined;
  interface ImportMeta {
    readonly env: {
      readonly VITE_FUSION_TIER?: string;
      readonly VITE_ENABLE_B04?: boolean | string;
      readonly VITE_ENABLE_P1?: boolean | string;
    };
  }
}

export type TunnelKind = 'ngrok' | 'cloudflare' | 'tailscale' | 'custom' | 'none';
export type ProxyMode = 'auto' | 'direct' | 'system' | { custom: string };
export type RiskLevel = 'Green' | 'Yellow' | 'Red';
export type ThemeMode = 'dark' | 'obsidian' | 'light';

export type WindowBehavior = 'topmost' | 'normal' | 'desktop';
export type WindowsBackdrop = 'acrylic' | 'blur';
export type CurrencyCode = 'CNY' | 'USD';
export type UsagePeriodKey = 'today' | 'week' | 'last7d' | 'month' | 'last30d' | 'all';
export type HomeModuleId = 'overview' | 'limits' | 'clients' | 'heatmap' | 'sessions';
export type DashboardTab = 'overview' | 'trends' | 'clients' | 'projects' | 'fingerprint' | 'sessions';
export type ExportFormat = 'csv' | 'json' | 'html';

export interface StealthConfig {
  edge_peek: boolean;
  hide_fullscreen: boolean;
  capture_stealth: boolean;
  smart_avoid?: boolean;
}

export interface WorkspaceBookmark {
  workspace_id: string;
  path: string;
  read_only: boolean;
  last_used_unix: number;
}

export interface WorkspaceCheckItem {
  path: string;
  read_only: boolean;
  checks: { available: boolean; detected: string[]; custom_rules: number };
}

export interface WorkspaceSafetyPolicy {
  read_only: boolean;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
  trusted_auto_approve?: boolean;
  allowed_command_prefixes?: string[];
}

export interface AppearanceConfig {
  theme_preset: string;
  glass_opacity: number;
  glass_blur: number;
  ui_zoom: number;
  windows_backdrop: WindowsBackdrop;
  accent_color: string | null;
  background_image_rev: string | null;
  background_opacity: number;
}

export interface BackgroundImagePayload {
  rev: string;
  data_url: string;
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
  relay_price_percent?: number;
  allow_third_party_cred_scan?: boolean;
  fast_scan_recent_only?: boolean;
  muted_limit_providers?: string[];
}

export const DEFAULT_APPEARANCE_CONFIG: AppearanceConfig = {
  theme_preset: 'obsidian-prism',
  glass_opacity: 95,
  glass_blur: 18,
  ui_zoom: 100,
  windows_backdrop: 'acrylic',
  accent_color: null,
  background_image_rev: null,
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
  relay_price_percent: 100,
  allow_third_party_cred_scan: true,
  fast_scan_recent_only: false,
  muted_limit_providers: [],
};

export interface AppConfig {
  active_workspace: string | null;
  extra_workspaces?: string[];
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
  daily_budget_amount?: number;
  daily_budget_currency?: string;
  task_watchdog_enabled?: boolean;
  task_watchdog_sound?: boolean;
  ball_opacity?: number;
  ball_size?: 'sm' | 'md' | 'lg';
  ball_menu_shortcuts?: BallMenuShortcut[];
  keep_awake_on_tunnel?: boolean;
  lan_gate_pin?: string | null;
  pinky_bridge_enabled?: boolean;
}

export interface BallMenuShortcut {
  id: string;
  label: string;
  kind: 'builtin' | 'url' | 'path' | 'snippet';
  target: string;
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

export interface McpClientConnectedEvent {
  workspace_id: string;
  workspace_name: string;
  tool: string;
  first_time: boolean;
  connected_at_ms: number;
}

export interface AppStateSnapshot {
  config: AppConfig;
  theme: ThemeMode;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
  active_workspace_id: string;
  active_workspace_readonly: boolean;
  workspace_trusted?: boolean;
  workspace_full_auto?: boolean;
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
  running_in_temp?: boolean;
  exe_dir?: string | null;
  last_mcp_connected?: McpClientConnectedEvent | null;
  cloud_connected?: boolean;
  last_cloud_workspace_name?: string | null;
  gemini_bridge?: GeminiBridgeStatus;
  pinky?: PinkyStatus;
  owner_notes_count?: number;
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

export interface ProjectClientShare {
  id: string;
  label: string;
  total_tokens: number;
  cost_usd: number;
}

export interface ProjectUsageItem {
  key: string;
  label: string;
  path: string | null;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  total_tokens: number;
  cost_usd: number;
  message_count: number;
  session_count: number;
  clients: ProjectClientShare[];
  models: ModelUsageItem[];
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
  projects?: ProjectUsageItem[];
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
  status: 'ok' | 'cached' | 'unavailable' | 'unconfigured' | 'error';
  plan_label: string | null;
  windows: LimitWindowItem[];
  error_message: string | null;
  updated_at_ms: number;
  has_credential: boolean;
  credential_source: 'local_auto' | 'imported' | 'manual' | 'none';
  unavailable_reason?: string | null;
  billing_mode?: 'payg' | 'subscription' | 'unlimited' | 'unknown' | string;
  native_balance?: number | null;
  native_currency?: string | null;
}

export interface DailySpendSnapshot {
  date: string;
  actual_cny: number;
  actual_usd: number;
  estimated_cny: number;
  estimated_usd: number;
  has_actual: boolean;
  has_estimated: boolean;
  has_data: boolean;
  payg_channels_count: number;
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
  daily_spend?: DailySpendSnapshot;
  fast_scan_active?: boolean;
  scan_fallback_note?: string | null;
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

export interface LastCrashSummary {
  ts_unix_ms: number;
  app_version: string;
  os: string;
  arch: string;
  thread: string;
  location: string;
  message: string;
  raw_excerpt: string;
}

export interface EngineStatusItem {
  id: string;
  name: string;
  role: string;
  installed: boolean;
  source: 'portable' | 'managed' | 'path' | 'missing' | string;
  installed_version: string | null;
  pinned_version: string;
  pinned_tag: string;
  status: 'up_to_date' | 'outdated' | 'not_installed' | 'unknown' | string;
  sha256_verified: boolean;
  can_upgrade: boolean;
  note: string;
}

export interface EngineCenterSnapshot {
  app_version: string;
  os: string;
  arch: string;
  is_portable: boolean;
  engines: EngineStatusItem[];
  outdated_count: number;
  last_crash: LastCrashSummary | null;
  checked_at_ms: number;
}

export interface DiagnosticBundleExport {
  path: string;
  filename: string;
  size_bytes: number;
  summary: string;
  has_crash_report: boolean;
  outdated_engines: number;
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

export interface ApprovalVerifiedFacts {
  action_label: string;
  files_preview: string[];
  total_files: number;
  risk_level: RiskLevel;
  risk_reason: string;
  raw_command?: string | null;
  raw_diff?: string | null;
}

export type ApprovalKind =
  | 'FileWrite'
  | 'ScriptWrite'
  | 'Delete'
  | 'Move'
  | 'OAuthPairing'
  | 'WindowScreenshot'
  | { BinaryWrite: { chunk_token?: string | null } }
  | { Command: RiskLevel }
  | { PhoneSensitive: string }
  | (string & {})
  | Record<string, unknown>;

export interface ApprovalRequestPayload {
  id: string;
  workspace_id: string;
  kind: ApprovalKind;
  risk_level: RiskLevel;
  title: string;
  detail: string;
  diff_preview: string | null;
  allow_session_grant: boolean;
  allow_similar_prefix?: string | null;
  timeout_secs: number;
  editable_command?: string | null;
  ai_reason?: string | null;
  verified_facts?: ApprovalVerifiedFacts | null;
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
  workspace_full_auto?: boolean;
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
  daily_budget_amount?: number;
  daily_budget_currency?: string;
  task_watchdog_enabled?: boolean;
  task_watchdog_sound?: boolean;
  ball_opacity?: number;
  ball_size?: 'sm' | 'md' | 'lg';
  ball_menu_shortcuts?: BallMenuShortcut[];
  ngrok_authtoken?: string | null;
  cloudflare_token?: string | null;
  custom_token?: string | null;
  keep_awake_on_tunnel?: boolean;
  lan_gate_pin?: string | null;
  pinky_bridge_enabled?: boolean;
}

export interface AppearanceUpdatedPayload {
  theme: ThemeMode;
  appearance: AppearanceConfig;
}

export interface BallPrefsPayload {
  daily_budget_amount: number;
  daily_budget_currency: string;
  task_watchdog_enabled: boolean;
  task_watchdog_sound: boolean;
  ball_opacity: number;
  ball_size?: 'sm' | 'md' | 'lg';
}

export interface PickedShortcutTarget {
  path: string;
  label: string;
}

export interface HubServiceProfile {
  id: string;
  name: string;
  kind: 'builtin_mcp' | 'local_http' | 'cli_tool';
  port: number;
  launch_path?: string | null;
  launch_args: string[];
  exposure: 'serve' | 'funnel' | 'none';
  tailscale_port: number;
  description: string;
  guide_url?: string | null;
  pinned_in_menu: boolean;
}

export interface TailscaleRouteInfo {
  https_port: number;
  local_port: number | null;
  target: string;
  funnel_public: boolean;
  url: string;
}

export interface TailscaleEnvStatus {
  installed: boolean;
  bin_path: string | null;
  service_running: boolean;
  logged_in: boolean;
  backend_state: string;
  dns_name: string | null;
  tailscale_ip: string | null;
  funnel_ready: boolean;
  hint: string;
  active_routes: TailscaleRouteInfo[];
}

export interface AdbDeviceInfo {
  serial: string;
  state: string;
  model: string;
}

export interface PhoneAdbStatus {
  adb_installed: boolean;
  adb_path: string | null;
  scrcpy_installed: boolean;
  devices: AdbDeviceInfo[];
  hint: string;
}

export interface HubServiceStatus {
  profile: HubServiceProfile;
  effective_port: number;
  local_online: boolean;
  detected_path: string | null;
  tailscale_exposed: boolean;
  tailscale_mode: 'serve' | 'funnel' | 'none' | string;
  tailscale_port: number;
  tailscale_url: string | null;
  local_url: string | null;
}

export interface GateInfo {
  service_id: string;
  gate_port: number;
  target_port: number;
  pin: string;
  ticket: string;
  lan_urls: string[];
  local_gate_url: string;
}

export interface LanGateQrResult {
  info: GateInfo;
  primary_url: string;
  qr_svg: string | null;
}

export interface CheckpointSummary {
  id: string;
  ts_unix_secs: number;
  op: string;
  target_name: string;
  target_path: string;
  existed_before: boolean;
  undone: boolean;
}

export interface ReleaseCheckResult {
  current_version: string;
  latest_version: string | null;
  has_update: boolean;
  release_url: string;
  notes: string;
  min_version?: string | null;
  force_blocked?: boolean;
  source_ok?: boolean;
}

export interface RemoteToolConfig {
  download_url?: string | null;
  desc?: string | null;
}

export interface RemoteDownloadsConfig {
  windows?: string | null;
  macos?: string | null;
}

export interface RemoteConfigState {
  current_version: string;
  latest_version: string | null;
  min_version: string | null;
  release_notes: string;
  downloads: RemoteDownloadsConfig;
  download_url: string | null;
  tools: Record<string, RemoteToolConfig>;
  update_available: boolean;
  force_blocked: boolean;
  source_ok: boolean;
  last_checked_unix_ms?: number | null;
  published_at?: string | null;
}

export interface AwayReadinessEnv {
  platform: string;
  ac_sleep_timeout_mins: number | null;
  power_plan_name?: string | null;
  oauth_min_remaining_days?: number | null;
  oauth_client_count?: number;
  can_disable_ac_sleep?: boolean;
}

export interface GeminiBridgeStatus {
  has_token: boolean;
  token_masked: string | null;
  gemini_mcp_url: string | null;
  native_host_registered_chromium: boolean;
  native_host_registered_firefox: boolean;
  registered_chromium_ids: string[];
  registered_firefox_ids: string[];
  control_port: number | null;
  extension_dir: string | null;
}

export interface GeminiTokenIssueResult {
  token: string;
  token_masked: string;
  gemini_mcp_url: string | null;
}

export interface PinkyStatus {
  installed: boolean;
  exe_path: string | null;
  running_http: boolean;
  http_port: number;
  has_token: boolean;
  bridge_enabled: boolean;
  remote_mcp_url: string | null;
}

export interface OwnerNoteItem {
  id: string;
  client_tag: string;
  text: string;
  created_at_ms: number;
}

export type GatewayStatus =
  | { state: 'stopped' }
  | { state: 'starting' }
  | { state: 'running'; pid: number; port: number }
  | { state: 'backoff'; retry_in_secs: number; last_error: string };

export interface WebQuotaAccountStatus {
  label: string;
  authuser: number;
  health: string;
}

export type WebQuotaStage =
  | 'not_installed'
  | 'downloading'
  | 'starting'
  | 'running'
  | 'reusing_external'
  | 'backoff'
  | 'error';

export type WebQuotaKeyKind = 'local' | 'remote';
export type WebQuotaAntigravityTarget = 'lab' | 'original';

export interface WebQuotaStatus {
  enabled: boolean;
  stage: WebQuotaStage | (string & {});
  gateway: GatewayStatus;
  relay_port: number;
  local_base_url: string;
  remote_enabled: boolean;
  remote_url: string | null;
  accounts: WebQuotaAccountStatus[];
  models: string[];
  today_tokens: number;
  last_error: string | null;
  proxy_ok: boolean;
  extension_last_sync_ms: number | null;
  real_quotas?: ReadonlyArray<AccountRealQuotaDto>;
  slot_alerts?: ReadonlyArray<{ label: string; alert: SlotSyncAlertDto }>;
}

export interface WebQuotaTestPromptResult {
  ok: boolean;
  model: string;
  latency_ms: number;
  reply_preview: string;
}

export interface WebQuotaConnectResult {
  path: string;
  backup_path: string;
  models_written: string[];
}

export interface WebQuotaRevertConflict {
  id: string;
  model: string;
  reason: string;
  action: string;
}

export interface WebQuotaRevertPlan {
  can_revert: boolean;
  legacy_backup_only: boolean;
  to_remove: string[];
  to_keep_user_count: number;
  conflicts: WebQuotaRevertConflict[];
  unknown_fields_preserved: boolean;
  snapshot_token: string;
}

export type ClientTargetId = 'lab' | 'original';
export type ClientAction = 'repair' | 'attach' | 'update' | 'withdraw';
export type WqAction = 'mount' | 'configure' | 'connect' | 'disconnect' | 'start' | 'stop' | 'enable' | 'disable';

export interface SanitizedChange {
  action: ClientAction | WqAction;
  targetAlias: string;
  relativeLabel: string;
  maskedDiff: string;
}

export interface PreviewPlan {
  planId: string | null;
  expiresAt: number | null;
  changeCount: number;
  conflictCount: number;
  changes: ReadonlyArray<SanitizedChange>;
}

export type CommitOutcomeState =
  | 'APPLIED'
  | 'EXACT'
  | 'MERGED'
  | 'NO_CHANGE'
  | 'CONFLICT'
  | 'RECOVERY_REQUIRED';

export interface CommitResult {
  state: CommitOutcomeState;
  generation: number;
  verified: boolean;
}

export type FusionErrorCode =
  | 'DENIED'
  | 'UNTRUSTED'
  | 'FOREIGN_OWNER'
  | 'DRIFT'
  | 'CONFLICT'
  | 'BUSY'
  | 'STALE_EPOCH'
  | 'UNKNOWN_OUTCOME'
  | 'RECOVERY_REQUIRED'
  | 'UNAVAILABLE';

export interface FusionError {
  code: FusionErrorCode;
  message: string;
  retryable: boolean;
  localAction: string;
}

export type WebQuotaMode = 'legacy' | 'attached' | 'managed' | 'unavailable';
export interface InstanceRef {
  instanceId: string;
  epoch: number;
}
export type HealthCheckState = 'ok' | 'fail' | 'disabled' | 'unverified';
export type HealthNextAction =
  | 'none'
  | 'start_engine'
  | 'check_proxy'
  | 'sync_extension'
  | 'repair_client'
  | 'review_conflict'
  | 'retry_later';
export interface WebQuotaCheckItem {
  id: number;
  state: HealthCheckState;
  reasonCode: string;
  checkedAt: number;
  nextAction: HealthNextAction;
}
export interface WebQuotaAccountRow {
  accountAlias: string;
  state: 'ready' | 'stopped' | 'cooldown' | 'auth_required' | 'busy' | 'error';
  rolling5hUnits: number;
  rolling5hRequests: number;
  inflight: number;
  lastErrorCode: string | null;
}
export interface WebQuotaHourlyPoint {
  hourStartMs: number;
  label: string;
  units: number;
  requests: number;
  tokens: number;
}
export interface WebQuotaBreakdownRow {
  accountAlias: string;
  modelKey: string;
  unit: string;
  amount: number;
  requests: number;
}
export type BatchOutcomeStatus = 'succeeded' | 'stopped' | 'busy' | 'failed' | 'unchanged';
export interface WebQuotaBatchOutcome {
  accountAlias: string;
  action: 'enable' | 'disable';
  status: BatchOutcomeStatus;
  reasonCode: string;
  message: string;
}
export interface WebQuotaSnapshot {
  instanceId: string;
  epoch: number;
  mode: WebQuotaMode;
  stateFresh: boolean;
  checkedAt: number;
  rolling5h: {
    totalUnits: number;
    totalSuccessRequests: number;
    unitLabel: string;
    unknownHistory: boolean;
    partialData: boolean;
    nextReleaseSec: number | null;
    nextReleaseUnits: number | null;
    countdownSource: 'upstream' | 'local_rolling' | 'none';
  };
  gatewayLoad: {
    rph: number;
    rphLimit: number | null;
    rpm: number;
    rpmLimit: number | null;
    inflight: number;
    inflightLimit: number | null;
    localRejectedCount: number;
  };
  effectiveConfig: {
    expectedWebChannel: boolean;
    actualWebChannel: boolean | null;
    expectedAutoDelete: boolean;
    actualAutoDelete: boolean | null;
    lastCleanupStatus: 'ok' | 'partial_failed' | 'none' | 'unknown';
  };
  capabilityFlags: {
    canStartStopEngine: boolean;
    canToggleAccount: boolean;
    canRunActiveProbe: boolean;
    canManageClient: boolean;
  };
  accounts: ReadonlyArray<WebQuotaAccountRow>;
  trend12h?: ReadonlyArray<WebQuotaHourlyPoint>;
  breakdown?: ReadonlyArray<WebQuotaBreakdownRow>;
  lastBatchOutcomes?: ReadonlyArray<WebQuotaBatchOutcome>;
  realQuotas?: ReadonlyArray<AccountRealQuotaDto>;
  real_quotas?: ReadonlyArray<AccountRealQuotaDto>;
  slotAlerts?: ReadonlyArray<{ accountAlias: string; alert: SlotSyncAlertDto }>;
}

export type AccountTierGroup = 'ultra' | 'pro' | 'free' | 'unknown';

export interface AccountRealQuotaDto {
  account_id: number;
  label?: string;
  tier_group: AccountTierGroup;
  remain_5h_pct: number | null;
  remain_5h_text: string;
  remain_7d_pct: number | null;
  remain_7d_text: string;
  credits: number | null;
  is_stale: boolean;
  observed_at_ms: number;
  error_code: string | null;
}

export type EnvCheckSeverity = 'ok' | 'warn' | 'block';

export interface EnvCheckItemDto {
  id: string;
  title: string;
  passed: boolean;
  severity: EnvCheckSeverity;
  summary: string;
  fix_hint: string | null;
}

export type SlotPlatform =
  | 'claude'
  | 'codex'
  | 'gemini_web'
  | 'gemini_cli'
  | 'Claude'
  | 'Codex'
  | 'GeminiWeb'
  | 'GeminiCli';

export type SlotSyncAlertDto =
  | { kind: 'IdentityOrTierDrift'; expected: string; observed: string }
  | { kind: 'NodeMissingOrBlocked'; reason?: string | null }
  | { IdentityOrTierDrift: { expected: string; observed: string } }
  | 'NodeMissingOrBlocked';

export interface AccountSlotDto {
  slot_id: string;
  platform: SlotPlatform;
  label: string;
  bound_node_id: string | null;
  bound_node_label?: string | null;
  dedicated_port: number;
  region_label?: string | null;
  country_code?: string | null;
  capsule_tz?: string | null;
  is_residential?: boolean;
  guard_state?: 'stopped' | 'verifying' | 'protected' | 'tripped_reject';
  trip_reason?: string | null;
  last_known_tier: AccountTierGroup;
  active_alert: SlotSyncAlertDto | null;
  real_quota?: AccountRealQuotaDto | null;
}

export interface EnvNodeSummaryDto {
  id: string;
  name: string;
  protocol: string;
  dialer_proxy_id: string | null;
  expected_country: string | null;
  is_residential?: boolean;
}

export interface EnvShieldSnapshotDto {
  enabled: boolean;
  protected_channels: number;
  clash_bypass_active: boolean;
  physical_iface: string | null;
  active_front_node_id: string | null;
  active_landing_node_id: string | null;
  nodes: ReadonlyArray<EnvNodeSummaryDto>;
  slots: ReadonlyArray<AccountSlotDto>;
  real_quotas?: ReadonlyArray<AccountRealQuotaDto>;
  host_checks?: ReadonlyArray<EnvCheckItemDto>;
  phone_checks?: ReadonlyArray<EnvCheckItemDto>;
  tripped_reason?: string | null;
}

export interface SaveNodeChainReq {
  action?:
    | 'bind_chain'
    | 'start_channels'
    | 'add_static_node'
    | 'import_subscription'
    | 'stop_channels'
    | 'delete_node'
    | 'bind_slot_node'
    | 'unfreeze_slot'
    | 'reset_cli_preserve_assets'
    | 'restore_cli_backup';
  front_node_id?: string | null;
  landing_node_id?: string | null;
  slot_id?: string | null;
  node_name?: string | null;
  protocol?: string | null;
  server?: string | null;
  port?: number | null;
  username?: string | null;
  secret?: string | null;
  expected_country?: string | null;
  subscription_url?: string | null;
}

export interface CapsuleLaunchResultDto {
  ok: boolean;
  slot_id: string;
  kind: 'browser' | 'terminal';
  dedicated_port: number;
  iana_tz: string;
  bcp47_lang: string;
  message: string;
}

export type CageEnvironmentState =
  | 'unknown'
  | 'unavailable'
  | 'locked'
  | 'missing'
  | 'action_required'
  | 'stopped'
  | 'starting'
  | 'running';

export type CageNetworkState =
  | 'unknown'
  | 'paused'
  | 'checking'
  | 'closed'
  | 'fault'
  | 'reported_open';

export interface CageView {
  environment: CageEnvironmentState;
  network: CageNetworkState;
  checkedAt: number;
  expiresAt: number | null;
}

export interface WebQuotaRevertResult {
  applied: boolean;
  removed: string[];
  kept_user_count: number;
  preserved_conflicts: string[];
  legacy_backup_only: boolean;
  unchanged: boolean;
}

export interface HubSnapshot {
  tailscale: TailscaleEnvStatus;
  cloudflared_installed: boolean;
  active_mcp_public_url: string | null;
  active_mcp_endpoint: string | null;
  phone: PhoneAdbStatus;
  services: HubServiceStatus[];
  lan_ips?: string[];
  active_gates?: GateInfo[];
  presets?: HubServiceProfile[];
  gemini_bridge?: GeminiBridgeStatus;
  pinky?: PinkyStatus;
}

export interface HubActionResult {
  ok: boolean;
  message: string;
  url: string | null;
  detail: string | null;
}

export interface HubProbeResult {
  ok: boolean;
  status_code: number | null;
  latency_ms: number;
  diagnosis: string;
}

export interface HubOneClickConnectResult {
  ok: boolean;
  step: 'ready' | 'need_path' | 'need_tailscale_install' | 'need_tailscale_login' | 'error';
  message: string;
  url: string | null;
  local_url: string | null;
  qr_svg: string | null;
  is_public: boolean;
}

export interface DroppedFileItem {
  path: string;
  name: string;
  is_image: boolean;
  size_bytes: number;
  dropped_at_ms: number;
}

export interface BallServiceLight {
  id: string;
  short_name: string;
  state: 'online' | 'exposed' | 'offline' | 'warn';
  title: string;
  copy_url: string | null;
}

export interface BallMenuState {
  tunnel_running: boolean;
  tunnel_phase?: string;
  kill_switched?: boolean;
  skin: string;
  task_watchdog_enabled: boolean;
  daily_budget_amount: number;
  daily_budget_currency: string;
  ball_size?: 'sm' | 'md' | 'lg';
  today_tokens: number;
  today_cost_usd: number;
  avg_7d_tokens: number;
  usd_to_cny: number;
  currency: CurrencyCode;
  live_rate_tok_per_min: number;
  ball_menu_shortcuts: BallMenuShortcut[];
  service_lights?: BallServiceLight[];
  last_dropped_file?: DroppedFileItem | null;
  mode_hint?: 'home' | 'drop' | 'qr' | string;
  appearance: AppearanceConfig;
  theme: ThemeMode;
}

export interface TaskCompletedEvent {
  tool_id: string;
  tool_label: string;
  duration_secs: number;
  summary: string;
  play_sound: boolean;
  completed_at_ms: number;
}

export interface DashboardTabPayload {
  tab: DashboardTab;
  model_hint?: string | null;
}

export interface DiscoveredEndpoint {
  id: string;
  label: string;
  protocol: 'openai' | 'anthropic' | 'gemini';
  base_url: string;
  model_hint: string;
  has_key: boolean;
  key_masked: string;
  source_label: string;
  available_models?: string[];
  is_local?: boolean;
  auth_header_mode?: string;
  app_id?: string;
  app_name?: string;
  agent_display_name?: string;
  route_summary?: string;
  bound_agents?: string[];
  active_model_hint?: string | null;
  local_reachable?: boolean | null;
  health_status?: string;
  health_reason?: string | null;
}

export interface EndpointHealthResult {
  endpoint_id: string;
  health_status: string;
  health_reason: string | null;
  latency_ms: number;
  live_models: string[];
}

export interface EndpointModelsRequest {
  protocol: 'auto' | 'openai' | 'anthropic' | 'gemini';
  base_url: string;
  api_key?: string | null;
  endpoint_id?: string | null;
}

export interface EndpointModelsResponse {
  models: string[];
  source: string;
  latency_ms: number;
  warning: string | null;
  detected_protocol?: string | null;
}

export interface SavedRelayInfo {
  id: string;
  name: string;
  protocol: string;
  base_url: string;
  key_masked: string;
  default_model: string;
  last_verdict: string | null;
  last_score: number | null;
  last_model: string | null;
  last_checked_ms: number | null;
}

export interface FingerprintProbeRequest {
  protocol: 'auto' | 'openai' | 'anthropic' | 'gemini';
  base_url: string;
  api_key?: string | null;
  endpoint_id?: string | null;
  model: string;
  mode: 'quick' | 'deep';
  baseline_id?: string | null;
}

export interface FingerprintBehavioralCell {
  cell_id: string;
  title: string;
  samples: number;
  counts: Record<string, number>;
  top_token: string;
  top_ratio: number;
  entropy_bits: number;
  jsd_vs_baseline: number | null;
}

export interface FingerprintCheckItem {
  id: string;
  group: 'pass' | 'issue' | 'uncovered' | string;
  title: string;
  expected: string;
  actual: string;
  impact?: string | null;
  detail: string;
}

export interface SpeedTestRequest {
  protocol: 'auto' | 'openai' | 'anthropic' | 'gemini' | string;
  base_url: string;
  api_key?: string | null;
  endpoint_id?: string | null;
  model: string;
  rounds?: number | null;
  max_tokens?: number | null;
}

export interface SpeedWindowPoint {
  sec: number;
  tps: number;
}

export type SpeedSampleKind =
  | 'complete_stream'
  | 'non_stream'
  | 'partial_stream'
  | 'timeout'
  | 'failed';

export interface SpeedRoundResult {
  round: number;
  sample_kind?: SpeedSampleKind | string;
  protocol_eof_observed?: boolean;
  sample_count?: number;
  ttft_ms: number | null;
  total_ms: number;
  decode_ms: number | null;
  output_tokens: number;
  decode_tps: number | null;
  peak_tps: number | null;
  tpot_ms: number | null;
  itl_jitter_ms: number | null;
  max_stutter_ms: number | null;
  overall_tps?: number | null;
  grade?: string | null;
  unrated_reason?: string | null;
  rankable?: boolean;
  timeline: SpeedWindowPoint[];
  error?: string | null;
}

export interface SpeedTestReport {
  protocol: string;
  host_hint: string;
  model: string;
  rounds_requested: number;
  rounds_succeeded: number;
  sample_kind?: SpeedSampleKind | string;
  rankable?: boolean;
  protocol_eof_observed?: boolean;
  sample_count?: number;
  total_ms?: number | null;
  ttft_p50_ms: number | null;
  ttft_p95_ms: number | null;
  decode_tps_avg: number | null;
  peak_tps: number | null;
  tpot_avg_ms: number | null;
  itl_jitter_ms: number | null;
  max_stutter_ms: number | null;
  overall_tps?: number | null;
  smoothness_grade: '丝滑' | '平稳' | '轻微抖动' | '明显卡顿' | string | null;
  unrated_reason?: string | null;
  timeline: SpeedWindowPoint[];
  rounds: SpeedRoundResult[];
  tested_at_ms: number;
}

export interface FingerprintReport {
  digest: string;
  probed_at_ms: number;
  protocol: string;
  host_hint: string;
  mode: string;
  total_requests: number;
  failed_requests: number;
  verdict: 'verified' | 'drift' | 'mismatch' | 'collected' | 'warning';
  confidence_score: number;
  headline: string;
  findings: string[];
  elapsed_ms?: number;
  checks?: FingerprintCheckItem[];
  metadata: {
    requested_model: string;
    returned_model: string | null;
    model_echo_match: boolean;
    system_fingerprint: string | null;
    response_id: string | null;
    channel_hint: string;
    is_relay_suspected: boolean;
    ttft_ms: number;
    avg_latency_ms: number;
    tok_per_sec: number | null;
    has_cache_usage: boolean;
    has_reasoning_usage: boolean;
    headers_observed: Array<{ name: string; value: string }>;
    prompt_injection_suspected?: boolean;
    auto_resolved_model?: string | null;
  };
  tokenizer: {
    hi_prompt_tokens: number | null;
    calibration_prompt_tokens: number | null;
    pure_delta_tokens: number | null;
    family_hint: string;
  };
  capabilities: {
    tool_use: { status: string; detail: string };
    thinking: { status: string; detail: string };
    prompt_cache?: { status: string; detail: string };
  };
  behavioral: FingerprintBehavioralCell[];
  comparison: {
    baseline_id: string;
    baseline_name: string;
    mean_jsd: number;
    similarity_pct: number;
    tokenizer_delta_diff: number | null;
    model_echo_changed: boolean;
    verdict: string;
    summary: string;
  } | null;
}

export interface FingerprintBaseline {
  id: string;
  name: string;
  created_at_ms: number;
  protocol: string;
  host_hint: string;
  claimed_model: string;
  returned_model: string | null;
  system_fingerprint: string | null;
  tokenizer_delta: number | null;
  tool_use_status: string;
  thinking_status: string;
  ttft_ms: number;
  digest: string;
  behavioral: FingerprintBehavioralCell[];
}

export interface BridgePeerProfile {
  peer_key: string;
  display_name: string;
  client_name: string | null;
  client_version: string | null;
  protocol_version: string | null;
  supports_sampling: boolean | null;
  supports_roots: boolean | null;
  user_agent: string | null;
  runtime_hint: string;
  origin: string | null;
  remote_ip: string | null;
  network_hint: string;
  transport_mode: string;
  first_seen_ms: number;
  last_seen_ms: number;
  request_count: number;
  initialize_count: number;
  recent_tools: string[];
  max_parallel_burst: number;
  avg_poll_interval_sec: number | null;
  path_style: string;
}

export interface BridgeQuizCheckItem {
  title: string;
  passed: boolean;
  detail: string;
}

export interface BridgeQuizReport {
  id: string;
  peer_name: string;
  evaluated_at_ms: number;
  digest: string;
  source: string;
  capability_tier: string;
  suspected_family: string;
  confidence_pct: number;
  score: number;
  count_passed: boolean;
  count_detail: string;
  constraint_passed: boolean;
  constraint_detail: string;
  cutoff_observed: string | null;
  claimed_model: string | null;
  code_style_tags: string[];
  anchor_summary: string;
  findings: string[];
  drift_summary: string | null;
  quiz_id?: string | null;
  item_checks?: BridgeQuizCheckItem[];
  limitation_note?: string | null;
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
  BALL_VISIBILITY: 'ball://visibility',
  TASK_COMPLETED: 'watchdog://task-completed',
  BALL_PASSTHROUGH: 'ball://passthrough',
  BALL_LIVE_PULSE: 'ball://live-pulse',
  BALL_PREFS_UPDATED: 'ball://prefs-updated',
  BALL_MENU_OPEN: 'ball-menu://open',
  WORKSPACE_CHANGED: 'workspace://changed',
  MONITOR_UPDATED: 'lingoball://monitor-updated',
  APPEARANCE_UPDATED: 'lingoball://appearance-updated',
  DASHBOARD_TAB: 'lingoball://dashboard-tab',
  OPEN_SETTINGS: 'lingoball://open-settings',
  BRIDGE_FINGERPRINT_UPDATED: 'bridge://fingerprint-updated',
  MCP_UNAUTHORIZED: 'mcp://unauthorized',
  MCP_CLIENT_CONNECTED: 'mcp://client-connected',
  REMOTE_CONFIG_UPDATED: 'lingoball://remote-config-updated',
} as const;

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

const ERR_MAP: ReadonlyArray<readonly [RegExp, string]> = [
  [/tokscale[\s\S]*(?:timed out|timeout)|(?:本地|历史|用量)?扫描[\s\S]*(?:timed out|timeout)/i, '本机 AI 历史扫描超时（日志体量较大），与网络无关'],
  [/econnrefused|10061|connection refused/i, '连不上目标软件，请先确认程序已打开'],
  [/getaddrinfo|eai_again|enotfound/i, '域名解析失败，请检查网络连接或代理设置'],
  [/econnreset|connection reset/i, '网络半路断开了，请稍后重试'],
  [/\b401\b|unauthorized/i, '连接密码不对或已过期，请重新复制最新地址'],
  [/\b403\b|forbidden/i, '没有访问权限或触发了安全拦截'],
  [/\b404\b|not found/i, '找不到这个地址，请检查链接是否完整'],
  [/\b429\b|rate limit|too many requests/i, '请求太频繁被暂时限流，请等几分钟再试'],
  [/\b50[023]\b|bad gateway|service unavailable/i, '对方服务暂时没响应，请稍后再试'],
  [/timed out|timeout/i, '连接超时，请检查网络或代理设置'],
  [/os error 10048|address already in use/i, '端口被其他软件占用了，换个端口或关闭重复进程'],
];

function unwrapErrorText(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e instanceof Error) return e.message;
  if (e && typeof e === 'object') {
    const vals = Object.values(e).filter(
      (v): v is string => typeof v === 'string' && v.trim().length > 0,
    );
    return vals.length > 0 ? vals.join('：') : String(e);
  }
  return String(e);
}

export function extractErrorParts(e: unknown): { message: string; detail: string | null } {
  const raw = unwrapErrorText(e).trim();
  if (!raw) return { message: '操作没有成功，请重试', detail: null };
  const idx = raw.indexOf('\n[技术详情]');
  const head = (idx >= 0 ? raw.slice(0, idx) : raw).trim();
  const tail = idx >= 0 ? raw.slice(idx + 7).trim() : '';
  if (idx >= 0) {
    return { message: head || '操作没有成功，请重试', detail: tail || null };
  }
  for (const [re, msg] of ERR_MAP) {
    if (re.test(raw)) {
      return { message: msg, detail: tail || (head !== msg ? raw : null) };
    }
  }
  const hasZh = /[\u4e00-\u9fff]/.test(head);
  const looksTech =
    /\b(error|failed|exception|http\s*\d{3}|os error|eof|dns|tls|ssl|getaddrinfo|eai_again|enotfound|econnreset|etimedout|epipe|connection\s+(?:reset|refused|aborted|closed)|broken\s+pipe|socket\s+hang\s+up)\b|(?:返回|状态|错误|异常|码|status|code)\s*[:：(（]?\s*[45]\d{2}\b|\([45]\d{2}\)/i.test(head);
  if (!hasZh || looksTech) {
    return {
      message: '操作没有成功，请重试或展开下方“技术详情”查看原因',
      detail: raw,
    };
  }
  return { message: head, detail: null };
}

export function formatIpcError(e: unknown): string {
  return extractErrorParts(e).message;
}

export type RecoveryActionKind =
  | 'fast_scan_30d'
  | 'clear_scan_cache'
  | 'retry_scan'
  | 'retry_limit'
  | 'mute_limit_provider'
  | 'open_hub_wizard'
  | 'open_limit_config'
  | 'open_net_diag'
  | 'retry_request';

export type ActionableErrorCategory =
  | 'local_scan_timeout'
  | 'limit_probe_failed'
  | 'tunnel_error'
  | 'auth_failed'
  | 'quota_exhausted'
  | 'network_timeout'
  | 'unknown';

export interface RecoveryActionItem {
  kind: RecoveryActionKind;
  label: string;
  primary?: boolean;
}

export interface ActionableErrorHint {
  category: ActionableErrorCategory;
  title: string;
  detail: string | null;
  isNetworkIssue: boolean;
  actions: RecoveryActionItem[];
}

const ACT_FAST: RecoveryActionItem = { kind: 'fast_scan_30d', label: '极速近30天扫描', primary: true };
const ACT_CLEAR: RecoveryActionItem = { kind: 'clear_scan_cache', label: '清理扫描缓存' };
const ACT_RETRY_SCAN: RecoveryActionItem = { kind: 'retry_scan', label: '重试' };
const ACT_RETRY_LIMIT: RecoveryActionItem = { kind: 'retry_limit', label: '重测额度', primary: true };
const ACT_MUTE_LIMIT: RecoveryActionItem = { kind: 'mute_limit_provider', label: '暂不提醒' };
const ACT_WIZARD: RecoveryActionItem = { kind: 'open_hub_wizard', label: '打开连接向导', primary: true };
const ACT_DIAG: RecoveryActionItem = { kind: 'open_net_diag', label: '网络自诊' };
const ACT_RETRY: RecoveryActionItem = { kind: 'retry_request', label: '重试', primary: true };

export function classifyActionableError(
  raw: unknown,
  context?: 'scan' | 'limits' | 'tunnel' | 'fingerprint',
): ActionableErrorHint {
  const rawText = unwrapErrorText(raw).trim();
  const parts = extractErrorParts(raw);
  const mk = (
    category: ActionableErrorCategory,
    title: string,
    isNetworkIssue: boolean,
    actions: RecoveryActionItem[],
    detail: string | null = parts.detail,
  ): ActionableErrorHint => ({ category, title, detail, isNetworkIssue, actions });

  if (
    (/tokscale/i.test(rawText) && /timed out|timeout|超时/i.test(rawText)) ||
    (context === 'scan' && /timed out|timeout|超时|日志体量|扫描超时/i.test(rawText))
  ) {
    const rawDetail =
      parts.detail && parts.detail !== rawText ? `${parts.detail}；${rawText}` : (parts.detail || rawText);
    const cleanedDetail = rawDetail.replace(/网络或代理/g, '本地扫描');
    return mk(
      'local_scan_timeout',
      '本机 AI 历史扫描超时（日志体量较大），与网络无关',
      false,
      [ACT_FAST, ACT_CLEAR, ACT_RETRY_SCAN],
      '本机 AI 历史记录体积很大（例如 Antigravity 会话目录过大），扫描耗尽了超时预算，与网络无关' +
        (cleanedDetail ? `（原始信息：${cleanedDetail}）` : ''),
    );
  }
  if (/\b429\b|rate limit|too many requests|insufficient_quota|quota.*exceeded|额度不足|余额不足|限流/i.test(rawText)) {
    return mk('quota_exhausted', parts.message || '请求过于频繁或当前余额/额度不足，请稍后再试', false, [
      { kind: 'retry_request', label: '稍后重试', primary: true },
    ]);
  }
  if (/\b401\b|\b403\b|unauthorized|forbidden|invalid.*key|连接密码|凭据无效|鉴权|认证失败/i.test(rawText)) {
    const acts =
      context === 'limits'
        ? [{ kind: 'open_limit_config' as const, label: '配置凭据', primary: true }, { kind: 'retry_limit' as const, label: '重测额度' }, ACT_MUTE_LIMIT]
        : context === 'tunnel'
          ? [ACT_WIZARD]
          : [ACT_RETRY];
    return mk('auth_failed', parts.message || '连接密码或登录凭据无效，请更新后重试', false, acts);
  }
  if (context === 'limits') {
    const isTo = /timed out|timeout|超时/i.test(rawText);
    return mk(
      'limit_probe_failed',
      isTo ? '该套餐额度探测超时（接口响应较慢），不影响本机用量统计' : parts.message || '该套餐额度暂时探测失败，不影响本机用量统计',
      isTo || /econn|dns|enotfound|eai_again|socket|50[023]/i.test(rawText),
      [ACT_RETRY_LIMIT, ACT_MUTE_LIMIT],
    );
  }
  if (context === 'tunnel' || /tunnel|ngrok|cloudflare|cloudflared|tailscale|frpc|bore|隧道/i.test(rawText)) {
    return mk('tunnel_error', parts.message || '远端连接线路异常，建议打开连接向导或切换线路', true, [ACT_WIZARD, ACT_DIAG]);
  }
  if (/timed out|timeout|econnrefused|econnreset|getaddrinfo|eai_again|enotfound|socket|tls|ssl|\b50[0234]\b/i.test(rawText)) {
    return mk('network_timeout', parts.message || '网络连接超时或目标服务未响应，请检查网络或代理设置', true, [
      { kind: 'open_net_diag', label: '网络自诊', primary: true },
      { kind: 'retry_request', label: '重试' },
    ]);
  }
  return mk(
    'unknown',
    parts.message || '操作没有成功，请重试',
    false,
    context === 'scan' ? [{ kind: 'retry_scan', label: '重试', primary: true }, ACT_CLEAR] : [ACT_RETRY],
  );
}

async function invokeCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error(`IPC ${cmd} 仅在桌面运行时可用`);
  }
  return invoke<T>(cmd, args);
}

export async function listenEvent<T>(eventName: string, handler: (payload: T) => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<T>(eventName, (ev) => handler(ev.payload));
}

export function askConfirm(msg: string, okLabel = '确定', title?: string): Promise<boolean> {
  if (typeof document === 'undefined') return Promise.resolve(true);
  return new Promise((resolve) => {
    let settled = false;
    const isDanger = /删除|撤回|重置|停用|移除|清除|清空|还原|断开/.test(okLabel);
    const mk = <K extends keyof HTMLElementTagNameMap>(t: K, cls: string) => {
      const n = document.createElement(t);
      n.className = cls;
      return n;
    };
    const ov = mk('div', 'lg-confirm-ov');
    ov.style.cssText = 'z-index: 120';
    const box = mk('div', 'lg-confirm-box');
    box.setAttribute('role', 'dialog');
    box.setAttribute('aria-modal', 'true');
    const head = mk('div', 'lg-confirm-head');
    const ttl = mk('div', 'lg-confirm-title');
    ttl.textContent = title?.trim() || (isDanger ? '安全确认' : '确认操作');
    head.appendChild(ttl);
    const p = mk('div', 'lg-confirm-msg');
    p.textContent = msg;
    const row = mk('div', 'lg-confirm-actions');
    const done = (v: boolean) => {
      if (settled) return;
      settled = true;
      document.removeEventListener('keydown', onKey);
      ov.remove();
      resolve(v);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') done(false);
    };
    const mkBtn = (txt: string, cls: string, v: boolean) => {
      const b = mk('button', `lg-confirm-btn ${cls}`);
      b.type = 'button';
      b.textContent = txt;
      b.onclick = () => done(v);
      return b;
    };
    const btnNo = mkBtn('取消', 'is-cancel', false);
    const btnOk = mkBtn(okLabel, isDanger ? 'is-danger' : 'is-ok', true);
    ov.onclick = (e) => {
      if (e.target === ov) done(false);
    };
    document.addEventListener('keydown', onKey);
    row.append(btnNo, btnOk);
    box.append(head, p, row);
    ov.appendChild(box);
    document.body.appendChild(ov);
    btnNo.focus();
  });
}

const z = <T>(cmd: string) => () => invokeCmd<T>(cmd);
const c = invokeCmd;

function createEmptyPeriodStats(period: UsagePeriodKey): PeriodMonitorStats {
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
    projects: [],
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
    fast_scan_active: false,
    scan_fallback_note: null,
  };
}

export function createEmptyWebQuotaStatus(): WebQuotaStatus {
  return {
    enabled: false,
    stage: 'not_installed',
    gateway: { state: 'stopped' },
    relay_port: 18084,
    local_base_url: '',
    remote_enabled: false,
    remote_url: null,
    accounts: [],
    models: [],
    today_tokens: 0,
    last_error: null,
    proxy_ok: true,
    extension_last_sync_ms: null,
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
  setBallCustomSkin: (dataUrl: string) => c<void>('set_ball_custom_skin', { dataUrl }),
  pickShortcutTarget: (mode: 'app' | 'folder') => c<PickedShortcutTarget | null>('pick_shortcut_target', { mode }),
  resolveApproval: (
    id: string,
    approved: boolean,
    rememberSession: boolean,
    editedCommand?: string | null,
    trustWorkspace = false,
    allowSimilarPrefix?: string | null,
    grantMode?: string | null,
  ) =>
    c<boolean>('resolve_approval', {
      id,
      approved,
      rememberSession,
      editedCommand: editedCommand ?? null,
      trustWorkspace,
      allowSimilarPrefix: allowSimilarPrefix ?? null,
      grantMode: grantMode ?? null,
    }),
  revokeCommandPrefix: (workspaceId: string, prefix: string) =>
    c<boolean>('revoke_command_prefix', { workspaceId, prefix }),
  showMainPanel: z<void>('show_main_panel'),
  setWorkspaceTrust: (trusted: boolean) => c<boolean>('set_workspace_trust', { trusted }),
  setWorkspaceFullAuto: (enabled: boolean, workspaceId?: string) =>
    c<boolean>('set_workspace_full_auto', { enabled, workspaceId: workspaceId ?? null }),
  focusApprovalWindow: z<boolean>('focus_approval_window'),
  undoCheckpoint: (checkpointId?: string, recentMinutes?: number) =>
    c<string[]>('undo_checkpoint', { checkpointId: checkpointId ?? null, recentMinutes: recentMinutes ?? null }),
  setBallStealthOptions: (stealth: StealthConfig) => c<StealthConfig>('set_ball_stealth_options', { stealth }),
  expandBallWindow: (expanded: boolean, togglePanel = false) => c<void>('expand_ball_window', { expanded, togglePanel }),
  beginBallDrag: z<boolean>('begin_ball_drag'),
  updateBallDrag: (dx: number, dy: number) => c<void>('update_ball_drag', { dx, dy }),
  endBallDrag: z<[number, number] | null>('end_ball_drag'),
  showBallContextMenu: z<void>('show_ball_context_menu'),
  getBallMenuState: z<BallMenuState>('get_ball_menu_state'),
  runBallMenuAction: (action: string) => c<void>('run_ball_menu_action', { action }),
  pickWorkspaceFolder: z<SwitchWorkspaceOutcome | null>('pick_workspace_folder'),
  addWorkspaceFolder: z<boolean>('add_workspace_folder'),
  removeWorkspaceFolder: (path: string) => c<void>('remove_workspace_folder', { path }),
  workspaceChecks: z<WorkspaceCheckItem[]>('workspace_checks'),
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
  hideMainWindow: () => c<void>('plugin:window|close', { label: 'main' }),
  minimizeMainWindow: () => c<void>('plugin:window|minimize', { label: 'main' }),
  hideApproveWindow: () => c<void>('plugin:window|hide', { label: 'approve' }),
  quitApp: z<void>('quit_app'),

  // 二合一新增命令
  getMonitorSnapshot: z<MonitorSnapshot>('get_monitor_snapshot'),
  refreshMonitorUsage: (force = false) => c<MonitorSnapshot>('refresh_monitor_usage', { force }),
  refreshLimits: (providerId?: string | null) => c<LimitProviderStatus[]>('refresh_limits', { providerId: providerId ?? null }),
  setLimitCredential: (providerId: string, secret: string, baseUrl?: string | null) =>
    c<LimitProviderStatus[]>('set_limit_credential', { providerId, secret, baseUrl: baseUrl ?? null }),
  setWindowBehavior: (behavior: WindowBehavior) => c<AppStateSnapshot>('set_window_behavior', { behavior }),
  updateAppearance: (appearance: Partial<AppearanceConfig>) => c<AppStateSnapshot>('update_appearance', { appearance }),
  updateMonitorConfig: (patch: Partial<MonitorConfig>) => c<AppStateSnapshot>('update_monitor_config', { patch }),
  setToggleShortcut: (shortcut: string) => c<AppStateSnapshot>('set_toggle_shortcut', { shortcut }),
  setEdgeDock: (enabled: boolean, side?: 'left' | 'right') => c<AppStateSnapshot>('set_edge_dock', { enabled, side: side ?? null }),
  setAutoReconnectTunnel: (enabled: boolean) => c<AppStateSnapshot>('set_auto_reconnect_tunnel', { enabled }),
  openDashboardWindow: (initialTab?: DashboardTab, modelHint?: string | null) =>
    c<void>('open_dashboard_window', { initialTab: initialTab ?? null, modelHint: modelHint ?? null }),
  closeDashboardWindow: z<void>('close_dashboard_window'),
  discoverFingerprintEndpoints: z<DiscoveredEndpoint[]>('discover_fingerprint_endpoints'),
  checkFingerprintEndpointsHealth: (force = false): Promise<EndpointHealthResult[]> =>
    c<EndpointHealthResult[]>('check_fingerprint_endpoints_health', { force }),
  listFingerprintModels: (request: EndpointModelsRequest) =>
    c<EndpointModelsResponse>('list_fingerprint_models', { request }),
  listFingerprintBaselines: z<FingerprintBaseline[]>('list_fingerprint_baselines'),
  runModelFingerprint: (request: FingerprintProbeRequest) => c<FingerprintReport>('run_model_fingerprint', { request }),
  runModelSpeedTest: (req: SpeedTestRequest) => c<SpeedTestReport>('run_model_speed_test', { req }),
  clearTokscaleCache: z<MonitorSnapshot>('clear_tokscale_cache'),
  setMonitorFastScanMode: (enabled: boolean) => c<MonitorSnapshot>('set_monitor_fast_scan_mode', { enabled }),
  muteLimitProvider: (providerId: string, muted: boolean) => c<MonitorSnapshot>('mute_limit_provider', { providerId, muted }),
  saveFingerprintBaseline: (name: string, report: FingerprintReport) =>
    c<FingerprintBaseline>('save_fingerprint_baseline', { name, report }),
  deleteFingerprintBaseline: (baselineId: string) =>
    c<FingerprintBaseline[]>('delete_fingerprint_baseline', { baselineId }),
  listSavedRelays: z<SavedRelayInfo[]>('list_saved_relays'),
  saveRelayStation: (payload: {
    id?: string | null;
    name: string;
    protocol?: string | null;
    baseUrl: string;
    apiKey?: string | null;
    defaultModel?: string | null;
  }) => c<SavedRelayInfo[]>('save_relay_station', {
    id: payload.id ?? null,
    name: payload.name,
    protocol: payload.protocol ?? 'auto',
    baseUrl: payload.baseUrl,
    apiKey: payload.apiKey ?? null,
    defaultModel: payload.defaultModel ?? null,
  }),
  deleteSavedRelay: (id: string) => c<SavedRelayInfo[]>('delete_saved_relay', { id }),
  recordSavedRelayResult: (id: string, verdict: string, score: number, model: string) =>
    c<SavedRelayInfo[]>('record_saved_relay_result', { id, verdict, score, model }),
  getActivitySessions: (limit = 50) => c<ActivitySessionGroup[]>('get_activity_sessions', { limit }),
  rollbackSession: (checkpointIds: string[]) => c<{ restored: number; errors: string[] }>('rollback_session', { checkpointIds }),
  exportUsageReport: (format: ExportFormat, period: UsagePeriodKey) =>
    c<{ saved_path: string | null; bytes: number }>('export_usage_report', { format, period }),
  getBridgePeers: z<BridgePeerProfile[]>('get_bridge_peers'),
  getBridgeQuizPrompt: (targetName?: string) => c<string>('get_bridge_quiz_prompt', { targetName: targetName ?? null }),
  evaluateBridgeQuiz: (peerName: string, rawAnswer: string) => c<BridgeQuizReport>('evaluate_bridge_quiz', { peerName, rawAnswer }),
  listBridgeQuizReports: z<BridgeQuizReport[]>('list_bridge_quiz_reports'),
  getHubSnapshot: (force = false) => c<HubSnapshot>('get_hub_snapshot', { force }),
  saveHubServices: (services: HubServiceProfile[]) => c<HubServiceProfile[]>('save_hub_services', { services }),
  hubServiceAction: (serviceId: string, action: string) =>
    c<HubActionResult>('hub_service_action', { serviceId, action }),
  hubHelperAction: (action: string) => c<HubActionResult>('hub_helper_action', { action }),
  hubAdbConnect: (addr: string, pairCode?: string | null) =>
    c<HubActionResult>('hub_adb_connect', { addr, pairCode: pairCode ?? null }),
  hubAdbUsbToWireless: z<HubActionResult>('hub_adb_usb_to_wireless'),
  hubStartLanGate: (serviceId: string) => c<LanGateQrResult>('hub_start_lan_gate', { serviceId }),
  hubStopLanGate: (serviceId: string) => c<void>('hub_stop_lan_gate', { serviceId }),
  hubProbeUrl: (url: string) => c<HubProbeResult>('hub_probe_url', { url }),
  generateQrSvg: (content: string) => c<string>('generate_qr_svg_cmd', { content }),
  copyTextClipboard: (text: string) => c<boolean>('copy_text_clipboard', { text }),
  hubOneClickConnect: (serviceId: string, preferPublic = false) =>
    c<HubOneClickConnectResult>('hub_one_click_connect', { serviceId, preferPublic }),
  openExternalUrl: (url: string) => c<void>('open_external_url', { url }),
  listRecentCheckpoints: (limit = 20) => c<CheckpointSummary[]>('list_recent_checkpoints', { limit }),
  copyPortableToDesktop: z<string>('copy_portable_to_desktop_cmd'),
  exportRedactedDiagnostics: (netDiagNote?: string | null) =>
    c<string>('export_redacted_diagnostics_cmd', { netDiagNote: netDiagNote ?? null }),
  getEngineVersions: z<EngineCenterSnapshot>('get_engine_versions_cmd'),
  upgradeEngineBinary: (engineId: string) =>
    c<EngineStatusItem>('upgrade_engine_binary_cmd', { engineId }),
  dismissLastCrash: z<boolean>('dismiss_last_crash_cmd'),
  exportDiagnosticBundle: (netDiagNote?: string | null) =>
    c<DiagnosticBundleExport>('export_diagnostic_bundle_cmd', { netDiagNote: netDiagNote ?? null }),
  checkAppUpdate: z<ReleaseCheckResult>('check_app_update_cmd'),
  getRemoteConfigState: z<RemoteConfigState>('get_remote_config_state'),
  refreshRemoteConfig: z<RemoteConfigState>('refresh_remote_config'),
  getBackgroundImage: z<BackgroundImagePayload | null>('get_background_image'),
  setBackgroundImage: (dataUrl: string | null) => c<AppStateSnapshot>('set_background_image', { dataUrl }),

  // Wave 2 生态接口（静态预览向后兼容）
  getAwayReadinessEnv: (): Promise<AwayReadinessEnv> =>
    isTauriRuntime()
      ? c<AwayReadinessEnv>('get_away_readiness_env')
      : Promise.resolve({
          platform: 'web',
          ac_sleep_timeout_mins: null,
          power_plan_name: null,
          oauth_min_remaining_days: null,
          oauth_client_count: 0,
          can_disable_ac_sleep: false,
        }),
  getGeminiBridgeStatus: (): Promise<GeminiBridgeStatus> =>
    isTauriRuntime()
      ? c<GeminiBridgeStatus>('get_gemini_bridge_status')
      : Promise.resolve({
          has_token: false,
          token_masked: null,
          gemini_mcp_url: null,
          native_host_registered_chromium: false,
          native_host_registered_firefox: false,
          registered_chromium_ids: [],
          registered_firefox_ids: [],
          control_port: null,
          extension_dir: null,
        }),
  issueGeminiPathToken: z<GeminiTokenIssueResult>('issue_gemini_path_token'),
  revokeGeminiPathToken: z<boolean>('revoke_gemini_path_token'),
  registerGeminiExtensionHost: (browser: 'chromium' | 'firefox', extensionId: string) =>
    c<HubActionResult>('register_gemini_extension_host', { browser, extensionId }),
  openGeminiExtensionFolder: z<void>('open_gemini_extension_folder'),
  getPinkyStatus: (): Promise<PinkyStatus> =>
    isTauriRuntime()
      ? c<PinkyStatus>('get_pinky_status')
      : Promise.resolve({
          installed: false,
          exe_path: null,
          running_http: false,
          http_port: 7465,
          has_token: false,
          bridge_enabled: false,
          remote_mcp_url: null,
        }),
  setPinkyBridgeEnabled: (enabled: boolean) => c<PinkyStatus>('set_pinky_bridge_enabled', { enabled }),
  savePinkyAgentToken: (token: string) => c<PinkyStatus>('save_pinky_agent_token', { token }),
  launchPinkyApp: z<HubActionResult>('launch_pinky_app'),
  listOwnerNotes: (): Promise<OwnerNoteItem[]> =>
    isTauriRuntime() ? c<OwnerNoteItem[]>('list_owner_notes') : Promise.resolve([]),
  cancelOwnerNote: (id: string) => c<boolean>('cancel_owner_note', { id }),
  enqueueOwnerNote: (message: string, clientTag?: string | null, mode?: 'note' | 'steer') =>
    c<OwnerNoteItem>('enqueue_owner_note', {
      clientTag: clientTag ?? null,
      message,
      mode: mode ?? null,
    }),
  getWebQuotaStatus: (): Promise<WebQuotaStatus> =>
    isTauriRuntime() ? c<WebQuotaStatus>('get_webquota_status') : Promise.resolve(createEmptyWebQuotaStatus()),
  webquotaEnable: (enabled: boolean) => c<WebQuotaStatus>('webquota_enable', { enabled }),
  webquotaCopyKey: (kind: WebQuotaKeyKind) => c<boolean>('webquota_copy_key', { kind }),
  webquotaCopyRemoteUrl: z<boolean>('webquota_copy_remote_url'),
  webquotaRotateKey: (kind: WebQuotaKeyKind) => c<WebQuotaStatus>('webquota_rotate_key', { kind }),
  webquotaSetRemote: (enabled: boolean) => c<WebQuotaStatus>('webquota_set_remote', { enabled }),
  webquotaTestPrompt: z<WebQuotaTestPromptResult>('webquota_test_prompt'),
  webquotaConnectAntigravity: (target: WebQuotaAntigravityTarget) =>
    c<WebQuotaConnectResult>('webquota_connect_antigravity', { target }),
  webquotaPreviewRevertAntigravity: (target: WebQuotaAntigravityTarget) =>
    c<WebQuotaRevertPlan>('webquota_preview_revert_antigravity', { target }),
  webquotaRevertAntigravity: (
    target: WebQuotaAntigravityTarget,
    confirmConflicts?: string[],
    expectedSnapshotToken?: string,
  ) =>
    c<WebQuotaRevertResult>('webquota_revert_antigravity', {
      target,
      confirmConflicts: confirmConflicts ?? null,
      expectedSnapshotToken: expectedSnapshotToken ?? null,
    }),
  webquotaRestoreLegacyBackup: (target: WebQuotaAntigravityTarget) =>
    c<boolean>('webquota_restore_legacy_backup', { target }),
  clientPreview: (target: ClientTargetId, action: ClientAction, routeRef?: string | null) =>
    c<PreviewPlan>('client_preview', { target, action, routeRef: routeRef ?? null }),
  clientRequestApproval: (planId: string) => c<string>('client_request_approval', { planId }),
  clientCommit: (planId: string, requestId: string) =>
    c<CommitResult>('client_commit', { planId, requestId }),
  wqPlan: (
    instance: InstanceRef,
    action: WqAction,
    accountRefs: string[] = [],
    componentRef?: string | null,
    presetRef?: string | null,
  ) =>
    c<PreviewPlan>('wq_plan', {
      instance,
      action,
      accountRefs,
      componentRef: componentRef ?? null,
      presetRef: presetRef ?? null,
    }),
  wqRequestApproval: (planId: string) => c<string>('wq_request_approval', { planId }),
  wqApply: (planId: string, requestId: string) => c<CommitResult>('wq_apply', { planId, requestId }),
  wqSnapshot: (instance: InstanceRef = { instanceId: 'default', epoch: 0 }) =>
    c<WebQuotaSnapshot>('wq_snapshot', { instance }),
  wqCheck: (instance: InstanceRef = { instanceId: 'default', epoch: 0 }) =>
    c<WebQuotaCheckItem[]>('wq_check', { instance }),
  cageCandidate: z<boolean>('cage_candidate'),
  cageStatusOnce: z<CageView>('cage_status_once'),
  envShieldSnapshot: z<EnvShieldSnapshotDto>('env_shield_snapshot'),
  envShieldSaveNodeOrChain: (req: SaveNodeChainReq) =>
    c<EnvShieldSnapshotDto>('env_shield_save_node_or_chain', { req }),
  envShieldOpenSlotCapsule: (slotId: string, kind: 'browser' | 'terminal') =>
    c<CapsuleLaunchResultDto>('env_shield_open_slot_capsule', { slotId, slot_id: slotId, kind }),
  envShieldRunCheck: (target: 'host' | 'phone', targetCountry = 'US') =>
    c<EnvCheckItemDto[]>('env_shield_run_check', { target, targetCountry, target_country: targetCountry }),
  webquotaRefreshRealQuota: z<AccountRealQuotaDto[]>('webquota_refresh_real_quota'),
};

export const envShieldSnapshot = ipc.envShieldSnapshot;
export const envShieldSaveNodeOrChain = ipc.envShieldSaveNodeOrChain;
export const envShieldOpenSlotCapsule = ipc.envShieldOpenSlotCapsule;
export const envShieldRunCheck = ipc.envShieldRunCheck;
export const webquotaRefreshRealQuota = ipc.webquotaRefreshRealQuota;

export function extractDriftAlert(
  a: SlotSyncAlertDto | null | undefined,
): { expected: string; observed: string } | null {
  if (!a || typeof a !== 'object') return null;
  if ('kind' in a && a.kind === 'IdentityOrTierDrift') return { expected: a.expected, observed: a.observed };
  if ('IdentityOrTierDrift' in a && a.IdentityOrTierDrift) return a.IdentityOrTierDrift;
  return null;
}

export async function writeClipboardText(text: string): Promise<boolean> {
  if (isTauriRuntime()) {
    try {
      if (await ipc.copyTextClipboard(text)) return true;
    } catch {
      // Fallback to browser clipboard API below.
    }
  }
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

type RawPhysPos = { x: number; y: number } | { Physical: { x: number; y: number } };
type RawPhysSize = { width: number; height: number } | { Physical: { width: number; height: number } };
type RawMonitor = { scaleFactor: number; workArea: { position: RawPhysPos; size: RawPhysSize } };

const currentWinLabel = (): string =>
  (window as unknown as { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } })
    .__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? 'main';

export const tauriWin = {
  isMaximized: () => invoke<boolean>('plugin:window|is_maximized', { label: currentWinLabel() }),
  maximize: () => invoke<void>('plugin:window|maximize', { label: currentWinLabel() }),
  unmaximize: () => invoke<void>('plugin:window|unmaximize', { label: currentWinLabel() }),
  minimize: () => invoke<void>('plugin:window|minimize', { label: currentWinLabel() }),
  outerPosition: () => invoke<RawPhysPos>('plugin:window|outer_position', { label: currentWinLabel() }),
  outerSize: () => invoke<RawPhysSize>('plugin:window|outer_size', { label: currentWinLabel() }),
  setLogicalPosition: (x: number, y: number) =>
    invoke<void>('plugin:window|set_position', { label: currentWinLabel(), value: { Logical: { x, y } } }),
  setLogicalSize: (width: number, height: number) =>
    invoke<void>('plugin:window|set_size', { label: currentWinLabel(), value: { Logical: { width, height } } }),
  currentMonitor: () => invoke<RawMonitor | null>('plugin:window|current_monitor'),
  toLogicalPos: (p: RawPhysPos, scale: number) => {
    const raw = 'Physical' in p ? p.Physical : p;
    return { x: raw.x / scale, y: raw.y / scale };
  },
  toLogicalSize: (s: RawPhysSize, scale: number) => {
    const raw = 'Physical' in s ? s.Physical : s;
    return { width: raw.width / scale, height: raw.height / scale };
  },
};
