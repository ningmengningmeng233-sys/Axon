//! 核心应用配置模型（`AppConfig`）、工作区安全策略、悬浮球快捷项与默认值规范化。

use super::subconfigs::{
    base_theme_for_preset, default_true, AppearanceConfig, AppearancePatch, EnvShieldConfig,
    MonitorConfig, WebQuotaConfig,
};
use axon_core::ProxyMode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowBehavior {
    Topmost,
    #[default]
    Normal,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelKind {
    #[default]
    Ngrok,
    Cloudflare,
    Tailscale,
    Custom,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    Auto,
    #[default]
    Notify,
    Off,
}

pub fn default_ui_locale() -> String {
    "zh-CN".to_string()
}

pub fn normalize_onboarding_profile(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "quota" => Some("quota".to_string()),
        "bridge" => Some("bridge".to_string()),
        "full" => Some("full".to_string()),
        _ => None,
    }
}

pub fn normalize_ui_locale(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("en")
        || trimmed.to_ascii_lowercase().starts_with("en-")
        || trimmed.to_ascii_lowercase().starts_with("en_")
    {
        "en".to_string()
    } else {
        "zh-CN".to_string()
    }
}

fn default_smart_avoid() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StealthConfig {
    pub edge_peek: bool,
    pub hide_fullscreen: bool,
    pub capture_stealth: bool,
    #[serde(default = "default_smart_avoid")]
    pub smart_avoid: bool,
}

