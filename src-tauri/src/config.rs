use crate::crypto_util::{random_bytes, sha256_bytes};
use crate::AppError;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDataPaths {
    pub is_portable: bool,
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub token_stats_file: PathBuf,
    pub secrets_file: PathBuf,
    pub logs_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub checkpoints_dir: PathBuf,
    pub webview_dir: PathBuf,
}

pub(crate) fn resolve_non_portable_data_root(local_base: &Path) -> PathBuf {
    let legacy_root = local_base.join("LingoBall-v2");
    let new_root = local_base.join("LingoHub");
    let new_has_real_data =
        new_root.join("config.json").is_file() || new_root.join("secrets.enc").is_file();
    if !new_has_real_data && legacy_root.is_dir() {
        legacy_root
    } else {
        new_root
    }
}

impl AppDataPaths {
    pub fn resolve_from_exe_dir(exe_dir: &Path) -> Result<Self, AppError> {
        let is_portable = exe_dir.join("portable.flag").exists() || exe_dir.join("data").is_dir();
        let root = if is_portable {
            exe_dir.join("data")
        } else {
            let local_base = dirs::data_local_dir()
                .ok_or_else(|| AppError::Config("cannot resolve local app data directory".into()))?;
            resolve_non_portable_data_root(&local_base)
        };

        Ok(Self {
            is_portable,
            config_file: root.join("config.json"),
            token_stats_file: root.join("token_stats.json"),
            secrets_file: root.join("secrets.enc"),
            logs_dir: root.join("logs"),
            bin_dir: root.join("bin"),
            checkpoints_dir: root.join("checkpoints"),
            webview_dir: root.join("webview2"),
            root,
        })
    }

    pub fn resolve_current() -> Result<Self, AppError> {
        let exe = std::env::current_exe().map_err(|e| AppError::Config(e.to_string()))?;
        let exe_dir = exe
            .parent()
            .ok_or_else(|| AppError::Config("executable has no parent directory".into()))?;
        Self::resolve_from_exe_dir(exe_dir)
    }

    pub fn apply_webview2_env(&self) {
        if self.is_portable {
            let _ = fs::create_dir_all(&self.webview_dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &self.webview_dir);
        }
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        let mut args: Vec<String> = existing
            .split_whitespace()
            .map(ToString::to_string)
            .collect();
        let defaults = [
            "--disk-cache-size=16777216",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--disable-default-apps",
            "--disable-component-update",
            "--disable-features=msEdgeAccountConsistency,msEdgeSmartScreen,Translate,OptimizationHints",
        ];
        for flag in defaults {
            let key = flag.split('=').next().unwrap_or(flag);
            if !args.iter().any(|a| a == key || a.starts_with(&format!("{}=", key))) {
                args.push(flag.to_string());
            }
        }
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", args.join(" "));
    }

    pub fn ensure_dirs(&self) -> Result<(), AppError> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.logs_dir)?;
        fs::create_dir_all(&self.bin_dir)?;
        fs::create_dir_all(&self.checkpoints_dir)?;
        fs::create_dir_all(&self.webview_dir)?;
        Ok(())
    }

    pub fn monitor_cache_file(&self) -> PathBuf {
        self.root.join("monitor_cache.json")
    }

    pub fn remote_config_file(&self) -> PathBuf {
        self.root.join("remote_config.json")
    }

    pub fn background_image_file(&self) -> PathBuf {
        self.root.join("bg.webp")
    }

    pub fn daily_spend_file(&self) -> PathBuf {
        self.root.join("daily_spend.json")
    }

    pub fn webquota_dir(&self) -> PathBuf {
        self.root.join("webquota")
    }

    pub fn webquota_usage_file(&self) -> PathBuf {
        self.root.join("webquota_usage.json")
    }

    pub fn env_shield_dir(&self) -> PathBuf {
        self.root.join("env_shield")
    }

    pub fn fusion_dir(&self) -> PathBuf {
        self.root.join("fusion").join("v1")
    }

    pub fn fusion_instances_dir(&self) -> PathBuf {
        self.fusion_dir().join("instances")
    }

    pub fn fusion_instance_dir(&self, instance_id: &str) -> PathBuf {
        let clean: String = instance_id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(64)
            .collect();
        let safe = if clean.is_empty() {
            "default".to_string()
        } else {
            clean
        };
        self.fusion_instances_dir().join(safe)
    }
}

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

pub const MAX_BG_IMAGE_BYTES: usize = 750_000;
pub const MAX_BG_DATA_URL_LEN: usize = 1_050_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundImagePayload {
    pub rev: String,
    pub data_url: String,
}

pub fn sanitize_bg_rev(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some(t.to_string())
    } else {
        None
    }
}

pub fn sniff_bg_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        Some("image/jpeg")
    } else if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

pub fn make_bg_rev(bytes: &[u8]) -> String {
    let digest = sha256_bytes(bytes);
    format!("bg_{}", crate::crypto_util::hex_encode(&digest[..8]))
}

pub fn decode_and_validate_bg_data_url(raw: &str) -> Result<(Vec<u8>, &'static str), AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_BG_DATA_URL_LEN {
        return Err(AppError::Config(
            "背景图体积超出限制（请压缩至 750KB 以内）".into(),
        ));
    }
    let Some(comma_idx) = trimmed.find(',') else {
        return Err(AppError::Config("背景图数据格式无效".into()));
    };
    let header = trimmed[..=comma_idx].to_ascii_lowercase();
    let expected_mime = match header.as_str() {
        "data:image/webp;base64," => "image/webp",
        "data:image/png;base64," => "image/png",
        "data:image/jpeg;base64," | "data:image/jpg;base64," => "image/jpeg",
        "data:image/gif;base64," => "image/gif",
        _ => {
            return Err(AppError::Config(
                "仅支持 WebP / PNG / JPG / GIF 格式图片".into(),
            ));
        }
    };
    let b64_part = trimmed[comma_idx + 1..].trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_part)
        .map_err(|_| AppError::Config("背景图 Base64 数据损坏".into()))?;
    if bytes.is_empty() || bytes.len() > MAX_BG_IMAGE_BYTES {
        return Err(AppError::Config(
            "背景图体积超出 750KB 上限，请换一张小一点的图片".into(),
        ));
    }
    let Some(actual_mime) = sniff_bg_image_mime(&bytes) else {
        return Err(AppError::Config(
            "文件内容不是有效的 WebP / PNG / JPG / GIF 图片".into(),
        ));
    };
    if actual_mime != expected_mime {
        return Err(AppError::Config(
            "图片扩展名与实际文件头不一致，已拒绝保存".into(),
        ));
    }
    Ok((bytes, actual_mime))
}

