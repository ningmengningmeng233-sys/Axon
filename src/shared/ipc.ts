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

export interface WorkspaceSafetyPolicy {
  read_only: boolean;
  auto_approve_readonly_cmds: boolean;
  auto_approve_normal_writes: boolean;
  trusted_auto_approve?: boolean;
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
  relay_price_percent?: number;
  allow_third_party_cred_scan?: boolean;
}

export const DEFAULT_APPEARANCE_CONFIG: AppearanceConfig = {
  theme_preset: 'obsidian-prism',
  glass_opacity: 95,
  glass_blur: 18,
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
  relay_price_percent: 100,
  allow_third_party_cred_scan: false,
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
  daily_budget_amount?: number;
  daily_budget_currency?: string;
  task_watchdog_enabled?: boolean;
  task_watchdog_sound?: boolean;
  ball_opacity?: number;
  ball_size?: 'sm' | 'md' | 'lg';
  ball_menu_shortcuts?: BallMenuShortcut[];
  keep_awake_on_tunnel?: boolean;
  lan_gate_pin?: string | null;
  onboarding_dismissed?: boolean;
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
  running_in_temp?: boolean;
  exe_dir?: string | null;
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
}

export interface HubSnapshot {
  tailscale: TailscaleEnvStatus;
  cloudflared_installed: boolean;
  active_mcp_public_url: string | null;
  active_mcp_endpoint: string | null;
  phone: PhoneAdbStatus;
  services: HubServiceStatus[];
  onboarding_steps: [boolean, boolean, boolean];
  onboarding_dismissed: boolean;
  lan_ips?: string[];
  active_gates?: GateInfo[];
  presets?: HubServiceProfile[];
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
} as const;

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function friendlyErrorHint(raw: string): string {
  const s = raw.trim();
  const low = s.toLowerCase();
  if (/econnrefused|10061|connection refused/i.test(low)) {
    return `连不上目标软件（连接被拒绝，可能程序还没启动或端口填错了）。详情：${s}`;
  }
  if (/\b401\b|unauthorized/i.test(low)) {
    return `访问口令不对或旧令牌已过期，请重新复制最新地址。详情：${s}`;
  }
  if (/\b403\b|forbidden/i.test(low)) {
    return `没有访问权限或触发安全策略限制。详情：${s}`;
  }
  if (/\b404\b|not found/i.test(low)) {
    return `找不到对应路径（地址可能少写了结尾路径或软件版本太旧）。详情：${s}`;
  }
  if (/\b429\b|rate limit|too many requests/i.test(low)) {
    return `请求太频繁被暂时限流，请等几分钟再试或切换稳定通道。详情：${s}`;
  }
  if (/\b50[023]\b|bad gateway|service unavailable/i.test(low)) {
    return `对方服务暂时没响应或通道正在重启，请稍后再试。详情：${s}`;
  }
  if (/timed out|timeout/i.test(low)) {
    return `连接超时（可能是代理、网络波动或防火墙拦截）。详情：${s}`;
  }
  if (/os error 10048|address already in use/i.test(low)) {
    return `端口已被电脑上其他软件占用，换个端口或在托盘关闭重复进程即可。详情：${s}`;
  }
  return s;
}

export function formatIpcError(e: unknown): string {
  let raw = '';
  if (typeof e === 'string') raw = e;
  else if (e instanceof Error) raw = e.message;
  else if (e && typeof e === 'object') {
    const vals = Object.values(e).filter(
      (v): v is string => typeof v === 'string' && v.trim().length > 0,
    );
    raw = vals.length > 0 ? vals.join('：') : String(e);
  } else {
    raw = String(e);
  }
  return friendlyErrorHint(raw);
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
  getBallMenuState: z<BallMenuState>('get_ball_menu_state'),
  runBallMenuAction: (action: string) => c<void>('run_ball_menu_action', { action }),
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
  setOnboardingDismissed: (dismissed: boolean) => c<void>('set_onboarding_dismissed', { dismissed }),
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
  checkAppUpdate: z<ReleaseCheckResult>('check_app_update_cmd'),
};
