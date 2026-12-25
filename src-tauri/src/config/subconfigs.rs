//! 专项子域配置 DTO：外观、监控、网页额度（WebQuota）与可信环境（EnvShield）。

use super::persist::sanitize_bg_rev;
use serde::{Deserialize, Serialize};

pub(super) fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowsBackdrop {
    #[default]
    Acrylic,
    Blur,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CurrencyCode {
    #[default]
    CNY,
    USD,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UsagePeriodKey {
    #[default]
    Today,
    Week,
    Last7d,
    Month,
    Last30d,
    All,
}

impl UsagePeriodKey {
    pub const ALL_KEYS: [UsagePeriodKey; 6] = [
        UsagePeriodKey::Today,
        UsagePeriodKey::Week,
        UsagePeriodKey::Last7d,
        UsagePeriodKey::Month,
        UsagePeriodKey::Last30d,
        UsagePeriodKey::All,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Week => "week",
            Self::Last7d => "last7d",
            Self::Month => "month",
            Self::Last30d => "last30d",
            Self::All => "all",
        }
    }
}

fn default_theme_preset() -> String {
    "obsidian-prism".to_string()
}

fn default_glass_opacity() -> u8 {
    95
}

fn default_glass_blur() -> u8 {
    18
}

fn default_ui_zoom() -> u16 {
    100
}

fn default_background_opacity() -> u8 {
    28
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    #[serde(default = "default_theme_preset")]
    pub theme_preset: String,
    #[serde(default = "default_glass_opacity")]
    pub glass_opacity: u8,
    #[serde(default = "default_glass_blur")]
    pub glass_blur: u8,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: u16,
    #[serde(default)]
    pub windows_backdrop: WindowsBackdrop,
    #[serde(default)]
    pub accent_color: Option<String>,
    #[serde(default)]
    pub background_image_rev: Option<String>,
    #[serde(default, rename = "background_image", skip_serializing)]
    pub legacy_background_image: Option<String>,
    #[serde(default = "default_background_opacity")]
    pub background_opacity: u8,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_preset: default_theme_preset(),
            glass_opacity: default_glass_opacity(),
            glass_blur: default_glass_blur(),
            ui_zoom: default_ui_zoom(),
            windows_backdrop: WindowsBackdrop::Acrylic,
            accent_color: None,
            background_image_rev: None,
            legacy_background_image: None,
            background_opacity: default_background_opacity(),
        }
    }
}

fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AppearancePatch {
    pub theme_preset: Option<String>,
    pub glass_opacity: Option<u8>,
    pub glass_blur: Option<u8>,
    pub ui_zoom: Option<u16>,
    pub windows_backdrop: Option<WindowsBackdrop>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    pub accent_color: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    pub background_image_rev: Option<Option<String>>,
    pub background_opacity: Option<u8>,
}

pub fn base_theme_for_preset(preset: &str) -> &'static str {
    match preset.trim().to_ascii_lowercase().as_str() {
        "daylight-crystal" => "light",
        "smoked-glass" => "dark",
        _ => "obsidian",
    }
}