pub fn read_background_image_payload(
    paths: &AppDataPaths,
    expected_rev: Option<&str>,
) -> Result<Option<BackgroundImagePayload>, AppError> {
    let bg_path = paths.background_image_file();
    if !bg_path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(&bg_path)?;
    if bytes.is_empty() || bytes.len() > MAX_BG_IMAGE_BYTES {
        return Ok(None);
    }
    let Some(mime) = sniff_bg_image_mime(&bytes) else {
        return Ok(None);
    };
    let rev = expected_rev
        .and_then(sanitize_bg_rev)
        .unwrap_or_else(|| make_bg_rev(&bytes));
    let data_url = format!(
        "data:{};base64,{}",
        mime,
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    Ok(Some(BackgroundImagePayload { rev, data_url }))
}

pub fn migrate_legacy_background_image(cfg: &mut AppConfig, paths: &AppDataPaths) -> bool {
    let mut dirty = false;
    if let Some(raw_legacy) = cfg.appearance.legacy_background_image.take() {
        dirty = true;
        if let Ok((bytes, _mime)) = decode_and_validate_bg_data_url(&raw_legacy) {
            let bg_path = paths.background_image_file();
            if atomic_write_bytes(&bg_path, &bytes).is_ok() {
                cfg.appearance.background_image_rev = Some(make_bg_rev(&bytes));
            }
        }
    }
    if cfg.appearance.background_image_rev.is_some() && !paths.background_image_file().is_file() {
        cfg.appearance.background_image_rev = None;
        dirty = true;
    }
    dirty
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    Auto,
    Direct,
    System,
    Custom(String),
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

fn default_toggle_panel_shortcut() -> String {
    "Ctrl+Shift+Space".to_string()
}

fn default_edge_dock_side() -> String {
    "right".to_string()
}

fn default_true() -> bool {
    true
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

pub fn default_hub_services() -> Vec<HubServiceProfile> {
    vec![
        HubServiceProfile {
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
        },
        HubServiceProfile {
            id: "cmdc-pak".to_string(),
            name: "pak 工具网关".to_string(),
            kind: "local_http".to_string(),
            port: 8787,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 8443,
            description: "本地常用 AI 辅助面板与工具网关（默认端口 8787）".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
        HubServiceProfile {
            id: "hark-gateway".to_string(),
            name: "hark 账号网关".to_string(),
            kind: "local_http".to_string(),
            port: 8791,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 10000,
            description: "hark 多账号额度面板与调度网关（默认端口 8791），支持一键启停与远程访问".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
        HubServiceProfile {
            id: "cmdc-pool".to_string(),
            name: "cmdc 命令行工具".to_string(),
            kind: "cli_tool".to_string(),
            port: 0,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "none".to_string(),
            tailscale_port: 0,
            description: "Command Code 多账号轮换命令行工具，可一键查剩余号池与重置".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
    ]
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

/// Migrate deprecated shortcut targets (e.g. `capture_screenshot` -> `toggle_tunnel`) cleanly without duplicates.
pub fn migrate_ball_menu_shortcuts(items: &mut Vec<BallMenuShortcut>) -> bool {
    let mut changed = false;
    let has_bridge = items
        .iter()
        .any(|it| it.kind == "builtin" && it.target == "toggle_tunnel");
    let mut replaced_bridge = has_bridge;
    let mut out = Vec::with_capacity(items.len());
    for mut it in items.drain(..) {
        if it.kind == "builtin" && it.target == "capture_screenshot" {
            changed = true;
            if !replaced_bridge {
                it.id = "bridge".to_string();
                it.label = "开始/停止连接".to_string();
                it.target = "toggle_tunnel".to_string();
                replaced_bridge = true;
                out.push(it);
            }
            continue;
        }
        out.push(it);
    }
    if out.is_empty() {
        out = default_ball_menu_shortcuts();
        changed = true;
    }
    *items = out;
    changed
}

fn default_budget_currency() -> String {
    "CNY".to_string()
}

fn default_ball_opacity() -> u8 {
    100
}

pub fn normalize_ball_size(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "sm" | "small" => "sm".to_string(),
        "lg" | "large" => "lg".to_string(),
        _ => "md".to_string(),
    }
}

fn default_ball_size() -> String {
    "md".to_string()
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
            keep_awake_on_tunnel: true,
            lan_gate_pin: None,
            remote_config_url: None,
            remote_config_fallback_url: None,
            pinky_bridge_enabled: false,
            webquota: WebQuotaConfig::default(),
            env_shield: EnvShieldConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Result<Self, AppError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        match serde_json::from_slice::<Self>(raw.as_bytes()) {
            Ok(mut cfg) => {
                let mut migrated = migrate_ball_menu_shortcuts(&mut cfg.ball_menu_shortcuts);
                if cfg.toggle_panel_shortcut.eq_ignore_ascii_case("Alt+Space") {
                    cfg.toggle_panel_shortcut = default_toggle_panel_shortcut();
                    migrated = true;
                }
                if !cfg.monitor.cred_scan_default_migrated {
                    cfg.monitor.cred_scan_default_migrated = true;
                    migrated = true;
                }
                if migrated {
                    let _ = cfg.save(path);
                }
                Ok(cfg)
            }
            Err(err) => {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let backup = path.with_extension(format!("json.corrupt.{}.bak", ts));
                let _ = fs::rename(path, &backup);
                eprintln!(
                    "LingoHub config.json corrupt ({}); backed up to {} and recovered defaults",
                    err,
                    backup.display()
                );
                Ok(Self::default())
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        let json = serde_json::to_vec(self)?;
        atomic_write_bytes(path, &json)
    }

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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthClientRecord {
    pub client_id: String,
    pub name: String,
    pub token_hash: String,
    pub read_only: bool,
    pub expires_at_unix: u64,
}

impl fmt::Debug for OAuthClientRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthClientRecord")
            .field("client_id", &self.client_id)
            .field("name", &self.name)
            .field("token_hash", &"[REDACTED]")
            .field("read_only", &self.read_only)
            .field("expires_at_unix", &self.expires_at_unix)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SecretsBundle {
    pub mcp_token: String,
    pub ngrok_authtoken: Option<String>,
    pub cloudflare_token: Option<String>,
    pub custom_token: Option<String>,
    pub oauth_clients: Vec<OAuthClientRecord>,
    #[serde(default)]
    pub gemini_token_hash: Option<String>,
    #[serde(default)]
    pub pinky_agent_token: Option<String>,
    #[serde(default)]
    pub webquota_local_key: Option<String>,
    #[serde(default)]
    pub webquota_remote_key: Option<String>,
    #[serde(default)]
    pub webquota_gateway_api_key: Option<String>,
    #[serde(default)]
    pub webquota_admin_token: Option<String>,
}

impl fmt::Debug for SecretsBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn redact_opt(v: &Option<String>) -> Option<&'static str> {
            v.as_ref().map(|_| "[REDACTED]")
        }
        f.debug_struct("SecretsBundle")
            .field("mcp_token", &"[REDACTED]")
            .field("ngrok_authtoken", &redact_opt(&self.ngrok_authtoken))
            .field("cloudflare_token", &redact_opt(&self.cloudflare_token))
            .field("custom_token", &redact_opt(&self.custom_token))
            .field("oauth_clients", &self.oauth_clients)
            .field("gemini_token_hash", &redact_opt(&self.gemini_token_hash))
            .field("pinky_agent_token", &redact_opt(&self.pinky_agent_token))
            .field("webquota_local_key", &redact_opt(&self.webquota_local_key))
            .field("webquota_remote_key", &redact_opt(&self.webquota_remote_key))
            .field(
                "webquota_gateway_api_key",
                &redact_opt(&self.webquota_gateway_api_key),
            )
            .field(
                "webquota_admin_token",
                &redact_opt(&self.webquota_admin_token),
            )
            .finish()
    }
}

pub fn ensure_webquota_secrets(bundle: &mut SecretsBundle) -> bool {
    fn gen_hex_256bit() -> String {
        let mut bytes = [0u8; 32];
        random_bytes(&mut bytes);
        crate::crypto_util::hex_encode(&bytes)
    }

    let mut changed = false;
    for slot in [
        &mut bundle.webquota_local_key,
        &mut bundle.webquota_remote_key,
        &mut bundle.webquota_gateway_api_key,
        &mut bundle.webquota_admin_token,
    ] {
        let missing = slot
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if missing {
            *slot = Some(gen_hex_256bit());
            changed = true;
        }
    }
    changed
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLimitCredential {
    pub secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default = "default_cred_source")]
    pub source: String,
}

fn default_cred_source() -> String {
    "manual".to_string()
}

impl fmt::Debug for StoredLimitCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredLimitCredential")
            .field("secret", &"[REDACTED]")
            .field("base_url", &self.base_url)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRelayRecord {
    pub id: String,
    pub name: String,
    #[serde(default = "default_relay_protocol")]
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    #[serde(default)]
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_score: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_ms: Option<u64>,
}

fn default_relay_protocol() -> String {
    "auto".to_string()
}

impl fmt::Debug for SavedRelayRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedRelayRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("api_key", &"[REDACTED]")
            .field("default_model", &self.default_model)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRelayInfo {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub key_masked: String,
    pub default_model: String,
    pub last_verdict: Option<String>,
    pub last_score: Option<u32>,
    pub last_model: Option<String>,
    pub last_checked_ms: Option<u64>,
}

pub fn mask_relay_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}••••{}", head, tail)
}

impl SavedRelayRecord {
    pub fn to_info(&self) -> SavedRelayInfo {
        SavedRelayInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            protocol: self.protocol.clone(),
            base_url: self.base_url.clone(),
            key_masked: mask_relay_key(&self.api_key),
            default_model: self.default_model.clone(),
            last_verdict: self.last_verdict.clone(),
            last_score: self.last_score,
            last_model: self.last_model.clone(),
            last_checked_ms: self.last_checked_ms,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct SecretsEnvelope {
    #[serde(flatten)]
    bundle: SecretsBundle,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    limit_credentials: HashMap<String, StoredLimitCredential>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_relays: Vec<SavedRelayRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretsLoadError {
    #[error("secrets store not found")]
    NotFound,
    #[error("secrets decryption failed; re-authentication required: {0}")]
    DecryptFailedReauthRequired(String),
    #[error("secrets io error: {0}")]
    Io(String),
}

pub trait SecretsStore: Send + Sync {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError>;
    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError>;

    fn backup_unreadable(&self) {}

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        Ok(HashMap::new())
    }

    fn save_limit_credentials(
        &self,
        _creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        Ok(Vec::new())
    }

    fn save_saved_relays(&self, _relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        Ok(())
    }
}

pub fn default_secrets_store(paths: &AppDataPaths) -> Arc<dyn SecretsStore> {
    #[cfg(windows)]
    {
        Arc::new(WindowsDpapiSecretsStore {
            secrets_file: paths.secrets_file.clone(),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
        Arc::new(KeyringSecretsStore::new(
            "com.lingobridge.lingoball.v2",
            "secrets_bundle",
        ))
    }
}

pub fn load_or_rotate_secrets(store: &dyn SecretsStore) -> Result<(SecretsBundle, bool), AppError> {
    match store.load() {
        Ok(bundle) => Ok((bundle, false)),
        Err(SecretsLoadError::NotFound) => {
            let bundle = SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            };
            store.save(&bundle)?;
            Ok((bundle, false))
        }
        Err(SecretsLoadError::DecryptFailedReauthRequired(_)) => {
            store.backup_unreadable();
            let bundle = SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            };
            store.save(&bundle)?;
            Ok((bundle, true))
        }
        Err(SecretsLoadError::Io(msg)) => Err(AppError::Io(msg)),
    }
}

#[cfg(windows)]
struct WindowsDpapiSecretsStore {
    secrets_file: PathBuf,
}

#[cfg(windows)]
impl WindowsDpapiSecretsStore {
    fn load_envelope(&self) -> Result<SecretsEnvelope, SecretsLoadError> {
        if !self.secrets_file.exists() {
            return Err(SecretsLoadError::NotFound);
        }
        let ciphertext =
            fs::read(&self.secrets_file).map_err(|e| SecretsLoadError::Io(e.to_string()))?;
        if ciphertext.is_empty() {
            return Err(SecretsLoadError::DecryptFailedReauthRequired(
                "empty secrets blob".into(),
            ));
        }

        let plaintext = crate::crypto_util::dpapi_unprotect(&ciphertext).map_err(|err| {
            SecretsLoadError::DecryptFailedReauthRequired(format!("DPAPI unprotect failed: {}", err))
        })?;

        serde_json::from_slice::<SecretsEnvelope>(&plaintext).map_err(|_| {
            SecretsLoadError::DecryptFailedReauthRequired("invalid decrypted secrets payload".into())
        })
    }

    fn save_envelope(&self, env: &SecretsEnvelope) -> Result<(), AppError> {
        let plaintext = serde_json::to_vec(env)?;
        let ciphertext = crate::crypto_util::dpapi_protect(&plaintext)
            .map_err(|e| AppError::Config(format!("DPAPI protect failed: {}", e)))?;

        atomic_write_bytes(&self.secrets_file, &ciphertext)
    }
}

static SECRETS_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
impl SecretsStore for WindowsDpapiSecretsStore {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.load_envelope()?.bundle)
    }

    fn backup_unreadable(&self) {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if self.secrets_file.is_file() {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let bak = self.secrets_file.with_extension(format!("enc.bak.{}", ts));
            let _ = fs::copy(&self.secrets_file, &bak);
        }
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => None,
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let existing_limits = prev
            .as_ref()
            .map(|e| e.limit_credentials.clone())
            .unwrap_or_default();
        let existing_relays = prev.map(|e| e.saved_relays).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle: bundle.clone(),
            limit_credentials: existing_limits,
            saved_relays: existing_relays,
        })
    }

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.limit_credentials),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => {
                Ok(HashMap::new())
            }
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_limit_credentials(
        &self,
        creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound) => None,
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
                return Err(AppError::Config(format!("refusing to overwrite unreadable secrets vault: {}", msg)));
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let bundle = prev.as_ref().map(|e| e.bundle.clone()).unwrap_or_else(|| {
            SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            }
        });
        let existing_relays = prev.map(|e| e.saved_relays).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle,
            limit_credentials: creds.clone(),
            saved_relays: existing_relays,
        })
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.saved_relays),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => {
                Ok(Vec::new())
            }
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_saved_relays(&self, relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound) => None,
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
                return Err(AppError::Config(format!("refusing to overwrite unreadable secrets vault: {}", msg)));
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let bundle = prev.as_ref().map(|e| e.bundle.clone()).unwrap_or_else(|| {
            SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            }
        });
        let existing_limits = prev.map(|e| e.limit_credentials).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle,
            limit_credentials: existing_limits,
            saved_relays: relays.to_vec(),
        })
    }
}

