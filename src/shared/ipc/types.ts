declare global {
  const __FUSION_ENABLE_B04__: boolean | undefined;
  const __FUSION_ENABLE_P1__: boolean | undefined;
  interface ImportMeta {
    readonly env: {
      readonly VITE_FUSION_TIER?: string;
      readonly VITE_ENABLE_B04?: boolean | string;
      readonly VITE_ENABLE_P1?: boolean | string;
      readonly VITE_PUBLIC_DIST?: boolean | string;
      readonly VITE_FEAT_RULES?: boolean | string;
      readonly VITE_FEAT_MULTI_INSTANCE?: boolean | string;
      readonly VITE_AXON_EDITION?: 'lite' | 'full';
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
export type DashboardTab = 'overview' | 'trends' | 'clients' | 'projects' | 'fingerprint' | 'sessions' | 'rules';
export type ExportFormat = 'csv' | 'json' | 'html';
export type OnboardingProfile = 'quota' | 'bridge' | 'full';
export type UpdatePolicy = 'auto' | 'notify' | 'off';
export type UiLocale = 'zh-CN' | 'en';
export type UpdateStateKind =
  | 'idle'
  | 'checking'
  | 'available'
  | 'downloading'
  | 'verifying'
  | 'ready'
  | 'up_to_date'
  | 'error'
  | 'rolled_back'
  | 'rollback_failed';

export interface UpdateStatusDto {
  state: UpdateStateKind;
  current_version: string;
  latest_version?: string | null;
  notes?: string | null;
  download_url?: string | null;
  sha256?: string | null;
  progress_pct?: number | null;
  error?: string | null;
  last_checked_unix?: number | null;
  can_auto_apply?: boolean;
  release_url?: string | null;
}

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
  custom_api_plans?: CustomApiPlanConfig[];
}

export type CustomApiPlanMode = 'auto' | 'json' | 'browser_push';
export type CustomApiPlanAuthKind = 'bearer' | 'header' | 'cookie' | 'none';
export type CustomApiPlanUnit = 'auto' | 'percent' | 'usd' | 'cny' | 'credits' | 'times';
export type CustomPlanDeleteSource = 'custom_plan' | 'browser_push';

export interface DeleteCustomApiPlanOptions {
  source?: CustomPlanDeleteSource;
  bindingId?: string | null;
}

export interface CustomApiPlanConfig {
  id: string;
  label: string;
  mode: CustomApiPlanMode;
  endpoint_url: string;
  http_method: 'GET' | 'POST';
  auth_kind: CustomApiPlanAuthKind;
  auth_header: string | null;
  extra_headers: Record<string, string>;
  request_body: string | null;
  plan_name_path: string | null;
  used_path: string | null;
  remaining_path: string | null;
  total_path: string | null;
  used_percent_path: string | null;
  reset_at_path: string | null;
  window_label: string | null;
  unit: CustomApiPlanUnit;
  scale_divisor: number | null;
  enabled: boolean;
}

export interface CustomApiPlanView {
  plan: CustomApiPlanConfig;
  has_secret: boolean;
}

export interface ParsedCurlDraftPreview {
  suggested_label: string;
  endpoint_url: string;
  http_method: string;
  auth_kind: string;
  auth_header: string | null;
  has_secret: boolean;
  extra_headers: Record<string, string>;
  request_body: string | null;
}

export interface JsonFieldPreview {
  path: string;
  value_type: string;
  sample: string;
}

export interface AutoDetectedJsonFields {
  plan_name_path: string | null;
  remaining_path: string | null;
  used_path: string | null;
  total_path: string | null;
  used_percent_path: string | null;
  reset_at_path: string | null;
  unit: string;
  detected_preset: string | null;
  field_previews: JsonFieldPreview[];
}

export interface CustomPlanTestResult {
  ok: boolean;
  status: LimitProviderStatus;
  parsed_draft: ParsedCurlDraftPreview | null;
  detected_fields: AutoDetectedJsonFields | null;
  raw_json_preview: string | null;
  error_message: string | null;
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
  cloudflare_protocol?: string | null;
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
  onboarding_profile?: OnboardingProfile | null;
  update_policy?: UpdatePolicy;
  ui_locale?: UiLocale;
  build_edition?: 'lite' | 'full';
  feat_agent_rules?: boolean;
  feat_multi_instance?: boolean;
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
  onboarding_profile?: OnboardingProfile | null;
  update_policy?: UpdatePolicy;
  ui_locale?: UiLocale;
  build_edition?: 'lite' | 'full';
  feat_agent_rules?: boolean;
  feat_multi_instance?: boolean;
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
  source: 'tokscale' | 'local_runtime' | 'axon' | 'imported';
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
  credential_source: 'local_auto' | 'imported' | 'manual' | 'browser_push' | 'custom_plan' | 'none';
  unavailable_reason?: string | null;
  billing_mode?: 'payg' | 'subscription' | 'unlimited' | 'unknown' | string;
  native_balance?: number | null;
  native_currency?: string | null;
  console_url?: string | null;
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
  axon_saved_tokens: number;
  axon_calls: number;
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
  cloudflare_protocol?: string | null;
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
  onboarding_profile?: OnboardingProfile | null;
  update_policy?: UpdatePolicy;
  ui_locale?: UiLocale;
  build_edition?: 'lite' | 'full';
  feat_agent_rules?: boolean;
  feat_multi_instance?: boolean;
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
  last_error?: string | null;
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

export type ClientKeyBindingState =
  | 'pending_bind'
  | 'pending_verify'
  | 'verified'
  | 'rebind_required'
  | 'legacy_plaintext';

export interface ClientApplyReport {
  target?: string;
  models_written?: string[];
  needs_safe_storage_key_sync?: boolean;
  key_binding_state?: ClientKeyBindingState | (string & {});
  short_id_collision_detected?: boolean;
}

export interface ClientTargetStatus {
  target: string;
  managed_count?: number;
  needs_safe_storage_key_sync?: boolean;
  key_binding_state?: ClientKeyBindingState | (string & {});
  short_id_collision_detected?: boolean;
}

export interface WebQuotaConnectResult {
  path: string;
  backup_path: string;
  models_written: string[];
  needs_safe_storage_key_sync?: boolean;
  key_binding_state?: ClientKeyBindingState | (string & {});
  short_id_collision_detected?: boolean;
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
  needs_safe_storage_key_sync?: boolean;
  key_binding_state?: ClientKeyBindingState | (string & {});
  short_id_collision_detected?: boolean;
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
  lastError?: string | null;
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
  available_update_version?: string | null;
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
  MONITOR_UPDATED: 'axon://monitor-updated',
  APPEARANCE_UPDATED: 'axon://appearance-updated',
  DASHBOARD_TAB: 'axon://dashboard-tab',
  OPEN_SETTINGS: 'axon://open-settings',
  BRIDGE_FINGERPRINT_UPDATED: 'bridge://fingerprint-updated',
  MCP_UNAUTHORIZED: 'mcp://unauthorized',
  MCP_CLIENT_CONNECTED: 'mcp://client-connected',
  REMOTE_CONFIG_UPDATED: 'axon://remote-config-updated',
  UPDATE_STATUS: 'axon://update-status',
  LOCALE_CHANGED: 'axon://locale-changed',
  DASHBOARD_RULES_NAV: 'dashboard://rules-nav',
  DASHBOARD_CLOSE_CHECK: 'dashboard://close-check',
} as const;

export const EVENT_DASHBOARD_RULES_NAV = TAURI_EVENTS.DASHBOARD_RULES_NAV;
export const EVENT_DASHBOARD_CLOSE_CHECK = TAURI_EVENTS.DASHBOARD_CLOSE_CHECK;

export type DelegateTaskState = 'running' | 'done' | 'partial' | 'failed' | 'cancelled';

export interface DelegateTaskSummaryDto {
  task_id: string;
  title: string;
  model: string;
  status: DelegateTaskState;
  created_at_ms: number;
  updated_at_ms: number;
  elapsed_ms: number;
  result_path: string;
  result_preview: string;
  error: string | null;
}

export interface DelegateOverviewDto {
  tasks: DelegateTaskSummaryDto[];
  running_count: number;
  consecutive_failures: number;
  circuit_open: boolean;
}

export interface WorktreeSandboxItemDto {
  id: string;
  branch: string;
  path: string;
  base_head: string;
  changed_files: number;
}

export interface WorktreeMergePreviewDto {
  sandbox_id: string;
  branch: string;
  has_conflicts: boolean;
  conflict_files: string[];
  changed_files: string[];
  unified_diff: string;
  confirmation_id: string | null;
}

export interface WorktreeActionResultDto {
  ok: boolean;
  message: string;
}

// ── v2.6.0 跨窗只读摘要与定向导航（contract.md §3.1 & §4） ──

export type MultiInstanceStatus = 'running' | 'stopped' | 'unknown' | 'error';

export interface MultiInstanceSummaryDto {
  instance_id: string;
  adapter_id: string;
  display_index: number;
  status: MultiInstanceStatus | string;
  rules_capable: boolean;
}

export interface OpenDashboardRulesReq {
  instance_id?: string | null;
  target_id?: string | null;
}

export interface DashboardRulesNavHintDto {
  instance_id: string | null;
  target_id: string | null;
  resolved_target_id?: string | null;
  expires_at_ms?: number;
}

export interface DashboardCloseCheckPayload {
  close_req_id: string;
  session_id?: string | null;
}

// ── v2.6.0 规则与提示词中心（contract.md §3.2） ──

export type AgentRuleScope = 'global' | 'workspace' | 'instance' | 'custom';
export type AgentRuleFormat = 'markdown' | 'plain' | 'mdc';
export type AgentRuleLoadStatus = 'written' | 'expected_load' | 'possibly_shadowed' | 'unverified' | 'missing';
export type AgentRuleManagedBlockStatus =
  | 'none'
  | 'clean'
  | 'corrupted'
  | 'nested'
  | 'missing_end'
  | 'missing_begin'
  | 'drifted';

export interface AgentRuleMdcMeta {
  raw_frontmatter: string;
  description?: string | null;
  globs?: string[] | null;
  always_apply?: boolean | null;
  unknown_keys?: string[];
  static_verdict: 'ok' | 'unverifiable' | string;
  notes?: string[];
}

export interface AgentRuleTargetDto {
  target_id: string;
  agent_id: string;
  agent_label: string;
  scope: AgentRuleScope;
  label: string;
  path: string;
  exists: boolean;
  byte_len: number;
  char_count: number;
  sha256: string | null;
  format: AgentRuleFormat;
  soft_budget_bytes: number;
  priority_note?: string | null;
  instance_id?: string | null;
  instance_display_index?: number | null;
  load_status: AgentRuleLoadStatus;
  load_notes?: string[];
  managed_block_status: AgentRuleManagedBlockStatus;
  synced_with_draft?: boolean;
  is_custom?: boolean;
  writable?: boolean;
}

export interface AgentRulePresetDirDto {
  dir_id: string;
  path: string;
  label: string;
  builtin?: boolean;
  file_count: number;
}

export interface AgentRulePresetMetaDto {
  preset_id: string;
  name: string;
  path: string;
  dir_id: string;
  byte_len: number;
  updated_at_ms: number;
  format: AgentRuleFormat;
  excerpt?: string | null;
}

export interface AgentRuleDraftSessionDto {
  session_id: string;
  target_key: string;
  version: number;
  content: string;
  dirty: boolean;
  persist_enabled: boolean;
  updated_at_ms: number;
  base_sha256?: string | null;
}

export interface AgentRulePendingTxDto {
  tx_id: string;
  created_at_ms: number;
  action: AgentRulePlanAction | string;
  total_targets: number;
  committed_count: number;
  failed_count: number;
  summary: string;
  recoverable_targets: string[];
}

export interface AgentRulesStateDto {
  targets: AgentRuleTargetDto[];
  preset_dirs: AgentRulePresetDirDto[];
  presets: AgentRulePresetMetaDto[];
  draft: AgentRuleDraftSessionDto | null;
  draft_persist_enabled: boolean;
  pending_transactions: AgentRulePendingTxDto[];
  max_file_bytes: number;
  budget_note?: string | null;
}

export interface AgentRuleReadTargetDto {
  target_id: string;
  path: string;
  exists: boolean;
  content: string;
  sha256: string | null;
  byte_len: number;
  char_count: number;
  eol_style: 'lf' | 'crlf' | 'mixed' | 'none' | string;
  has_bom: boolean;
  has_trailing_newline: boolean;
  managed_block_status: AgentRuleManagedBlockStatus;
  managed_block_profile?: string | null;
  managed_block_sha256?: string | null;
  mdc_meta?: AgentRuleMdcMeta | null;
  load_status: AgentRuleLoadStatus;
  load_notes: string[];
}

export interface AgentRuleRegisterCustomReq {
  path: string;
  label?: string | null;
  format_hint?: AgentRuleFormat | null;
}

export type AgentRulePlanAction =
  | 'sync_managed'
  | 'sync_mirror'
  | 'withdraw_managed'
  | 'repair_managed'
  | 'restore_backup';

export interface AgentRuleRepairSpan {
  start_byte: number;
  end_byte: number;
}

export interface AgentRulePreviewPlanReq {
  action: AgentRulePlanAction;
  target_ids: string[];
  draft_content: string;
  profile_id?: string | null;
  repair_span?: AgentRuleRepairSpan | null;
}

export interface AgentRuleConflictInfoDto {
  target_id: string;
  reason: string;
  baseline_text?: string | null;
  disk_text: string;
  draft_text: string;
  can_manual_repair: boolean;
  suggested_span?: AgentRuleRepairSpan | null;
}

export interface AgentRulePlanTargetPreviewDto {
  target_id: string;
  label: string;
  path: string;
  physical_key: string;
  deduped_aliases?: string[];
  existed: boolean;
  original_sha256: string | null;
  final_sha256: string;
  final_byte_len: number;
  soft_budget_bytes: number;
  over_budget: boolean;
  unified_diff: string;
  conflict?: AgentRuleConflictInfoDto | null;
  warnings: string[];
  blocked_reason?: string | null;
}

export interface AgentRulePreviewPlanDto {
  plan_id: string;
  action: AgentRulePlanAction;
  expires_at_ms: number;
  targets: AgentRulePlanTargetPreviewDto[];
  has_conflicts: boolean;
  can_commit: boolean;
  warnings: string[];
}

export interface AgentRuleCommitTargetResultDto {
  target_id: string;
  label: string;
  path: string;
  status: 'committed' | 'skipped' | 'failed' | 'conflict';
  backup_id?: string | null;
  new_sha256?: string | null;
  error?: string | null;
}

export interface AgentRuleCommitResultDto {
  tx_id: string;
  plan_id: string;
  overall: 'ok' | 'partial' | 'failed';
  results: AgentRuleCommitTargetResultDto[];
  recoverable: boolean;
  message: string;
}

export interface AgentRuleRecoverTxResultDto {
  tx_id: string;
  action: 'rollback_safe' | 'dismiss';
  restored_count: number;
  skipped_external_mod: string[];
  errors: string[];
  message: string;
}

export interface AgentRuleBackupItemDto {
  backup_id: string;
  target_id: string;
  created_at_ms: number;
  sha256: string;
  byte_len: number;
  protected_by_tx: boolean;
  reason?: string | null;
}

export type AgentRulePresetActionKind =
  | 'list'
  | 'add_dir'
  | 'remove_dir'
  | 'import_file'
  | 'read_page'
  | 'save_as'
  | 'delete';

export interface AgentRulePresetActionReq {
  action: AgentRulePresetActionKind;
  dir_path?: string | null;
  dir_id?: string | null;
  file_path?: string | null;
  preset_id?: string | null;
  name?: string | null;
  content?: string | null;
  page?: number | null;
  page_size?: number | null;
}

export interface AgentRulePresetActionResp {
  ok: boolean;
  dirs?: AgentRulePresetDirDto[];
  presets?: AgentRulePresetMetaDto[];
  preset?: AgentRulePresetMetaDto | null;
  page_content?: string | null;
  page?: number;
  total_pages?: number;
  has_more?: boolean;
  message?: string | null;
}

export interface AgentRuleScanHitDto {
  path: string;
  agent_hint: string;
  format: AgentRuleFormat;
  byte_len: number;
  already_registered: boolean;
}

export interface AgentRuleScanWorkspaceResultDto {
  scan_id: string;
  hits: AgentRuleScanHitDto[];
  truncated: boolean;
  cancelled: boolean;
  timed_out: boolean;
  elapsed_ms: number;
}

export interface AgentRuleDraftSyncReq {
  session_id: string;
  target_key: string;
  version: number;
  content: string;
  dirty: boolean;
  ime_composing: boolean;
  persist_enabled?: boolean;
}

export interface AgentRuleDraftSyncAckDto {
  session_id: string;
  ack_version: number;
  accepted: boolean;
  persisted: boolean;
  stale_ignored?: boolean;
}

export interface AgentRuleDraftCloseAckReq {
  close_req_id: string;
  session_id: string;
  ack_version: number;
  allow_hide: boolean;
  reason?: string | null;
}

export interface AgentRuleDraftCloseAckResp {
  ok: boolean;
  hidden: boolean;
}

export interface AgentRuleDraftClearReq {
  session_id: string;
  version: number;
}

// ── v2.6.0 客户端多开管理器（contract.md §3.3） ──

export type MultiInstanceTier = 1 | 2 | 3 | 4;
export type MultiInstanceInstallKind = 'standard' | 'portable' | 'missing' | 'unknown';

export interface MultiInstanceAdapterDto {
  adapter_id: string;
  label: string;
  tier: MultiInstanceTier;
  tier_label: string;
  platform_support: string;
  install_kind: MultiInstanceInstallKind;
  detected_path: string | null;
  capabilities: string[];
  limitations: string[];
  rules_capable: boolean;
  supports_workspace_arg: boolean;
  hard_lock_warning?: string | null;
  macos_keychain_warning?: string | null;
}

export interface MultiInstanceHealthIssueDto {
  code: string;
  severity: 'ok' | 'warn' | 'err';
  title: string;
  detail: string;
  can_repair_zcode?: boolean;
}

export interface MultiInstanceRecordDto {
  instance_id: string;
  adapter_id: string;
  adapter_label?: string;
  display_index: number;
  name: string;
  root_dir: string;
  binary_path: string | null;
  status: MultiInstanceStatus | string;
  pid?: number | null;
  ownership_verified: boolean;
  shortcut_status: 'ok' | 'missing' | 'stale' | 'unsupported' | string;
  shortcut_path?: string | null;
  rules_capable: boolean;
  health_issues: MultiInstanceHealthIssueDto[];
  last_launch_ms?: number | null;
  created_at_ms?: number | null;
}

export interface MultiInstancePreflightReq {
  adapter_id: string;
  name: string;
  root_dir: string;
  binary_path?: string | null;
  custom_args?: string[] | null;
  custom_env?: Record<string, string> | null;
}

export interface MultiInstancePreflightResultDto {
  ok: boolean;
  blockers: string[];
  warnings: string[];
  normalized_root_dir: string;
  resolved_binary_path: string | null;
  portable_override_detected: boolean;
  zcode_conflict_detected: boolean;
  zcode_conflict_detail?: string | null;
  plan_steps: string[];
}

export interface MultiInstanceCreateReq {
  adapter_id: string;
  name: string;
  root_dir: string;
  binary_path?: string | null;
  custom_args?: string[] | null;
  custom_env?: Record<string, string> | null;
  create_shortcut: boolean;
}

export interface MultiInstanceCreateResultDto {
  instance: MultiInstanceRecordDto;
  shortcut_created: boolean;
  shortcut_error?: string | null;
  warnings: string[];
}

export interface MultiInstanceUpdateReq {
  instance_id: string;
  action: 'rename' | 'relocate_binary' | 'relocate_root';
  name?: string | null;
  binary_path?: string | null;
  root_dir?: string | null;
}

export interface MultiInstanceLaunchResultDto {
  instance_id: string;
  pid?: number | null;
  request_ms: number;
  launched_at_ms: number;
  warning?: string | null;
}

export interface MultiInstanceHealthReportDto {
  checked_at_ms: number;
  items: Array<{
    instance_id: string;
    status: MultiInstanceStatus | string;
    issues: MultiInstanceHealthIssueDto[];
  }>;
  zcode_main_issues: MultiInstanceHealthIssueDto[];
}

export interface MultiInstanceShortcutResultDto {
  ok: boolean;
  action: 'create' | 'rebuild' | 'inspect' | 'remove';
  shortcut_path: string | null;
  status: string;
  message: string;
}

export interface MultiInstanceRemoveResultDto {
  removed: boolean;
  data_moved_to_trash: boolean;
  data_preserved: boolean;
  message: string;
}

export interface ZcodeRepairPreviewDto {
  repair_plan_id: string | null;
  needs_repair: boolean;
  setting_path: string | null;
  old_data_base_dir: string | null;
  new_data_base_dir: string | null;
  history_impact: string;
  zcode_running: boolean;
  ownership_confirmed: boolean;
  can_apply: boolean;
  blockers: string[];
  available_backups: Array<{ backup_id: string; created_at_ms: number; path: string }>;
}

export interface ZcodeRepairApplyResultDto {
  ok: boolean;
  backup_id: string | null;
  rolled_back: boolean;
  message: string;
}

export interface ZcodeRepairRestoreResultDto {
  ok: boolean;
  backup_id: string;
  message: string;
}