impl Default for StealthConfig {
    fn default() -> Self {
        Self {
            edge_peek: true,
            hide_fullscreen: true,
            capture_stealth: false,
            smart_avoid: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBookmark {
    pub workspace_id: String,
    pub path: PathBuf,
    pub read_only: bool,
    pub last_used_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSafetyPolicy {
    pub read_only: bool,
    pub auto_approve_readonly_cmds: bool,
    pub auto_approve_normal_writes: bool,
    #[serde(default)]
    pub trusted_auto_approve: bool,
    #[serde(default)]
    pub full_auto: bool,
    #[serde(default)]
    pub first_connected_announced: bool,
    #[serde(default)]
    pub allowed_command_prefixes: Vec<String>,
}

impl Default for WorkspaceSafetyPolicy {
    fn default() -> Self {
        Self {
            read_only: false,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            trusted_auto_approve: false,
            full_auto: false,
            first_connected_announced: false,
            allowed_command_prefixes: Vec::new(),
        }
    }
}

fn default_theme() -> String {
    "obsidian".to_string()
}

pub(super) fn default_toggle_panel_shortcut() -> String {
    "Ctrl+Shift+Space".to_string()
}

fn default_edge_dock_side() -> String {
    "right".to_string()
}

fn default_budget_currency() -> String {
    "CNY".to_string()
}

fn default_ball_opacity() -> u8 {
    100
}

fn default_ball_size() -> String {
    "md".to_string()
}

pub fn normalize_ball_size(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "sm" | "small" => "sm".to_string(),
        "lg" | "large" => "lg".to_string(),
        _ => "md".to_string(),
    }
}

pub fn normalize_cloudflare_protocol(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("http2") => "http2",
        _ => "auto",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_workspace: Option<PathBuf>,
    #[serde(default)]
    pub extra_workspaces: Vec<PathBuf>,
    pub recent_workspaces: Vec<WorkspaceBookmark>,
    pub tunnel_kind: TunnelKind,
    pub proxy_mode: ProxyMode,
    pub port: u16,
    pub auto_approve_readonly_cmds: bool,
    pub auto_approve_normal_writes: bool,
    pub kill_switch_shortcut: String,
    pub stealth: StealthConfig,
    pub skin: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub workspace_policies: HashMap<String, WorkspaceSafetyPolicy>,
    pub ngrok_domain: Option<String>,
    pub custom_tunnel_url: Option<String>,
    pub custom_tunnel_kind: Option<String>,
    pub custom_tunnel_bin: Option<PathBuf>,
    pub custom_tunnel_server: Option<String>,
    pub custom_tunnel_config: Option<PathBuf>,
    pub cf_named_tunnel: bool,
    #[serde(default)]
    pub cloudflare_protocol: Option<String>,
    pub auto_connect: bool,
    pub show_ball: bool,
    pub ball_position: Option<(i32, i32)>,
    #[serde(default)]
    pub window_behavior: WindowBehavior,
    #[serde(default = "default_toggle_panel_shortcut")]
    pub toggle_panel_shortcut: String,
    #[serde(default)]
    pub edge_dock_enabled: bool,
    #[serde(default = "default_edge_dock_side")]
    pub edge_dock_side: String,
    #[serde(default = "default_true")]
    pub auto_reconnect_tunnel: bool,
    #[serde(default)]
    pub last_active_tunnel_kind: Option<TunnelKind>,
    #[serde(default)]
    pub panel_bounds: Option<[i32; 4]>,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub monitor: MonitorConfig,
    #[serde(default)]
    pub daily_budget_amount: u32,
    #[serde(default = "default_budget_currency")]
    pub daily_budget_currency: String,
    #[serde(default = "default_true")]
    pub task_watchdog_enabled: bool,
    #[serde(default = "default_true")]
    pub task_watchdog_sound: bool,
    #[serde(default = "default_ball_opacity")]
    pub ball_opacity: u8,
    #[serde(default = "default_ball_size")]
    pub ball_size: String,
    #[serde(default = "default_ball_menu_shortcuts")]
    pub ball_menu_shortcuts: Vec<BallMenuShortcut>,
    #[serde(default = "default_hub_services")]
    pub hub_services: Vec<HubServiceProfile>,
    #[serde(default)]
    pub hub_removed_builtin_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub keep_awake_on_tunnel: bool,
    #[serde(default)]
    pub lan_gate_pin: Option<String>,
    #[serde(default)]
    pub remote_config_url: Option<String>,
    #[serde(default)]
    pub remote_config_fallback_url: Option<String>,
    #[serde(default)]
    pub pinky_bridge_enabled: bool,
    #[serde(default)]
    pub webquota: WebQuotaConfig,
    #[serde(default)]
    pub env_shield: EnvShieldConfig,
    #[serde(default)]
    pub onboarding_profile: Option<String>,
    #[serde(default)]
    pub update_policy: UpdatePolicy,
    #[serde(default = "default_ui_locale")]
    pub ui_locale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubServiceProfile {
    pub id: String,
    pub name: String,
    /// "builtin_mcp" | "local_http" | "cli_tool"
    pub kind: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub launch_path: Option<String>,
    #[serde(default)]
    pub launch_args: Vec<String>,
    /// "serve" (private Tailnet) | "funnel" (public) | "none"
    #[serde(default = "default_hub_exposure")]
    pub exposure: String,
    /// Tailscale HTTPS port preference (0 = auto)
    #[serde(default)]
    pub tailscale_port: u16,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub guide_url: Option<String>,
    #[serde(default = "default_true")]
    pub pinned_in_menu: bool,
}

fn default_hub_exposure() -> String {
    "serve".to_string()
}

pub(crate) fn antigravity_usage_monitor_profile() -> HubServiceProfile {
    HubServiceProfile {
        id: "antigravity-usage-monitor".to_string(),
        name: "Antigravity 用量监控".to_string(),
        kind: "local_http".to_string(),
        port: 8788,
        launch_path: None,
        launch_args: Vec::new(),
        exposure: "none".to_string(),
        tailscale_port: 0,
        description: "Antigravity 实时速率/上下文/5h与周配额独立监控面板（默认端口 8788，仅本机使用）".to_string(),
        guide_url: Some("https://github.com/yuhuan-dev/antigravity-usage-monitor".to_string()),
        pinned_in_menu: false,
    }
}

pub(crate) fn dreamskin_prism_profile() -> HubServiceProfile {
    HubServiceProfile {
        id: "dreamskin-prism".to_string(),
        name: "梦境换肤 Prism".to_string(),
        kind: "local_http".to_string(),
        port: 17420,
        launch_path: None,
        launch_args: Vec::new(),
        exposure: "none".to_string(),
        tailscale_port: 0,
        description: "跨 13 端动态壁纸、液态玻璃、莱茵终端与护眼换肤独立工作台（仅本机 17420）"
            .to_string(),
        guide_url: None,
        pinned_in_menu: false,
    }
}

pub fn default_hub_services() -> Vec<HubServiceProfile> {
    let mut services = vec![HubServiceProfile {
        id: "muse-mcp".to_string(),
        name: "Muse / 云电脑连接".to_string(),
        kind: "builtin_mcp".to_string(),
        port: 0,
        launch_path: None,
        launch_args: Vec::new(),
        exposure: "funnel".to_string(),
        tailscale_port: 443,
        description: "把给 AI 的文件夹和手机能力安全连给 Muse 等云电脑".to_string(),
        guide_url: Some("https://tailscale.com/download/windows".to_string()),
        pinned_in_menu: true,
    }];
    services.extend(crate::ext::default_private_hub_services());
    services.push(antigravity_usage_monitor_profile());
    services.push(dreamskin_prism_profile());
    services
}

/// 根据保存前后的服务列表同步内置服务移除墓碑（仅追踪 `default_hub_services()` 中非 `builtin_mcp` 的条目）。
pub(crate) fn sync_hub_removed_builtin_ids(
    prev_services: &[HubServiceProfile],
    next_services: &[HubServiceProfile],
    removed_ids: &mut Vec<String>,
) {
    let builtin_ids: Vec<String> = default_hub_services()
        .into_iter()
        .filter(|s| s.kind != "builtin_mcp")
        .map(|s| s.id)
        .collect();
    removed_ids.retain(|id| !next_services.iter().any(|s| s.id == *id));
    for prev in prev_services {
        if builtin_ids.iter().any(|b| b == &prev.id)
            && !next_services.iter().any(|s| s.id == prev.id)
            && !removed_ids.iter().any(|r| r == &prev.id)
        {
            removed_ids.push(prev.id.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BallMenuShortcut {
    pub id: String,
    pub label: String,
    /// "builtin" | "url" | "path" | "snippet"
    pub kind: String,
    pub target: String,
}

pub fn default_ball_menu_shortcuts() -> Vec<BallMenuShortcut> {
    vec![
        BallMenuShortcut {
            id: "dash".to_string(),
            label: "用量统计".to_string(),
            kind: "builtin".to_string(),
            target: "open_dashboard".to_string(),
        },
        BallMenuShortcut {
            id: "bridge".to_string(),
            label: "开始/停止连接".to_string(),
            kind: "builtin".to_string(),
            target: "toggle_tunnel".to_string(),
        },
        BallMenuShortcut {
            id: "orb_skin".to_string(),
            label: "换球皮肤".to_string(),
            kind: "builtin".to_string(),
            target: "open_orb_skin".to_string(),
        },
        BallMenuShortcut {
            id: "watchdog".to_string(),
            label: "完工提醒".to_string(),
            kind: "builtin".to_string(),
            target: "toggle_watchdog".to_string(),
        },
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_workspace: None,
            extra_workspaces: Vec::new(),
            recent_workspaces: Vec::new(),
            tunnel_kind: TunnelKind::Cloudflare,
            proxy_mode: ProxyMode::Auto,
            port: 3927,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            kill_switch_shortcut: "Ctrl+Shift+Alt+X".to_string(),
            stealth: StealthConfig::default(),
            skin: "prism".to_string(),
            theme: default_theme(),
            workspace_policies: HashMap::new(),
            ngrok_domain: None,
            custom_tunnel_url: None,
            custom_tunnel_kind: None,
            custom_tunnel_bin: None,
            custom_tunnel_server: None,
            custom_tunnel_config: None,
            cf_named_tunnel: false,
            cloudflare_protocol: None,
            auto_connect: false,
            show_ball: true,
            ball_position: None,
            window_behavior: WindowBehavior::Normal,
            toggle_panel_shortcut: default_toggle_panel_shortcut(),
            edge_dock_enabled: false,
            edge_dock_side: default_edge_dock_side(),
            auto_reconnect_tunnel: true,
            last_active_tunnel_kind: None,
            panel_bounds: None,
            appearance: AppearanceConfig::default(),
            monitor: MonitorConfig::default(),
            daily_budget_amount: 0,
            daily_budget_currency: default_budget_currency(),
            task_watchdog_enabled: true,
            task_watchdog_sound: true,
            ball_opacity: default_ball_opacity(),
            ball_size: default_ball_size(),
            ball_menu_shortcuts: default_ball_menu_shortcuts(),
            hub_services: default_hub_services(),
            hub_removed_builtin_ids: Vec::new(),
            keep_awake_on_tunnel: true,
            lan_gate_pin: None,
            remote_config_url: None,
            remote_config_fallback_url: None,
            pinky_bridge_enabled: false,
            webquota: WebQuotaConfig::default(),
            env_shield: EnvShieldConfig::default(),
            onboarding_profile: None,
            update_policy: UpdatePolicy::Notify,
            ui_locale: default_ui_locale(),
        }
    }
}

impl AppConfig {
    pub fn normalized_theme(&self) -> String {
        match self.theme.as_str() {
            "light" => "light".to_string(),
            "obsidian" => "obsidian".to_string(),
            _ => "dark".to_string(),
        }
    }

    pub fn apply_appearance_patch(&mut self, patch: AppearancePatch) {
        let preset_updated = patch.theme_preset.is_some();
        self.appearance.apply_patch(patch);
        if preset_updated {
            self.theme = base_theme_for_preset(&self.appearance.theme_preset).to_string();
        }
    }

    pub fn policy_for_workspace(&self, workspace_id: &str) -> WorkspaceSafetyPolicy {
        if let Some(pol) = self.workspace_policies.get(workspace_id) {
            return pol.clone();
        }
        let read_only = self
            .recent_workspaces
            .iter()
            .find(|b| b.workspace_id == workspace_id)
            .map(|b| b.read_only)
            .unwrap_or(false);
        WorkspaceSafetyPolicy {
            read_only,
            auto_approve_readonly_cmds: self.auto_approve_readonly_cmds,
            auto_approve_normal_writes: self.auto_approve_normal_writes,
            trusted_auto_approve: false,
            full_auto: false,
            first_connected_announced: false,
            allowed_command_prefixes: Vec::new(),
        }
    }

    pub fn set_workspace_policy(&mut self, workspace_id: &str, policy: WorkspaceSafetyPolicy) {
        self.auto_approve_readonly_cmds = policy.auto_approve_readonly_cmds;
        self.auto_approve_normal_writes = policy.auto_approve_normal_writes;
        let read_only = policy.read_only;
        self.workspace_policies
            .insert(workspace_id.to_string(), policy);
        for bm in &mut self.recent_workspaces {
            if bm.workspace_id == workspace_id {
                bm.read_only = read_only;
            }
        }
    }

    pub fn record_workspace(&mut self, bookmark: WorkspaceBookmark) {
        self.recent_workspaces
            .retain(|b| b.workspace_id != bookmark.workspace_id && b.path != bookmark.path);
        self.recent_workspaces.insert(0, bookmark);
        self.recent_workspaces.truncate(5);
    }
}

#[cfg(test)]
mod v24_model_tests {
    use super::*;

    #[test]
    fn v24_onboarding_updater_locale_fields_preserve_legacy_defaults() {
        let legacy: AppConfig = serde_json::from_str(r#"{"port":3927}"#).unwrap();
        assert_eq!(legacy.onboarding_profile, None);
        assert_eq!(legacy.update_policy, UpdatePolicy::Notify);
        assert_eq!(legacy.ui_locale, "zh-CN");

        assert_eq!(
            normalize_onboarding_profile(" QUOTA "),
            Some("quota".to_string())
        );
        assert_eq!(
            normalize_onboarding_profile("bridge"),
            Some("bridge".to_string())
        );
        assert_eq!(
            normalize_onboarding_profile("Full"),
            Some("full".to_string())
        );
        assert_eq!(normalize_onboarding_profile("invalid"), None);

        assert_eq!(normalize_ui_locale("en"), "en");
        assert_eq!(normalize_ui_locale("en-US"), "en");
        assert_eq!(normalize_ui_locale("zh-CN"), "zh-CN");
        assert_eq!(normalize_ui_locale("fr"), "zh-CN");
        assert_eq!(legacy.cloudflare_protocol, None);
    }

    #[test]
    fn cloudflare_protocol_defaults_and_normalizes_safely() {
        assert_eq!(normalize_cloudflare_protocol(None), "auto");
        assert_eq!(normalize_cloudflare_protocol(Some("")), "auto");
        assert_eq!(normalize_cloudflare_protocol(Some("auto")), "auto");
        assert_eq!(normalize_cloudflare_protocol(Some("http2")), "http2");
        assert_eq!(normalize_cloudflare_protocol(Some(" HTTP2 ")), "http2");
        assert_eq!(normalize_cloudflare_protocol(Some("quic")), "auto");
        assert_eq!(normalize_cloudflare_protocol(Some("h3;rm -rf")), "auto");

        let cfg: AppConfig =
            serde_json::from_str(r#"{"port":3927,"cloudflare_protocol":"http2"}"#).unwrap();
        assert_eq!(cfg.cloudflare_protocol.as_deref(), Some("http2"));
    }
}