#[cfg(not(windows))]
type KeyringSecretsStore = KeyringStoreWithBackend<OsKeyringBackend>;

#[cfg(not(windows))]
impl KeyringSecretsStore {
    fn new(service: &'static str, user: &'static str) -> Self {
        Self {
            backend: OsKeyringBackend { service, user },
        }
    }
}

#[cfg(not(windows))]
struct OsKeyringBackend {
    service: &'static str,
    user: &'static str,
}

#[cfg(any(not(windows), test))]
trait KeyringBackend: Send + Sync {
    fn get_secret(&self) -> Result<String, SecretsLoadError>;
    fn set_secret(&self, raw: &str) -> Result<(), AppError>;
}

#[cfg(not(windows))]
impl KeyringBackend for OsKeyringBackend {
    fn get_secret(&self) -> Result<String, SecretsLoadError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| SecretsLoadError::Io(e.to_string()))?;
        match entry.get_password() {
            Ok(raw) => Ok(raw),
            Err(keyring::Error::NoEntry) => Err(SecretsLoadError::NotFound),
            Err(e) => Err(SecretsLoadError::Io(e.to_string())),
        }
    }

    fn set_secret(&self, raw: &str) -> Result<(), AppError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| AppError::Config(format!("keyring entry error: {}", e)))?;
        entry
            .set_password(raw)
            .map_err(|e| AppError::Config(format!("keyring save error: {}", e)))
    }
}

