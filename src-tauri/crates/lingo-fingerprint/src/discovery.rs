use crate::{
    extract_host_hint, host_without_port, is_local_host, is_placeholder_local_key, mask_secret,
    normalize_url_key, protocol_for_url, sort_models_priority, summarize_route, url_port,
    DiscoveredEndpoint, ResolvedEndpointSecret,
};
use lingo_core::zcode_discovery::discover_zcode_connection;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn make_endpoint(
    id: String,
    label: String,
    protocol: &str,
    base_url: String,
    model_hint: String,
    has_key: bool,
    key_masked: String,
    source_label: &str,
    available_models: Vec<String>,
    is_local: bool,
    auth_header_mode: &str,
    app_id: &str,
    app_name: &str,
    agent_display_name: String,
    bound_agent: String,
    active_model_hint: Option<String>,
    raw_key: String,
) -> ResolvedEndpointSecret {
    ResolvedEndpointSecret {
        info: DiscoveredEndpoint {
            id,
            label,
            protocol: protocol.to_string(),
            route_summary: summarize_route(&base_url, is_local),
            base_url,
            model_hint,
            has_key,
            key_masked,
            source_label: source_label.to_string(),
            available_models,
            is_local,
            auth_header_mode: auth_header_mode.to_string(),
            app_id: app_id.to_string(),
            app_name: app_name.to_string(),
            agent_display_name,
            bound_agents: if bound_agent.is_empty() { Vec::new() } else { vec![bound_agent] },
            active_model_hint,
            local_reachable: None,
            health_status: "unknown".into(),
            health_reason: None,
        },
        raw_key,
    }
}

#[inline(never)]
fn push_env_endpoint(
    out: &mut Vec<ResolvedEndpointSecret>,
    id: &str,
    label_prefix: &str,
    protocol: &str,
    base: String,
    model_hint: &str,
    auth_header_mode: &str,
    env_key_name: &str,
    key: &str,
) {
    let is_local = is_local_host(&base);
    let key_masked = if is_local && is_placeholder_local_key(key) {
        String::new()
    } else {
        mask_secret(key)
    };
    let label = format!("{} ({})", label_prefix, extract_host_hint(&base));
    push_unique_endpoint(
        out,
        make_endpoint(
            id.into(),
            label,
            protocol,
            base,
            model_hint.into(),
            true,
            key_masked,
            "系统环境变量",
            Vec::new(),
            is_local,
            auth_header_mode,
            "env",
            "系统环境变量",
            env_key_name.into(),
            "环境变量注入通道".into(),
            None,
            key.trim().to_string(),
        ),
    );
}

const ZCODE_ROLE_NAMES: &[(&str, &str)] = &[
    ("Explore", "探索助手"),
    ("general-purpose", "通用助手"),
    ("Plan", "规划助手"),
    ("Code", "编码助手"),
    ("Coder", "编码助手"),
];

fn zcode_role_label(agent_id: &str) -> String {
    ZCODE_ROLE_NAMES
        .iter()
        .find(|(en, _)| en.eq_ignore_ascii_case(agent_id))
        .map(|(_, zh)| (*zh).to_string())
        .unwrap_or_else(|| agent_id.to_string())
}

/// Parses ZCode `agents-state.json` role bindings, aggregating by `providerId`.
/// Returns `providerId -> (bound_labels, first_model_id)`.
pub(crate) fn parse_zcode_agent_bindings(
    raw_json: &str,
) -> HashMap<String, (Vec<String>, Option<String>)> {
    let mut out: HashMap<String, (Vec<String>, Option<String>)> = HashMap::new();
    let Ok(v) = serde_json::from_slice::<Value>(raw_json.as_bytes()) else {
        return out;
    };
    let sections = ["builtInModelSelectionOverrides", "pluginAgentModelSelectionOverrides"];
    for section in sections {
        let Some(map) = v.get(section).and_then(|m| m.as_object()) else {
            continue;
        };
        for (agent_id, sel) in map {
            let Some(provider_id) = sel
                .get("providerId")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let model_id = sel
                .get("modelId")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let role = zcode_role_label(agent_id);
            let label = match &model_id {
                Some(m) => format!("{} → {}", role, m),
                None => role,
            };
            let entry = out.entry(provider_id).or_insert_with(|| (Vec::new(), None));
            if !entry.0.contains(&label) {
                entry.0.push(label);
            }
            if entry.1.is_none() {
                entry.1 = model_id;
            }
        }
    }
    out
}

