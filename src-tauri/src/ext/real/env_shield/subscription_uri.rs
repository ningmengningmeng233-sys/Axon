use super::config_gen::ProxyNodeSpec;
use super::subscription::{
    decode_base64_lenient, infer_country_code_from_name, parse_bool_str, parse_query_params,
    percent_decode, sanitize_node_name, split_host_port,
};
use std::collections::{HashMap, HashSet};

pub(super) fn parse_single_proxy_uri(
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
        return parse_vmess_uri(body_no_frag, frag_opt, seen_names);
    }

    let (body_no_query, query_params) = match body_no_frag.split_once('?') {
        Some((b, q)) => (b.trim(), parse_query_params(q)),
        None => (body_no_frag, HashMap::new()),
    };
    let authority = body_no_query
        .split('/')
        .next()
        .unwrap_or(body_no_query)
        .trim();

    if scheme == "ss" || scheme == "shadowsocks" {
        return parse_ss_uri(authority, frag_opt, seen_names);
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

fn parse_vmess_uri(
    body_no_frag: &str,
    frag_opt: Option<String>,
    seen_names: &mut HashSet<String>,
) -> Option<(ProxyNodeSpec, Option<String>)> {
    let decoded = decode_base64_lenient(body_no_frag)?;
    let val: serde_json::Value = serde_json::from_str(&decoded).ok()?;
    let server = val.get("add").and_then(|v| v.as_str())?.trim().to_string();
    let port = val.get("port").and_then(|v| {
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
    let tls = val
        .get("tls")
        .and_then(|v| v.as_bool().or_else(|| v.as_str().and_then(parse_bool_str)));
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
        .and_then(|v| v.as_bool().or_else(|| v.as_str().and_then(parse_bool_str)));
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
    Some((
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
    ))
}

fn parse_ss_uri(
    authority: &str,
    frag_opt: Option<String>,
    seen_names: &mut HashSet<String>,
) -> Option<(ProxyNodeSpec, Option<String>)> {
    let (cipher, pass, server, port) =
        if let Some((userinfo, hostport)) = authority.rsplit_once('@') {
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
    Some((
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
    ))
}
