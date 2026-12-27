//! 自定义套餐凭据草稿解析、敏感请求头隔离、鉴权请求构造与脱敏预览。

use super::ssrf_guard::validate_plan_probe_url;
use crate::config::{MAX_CUSTOM_PLAN_BODY_BYTES, MAX_CUSTOM_PLAN_EXTRA_HEADERS};
use crate::log_vault::LogVault;
use crate::monitor::limits::extract_host_from_url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;

const MAX_RAW_JSON_PREVIEW_BYTES: usize = 4096;

/// Parsed cURL command draft. `secret` is isolated from `extra_headers` and redacted in `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCurlDraft {
    pub suggested_label: String,
    pub endpoint_url: String,
    pub http_method: String,
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub secret: Option<String>,
    pub extra_headers: HashMap<String, String>,
    pub request_body: Option<String>,
}

impl fmt::Debug for ParsedCurlDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedCurlDraft")
            .field("suggested_label", &self.suggested_label)
            .field("endpoint_url", &self.endpoint_url)
            .field("http_method", &self.http_method)
            .field("auth_kind", &self.auth_kind)
            .field("auth_header", &self.auth_header)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .field("extra_headers", &self.extra_headers)
            .field("request_body", &self.request_body.as_ref().map(|b| format!("<{} bytes>", b.len())))
            .finish()
    }
}

/// Redacted preview of a parsed cURL draft safe to return to the frontend (never contains `secret`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCurlDraftPreview {
    pub suggested_label: String,
    pub endpoint_url: String,
    pub http_method: String,
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub has_secret: bool,
    pub extra_headers: HashMap<String, String>,
    pub request_body: Option<String>,
}

impl From<&ParsedCurlDraft> for ParsedCurlDraftPreview {
    fn from(d: &ParsedCurlDraft) -> Self {
        Self {
            suggested_label: d.suggested_label.clone(),
            endpoint_url: d.endpoint_url.clone(),
            http_method: d.http_method.clone(),
            auth_kind: d.auth_kind.clone(),
            auth_header: d.auth_header.clone(),
            has_secret: d.secret.as_deref().is_some_and(|s| !s.trim().is_empty()),
            extra_headers: d.extra_headers.clone(),
            request_body: d.request_body.clone(),
        }
    }
}

fn is_cmd_curl(raw: &str) -> bool {
    raw.contains("^\"") || raw.contains("^\r\n") || raw.contains("^\n")
}

fn preprocess_cmd_curl(raw: &str) -> String {
    let mut joined = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^' {
            match chars.peek().copied() {
                Some('\r') => {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    joined.push(' ');
                    continue;
                }
                Some('\n') => {
                    chars.next();
                    joined.push(' ');
                    continue;
                }
                Some(next_ch) => {
                    chars.next();
                    joined.push(next_ch);
                    continue;
                }
                None => {}
            }
        }
        joined.push(c);
    }
    joined
}

fn preprocess_bash_curl(raw: &str) -> String {
    let mut joined = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.peek() == Some(&'\r') {
                chars.next();
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                joined.push(' ');
                continue;
            }
            if chars.peek() == Some(&'\n') {
                chars.next();
                joined.push(' ');
                continue;
            }
        }
        joined.push(c);
    }
    joined
}

