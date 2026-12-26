//! 应用配置、数据路径、原子持久化与密钥存储接口汇总导出。

pub mod model;
pub mod paths;
pub mod persist;
pub mod secrets_iface;
mod subconfigs;

#[cfg(test)]
mod tests;

pub(crate) use lingo_core::atomic_write_bytes;
pub use lingo_core::ProxyMode;

pub use model::{
    default_ball_menu_shortcuts, default_hub_services, normalize_ball_size, AppConfig,
    BallMenuShortcut, HubServiceProfile, StealthConfig, TunnelKind, WindowBehavior,
    WorkspaceBookmark, WorkspaceSafetyPolicy,
};
#[allow(unused_imports)]
pub(crate) use paths::resolve_non_portable_data_root;
pub use paths::{compute_workspace_id, AppDataPaths};
pub use persist::{
    decode_and_validate_bg_data_url, import_legacy_config_readonly, make_bg_rev,
    migrate_ball_menu_shortcuts, migrate_legacy_background_image, read_background_image_payload,
    read_legacy_config_for_apply, sanitize_bg_rev, sniff_bg_image_mime, BackgroundImagePayload,
    LegacyImportPayload, LegacyImportPreview, MAX_BG_DATA_URL_LEN, MAX_BG_IMAGE_BYTES,
};
pub use secrets_iface::{
    default_secrets_store, ensure_webquota_secrets, generate_mcp_token_192bit,
    load_or_rotate_secrets, mask_relay_key, OAuthClientRecord, SavedRelayInfo, SavedRelayRecord,
    SecretsBundle, SecretsLoadError, SecretsStore, StoredLimitCredential,
};
pub use subconfigs::{
    base_theme_for_preset, default_home_modules, is_valid_plan_provider_id,
    sanitize_custom_api_plans, sanitize_custom_plan_id, AppearanceConfig, AppearancePatch,
    BudgetMode, CurrencyCode, CustomApiPlanConfig, EnvProxyMode, EnvShieldConfig, GuardMode,
    HomeModulePref, MonitorConfig, MonitorConfigPatch, OverflowMode, QuotaSourceMode,
    UsagePeriodKey, WebQuotaConfig, WindowsBackdrop, MAX_CUSTOM_API_PLANS,
    MAX_CUSTOM_PLAN_BODY_BYTES, MAX_CUSTOM_PLAN_EXTRA_HEADERS, MAX_CUSTOM_PLAN_ID_LEN,
};
