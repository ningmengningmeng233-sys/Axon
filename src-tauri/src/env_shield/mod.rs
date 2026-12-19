pub mod capsule;
pub mod config_gen;
pub mod diagnostic;
pub mod meta_scrub;
pub mod mihomo_bin;
pub mod net_iface;
pub mod slots;
pub mod watchdog;

use crate::AppError;
use capsule::{
    capsule_for_country, launch_isolated_chromium_capsule, launch_isolated_terminal_capsule,
};
use config_gen::{ChannelListenerSpec, ProxyNodeSpec};
use diagnostic::{run_host_env_diagnostic, EnvCheckItem};
use net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use serde::{Deserialize, Serialize};
use slots::{
    allocate_dedicated_slot_port, load_or_create_shield_master_key, open_account_snapshot_aes_gcm,
    seal_account_snapshot_aes_gcm, AccountSlot, ShieldTierGroup, SlotPlatform, SlotSyncAlert,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use watchdog::{ChannelGuardState, EnvShieldWatchdog};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum EnvShieldError {
    #[error("未找到可用的真实物理网卡（当前仅检测到虚拟网卡或物理网络已断开），为防止流量落入本机 Clash TUN 套娃或直连泄露，已阻止通道启动")]
    NoPhysicalInterface,
    #[error("检测到本机已有活跃虚拟网卡（{0}），无法同时开启增强型 TUN 模式，请继续使用默认的独立端口防套娃模式")]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotAlertSummaryDto {
    pub label: String,
    pub alert: SlotSyncAlert,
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
    pub real_quotas: Option<Vec<crate::webquota::real_quota::AccountRealQuota>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_checks: Option<Vec<EnvCheckItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_checks: Option<Vec<EnvCheckItem>>,
    pub tripped_reason: Option<String>,
}

/// Validates caller window label ∈ `{"dashboard", "main"}` and URL origin matches
/// the bundled local application page (`dashboard.html` / `index.html`).
/// Rejects `ball`, `edge-dock`, `ball-menu`, `approve` and any remote/HTTP origin with zero side effects.
pub fn verify_env_shield_window_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), crate::webquota::client_tx::FusionError> {
    crate::webquota::client_tx::verify_app_window_origin(
        label,
        url_str,
        is_dev,
        true,
        "当前窗口无权访问可信环境与真实额度控制面",
        crate::webquota::client_tx::FusionErrorCode::Denied,
    )
}