fn tokenize_shell_args(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            if in_token {
                args.push(std::mem::take(&mut cur));
                in_token = false;
            }
            continue;
        }
        in_token = true;
        if c == '$' && chars.peek() == Some(&'\'') {
            // ANSI-C quoting $'...'
            chars.next();
            let mut closed = false;
            while let Some(sc) = chars.next() {
                if sc == '\'' {
                    closed = true;
                    break;
                }
                if sc == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            'n' => cur.push('\n'),
                            'r' => cur.push('\r'),
                            't' => cur.push('\t'),
                            '\\' => cur.push('\\'),
                            '\'' => cur.push('\''),
                            '"' => cur.push('"'),
                            'x' => {
                                let mut hex = String::new();
                                for _ in 0..2 {
                                    if chars.peek().is_some_and(|ch| ch.is_ascii_hexdigit()) {
                                        hex.push(chars.next().unwrap());
                                    }
                                }
                                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                                    cur.push(byte as char);
                                }
                            }
                            other => {
                                cur.push('\\');
                                cur.push(other);
                            }
                        }
                    }
                } else {
                    cur.push(sc);
                }
            }
            if !closed {
                return Err("cURL 命令存在未闭合的 $'...' 引号".into());
            }
        } else if c == '\'' {
            let mut closed = false;
            for sc in chars.by_ref() {
                if sc == '\'' {
                    closed = true;
                    break;
                }
                cur.push(sc);
            }
            if !closed {
                return Err("cURL 命令存在未闭合的单引号".into());
            }
        } else if c == '"' {
            let mut closed = false;
            while let Some(dc) = chars.next() {
                if dc == '"' {
                    closed = true;
                    break;
                }
                if dc == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            '"' | '\\' | '$' | '`' => cur.push(esc),
                            'n' => cur.push('\n'),
                            'r' => cur.push('\r'),
                            't' => cur.push('\t'),
                            other => {
                                cur.push('\\');
                                cur.push(other);
                            }
                        }
                    }
                } else {
                    cur.push(dc);
                }
            }
            if !closed {
                return Err("cURL 命令存在未闭合的双引号".into());
            }
        } else if c == '\\' {
            if let Some(esc) = chars.next() {
                cur.push(esc);
            }
        } else {
            cur.push(c);
        }
    }
    if in_token {
        args.push(cur);
    }
    Ok(args)
}

fn is_browser_noise_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "accept"
            | "accept-encoding"
            | "accept-language"
            | "cache-control"
            | "connection"
            | "content-length"
            | "dnt"
            | "host"
            | "if-modified-since"
            | "if-none-match"
            | "origin"
            | "pragma"
            | "priority"
            | "referer"
            | "sec-ch-ua"
            | "sec-ch-ua-mobile"
            | "sec-ch-ua-platform"
            | "sec-fetch-dest"
            | "sec-fetch-mode"
            | "sec-fetch-site"
            | "sec-fetch-user"
            | "sec-gpc"
            | "te"
            | "upgrade-insecure-requests"
            | "user-agent"
    ) || name_lower.starts_with(':')
        || name_lower.starts_with("sec-ch-")
        || name_lower.starts_with("sec-fetch-")
}

fn is_custom_auth_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-token"
            | "token"
            | "x-session-token"
    )
}

fn is_sensitive_header_for_extra(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-token"
            | "token"
            | "x-session-token"
    )
}

pub(super) fn suggest_label_from_url(url: &str) -> String {
    let host = extract_host_from_url(url);
    if host.is_empty() {
        return "自定义套餐".into();
    }
    if host.contains("siliconflow.") {
        return "SiliconFlow".into();
    }
    if host.contains("open-design.ai") {
        return "OpenDesign Cloud".into();
    }
    if host == "127.0.0.1" || host == "localhost" {
        return "本机接口".into();
    }
    let parts: Vec<&str> = host.split('.').filter(|s| !s.is_empty()).collect();
    let stem = if parts.len() >= 2 {
        let candidate = parts[parts.len() - 2];
        if matches!(candidate, "com" | "co" | "org" | "net" | "gov" | "edu") && parts.len() >= 3 {
            parts[parts.len() - 3]
        } else {
            candidate
        }
    } else {
        parts.first().copied().unwrap_or("api")
    };
    let mut out = String::new();
    for seg in stem.split(['-', '_']).filter(|s| !s.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chs = seg.chars();
        if let Some(first) = chs.next() {
            out.extend(first.to_uppercase());
            out.push_str(chs.as_str());
        }
    }
    if out.is_empty() {
        host
    } else {
        out
    }
}

