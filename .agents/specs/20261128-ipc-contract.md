# 灵桥 × Token-Monitor 二合一共享 IPC 与数据契约（Author & Reviewer 唯一基准）

> 严格约束：所有 Rust `AppConfig` 新增字段必须带 `#[serde(default = "...")]` 确保向后兼容旧 `config.json`；所有 Tauri 命令参数使用明确的 camelCase（单参数或显式字段名）；严禁向 git 写入任何个人凭据或本机真实监控缓存。

## 1. `AppConfig` 扩展字段（Rust `config.rs` & TS `src/shared/ipc.ts`）
保留现有字段不变，新增（全部 `#[serde(default)]`）：
```ts
export type WindowBehavior = 'topmost' | 'normal' | 'desktop';
export type WindowsBackdrop = 'acrylic' | 'blur';
export type CurrencyCode = 'CNY' | 'USD';
export type UsagePeriodKey = 'today' | 'week' | 'last7d' | 'month' | 'last30d' | 'all';

export interface AppearanceConfig {
  theme_preset: string;            // default: "smoked-glass" (支持 Token-Monitor 预设 id)
  glass_opacity: number;           // 0..100, default: 68
  glass_blur: number;              // 0..64, default: 32
  ui_zoom: number;                 // 70..160, default: 100
  windows_backdrop: WindowsBackdrop; // default: "acrylic"
  accent_color: string | null;     // optional custom hex
  background_image: string | null; // optional local data URL / path
  background_opacity: number;      // 0..100, default: 28
}

export interface HomeModulePref {
  id: 'overview' | 'limits' | 'clients' | 'heatmap' | 'sessions';
  visible: boolean;
}

export interface MonitorConfig {
  currency: CurrencyCode;          // default: "CNY"
  default_period: UsagePeriodKey;  // default: "today"
  refresh_interval_sec: number;    // default: 60
  enabled_clients: string[];       // empty = all detected
  enabled_limit_providers: string[]; // empty = auto-detected + configured
  home_modules: HomeModulePref[];  // default order: overview, limits, clients, heatmap, sessions
  dismissed_tm_import: boolean;    // default: false
  imported_tm_at_unix: number | null;
}

// AppConfig 新增字段：
// window_behavior: WindowBehavior          (default: "normal")
// toggle_panel_shortcut: string            (default: "Alt+Space")
// edge_dock_enabled: boolean               (default: false)
// edge_dock_side: 'left' | 'right'         (default: "right")
// auto_reconnect_tunnel: boolean           (default: true)
// last_active_tunnel_kind: TunnelKind|null (default: null)
// panel_bounds: [number, number, number, number] | null // [x, y, w, h]
// appearance: AppearanceConfig
// monitor: MonitorConfig
```

## 2. 全机 AI 监控快照类型（`MonitorSnapshot`）
```ts
export interface ClientUsageItem {
  id: string;              // e.g. "antigravity", "codex", "claude", "cursor", "ollama", "lingoball"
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

export interface DailyUsageBucket {
  date: string;            // "YYYY-MM-DD"
  weekday: number;         // 0=Sun..6=Sat
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cost_usd: number;
  message_count: number;
  by_client: Record<string, number>;      // client_id -> tokens
  by_client_cost: Record<string, number>; // client_id -> cost_usd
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
  cache_hit_ratio: number; // 0..1
  clients: ClientUsageItem[];
  models: ModelUsageItem[];
}

export interface LimitWindowItem {
  label: string;           // e.g. "5h 窗口", "周额度", "月度余额"
  used_percent: number;    // 0..100
  remaining_percent: number; // 0..100
  reset_at_unix: number | null;
  reset_text: string;      // e.g. "2h 14m 后重置"
  balance_text: string | null; // e.g. "$14.20" / "¥38.50"
  burn_rate_per_hour: number | null;
}

export interface LimitProviderStatus {
  id: string;              // e.g. "claude", "codex", "antigravity", "cursor", "deepseek", "minimax", "kimi", "zai", "openrouter", "copilot", "ollama"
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

export interface MonitorSnapshot {
  loading: boolean;
  tokscale_available: boolean;
  tokscale_version: string | null;
  currency: CurrencyCode;
  usd_to_cny: number;
  rate_source: 'live' | 'cached' | 'fallback';
  periods: Record<UsagePeriodKey, PeriodMonitorStats>;
  daily_history: DailyUsageBucket[]; // 最多 370 天，升序
  limits: LimitProviderStatus[];
  kpis: MonitorSummaryKpis;
  local_runtimes: { id: string; label: string; running: boolean; loaded_models: string[] }[];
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
```