pub fn verify_env_shield_command_window(
    window: &tauri::WebviewWindow,
) -> Result<(), crate::webquota::client_tx::FusionError> {
    crate::webquota::client_tx::verify_app_command_window(
        window,
        true,
        "当前窗口无权访问可信环境与真实额度控制面",
        crate::webquota::client_tx::FusionErrorCode::Denied,
    )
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
struct PersistedEnvShieldState {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    active_front_node_id: Option<String>,
    #[serde(default)]
    active_landing_node_id: Option<String>,
    #[serde(default)]
    nodes: Vec<ProxyNodeSpec>,
    #[serde(default)]
    slots: Vec<AccountSlot>,
}

fn default_starter_slots() -> Vec<AccountSlot> {
    vec![
        AccountSlot {
            slot_id: "claude_primary".to_string(),
            platform: SlotPlatform::Claude,
            label: "Claude 主力号".to_string(),
            bound_node_id: None,
            dedicated_port: 17901,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Pro,
            active_alert: None,
        },
        AccountSlot {
            slot_id: "gemini_wq_1".to_string(),
            platform: SlotPlatform::GeminiWeb,
            label: "Gemini 网页额度 #1".to_string(),
            bound_node_id: None,
            dedicated_port: 17902,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Ultra,
            active_alert: None,
        },
        AccountSlot {
            slot_id: "codex_primary".to_string(),
            platform: SlotPlatform::Codex,
            label: "Codex 主力号".to_string(),
            bound_node_id: None,
            dedicated_port: 17903,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Pro,
            active_alert: None,
        },
    ]
}

fn friendly_region_label(country_code: &str) -> &'static str {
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

/// High-level thread-safe state coordinator for the `env_shield` subsystem.
/// Persists non-sensitive node/slot topology in `<shield_dir>/topology.json` while sealing all
/// proxy passwords in `<shield_dir>/node_secrets.lhsnap` via DPAPI/Keychain-backed AES-256-GCM.
#[derive(Clone)]
pub struct EnvShieldManager {
    shield_dir: PathBuf,
    state: Arc<RwLock<PersistedEnvShieldState>>,
    node_secrets: Arc<RwLock<HashMap<String, String>>>,
    last_host_checks: Arc<RwLock<Option<Vec<EnvCheckItem>>>>,
    last_phone_checks: Arc<RwLock<Option<Vec<EnvCheckItem>>>>,
    watchdog: Arc<EnvShieldWatchdog>,
}

impl EnvShieldManager {
    pub fn new(shield_dir: PathBuf) -> Self {
        let mut loaded = Self::load_persisted_topology(&shield_dir).unwrap_or_default();
        if loaded.slots.is_empty() {
            loaded.slots = default_starter_slots();
        }
        let secrets = Self::load_sealed_secrets(&shield_dir).unwrap_or_default();
        Self {
            shield_dir,
            state: Arc::new(RwLock::new(loaded)),
            node_secrets: Arc::new(RwLock::new(secrets)),
            last_host_checks: Arc::new(RwLock::new(None)),
            last_phone_checks: Arc::new(RwLock::new(None)),
            watchdog: Arc::new(EnvShieldWatchdog::new()),
        }
    }

    pub fn watchdog(&self) -> &EnvShieldWatchdog {
        &self.watchdog
    }

    pub fn shield_dir(&self) -> &Path {
        &self.shield_dir
    }

    fn load_persisted_topology(shield_dir: &Path) -> Option<PersistedEnvShieldState> {
        let p = shield_dir.join("topology.json");
        let bytes = std::fs::read(p).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn persist_topology(&self, st: &PersistedEnvShieldState) -> Result<(), String> {
        std::fs::create_dir_all(&self.shield_dir)
            .map_err(|e| format!("创建可信环境配置目录失败: {}", e))?;
        let raw = serde_json::to_vec_pretty(st)
            .map_err(|e| format!("序列化可信环境拓扑失败: {}", e))?;
        let tmp = self.shield_dir.join("topology.json.tmp");
        let dst = self.shield_dir.join("topology.json");
        std::fs::write(&tmp, raw).map_err(|e| format!("写入临时拓扑配置失败: {}", e))?;
        std::fs::rename(&tmp, &dst).map_err(|e| format!("保存可信环境拓扑失败: {}", e))?;
        Ok(())
    }

    fn load_sealed_secrets(shield_dir: &Path) -> Option<HashMap<String, String>> {
        let blob_path = shield_dir.join("node_secrets.lhsnap");
        if !blob_path.is_file() {
            return None;
        }
        let key = load_or_create_shield_master_key(shield_dir).ok()?;
        let sealed = std::fs::read(&blob_path).ok()?;
        let plain = open_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &sealed).ok()?;
        serde_json::from_slice(&plain).ok()
    }

    fn persist_sealed_secrets(&self, map: &HashMap<String, String>) -> Result<(), String> {
        let key = load_or_create_shield_master_key(&self.shield_dir)?;
        let json_bytes =
            serde_json::to_vec(map).map_err(|e| format!("序列化加密凭据表失败: {}", e))?;
        let sealed =
            seal_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &json_bytes)?;
        let tmp = self.shield_dir.join("node_secrets.lhsnap.tmp");
        let dst = self.shield_dir.join("node_secrets.lhsnap");
        std::fs::write(&tmp, sealed).map_err(|e| format!("写入加密节点凭据失败: {}", e))?;
        std::fs::rename(&tmp, &dst).map_err(|e| format!("原子保存加密节点凭据失败: {}", e))?;
        Ok(())
    }

    /// Returns a redacted, UI-ready snapshot (never exposes node passwords, server IPs, cookies, or local paths).
    pub fn snapshot(&self, preferred_physical_iface: Option<&str>) -> EnvShieldSnapshotDto {
        let ifaces = enumerate_host_network_interfaces();
        let active_names: Vec<String> = ifaces
            .iter()
            .filter(|(_, up, _)| *up)
            .map(|(n, _, _)| n.clone())
            .collect();
        let has_active_tun = !detect_active_tun_adapters(&active_names).is_empty();
        let physical_iface = select_physical_outbound_iface(&ifaces, preferred_physical_iface).ok();

        let st = self
            .state
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let ch_states = self.watchdog.all_channel_states();

        let nodes_dto: Vec<EnvNodeSummaryDto> = st
            .nodes
            .iter()
            .map(|n| EnvNodeSummaryDto {
                id: n.id.clone(),
                name: n.name.clone(),
                protocol: n.protocol.clone(),
                dialer_proxy_id: n.dialer_proxy_id.clone(),
                expected_country: n.expected_country.clone(),
                is_residential: n.dialer_proxy_id.is_some() || n.expected_country.is_some(),
            })
            .collect();

        let mut protected_channels = 0usize;
        let mut first_tripped: Option<String> = None;
        let slots_dto: Vec<AccountSlotDto> = st
            .slots
            .iter()
            .map(|slot| {
                let bound_node = slot
                    .bound_node_id
                    .as_ref()
                    .and_then(|nid| st.nodes.iter().find(|n| &n.id == nid));
                let cc = bound_node
                    .and_then(|n| n.expected_country.clone())
                    .unwrap_or_else(|| "US".to_string());
                let cap = capsule_for_country(&cc, None);
                let gstate = ch_states
                    .get(&slot.slot_id)
                    .cloned()
                    .unwrap_or(ChannelGuardState::Stopped);
                if gstate.is_protected() {
                    protected_channels += 1;
                }
                let trip_reason = match &gstate {
                    ChannelGuardState::TrippedReject { reason } => {
                        if first_tripped.is_none() {
                            first_tripped = Some(reason.clone());
                        }
                        Some(reason.clone())
                    }
                    _ => None,
                };
                AccountSlotDto {
                    slot_id: slot.slot_id.clone(),
                    platform: slot.platform,
                    label: slot.label.clone(),
                    bound_node_id: slot.bound_node_id.clone(),
                    bound_node_label: bound_node.map(|n| n.name.clone()),
                    dedicated_port: slot.dedicated_port,
                    region_label: Some(friendly_region_label(&cc).to_string()),
                    country_code: Some(cap.country_code),
                    capsule_tz: Some(cap.iana_tz.to_string()),
                    is_residential: bound_node.is_some(),
                    guard_state: gstate.short_state_tag().to_string(),
                    trip_reason,
                    last_known_tier: slot.last_known_tier,
                    active_alert: slot.active_alert.clone(),
                }
            })
            .collect();

        let host_checks = self.last_host_checks.read().ok().and_then(|g| g.clone());
        let phone_checks = self.last_phone_checks.read().ok().and_then(|g| g.clone());

        EnvShieldSnapshotDto {
            enabled: st.enabled || protected_channels > 0,
            protected_channels,
            clash_bypass_active: physical_iface.is_some() && (has_active_tun || protected_channels > 0),
            physical_iface,
            active_front_node_id: st.active_front_node_id,
            active_landing_node_id: st.active_landing_node_id,
            nodes: nodes_dto,
            slots: slots_dto,
            real_quotas: None,
            host_checks,
            phone_checks,
            tripped_reason: first_tripped,
        }
    }

    /// Pure in-memory read of any active anti-mixup / tier-downgrade slot freeze alerts.
    pub fn active_slot_alerts(&self) -> Vec<SlotAlertSummaryDto> {
        let Ok(st) = self.state.read() else {
            return Vec::new();
        };
        st.slots
            .iter()
            .filter_map(|s| {
                s.active_alert.as_ref().map(|a| SlotAlertSummaryDto {
                    label: s.label.clone(),
                    alert: a.clone(),
                })
            })
            .collect()
    }

    /// Enforces `GeminiWeb` slot anti-mixup & paid-to-Free downgrade freeze guard on incoming
    /// browser extension session pushes, persisting newly bound identity fingerprints or freeze alerts.
    pub fn verify_gemini_web_session_sync(
        &self,
        payload: crate::webquota::session::WebQuotaSessionPayload,
        observed_tier: ShieldTierGroup,
    ) -> Result<crate::webquota::session::WebQuotaSessionPayload, String> {
        let mut st = self
            .state
            .write()
            .map_err(|_| "可信环境状态锁异常".to_string())?;
        let req_label = payload.label.trim().to_string();
        let slot_idx = st
            .slots
            .iter()
            .position(|s| {
                s.platform == SlotPlatform::GeminiWeb && !req_label.is_empty() && s.label == req_label
            })
            .or_else(|| {
                st.slots
                    .iter()
                    .position(|s| s.platform == SlotPlatform::GeminiWeb)
            });

        let Some(idx) = slot_idx else {
            return crate::webquota::session::sanitize_session_payload(payload);
        };

        let res = crate::webquota::session::verify_and_sanitize_slot_session_sync(
            payload,
            &mut st.slots[idx],
            None,
            observed_tier,
        );
        let _ = self.persist_topology(&st);
        res
    }

    /// Saves a static residential/relay node or binds a `front -> landing` chain onto slots,
    /// validating cycle/dangling-hop topology before persisting.
    pub fn save_node_or_chain(
        &self,
        req: SaveNodeChainReq,
        preferred_physical_iface: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let mut secrets = self
            .node_secrets
            .write()
            .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;

        let action = req.action.as_deref().unwrap_or("bind_chain");
        match action {
            "add_static_node" => {
                let name = req
                    .node_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请填写节点名称（如：美西静态住宅）".into()))?
                    .to_string();
                let server = req
                    .server
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请填写代理服务器地址".into()))?
                    .to_string();
                let port = req
                    .port
                    .filter(|&p| p > 0)
                    .ok_or_else(|| AppError::Config("请填写有效的代理端口号（1..65535）".into()))?;
                let protocol = req
                    .protocol
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("socks5")
                    .to_ascii_lowercase();
                let node_id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
                let secret_ref = req
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|pw| {
                        let sref = format!("sec_{}", node_id);
                        secrets.insert(sref.clone(), pw.to_string());
                        sref
                    });
                let front_hop = req
                    .front_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let expected_country = req
                    .expected_country
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_uppercase());

                let candidate = ProxyNodeSpec {
                    id: node_id.clone(),
                    name,
                    protocol,
                    server,
                    port,
                    username: req
                        .username
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    secret_ref,
                    dialer_proxy_id: front_hop.clone(),
                    expected_country,
                };
                let mut next_nodes = st.nodes.clone();
                next_nodes.push(candidate);
                // Validate topology via config_gen using a synthetic physical NIC name
                let _ = config_gen::generate_mihomo_config_yaml(
                    19090,
                    "validate_only",
                    "Ethernet",
                    false,
                    &next_nodes,
                    &secrets,
                    &[],
                )?;
                st.nodes = next_nodes;
                st.active_landing_node_id = Some(node_id.clone());
                if front_hop.is_some() {
                    st.active_front_node_id = front_hop;
                }
                if let Some(target_slot) = req.slot_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_slot) {
                        slot.bound_node_id = Some(node_id);
                    }
                } else {
                    for slot in st.slots.iter_mut() {
                        if slot.bound_node_id.is_none() {
                            slot.bound_node_id = Some(node_id.clone());
                        }
                    }
                }
                st.enabled = true;
            }
            _ => {
                // bind_chain or update active chain
                let front = req
                    .front_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let landing = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                if let Some(ref land_id) = landing {
                    let mut next_nodes = st.nodes.clone();
                    if let Some(land_node) = next_nodes.iter_mut().find(|n| &n.id == land_id) {
                        land_node.dialer_proxy_id = front.clone();
                    } else {
                        return Err(EnvShieldError::DanglingDialerHop(format!(
                            "未找到落地节点 {}",
                            land_id
                        ))
                        .into());
                    }
                    let _ = config_gen::generate_mihomo_config_yaml(
                        19090,
                        "validate_only",
                        "Ethernet",
                        false,
                        &next_nodes,
                        &secrets,
                        &[],
                    )?;
                    st.nodes = next_nodes;

                    if let Some(target_slot) =
                        req.slot_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    {
                        if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_slot) {
                            slot.bound_node_id = Some(land_id.clone());
                        }
                    }
                }
                st.active_front_node_id = front;
                st.active_landing_node_id = landing;
                st.enabled = true;
            }
        }

        // Ensure all slots have unique dedicated ports in 17901..=17960
        let mut assigned_ports: Vec<u16> = Vec::with_capacity(st.slots.len());
        for slot in st.slots.iter_mut() {
            if !(17901..=17960).contains(&slot.dedicated_port)
                || assigned_ports.contains(&slot.dedicated_port)
            {
                slot.dedicated_port =
                    allocate_dedicated_slot_port(&assigned_ports).map_err(AppError::Config)?;
            }
            assigned_ports.push(slot.dedicated_port);
        }

        let listeners: Vec<ChannelListenerSpec> = st
            .slots
            .iter()
            .map(|s| ChannelListenerSpec {
                channel_id: s.slot_id.clone(),
                local_port: s.dedicated_port,
                bound_node_id: s.bound_node_id.clone(),
                force_reject: false,
            })
            .collect();
        let _ = listeners;

        self.persist_topology(&st).map_err(AppError::Io)?;
        self.persist_sealed_secrets(&secrets).map_err(AppError::Io)?;
        drop(secrets);
        drop(st);

        Ok(self.snapshot(preferred_physical_iface))
    }

    pub fn open_slot_capsule(
        &self,
        slot_id: &str,
        kind: &str,
    ) -> Result<CapsuleLaunchResultDto, AppError> {
        let st = self
            .state
            .read()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let slot = st
            .slots
            .iter()
            .find(|s| s.slot_id == slot_id.trim())
            .ok_or_else(|| AppError::Config(format!("未找到账号沙盒槽位：{}", slot_id)))?
            .clone();
        let country = slot
            .bound_node_id
            .as_ref()
            .and_then(|nid| st.nodes.iter().find(|n| &n.id == nid))
            .and_then(|n| n.expected_country.clone())
            .unwrap_or_else(|| "US".to_string());
        drop(st);

        let cap = capsule_for_country(&country, None);
        let guard_state = self.watchdog.channel_state(&slot.slot_id);
        let clean_kind = if kind.trim().eq_ignore_ascii_case("terminal") {
            "terminal"
        } else {
            "browser"
        };

        if clean_kind == "terminal" {
            launch_isolated_terminal_capsule(&guard_state, None, slot.dedicated_port, &cap)
                .map_err(AppError::Security)?;
        } else {
            let default_url = match slot.platform {
                SlotPlatform::Claude => "https://claude.ai",
                SlotPlatform::Codex => "https://chatgpt.com",
                SlotPlatform::GeminiWeb | SlotPlatform::GeminiCli => "https://gemini.google.com",
            };
            let profile_dir = self.shield_dir.join("profiles").join(&slot.slot_id);
            launch_isolated_chromium_capsule(
                &guard_state,
                None,
                &profile_dir,
                slot.dedicated_port,
                &cap,
                default_url,
            )
            .map_err(AppError::Security)?;
        }

        Ok(CapsuleLaunchResultDto {
            ok: true,
            slot_id: slot.slot_id,
            kind: clean_kind.to_string(),
            dedicated_port: slot.dedicated_port,
            iana_tz: cap.iana_tz.to_string(),
            bcp47_lang: cap.bcp47_lang.to_string(),
            message: format!(
                "已为您打开「{}」隔离环境（虚拟时区 {} · 专属端口 127.0.0.1:{}，电脑北京时间保持不变）",
                slot.label, cap.iana_tz, slot.dedicated_port
            ),
        })
    }

    pub async fn run_diagnostic_check(
        &self,
        target: &str,
        target_country: &str,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
    ) -> Result<Vec<EnvCheckItem>, AppError> {
        if target.trim().eq_ignore_ascii_case("phone") {
            let items = crate::hub::phone::inspect_phone_env_shield_readonly(
                exe_dir,
                data_dir,
                None,
                target_country,
            )?;
            if let Ok(mut g) = self.last_phone_checks.write() {
                *g = Some(items.clone());
            }
            return Ok(items);
        }

        let port = self
            .state
            .read()
            .ok()
            .and_then(|st| st.slots.first().map(|s| s.dedicated_port))
            .unwrap_or(17901);
        let cap = capsule_for_country(target_country, None);
        // Bind an ephemeral closed loopback UDP port so offline default diagnostic never sends traffic externally
        let local_closed_stun: SocketAddr = "127.0.0.1:9".parse().expect("valid loopback addr");
        let items = run_host_env_diagnostic(port, &cap, local_closed_stun).await;
        if let Ok(mut g) = self.last_host_checks.write() {
            *g = Some(items.clone());
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_persists_nodes_with_encrypted_secrets_and_redacted_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let shield_dir = tmp.path().join("env_shield");
        let mgr = EnvShieldManager::new(shield_dir.clone());

        let snap1 = mgr
            .save_node_or_chain(
                SaveNodeChainReq {
                    action: Some("add_static_node".into()),
                    node_name: Some("美西静态住宅 #1".into()),
                    protocol: Some("socks5".into()),
                    server: Some("203.0.113.77".into()),
                    port: Some(10800),
                    username: Some("res_u1".into()),
                    secret: Some("SUPER_SECRET_RES_PW_999".into()),
                    expected_country: Some("US".into()),
                    ..Default::default()
                },
                None,
            )
            .expect("adding static residential node must succeed");

        assert!(snap1.enabled);
        assert_eq!(snap1.nodes.len(), 1);
        assert_eq!(snap1.nodes[0].name, "美西静态住宅 #1");
        assert_eq!(snap1.slots.len(), 3);

        // Snapshot JSON and topology.json on disk must NEVER contain the plaintext password!
        let snap_json = serde_json::to_string(&snap1).unwrap();
        assert!(!snap_json.contains("SUPER_SECRET_RES_PW_999"));
        let topo_disk = std::fs::read_to_string(shield_dir.join("topology.json")).unwrap();
        assert!(!topo_disk.contains("SUPER_SECRET_RES_PW_999"));
        let sealed_disk = std::fs::read(shield_dir.join("node_secrets.lhsnap")).unwrap();
        assert_eq!(&sealed_disk[..8], b"LHSNAP01");
        assert!(!sealed_disk
            .windows("SUPER_SECRET_RES_PW_999".len())
            .any(|w| w == b"SUPER_SECRET_RES_PW_999"));

        // Reloading manager from disk restores topology and blocks capsule launch while Stopped
        let mgr2 = EnvShieldManager::new(shield_dir);
        let snap2 = mgr2.snapshot(None);
        assert_eq!(snap2.nodes.len(), 1);
        let launch_err = mgr2
            .open_slot_capsule("claude_primary", "browser")
            .expect_err("must block launching browser before channel is Protected");
        assert!(launch_err.to_string().contains("尚未启动"));
    }
}