/// Parses a Chrome/Edge DevTools `Copy as cURL (bash)` or `Copy as cURL (cmd)` snippet
/// into a `ParsedCurlDraft`, isolating credentials into `secret` and stripping browser noise headers.
pub fn parse_curl_to_plan_draft(curl_text: &str) -> Result<ParsedCurlDraft, String> {
    let trimmed = curl_text.trim();
    if trimmed.is_empty() {
        return Err("请粘贴有效的 cURL 命令".into());
    }
    let normalized = if is_cmd_curl(trimmed) {
        preprocess_cmd_curl(trimmed)
    } else {
        preprocess_bash_curl(trimmed)
    };
    let tokens = tokenize_shell_args(&normalized)?;
    if tokens.is_empty() {
        return Err("未能从输入中解析出有效 cURL 参数".into());
    }

    let mut idx = 0usize;
    let first_lower = tokens[0].to_ascii_lowercase();
    if first_lower == "curl" || first_lower == "curl.exe" {
        idx = 1;
    }

    let mut raw_url: Option<String> = None;
    let mut explicit_method: Option<String> = None;
    let mut force_get = false;
    let mut raw_headers: Vec<(String, String)> = Vec::new();
    let mut cookie_value: Option<String> = None;
    let mut body_parts: Vec<String> = Vec::new();
    let mut basic_user: Option<String> = None;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        match tok.as_str() {
            "-X" | "--request" => {
                if let Some(m) = tokens.get(idx + 1) {
                    explicit_method = Some(m.trim().to_ascii_uppercase());
                    idx += 2;
                    continue;
                }
            }
            "-G" | "--get" => {
                force_get = true;
            }
            "--url" => {
                if let Some(u) = tokens.get(idx + 1) {
                    raw_url = Some(u.trim().to_string());
                    idx += 2;
                    continue;
                }
            }
            "-H" | "--header" => {
                if let Some(h) = tokens.get(idx + 1) {
                    if let Some((k, v)) = h.split_once(':') {
                        let name = k.trim().to_string();
                        let val = v.trim().to_string();
                        if !name.is_empty() && !val.is_empty() {
                            raw_headers.push((name, val));
                        }
                    }
                    idx += 2;
                    continue;
                }
            }
            "-b" | "--cookie" => {
                if let Some(c) = tokens.get(idx + 1) {
                    let cv = c.trim();
                    if !cv.is_empty() {
                        cookie_value = Some(cv.to_string());
                    }
                    idx += 2;
                    continue;
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--data-urlencode" => {
                if let Some(d) = tokens.get(idx + 1) {
                    body_parts.push(d.clone());
                    idx += 2;
                    continue;
                }
            }
            "-u" | "--user" => {
                if let Some(u) = tokens.get(idx + 1) {
                    basic_user = Some(u.clone());
                    idx += 2;
                    continue;
                }
            }
            // Known value-taking flags we safely ignore
            "-A" | "--user-agent" | "-e" | "--referer" | "-o" | "--output" | "-m" | "--max-time"
            | "--connect-timeout" | "--proxy" | "-x" | "--resolve" | "--cacert" => {
                idx += 2;
                continue;
            }
            s if s.starts_with("-X") && s.len() > 2 => {
                explicit_method = Some(s[2..].trim().to_ascii_uppercase());
            }
            s if s.starts_with("--request=") => {
                explicit_method = Some(s["--request=".len()..].trim().to_ascii_uppercase());
            }
            s if s.starts_with("--url=") => {
                raw_url = Some(s["--url=".len()..].trim().to_string());
            }
            s if s.starts_with("-H") && s.len() > 2 => {
                if let Some((k, v)) = s[2..].split_once(':') {
                    let name = k.trim().to_string();
                    let val = v.trim().to_string();
                    if !name.is_empty() && !val.is_empty() {
                        raw_headers.push((name, val));
                    }
                }
            }
            s if s.starts_with('-') => {
                // Boolean flag like --compressed, -s, -L, -k, -i, etc.
            }
            other => {
                if raw_url.is_none()
                    && (other.starts_with("https://") || other.starts_with("http://"))
                {
                    raw_url = Some(other.trim().to_string());
                }
            }
        }
        idx += 1;
    }

    let url_str = raw_url.ok_or_else(|| "未在 cURL 命令中找到有效的 http(s):// 接口地址".to_string())?;
    let endpoint_url = validate_plan_probe_url(&url_str)?;

    let request_body = if body_parts.is_empty() {
        None
    } else {
        let joined = body_parts.join("&");
        let trimmed_body = joined.trim();
        if trimmed_body.is_empty() {
            None
        } else if trimmed_body.len() > MAX_CUSTOM_PLAN_BODY_BYTES {
            return Err("请求体超过 4 KiB 限制".into());
        } else {
            Some(trimmed_body.to_string())
        }
    };

    let http_method = if force_get {
        "GET".to_string()
    } else if let Some(m) = explicit_method {
        if m == "POST" { "POST".to_string() } else { "GET".to_string() }
    } else if request_body.is_some() {
        "POST".to_string()
    } else {
        "GET".to_string()
    };

    let mut auth_kind = "none".to_string();
    let mut auth_header: Option<String> = None;
    let mut secret: Option<String> = None;
    let mut extra_headers: HashMap<String, String> = HashMap::new();

    // Pass 1: Authorization header (highest priority)
    for (name, val) in &raw_headers {
        let lower = name.to_ascii_lowercase();
        if lower == "authorization" {
            if let Some(rest) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer ")) {
                let tok = rest.trim();
                if !tok.is_empty() {
                    auth_kind = "bearer".to_string();
                    auth_header = None;
                    secret = Some(tok.to_string());
                    break;
                }
            } else if !val.trim().is_empty() {
                auth_kind = "header".to_string();
                auth_header = Some("Authorization".to_string());
                secret = Some(val.trim().to_string());
                break;
            }
        }
    }

    // Pass 2: Basic auth via -u
    if secret.is_none() {
        if let Some(u) = basic_user.filter(|s| !s.trim().is_empty()) {
            use base64::Engine as _;
            let encoded = base64::engine::general_purpose::STANDARD.encode(u.as_bytes());
            auth_kind = "header".to_string();
            auth_header = Some("Authorization".to_string());
            secret = Some(format!("Basic {}", encoded));
        }
    }

    // Pass 3: Custom auth header (x-api-key, x-auth-token, etc.)
    if secret.is_none() {
        for (name, val) in &raw_headers {
            let lower = name.to_ascii_lowercase();
            if is_custom_auth_header(&lower) && !val.trim().is_empty() {
                auth_kind = "header".to_string();
                auth_header = Some(name.clone());
                secret = Some(val.trim().to_string());
                break;
            }
        }
    }

    // Pass 4: Cookie header or -b flag
    let mut header_cookie: Option<String> = None;
    for (name, val) in &raw_headers {
        if name.eq_ignore_ascii_case("cookie") && !val.trim().is_empty() {
            header_cookie = Some(val.trim().to_string());
            break;
        }
    }
    if secret.is_none() {
        if let Some(ck) = cookie_value.or(header_cookie) {
            auth_kind = "cookie".to_string();
            auth_header = None;
            secret = Some(ck);
        }
    }

    // Pass 5: Non-sensitive extra headers (capped at 8)
    for (name, val) in raw_headers {
        let lower = name.to_ascii_lowercase();
        if is_browser_noise_header(&lower) || is_sensitive_header_for_extra(&lower) {
            continue;
        }
        if let Some(ref ah) = auth_header {
            if ah.eq_ignore_ascii_case(&name) {
                continue;
            }
        }
        if extra_headers.len() >= MAX_CUSTOM_PLAN_EXTRA_HEADERS {
            break;
        }
        if !val.chars().any(|c| c == '\r' || c == '\n' || c.is_control()) {
            extra_headers.insert(name, val.chars().take(512).collect());
        }
    }

    let suggested_label = suggest_label_from_url(&endpoint_url);
    Ok(ParsedCurlDraft {
        suggested_label,
        endpoint_url,
        http_method,
        auth_kind,
        auth_header,
        secret,
        extra_headers,
        request_body,
    })
}