#[cfg(any(not(windows), test))]
struct KeyringStoreWithBackend<B: KeyringBackend> {
    backend: B,
}

#[cfg(any(not(windows), test))]
impl<B: KeyringBackend> KeyringStoreWithBackend<B> {
    fn load_envelope(&self) -> Result<SecretsEnvelope, SecretsLoadError> {
        let raw = self.backend.get_secret()?;
        serde_json::from_slice::<SecretsEnvelope>(raw.as_bytes()).map_err(|_| {
            SecretsLoadError::DecryptFailedReauthRequired("corrupted keyring payload".into())
        })
    }

    fn save_envelope(&self, env: &SecretsEnvelope) -> Result<(), AppError> {
        let raw = serde_json::to_string(env)?;
        self.backend.set_secret(&raw)
    }
}

#[cfg(any(not(windows), test))]
impl<B: KeyringBackend> SecretsStore for KeyringStoreWithBackend<B> {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.load_envelope()?.bundle)
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound) => None,
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
                return Err(AppError::Config(format!(
                    "refusing to overwrite unreadable keyring secrets: {}",
                    msg
                )));
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let existing_limits = prev
            .as_ref()
            .map(|e| e.limit_credentials.clone())
            .unwrap_or_default();
        let existing_relays = prev.map(|e| e.saved_relays).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle: bundle.clone(),
            limit_credentials: existing_limits,
            saved_relays: existing_relays,
        })
    }

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.limit_credentials),
            Err(SecretsLoadError::NotFound) => Ok(HashMap::new()),
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => Err(AppError::Config(msg)),
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_limit_credentials(
        &self,
        creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound) => None,
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
                return Err(AppError::Config(format!(
                    "refusing to overwrite unreadable keyring secrets: {}",
                    msg
                )));
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let bundle = prev.as_ref().map(|e| e.bundle.clone()).unwrap_or_else(|| {
            SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            }
        });
        let existing_relays = prev.map(|e| e.saved_relays).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle,
            limit_credentials: creds.clone(),
            saved_relays: existing_relays,
        })
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.saved_relays),
            Err(SecretsLoadError::NotFound) => Ok(Vec::new()),
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => Err(AppError::Config(msg)),
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_saved_relays(&self, relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound) => None,
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
                return Err(AppError::Config(format!(
                    "refusing to overwrite unreadable keyring secrets: {}",
                    msg
                )));
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        let bundle = prev.as_ref().map(|e| e.bundle.clone()).unwrap_or_else(|| {
            SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            }
        });
        let existing_limits = prev.map(|e| e.limit_credentials).unwrap_or_default();
        self.save_envelope(&SecretsEnvelope {
            bundle,
            limit_credentials: existing_limits,
            saved_relays: relays.to_vec(),
        })
    }
}

