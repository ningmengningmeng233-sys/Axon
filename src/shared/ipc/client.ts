import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { HAS_FEAT_MULTI_INSTANCE, HAS_FEAT_RULES } from '../channel.ts';
import { createFeatureUnavailableError } from './errors.ts';
import type {
  AccountRealQuotaDto,
  ActivitySessionGroup,
  AgentRuleBackupItemDto,
  AgentRuleCommitResultDto,
  AgentRuleDraftClearReq,
  AgentRuleDraftCloseAckReq,
  AgentRuleDraftCloseAckResp,
  AgentRuleDraftSyncAckDto,
  AgentRuleDraftSyncReq,
  AgentRulePresetActionReq,
  AgentRulePresetActionResp,
  AgentRulePreviewPlanDto,
  AgentRulePreviewPlanReq,
  AgentRuleReadTargetDto,
  AgentRuleRecoverTxResultDto,
  AgentRuleRegisterCustomReq,
  AgentRuleScanWorkspaceResultDto,
  AgentRulesStateDto,
  AgentRuleTargetDto,
  AppStateSnapshot,
  AppearanceConfig,
  ApprovalRequestPayload,
  AwayReadinessEnv,
  BackgroundImagePayload,
  BallMenuState,
  BridgePeerProfile,
  BridgeQuizReport,
  CageView,
  CapsuleLaunchResultDto,
  CheckpointSummary,
  ClientAction,
  ClientTargetId,
  CommitResult,
  CurrencyCode,
  CustomApiPlanConfig,
  CustomApiPlanView,
  CustomPlanTestResult,
  DashboardRulesNavHintDto,
  DashboardTab,
  DelegateOverviewDto,
  DeleteCustomApiPlanOptions,
  DiagnosticBundleExport,
  DiscoveredEndpoint,
  EndpointHealthResult,
  EndpointModelsRequest,
  EndpointModelsResponse,
  EngineCenterSnapshot,
  EngineStatusItem,
  EnvCheckItemDto,
  EnvShieldSnapshotDto,
  ExportFormat,
  FingerprintBaseline,
  FingerprintProbeRequest,
  FingerprintReport,
  GeminiBridgeStatus,
  GeminiTokenIssueResult,
  HubActionResult,
  HubOneClickConnectResult,
  HubProbeResult,
  HubServiceProfile,
  HubSnapshot,
  InstanceRef,
  LanGateQrResult,
  LegacyImportApplyOutcome,
  LimitProviderStatus,
  MonitorConfig,
  MonitorSnapshot,
  MultiInstanceAdapterDto,
  MultiInstanceCreateReq,
  MultiInstanceCreateResultDto,
  MultiInstanceHealthReportDto,
  MultiInstanceLaunchResultDto,
  MultiInstancePreflightReq,
  MultiInstancePreflightResultDto,
  MultiInstanceRecordDto,
  MultiInstanceRemoveResultDto,
  MultiInstanceShortcutResultDto,
  MultiInstanceSummaryDto,
  MultiInstanceUpdateReq,
  NetDiagReport,
  OpenDashboardRulesReq,
  OwnerNoteItem,
  PeriodMonitorStats,
  PickedShortcutTarget,
  PinkyStatus,
  PreviewPlan,
  ReleaseCheckResult,
  RemoteConfigState,
  SaveNodeChainReq,
  SaveSettingsPayload,
  SavedRelayInfo,
  SlotSyncAlertDto,
  SpeedTestReport,
  SpeedTestRequest,
  StealthConfig,
  SwitchWorkspaceOutcome,
  TokenStatsSnapshot,
  TunnelKind,
  TunnelState,
  UpdateStatusDto,
  UsagePeriodKey,
  WebQuotaAntigravityTarget,
  WebQuotaCheckItem,
  WebQuotaConnectResult,
  WebQuotaKeyKind,
  WebQuotaRevertPlan,
  WebQuotaRevertResult,
  WebQuotaSnapshot,
  WebQuotaStatus,
  WebQuotaTestPromptResult,
  WindowBehavior,
  WorkspaceCheckItem,
  WorkspaceRulesPayload,
  WorktreeActionResultDto,
  WorktreeMergePreviewDto,
  WorktreeSandboxItemDto,
  WqAction,
  ZcodeRepairApplyResultDto,
  ZcodeRepairPreviewDto,
  ZcodeRepairRestoreResultDto,
} from './types.ts';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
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
const rejectFeat = <T>(feat: 'agent-rules' | 'multi-instance'): Promise<T> =>
  Promise.reject(createFeatureUnavailableError(feat));

