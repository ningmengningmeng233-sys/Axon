//! 专项子域配置 DTO：外观、监控、网页额度（WebQuota）与可信环境（EnvShield）。

use super::persist::sanitize_bg_rev;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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

pub const MAX_CUSTOM_API_PLANS: usize = 24;
pub const MAX_CUSTOM_PLAN_ID_LEN: usize = 48;
pub const MAX_CUSTOM_PLAN_EXTRA_HEADERS: usize = 8;
pub const MAX_CUSTOM_PLAN_BODY_BYTES: usize = 4096;

fn default_plan_mode() -> String {
    "auto".to_string()
}

fn default_plan_http_method() -> String {
    "GET".to_string()
}

fn default_plan_auth_kind() -> String {
    "bearer".to_string()
}

fn default_plan_unit() -> String {
    "auto".to_string()
}

fn opt_f64_total_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x == 0.0 && y == 0.0) || x.total_cmp(&y).is_eq(),
        (None, None) => true,
        _ => false,
    }
}

fn truncate_utf8_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Returns true iff `id` is a valid custom or browser-pushed plan provider ID:
/// starts with `plan-` or `webplan-`, has a non-empty suffix, length <= 48,
/// and contains only ASCII lowercase letters, digits, `-`, or `_`.
pub fn is_valid_plan_provider_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_CUSTOM_PLAN_ID_LEN {
        return false;
    }
    let Some(suffix) = id.strip_prefix("plan-").or_else(|| id.strip_prefix("webplan-")) else {
        return false;
    };
    if suffix.is_empty() {
        return false;
    }
    id.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn sanitize_custom_plan_id(raw: &str) -> Option<String> {
    let norm = raw.trim().to_ascii_lowercase();
    if is_valid_plan_provider_id(&norm) {
        Some(norm)
    } else {
        None
    }
}

fn is_sensitive_header_name(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-token"
            | "token"
            | "x-session-token"
    )
}

fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_'))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomApiPlanConfig {
    pub id: String,
    pub label: String,
    #[serde(default = "default_plan_mode")]
    pub mode: String,
    pub endpoint_url: String,
    #[serde(default = "default_plan_http_method")]
    pub http_method: String,
    #[serde(default = "default_plan_auth_kind")]
    pub auth_kind: String,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    #[serde(default)]
    pub request_body: Option<String>,
    #[serde(default)]
    pub plan_name_path: Option<String>,
    #[serde(default)]
    pub used_path: Option<String>,
    #[serde(default)]
    pub remaining_path: Option<String>,
    #[serde(default)]
    pub total_path: Option<String>,
    #[serde(default)]
    pub used_percent_path: Option<String>,
    #[serde(default)]
    pub reset_at_path: Option<String>,
    #[serde(default)]
    pub window_label: Option<String>,
    #[serde(default = "default_plan_unit")]
    pub unit: String,
    #[serde(default)]
    pub scale_divisor: Option<f64>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for CustomApiPlanConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            mode: default_plan_mode(),
            endpoint_url: String::new(),
            http_method: default_plan_http_method(),
            auth_kind: default_plan_auth_kind(),
            auth_header: None,
            extra_headers: HashMap::new(),
            request_body: None,
            plan_name_path: None,
            used_path: None,
            remaining_path: None,
            total_path: None,
            used_percent_path: None,
            reset_at_path: None,
            window_label: None,
            unit: default_plan_unit(),
            scale_divisor: None,
            enabled: true,
        }
    }
}

impl PartialEq for CustomApiPlanConfig {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.label == other.label
            && self.mode == other.mode
            && self.endpoint_url == other.endpoint_url
            && self.http_method == other.http_method
            && self.auth_kind == other.auth_kind
            && self.auth_header == other.auth_header
            && self.extra_headers == other.extra_headers
            && self.request_body == other.request_body
            && self.plan_name_path == other.plan_name_path
            && self.used_path == other.used_path
            && self.remaining_path == other.remaining_path
            && self.total_path == other.total_path
            && self.used_percent_path == other.used_percent_path
            && self.reset_at_path == other.reset_at_path
            && self.window_label == other.window_label
            && self.unit == other.unit
            && opt_f64_total_eq(self.scale_divisor, other.scale_divisor)
            && self.enabled == other.enabled
    }
}