impl AppearanceConfig {
    pub fn apply_patch(&mut self, patch: AppearancePatch) {
        if let Some(preset) = patch.theme_preset {
            let trimmed = preset.trim();
            if !trimmed.is_empty() {
                self.theme_preset = trimmed.to_string();
            }
        }
        if let Some(op) = patch.glass_opacity {
            self.glass_opacity = op.min(100);
        }
        if let Some(blur) = patch.glass_blur {
            self.glass_blur = blur.min(64);
        }
        if let Some(zoom) = patch.ui_zoom {
            self.ui_zoom = zoom.clamp(75, 150);
        }
        if let Some(backdrop) = patch.windows_backdrop {
            self.windows_backdrop = backdrop;
        }
        if let Some(accent_opt) = patch.accent_color {
            self.accent_color = accent_opt
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(rev_opt) = patch.background_image_rev {
            self.background_image_rev = rev_opt.and_then(|s| sanitize_bg_rev(&s));
        }
        if let Some(bg_op) = patch.background_opacity {
            self.background_opacity = bg_op.min(100);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeModulePref {
    pub id: String,
    pub visible: bool,
}

pub fn default_home_modules() -> Vec<HomeModulePref> {
    vec![
        HomeModulePref { id: "overview".into(), visible: true },
        HomeModulePref { id: "limits".into(), visible: true },
        HomeModulePref { id: "clients".into(), visible: true },
        HomeModulePref { id: "heatmap".into(), visible: true },
        HomeModulePref { id: "sessions".into(), visible: true },
    ]
}

fn default_refresh_interval_sec() -> u32 {
    300
}

fn default_relay_price_percent() -> u32 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorConfig {
    #[serde(default)]
    pub currency: CurrencyCode,
    #[serde(default)]
    pub default_period: UsagePeriodKey,
    #[serde(default = "default_refresh_interval_sec")]
    pub refresh_interval_sec: u32,
    #[serde(default)]
    pub enabled_clients: Vec<String>,
    #[serde(default)]
    pub enabled_limit_providers: Vec<String>,
    #[serde(default = "default_home_modules")]
    pub home_modules: Vec<HomeModulePref>,
    #[serde(default = "default_relay_price_percent")]
    pub relay_price_percent: u32,
    #[serde(default = "default_true")]
    pub allow_third_party_cred_scan: bool,
    #[serde(default)]
    pub cred_scan_default_migrated: bool,
    #[serde(default)]
    pub fast_scan_recent_only: bool,
    #[serde(default)]
    pub muted_limit_providers: Vec<String>,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            currency: CurrencyCode::CNY,
            default_period: UsagePeriodKey::Today,
            refresh_interval_sec: default_refresh_interval_sec(),
            enabled_clients: Vec::new(),
            enabled_limit_providers: Vec::new(),
            home_modules: default_home_modules(),
            relay_price_percent: default_relay_price_percent(),
            allow_third_party_cred_scan: true,
            cred_scan_default_migrated: true,
            fast_scan_recent_only: false,
            muted_limit_providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MonitorConfigPatch {
    pub currency: Option<CurrencyCode>,
    pub default_period: Option<UsagePeriodKey>,
    pub refresh_interval_sec: Option<u32>,
    pub enabled_clients: Option<Vec<String>>,
    pub enabled_limit_providers: Option<Vec<String>>,
    pub home_modules: Option<Vec<HomeModulePref>>,
    pub relay_price_percent: Option<u32>,
    pub allow_third_party_cred_scan: Option<bool>,
    pub fast_scan_recent_only: Option<bool>,
    pub muted_limit_providers: Option<Vec<String>>,
}

impl MonitorConfig {
    pub fn apply_patch(&mut self, patch: MonitorConfigPatch) {
        if let Some(c) = patch.currency {
            self.currency = c;
        }
        if let Some(p) = patch.default_period {
            self.default_period = p;
        }
        if let Some(sec) = patch.refresh_interval_sec {
            self.refresh_interval_sec = sec.clamp(15, 3600);
        }
        if let Some(clients) = patch.enabled_clients {
            self.enabled_clients = clients;
        }
        if let Some(providers) = patch.enabled_limit_providers {
            self.enabled_limit_providers = providers;
        }
        if let Some(pct) = patch.relay_price_percent {
            self.relay_price_percent = pct.clamp(5, 500);
        }
        if let Some(allow) = patch.allow_third_party_cred_scan {
            self.allow_third_party_cred_scan = allow;
        }
        if let Some(fast_scan) = patch.fast_scan_recent_only {
            self.fast_scan_recent_only = fast_scan;
        }
        if let Some(muted) = patch.muted_limit_providers {
            let mut deduped = Vec::new();
            for item in muted {
                let norm = item.trim().to_ascii_lowercase();
                if !norm.is_empty() && !deduped.contains(&norm) {
                    deduped.push(norm);
                }
            }
            self.muted_limit_providers = deduped;
        }
        if let Some(modules) = patch.home_modules {
            let valid: Vec<HomeModulePref> = modules
                .into_iter()
                .filter(|m| {
                    matches!(
                        m.id.as_str(),
                        "overview" | "limits" | "clients" | "heatmap" | "sessions"
                    )
                })
                .collect();
            if !valid.is_empty() {
                self.home_modules = valid;
            }
        }
    }
}

fn default_webquota_gateway_port() -> u16 {
    18083
}

fn default_webquota_relay_port() -> u16 {
    18084
}

fn default_webquota_proxy_url() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BudgetMode {
    Off,
    #[default]
    Apply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverflowMode {
    #[default]
    Window,
    Strict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GuardMode {
    Off,
    #[default]
    Observe,
    CorrectOnce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QuotaSourceMode {
    Local,
    #[default]
    WebReal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EnvProxyMode {
    #[default]
    WorkspacePorts,
    EnhancedTun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvShieldConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub mode: EnvProxyMode,
    #[serde(default)]
    pub preferred_physical_iface: Option<String>,
    #[serde(default = "default_true")]
    pub strict_media_scrub: bool,
}

impl Default for EnvShieldConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: EnvProxyMode::WorkspacePorts,
            preferred_physical_iface: None,
            strict_media_scrub: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebQuotaConfig {
    pub enabled: bool,
    pub remote_enabled: bool,
    #[serde(default = "default_webquota_gateway_port")]
    pub gateway_port: u16,
    #[serde(default = "default_webquota_relay_port")]
    pub relay_port: u16,
    #[serde(default = "default_webquota_proxy_url")]
    pub proxy_url: String,
    pub disabled_accounts: Vec<String>,
    #[serde(default = "default_true")]
    pub reuse_existing: bool,
    #[serde(default)]
    pub budget_mode: BudgetMode,
    #[serde(default)]
    pub overflow_mode: OverflowMode,
    #[serde(default)]
    pub guard_mode: GuardMode,
    #[serde(default)]
    pub quota_source: QuotaSourceMode,
    #[serde(default = "default_true")]
    pub scrub_upload_metadata: bool,
}

impl Default for WebQuotaConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            remote_enabled: false,
            gateway_port: default_webquota_gateway_port(),
            relay_port: default_webquota_relay_port(),
            proxy_url: default_webquota_proxy_url(),
            disabled_accounts: Vec::new(),
            reuse_existing: true,
            budget_mode: BudgetMode::Apply,
            overflow_mode: OverflowMode::Window,
            guard_mode: GuardMode::Observe,
            quota_source: QuotaSourceMode::WebReal,
            scrub_upload_metadata: true,
        }
    }
}