## 3. 新增 Tauri Commands（Rust `lib.rs` `generate_handler!` & TS `src/shared/ipc.ts`）
全部保留原有命令不删不改签名，新增以下命令：
- `get_monitor_snapshot()` → `Promise<MonitorSnapshot>`（立即返回内存/磁盘缓存，极速零阻塞）
- `refresh_monitor_usage(force?: boolean)` → `Promise<MonitorSnapshot>`（异步触发 `tokscale` + 本地模型扫描并推送 `lingoball://monitor-updated`）
- `refresh_limits(providerId?: string | null)` → `Promise<LimitProviderStatus[]>`（刷新全部或指定套餐额度并推送 `lingoball://monitor-updated`）
- `set_limit_credential(providerId: string, secret: string, baseUrl?: string | null)` → `Promise<LimitProviderStatus[]>`（加密存入 `secrets.enc`，空串即清除）
- `detect_token_monitor_import()` → `Promise<TokenMonitorImportInfo>`
- `import_token_monitor_data(includeSettings?: boolean, includeCredentials?: boolean)` → `Promise<TokenMonitorImportResult>`
- `dismiss_token_monitor_import()` → `Promise<void>`
- `set_window_behavior(behavior: WindowBehavior)` → `Promise<AppStateSnapshot>`（应用 `topmost` / `normal` / `desktop` Win32 行为）
- `update_appearance(appearance: Partial<AppearanceConfig>)` → `Promise<AppStateSnapshot>`（同步应用 Windows Acrylic/Blur 材质、透明度、缩放并推送 `lingoball://appearance-updated`）
- `update_monitor_config(patch: Partial<MonitorConfig>)` → `Promise<AppStateSnapshot>`（币种/周期/模块显隐与顺序/客户端勾选）
- `set_toggle_shortcut(shortcut: string)` → `Promise<AppStateSnapshot>`（注册全局呼出快捷键，冲突时返回友好中文错误）
- `set_edge_dock(enabled: boolean, side?: 'left' | 'right')` → `Promise<AppStateSnapshot>`（创建/显隐 `edge-dock` 窗口）
- `set_auto_reconnect_tunnel(enabled: boolean)` → `Promise<AppStateSnapshot>`
- `open_dashboard_window(initialTab?: 'overview' | 'trends' | 'clients' | 'sessions')` → `Promise<void>`（打开或前置 `dashboard` 宽屏窗口）
- `close_dashboard_window()` → `Promise<void>`
- `get_activity_sessions(limit?: number)` → `Promise<ActivitySessionGroup[]>`
- `rollback_session(checkpointIds: string[])` → `Promise<{ restored: number; errors: string[] }>`
- `export_usage_report(format: 'csv' | 'json' | 'html', period: UsagePeriodKey)` → `Promise<{ saved_path: string | null; bytes: number }>`（调系统保存框写出账单）

## 4. 新增 Tauri Events（实时推送）
- `lingoball://monitor-updated` → payload `MonitorSnapshot`
- `lingoball://appearance-updated` → payload `{ theme: ThemeMode; appearance: AppearanceConfig }`
- `lingoball://dashboard-tab` → payload `{ tab: 'overview' | 'trends' | 'clients' | 'sessions' }`
