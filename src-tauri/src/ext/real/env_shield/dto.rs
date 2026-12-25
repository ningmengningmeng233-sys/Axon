use super::config_gen::ProxyNodeSpec;
use super::diagnostic::EnvCheckItem;
use super::slots::{AccountSlot, ShieldTierGroup, SlotPlatform, SlotSyncAlert};
use crate::AppError;
use serde::{Deserialize, Serialize};

pub use lingo_core::quota_types::SlotAlertSummaryDto;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum EnvShieldError {
    #[error("未找到可用的真实物理网卡（当前仅检测到虚拟网卡或物理网络已断开），为防止流量落入本机代理循环或直连泄露，已阻止通道启动")]
    NoPhysicalInterface,
    #[error("检测到本机已有活跃虚拟网卡（{0}），无法同时开启增强型 TUN 模式，请继续使用默认的独立端口模式")]
    ActiveTunConflict(String),
    #[error("链式代理存在环路：{0}")]
    DialerCycle(String),
    #[error("链式代理前置节点不存在：{0}")]
    DanglingDialerHop(String),
    #[error("出口地区受限或不匹配：{0}")]
    UnsupportedRegion(String),
    #[error("独立代理引擎校验失败：{0}")]
    BinaryVerifyFailed(String),
    #[error("环境防护读写或执行失败：{0}")]
    Io(String),
}

impl From<EnvShieldError> for AppError {
    fn from(err: EnvShieldError) -> Self {
        match err {
            EnvShieldError::NoPhysicalInterface
            | EnvShieldError::ActiveTunConflict(_)
            | EnvShieldError::DialerCycle(_)
            | EnvShieldError::DanglingDialerHop(_) => AppError::Config(err.to_string()),
            EnvShieldError::UnsupportedRegion(_) | EnvShieldError::BinaryVerifyFailed(_) => {
                AppError::Security(err.to_string())
            }
            EnvShieldError::Io(_) => AppError::Io(err.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvNodeSummaryDto {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub dialer_proxy_id: Option<String>,
    pub expected_country: Option<String>,
    pub is_residential: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSlotDto {
    pub slot_id: String,
    pub platform: SlotPlatform,
    pub label: String,
    pub bound_node_id: Option<String>,
    pub bound_node_label: Option<String>,
    pub dedicated_port: u16,
    pub region_label: Option<String>,
    pub country_code: Option<String>,
    pub capsule_tz: Option<String>,
    pub is_residential: bool,
    pub guard_state: String,
    pub trip_reason: Option<String>,
    pub last_known_tier: ShieldTierGroup,
    pub active_alert: Option<SlotSyncAlert>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvShieldSnapshotDto {
    pub enabled: bool,
    pub protected_channels: usize,
    pub clash_bypass_active: bool,
    pub physical_iface: Option<String>,
    pub active_front_node_id: Option<String>,
    pub active_landing_node_id: Option<String>,
    pub nodes: Vec<EnvNodeSummaryDto>,
    pub slots: Vec<AccountSlotDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_quotas: Option<Vec<lingo_core::quota_types::AccountRealQuota>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_checks: Option<Vec<EnvCheckItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_checks: Option<Vec<EnvCheckItem>>,
    pub tripped_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SaveNodeChainReq {
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub front_node_id: Option<String>,
    #[serde(default)]
    pub landing_node_id: Option<String>,
    #[serde(default)]
    pub slot_id: Option<String>,
    #[serde(default)]
    pub node_name: Option<String>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub expected_country: Option<String>,
    #[serde(default)]
    pub subscription_url: Option<String>,
    #[serde(default)]
    pub is_residential: Option<bool>,
    #[serde(default)]
    pub tls: Option<bool>,
    #[serde(default)]
    pub sni: Option<String>,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub ws_path: Option<String>,
    #[serde(default)]
    pub ws_host: Option<String>,
    #[serde(default)]
    pub flow: Option<String>,
    #[serde(default)]
    pub skip_cert_verify: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapsuleLaunchResultDto {
    pub ok: bool,
    pub slot_id: String,
    pub kind: String,
    pub dedicated_port: u16,
    pub iana_tz: String,
    pub bcp47_lang: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct PersistedEnvShieldState {
    #[serde(default)]
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) active_front_node_id: Option<String>,
    #[serde(default)]
    pub(super) active_landing_node_id: Option<String>,
    #[serde(default)]
    pub(super) nodes: Vec<ProxyNodeSpec>,
    #[serde(default)]
    pub(super) slots: Vec<AccountSlot>,
}

pub(super) fn default_starter_slots() -> Vec<AccountSlot> {
    vec![
        AccountSlot {
            slot_id: "claude_primary".to_string(),
            platform: SlotPlatform::Claude,
            label: "Claude 主力号".to_string(),
            bound_node_id: None,
            dedicated_port: 17901,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Unknown,
            active_alert: None,
        },
        AccountSlot {
            slot_id: "gemini_wq_1".to_string(),
            platform: SlotPlatform::GeminiWeb,
            label: "Gemini 网页额度 #1".to_string(),
            bound_node_id: None,
            dedicated_port: 17902,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Unknown,
            active_alert: None,
        },
        AccountSlot {
            slot_id: "codex_primary".to_string(),
            platform: SlotPlatform::Codex,
            label: "Codex 主力号".to_string(),
            bound_node_id: None,
            dedicated_port: 17903,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Unknown,
            active_alert: None,
        },
    ]
}

pub(super) fn friendly_region_label(country_code: &str) -> &'static str {
    match country_code.trim().to_ascii_uppercase().as_str() {
        "US" => "美国纯净区",
        "JP" => "日本东京区",
        "SG" => "新加坡区",
        "GB" | "UK" => "英国伦敦区",
        "DE" => "德国法兰克福",
        "KR" => "韩国首尔区",
        "TW" => "中国台湾区",
        _ => "海外纯净区",
    }
}
