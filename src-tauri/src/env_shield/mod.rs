pub mod capsule;
pub mod config_gen;
pub mod diagnostic;
pub use lingo_media_scrub as meta_scrub;
pub mod mihomo_bin;
pub mod net_iface;
pub mod slots;
pub mod watchdog;

use crate::AppError;
use base64::Engine as _;
use capsule::{
    capsule_for_country, launch_isolated_chromium_capsule, launch_isolated_terminal_capsule_in,
};
use config_gen::{ensure_no_active_tun_conflict, ChannelListenerSpec, ProxyNodeSpec};
use diagnostic::{run_host_env_diagnostic, EnvCheckItem};
use net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use serde::{Deserialize, Serialize};
use slots::{
    allocate_dedicated_slot_port, atomic_write_synced, load_or_create_shield_master_key,
    open_account_snapshot_aes_gcm, reset_cli_state_preserving_user_assets,
    restore_cli_backup_snapshot, seal_account_snapshot_aes_gcm, AccountSlot, ShieldTierGroup,
    SlotPlatform, SlotSyncAlert,
};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use watchdog::{ChannelGuardState, EnvShieldWatchdog};

const MAX_SUBSCRIPTION_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMPORTED_SUB_NODES: usize = 120;
const EXIT_PROBE_URL_PRIMARY: &str = "https://www.cloudflare.com/cdn-cgi/trace";
const DEFAULT_HOST_STUN_PROBE_ADDR: &str = "74.125.250.129:19302";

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

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_base64_lenient(raw: &str) -> Option<String> {
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 8 {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&compact))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&compact))
        .ok()?;
    String::from_utf8(decoded).ok()
}

pub(crate) fn infer_country_code_from_name(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    // 1. Unambiguous non-ASCII (Chinese/flag emoji) and full country/city words
    let phrase_rules: &[(&[&str], &str)] = &[
        (&["美国", "美西", "美东", "洛杉矶", "硅谷", "纽约", "西雅图", "圣何塞", "UNITED STATES", "LOS ANGELES", "SEATTLE", "NEW YORK", "SAN JOSE", "🇺🇸"], "US"),
        (&["日本", "东京", "大阪", "JAPAN", "TOKYO", "OSAKA", "🇯🇵"], "JP"),
        (&["新加坡", "狮城", "SINGAPORE", "🇸🇬"], "SG"),
        (&["英国", "伦敦", "UNITED KINGDOM", "LONDON", "BRITAIN", "🇬🇧"], "GB"),
        (&["德国", "法兰克福", "GERMANY", "FRANKFURT", "🇩🇪"], "DE"),
        (&["韩国", "首尔", "KOREA", "SEOUL", "🇰🇷"], "KR"),
        (&["台湾", "台北", "TAIWAN", "TAIPEI", "🇹🇼"], "TW"),
        (&["加拿大", "多伦多", "温哥华", "CANADA", "TORONTO", "VANCOUVER", "🇨🇦"], "CA"),
        (&["澳大利亚", "悉尼", "AUSTRALIA", "SYDNEY", "🇦🇺"], "AU"),
        (&["荷兰", "阿姆斯特丹", "NETHERLANDS", "AMSTERDAM", "🇳🇱"], "NL"),
        (&["法国", "巴黎", "FRANCE", "PARIS", "🇫🇷"], "FR"),
    ];
    for (needles, cc) in phrase_rules {
        if needles.iter().any(|n| name.contains(n) || upper.contains(n)) {
            return Some((*cc).to_string());
        }
    }
    // 2. Short ASCII country & airport codes MUST match whole word boundaries (prevents Ukraine->UK, Seaside->SEA, France->FRA)
    for token in upper.split(|c: char| !c.is_ascii_alphanumeric()) {
        let mapped = match token {
            "US" | "USA" | "LAX" | "SJC" | "SEA" | "NYC" => Some("US"),
            "JP" | "JPN" | "TYO" => Some("JP"),
            "SG" | "SGP" => Some("SG"),
            "GB" | "UK" => Some("GB"),
            "DE" | "DEU" | "FRA" => Some("DE"),
            "KR" | "KOR" => Some("KR"),
            "TW" | "TWN" => Some("TW"),
            "CA" | "CAN" => Some("CA"),
            "AU" | "AUS" => Some("AU"),
            "NL" | "NLD" => Some("NL"),
            "FR" => Some("FR"),
            _ => None,
        };
        if let Some(cc) = mapped {
            return Some(cc.to_string());
        }
    }
    None
}

fn split_host_port(hostport: &str) -> Option<(String, u16)> {
    let trimmed = hostport.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = rest[..end].trim();
        let after = rest[end + 1..].strip_prefix(':')?;
        let port = after.trim().parse::<u16>().ok()?;
        if host.is_empty() || port == 0 {
            return None;
        }
        return Some((host.to_string(), port));
    }
    let idx = trimmed.rfind(':')?;
    let host = trimmed[..idx].trim();
    let port = trimmed[idx + 1..].trim().parse::<u16>().ok()?;
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((host.to_string(), port))
}

fn sanitize_node_name(raw: &str, fallback: &str, seen_names: &mut HashSet<String>) -> String {
    let mut base = raw.trim().replace(['\r', '\n'], " ");
    if base.is_empty()
        || base.eq_ignore_ascii_case("DIRECT")
        || base.eq_ignore_ascii_case("REJECT")
    {
        base = fallback.to_string();
    }
    if seen_names.insert(base.clone()) {
        return base;
    }
    for idx in 2..=999 {
        let cand = format!("{} #{}", base, idx);
        if seen_names.insert(cand.clone()) {
            return cand;
        }
    }
    let uniq = format!("{}_{}", base, &uuid::Uuid::new_v4().simple().to_string()[..4]);
    seen_names.insert(uniq.clone());
    uniq
}

fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "tls" => Some(true),
        "false" | "0" | "no" | "none" => Some(false),
        _ => None,
    }
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        let p = pair.trim();
        if p.is_empty() {
            continue;
        }
        if let Some((k, v)) = p.split_once('=') {
            let key = percent_decode(k.trim()).to_ascii_lowercase();
            let val = percent_decode(v.trim());
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn parse_single_proxy_uri(
    raw_line: &str,
    seen_names: &mut HashSet<String>,
) -> Option<(ProxyNodeSpec, Option<String>)> {
    let line = raw_line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (scheme_raw, rest_raw) = line.split_once("://")?;
    let scheme = scheme_raw.trim().to_ascii_lowercase();

    let (body_no_frag, frag_opt) = match rest_raw.split_once('#') {
        Some((b, f)) => (b.trim(), Some(percent_decode(f.trim()))),
        None => (rest_raw.trim(), None),
    };

    if scheme == "vmess" {
        let decoded = decode_base64_lenient(body_no_frag)?;
        let val: serde_json::Value = serde_json::from_str(&decoded).ok()?;
        let server = val.get("add").and_then(|v| v.as_str())?.trim().to_string();
        let port = val
            .get("port")
            .and_then(|v| {
                v.as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u16>().ok()))
            })?;
        if server.is_empty() || port == 0 {
            return None;
        }
        let uuid_str = val
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let tls = val.get("tls").and_then(|v| {
            v.as_bool()
                .or_else(|| v.as_str().and_then(parse_bool_str))
        });
        let network = val
            .get("net")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "tcp");
        let ws_path = val
            .get("path")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let ws_host = val
            .get("host")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let sni = val
            .get("sni")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| if tls == Some(true) { ws_host.clone() } else { None });
        let skip_cert_verify = val
            .get("skip-cert-verify")
            .or_else(|| val.get("allowInsecure"))
            .and_then(|v| {
                v.as_bool()
                    .or_else(|| v.as_str().and_then(parse_bool_str))
            });
        let raw_name = val
            .get("ps")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(frag_opt)
            .unwrap_or_else(|| format!("VMess-{}:{}", server, port));
        let name = sanitize_node_name(&raw_name, &format!("VMess-{}", server), seen_names);
        let id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let secret_ref = Some(format!("sec_{}", id));
        let expected_country = infer_country_code_from_name(&name);
        return Some((
            ProxyNodeSpec {
                id,
                name,
                protocol: "vmess".to_string(),
                server,
                port,
                username: None,
                secret_ref,
                dialer_proxy_id: None,
                expected_country,
                is_residential: false,
                tls,
                sni,
                network,
                ws_path,
                ws_host,
                flow: None,
                skip_cert_verify,
            },
            Some(uuid_str),
        ));
    }

    let (body_no_query, query_params) = match body_no_frag.split_once('?') {
        Some((b, q)) => (b.trim(), parse_query_params(q)),
        None => (body_no_frag, HashMap::new()),
    };
    let authority = body_no_query.split('/').next().unwrap_or(body_no_query).trim();

    if scheme == "ss" || scheme == "shadowsocks" {
        let (cipher, pass, server, port) = if let Some((userinfo, hostport)) = authority.rsplit_once('@') {
            let (s, p) = split_host_port(hostport)?;
            let dec = decode_base64_lenient(userinfo).unwrap_or_else(|| percent_decode(userinfo));
            let (m, pw) = dec.split_once(':')?;
            (m.trim().to_string(), pw.trim().to_string(), s, p)
        } else {
            let dec = decode_base64_lenient(authority)?;
            let (userinfo, hostport) = dec.rsplit_once('@')?;
            let (s, p) = split_host_port(hostport)?;
            let (m, pw) = userinfo.split_once(':')?;
            (m.trim().to_string(), pw.trim().to_string(), s, p)
        };
        if cipher.is_empty() || pass.is_empty() {
            return None;
        }
        let raw_name = frag_opt.unwrap_or_else(|| format!("SS-{}:{}", server, port));
        let name = sanitize_node_name(&raw_name, &format!("SS-{}", server), seen_names);
        let id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let secret_ref = Some(format!("sec_{}", id));
        let expected_country = infer_country_code_from_name(&name);
        return Some((
            ProxyNodeSpec {
                id,
                name,
                protocol: "ss".to_string(),
                server,
                port,
                username: Some(cipher),
                secret_ref,
                dialer_proxy_id: None,
                expected_country,
                is_residential: false,
                ..Default::default()
            },
            Some(pass),
        ));
    }

    let proto = match scheme.as_str() {
        "socks5" | "socks" | "socks5h" => "socks5",
        "http" => "http",
        "https" => "https",
        "trojan" => "trojan",
        "vless" => "vless",
        _ => return None,
    };

    let (userinfo_opt, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let (server, port) = split_host_port(hostport)?;

    let (username, secret) = match proto {
        "trojan" | "vless" => {
            let cred = userinfo_opt
                .map(percent_decode)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())?;
            (None, Some(cred))
        }
        _ => match userinfo_opt {
            Some(ui) => match ui.split_once(':') {
                Some((u, p)) => (
                    Some(percent_decode(u)).filter(|s| !s.is_empty()),
                    Some(percent_decode(p)).filter(|s| !s.is_empty()),
                ),
                None => (Some(percent_decode(ui)).filter(|s| !s.is_empty()), None),
            },
            None => (None, None),
        },
    };

    let tls = query_params
        .get("security")
        .map(|s| s.eq_ignore_ascii_case("tls") || s.eq_ignore_ascii_case("xtls"))
        .or_else(|| query_params.get("tls").and_then(|v| parse_bool_str(v)))
        .or_else(|| (proto == "trojan" || proto == "https").then_some(true));
    let sni = query_params
        .get("sni")
        .or_else(|| query_params.get("servername"))
        .or_else(|| query_params.get("peer"))
        .cloned();
    let network = query_params
        .get("type")
        .or_else(|| query_params.get("net"))
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "tcp");
    let ws_path = query_params.get("path").cloned();
    let ws_host = query_params.get("host").cloned();
    let flow = query_params.get("flow").cloned();
    let skip_cert_verify = query_params
        .get("allowinsecure")
        .or_else(|| query_params.get("skip-cert-verify"))
        .and_then(|v| parse_bool_str(v));

    let raw_name = frag_opt
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{}-{}:{}", proto.to_ascii_uppercase(), server, port));
    let name = sanitize_node_name(&raw_name, &format!("{}-{}", proto, server), seen_names);
    let id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let secret_ref = secret.as_ref().map(|_| format!("sec_{}", id));
    let expected_country = infer_country_code_from_name(&name);
    Some((
        ProxyNodeSpec {
            id,
            name,
            protocol: proto.to_string(),
            server,
            port,
            username,
            secret_ref,
            dialer_proxy_id: None,
            expected_country,
            is_residential: false,
            tls,
            sni,
            network,
            ws_path,
            ws_host,
            flow,
            skip_cert_verify,
        },
        secret,
    ))
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn build_node_from_kv(
    kv: &HashMap<String, String>,
    seen_names: &mut HashSet<String>,
) -> Option<(ProxyNodeSpec, Option<String>)> {
    let proto_raw = kv.get("type")?.trim().to_ascii_lowercase();
    let proto = match proto_raw.as_str() {
        "socks5" | "socks" => "socks5",
        "http" => "http",
        "https" => "https",
        "trojan" => "trojan",
        "ss" | "shadowsocks" => "ss",
        "vmess" => "vmess",
        "vless" => "vless",
        _ => return None,
    };
    let server = kv.get("server")?.trim().to_string();
    let port = kv.get("port")?.trim().parse::<u16>().ok()?;
    if server.is_empty() || port == 0 {
        return None;
    }
    let username = if proto == "ss" {
        kv.get("cipher").cloned().filter(|s| !s.is_empty())
    } else {
        kv.get("username").cloned().filter(|s| !s.is_empty())
    };
    let secret = match proto {
        "vmess" | "vless" => kv.get("uuid").or_else(|| kv.get("password")).cloned(),
        _ => kv.get("password").or_else(|| kv.get("uuid")).cloned(),
    }
    .filter(|s| !s.is_empty());

    // Skip/reject nodes missing required credentials for protocols that mandate them
    if matches!(proto, "trojan" | "ss" | "vmess" | "vless") && secret.is_none() {
        return None;
    }

    let raw_name = kv
        .get("name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}-{}:{}", proto.to_ascii_uppercase(), server, port));
    let name = sanitize_node_name(&raw_name, &format!("{}-{}", proto, server), seen_names);

    let tls = kv
        .get("tls")
        .and_then(|v| parse_bool_str(v))
        .or_else(|| (proto == "https").then_some(true));
    let sni = kv
        .get("sni")
        .or_else(|| kv.get("servername"))
        .cloned()
        .filter(|s| !s.is_empty());
    let network = kv
        .get("network")
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "tcp");
    let ws_path = kv
        .get("ws-path")
        .or_else(|| kv.get("path"))
        .cloned()
        .filter(|s| !s.is_empty());
    let ws_host = kv
        .get("ws-host")
        .or_else(|| kv.get("host"))
        .cloned()
        .filter(|s| !s.is_empty());
    let flow = kv.get("flow").cloned().filter(|s| !s.is_empty());
    let skip_cert_verify = kv
        .get("skip-cert-verify")
        .and_then(|v| parse_bool_str(v));

    let id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let secret_ref = secret.as_ref().map(|_| format!("sec_{}", id));
    let expected_country = infer_country_code_from_name(&name);
    Some((
        ProxyNodeSpec {
            id,
            name,
            protocol: proto.to_string(),
            server,
            port,
            username,
            secret_ref,
            dialer_proxy_id: None,
            expected_country,
            is_residential: false,
            tls,
            sni,
            network,
            ws_path,
            ws_host,
            flow,
            skip_cert_verify,
        },
        secret,
    ))
}