impl Eq for CustomApiPlanConfig {}

impl CustomApiPlanConfig {
    /// Validates and normalizes all fields, stripping sensitive/malformed headers
    /// and enforcing length/value bounds. Returns `None` if `id` is invalid.
    pub fn sanitized(self) -> Option<Self> {
        let id = sanitize_custom_plan_id(&self.id)?;
        let raw_label = self.label.trim();
        let label = if raw_label.is_empty() {
            id.strip_prefix("plan-")
                .or_else(|| id.strip_prefix("webplan-"))
                .unwrap_or(&id)
                .to_string()
        } else {
            truncate_utf8_chars(raw_label, 80)
        };
        let mode = match self.mode.trim().to_ascii_lowercase().as_str() {
            "json" => "json".to_string(),
            "browser_push" => "browser_push".to_string(),
            _ => "auto".to_string(),
        };
        let endpoint_raw = self.endpoint_url.trim();
        let endpoint_url = if endpoint_raw.is_empty() {
            String::new()
        } else {
            let trimmed = truncate_utf8_chars(endpoint_raw, 1024);
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("https://") || lower.starts_with("http://") {
                trimmed
            } else {
                String::new()
            }
        };
        let http_method = match self.http_method.trim().to_ascii_uppercase().as_str() {
            "POST" => "POST".to_string(),
            _ => "GET".to_string(),
        };
        let auth_kind = match self.auth_kind.trim().to_ascii_lowercase().as_str() {
            "header" => "header".to_string(),
            "cookie" => "cookie".to_string(),
            "none" => "none".to_string(),
            _ => "bearer".to_string(),
        };
        let auth_header = self
            .auth_header
            .map(|h| h.trim().to_string())
            .filter(|h| is_valid_http_header_name(h));

        let mut header_pairs: Vec<(String, String)> = self
            .extra_headers
            .into_iter()
            .filter_map(|(k, v)| {
                let name = k.trim().to_string();
                let lower = name.to_ascii_lowercase();
                if !is_valid_http_header_name(&name) || is_sensitive_header_name(&lower) {
                    return None;
                }
                let val = v.trim();
                if val.is_empty() || val.chars().any(|c| c == '\r' || c == '\n' || c.is_control()) {
                    return None;
                }
                Some((name, truncate_utf8_chars(val, 512)))
            })
            .collect();
        header_pairs.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
        let mut extra_headers = HashMap::new();
        for (k, v) in header_pairs {
            if extra_headers.len() >= MAX_CUSTOM_PLAN_EXTRA_HEADERS {
                break;
            }
            extra_headers.insert(k, v);
        }

        let request_body = self
            .request_body
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .map(|b| truncate_utf8_bytes(&b, MAX_CUSTOM_PLAN_BODY_BYTES));

        let clean_path = |opt: Option<String>| -> Option<String> {
            opt.map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(|s| truncate_utf8_chars(&s, 160))
        };
        let window_label = self
            .window_label
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_chars(&s, 48));
        let unit = match self.unit.trim().to_ascii_lowercase().as_str() {
            "percent" => "percent".to_string(),
            "usd" => "usd".to_string(),
            "cny" => "cny".to_string(),
            "credits" => "credits".to_string(),
            "times" => "times".to_string(),
            _ => "auto".to_string(),
        };
        let scale_divisor = self
            .scale_divisor
            .filter(|v| v.is_finite() && *v > 0.0);

        Some(Self {
            id,
            label,
            mode,
            endpoint_url,
            http_method,
            auth_kind,
            auth_header,
            extra_headers,
            request_body,
            plan_name_path: clean_path(self.plan_name_path),
            used_path: clean_path(self.used_path),
            remaining_path: clean_path(self.remaining_path),
            total_path: clean_path(self.total_path),
            used_percent_path: clean_path(self.used_percent_path),
            reset_at_path: clean_path(self.reset_at_path),
            window_label,
            unit,
            scale_divisor,
            enabled: self.enabled,
        })
    }
}

