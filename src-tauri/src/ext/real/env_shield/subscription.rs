use super::config_gen::ProxyNodeSpec;
use super::subscription_uri::parse_single_proxy_uri;
use crate::AppError;
use base64::Engine as _;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const MAX_SUBSCRIPTION_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMPORTED_SUB_NODES: usize = 120;

pub(super) fn percent_decode(raw: &str) -> String {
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

pub(super) fn decode_base64_lenient(raw: &str) -> Option<String> {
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
        (
            &[
                "美国",
                "美西",
                "美东",
                "洛杉矶",
                "硅谷",
                "纽约",
                "西雅图",
                "圣何塞",
                "UNITED STATES",
                "LOS ANGELES",
                "SEATTLE",
                "NEW YORK",
                "SAN JOSE",
                "🇺🇸",
            ],
            "US",
        ),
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

pub(super) fn split_host_port(hostport: &str) -> Option<(String, u16)> {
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

pub(super) fn sanitize_node_name(
    raw: &str,
    fallback: &str,
    seen_names: &mut HashSet<String>,
) -> String {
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

pub(super) fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "tls" => Some(true),
        "false" | "0" | "no" | "none" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_query_params(query: &str) -> HashMap<String, String> {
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

fn unquote_yaml_scalar(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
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
    let skip_cert_verify = kv.get("skip-cert-verify").and_then(|v| parse_bool_str(v));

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

    if trimmed
        .lines()
        .any(|l| l.trim() == "proxies:" || l.trim().starts_with("proxies:"))
    {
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
        if decoded
            .lines()
            .any(|l| l.trim() == "proxies:" || l.trim().starts_with("proxies:"))
        {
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

pub(super) fn looks_like_remote_subscription_url(input: &str) -> bool {
    let t = input.trim();
    if t.contains('\n') || t.contains('\r') {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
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

pub(super) async fn fetch_subscription_text(
    url: &str,
    proxy_url: Option<&str>,
) -> Result<String, AppError> {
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
        return Err(AppError::Config(
            "订阅文件体积超过 2 MB 上限，已拒绝加载".into(),
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