fn parse_inline_yaml_map(inner: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut brace_depth = 0usize;
    for ch in inner.chars() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                cur.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                cur.push(ch);
            }
            '{' | '[' if !in_single && !in_double => {
                brace_depth += 1;
                cur.push(ch);
            }
            '}' | ']' if !in_single && !in_double => {
                brace_depth = brace_depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if !in_single && !in_double && brace_depth == 0 => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    for part in parts {
        if let Some((k, v)) = part.split_once(':') {
            let key = unquote_yaml_scalar(k).to_ascii_lowercase();
            let val = unquote_yaml_scalar(v);
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn parse_clash_yaml_proxies(
    raw: &str,
    seen_names: &mut HashSet<String>,
) -> Vec<(ProxyNodeSpec, Option<String>)> {
    let mut out = Vec::new();
    let mut in_proxies = false;
    let mut cur_kv: Option<HashMap<String, String>> = None;

    let flush = |cur: &mut Option<HashMap<String, String>>,
                 out: &mut Vec<(ProxyNodeSpec, Option<String>)>,
                 seen: &mut HashSet<String>| {
        if let Some(kv) = cur.take() {
            if let Some(node) = build_node_from_kv(&kv, seen) {
                out.push(node);
            }
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            if trimmed == "proxies:" || trimmed.starts_with("proxies:") {
                in_proxies = true;
                flush(&mut cur_kv, &mut out, seen_names);
                continue;
            } else if in_proxies && !trimmed.starts_with('-') {
                flush(&mut cur_kv, &mut out, seen_names);
                in_proxies = false;
                continue;
            }
        }
        if !in_proxies {
            continue;
        }
        if let Some(item_rest) = trimmed.strip_prefix('-') {
            flush(&mut cur_kv, &mut out, seen_names);
            let after = item_rest.trim();
            if after.starts_with('{') && after.ends_with('}') {
                let kv = parse_inline_yaml_map(&after[1..after.len() - 1]);
                if let Some(node) = build_node_from_kv(&kv, seen_names) {
                    out.push(node);
                }
            } else {
                let mut kv = HashMap::new();
                if let Some((k, v)) = after.split_once(':') {
                    let key = unquote_yaml_scalar(k).to_ascii_lowercase();
                    let val = unquote_yaml_scalar(v);
                    if !key.is_empty() && !val.is_empty() {
                        kv.insert(key, val);
                    }
                }
                cur_kv = Some(kv);
            }
        } else if let Some(ref mut kv) = cur_kv {
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = unquote_yaml_scalar(k).to_ascii_lowercase();
                let val = unquote_yaml_scalar(v);
                if matches!(
                    key.as_str(),
                    "name"
                        | "type"
                        | "server"
                        | "port"
                        | "username"
                        | "password"
                        | "uuid"
                        | "cipher"
                        | "tls"
                        | "sni"
                        | "servername"
                        | "network"
                        | "ws-path"
                        | "path"
                        | "host"
                        | "flow"
                        | "skip-cert-verify"
                ) && !val.is_empty()
                {
                    kv.insert(key, val);
                } else if key == "ws-opts" && val.starts_with('{') && val.ends_with('}') {
                    let sub = parse_inline_yaml_map(&val[1..val.len() - 1]);
                    if let Some(p) = sub.get("path") {
                        kv.insert("ws-path".to_string(), p.clone());
                    }
                    if let Some(h) = sub.get("host") {
                        kv.insert("ws-host".to_string(), h.clone());
                    }
                }
            }
        }
        if out.len() >= MAX_IMPORTED_SUB_NODES {
            break;
        }
    }
    flush(&mut cur_kv, &mut out, seen_names);
    out.truncate(MAX_IMPORTED_SUB_NODES);
    out
}

/// Parses Clash/Mihomo YAML subscriptions, Base64-encoded URI subscriptions,
/// or plaintext proxy URIs (`socks5://`, `http://`, `https://`, `trojan://`, `ss://`, `vmess://`, `vless://`).
pub fn parse_subscription_nodes(
    raw: &str,
    existing_names: &HashSet<String>,
) -> Vec<(ProxyNodeSpec, Option<String>)> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut seen_names = existing_names.clone();

    if trimmed.lines().any(|l| l.trim() == "proxies:" || l.trim().starts_with("proxies:")) {
        let yaml_nodes = parse_clash_yaml_proxies(trimmed, &mut seen_names);
        if !yaml_nodes.is_empty() {
            return yaml_nodes;
        }
    }

    let mut uri_nodes = Vec::new();
    for line in trimmed.lines() {
        if let Some(n) = parse_single_proxy_uri(line, &mut seen_names) {
            uri_nodes.push(n);
            if uri_nodes.len() >= MAX_IMPORTED_SUB_NODES {
                break;
            }
        }
    }
    if !uri_nodes.is_empty() {
        return uri_nodes;
    }

    if let Some(decoded) = decode_base64_lenient(trimmed) {
        if decoded.lines().any(|l| l.trim() == "proxies:" || l.trim().starts_with("proxies:")) {
            let yaml_nodes = parse_clash_yaml_proxies(&decoded, &mut seen_names);
            if !yaml_nodes.is_empty() {
                return yaml_nodes;
            }
        }
        let mut decoded_nodes = Vec::new();
        for line in decoded.lines() {
            if let Some(n) = parse_single_proxy_uri(line, &mut seen_names) {
                decoded_nodes.push(n);
                if decoded_nodes.len() >= MAX_IMPORTED_SUB_NODES {
                    break;
                }
            }
        }
        return decoded_nodes;
    }

    Vec::new()
}

fn looks_like_remote_subscription_url(input: &str) -> bool {
    let t = input.trim();
    if t.contains('\n') || t.contains('\r') {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    // Single HTTP proxy URI with credentials or fragment (e.g. http://user:pass@1.2.3.4:8080#US)
    if let Some(after_scheme) = t.split_once("://").map(|(_, r)| r) {
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return false;
        }
        if t.contains('#') && !after_scheme.contains('/') {
            return false;
        }
    }
    true
}

async fn fetch_subscription_text(url: &str, proxy_url: Option<&str>) -> Result<String, AppError> {
    let build_client = |px: Option<&str>| -> Result<reqwest::Client, AppError> {
        let mut b = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(12))
            .user_agent("clash-verge/v1.7.7");
        if let Some(p) = px.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = reqwest::Proxy::all(p)
                .map_err(|e| AppError::Config(format!("订阅拉取代理配置无效: {}", e)))?;
            b = b.proxy(proxy);
        } else {
            b = b.no_proxy();
        }
        b.build()
            .map_err(|e| AppError::Io(format!("初始化订阅拉取客户端失败: {}", e)))
    };

    let primary = build_client(proxy_url)?;
    let resp = primary.get(url).send().await.map_err(|e| {
        if proxy_url.is_some() {
            AppError::Io(format!(
                "经指定代理拉取订阅链接失败（按零直连原则已拒绝回退裸直连，请检查代理是否可用）：{}",
                e
            ))
        } else {
            AppError::Io(format!("拉取订阅链接失败，请检查网络或代理：{}", e))
        }
    })?;

    if !resp.status().is_success() {
        return Err(AppError::Io(format!(
            "订阅服务器返回 HTTP {}，请确认链接有效且未过期",
            resp.status().as_u16()
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AppError::Io(format!("读取订阅响应内容失败: {}", e)))?;
    if bytes.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(AppError::Config("订阅文件体积超过 2 MB 上限，已拒绝加载".into()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn backup_corrupt_state_file(path: &Path) {
    if !path.is_file() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("state");
    let bak = path.with_file_name(format!("{}.corrupt.{}.bak", fname, ts));
    let _ = std::fs::rename(path, bak);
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
    action_lock: Arc<AsyncMutex<()>>,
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

    fn load_persisted_topology(shield_dir: &Path) -> Option<PersistedEnvShieldState> {
        let p = shield_dir.join("topology.json");
        if !p.is_file() {
            return None;
        }
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(_) => {
                backup_corrupt_state_file(&p);
                return None;
            }
        };
        match serde_json::from_slice::<PersistedEnvShieldState>(&bytes) {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                backup_corrupt_state_file(&p);
                None
            }
        }
    }

    fn persist_topology(&self, st: &PersistedEnvShieldState) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(st)
            .map_err(|e| format!("序列化可信环境拓扑失败: {}", e))?;
        let dst = self.shield_dir.join("topology.json");
        atomic_write_synced(&dst, &raw, "保存可信环境拓扑失败")
    }

    fn load_sealed_secrets(shield_dir: &Path) -> Option<HashMap<String, String>> {
        let blob_path = shield_dir.join("node_secrets.lhsnap");
        if !blob_path.is_file() {
            return None;
        }
        let Ok(key) = load_or_create_shield_master_key(shield_dir) else {
            backup_corrupt_state_file(&blob_path);
            return None;
        };
        let Ok(sealed) = std::fs::read(&blob_path) else {
            backup_corrupt_state_file(&blob_path);
            return None;
        };
        let Ok(plain) = open_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &sealed) else {
            backup_corrupt_state_file(&blob_path);
            return None;
        };
        match serde_json::from_slice::<HashMap<String, String>>(&plain) {
            Ok(map) => Some(map),
            Err(_) => {
                backup_corrupt_state_file(&blob_path);
                None
            }
        }
    }

    fn persist_sealed_secrets(&self, map: &HashMap<String, String>) -> Result<(), String> {
        let key = load_or_create_shield_master_key(&self.shield_dir)?;
        let json_bytes =
            serde_json::to_vec(map).map_err(|e| format!("序列化加密凭据表失败: {}", e))?;
        let sealed =
            seal_account_snapshot_aes_gcm(&key, "env_shield_node_secrets", &json_bytes)?;
        let dst = self.shield_dir.join("node_secrets.lhsnap");
        atomic_write_synced(&dst, &sealed, "原子保存加密节点凭据失败")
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
                    ChannelGuardState::Protected { country, .. }
                        if country.trim().len() == 2 =>
                    {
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
    /// Matches strictly by account label and automatically creates a new independent `GeminiWeb` slot
    /// (with its own dedicated port in `17901..=17960`) for every new account instead of collapsing onto slot #1.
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
            // Auto-create an independent GeminiWeb slot for this new account (never fall back to slot #1!)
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

        let res = crate::webquota::session::verify_and_sanitize_slot_session_sync(
            payload,
            &mut st.slots[slot_idx],
            None,
            observed_tier,
        );
        let _ = self.persist_topology(&st);
        res
    }

    /// Saves a static residential/relay node or updates the inter-node `front -> landing` chain,
    /// validating cycle/dangling-hop/loopback/credential topology before persisting.
    /// Never overwrites existing per-slot `bound_node_id` assignments unless `req.slot_id` is explicitly specified.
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

        let action = req.action.as_deref().unwrap_or("bind_chain").trim();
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
                // Stage secret into a candidate map so validation failures NEVER pollute in-memory secrets!
                let mut candidate_secrets = secrets.clone();
                let secret_ref = req
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|pw| {
                        let sref = format!("sec_{}", node_id);
                        candidate_secrets.insert(sref.clone(), pw.to_string());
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
                    is_residential: req.is_residential.unwrap_or(true),
                    tls: req.tls,
                    sni: req
                        .sni
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    network: req
                        .network
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    ws_path: req
                        .ws_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    ws_host: req
                        .ws_host
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    flow: req
                        .flow
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    skip_cert_verify: req.skip_cert_verify,
                };
                let mut next_nodes = st.nodes.clone();
                next_nodes.push(candidate);
                // Validate topology via config_gen BEFORE mutating `st` or `secrets`
                let _ = config_gen::generate_mihomo_config_yaml(
                    19090,
                    "validate_only",
                    "Ethernet",
                    false,
                    &next_nodes,
                    &candidate_secrets,
                    &[],
                )?;
                st.nodes = next_nodes;
                *secrets = candidate_secrets;
                st.active_landing_node_id = Some(node_id.clone());
                if front_hop.is_some() {
                    st.active_front_node_id = front_hop;
                }
                if let Some(target_slot) = req.slot_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_slot) {
                        slot.bound_node_id = Some(node_id);
                    }
                }
                st.enabled = true;
            }
            "bind_chain" => {
                // Only update inter-node `dialer_proxy_id` and default chain selectors;
                // NEVER overwrite existing per-slot `bound_node_id` unless `req.slot_id` is explicitly provided!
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
            "import_subscription" => {
                return Err(AppError::Config(
                    "请通过异步订阅导入入口加载远程订阅或代理节点列表".into(),
                ));
            }
            other => {
                return Err(AppError::Config(format!(
                    "不支持的环境防护操作类型：{}",
                    other
                )));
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

        self.persist_topology(&st).map_err(AppError::Io)?;
        self.persist_sealed_secrets(&secrets).map_err(AppError::Io)?;
        drop(secrets);
        drop(st);

        Ok(self.snapshot(preferred_physical_iface))
    }

    fn import_parsed_nodes(
        &self,
        parsed: Vec<(ProxyNodeSpec, Option<String>)>,
        subscription_url_to_seal: Option<&str>,
        preferred_physical_iface: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        if parsed.is_empty() {
            return Err(AppError::Config(
                "未从订阅内容中识别到支持的节点（支持 Clash YAML、Base64 或 socks5/http/trojan/ss/vmess/vless 链接）"
                    .into(),
            ));
        }
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let mut secrets = self
            .node_secrets
            .write()
            .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;

        let mut next_nodes = st.nodes.clone();
        let mut next_secrets = secrets.clone();
        let mut first_imported_id: Option<String> = None;
        for (node, sec_opt) in parsed {
            if first_imported_id.is_none() {
                first_imported_id = Some(node.id.clone());
            }
            if let (Some(ref sref), Some(pw)) = (&node.secret_ref, sec_opt) {
                next_secrets.insert(sref.clone(), pw);
            }
            next_nodes.push(node);
        }
        if let Some(sub_u) = subscription_url_to_seal.map(str::trim).filter(|s| !s.is_empty()) {
            next_secrets.insert("sub_url_latest".to_string(), sub_u.to_string());
        }

        // Validate full topology before persisting
        let _ = config_gen::generate_mihomo_config_yaml(
            19090,
            "validate_only",
            "Ethernet",
            false,
            &next_nodes,
            &next_secrets,
            &[],
        )?;

        st.nodes = next_nodes;
        *secrets = next_secrets;
        if st.active_front_node_id.is_none() && st.nodes.len() >= 2 {
            if let Some(fid) = first_imported_id {
                if st.active_landing_node_id.as_deref() != Some(fid.as_str()) {
                    st.active_front_node_id = Some(fid);
                }
            }
        }
        st.enabled = true;

        self.persist_topology(&st).map_err(AppError::Io)?;
        self.persist_sealed_secrets(&secrets).map_err(AppError::Io)?;
        drop(secrets);
        drop(st);
        Ok(self.snapshot(preferred_physical_iface))
    }

    async fn launch_and_verify_channels(
        &self,
        preferred_physical_iface: Option<&str>,
        enable_tun: bool,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
        download_proxy_url: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let (nodes, secrets, slots_snapshot) = {
            let st = self
                .state
                .read()
                .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
            let sec = self
                .node_secrets
                .read()
                .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;
            (st.nodes.clone(), sec.clone(), st.slots.clone())
        };

        let listeners: Vec<ChannelListenerSpec> = slots_snapshot
            .iter()
            .map(|s| ChannelListenerSpec {
                channel_id: s.slot_id.clone(),
                local_port: s.dedicated_port,
                bound_node_id: s.bound_node_id.clone(),
                force_reject: false,
            })
            .collect();

        if !listeners.iter().any(|l| l.bound_node_id.is_some()) {
            self.watchdog.stop().await;
            return Err(AppError::Config(
                "请先给至少一个账号槽位选择节点后再启动通道".into(),
            ));
        }

        let ifaces = enumerate_host_network_interfaces();
        let active_names: Vec<String> = ifaces
            .iter()
            .filter(|(_, up, _)| *up)
            .map(|(n, _, _)| n.clone())
            .collect();
        ensure_no_active_tun_conflict(enable_tun, &active_names)?;
        let physical_iface = select_physical_outbound_iface(&ifaces, preferred_physical_iface)?;

        let effective_data_dir = data_dir
            .map(Path::to_path_buf)
            .or_else(|| self.shield_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.shield_dir.clone());
        let mihomo_path = mihomo_bin::ensure_mihomo_binary_in(
            exe_dir,
            &effective_data_dir,
            download_proxy_url,
        )
        .await?;

        let runtime_dir = self.shield_dir.join("runtime");
        let ctrl_port = self
            .watchdog
            .start_supervised_mihomo(
                &mihomo_path,
                &runtime_dir,
                &physical_iface,
                enable_tun,
                nodes.clone(),
                secrets,
                listeners,
            )
            .await?;

        // Wait up to 2s for mihomo's loopback controller port to accept TCP connections
        for _ in 0..25 {
            if tokio::net::TcpStream::connect(("127.0.0.1", ctrl_port))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }

        // Concurrently run 4-second Fail-Closed exit verification across bound slots
        let verify_futs = slots_snapshot.iter().filter_map(|slot| {
            let bound_id = slot.bound_node_id.as_ref()?;
            let bound_node = nodes.iter().find(|n| &n.id == bound_id);
            let expected_country = bound_node.and_then(|n| n.expected_country.clone());
            let lock_exit_ip = bound_node.map(|n| n.is_residential).unwrap_or(false);
            let wd = Arc::clone(&self.watchdog);
            let slot_id = slot.slot_id.clone();
            let local_port = slot.dedicated_port;
            Some(async move {
                let _ = wd
                    .verify_before_open_with_lock(
                        &slot_id,
                        local_port,
                        lock_exit_ip,
                        None,
                        expected_country.as_deref(),
                        EXIT_PROBE_URL_PRIMARY,
                    )
                    .await;
            })
        });
        futures_util::future::join_all(verify_futs).await;

        let snap = self.snapshot(preferred_physical_iface);
        if snap.protected_channels > 0 {
            self.watchdog
                .start_drift_monitor(
                    Duration::from_secs(45),
                    EXIT_PROBE_URL_PRIMARY.to_string(),
                )
                .await;
        }
        Ok(snap)
    }

    fn resolve_cli_home_for_slot(&self, slot_id: &str, platform: SlotPlatform) -> Result<PathBuf, AppError> {
        let sub = match platform {
            SlotPlatform::Claude => "claude",
            SlotPlatform::Codex => "codex",
            SlotPlatform::GeminiCli => "gemini",
            SlotPlatform::GeminiWeb => {
                return Err(AppError::Config(
                    "Gemini 网页额度槽位无本地 CLI 登录态，已拒绝执行 CLI 重置/恢复以防误伤 ~/.gemini 配置"
                        .into(),
                ));
            }
        };
        // R2-2: Always target the slot's isolated capsule CLI directory (matches launch_capsule_terminal),
        // NEVER touch the user's global ~/.claude, ~/.codex, or ~/.gemini directory.
        Ok(self.shield_dir.join("cli_homes").join(slot_id).join(sub))
    }

    /// Full serialized async entrypoint for `env_shield_save_node_or_chain`:
    /// - `"add_static_node"`: validates & persists encrypted residential node
    /// - `"import_subscription"`: fetches/parses subscription or proxy URIs and encrypts URL & credentials
    /// - `"bind_chain"`: updates inter-node `dialer_proxy_id` chain WITHOUT overwriting per-slot bindings
    /// - `"start_channels"`: launches/restarts supervised `mihomo` according to each slot's `bound_node_id`
    /// - `"stop_channels"`: stops supervised `mihomo` and drift patrol cleanly
    /// - `"delete_node"`: deletes node & sealed secret, unbinds affected slots (never silently rebinds), and restarts/stops mihomo
    /// - `"bind_slot_node"`: binds an individual slot to a chosen node (restarting channel if active)
    /// - `"unfreeze_slot"`: clears anti-mixup/downgrade freeze alert & resets tier/fingerprint
    /// - `"reset_cli_preserve_assets"`: backs up & resets CLI credential files (rejects GeminiWeb)
    /// - `"restore_cli_backup"`: restores latest encrypted CLI credential backup snapshot (rejects GeminiWeb)
    pub async fn apply_action(
        &self,
        req: SaveNodeChainReq,
        preferred_physical_iface: Option<&str>,
        enable_tun: bool,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
        download_proxy_url: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let _action_guard = self.action_lock.lock().await;
        let action = req
            .action
            .as_deref()
            .unwrap_or("bind_chain")
            .trim()
            .to_string();

        match action.as_str() {
            "add_static_node" => self.save_node_or_chain(req, preferred_physical_iface),

            "stop_channels" => {
                self.watchdog.stop().await;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.enabled = false;
                    self.persist_topology(&st).map_err(AppError::Io)?;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "delete_node" => {
                let target_id = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请先选择要删除的节点".into()))?
                    .to_string();
                let mut has_any_bound = false;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    let mut secrets = self
                        .node_secrets
                        .write()
                        .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;
                    let Some(pos) = st.nodes.iter().position(|n| n.id == target_id) else {
                        return Err(AppError::Config("未找到要删除的节点".into()));
                    };
                    let removed = st.nodes.remove(pos);
                    if let Some(sref) = removed.secret_ref {
                        secrets.remove(&sref);
                    }
                    for n in st.nodes.iter_mut() {
                        if n.dialer_proxy_id.as_deref() == Some(target_id.as_str()) {
                            n.dialer_proxy_id = None;
                        }
                    }
                    if st.active_front_node_id.as_deref() == Some(target_id.as_str()) {
                        st.active_front_node_id = None;
                    }
                    if st.active_landing_node_id.as_deref() == Some(target_id.as_str()) {
                        st.active_landing_node_id = None;
                    }
                    // NEVER silently rebind affected slots to another country/node! Set to None.
                    for slot in st.slots.iter_mut() {
                        if slot.bound_node_id.as_deref() == Some(target_id.as_str()) {
                            slot.bound_node_id = None;
                        }
                        if slot.bound_node_id.is_some() {
                            has_any_bound = true;
                        }
                    }
                    if !has_any_bound {
                        st.enabled = false;
                    }
                    self.persist_topology(&st).map_err(AppError::Io)?;
                    self.persist_sealed_secrets(&secrets).map_err(AppError::Io)?;
                }
                let mihomo_running = self.watchdog.has_active_process().await
                    || self
                        .watchdog
                        .all_channel_states()
                        .values()
                        .any(|s| !matches!(s, ChannelGuardState::Stopped));
                if mihomo_running {
                    if !has_any_bound {
                        self.watchdog.stop().await;
                    } else if self.watchdog.has_active_process().await {
                        return self
                            .launch_and_verify_channels(
                                preferred_physical_iface,
                                enable_tun,
                                exe_dir,
                                data_dir,
                                download_proxy_url,
                            )
                            .await;
                    } else {
                        self.watchdog.stop().await;
                    }
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "unfreeze_slot" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要解除冻结的账号槽位".into()))?;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) else {
                        return Err(AppError::Config(format!("未找到账号槽位：{}", sid)));
                    };
                    slot.active_alert = None;
                    slot.last_known_tier = ShieldTierGroup::Unknown;
                    slot.expected_account_fingerprint = None;
                    self.persist_topology(&st).map_err(AppError::Io)?;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "reset_cli_preserve_assets" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要安全重置登录态的账号槽位".into()))?;
                let platform = {
                    let st = self
                        .state
                        .read()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.slots
                        .iter()
                        .find(|s| s.slot_id == sid)
                        .map(|s| s.platform)
                        .ok_or_else(|| AppError::Config(format!("未找到账号槽位：{}", sid)))?
                };
                let cli_dir = self.resolve_cli_home_for_slot(sid, platform)?;
                if !cli_dir.is_dir() {
                    return Err(AppError::Config(
                        "该槽位的专属终端隔离目录尚未登录初始化，无需重置（不会改动电脑全局登录配置）"
                            .into(),
                    ));
                }
                let master_key =
                    load_or_create_shield_master_key(&self.shield_dir).map_err(AppError::Io)?;
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup_path = self
                    .shield_dir
                    .join("backups")
                    .join(format!("cli_reset_{}_{}.lhsnap", sid, ts));
                reset_cli_state_preserving_user_assets(&cli_dir, &backup_path, &master_key)
                    .map_err(AppError::Io)?;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) {
                        slot.active_alert = None;
                        slot.expected_account_fingerprint = None;
                    }
                    self.persist_topology(&st).map_err(AppError::Io)?;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "restore_cli_backup" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要恢复登录备份的账号槽位".into()))?;
                let platform = {
                    let st = self
                        .state
                        .read()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.slots
                        .iter()
                        .find(|s| s.slot_id == sid)
                        .map(|s| s.platform)
                        .ok_or_else(|| AppError::Config(format!("未找到账号槽位：{}", sid)))?
                };
                let cli_dir = self.resolve_cli_home_for_slot(sid, platform)?;
                let backups_dir = self.shield_dir.join("backups");
                let prefix = format!("cli_reset_{}_", sid);
                let mut candidates: Vec<PathBuf> = std::fs::read_dir(&backups_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".lhsnap"))
                    })
                    .collect();
                candidates.sort();
                let Some(latest_backup) = candidates.pop() else {
                    return Err(AppError::Config(
                        "未找到该槽位的可恢复加密备份快照".into(),
                    ));
                };
                let master_key =
                    load_or_create_shield_master_key(&self.shield_dir).map_err(AppError::Io)?;
                restore_cli_backup_snapshot(&cli_dir, &latest_backup, &master_key)
                    .map_err(AppError::Io)?;
                Ok(self.snapshot(preferred_physical_iface))
            }

            "import_subscription" => {
                let raw_input = req
                    .subscription_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请先粘贴订阅链接或代理节点链接".into()))?
                    .to_string();

                let (raw_body, url_to_seal) = if looks_like_remote_subscription_url(&raw_input) {
                    let body = fetch_subscription_text(&raw_input, download_proxy_url).await?;
                    (body, Some(raw_input))
                } else {
                    (raw_input, None)
                };

                let existing_names: HashSet<String> = self
                    .state
                    .read()
                    .map(|g| g.nodes.iter().map(|n| n.name.clone()).collect())
                    .unwrap_or_default();
                let parsed = parse_subscription_nodes(&raw_body, &existing_names);
                self.import_parsed_nodes(
                    parsed,
                    url_to_seal.as_deref(),
                    preferred_physical_iface,
                )
            }

            "bind_slot_node" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请选择要绑定节点的账号槽位".into()))?
                    .to_string();
                let node_id = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    if let Some(ref nid) = node_id {
                        if !st.nodes.iter().any(|n| &n.id == nid) {
                            return Err(AppError::Config("所选节点不存在".into()));
                        }
                    }
                    let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) else {
                        return Err(AppError::Config(format!("未找到账号槽位：{}", sid)));
                    };
                    slot.bound_node_id = node_id;
                    self.persist_topology(&st).map_err(AppError::Io)?;
                }
                let was_running = self.watchdog.has_active_process().await
                    || self
                        .watchdog
                        .all_channel_states()
                        .values()
                        .any(|s| !matches!(s, ChannelGuardState::Stopped));
                if was_running {
                    let has_bound = self
                        .state
                        .read()
                        .map(|st| st.slots.iter().any(|s| s.bound_node_id.is_some()))
                        .unwrap_or(false);
                    if !has_bound {
                        self.watchdog.stop().await;
                        return Ok(self.snapshot(preferred_physical_iface));
                    }
                    return self
                        .launch_and_verify_channels(
                            preferred_physical_iface,
                            enable_tun,
                            exe_dir,
                            data_dir,
                            download_proxy_url,
                        )
                        .await;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "bind_chain" => {
                let snap = self.save_node_or_chain(req, preferred_physical_iface)?;
                // Only hot-restart mihomo if channels are already running; NEVER overwrite slot bindings!
                if self.watchdog.has_active_process().await {
                    return self
                        .launch_and_verify_channels(
                            preferred_physical_iface,
                            enable_tun,
                            exe_dir,
                            data_dir,
                            download_proxy_url,
                        )
                        .await;
                }
                Ok(snap)
            }

            "start_channels" => {
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    let any_bound = st.slots.iter().any(|s| s.bound_node_id.is_some());
                    if !any_bound {
                        if let Some(land_id) = req
                            .landing_node_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if !st.nodes.iter().any(|n| n.id == land_id) {
                                return Err(AppError::Config("所选落地节点不存在".into()));
                            }
                            if let Some(target_sid) =
                                req.slot_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                            {
                                if let Some(slot) =
                                    st.slots.iter_mut().find(|s| s.slot_id == target_sid)
                                {
                                    slot.bound_node_id = Some(land_id.to_string());
                                }
                            } else if let Some(first_slot) = st.slots.first_mut() {
                                // Only when ALL slots are empty, bind the first slot so one-account-one-IP is preserved
                                first_slot.bound_node_id = Some(land_id.to_string());
                            }
                        } else {
                            return Err(AppError::Config(
                                "请先给至少一个账号槽位选择节点后再启动通道".into(),
                            ));
                        }
                    }
                    st.enabled = true;
                    self.persist_topology(&st).map_err(AppError::Io)?;
                }
                self.launch_and_verify_channels(
                    preferred_physical_iface,
                    enable_tun,
                    exe_dir,
                    data_dir,
                    download_proxy_url,
                )
                .await
            }

            other => Err(AppError::Config(format!(
                "不支持的环境防护操作类型：{}",
                other
            ))),
        }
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
        // Priority 1: Observed real exit country from watchdog Protected state (M12)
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

    #[test]
    fn parse_subscription_nodes_handles_yaml_base64_and_plaintext_uris() {
        let empty = HashSet::new();
        // 1. Clash/Mihomo YAML subscription (block + inline + unsupported type skipped)
        let yaml = r#"
proxies:
  - name: "日本东京高速"
    type: trojan
    server: jp.example.com
    port: 443
    password: "tr_secret_pw"
  - { name: "美国洛杉矶住宅", type: socks5, server: 198.51.100.12, port: 10808, username: "u1", password: "s5_secret_pw" }
  - { name: "SkipUnsupported", type: hysteria2, server: h2.example.com, port: 443 }
"#;
        let yaml_nodes = parse_subscription_nodes(yaml, &empty);
        assert_eq!(yaml_nodes.len(), 2);
        assert_eq!(yaml_nodes[0].0.protocol, "trojan");
        assert_eq!(yaml_nodes[0].0.expected_country.as_deref(), Some("JP"));
        assert_eq!(yaml_nodes[0].1.as_deref(), Some("tr_secret_pw"));
        assert_eq!(yaml_nodes[1].0.protocol, "socks5");
        assert_eq!(yaml_nodes[1].0.expected_country.as_deref(), Some("US"));
        assert_eq!(yaml_nodes[1].1.as_deref(), Some("s5_secret_pw"));

        // 2. Base64-encoded URI list
        let vmess_json = r#"{"ps":"新加坡中转","add":"sg.example.com","port":8443,"id":"11111111-2222-3333-4444-555555555555"}"#;
        let vmess_uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );
        let ss_cred = base64::engine::general_purpose::STANDARD.encode("aes-256-gcm:ss_pw_123");
        let plain_list = format!(
            "socks5://alice:bobpw@203.0.113.5:1080#US-Home\n{}\nss://{}@kr.example.com:8388#韩国首尔\n",
            vmess_uri, ss_cred
        );
        let b64_sub = base64::engine::general_purpose::STANDARD.encode(&plain_list);
        let b64_nodes = parse_subscription_nodes(&b64_sub, &empty);
        assert_eq!(b64_nodes.len(), 3);
        assert_eq!(b64_nodes[0].0.expected_country.as_deref(), Some("US"));
        assert_eq!(b64_nodes[0].1.as_deref(), Some("bobpw"));
        assert_eq!(b64_nodes[1].0.protocol, "vmess");
        assert_eq!(b64_nodes[1].0.expected_country.as_deref(), Some("SG"));
        assert_eq!(b64_nodes[2].0.protocol, "ss");
        assert_eq!(b64_nodes[2].0.expected_country.as_deref(), Some("KR"));
    }

    #[tokio::test]
    async fn apply_action_import_subscription_fetches_encrypts_and_rejects_empty_body() {
        use axum::{routing::get, Router};

        let app = Router::new()
            .route(
                "/sub",
                get(|| async {
                    "proxies:\n  - { name: \"日本高速前置\", type: trojan, server: jp-relay.example.com, port: 443, password: \"SUB_TOP_SECRET_888\" }\n"
                }),
            )
            .route("/empty", get(|| async { "not a valid subscription" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let shield_dir = tmp.path().join("env_shield");
        let mgr = EnvShieldManager::new(shield_dir.clone());

        // Empty/invalid subscription must error and NOT corrupt state
        let err = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("import_subscription".into()),
                    subscription_url: Some(format!("http://{}/empty", addr)),
                    ..Default::default()
                },
                None,
                false,
                None,
                Some(tmp.path()),
                None,
            )
            .await
            .expect_err("invalid subscription must return error");
        assert!(err.to_string().contains("未从订阅内容中识别到支持的节点"));

        // Valid remote subscription imports cleanly and seals both URL and node password
        let sub_url = format!("http://{}/sub?token=MY_PRIVATE_SUB_TOKEN", addr);
        let snap = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("import_subscription".into()),
                    subscription_url: Some(sub_url.clone()),
                    ..Default::default()
                },
                None,
                false,
                None,
                Some(tmp.path()),
                None,
            )
            .await
            .expect("valid remote subscription must import");
        assert_eq!(snap.nodes.len(), 1);
        assert_eq!(snap.nodes[0].name, "日本高速前置");
        assert_eq!(snap.nodes[0].expected_country.as_deref(), Some("JP"));

        let snap_json = serde_json::to_string(&snap).unwrap();
        assert!(!snap_json.contains("SUB_TOP_SECRET_888"));
        assert!(!snap_json.contains("MY_PRIVATE_SUB_TOKEN"));
        let topo_disk = std::fs::read_to_string(shield_dir.join("topology.json")).unwrap();
        assert!(!topo_disk.contains("SUB_TOP_SECRET_888"));
        assert!(!topo_disk.contains("MY_PRIVATE_SUB_TOKEN"));
        let sealed_disk = std::fs::read(shield_dir.join("node_secrets.lhsnap")).unwrap();
        assert!(!sealed_disk
            .windows("SUB_TOP_SECRET_888".len())
            .any(|w| w == b"SUB_TOP_SECRET_888"));

        srv.abort();
    }

    #[tokio::test]
    async fn bind_chain_preserves_per_slot_bindings_unknown_action_errors_and_delete_unbinds() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = EnvShieldManager::new(tmp.path().join("env_shield"));

        // Starter slots must all initialize with ShieldTierGroup::Unknown (B3)
        let init_snap = mgr.snapshot(None);
        assert!(init_snap
            .slots
            .iter()
            .all(|s| s.last_known_tier == ShieldTierGroup::Unknown));

        // Add node A (US) and node B (JP)
        let s1 = mgr
            .save_node_or_chain(
                SaveNodeChainReq {
                    action: Some("add_static_node".into()),
                    node_name: Some("US-Res-A".into()),
                    protocol: Some("socks5".into()),
                    server: Some("203.0.113.11".into()),
                    port: Some(1080),
                    expected_country: Some("US".into()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let node_a = s1.nodes[0].id.clone();
        let s2 = mgr
            .save_node_or_chain(
                SaveNodeChainReq {
                    action: Some("add_static_node".into()),
                    node_name: Some("JP-Res-B".into()),
                    protocol: Some("socks5".into()),
                    server: Some("203.0.113.22".into()),
                    port: Some(1080),
                    expected_country: Some("JP".into()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let node_b = s2.nodes[1].id.clone();

        // Bind claude_primary -> node_a, codex_primary -> node_b
        mgr.apply_action(
            SaveNodeChainReq {
                action: Some("bind_slot_node".into()),
                slot_id: Some("claude_primary".into()),
                landing_node_id: Some(node_a.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        mgr.apply_action(
            SaveNodeChainReq {
                action: Some("bind_slot_node".into()),
                slot_id: Some("codex_primary".into()),
                landing_node_id: Some(node_b.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        // B2: bind_chain (node_a -> node_b) WITHOUT slot_id MUST NOT overwrite claude_primary or codex_primary!
        let chained = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("bind_chain".into()),
                    front_node_id: Some(node_a.clone()),
                    landing_node_id: Some(node_b.clone()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            chained
                .slots
                .iter()
                .find(|s| s.slot_id == "claude_primary")
                .unwrap()
                .bound_node_id
                .as_deref(),
            Some(node_a.as_str())
        );
        assert_eq!(
            chained
                .slots
                .iter()
                .find(|s| s.slot_id == "codex_primary")
                .unwrap()
                .bound_node_id
                .as_deref(),
            Some(node_b.as_str())
        );
        assert_eq!(
            chained
                .nodes
                .iter()
                .find(|n| n.id == node_b)
                .unwrap()
                .dialer_proxy_id
                .as_deref(),
            Some(node_a.as_str())
        );

        // M8: unknown action MUST return explicit error
        let unk_err = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("totally_unknown_action".into()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .expect_err("unknown action must error");
        assert!(unk_err.to_string().contains("不支持的环境防护操作类型"));

        // M2: delete_node(node_b) MUST set codex_primary.bound_node_id = None (NEVER silently rebind to node_a!)
        let after_del = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("delete_node".into()),
                    landing_node_id: Some(node_b.clone()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            after_del
                .slots
                .iter()
                .find(|s| s.slot_id == "codex_primary")
                .unwrap()
                .bound_node_id,
            None
        );

        // B1: reset_cli_preserve_assets and restore_cli_backup MUST reject GeminiWeb
        let gw_err = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("reset_cli_preserve_assets".into()),
                    slot_id: Some("gemini_wq_1".into()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .expect_err("GeminiWeb reset must be rejected");
        assert!(gw_err.to_string().contains("Gemini 网页额度槽位"));
    }

    #[tokio::test]
    async fn start_channels_errors_when_all_slots_unbound_and_multi_account_auto_creates_slots() {
        let tmp = tempfile::tempdir().unwrap();
        let shield_dir = tmp.path().join("env_shield");
        let mgr = EnvShieldManager::new(shield_dir.clone());

        // M8: start_channels with zero bound slots returns explicit error
        let err = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("start_channels".into()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .expect_err("start_channels with no bound slot must fail");
        assert!(err.to_string().contains("请先给至少一个账号槽位选择节点"));

        // B3: multi-account GeminiWeb sync auto-creates independent slots instead of collapsing onto slot #1!
        let mk_payload = |authuser: u32, label: &str| crate::webquota::session::WebQuotaSessionPayload {
            authuser,
            label: label.to_string(),
            account_id: None,
            cookies: vec![crate::webquota::session::SessionCookie {
                name: "__Secure-1PSID".to_string(),
                value: format!("psid_{}", authuser),
                domain: ".google.com".to_string(),
                path: "/".to_string(),
            }],
        };
        assert!(mgr
            .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Ultra)
            .is_ok());
        assert!(mgr
            .verify_gemini_web_session_sync(mk_payload(1, "bob@gmail.com"), ShieldTierGroup::Free)
            .is_ok());

        let snap = mgr.snapshot(None);
        let alice = snap.slots.iter().find(|s| s.label == "alice@gmail.com").unwrap();
        let bob = snap.slots.iter().find(|s| s.label == "bob@gmail.com").unwrap();
        assert_ne!(alice.slot_id, bob.slot_id);
        assert_ne!(alice.dedicated_port, bob.dedicated_port);
        assert!(alice.active_alert.is_none());
        assert!(bob.active_alert.is_none());

        // B3: Ultra -> Free freezes alice, then unfreeze_slot resets tier to Unknown so Free sync succeeds!
        let freeze_err = mgr
            .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Free)
            .expect_err("Ultra -> Free must freeze");
        assert!(freeze_err.contains("已冻结覆盖"));

        mgr.apply_action(
            SaveNodeChainReq {
                action: Some("unfreeze_slot".into()),
                slot_id: Some(alice.slot_id.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let after_unfreeze = mgr.snapshot(None);
        let alice_unfrozen = after_unfreeze
            .slots
            .iter()
            .find(|s| s.slot_id == alice.slot_id)
            .unwrap();
        assert_eq!(alice_unfrozen.last_known_tier, ShieldTierGroup::Unknown);
        assert!(alice_unfrozen.active_alert.is_none());
        // Now Free sync succeeds instead of looping forever!
        assert!(mgr
            .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Free)
            .is_ok());
    }

    #[test]
    fn country_inference_word_boundaries_and_corrupt_state_backup() {
        // M12: word-boundary inference prevents Ukraine->UK, Seaside->SEA, France->FRA
        assert_eq!(infer_country_code_from_name("Ukraine-Node-01"), None);
        assert_eq!(infer_country_code_from_name("Seaside-Tunnel"), None);
        assert_eq!(infer_country_code_from_name("France-Paris-01").as_deref(), Some("FR"));
        assert_eq!(infer_country_code_from_name("UK-London-02").as_deref(), Some("GB"));
        assert_eq!(infer_country_code_from_name("US-SEA-03").as_deref(), Some("US"));
        assert_eq!(infer_country_code_from_name("DE-FRA-04").as_deref(), Some("DE"));

        // M9: corrupt topology.json & node_secrets.lhsnap are backed up to .corrupt.<ts>.bak instead of silently wiped
        let tmp = tempfile::tempdir().unwrap();
        let shield_dir = tmp.path().join("env_shield");
        std::fs::create_dir_all(&shield_dir).unwrap();
        std::fs::write(shield_dir.join("topology.json"), b"{invalid json!!!").unwrap();
        std::fs::write(shield_dir.join("node_secrets.lhsnap"), b"corrupt_blob").unwrap();

        let _mgr = EnvShieldManager::new(shield_dir.clone());
        let entries: Vec<String> = std::fs::read_dir(&shield_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            entries
                .iter()
                .any(|n| n.starts_with("topology.json.corrupt.") && n.ends_with(".bak")),
            "corrupt topology.json must be backed up, got: {:?}",
            entries
        );
        assert!(
            entries
                .iter()
                .any(|n| n.starts_with("node_secrets.lhsnap.corrupt.") && n.ends_with(".bak")),
            "corrupt node_secrets.lhsnap must be backed up, got: {:?}",
            entries
        );

        // M5: subscription parsing extracts TLS/SNI/WS/flow/skip-cert-verify & skips missing-credential nodes
        let empty = HashSet::new();
        let uri_list = concat!(
            "vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=tls&sni=sni.example.com&type=ws&path=%2Fws&host=h.example.com&flow=xtls-rprx-vision&allowInsecure=1#US-VLESS\n",
            "vless://no-uuid.example.com:443#BrokenVLESS\n",
            "trojan://tr_pw_99@tr.example.com:443?sni=tr.sni.net#JP-Trojan\n"
        );
        let parsed = parse_subscription_nodes(uri_list, &empty);
        assert_eq!(parsed.len(), 2, "broken vless without uuid must be skipped");
        assert_eq!(parsed[0].0.tls, Some(true));
        assert_eq!(parsed[0].0.sni.as_deref(), Some("sni.example.com"));
        assert_eq!(parsed[0].0.network.as_deref(), Some("ws"));
        assert_eq!(parsed[0].0.ws_path.as_deref(), Some("/ws"));
        assert_eq!(parsed[0].0.ws_host.as_deref(), Some("h.example.com"));
        assert_eq!(parsed[0].0.flow.as_deref(), Some("xtls-rprx-vision"));
        assert_eq!(parsed[0].0.skip_cert_verify, Some(true));
        assert_eq!(parsed[1].0.sni.as_deref(), Some("tr.sni.net"));
    }

    #[tokio::test]
    async fn r2_2_cli_reset_and_restore_target_slot_isolated_home_only() {
        let tmp = tempfile::tempdir().unwrap();
        let shield_dir = tmp.path().join("env_shield");
        let mgr = EnvShieldManager::new(shield_dir.clone());

        // Uninitialized slot isolated home returns honest error (never touches global ~/.claude)
        let init_err = mgr
            .apply_action(
                SaveNodeChainReq {
                    action: Some("reset_cli_preserve_assets".into()),
                    slot_id: Some("claude_primary".into()),
                    ..Default::default()
                },
                None,
                false,
                None,
                None,
                None,
            )
            .await
            .expect_err("uninitialized slot cli_home must not touch global ~/.claude");
        assert!(init_err.to_string().contains("专属终端隔离目录尚未登录初始化"));

        // Seed isolated slot CLI home with credentials + user assets
        let slot_claude_dir = shield_dir.join("cli_homes").join("claude_primary").join("claude");
        std::fs::create_dir_all(slot_claude_dir.join("projects")).unwrap();
        std::fs::write(slot_claude_dir.join(".credentials.json"), br#"{"token":"sec123"}"#).unwrap();
        std::fs::write(slot_claude_dir.join("CLAUDE.md"), b"# My rules").unwrap();
        std::fs::write(slot_claude_dir.join("projects").join("chat.jsonl"), b"{}").unwrap();

        mgr.apply_action(
            SaveNodeChainReq {
                action: Some("reset_cli_preserve_assets".into()),
                slot_id: Some("claude_primary".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect("isolated slot reset must succeed");

        assert!(!slot_claude_dir.join(".credentials.json").exists());
        assert!(slot_claude_dir.join("CLAUDE.md").exists());
        assert!(slot_claude_dir.join("projects").join("chat.jsonl").exists());

        // Restore backup recovers credentials into the exact same isolated slot CLI home
        mgr.apply_action(
            SaveNodeChainReq {
                action: Some("restore_cli_backup".into()),
                slot_id: Some("claude_primary".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect("isolated slot restore must succeed");
        assert_eq!(
            std::fs::read_to_string(slot_claude_dir.join(".credentials.json")).unwrap(),
            r#"{"token":"sec123"}"#
        );
    }
}
