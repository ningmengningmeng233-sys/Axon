pub mod capsule;
pub mod config_gen;
pub mod diagnostic;
pub mod meta_scrub;
pub mod mihomo_bin;
pub mod net_iface;
pub mod slots;
pub mod watchdog;

use crate::AppError;
use base64::Engine as _;
use capsule::{
    capsule_for_country, launch_isolated_chromium_capsule, launch_isolated_terminal_capsule,
};
use config_gen::{ensure_no_active_tun_conflict, ChannelListenerSpec, ProxyNodeSpec};
use diagnostic::{run_host_env_diagnostic, EnvCheckItem};
use net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use serde::{Deserialize, Serialize};
use slots::{
    allocate_dedicated_slot_port, load_or_create_shield_master_key, open_account_snapshot_aes_gcm,
    seal_account_snapshot_aes_gcm, AccountSlot, ShieldTierGroup, SlotPlatform, SlotSyncAlert,
};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use watchdog::{ChannelGuardState, EnvShieldWatchdog};

const MAX_SUBSCRIPTION_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMPORTED_SUB_NODES: usize = 120;
const EXIT_PROBE_URL_PRIMARY: &str = "https://www.cloudflare.com/cdn-cgi/trace";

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

fn infer_country_code_from_name(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    let rules: &[(&[&str], &str)] = &[
        (&["美国", "美西", "美东", "洛杉矶", "硅谷", "纽约", "西雅图", "圣何塞", "USA", "UNITED STATES", "LAX", "SJC", "SEA", "NYC", "🇺🇸"], "US"),
        (&["日本", "东京", "大阪", "JAPAN", "TOKYO", "OSAKA", "TYO", "🇯🇵"], "JP"),
        (&["新加坡", "狮城", "SINGAPORE", "SGP", "🇸🇬"], "SG"),
        (&["英国", "伦敦", "UK", "UNITED KINGDOM", "LONDON", "🇬🇧"], "GB"),
        (&["德国", "法兰克福", "GERMANY", "FRANKFURT", "FRA", "🇩🇪"], "DE"),
        (&["韩国", "首尔", "KOREA", "SEOUL", "🇰🇷"], "KR"),
        (&["台湾", "台北", "TAIWAN", "TAIPEI", "🇹🇼"], "TW"),
        (&["加拿大", "多伦多", "温哥华", "CANADA", "🇨🇦"], "CA"),
        (&["澳大利亚", "悉尼", "AUSTRALIA", "SYDNEY", "🇦🇺"], "AU"),
        (&["荷兰", "阿姆斯特丹", "NETHERLANDS", "🇳🇱"], "NL"),
        (&["法国", "巴黎", "FRANCE", "PARIS", "🇫🇷"], "FR"),
    ];
    for (needles, cc) in rules {
        if needles.iter().any(|n| name.contains(n) || upper.contains(n)) {
            return Some((*cc).to_string());
        }
    }
    for token in upper.split(|c: char| !c.is_ascii_alphanumeric()) {
        if matches!(token, "US" | "JP" | "SG" | "GB" | "DE" | "KR" | "TW" | "CA" | "AU" | "NL" | "FR") {
            return Some(token.to_string());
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
            .filter(|s| !s.is_empty());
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
        let secret_ref = uuid_str.as_ref().map(|_| format!("sec_{}", id));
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
            },
            uuid_str,
        ));
    }

    let body_no_query = body_no_frag.split('?').next().unwrap_or(body_no_frag).trim();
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
        "trojan" | "vless" => (
            None,
            userinfo_opt
                .map(percent_decode)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        ),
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
    let raw_name = kv
        .get("name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}-{}:{}", proto.to_ascii_uppercase(), server, port));
    let name = sanitize_node_name(&raw_name, &format!("{}-{}", proto, server), seen_names);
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
                    "name" | "type" | "server" | "port" | "username" | "password" | "uuid" | "cipher"
                ) && !val.is_empty()
                {
                    kv.insert(key, val);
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
    let resp = match primary.get(url).send().await {
        Ok(r) => r,
        Err(first_err) if proxy_url.is_some() => {
            let direct = build_client(None)?;
            direct
                .get(url)
                .send()
                .await
                .map_err(|_| AppError::Io(format!("拉取订阅链接失败，请检查网络或代理：{}", first_err)))?
        }
        Err(e) => {
            return Err(AppError::Io(format!("拉取订阅链接失败，请检查网络或代理：{}", e)));
        }
    };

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
            "import_subscription" => {
                return Err(AppError::Config(
                    "请通过异步订阅导入入口加载远程订阅或代理节点列表".into(),
                ));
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
                    } else {
                        for slot in st.slots.iter_mut() {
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

    /// Full async entrypoint for `env_shield_save_node_or_chain`:
    /// - `"add_static_node"`: validates & persists encrypted residential node
    /// - `"import_subscription"`: fetches/parses subscription or proxy URIs and encrypts URL & credentials
    /// - `"bind_chain"` (default): persists chain, ensures verified `mihomo v1.19.33`, launches supervised
    ///   listeners on dedicated slot ports (`17901..`), and runs 4s pre-open Fail-Closed exit verification.
    pub async fn apply_action(
        &self,
        req: SaveNodeChainReq,
        preferred_physical_iface: Option<&str>,
        enable_tun: bool,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
        download_proxy_url: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let action = req.action.as_deref().unwrap_or("bind_chain").trim().to_string();
        if action == "add_static_node" {
            return self.save_node_or_chain(req, preferred_physical_iface);
        }

        if action == "import_subscription" {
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
            return self.import_parsed_nodes(
                parsed,
                url_to_seal.as_deref(),
                preferred_physical_iface,
            );
        }

        // Default: bind_chain -> persist topology, then start supervised mihomo + 4s pre-open verification
        let _saved = self.save_node_or_chain(req, preferred_physical_iface)?;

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
            return Ok(self.snapshot(preferred_physical_iface));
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
            let expected_country = nodes
                .iter()
                .find(|n| &n.id == bound_id)
                .and_then(|n| n.expected_country.clone());
            let wd = Arc::clone(&self.watchdog);
            let slot_id = slot.slot_id.clone();
            let local_port = slot.dedicated_port;
            Some(async move {
                let _ = wd
                    .verify_before_open(
                        &slot_id,
                        local_port,
                        None,
                        expected_country.as_deref(),
                        EXIT_PROBE_URL_PRIMARY,
                    )
                    .await;
            })
        });
        futures_util::future::join_all(verify_futs).await;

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
}