/** 分版 IPC 命令归属清单（供 scripts/check_ipc_parity.mjs 按版核对，零差额）。 */
export const IPC_FEATURE_COMMAND_GROUPS = {
  'agent-rules': [
    'open_dashboard_rules',
    'consume_dashboard_rules_nav',
    'agent_rules_get_state',
    'agent_rules_read_target',
    'agent_rules_register_custom_target',
    'agent_rules_remove_custom_target',
    'agent_rules_preview_plan',
    'agent_rules_commit_plan',
    'agent_rules_recover_transaction',
    'agent_rules_list_backups',
    'agent_rules_preview_restore',
    'agent_rules_preset_action',
    'agent_rules_scan_workspace',
    'agent_rules_cancel_scan',
    'agent_rules_draft_sync',
    'agent_rules_draft_close_ack',
    'agent_rules_draft_clear',
  ],
  'multi-instance': [
    'multi_instance_list_summary',
    'multi_instance_catalog',
    'multi_instance_list',
    'multi_instance_preflight',
    'multi_instance_create',
    'multi_instance_update',
    'multi_instance_launch',
    'multi_instance_health_check',
    'multi_instance_shortcut_action',
    'multi_instance_remove',
    'multi_instance_zcode_repair_preview',
    'multi_instance_zcode_repair_apply',
    'multi_instance_zcode_repair_restore',
  ],
} as const;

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
      axon_saved_tokens: 0,
      axon_calls: 0,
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

