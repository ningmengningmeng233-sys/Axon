pub mod capsule;
pub mod config_gen;
pub mod diagnostic;
pub use lingo_media_scrub as meta_scrub;
pub mod mihomo_bin;
pub mod net_iface;
pub mod phone_check;
pub mod slots;
pub mod watchdog;

mod actions;
mod dto;
mod nodes;
mod persist;
mod subscription;
mod subscription_uri;
mod window_check;

#[cfg(test)]
mod tests;

pub use dto::{
    AccountSlotDto, CapsuleLaunchResultDto, EnvNodeSummaryDto, EnvShieldError,
    EnvShieldSnapshotDto, SaveNodeChainReq, SlotAlertSummaryDto,
};
pub use subscription::parse_subscription_nodes;
pub use window_check::{verify_env_shield_command_window, verify_env_shield_window_label_and_url};

use capsule::{
    capsule_for_country, launch_isolated_chromium_capsule, launch_isolated_terminal_capsule_in,
};
use diagnostic::{run_host_env_diagnostic, EnvCheckItem};
use dto::{default_starter_slots, friendly_region_label, PersistedEnvShieldState};
use net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use persist::{load_persisted_topology, load_sealed_secrets, persist_topology};
use slots::{allocate_dedicated_slot_port, AccountSlot, ShieldTierGroup, SlotPlatform};
use watchdog::{ChannelGuardState, EnvShieldWatchdog};

use crate::AppError;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::sync::Mutex as AsyncMutex;

const DEFAULT_HOST_STUN_PROBE_ADDR: &str = "74.125.250.129:19302";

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
    action_lock: Arc<AsyncMutex<()>>,
}