pub fn generate_mcp_token_192bit() -> String {
    let mut bytes = [0u8; 24];
    random_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn compute_workspace_id(canonical_root: &Path) -> String {
    let raw = canonical_root.to_string_lossy();
    let normalized = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    };
    let digest = sha256_bytes(normalized.as_bytes());
    crate::crypto_util::hex_encode(&digest[..8])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyImportPreview {
    pub workspace: Option<PathBuf>,
    pub tunnel_kind: Option<TunnelKind>,
    pub ngrok_domain: Option<String>,
    pub skin: Option<String>,
    pub has_ngrok_token: bool,
    pub has_cf_token: bool,
}

#[derive(Clone)]
pub struct LegacyImportPayload {
    pub preview: LegacyImportPreview,
    pub ngrok_authtoken: Option<String>,
    pub cloudflare_token: Option<String>,
}

pub fn read_legacy_config_for_apply(legacy_path: &Path) -> Result<LegacyImportPayload, AppError> {
    let bytes = fs::read(legacy_path)?;
    let val: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::Config("failed to parse legacy config JSON".into()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| AppError::Config("legacy config root is not a JSON object".into()))?;

    let pick_nonempty = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|k| {
            obj.get(*k)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
    };

    let workspace =
        pick_nonempty(&["Root", "root", "workspace", "workDir", "Workspace"]).map(PathBuf::from);

    let tunnel_kind =
        pick_nonempty(&["Tunnel", "tunnel", "tunnelType", "tunnel_kind"]).and_then(|raw| {
            match raw.to_ascii_lowercase().as_str() {
                "ngrok" => Some(TunnelKind::Ngrok),
                "cloudflare" | "cf" | "cloudflared" => Some(TunnelKind::Cloudflare),
                "tailscale" | "ts" => Some(TunnelKind::Tailscale),
                "custom" | "frpc" | "bore" => Some(TunnelKind::Custom),
                "none" | "local" => Some(TunnelKind::None),
                _ => None,
            }
        });

    let ngrok_domain = pick_nonempty(&["NgrokDomain", "ngrokDomain", "ngrok_domain"]);
    let skin = pick_nonempty(&["BallSkin", "ballSkin", "skin"]).map(|s| {
        if s.eq_ignore_ascii_case("classic") {
            "bridge".to_string()
        } else {
            s.to_ascii_lowercase()
        }
    });

    let ngrok_authtoken = pick_nonempty(&[
        "NgrokAuthtoken",
        "ngrokAuthtoken",
        "ngrok_authtoken",
        "NgrokToken",
        "ngrokToken",
    ]);
    let cloudflare_token = pick_nonempty(&[
        "CloudflareToken",
        "cloudflareToken",
        "cfToken",
        "cf_token",
        "cloudflare_token",
    ]);

    let preview = LegacyImportPreview {
        workspace,
        tunnel_kind,
        ngrok_domain,
        skin,
        has_ngrok_token: ngrok_authtoken.is_some(),
        has_cf_token: cloudflare_token.is_some(),
    };

    Ok(LegacyImportPayload {
        preview,
        ngrok_authtoken,
        cloudflare_token,
    })
}

pub fn import_legacy_config_readonly(legacy_path: &Path) -> Result<LegacyImportPreview, AppError> {
    Ok(read_legacy_config_for_apply(legacy_path)?.preview)
}

pub(crate) fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<(), AppError> {
    let parent = dest
        .parent()
        .ok_or_else(|| AppError::Io("destination path has no parent".into()))?;
    fs::create_dir_all(parent)?;

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data.tmp");
    let tmp_path = parent.join(format!(".{}.tmp.{}", file_name, uuid::Uuid::new_v4()));

    let write_res = (|| -> Result<(), AppError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, dest)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(test)]
mod merge_config_tests {
    use super::*;

    #[test]
    fn legacy_config_json_deserializes_with_all_new_merge_defaults() {
        let legacy_json = r#"{
            "port": 3999,
            "tunnel_kind": "ngrok",
            "skin": "plasma",
            "theme": "obsidian",
            "auto_connect": true
        }"#;
        let cfg: AppConfig = serde_json::from_slice(legacy_json.as_bytes()).expect("legacy AppConfig");
        assert_eq!(cfg.port, 3999);
        assert_eq!(cfg.tunnel_kind, TunnelKind::Ngrok);
        assert_eq!(cfg.window_behavior, WindowBehavior::Normal);
        assert_eq!(cfg.toggle_panel_shortcut, "Ctrl+Shift+Space");
        assert!(!cfg.edge_dock_enabled);
        assert_eq!(cfg.edge_dock_side, "right");
        assert!(cfg.auto_reconnect_tunnel);
        assert_eq!(cfg.last_active_tunnel_kind, None);
        assert_eq!(cfg.panel_bounds, None);
        assert_eq!(cfg.appearance.theme_preset, "obsidian-prism");
        assert_eq!(cfg.appearance.glass_opacity, 95);
        assert_eq!(cfg.appearance.glass_blur, 18);
        assert_eq!(cfg.appearance.ui_zoom, 100);
        assert_eq!(cfg.appearance.windows_backdrop, WindowsBackdrop::Acrylic);
        assert_eq!(cfg.appearance.background_opacity, 28);
        assert_eq!(cfg.monitor.currency, CurrencyCode::CNY);
        assert_eq!(cfg.monitor.default_period, UsagePeriodKey::Today);
        assert_eq!(cfg.monitor.refresh_interval_sec, 300);
        assert_eq!(cfg.monitor.home_modules.len(), 5);
    }

    #[test]
    fn appearance_and_monitor_patches_clamp_and_clear_nullable_fields() {
        let mut app = AppearanceConfig::default();
        let patch: AppearancePatch = serde_json::from_str(
            r#"{"glass_opacity": 200, "glass_blur": 99, "ui_zoom": 50, "accent_color": " #ff8800 ", "background_image_rev": " bg_0123456789abcdef "}"#,
        )
        .unwrap();
        app.apply_patch(patch);
        assert_eq!(app.glass_opacity, 100);
        assert_eq!(app.glass_blur, 64);
        assert_eq!(app.ui_zoom, 75);

        let zoom_high: AppearancePatch = serde_json::from_slice(r#"{"ui_zoom": 220}"#.as_bytes()).unwrap();
        app.apply_patch(zoom_high);
        assert_eq!(app.ui_zoom, 150);

        let mut cfg_sync = AppConfig::default();
        cfg_sync.apply_appearance_patch(AppearancePatch {
            theme_preset: Some("daylight-crystal".into()),
            ..Default::default()
        });
        assert_eq!(cfg_sync.normalized_theme(), "light");
        cfg_sync.apply_appearance_patch(AppearancePatch {
            theme_preset: Some("smoked-glass".into()),
            ..Default::default()
        });
        assert_eq!(cfg_sync.normalized_theme(), "dark");
        assert_eq!(app.accent_color.as_deref(), Some("#ff8800"));
        assert_eq!(
            app.background_image_rev.as_deref(),
            Some("bg_0123456789abcdef")
        );

        let clear_patch: AppearancePatch = serde_json::from_str(
            r#"{"accent_color": null, "background_image_rev": null}"#,
        )
        .unwrap();
        app.apply_patch(clear_patch);
        assert_eq!(app.accent_color, None);
        assert_eq!(app.background_image_rev, None);

        let bad_rev_patch: AppearancePatch = serde_json::from_str(
            r#"{"background_image_rev": "../etc/passwd"}"#,
        )
        .unwrap();
        app.apply_patch(bad_rev_patch);
        assert_eq!(app.background_image_rev, None);

        let mut mon = MonitorConfig::default();
        let mon_patch: MonitorConfigPatch = serde_json::from_str(
            r#"{"currency": "USD", "refresh_interval_sec": 5, "default_period": "last30d"}"#,
        )
        .unwrap();
        mon.apply_patch(mon_patch);
        assert_eq!(mon.currency, CurrencyCode::USD);
        assert_eq!(mon.refresh_interval_sec, 15);
        assert_eq!(mon.default_period, UsagePeriodKey::Last30d);
    }

    #[test]
    fn bg_image_validation_and_legacy_config_migration_work() {
        let valid_webp = b"RIFF\x12\x00\x00\x00WEBPVP8 \x00\x00\x00\x00";
        let valid_url = format!(
            "data:image/webp;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(valid_webp)
        );
        let (decoded, mime) = decode_and_validate_bg_data_url(&valid_url).unwrap();
        assert_eq!(mime, "image/webp");
        assert_eq!(decoded, valid_webp);

        // Reject SVG/HTML masquerading as PNG
        let fake_png = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(b"<svg onload=alert(1)>")
        );
        assert!(decode_and_validate_bg_data_url(&fake_png).is_err());
        assert!(decode_and_validate_bg_data_url("data:image/svg+xml;base64,PHN2Zz4=").is_err());

        // Reject oversized (>750_000 bytes) payload
        let mut huge = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        huge.resize(MAX_BG_IMAGE_BYTES + 1, 0);
        let huge_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&huge)
        );
        assert!(decode_and_validate_bg_data_url(&huge_url).is_err());

        // Legacy config.json auto-migration to data/bg.webp and stripping background_image
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
        paths.ensure_dirs().unwrap();
        let legacy_cfg_json = serde_json::json!({
            "appearance": {
                "theme_preset": "obsidian-prism",
                "background_image": valid_url
            }
        });
        fs::write(&paths.config_file, legacy_cfg_json.to_string()).unwrap();

        let mut cfg = AppConfig::load_or_default(&paths.config_file).unwrap();
        assert!(cfg.appearance.legacy_background_image.is_some());
        assert!(migrate_legacy_background_image(&mut cfg, &paths));
        cfg.save(&paths.config_file).unwrap();

        assert!(paths.background_image_file().is_file());
        assert!(cfg.appearance.background_image_rev.is_some());
        let saved_raw = fs::read_to_string(&paths.config_file).unwrap();
        assert!(!saved_raw.contains("data:image/webp;base64,"));
        assert!(!saved_raw.contains("\"background_image\""));
        assert!(saved_raw.contains("background_image_rev"));

        let loaded = read_background_image_payload(
            &paths,
            cfg.appearance.background_image_rev.as_deref(),
        )
        .unwrap()
        .expect("bg payload");
        assert_eq!(loaded.data_url, valid_url);
        assert_eq!(
            Some(loaded.rev),
            cfg.appearance.background_image_rev
        );

        // Orphaned background_image_rev (when data/bg.webp is missing) must be cleaned and return dirty=true
        fs::remove_file(paths.background_image_file()).unwrap();
        assert!(migrate_legacy_background_image(&mut cfg, &paths));
        assert_eq!(cfg.appearance.background_image_rev, None);
        assert!(!migrate_legacy_background_image(&mut cfg, &paths));
    }

    #[cfg(windows)]
    #[test]
    fn limit_credentials_roundtrip_encrypted_in_secrets_enc_preserving_bundle() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
        paths.ensure_dirs().unwrap();
        let store = default_secrets_store(&paths);

        let (bundle, _) = load_or_rotate_secrets(store.as_ref()).unwrap();
        let mut creds = HashMap::new();
        creds.insert(
            "deepseek".to_string(),
            StoredLimitCredential {
                secret: "sk-test-ds-0001".into(),
                base_url: None,
                source: "manual".into(),
            },
        );
        store.save_limit_credentials(&creds).unwrap();

        let raw = std::fs::read(&paths.secrets_file).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("sk-test-ds-0001"));
        assert_eq!(store.load().unwrap().mcp_token, bundle.mcp_token);
        let loaded = store.load_limit_credentials().unwrap();
        assert_eq!(
            loaded.get("deepseek").map(|c| c.secret.as_str()),
            Some("sk-test-ds-0001")
        );
        // Saving SecretsBundle again must NOT wipe limit credentials
        store.save(&bundle).unwrap();
        let loaded_after = store.load_limit_credentials().unwrap();
        assert!(loaded_after.contains_key("deepseek"));

        // Saving DPAPI-encrypted relay stations preserves bundle & limit credentials and masks key
        let relays = vec![SavedRelayRecord {
            id: "relay_1".into(),
            name: "测试中转站".into(),
            protocol: "auto".into(),
            base_url: "https://api.example.com/v1".into(),
            api_key: "sk-relay-secret-998877".into(),
            default_model: "claude-sonnet-4-5".into(),
            last_verdict: Some("verified".into()),
            last_score: Some(96),
            last_model: Some("claude-sonnet-4-5".into()),
            last_checked_ms: Some(1_700_000_000_000),
        }];
        store.save_saved_relays(&relays).unwrap();
        let raw_after = std::fs::read(&paths.secrets_file).unwrap();
        assert!(!String::from_utf8_lossy(&raw_after).contains("sk-relay-secret-998877"));
        let loaded_relays = store.load_saved_relays().unwrap();
        assert_eq!(loaded_relays.len(), 1);
        assert_eq!(loaded_relays[0].to_info().key_masked, "sk-r••••8877");
        assert!(store.load_limit_credentials().unwrap().contains_key("deepseek"));
    }

    #[test]
    fn recovers_cleanly_from_corrupt_config_json() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        std::fs::write(&cfg_path, "{broken json!!").unwrap();
        let recovered = AppConfig::load_or_default(&cfg_path).unwrap();
        assert_eq!(recovered.port, 3927);
        assert!(!cfg_path.exists());
        let has_backup = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
        assert!(has_backup);
    }

    #[test]
    fn normalizes_three_gear_ball_size_with_md_default() {
        assert_eq!(AppConfig::default().ball_size, "md");
        assert_eq!(normalize_ball_size("sm"), "sm");
        assert_eq!(normalize_ball_size("LARGE"), "lg");
        assert_eq!(normalize_ball_size("md"), "md");
        assert_eq!(normalize_ball_size("weird"), "md");

        let mut legacy = vec![
            BallMenuShortcut {
                id: "snip".into(),
                label: "区域截屏".into(),
                kind: "builtin".into(),
                target: "capture_screenshot".into(),
            },
            BallMenuShortcut {
                id: "dash".into(),
                label: "使用仪表板".into(),
                kind: "builtin".into(),
                target: "open_dashboard".into(),
            },
        ];
        assert!(migrate_ball_menu_shortcuts(&mut legacy));
        assert_eq!(legacy[0].target, "toggle_tunnel");
        assert_eq!(legacy[0].label, "开始/停止连接");
        assert!(!legacy.iter().any(|x| x.target == "capture_screenshot"));
    }

    #[test]
    fn keyring_store_fails_closed_on_non_not_found_read_errors_without_overwriting() {
        use std::sync::Mutex as StdMutex;

        struct MockBackend {
            payload: StdMutex<Result<String, SecretsLoadError>>,
            writes: StdMutex<usize>,
        }

        impl KeyringBackend for MockBackend {
            fn get_secret(&self) -> Result<String, SecretsLoadError> {
                self.payload.lock().unwrap().clone()
            }

            fn set_secret(&self, raw: &str) -> Result<(), AppError> {
                *self.writes.lock().unwrap() += 1;
                *self.payload.lock().unwrap() = Ok(raw.to_string());
                Ok(())
            }
        }

        let initial_bundle = SecretsBundle {
            mcp_token: "existing_192bit_token_keep_safe".into(),
            gemini_token_hash: Some("hash_abc".into()),
            pinky_agent_token: Some("pinky_secret".into()),
            ..Default::default()
        };
        let dbg = format!("{:?}", initial_bundle);
        assert!(!dbg.contains("hash_abc"));
        assert!(!dbg.contains("pinky_secret"));

        // Transient Io read failure must fail closed and NEVER overwrite keyring
        let store = KeyringStoreWithBackend {
            backend: MockBackend {
                payload: StdMutex::new(Err(SecretsLoadError::Io("keychain temporarily locked".into()))),
                writes: StdMutex::new(0),
            },
        };
        assert!(store.save(&initial_bundle).is_err());
        assert!(store.save_limit_credentials(&HashMap::new()).is_err());
        assert!(store.save_saved_relays(&[]).is_err());
        assert_eq!(*store.backend.writes.lock().unwrap(), 0);

        // Corrupt JSON payload must also fail closed on save/save_limit_credentials/save_saved_relays
        *store.backend.payload.lock().unwrap() =
            Err(SecretsLoadError::DecryptFailedReauthRequired("corrupted".into()));
        assert!(store.save(&initial_bundle).is_err());
        assert!(store.save_limit_credentials(&HashMap::new()).is_err());
        assert!(store.save_saved_relays(&[]).is_err());
        assert_eq!(*store.backend.writes.lock().unwrap(), 0);

        // NotFound initializes cleanly and preserves bundle across subsequent save
        *store.backend.payload.lock().unwrap() = Err(SecretsLoadError::NotFound);
        store.save(&initial_bundle).unwrap();
        assert_eq!(*store.backend.writes.lock().unwrap(), 1);
        let loaded = store.load().unwrap();
        assert_eq!(loaded.mcp_token, "existing_192bit_token_keep_safe");
        assert_eq!(loaded.gemini_token_hash.as_deref(), Some("hash_abc"));
    }

    #[test]
    fn workspace_safety_policy_supports_allowed_command_prefixes_and_pinky_default() {
        let cfg: AppConfig = serde_json::from_slice("{}".as_bytes()).unwrap();
        assert!(!cfg.pinky_bridge_enabled);
        let pol = cfg.policy_for_workspace("ws_new");
        assert!(pol.allowed_command_prefixes.is_empty());

        let mut cfg2 = AppConfig::default();
        let mut pol2 = WorkspaceSafetyPolicy::default();
        pol2.allowed_command_prefixes = vec!["npm test".into(), "cargo test".into()];
        cfg2.set_workspace_policy("ws_a", pol2);
        assert_eq!(
            cfg2.policy_for_workspace("ws_a").allowed_command_prefixes,
            vec!["npm test", "cargo test"]
        );
    }

    #[test]
    fn monitor_config_backwards_compat_fast_scan_and_muted_providers() {
        let legacy: MonitorConfig =
            serde_json::from_slice(r#"{"currency":"USD","refresh_interval_sec":120}"#.as_bytes()).unwrap();
        assert!(!legacy.fast_scan_recent_only);
        assert!(legacy.muted_limit_providers.is_empty());

        let mut cfg = MonitorConfig::default();
        cfg.apply_patch(MonitorConfigPatch {
            fast_scan_recent_only: Some(true),
            muted_limit_providers: Some(vec![
                " Antigravity ".into(),
                "antigravity".into(),
                "Claude".into(),
                "  ".into(),
            ]),
            ..Default::default()
        });
        assert!(cfg.fast_scan_recent_only);
        assert_eq!(cfg.muted_limit_providers, vec!["antigravity", "claude"]);
    }

    #[test]
    fn webquota_config_defaults_and_legacy_compat() {
        let cfg: AppConfig = serde_json::from_slice(r#"{"port": 4000}"#.as_bytes()).unwrap();
        assert!(!cfg.webquota.enabled);
        assert!(!cfg.webquota.remote_enabled);
        assert_eq!(cfg.webquota.gateway_port, 18083);
        assert_eq!(cfg.webquota.relay_port, 18084);
        assert_eq!(cfg.webquota.proxy_url, "auto");
        assert!(cfg.webquota.disabled_accounts.is_empty());
        assert!(cfg.webquota.reuse_existing);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
        assert_eq!(paths.webquota_dir(), paths.root.join("webquota"));
        assert_eq!(
            paths.webquota_usage_file(),
            paths.root.join("webquota_usage.json")
        );
    }

    #[test]
    fn ensure_webquota_secrets_fills_missing_only() {
        let mut bundle = SecretsBundle {
            mcp_token: "mcp_tok".into(),
            webquota_local_key: Some("existing-local-key-keep-me".into()),
            webquota_remote_key: None,
            webquota_gateway_api_key: Some("   ".into()),
            webquota_admin_token: None,
            ..Default::default()
        };
        assert!(ensure_webquota_secrets(&mut bundle));
        assert_eq!(
            bundle.webquota_local_key.as_deref(),
            Some("existing-local-key-keep-me")
        );
        for generated in [
            bundle.webquota_remote_key.as_deref(),
            bundle.webquota_gateway_api_key.as_deref(),
            bundle.webquota_admin_token.as_deref(),
        ] {
            let val = generated.expect("secret generated");
            assert_eq!(val.len(), 64);
            assert!(val.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
        // Calling a second time when all keys exist must be a no-op returning false.
        let snapshot = bundle.clone();
        assert!(!ensure_webquota_secrets(&mut bundle));
        assert_eq!(bundle, snapshot);
    }

    #[test]
    fn secrets_debug_redacts_webquota_keys() {
        let bundle = SecretsBundle {
            mcp_token: "secret-mcp-val".into(),
            webquota_local_key: Some("secret-wq-local-9981".into()),
            webquota_remote_key: Some("secret-wq-remote-9982".into()),
            webquota_gateway_api_key: Some("secret-wq-gw-9983".into()),
            webquota_admin_token: Some("secret-wq-admin-9984".into()),
            ..Default::default()
        };
        let dbg = format!("{:?}", bundle);
        assert!(!dbg.contains("secret-wq-local-9981"));
        assert!(!dbg.contains("secret-wq-remote-9982"));
        assert!(!dbg.contains("secret-wq-gw-9983"));
        assert!(!dbg.contains("secret-wq-admin-9984"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn v23_config_defaults_and_legacy_json_compat() {
        let legacy_json = r#"{"port": 4000, "webquota": {"enabled": true}}"#;
        let cfg: AppConfig = serde_json::from_slice(legacy_json.as_bytes()).unwrap();
        assert!(cfg.webquota.enabled);
        assert_eq!(cfg.webquota.budget_mode, BudgetMode::Apply);
        assert_eq!(cfg.webquota.overflow_mode, OverflowMode::Window);
        assert_eq!(cfg.webquota.guard_mode, GuardMode::Observe);
        assert_eq!(cfg.webquota.quota_source, QuotaSourceMode::WebReal);
        assert!(cfg.webquota.scrub_upload_metadata);

        assert!(!cfg.env_shield.enabled);
        assert_eq!(cfg.env_shield.mode, EnvProxyMode::WorkspacePorts);
        assert_eq!(cfg.env_shield.preferred_physical_iface, None);
        assert!(cfg.env_shield.strict_media_scrub);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
        assert_eq!(paths.env_shield_dir(), paths.root.join("env_shield"));
    }

    #[test]
    fn empty_new_lingohub_dir_does_not_shadow_legacy_lingoball_v2_data() {
        let base = tempfile::tempdir().unwrap();
        let legacy = base.path().join("LingoBall-v2");
        let new_dir = base.path().join("LingoHub");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&new_dir).unwrap();

        // Empty LingoHub directory (e.g. created by audit/build) must NOT shadow legacy LingoBall-v2!
        assert_eq!(resolve_non_portable_data_root(base.path()), legacy);

        // Once LingoHub has actual config.json (or secrets.enc), LingoHub takes precedence
        std::fs::write(new_dir.join("config.json"), b"{}").unwrap();
        assert_eq!(resolve_non_portable_data_root(base.path()), new_dir);

        std::fs::remove_file(new_dir.join("config.json")).unwrap();
        std::fs::write(new_dir.join("secrets.enc"), b"enc").unwrap();
        assert_eq!(resolve_non_portable_data_root(base.path()), new_dir);
    }
}