export function createEmptyDelegateOverview(): DelegateOverviewDto {
  return {
    tasks: [],
    running_count: 0,
    consecutive_failures: 0,
    circuit_open: false,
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
  listCustomApiPlans: z<CustomApiPlanView[]>('list_custom_api_plans'),
  saveCustomApiPlan: (
    plan: CustomApiPlanConfig,
    secret?: string | null,
    clearSecret = false,
    curlText?: string | null,
  ) =>
    c<LimitProviderStatus[]>('save_custom_api_plan', {
      plan,
      secret: secret ?? null,
      clearSecret,
      curlText: curlText ?? null,
    }),
  deleteCustomApiPlan: (planId: string, opts?: DeleteCustomApiPlanOptions) =>
    c<LimitProviderStatus[]>('delete_custom_api_plan', {
      planId,
      ...(opts?.source ? { source: opts.source } : {}),
      ...(opts?.bindingId !== undefined ? { bindingId: opts.bindingId } : {}),
    }),
  testCustomApiPlan: (
    plan: CustomApiPlanConfig,
    secret?: string | null,
    curlText?: string | null,
  ) =>
    c<CustomPlanTestResult>('test_custom_api_plan', {
      plan,
      secret: secret ?? null,
      curlText: curlText ?? null,
    }),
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
  checkAppUpdateLegacy: z<ReleaseCheckResult>('check_app_update_cmd'),
  checkAppUpdate: (manual = false) => c<UpdateStatusDto>('check_app_update', { manual }),
  applyAppUpdate: z<UpdateStatusDto>('apply_app_update'),
  getUpdateStatus: z<UpdateStatusDto>('get_update_status'),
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
  listDelegateTasks: (): Promise<DelegateOverviewDto> =>
    isTauriRuntime() ? c<DelegateOverviewDto>('list_delegate_tasks') : Promise.resolve(createEmptyDelegateOverview()),
  cancelDelegateTask: (taskId: string) => c<DelegateOverviewDto>('cancel_delegate_task', { taskId }),
  resetDelegateCircuit: z<DelegateOverviewDto>('reset_delegate_circuit'),
  listWorktreeSandboxes: (): Promise<WorktreeSandboxItemDto[]> =>
    isTauriRuntime() ? c<WorktreeSandboxItemDto[]>('list_worktree_sandboxes') : Promise.resolve([]),
  previewWorktreeMerge: (sandboxId: string) =>
    c<WorktreeMergePreviewDto>('preview_worktree_merge', { sandboxId }),
  applyWorktreeMerge: (sandboxId: string, confirmationId: string) =>
    c<WorktreeActionResultDto>('apply_worktree_merge', { sandboxId, confirmationId }),
  discardWorktreeSandbox: (sandboxId: string) =>
    c<WorktreeActionResultDto>('discard_worktree_sandbox', { sandboxId }),

  // ── v2.6.0 规则与提示词中心（@feature:agent-rules，共 17 个命令） ──
  // @feature:agent-rules
  openDashboardRules: (req?: OpenDashboardRulesReq) =>
    HAS_FEAT_RULES
      ? c<void>('open_dashboard_rules', {
          instance_id: req?.instance_id ?? null,
          target_id: req?.target_id ?? null,
        })
      : rejectFeat<void>('agent-rules'),
  // @feature:agent-rules
  consumeDashboardRulesNav: () =>
    HAS_FEAT_RULES
      ? c<DashboardRulesNavHintDto | null>('consume_dashboard_rules_nav')
      : rejectFeat<DashboardRulesNavHintDto | null>('agent-rules'),
  // @feature:agent-rules
  agentRulesGetState: () =>
    HAS_FEAT_RULES
      ? c<AgentRulesStateDto>('agent_rules_get_state')
      : rejectFeat<AgentRulesStateDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesReadTarget: (targetId: string) =>
    HAS_FEAT_RULES
      ? c<AgentRuleReadTargetDto>('agent_rules_read_target', { target_id: targetId })
      : rejectFeat<AgentRuleReadTargetDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesRegisterCustomTarget: (req: AgentRuleRegisterCustomReq) =>
    HAS_FEAT_RULES
      ? c<AgentRuleTargetDto>('agent_rules_register_custom_target', {
          path: req.path,
          label: req.label ?? null,
          format_hint: req.format_hint ?? null,
        })
      : rejectFeat<AgentRuleTargetDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesRemoveCustomTarget: (targetId: string) =>
    HAS_FEAT_RULES
      ? c<boolean>('agent_rules_remove_custom_target', { target_id: targetId })
      : rejectFeat<boolean>('agent-rules'),
  // @feature:agent-rules
  agentRulesPreviewPlan: (req: AgentRulePreviewPlanReq) =>
    HAS_FEAT_RULES
      ? c<AgentRulePreviewPlanDto>('agent_rules_preview_plan', {
          action: req.action,
          target_ids: req.target_ids,
          draft_content: req.draft_content,
          profile_id: req.profile_id ?? null,
          repair_span: req.repair_span ?? null,
        })
      : rejectFeat<AgentRulePreviewPlanDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesCommitPlan: (planId: string) =>
    HAS_FEAT_RULES
      ? c<AgentRuleCommitResultDto>('agent_rules_commit_plan', { plan_id: planId })
      : rejectFeat<AgentRuleCommitResultDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesRecoverTransaction: (txId: string, action: 'rollback_safe' | 'dismiss') =>
    HAS_FEAT_RULES
      ? c<AgentRuleRecoverTxResultDto>('agent_rules_recover_transaction', { tx_id: txId, action })
      : rejectFeat<AgentRuleRecoverTxResultDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesListBackups: (targetId: string) =>
    HAS_FEAT_RULES
      ? c<AgentRuleBackupItemDto[]>('agent_rules_list_backups', { target_id: targetId })
      : rejectFeat<AgentRuleBackupItemDto[]>('agent-rules'),
  // @feature:agent-rules
  agentRulesPreviewRestore: (targetId: string, backupId: string) =>
    HAS_FEAT_RULES
      ? c<AgentRulePreviewPlanDto>('agent_rules_preview_restore', {
          target_id: targetId,
          backup_id: backupId,
        })
      : rejectFeat<AgentRulePreviewPlanDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesPresetAction: (req: AgentRulePresetActionReq) =>
    HAS_FEAT_RULES
      ? c<AgentRulePresetActionResp>('agent_rules_preset_action', {
          action: req.action,
          dir_path: req.dir_path ?? null,
          dir_id: req.dir_id ?? null,
          file_path: req.file_path ?? null,
          preset_id: req.preset_id ?? null,
          name: req.name ?? null,
          content: req.content ?? null,
          page: req.page ?? null,
          page_size: req.page_size ?? null,
        })
      : rejectFeat<AgentRulePresetActionResp>('agent-rules'),
  // @feature:agent-rules
  agentRulesScanWorkspace: (roots: string[], scanId: string, maxDepth = 3) =>
    HAS_FEAT_RULES
      ? c<AgentRuleScanWorkspaceResultDto>('agent_rules_scan_workspace', {
          roots,
          max_depth: maxDepth,
          scan_id: scanId,
        })
      : rejectFeat<AgentRuleScanWorkspaceResultDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesCancelScan: (scanId: string) =>
    HAS_FEAT_RULES
      ? c<boolean>('agent_rules_cancel_scan', { scan_id: scanId })
      : rejectFeat<boolean>('agent-rules'),
  // @feature:agent-rules
  agentRulesDraftSync: (req: AgentRuleDraftSyncReq) =>
    HAS_FEAT_RULES
      ? c<AgentRuleDraftSyncAckDto>('agent_rules_draft_sync', {
          session_id: req.session_id,
          target_key: req.target_key,
          version: req.version,
          content: req.content,
          dirty: req.dirty,
          ime_composing: req.ime_composing,
          persist_enabled: req.persist_enabled ?? false,
        })
      : rejectFeat<AgentRuleDraftSyncAckDto>('agent-rules'),
  // @feature:agent-rules
  agentRulesDraftCloseAck: (req: AgentRuleDraftCloseAckReq) =>
    HAS_FEAT_RULES
      ? c<AgentRuleDraftCloseAckResp>('agent_rules_draft_close_ack', {
          close_req_id: req.close_req_id,
          session_id: req.session_id,
          ack_version: req.ack_version,
          allow_hide: req.allow_hide,
          reason: req.reason ?? null,
        })
      : rejectFeat<AgentRuleDraftCloseAckResp>('agent-rules'),
  // @feature:agent-rules
  agentRulesDraftClear: (req: AgentRuleDraftClearReq) =>
    HAS_FEAT_RULES
      ? c<boolean>('agent_rules_draft_clear', {
          session_id: req.session_id,
          version: req.version,
        })
      : rejectFeat<boolean>('agent-rules'),

  // ── v2.6.0 客户端多开管理器（@feature:multi-instance，共 13 个命令） ──
  // @feature:multi-instance
  multiInstanceListSummary: () =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceSummaryDto[]>('multi_instance_list_summary')
      : rejectFeat<MultiInstanceSummaryDto[]>('multi-instance'),
  // @feature:multi-instance
  multiInstanceCatalog: () =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceAdapterDto[]>('multi_instance_catalog')
      : rejectFeat<MultiInstanceAdapterDto[]>('multi-instance'),
  // @feature:multi-instance
  multiInstanceList: () =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceRecordDto[]>('multi_instance_list')
      : rejectFeat<MultiInstanceRecordDto[]>('multi-instance'),
  // @feature:multi-instance
  multiInstancePreflight: (req: MultiInstancePreflightReq) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstancePreflightResultDto>('multi_instance_preflight', {
          adapter_id: req.adapter_id,
          name: req.name,
          root_dir: req.root_dir,
          binary_path: req.binary_path ?? null,
          custom_args: req.custom_args ?? null,
          custom_env: req.custom_env ?? null,
        })
      : rejectFeat<MultiInstancePreflightResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceCreate: (req: MultiInstanceCreateReq) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceCreateResultDto>('multi_instance_create', {
          adapter_id: req.adapter_id,
          name: req.name,
          root_dir: req.root_dir,
          binary_path: req.binary_path ?? null,
          custom_args: req.custom_args ?? null,
          custom_env: req.custom_env ?? null,
          create_shortcut: req.create_shortcut,
        })
      : rejectFeat<MultiInstanceCreateResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceUpdate: (req: MultiInstanceUpdateReq) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceRecordDto>('multi_instance_update', {
          instance_id: req.instance_id,
          action: req.action,
          name: req.name ?? null,
          binary_path: req.binary_path ?? null,
          root_dir: req.root_dir ?? null,
        })
      : rejectFeat<MultiInstanceRecordDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceLaunch: (instanceId: string, workspaceDir?: string | null) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceLaunchResultDto>('multi_instance_launch', {
          instance_id: instanceId,
          workspace_dir: workspaceDir ?? null,
        })
      : rejectFeat<MultiInstanceLaunchResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceHealthCheck: (instanceId?: string | null) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceHealthReportDto>('multi_instance_health_check', {
          instance_id: instanceId ?? null,
        })
      : rejectFeat<MultiInstanceHealthReportDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceShortcutAction: (
    instanceId: string,
    action: 'create' | 'rebuild' | 'inspect' | 'remove',
  ) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceShortcutResultDto>('multi_instance_shortcut_action', {
          instance_id: instanceId,
          action,
        })
      : rejectFeat<MultiInstanceShortcutResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceRemove: (instanceId: string, moveDataToTrash: boolean) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<MultiInstanceRemoveResultDto>('multi_instance_remove', {
          instance_id: instanceId,
          move_data_to_trash: moveDataToTrash,
        })
      : rejectFeat<MultiInstanceRemoveResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceZcodeRepairPreview: (instanceId?: string | null) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<ZcodeRepairPreviewDto>('multi_instance_zcode_repair_preview', {
          instance_id: instanceId ?? null,
        })
      : rejectFeat<ZcodeRepairPreviewDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceZcodeRepairApply: (repairPlanId: string) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<ZcodeRepairApplyResultDto>('multi_instance_zcode_repair_apply', {
          repair_plan_id: repairPlanId,
        })
      : rejectFeat<ZcodeRepairApplyResultDto>('multi-instance'),
  // @feature:multi-instance
  multiInstanceZcodeRepairRestore: (backupId: string) =>
    HAS_FEAT_MULTI_INSTANCE
      ? c<ZcodeRepairRestoreResultDto>('multi_instance_zcode_repair_restore', {
          backup_id: backupId,
        })
      : rejectFeat<ZcodeRepairRestoreResultDto>('multi-instance'),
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