/// Milliseconds-scale TCP reachability probe for a local endpoint's host:port.
fn probe_local_tcp_reachable(base_url: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let host = host_without_port(base_url);
    let host = match host.as_str() {
        "localhost" | "::1" | "0.0.0.0" => "127.0.0.1".to_string(),
        _ => host,
    };
    let port = url_port(base_url).unwrap_or_else(|| {
        if base_url.trim().to_ascii_lowercase().starts_with("https://") {
            443
        } else {
            80
        }
    });
    let addr_str = format!("{}:{}", host, port);
    let Ok(mut addrs) = addr_str.to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

/// A `sk-` style relay key is orphaned for Gemini when no custom base URL is set
/// (only genuine Google `AIza...` keys can talk to the official endpoint).
pub(crate) fn is_orphan_gemini_sk_key(key: &str, custom_base: Option<&str>) -> bool {
    if custom_base.map(|b| !b.trim().is_empty()).unwrap_or(false) {
        return false;
    }
    let k = key.trim();
    !k.is_empty() && !k.starts_with("AIza")
}

fn push_unique_endpoint(list: &mut Vec<ResolvedEndpointSecret>, item: ResolvedEndpointSecret) {
    let norm_url = normalize_url_key(&item.info.base_url);
    if list.iter().any(|e| {
        e.info.id == item.info.id
            || (e.info.protocol == item.info.protocol
                && normalize_url_key(&e.info.base_url) == norm_url
                && e.info.key_masked == item.info.key_masked
                && e.info.model_hint.eq_ignore_ascii_case(&item.info.model_hint))
    }) {
        return;
    }
    list.push(item);
}

/// Parses ZCode's real provider registry (`~/.zcode/v2/config.json` -> `provider` map)
/// into resolved endpoints. Enabled providers only; secrets stay in memory.
pub(crate) fn parse_zcode_config_providers(raw_json: &str) -> Vec<ResolvedEndpointSecret> {
    let Ok(v) = serde_json::from_slice::<Value>(raw_json.as_bytes()) else {
        return Vec::new();
    };
    let Some(providers) = v.get("provider").and_then(|p| p.as_object()) else {
        return Vec::new();
    };

    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    for (pid, pv) in providers {
        if pv.get("enabled").and_then(|x| x.as_bool()) == Some(false) {
            continue;
        }
        let options = pv.get("options");
        let pick = |key: &str| {
            options
                .and_then(|o| o.get(key))
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let base_url = pick("baseURL")
            .or_else(|| pick("baseUrl"))
            .or_else(|| pick("api"));
        let Some(base_url) = base_url else {
            continue;
        };
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            continue;
        }

        let api_key = pick("apiKey").unwrap_or_default();
        let is_local = is_local_host(&base_url);
        if !is_local && api_key.is_empty() {
            continue;
        }

        let mut available_models: Vec<String> = pv
            .get("models")
            .and_then(|m| m.as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        available_models.retain(|m| seen.insert(m.to_ascii_lowercase()));
        sort_models_priority(&mut available_models);
        let model_hint = available_models.first().cloned().unwrap_or_default();
        let protocol = protocol_for_url(&base_url);
        let auth_header_mode = match protocol {
            "anthropic" => "x-api-key",
            "gemini" => "x-goog-api-key",
            _ => "bearer",
        };

        let display_name = pv
            .get("name")
            .and_then(|s| s.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pid.clone());

        let key_masked = if is_local && is_placeholder_local_key(&api_key) {
            String::new()
        } else {
            mask_secret(&api_key)
        };
        out.push(ResolvedEndpointSecret {
            info: DiscoveredEndpoint {
                id: format!("zcode-prov-{}", pid),
                label: format!(
                    "ZCode · {} ({})",
                    display_name,
                    extract_host_hint(&base_url)
                ),
                protocol: protocol.to_string(),
                base_url: base_url.clone(),
                model_hint,
                has_key: !api_key.is_empty(),
                key_masked,
                source_label: "ZCode 配置渠道".to_string(),
                available_models,
                is_local,
                auth_header_mode: auth_header_mode.to_string(),
                app_id: "zcode".into(),
                app_name: "ZCode".into(),
                agent_display_name: display_name,
                route_summary: summarize_route(&base_url, is_local),
                bound_agents: Vec::new(),
                active_model_hint: None,
                local_reachable: None, health_status: "unknown".into(), health_reason: None,
            },
            raw_key: api_key,
        });
    }
    out
}

fn read_zcode_registry_json(home: Option<&PathBuf>) -> Option<Value> {
    let path = home?.join(".zcode").join("v2").join("config.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    serde_json::from_slice::<Value>(raw.as_bytes()).ok()
}

fn unquote_dsh(raw: &str) -> String {
    let t = raw.trim();
    let t = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(t);
    let t = t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(t);
    t.trim().to_string()
}

fn is_dsh_browser_session(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.starts_with("client-connection") || k.contains("browser-session") || k == "browser-session"
}

/// Resolves the DSH home directory from env, DSH NEXT marker, or `~/.dsh`.
fn resolve_dsh_home_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("DSH_HOME") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let marker = PathBuf::from(appdata)
            .join("DSH NEXT")
            .join("home")
            .join("desktop-next-last-home.json");
        if let Ok(raw) = std::fs::read_to_string(&marker) {
            if let Ok(v) = serde_json::from_slice::<Value>(raw.as_bytes()) {
                if let Some(home) = v.get("home").and_then(|s| s.as_str()) {
                    let p = PathBuf::from(home.trim());
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }
    }
    let fallback = dirs::home_dir()?.join(".dsh");
    if fallback.is_dir() {
        Some(fallback)
    } else {
        None
    }
}

/// Lightweight indentation-based parser for `$DSH_HOME/.credentials.yaml`.
/// Extracts `records.<key>.{apiKey,key,token,secret}` values, ignoring browser
/// session grants that must never be treated as an LLM API key.
pub(crate) fn parse_dsh_credentials_yaml(raw: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut in_records = false;
    let mut records_indent: Option<usize> = None;
    let mut record_indent: Option<usize> = None;
    let mut current_key: Option<String> = None;

    for line in raw.lines() {
        let no_tab = line.replace('\t', "  ");
        let trimmed = no_tab.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = no_tab.len() - no_tab.trim_start().len();

        if !in_records {
            if trimmed == "records:" || trimmed.starts_with("records:") {
                in_records = true;
                records_indent = Some(indent);
            }
            continue;
        }

        if let Some(ri) = records_indent {
            if indent <= ri {
                break;
            }
        }

        let rec_indent = match record_indent {
            Some(r) => r,
            None => {
                record_indent = Some(indent);
                indent
            }
        };

        if indent == rec_indent {
            let (left, right) = match trimmed.split_once(':') {
                Some((a, b)) => (a.trim(), b.trim()),
                None => (trimmed, ""),
            };
            let key = unquote_dsh(left);
            if is_dsh_browser_session(&key) {
                current_key = None;
            } else {
                current_key = Some(key.clone());
                let value = unquote_dsh(right);
                if !value.is_empty() {
                    out.entry(key).or_insert(value);
                }
            }
            continue;
        }

        if indent > rec_indent {
            let Some(ref ck) = current_key else {
                continue;
            };
            if let Some((field, value)) = trimmed.split_once(':') {
                let field = field.trim();
                let value = unquote_dsh(value);
                if !value.is_empty() && matches!(field, "apiKey" | "key" | "token" | "secret") {
                    out.entry(ck.clone()).or_insert(value);
                }
            }
        }
    }
    out
}

fn map_dsh_protocol(api: Option<&str>) -> &'static str {
    match api.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "anthropic" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => "openai",
    }
}

fn resolve_dsh_secret(
    creds: &HashMap<String, String>,
    pid: &str,
    credential_key: Option<&str>,
    api_key_env: Option<&str>,
    inline_api_key: Option<&str>,
) -> String {
    let candidates = [
        credential_key.map(|s| s.to_string()),
        Some(format!("providers/{}", pid)),
        Some(format!("llm/{}", pid)),
        Some(pid.to_string()),
    ];
    for key in candidates.into_iter().flatten() {
        if let Some(v) = creds.get(&key) {
            let t = v.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if let Some(env) = api_key_env {
        if let Ok(v) = std::env::var(env) {
            let t = v.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if let Some(v) = inline_api_key {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    String::new()
}

#[allow(clippy::too_many_arguments)]
fn build_dsh_provider_endpoint(
    pid: &str,
    display: Option<String>,
    base_url: String,
    api: Option<&str>,
    api_key_env: Option<&str>,
    credential_key: Option<&str>,
    inline_api_key: Option<&str>,
    mut models: Vec<String>,
    creds: &HashMap<String, String>,
) -> ResolvedEndpointSecret {
    let protocol = map_dsh_protocol(api);
    let secret = resolve_dsh_secret(creds, pid, credential_key, api_key_env, inline_api_key);
    let is_local = is_local_host(&base_url);
    let key_masked = if is_local && is_placeholder_local_key(&secret) {
        String::new()
    } else {
        mask_secret(&secret)
    };
    let mut seen = std::collections::HashSet::new();
    models.retain(|m| seen.insert(m.to_ascii_lowercase()));
    sort_models_priority(&mut models);
    let model_hint = models.first().cloned().unwrap_or_default();
    let auth_header_mode = match protocol {
        "anthropic" => "x-api-key",
        "gemini" => "x-goog-api-key",
        _ => "bearer",
    };
    let display_name = display
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| pid.to_string());

    make_endpoint(
        format!("dsh-prov-{}", pid),
        format!("DSH · {} ({})", display_name, extract_host_hint(&base_url)),
        protocol,
        base_url,
        model_hint,
        !secret.is_empty(),
        key_masked,
        "DSH 配置渠道",
        models,
        is_local,
        auth_header_mode,
        "dsh",
        "DSH",
        display_name,
        "DSH 模型配置".into(),
        None,
        secret,
    )
}

/// Parses DSH custom provider configuration (JSON or YAML) into resolved endpoints.
#[cfg(test)]
pub(crate) fn parse_dsh_providers_config(
    raw: &str,
    creds: &HashMap<String, String>,
) -> Vec<ResolvedEndpointSecret> {
    parse_dsh_providers_config_with(raw, creds, false)
}

pub(crate) fn parse_dsh_providers_config_with(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        parse_dsh_providers_json(trimmed, creds, allow_invalid_url)
    } else {
        parse_dsh_providers_yaml(raw, creds, allow_invalid_url)
    }
}

fn parse_dsh_providers_json(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let Ok(v) = serde_json::from_slice::<Value>(raw.as_bytes()) else {
        return Vec::new();
    };
    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    let mut roots: Vec<&serde_json::Map<String, Value>> = Vec::new();
    if let Some(m) = v.get("providers").and_then(|x| x.as_object()) {
        roots.push(m);
    }
    if let Some(m) = v
        .pointer("/llm-pi-ai/providers")
        .and_then(|x| x.as_object())
    {
        roots.push(m);
    }

    for providers in roots {
        for (pid, pv) in providers {
            let Some(obj) = pv.as_object() else {
                continue;
            };
            if obj.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let pick = |keys: &[&str]| -> Option<String> {
                keys.iter().find_map(|k| {
                    obj.get(*k)
                        .and_then(|s| s.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
            };
            let Some(base_url) = pick(&["baseURL", "baseUrl", "url"]) else {
                continue;
            };
            if !allow_invalid_url
                && !(base_url.starts_with("http://") || base_url.starts_with("https://"))
            {
                continue;
            }
            let display = pick(&["displayName", "name"]);
            let api = pick(&["api", "protocol"]);
            let api_key_env = pick(&["apiKeyEnv"]);
            let credential_key = pick(&["credentialKey"]);
            let inline_key = pick(&["apiKey"]);

            let mut models: Vec<String> = Vec::new();
            if let Some(arr) = obj.get("models").and_then(|m| m.as_array()) {
                for item in arr {
                    if let Some(id) = item.as_str() {
                        models.push(id.to_string());
                    } else if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                        models.push(id.to_string());
                    }
                }
            } else if let Some(m) = obj.get("models").and_then(|m| m.as_object()) {
                models.extend(m.keys().cloned());
            }

            out.push(build_dsh_provider_endpoint(
                pid,
                display,
                base_url,
                api.as_deref(),
                api_key_env.as_deref(),
                credential_key.as_deref(),
                inline_key.as_deref(),
                models,
                creds,
            ));
        }
    }
    out
}

struct DshProviderDraft {
    pid: String,
    display: Option<String>,
    base_url: Option<String>,
    api: Option<String>,
    api_key_env: Option<String>,
    credential_key: Option<String>,
    inline_key: Option<String>,
    models: Vec<String>,
    enabled: bool,
}

fn parse_dsh_providers_yaml(
    raw: &str,
    creds: &HashMap<String, String>,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let lines: Vec<&str> = raw.lines().collect();
    let mut providers_indent: Option<usize> = None;
    let mut start_idx: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t == "providers:" {
            let no_tab = line.replace('\t', "  ");
            providers_indent = Some(no_tab.len() - no_tab.trim_start().len());
            start_idx = Some(i + 1);
            break;
        }
    }
    let (Some(pind), Some(start)) = (providers_indent, start_idx) else {
        return Vec::new();
    };

    let mut drafts: Vec<DshProviderDraft> = Vec::new();
    let mut prov_indent: Option<usize> = None;
    let mut in_models = false;
    let mut models_indent = 0usize;

    for line in lines.iter().skip(start) {
        let no_tab = line.replace('\t', "  ");
        let t = no_tab.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = no_tab.len() - no_tab.trim_start().len();
        if indent <= pind {
            break;
        }

        let pi = match prov_indent {
            Some(p) => p,
            None => {
                prov_indent = Some(indent);
                indent
            }
        };

        if indent == pi {
            let (left, right) = match t.split_once(':') {
                Some((a, b)) => (a.trim(), b.trim()),
                None => (t, ""),
            };
            let pid = unquote_dsh(left);
            in_models = false;
            drafts.push(DshProviderDraft {
                pid,
                display: None,
                base_url: None,
                api: None,
                api_key_env: None,
                credential_key: None,
                inline_key: if right.is_empty() {
                    None
                } else {
                    Some(unquote_dsh(right))
                },
                models: Vec::new(),
                enabled: true,
            });
            continue;
        }

        if indent > pi {
            if in_models {
                if indent <= models_indent && !t.starts_with('-') {
                    in_models = false;
                } else {
                    if t.starts_with('-') && indent >= models_indent {
                        let item = t.trim_start_matches('-').trim();
                        if !item.is_empty() {
                            let model_id = match item.split_once(':') {
                                Some((k, v)) => {
                                    let key = k.trim();
                                    if key == "id" || key == "name" {
                                        unquote_dsh(v)
                                    } else {
                                        unquote_dsh(item)
                                    }
                                }
                                None => unquote_dsh(item),
                            };
                            if !model_id.is_empty() {
                                if let Some(d) = drafts.last_mut() {
                                    d.models.push(model_id);
                                }
                            }
                        }
                    }
                    continue;
                }
            }

            if let Some((field, value)) = t.split_once(':') {
                let field = field.trim();
                let value = unquote_dsh(value);
                let Some(d) = drafts.last_mut() else {
                    continue;
                };
                match field {
                    "displayName" | "name" => d.display = Some(value),
                    "baseURL" | "baseUrl" | "url" => d.base_url = Some(value),
                    "api" | "protocol" => d.api = Some(value),
                    "apiKeyEnv" => d.api_key_env = Some(value),
                    "credentialKey" => d.credential_key = Some(value),
                    "apiKey" => d.inline_key = Some(value),
                    "enabled" => {
                        if value.eq_ignore_ascii_case("false") || value == "0" {
                            d.enabled = false;
                        }
                    }
                    "models" => {
                        if value.is_empty() {
                            in_models = true;
                            models_indent = indent;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    for d in drafts {
        if !d.enabled {
            continue;
        }
        let Some(base_url) = d.base_url.clone() else {
            continue;
        };
        if !allow_invalid_url
            && !(base_url.starts_with("http://") || base_url.starts_with("https://"))
        {
            continue;
        }
        out.push(build_dsh_provider_endpoint(
            &d.pid,
            d.display,
            base_url,
            d.api.as_deref(),
            d.api_key_env.as_deref(),
            d.credential_key.as_deref(),
            d.inline_key.as_deref(),
            d.models,
            creds,
        ));
    }
    out
}

/// Reads DSH's `agy-link` subscription bridge model catalog and account count.
pub(crate) fn parse_dsh_agy_link(dsh_home: &Path) -> Option<ResolvedEndpointSecret> {
    let catalog =
        std::fs::read_to_string(dsh_home.join("agy-link").join("model-catalog.json")).ok()?;
    let v = serde_json::from_slice::<Value>(catalog.as_bytes()).ok()?;

    let mut models: Vec<String> = Vec::new();
    if let Some(arr) = v
        .pointer("/current/models")
        .and_then(|m| m.as_array())
    {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                let id = id.trim();
                if !id.is_empty() {
                    models.push(id.to_string());
                }
            }
        }
    }
    if models.is_empty() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    models.retain(|m| seen.insert(m.to_ascii_lowercase()));
    sort_models_priority(&mut models);
    let model_hint = models.first().cloned().unwrap_or_default();

    let acc_count = std::fs::read_to_string(dsh_home.join("agy-accounts").join("pool.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(raw.as_bytes()).ok())
        .and_then(|v| {
            v.get("accounts")
                .and_then(|a| a.as_array())
                .map(|a| a.len())
        })
        .unwrap_or(0);

    let route_summary = if acc_count > 0 {
        format!("DSH 内置 agy 订阅池（{} 个账号）", acc_count)
    } else {
        "DSH 内置 agy 订阅线路".to_string()
    };

    Some(ResolvedEndpointSecret {
        info: DiscoveredEndpoint {
            id: "dsh-agy-link".into(),
            label: "DSH · Agy-Link 订阅线路".into(),
            protocol: "gemini".into(),
            base_url: "agy-cli://dsh-agy-link".into(),
            model_hint,
            has_key: false,
            key_masked: String::new(),
            source_label: "DSH 插件订阅".into(),
            available_models: models,
            is_local: false,
            auth_header_mode: "x-goog-api-key".into(),
            app_id: "dsh".into(),
            app_name: "DSH".into(),
            agent_display_name: "Agy-Link 订阅线路".into(),
            route_summary,
            bound_agents: vec!["dsh-agy-link 插件".into()],
            active_model_hint: None,
            local_reachable: None,
            health_status: "oauth_managed".into(),
            health_reason: Some("官方 agy 订阅登录（无需填写连接密码）".into()),
        },
        raw_key: String::new(),
    })
}

pub(crate) fn discover_endpoints_internal() -> Vec<ResolvedEndpointSecret> {
    let mut out = Vec::new();
    let home = dirs::home_dir();

    // ZCode role/model bindings (~/.zcode/v2/agents-state.json)
    let zcode_bindings = home
        .as_ref()
        .and_then(|h| {
            std::fs::read_to_string(h.join(".zcode").join("v2").join("agents-state.json")).ok()
        })
        .map(|raw| parse_zcode_agent_bindings(&raw))
        .unwrap_or_default();

    // 0. ZCode real provider registry (~/.zcode/v2/config.json)
    if let Some(ref h) = home {
        if let Ok(raw) = std::fs::read_to_string(h.join(".zcode").join("v2").join("config.json")) {
            for mut ep in parse_zcode_config_providers(&raw) {
                if let Some(binding) = zcode_bindings.get(&ep.info.id["zcode-prov-".len()..]) {
                    ep.info.bound_agents = binding.0.clone();
                    if let Some(model) = binding.1.clone() {
                        ep.info.active_model_hint = Some(model.clone());
                        ep.info.available_models.retain(|m| !m.eq_ignore_ascii_case(&model));
                        ep.info.available_models.insert(0, model.clone());
                        ep.info.model_hint = model;
                    }
                }
                push_unique_endpoint(&mut out, ep);
            }
        }
    }

    // 1. Claude Code (~/.claude/settings.json)
    if let Some(ref h) = home {
        let claude_path = h.join(".claude").join("settings.json");
        if let Ok(raw) = std::fs::read_to_string(&claude_path) {
            if let Ok(v) = serde_json::from_slice::<Value>(raw.as_bytes()) {
                let env_obj = v.get("env").and_then(|e| e.as_object());
                let base_url = env_obj
                    .and_then(|e| e.get("ANTHROPIC_BASE_URL"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "https://api.anthropic.com".to_string());
                let auth_token = env_obj
                    .and_then(|e| e.get("ANTHROPIC_AUTH_TOKEN"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let api_key_env = env_obj
                    .and_then(|e| e.get("ANTHROPIC_API_KEY"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let key = auth_token.clone().or(api_key_env).unwrap_or_default();
                let model = v
                    .get("model")
                    .and_then(|s| s.as_str())
                    .or_else(|| {
                        env_obj
                            .and_then(|e| e.get("ANTHROPIC_MODEL"))
                            .and_then(|s| s.as_str())
                    })
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let auth_header_mode = if auth_token.is_some() {
                    "bearer"
                } else {
                    "x-api-key"
                };
                if !key.is_empty() || base_url != "https://api.anthropic.com" {
                    let is_local = is_local_host(&base_url);
                    let key_masked = if is_local && is_placeholder_local_key(&key) {
                        String::new()
                    } else {
                        mask_secret(&key)
                    };
                    push_unique_endpoint(
                        &mut out,
                        make_endpoint(
                            "local-claude-code".into(),
                            format!("Claude Code ({})", extract_host_hint(&base_url)),
                            "anthropic",
                            base_url,
                            model.clone(),
                            !key.is_empty(),
                            key_masked,
                            "Claude Code 本机配置",
                            Vec::new(),
                            is_local,
                            auth_header_mode,
                            "claude",
                            "Claude Code",
                            "Claude Code 主配置".into(),
                            "Claude Code 终端与插件主通道".into(),
                            if model.trim().is_empty() { None } else { Some(model) },
                            key,
                        ),
                    );
                }
            }
        }

        // 2. Codex CLI (~/.codex/config.toml + ~/.codex/auth.json)
        let codex_dir = h.join(".codex");
        let codex_cfg = std::fs::read_to_string(codex_dir.join("config.toml")).ok();
        let codex_auth = std::fs::read_to_string(codex_dir.join("auth.json"))
            .ok()
            .and_then(|s| serde_json::from_slice::<Value>(s.as_bytes()).ok());
        if codex_cfg.is_some() || codex_auth.is_some() {
            let mut base_url = "https://api.openai.com/v1".to_string();
            let mut model = String::new();
            if let Some(ref cfg) = codex_cfg {
                for line in cfg.lines() {
                    let l = line.trim();
                    if let Some(rest) = l.strip_prefix("base_url") {
                        if let Some(val) = rest.split('=').nth(1) {
                            let clean = val.trim().trim_matches('"').trim_matches('\'');
                            if clean.starts_with("http") {
                                base_url = clean.to_string();
                            }
                        }
                    } else if let Some(rest) = l
                        .strip_prefix("model ")
                        .or_else(|| l.strip_prefix("model="))
                    {
                        if let Some(val) = rest.split('=').last() {
                            let clean = val.trim().trim_matches('"').trim_matches('\'');
                            if !clean.is_empty() {
                                model = clean.to_string();
                            }
                        }
                    }
                }
            }
            let key = codex_auth
                .as_ref()
                .and_then(|v| {
                    v.get("OPENAI_API_KEY")
                        .or_else(|| v.pointer("/tokens/access_token"))
                        .and_then(|s| s.as_str())
                })
                .unwrap_or("")
                .trim()
                .to_string();
            if !key.is_empty() || base_url != "https://api.openai.com/v1" {
                let is_local = is_local_host(&base_url);
                let key_masked = if is_local && is_placeholder_local_key(&key) {
                    String::new()
                } else {
                    mask_secret(&key)
                };
                push_unique_endpoint(
                    &mut out,
                    ResolvedEndpointSecret {
                        info: DiscoveredEndpoint {
                            id: "local-codex".into(),
                            label: format!("Codex ({})", extract_host_hint(&base_url)),
                            protocol: "openai".into(),
                            base_url: base_url.clone(),
                            model_hint: model.clone(),
                            has_key: !key.is_empty(),
                            key_masked,
                            source_label: "Codex 本机配置".into(),
                            available_models: Vec::new(),
                            is_local,
                            auth_header_mode: "bearer".into(),
                            app_id: "codex".into(),
                            app_name: "Codex".into(),
                            agent_display_name: "Codex 主配置".into(),
                            route_summary: summarize_route(&base_url, is_local),
                            bound_agents: vec!["Codex CLI 主通道".into()],
                            active_model_hint: if model.trim().is_empty() {
                                None
                            } else {
                                Some(model.clone())
                            },
                            local_reachable: None, health_status: "unknown".into(), health_reason: None,
                        },
                        raw_key: key,
                    },
                );
            }
        }
    }

    // 3. ZCode built-in connection credentials (reusing existing zcode_discovery)
    let zc = discover_zcode_connection();
    if let Some(token) = zc.credential_token.filter(|s| !s.trim().is_empty()) {
        let registry = read_zcode_registry_json(home.as_ref());
        let zcode_provider = registry
            .as_ref()
            .and_then(|v| v.get("provider"))
            .and_then(|p| p.get(&zc.provider_id));
        let provider_enabled = zcode_provider
            .and_then(|pv| pv.get("enabled"))
            .and_then(|v| v.as_bool());
        let provider_sys_disabled = zcode_provider
            .and_then(|pv| pv.get("systemDisabledReason"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let zcode_disabled_reason: Option<String> = if !zc.entitled
            || provider_enabled == Some(false)
            || provider_sys_disabled.is_some()
        {
            let code = provider_sys_disabled
                .as_deref()
                .or(zc.reason.as_deref())
                .unwrap_or("");
            let friendly = if code.contains("not_entitled") {
                "ZCode 已标记无套餐权限或套餐已到期".to_string()
            } else if code.contains("oauth_provider_inactive") {
                "ZCode 内置登录通道未启用".to_string()
            } else {
                "软件内已停用此配置".to_string()
            };
            Some(friendly)
        } else {
            None
        };
        let matched = registry.as_ref().and_then(|v| {
            v.get("provider")
                .and_then(|p| p.get(&zc.provider_id))
                .and_then(|pv| {
                    let options = pv.get("options");
                    let pick = |key: &str| {
                        options
                            .and_then(|o| o.get(key))
                            .and_then(|s| s.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                    };
                    let base = pick("baseURL")
                        .or_else(|| pick("baseUrl"))
                        .or_else(|| pick("api"))?;
                    let mut models: Vec<String> = pv
                        .get("models")
                        .and_then(|m| m.as_object())
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default();
                    sort_models_priority(&mut models);
                    Some((base, models))
                })
        });
        let (z_url, z_models) = matched.unwrap_or_else(|| {
            let fallback = if zc.family.eq_ignore_ascii_case("bigmodel") {
                "https://open.bigmodel.cn/api/anthropic"
            } else {
                "https://api.z.ai/api/anthropic"
            };
            (fallback.to_string(), Vec::new())
        });
        let is_local = is_local_host(&z_url);
        let key_masked = if is_local && is_placeholder_local_key(&token) {
            String::new()
        } else {
            mask_secret(&token)
        };
        let already = out.iter().any(|e| {
            e.info.protocol == "anthropic"
                && normalize_url_key(&e.info.base_url) == normalize_url_key(&z_url)
                && e.info.key_masked == key_masked
        });
        if !already {
            let is_bigmodel = zc.family.eq_ignore_ascii_case("bigmodel");
            let agent_display_name = if is_bigmodel {
                "智谱编程套餐".to_string()
            } else {
                "Z.ai 编程套餐".to_string()
            };
            let plan_selected = home
                .as_ref()
                .and_then(|h| {
                    std::fs::read_to_string(h.join(".zcode").join("v2").join("setting.json")).ok()
                })
                .and_then(|raw| serde_json::from_slice::<Value>(raw.as_bytes()).ok())
                .and_then(|v| {
                    v.get("modelProviderFamilySelectedKeys")
                        .and_then(|k| k.as_array())
                        .map(|arr| {
                            arr.iter().filter_map(|x| x.as_str()).any(|k| {
                                k.eq_ignore_ascii_case("coding-plan")
                                    || k.eq_ignore_ascii_case("start-plan")
                            })
                        })
                })
                .unwrap_or(false);
            let bound_agents = if zcode_disabled_reason.is_some() {
                Vec::new()
            } else if plan_selected {
                vec!["ZCode 默认套餐通道".to_string()]
            } else {
                Vec::new()
            };
            let (health_status, health_reason) = match zcode_disabled_reason {
                Some(reason) => ("disabled_in_app".to_string(), Some(reason)),
                None => ("unknown".to_string(), None),
            };
            push_unique_endpoint(
                &mut out,
                ResolvedEndpointSecret {
                    info: DiscoveredEndpoint {
                        id: "local-zcode".into(),
                        label: format!("ZCode 智谱通道 ({})", extract_host_hint(&z_url)),
                        protocol: "anthropic".into(),
                        base_url: z_url.clone(),
                        model_hint: z_models.first().cloned().unwrap_or_default(),
                        has_key: true,
                        key_masked,
                        source_label: "ZCode 本地凭据".into(),
                        available_models: z_models,
                        is_local,
                        auth_header_mode: "bearer".into(),
                        app_id: "zcode".into(),
                        app_name: "ZCode".into(),
                        agent_display_name,
                        route_summary: summarize_route(&z_url, is_local),
                        bound_agents,
                        active_model_hint: None,
                        local_reachable: None, health_status, health_reason,
                    },
                    raw_key: token,
                },
            );
        }
    }

    // 4. Environment variables (OPENAI_API_KEY / ANTHROPIC_API_KEY / GEMINI_API_KEY)
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("OPENAI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.openai.com/v1".into());
            push_env_endpoint(&mut out, "env-openai", "环境变量 OpenAI", "openai", base, "", "bearer", "OPENAI_API_KEY", &key);
        }
    }
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        if !key.trim().is_empty() {
            let base = std::env::var("ANTHROPIC_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.anthropic.com".into());
            push_env_endpoint(&mut out, "env-anthropic", "环境变量 Claude", "anthropic", base, "", "x-api-key", "ANTHROPIC_API_KEY", &key);
        }
    }
    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.trim().is_empty() {
            let custom_base = std::env::var("GEMINI_BASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    std::env::var("GOOGLE_GEMINI_BASE_URL")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                });
            if !is_orphan_gemini_sk_key(&key, custom_base.as_deref()) {
                let base = custom_base
                    .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into());
                push_env_endpoint(&mut out, "env-gemini", "环境变量 Gemini", "gemini", base, "gemini-2.5-pro", "x-goog-api-key", "GEMINI_API_KEY", &key);
            }
        }
    }

    // 5. Built-in local engine presets (Ollama & LM Studio) — only when host:port absent
    let has_host = |list: &[ResolvedEndpointSecret], needle: &str| {
        list.iter()
            .any(|e| extract_host_hint(&e.info.base_url).to_ascii_lowercase() == needle)
    };
    if !has_host(&out, "127.0.0.1:11434") && !has_host(&out, "localhost:11434") {
        push_unique_endpoint(
            &mut out,
            make_endpoint(
                "local-ollama".into(),
                "Ollama 本地引擎 (127.0.0.1:11434)".into(),
                "openai",
                "http://127.0.0.1:11434/v1".into(),
                "qwen2.5:7b".into(),
                false,
                "本地免 Key".into(),
                "本地推理引擎",
                Vec::new(),
                true,
                "bearer",
                "local",
                "本机本地推理",
                "Ollama".into(),
                "本机 Ollama 引擎".into(),
                Some("qwen2.5:7b".into()),
                "ollama".into(),
            ),
        );
    }
    if !has_host(&out, "127.0.0.1:1234") && !has_host(&out, "localhost:1234") {
        push_unique_endpoint(
            &mut out,
            make_endpoint(
                "local-lmstudio".into(),
                "LM Studio 本地引擎 (127.0.0.1:1234)".into(),
                "openai",
                "http://127.0.0.1:1234/v1".into(),
                "local-model".into(),
                false,
                "本地免 Key".into(),
                "本地推理引擎",
                Vec::new(),
                true,
                "bearer",
                "local",
                "本机本地推理",
                "LM Studio".into(),
                "本机 LM Studio 引擎".into(),
                Some("local-model".into()),
                "lm-studio".into(),
            ),
        );
    }

    // 6. DSH (DeepSeek Harness / DSH Desktop / DSH NEXT) native discovery.
    if let Some(dsh_home) = resolve_dsh_home_dir() {
        for ep in discover_dsh_endpoints_in_dir(&dsh_home, true, false) {
            push_unique_endpoint(&mut out, ep);
        }
    }

    // Probe every distinct local host:port once, in milliseconds, without blocking the UI.
    let mut local_probes: Vec<(String, bool)> = Vec::new();
    for ep in out.iter().filter(|e| e.info.is_local) {
        let host = extract_host_hint(&ep.info.base_url).to_ascii_lowercase();
        if !local_probes.iter().any(|(h, _)| h == &host) {
            local_probes.push((host, false));
        }
    }
    if !local_probes.is_empty() {
        std::thread::scope(|scope| {
            let handles: Vec<_> = local_probes
                .iter()
                .map(|(host, _)| {
                    let url = format!("http://{}", host);
                    scope.spawn(move || probe_local_tcp_reachable(&url))
                })
                .collect();
            for (idx, handle) in handles.into_iter().enumerate() {
                if let Ok(ok) = handle.join() {
                    local_probes[idx].1 = ok;
                }
            }
        });
    }
    for ep in out.iter_mut().filter(|e| e.info.is_local) {
        let host = extract_host_hint(&ep.info.base_url).to_ascii_lowercase();
        if let Some((_, ok)) = local_probes.iter().find(|(h, _)| h == &host) {
            ep.info.local_reachable = Some(*ok);
            if !*ok {
                ep.info.health_status = "offline_local".into();
                ep.info.health_reason = Some("本地端口未启动".into());
            }
        }
    }

    // Scientific stable ordering for a human-friendly overview.
    let tier = |e: &ResolvedEndpointSecret| -> u8 {
        if e.info.id == "local-claude-code" {
            0
        } else if e.info.health_status == "oauth_managed" {
            3
        } else if !e.info.bound_agents.is_empty()
            && (!e.info.is_local || e.info.local_reachable == Some(true))
        {
            1
        } else if !e.info.is_local {
            2
        } else if e.info.local_reachable == Some(true) {
            3
        } else {
            4
        }
    };
    out.sort_by_key(tier);
    out
}

pub(crate) fn discover_dsh_endpoints_in_dir(
    dsh_home: &Path,
    include_env_deepseek: bool,
    allow_invalid_url: bool,
) -> Vec<ResolvedEndpointSecret> {
    let mut out: Vec<ResolvedEndpointSecret> = Vec::new();
    let creds = std::fs::read_to_string(dsh_home.join(".credentials.yaml"))
        .ok()
        .map(|raw| parse_dsh_credentials_yaml(&raw))
        .unwrap_or_default();

    let provider_files = [
        dsh_home.join("settings.yaml"),
        dsh_home
            .join("profiles")
            .join("desktop")
            .join("cordis.patch.yml"),
        dsh_home.join("settings.json"),
        dsh_home.join("providers.json"),
    ];
    for path in provider_files {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            for ep in parse_dsh_providers_config_with(&raw, &creds, allow_invalid_url) {
                push_unique_endpoint(&mut out, ep);
            }
        }
    }

    if let Some(ep) = parse_dsh_agy_link(dsh_home) {
        push_unique_endpoint(&mut out, ep);
    }

    let has_dsh_deepseek = out.iter().any(|e| {
        e.info.app_id == "dsh"
            && extract_host_hint(&e.info.base_url).to_ascii_lowercase() == "api.deepseek.com"
    });
    if !has_dsh_deepseek {
        let occupied_raw_keys: std::collections::HashSet<String> = out
            .iter()
            .filter(|e| e.info.app_id == "dsh")
            .map(|e| e.raw_key.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        let occupied_pids: std::collections::HashSet<String> = out
            .iter()
            .filter(|e| e.info.app_id == "dsh")
            .filter_map(|e| e.info.id.strip_prefix("dsh-prov-"))
            .map(|pid| pid.to_ascii_lowercase())
            .collect();

        let mut sorted_creds: Vec<(&String, &String)> = creds.iter().collect();
        sorted_creds.sort_by_key(|(k, _)| {
            let kl = k.to_ascii_lowercase();
            let priority = match kl.as_str() {
                "llm/deepseek" => 0,
                "deepseek" => 1,
                "providers/deepseek" => 2,
                _ => 3,
            };
            (priority, kl)
        });

        let cred_key = sorted_creds.into_iter().find_map(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            let val = v.trim();
            if !kl.contains("deepseek") || val.is_empty() {
                return None;
            }
            if occupied_raw_keys.contains(val) {
                return None;
            }
            let bare_pid = kl
                .strip_prefix("providers/")
                .or_else(|| kl.strip_prefix("llm/"))
                .unwrap_or(&kl);
            if occupied_pids.contains(bare_pid) {
                return None;
            }
            Some(val.to_string())
        });
        let env_key = if include_env_deepseek {
            std::env::var("DEEPSEEK_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && !occupied_raw_keys.contains(s))
        } else {
            None
        };
        if let Some(raw_key) = cred_key.or(env_key) {
            let key_masked = mask_secret(&raw_key);
            out.push(ResolvedEndpointSecret {
                info: DiscoveredEndpoint {
                    id: "dsh-deepseek-official".into(),
                    label: "DSH · DeepSeek 官方接口 (api.deepseek.com)".into(),
                    protocol: "openai".into(),
                    base_url: "https://api.deepseek.com/v1".into(),
                    model_hint: "deepseek-chat".into(),
                    has_key: true,
                    key_masked,
                    source_label: "DSH 官方凭据".into(),
                    available_models: vec![
                        "deepseek-v4.1-flash".into(),
                        "deepseek-chat".into(),
                        "deepseek-reasoner".into(),
                    ],
                    is_local: false,
                    auth_header_mode: "bearer".into(),
                    app_id: "dsh".into(),
                    app_name: "DSH".into(),
                    agent_display_name: "DeepSeek 官方接口".into(),
                    route_summary: summarize_route("https://api.deepseek.com/v1", false),
                    bound_agents: vec!["DSH 官方 DeepSeek".into()],
                    active_model_hint: None,
                    local_reachable: None,
                    health_status: "unknown".into(),
                    health_reason: None,
                },
                raw_key,
            });
        }
    }
    out
}

pub fn discover_dsh_endpoints_for_limits() -> Vec<ResolvedEndpointSecret> {
    let Some(dsh_home) = resolve_dsh_home_dir() else {
        return Vec::new();
    };
    discover_dsh_endpoints_in_dir(&dsh_home, false, true)
}

pub fn discover_local_endpoints() -> Vec<DiscoveredEndpoint> {
    discover_endpoints_internal()
        .into_iter()
        .map(|e| e.info)
        .collect()
}