pub fn sanitize_custom_api_plans(plans: Vec<CustomApiPlanConfig>) -> Vec<CustomApiPlanConfig> {
    let mut out = Vec::new();
    for item in plans {
        if out.len() >= MAX_CUSTOM_API_PLANS {
            break;
        }
        let Some(clean) = item.sanitized() else {
            continue;
        };
        if out.iter().any(|existing: &CustomApiPlanConfig| existing.id == clean.id) {
            continue;
        }
        out.push(clean);
    }
    out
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
    #[serde(default)]
    pub custom_api_plans: Vec<CustomApiPlanConfig>,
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
            custom_api_plans: Vec::new(),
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
    pub custom_api_plans: Option<Vec<CustomApiPlanConfig>>,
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
        if let Some(plans) = patch.custom_api_plans {
            self.custom_api_plans = sanitize_custom_api_plans(plans);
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

#[cfg(test)]
mod custom_plan_config_tests {
    use super::*;

    #[test]
    fn custom_api_plan_sanitizes_ids_headers_bounds_and_deduplicates() {
        assert!(is_valid_plan_provider_id("plan-opendesign_1"));
        assert!(is_valid_plan_provider_id("webplan-ark"));
        assert!(!is_valid_plan_provider_id("claude"));
        assert!(!is_valid_plan_provider_id("plan-"));
        assert!(!is_valid_plan_provider_id("plan-bad/path"));
        assert!(!is_valid_plan_provider_id(&format!("plan-{}", "a".repeat(50))));

        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer secret".into());
        headers.insert("Cookie".into(), "sid=abc".into());
        headers.insert("X-API-Key".into(), "sk-leak".into());
        headers.insert("X-Token".into(), "tok-leak-1".into());
        headers.insert("Token".into(), "tok-leak-2".into());
        headers.insert("X-Workspace-Id".into(), "ws_001".into());
        headers.insert("Bad\r\nHeader".into(), "val".into());
        headers.insert("X-Injected".into(), "ok\r\nevil".into());

        let dirty = CustomApiPlanConfig {
            id: " Plan-Demo_1 ".into(),
            label: "  Demo Plan  ".into(),
            mode: "JSON".into(),
            endpoint_url: "https://api.example.com/quota".into(),
            http_method: "post".into(),
            auth_kind: "HEADER".into(),
            auth_header: Some(" X-Custom-Auth ".into()),
            extra_headers: headers,
            request_body: Some("{\"a\":1}".into()),
            unit: "USD".into(),
            scale_divisor: Some(f64::NAN),
            enabled: true,
            ..Default::default()
        };
        let clean = dirty.sanitized().expect("valid plan");
        assert_eq!(clean.id, "plan-demo_1");
        assert_eq!(clean.label, "Demo Plan");
        assert_eq!(clean.mode, "json");
        assert_eq!(clean.http_method, "POST");
        assert_eq!(clean.auth_kind, "header");
        assert_eq!(clean.auth_header.as_deref(), Some("X-Custom-Auth"));
        assert_eq!(clean.unit, "usd");
        assert_eq!(clean.scale_divisor, None);
        assert_eq!(clean.extra_headers.len(), 1);
        assert_eq!(
            clean.extra_headers.get("X-Workspace-Id").map(String::as_str),
            Some("ws_001")
        );

        // MonitorConfigPatch enforces dedup and 24-item cap
        let mut many = Vec::new();
        many.push(CustomApiPlanConfig {
            id: "claude".into(), // rejected
            ..Default::default()
        });
        for i in 0..30 {
            many.push(CustomApiPlanConfig {
                id: format!("plan-site-{}", i),
                label: format!("Site {}", i),
                ..Default::default()
            });
            // Duplicate
            many.push(CustomApiPlanConfig {
                id: format!("plan-site-{}", i),
                label: format!("Dup {}", i),
                ..Default::default()
            });
        }
        let mut mon = MonitorConfig::default();
        mon.apply_patch(MonitorConfigPatch {
            custom_api_plans: Some(many),
            ..Default::default()
        });
        assert_eq!(mon.custom_api_plans.len(), MAX_CUSTOM_API_PLANS);
        assert_eq!(mon.custom_api_plans[0].id, "plan-site-0");
        assert_eq!(mon.custom_api_plans[0].label, "Site 0");
    }
}