pub(super) fn is_sensitive_json_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "apikey",
        "api_key",
        "password",
        "passwd",
        "cookie",
        "jwt",
        "session",
        "authorization",
        "credential",
        "salt",
        "hash",
        "signature",
        "private_key",
        "access_key",
        "email",
        "phone",
        "mobile",
    ]
    .iter()
    .any(|kw| k.contains(kw))
}

fn redact_json_value(val: &Value, secret_opt: Option<&str>) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if is_sensitive_json_key(k) {
                    out.insert(k.clone(), Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k.clone(), redact_json_value(v, secret_opt));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .take(8)
                .map(|v| redact_json_value(v, secret_opt))
                .collect(),
        ),
        Value::String(s) => {
            let mut clean = LogVault::redact(s);
            if let Some(sec) = secret_opt.map(str::trim).filter(|sec| sec.len() >= 6) {
                if clean.contains(sec) {
                    clean = clean.replace(sec, "[REDACTED]");
                }
            }
            if clean.chars().count() > 160 {
                let truncated: String = clean.chars().take(157).collect();
                clean = format!("{}...", truncated);
            }
            Value::String(clean)
        }
        other => other.clone(),
    }
}

pub(super) fn build_redacted_json_preview(val: &Value, secret_opt: Option<&str>) -> String {
    let redacted = redact_json_value(val, secret_opt);
    let mut rendered =
        serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| "{}".to_string());
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| s.len() >= 6) {
        if rendered.contains(sec) {
            rendered = rendered.replace(sec, "[REDACTED]");
        }
    }
    if rendered.len() > MAX_RAW_JSON_PREVIEW_BYTES {
        let mut end = MAX_RAW_JSON_PREVIEW_BYTES.saturating_sub(4);
        while end > 0 && !rendered.is_char_boundary(end) {
            end -= 1;
        }
        rendered.truncate(end);
        rendered.push_str("\n...");
    }
    rendered
}