impl EnvShieldManager {
    pub fn new(shield_dir: PathBuf) -> Self {
        let mut loaded = load_persisted_topology(&shield_dir).unwrap_or_default();
        if loaded.slots.is_empty() {
            loaded.slots = default_starter_slots();
        }
        let secrets = load_sealed_secrets(&shield_dir).unwrap_or_default();
        Self {
            shield_dir,
            state: Arc::new(RwLock::new(loaded)),
            node_secrets: Arc::new(RwLock::new(secrets)),
            last_host_checks: Arc::new(RwLock::new(None)),
            last_phone_checks: Arc::new(RwLock::new(None)),
            watchdog: Arc::new(EnvShieldWatchdog::new()),
            action_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        let persisted_enabled = self.state.read().map(|g| g.enabled).unwrap_or(false);
        if persisted_enabled {
            return true;
        }
        self.watchdog
            .all_channel_states()
            .values()
            .any(|s| s.is_protected())
    }

    pub fn watchdog(&self) -> &EnvShieldWatchdog {
        &self.watchdog
    }

    pub fn shield_dir(&self) -> &Path {
        &self.shield_dir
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
                is_residential: n.is_residential,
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
                let gstate = ch_states
                    .get(&slot.slot_id)
                    .cloned()
                    .unwrap_or(ChannelGuardState::Stopped);
                if gstate.is_protected() {
                    protected_channels += 1;
                }
                let observed_cc = match &gstate {
                    ChannelGuardState::Protected { country, .. } if country.trim().len() == 2 => {
                        Some(country.trim().to_ascii_uppercase())
                    }
                    _ => None,
                };
                let cc = observed_cc
                    .or_else(|| bound_node.and_then(|n| n.expected_country.clone()))
                    .unwrap_or_else(|| "US".to_string());
                let cap = capsule_for_country(&cc, None);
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
                    is_residential: bound_node.map(|n| n.is_residential).unwrap_or(false),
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
            clash_bypass_active: physical_iface.is_some()
                && (has_active_tun || protected_channels > 0),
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
        let effective_label = if !req_label.is_empty() {
            req_label
        } else {
            format!("Gemini 网页账号 #{}", payload.authuser)
        };

        let slot_idx = if let Some(existing_idx) = st.slots.iter().position(|s| {
            s.platform == SlotPlatform::GeminiWeb
                && s.label.trim().eq_ignore_ascii_case(&effective_label)
        }) {
            existing_idx
        } else {
            let used_ports: Vec<u16> = st.slots.iter().map(|s| s.dedicated_port).collect();
            let next_port = allocate_dedicated_slot_port(&used_ports)?;
            let mut seq = st
                .slots
                .iter()
                .filter(|s| s.platform == SlotPlatform::GeminiWeb)
                .count()
                + 1;
            let slot_id = loop {
                let cand = format!("gemini_wq_{}", seq);
                if !st.slots.iter().any(|s| s.slot_id == cand) {
                    break cand;
                }
                seq += 1;
            };
            st.slots.push(AccountSlot {
                slot_id,
                platform: SlotPlatform::GeminiWeb,
                label: effective_label,
                bound_node_id: None,
                dedicated_port: next_port,
                expected_account_fingerprint: None,
                last_known_tier: ShieldTierGroup::Unknown,
                active_alert: None,
            });
            st.slots.len() - 1
        };

        let res = slots::verify_and_sanitize_slot_session_sync(
            payload,
            &mut st.slots[slot_idx],
            None,
            observed_tier,
        );
        let _ = persist_topology(&self.shield_dir, &st);
        res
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
        let bound_expected_country = slot
            .bound_node_id
            .as_ref()
            .and_then(|nid| st.nodes.iter().find(|n| &n.id == nid))
            .and_then(|n| n.expected_country.clone());
        drop(st);

        let guard_state = self.watchdog.channel_state(&slot.slot_id);
        let observed_country = match &guard_state {
            ChannelGuardState::Protected { country, .. } if country.trim().len() == 2 => {
                Some(country.trim().to_ascii_uppercase())
            }
            _ => None,
        };
        let country = observed_country
            .or(bound_expected_country)
            .unwrap_or_else(|| "US".to_string());

        let cap = capsule_for_country(&country, None);
        let clean_kind = if kind.trim().eq_ignore_ascii_case("terminal") {
            "terminal"
        } else {
            "browser"
        };

        if clean_kind == "terminal" {
            let slot_cli_home = self.shield_dir.join("cli_homes").join(&slot.slot_id);
            launch_isolated_terminal_capsule_in(
                &guard_state,
                None,
                slot.dedicated_port,
                &cap,
                Some(&slot_cli_home),
            )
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

        let message = if clean_kind == "terminal" {
            format!(
                "已为您打开「{}」专属隔离终端（已注入虚拟时区 {}、专属代理 127.0.0.1:{} 与独立账号配置目录，电脑系统时间未做改动）",
                slot.label, cap.iana_tz, slot.dedicated_port
            )
        } else if cfg!(windows) {
            format!(
                "已为您打开「{}」隔离浏览器（已锁定专属代理 127.0.0.1:{} 与界面语言 {}；终端已注入虚拟时区 {}，注意 Windows 浏览器不读取 TZ 环境变量，网页时区需留意系统或扩展一致性）",
                slot.label, slot.dedicated_port, cap.bcp47_lang, cap.iana_tz
            )
        } else {
            format!(
                "已为您打开「{}」隔离浏览器（已锁定专属代理 127.0.0.1:{}、语言 {} 与虚拟时区 {}）",
                slot.label, slot.dedicated_port, cap.bcp47_lang, cap.iana_tz
            )
        };

        Ok(CapsuleLaunchResultDto {
            ok: true,
            slot_id: slot.slot_id,
            kind: clean_kind.to_string(),
            dedicated_port: slot.dedicated_port,
            iana_tz: cap.iana_tz.to_string(),
            bcp47_lang: cap.bcp47_lang.to_string(),
            message,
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
            let items = phone_check::inspect_phone_env_shield_readonly(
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

        let (slot_id, port) = self
            .state
            .read()
            .ok()
            .and_then(|st| {
                st.slots
                    .iter()
                    .find(|s| s.bound_node_id.is_some())
                    .or_else(|| st.slots.first())
                    .map(|s| (s.slot_id.clone(), s.dedicated_port))
            })
            .unwrap_or_else(|| ("claude_primary".to_string(), 17901));
        let guard_state = self.watchdog.channel_state(&slot_id);
        let effective_cc = match &guard_state {
            ChannelGuardState::Protected { country, .. } if country.trim().len() == 2 => {
                country.as_str()
            }
            _ => target_country,
        };
        let cap = capsule_for_country(effective_cc, None);
        let stun_target: SocketAddr = DEFAULT_HOST_STUN_PROBE_ADDR
            .parse()
            .expect("valid default STUN probe addr");
        let items = run_host_env_diagnostic(port, &guard_state, &cap, stun_target).await;
        if let Ok(mut g) = self.last_host_checks.write() {
            *g = Some(items.clone());
        }
        Ok(items)
    }
}