pub(super) fn sanitize_err_with_secret(msg: &str, secret_opt: Option<&str>) -> String {
    let mut clean = LogVault::redact(msg);
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| s.len() >= 6) {
        if clean.contains(sec) {
            clean = clean.replace(sec, "[REDACTED]");
        }
    }
    clean
}

pub(super) fn build_plan_request(
    client: &reqwest::Client,
    url: &str,
    method: &str,
    auth_kind: &str,
    auth_header: Option<&str>,
    secret_opt: Option<&str>,
    extra_headers: &HashMap<String, String>,
    request_body: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = if method.eq_ignore_ascii_case("POST") {
        client.post(url)
    } else {
        client.get(url)
    };
    req = req.header("Accept", "application/json");
    if let Some(sec) = secret_opt.map(str::trim).filter(|s| !s.is_empty()) {
        match auth_kind {
            "bearer" => {
                req = req.header("Authorization", format!("Bearer {}", sec));
            }
            "header" => {
                let hdr = auth_header
                    .map(str::trim)
                    .filter(|h| !h.is_empty())
                    .unwrap_or("Authorization");
                req = req.header(hdr, sec);
            }
            "cookie" => {
                req = req.header("Cookie", sec);
            }
            _ => {}
        }
    }
    let mut has_content_type = false;
    for (k, v) in extra_headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if method.eq_ignore_ascii_case("POST") {
        if let Some(body) = request_body.filter(|b| !b.is_empty()) {
            if !has_content_type && (body.starts_with('{') || body.starts_with('[')) {
                req = req.header("Content-Type", "application/json");
            }
            req = req.body(body.to_string());
        }
    }
    req
}
