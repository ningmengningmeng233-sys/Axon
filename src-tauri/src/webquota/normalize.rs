use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};

pub const DEFAULT_CONTEXT_LENGTH: u64 = 1_000_000;
/// AGY Lab v1.4.6+ 外部模型连接新建默认上下文上限（`min(512_000, provider_max)`）。
pub const DEFAULT_LAB_CONTEXT_LENGTH: u64 = 512_000;
/// 最终转发预算：规范化与裁剪后允许发往上游网关的最终 JSON 序列化字节硬上限（3.8 MB）。
/// 与 `relay.rs` 中的入口读取上限 `MAX_RELAY_BODY_BYTES`（7,600,000 字节）严格区分。
pub const MAX_INLINE_PROMPT_BYTES: usize = 3_800_000;
/// 单次请求最多保留 9 个用户附件，为 `message.txt` 预留 1 个槽位（合计 <= 10 附件）。
pub const MAX_ATTACHMENTS_PER_REQUEST: usize = 9;
pub const ATTACHMENT_PART_TYPES: &[&str] = &[
    "image_url",
    "input_image",
    "file",
    "input_file",
    "input_audio",
    "audio_url",
];
pub const MAX_TOOL_DESC_CHARS: usize = 320;
pub const MAX_PROP_DESC_CHARS: usize = 160;
pub const OLD_TOOL_RESULT_MAX_CHARS: usize = 1200;

pub const CHAT_MEDIA_EXCLUDE_KEYWORDS: &[&str] = &[
    "image",
    "imagen",
    "veo",
    "video",
    "music",
    "lyria",
    "tts",
    "audio",
    "embed",
];

fn contains_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

const NO_PROXY_RESET_NEEDLES: &[&[u8]] = &[
    b"rate_limit",
    b"ip_slot_full",
    b"too many requests",
    b"quota",
    b"downgraded",
    b"unauthorized",
    b"forbidden",
    b"invalid api key",
    b"cookie",
    b"sign in",
    b"login",
];

pub fn is_proxy_unavailable_error(status: u16, body: &[u8]) -> bool {
    if status != 502 {
        return false;
    }
    if NO_PROXY_RESET_NEEDLES
        .iter()
        .any(|needle| contains_ascii_ignore_case(body, needle))
    {
        return false;
    }
    contains_ascii_ignore_case(body, b"proxy_unavailable")
        || contains_ascii_ignore_case(body, b"proxyconnect tcp")
        || (contains_ascii_ignore_case(body, b"connectex")
            && (contains_bytes(body, b"127.0.0.1:")
                || contains_ascii_ignore_case(body, b"actively refused")
                || contains_bytes(body, "积极拒绝".as_bytes())))
}

pub fn is_transient_502_error(status: u16, body: &[u8]) -> bool {
    if status != 502 {
        return false;
    }
    contains_ascii_ignore_case(body, b"no content frame")
        || contains_ascii_ignore_case(body, b"unexpected eof")
        || contains_ascii_ignore_case(body, b": eof")
        || contains_ascii_ignore_case(body, b"tls handshake timeout")
        || contains_ascii_ignore_case(body, b"connection reset by peer")
        || contains_ascii_ignore_case(body, b"broken pipe")
        || contains_ascii_ignore_case(body, b"wsarecv")
        || contains_ascii_ignore_case(body, b"wsasend")
        || contains_ascii_ignore_case(body, b"forcibly closed")
        || contains_ascii_ignore_case(body, b"stream error")
        || contains_ascii_ignore_case(body, b"rst_stream")
        || contains_ascii_ignore_case(body, b"inner[31]")
        || contains_bytes(body, "远程主机强迫关闭".as_bytes())
        || contains_bytes(body, "中止了一个已建立的连接".as_bytes())
}

pub fn is_retryable_sse_error(error_obj: &Value) -> bool {
    let Some(obj) = error_obj.as_object() else {
        return false;
    };
    let msg = obj
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let err_type = obj
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if [
        "no content frame",
        "inner[31]",
        "failure reply",
        "unexpected eof",
        "connection reset",
    ]
    .iter()
    .any(|needle| msg.contains(needle))
    {
        return true;
    }
    err_type == "upstream_error" && msg.contains("empty")
}

/// Detects upstream `gemini-web2api-go v4.37.0+` (#148) HTTP 400 `context_length_exceeded`
/// responses and preserves the `"prompt is too long"` prefix so Claude Code / OpenAI-compatible
/// clients automatically trigger context compaction instead of aborting as a generic 400.
pub fn detect_upstream_context_length_exceeded(body: &[u8]) -> Option<String> {
    if body.is_empty() {
        return None;
    }
    let val = serde_json::from_slice::<Value>(body).ok()?;
    let err_obj = val.get("error");
    let code = err_obj
        .and_then(|e| e.get("code"))
        .and_then(|c| c.as_str())
        .or_else(|| val.get("code").and_then(|c| c.as_str()))
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let msg = err_obj
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .or_else(|| val.get("message").and_then(|m| m.as_str()))
        .unwrap_or("")
        .trim();
    let lower_msg = msg.to_ascii_lowercase();
    let is_ctx_overflow = code == "context_length_exceeded"
        || lower_msg.contains("prompt is too long")
        || lower_msg.contains("context_length_exceeded");
    if !is_ctx_overflow {
        return None;
    }
    let clean: String = msg
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(240)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if clean.to_ascii_lowercase().starts_with("prompt is too long") {
        Some(clean)
    } else if clean.is_empty() {
        Some("prompt is too long: request exceeded upstream context window".to_string())
    } else {
        Some(format!("prompt is too long: {}", clean))
    }
}

pub fn sanitize_upstream_400_message(body: &[u8]) -> String {
    if body.is_empty() {
        return "上游返回异常 HTTP 400 空错误体，请检查请求参数或附件数量后重试。".to_string();
    }
    if let Ok(val) = serde_json::from_slice::<Value>(body) {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .or_else(|| val.get("message").and_then(|m| m.as_str()))
        {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("attachment") || lower.contains("file") && lower.contains("limit") {
                return "请求附件数量或单文件大小超出网页端限制（单次最多保留 9 个附件并预留 1 个 message.txt 槽位）。".to_string();
            }
            if lower.contains("no content frame") || lower.contains("inner[31]") {
                return "上游返回空内容帧（400），请确认网关 web_channel=true 已开启后重试。".to_string();
            }
            let clean: String = msg.trim().chars().take(160).collect();
            if !clean.is_empty() {
                return format!("上游拒绝请求（400）：{}", clean);
            }
        }
    }
    if contains_ascii_ignore_case(body, b"<html") || contains_ascii_ignore_case(body, b"<!doctype") {
        return "上游返回异常 HTTP 400 网页错误页，请检查网关状态与账号登录态。".to_string();
    }
    "上游返回 HTTP 400 参数错误，请精简上下文或附件后重试。".to_string()
}

/// Extracts and redacts an actionable summary from an upstream HTTP 502 error body
/// without ever leaking HTML pages, cookies, or auth tokens.
pub fn sanitize_upstream_502_detail(body: &[u8]) -> Option<String> {
    if body.is_empty()
        || contains_ascii_ignore_case(body, b"<html")
        || contains_ascii_ignore_case(body, b"<!doctype")
    {
        return None;
    }
    let raw_msg = if let Ok(val) = serde_json::from_slice::<Value>(body) {
        val.get("error")
            .and_then(|e| e.get("message").and_then(|m| m.as_str()).or_else(|| e.as_str()))
            .or_else(|| val.get("message").and_then(|m| m.as_str()))
            .map(ToString::to_string)
    } else {
        std::str::from_utf8(body).ok().map(ToString::to_string)
    }?;

    let cleaned: String = crate::log_vault::LogVault::redact(&raw_msg)
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return None;
    }
    let short = collapse_and_trim(&cleaned, 140);
    let lower = cleaned.to_ascii_lowercase();

    if lower.contains("缺 osid") || lower.contains("missing osid") || lower.contains("osid=1") {
        return Some(
            "Cookie 缺少 OSID（请先在浏览器打开 gemini.google.com 聊一句，再点扩展「立即同步」）"
                .to_string(),
        );
    }
    if lower.contains("/sorry") || lower.contains("captcha") || lower.contains("http 429") {
        return Some(format!(
            "当前代理节点被 Google 风控拦截，请切换日本/新加坡/美国等节点后重试（{}）",
            collapse_and_trim(&cleaned, 70)
        ));
    }
    if lower.contains("servicerestricted") {
        return Some(
            "Google 账号或当前代理地区不支持 Gemini 服务（servicerestricted）：请切至美/日/新全局节点，确认网页版 gemini.google.com 能正常聊天，并避开受限 Workspace/未成年账号"
                .to_string(),
        );
    }
    if lower.contains("accounts.google.com")
        || lower.contains("servicelogin")
        || lower.contains("no snlm0e")
        || lower.contains("cookie expired")
        || lower.contains("not signed in")
    {
        let tag = if lower.contains("no snlm0e") {
            "no SNlM0e"
        } else if lower.contains("servicelogin") {
            "ServiceLogin"
        } else if lower.contains("cookie expired") {
            "cookie expired"
        } else {
            "accounts.google.com"
        };
        return Some(format!(
            "Google 登录态被拒（{}）：请确认代理全局非香港/台湾风控节点、浏览器 /u/N 账号序号对应且网页能聊天；若 Chrome 持续失效可改用 Firefox 同步",
            tag
        ));
    }
    if lower.contains("proxyconnect")
        || lower.contains("connectex")
        || lower.contains("connection refused")
        || lower.contains("context deadline exceeded")
        || lower.contains("i/o timeout")
        || lower.contains("timeout")
        || lower.contains("没有任何数据")
        || lower.contains("unexpected eof")
    {
        return Some(format!(
            "通过代理连接 Google 超时或中断，请切换稳定节点或在卡片点「停用→开启」重读系统代理（{}）",
            collapse_and_trim(&cleaned, 80)
        ));
    }
    Some(short)
}

fn collapse_and_trim(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let keep = limit.saturating_sub(1).max(1);
    let prefix: String = collapsed.chars().take(keep).collect();
    format!("{}…", prefix.trim_end())
}

fn compact_schema_descriptions(node: &mut Value, max_prop_desc: usize) -> bool {
    let mut changed = false;
    match node {
        Value::Object(map) => {
            if let Some(desc) = map.get("description").and_then(|v| v.as_str()) {
                if desc.chars().count() > max_prop_desc {
                    let trimmed = collapse_and_trim(desc, max_prop_desc);
                    if trimmed != desc {
                        map.insert("description".to_string(), Value::String(trimmed));
                        changed = true;
                    }
                }
            }
            for key in ["properties", "$defs", "definitions"] {
                if let Some(Value::Object(sub)) = map.get_mut(key) {
                    for val in sub.values_mut() {
                        if compact_schema_descriptions(val, max_prop_desc) {
                            changed = true;
                        }
                    }
                }
            }
            for key in ["items", "additionalProperties"] {
                if let Some(sub) = map.get_mut(key) {
                    if (sub.is_object() || sub.is_array())
                        && compact_schema_descriptions(sub, max_prop_desc)
                    {
                        changed = true;
                    }
                }
            }
            for key in ["anyOf", "oneOf", "allOf"] {
                if let Some(Value::Array(sub)) = map.get_mut(key) {
                    for val in sub.iter_mut() {
                        if compact_schema_descriptions(val, max_prop_desc) {
                            changed = true;
                        }
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                if compact_schema_descriptions(item, max_prop_desc) {
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

pub fn compact_tools_schema(tools: &mut Vec<Value>) -> bool {
    let mut changed = false;
    for tool in tools.iter_mut() {
        let Some(tool_obj) = tool.as_object_mut() else {
            continue;
        };
        let is_wrapped_fn = tool_obj.get("type").and_then(|v| v.as_str()) == Some("function")
            && tool_obj.get("function").is_some_and(|v| v.is_object());
        let fn_obj = if is_wrapped_fn {
            tool_obj
                .get_mut("function")
                .and_then(|v| v.as_object_mut())
                .expect("checked is_object")
        } else {
            tool_obj
        };
        if let Some(desc) = fn_obj.get("description").and_then(|v| v.as_str()) {
            if desc.chars().count() > MAX_TOOL_DESC_CHARS {
                let trimmed = collapse_and_trim(desc, MAX_TOOL_DESC_CHARS);
                if trimmed != desc {
                    fn_obj.insert("description".to_string(), Value::String(trimmed));
                    changed = true;
                }
            }
        }
        if let Some(params) = fn_obj.get_mut("parameters") {
            if params.is_object() && compact_schema_descriptions(params, MAX_PROP_DESC_CHARS) {
                changed = true;
            }
        }
    }
    changed
}

fn stringify_tool_content(content: &Value) -> Option<String> {
    match content {
        Value::String(_) => None,
        Value::Null => Some(String::new()),
        Value::Array(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => parts.push(s.clone()),
                    Value::Object(map) => {
                        if let Some(txt) = map.get("text").and_then(|v| v.as_str()) {
                            parts.push(txt.to_string());
                        } else {
                            parts.push(serde_json::to_string(item).unwrap_or_default());
                        }
                    }
                    other => parts.push(serde_json::to_string(other).unwrap_or_default()),
                }
            }
            Some(parts.join("\n"))
        }
        other => Some(serde_json::to_string(other).unwrap_or_default()),
    }
}

fn estimate_message_text_bytes(msg: &Value) -> usize {
    let Some(map) = msg.as_object() else {
        return 0;
    };
    let mut total = 32usize;
    if let Some(content) = map.get("content") {
        match content {
            Value::String(s) => total += s.len(),
            Value::Array(parts) => {
                for part in parts {
                    match part {
                        Value::Object(obj) => {
                            let ptype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            if (ptype == "text" || ptype == "input_text")
                                && obj.get("text").is_some_and(|v| v.is_string())
                            {
                                total += obj["text"].as_str().map(|s| s.len()).unwrap_or(0);
                            } else if ptype == "image_url" {
                                total += 64;
                            }
                        }
                        Value::String(s) => total += s.len(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(Value::Array(tcs)) = map.get("tool_calls") {
        if !tcs.is_empty() {
            if let Ok(encoded) = serde_json::to_string(tcs) {
                total += encoded.len();
            }
        }
    }
    total
}

#[cfg(test)]
fn estimate_messages_text_bytes(messages: &[Value]) -> usize {
    messages.iter().map(estimate_message_text_bytes).sum()
}

fn group_atomic_turns(msgs: Vec<Value>) -> Vec<Vec<Value>> {
    let mut groups = Vec::new();
    let mut i = 0usize;
    let n = msgs.len();
    while i < n {
        let is_tool_call_assistant = msgs[i].get("role").and_then(|v| v.as_str())
            == Some("assistant")
            && msgs[i]
                .get("tool_calls")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty());
        if is_tool_call_assistant {
            let mut grp = vec![msgs[i].clone()];
            i += 1;
            while i < n && msgs[i].get("role").and_then(|v| v.as_str()) == Some("tool") {
                grp.push(msgs[i].clone());
                i += 1;
            }
            groups.push(grp);
        } else {
            groups.push(vec![msgs[i].clone()]);
            i += 1;
        }
    }
    groups
}

fn image_url_excess_bytes_in_message(msg: &Value) -> usize {
    let Some(arr) = msg.get("content").and_then(|v| v.as_array()) else {
        return 0;
    };
    let mut excess = 0usize;
    for part in arr {
        if part.get("type").and_then(|v| v.as_str()) == Some("image_url") {
            if let Some(url) = part
                .get("image_url")
                .and_then(|v| v.get("url"))
                .and_then(|v| v.as_str())
            {
                let json_len = serde_json::to_vec(url)
                    .map(|v| v.len().saturating_sub(2))
                    .unwrap_or(url.len());
                excess = excess.saturating_add(json_len.saturating_sub(64));
            }
        }
    }
    excess
}

/// 计算用于上下文裁剪预算判定的最终序列化字节数：
/// 以 `serde_json::to_vec(payload)` 的精确字节数为准（含多字节 UTF-8、JSON 转义与结构开销），
/// 仅将内联 `image_url` 数据按 64 字节计价以避免大图误删文本历史（图片最终仍受 `relay.rs` 硬上限约束）。
fn effective_payload_serialized_bytes(payload: &Value) -> usize {
    let total = serde_json::to_vec(payload).map(|v| v.len()).unwrap_or(0);
    let image_excess: usize = payload
        .get("messages")
        .and_then(|v| v.as_array())
        .map(|msgs| msgs.iter().map(image_url_excess_bytes_in_message).sum())
        .unwrap_or(0);
    total.saturating_sub(image_excess)
}

fn build_trimmed_messages(
    sys_msgs: &[Value],
    kept_groups: &VecDeque<Vec<Value>>,
    dropped_count: usize,
) -> Vec<Value> {
    let kept_count: usize = kept_groups.iter().map(Vec::len).sum();
    let mut new_messages =
        Vec::with_capacity(sys_msgs.len() + usize::from(dropped_count > 0) + kept_count);
    new_messages.extend(sys_msgs.iter().cloned());
    if dropped_count > 0 {
        new_messages.push(json!({
            "role": "user",
            "content": format!(
                "[上下文窗口保护：已省略较早的 {dropped_count} 条历史消息，保留系统指令与最近完整对话及工具调用上下文]"
            ),
        }));
    }
    for grp in kept_groups {
        new_messages.extend(grp.iter().cloned());
    }
    new_messages
}

pub fn fit_messages_within_budget(payload: &mut Value, max_prompt_bytes: usize) -> bool {
    if max_prompt_bytes == 0 {
        return false;
    }
    let has_messages = payload
        .as_object()
        .and_then(|obj| obj.get("messages"))
        .and_then(|v| v.as_array())
        .is_some_and(|m| !m.is_empty());
    if !has_messages {
        return false;
    }
    if effective_payload_serialized_bytes(payload) <= max_prompt_bytes {
        return false;
    }

    let mut changed = false;
    if let Some(messages) = payload
        .as_object_mut()
        .and_then(|obj| obj.get_mut("messages"))
        .and_then(|v| v.as_array_mut())
    {
        let last_user_idx = messages
            .iter()
            .rposition(|m| m.get("role").and_then(|v| v.as_str()) == Some("user"))
            .map(|i| i as isize)
            .unwrap_or(-1);
        let protect_from = last_user_idx.max(messages.len() as isize - 3);

        // Stage 1: slim oversized historical role=="tool" outputs before dropping any turns
        for (idx, msg) in messages.iter_mut().enumerate() {
            if (idx as isize) >= protect_from {
                continue;
            }
            let Some(msg_obj) = msg.as_object_mut() else {
                continue;
            };
            if msg_obj.get("role").and_then(|v| v.as_str()) != Some("tool") {
                continue;
            }
            let Some(content) = msg_obj.get("content").and_then(|v| v.as_str()) else {
                continue;
            };
            let char_len = content.chars().count();
            if char_len > OLD_TOOL_RESULT_MAX_CHARS {
                let omitted = char_len - 1100;
                let head: String = content.chars().take(700).collect();
                let tail: String = content.chars().skip(char_len - 400).collect();
                let slim = format!("{head}\n…[已精简旧工具输出中间 {omitted} 字符]…\n{tail}");
                msg_obj.insert("content".to_string(), Value::String(slim));
                changed = true;
            }
        }
    }

    if effective_payload_serialized_bytes(payload) <= max_prompt_bytes {
        return changed;
    }

    // Stage 2: keep leading system messages + newest intact atomic turns within budget
    let tools_bytes = payload
        .as_object()
        .and_then(|obj| obj.get("tools"))
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .and_then(|a| serde_json::to_string(a).ok())
        .map(|s| s.len())
        .unwrap_or(0);

    let mut sys_msgs = Vec::new();
    let mut rest = Vec::new();
    if let Some(messages) = payload
        .as_object()
        .and_then(|obj| obj.get("messages"))
        .and_then(|v| v.as_array())
    {
        for msg in messages {
            if !msg.is_object() {
                continue;
            }
            if rest.is_empty() && msg.get("role").and_then(|v| v.as_str()) == Some("system") {
                sys_msgs.push(msg.clone());
            } else {
                rest.push(msg.clone());
            }
        }
    }

    let total_rest_count = rest.len();
    let groups = group_atomic_turns(rest);
    if groups.len() <= 1 {
        return changed;
    }

    let sys_bytes: usize = sys_msgs.iter().map(estimate_message_text_bytes).sum();
    let marker_reserve: isize = 220;
    let remaining: isize =
        (max_prompt_bytes as isize) - (tools_bytes as isize) - (sys_bytes as isize) - marker_reserve;

    let mut kept_groups: VecDeque<Vec<Value>> = VecDeque::new();
    let mut used: isize = 0;
    for grp in groups.into_iter().rev() {
        let gbytes: isize = grp.iter().map(estimate_message_text_bytes).sum::<usize>() as isize;
        if !kept_groups.is_empty() && (used + gbytes) > remaining {
            break;
        }
        kept_groups.push_front(grp);
        used += gbytes;
    }

    // Post-trim exact serialized byte verification loop:
    // Ensures multi-byte UTF-8, JSON escaping, and envelope overhead never exceed budget
    // whenever at least one older atomic turn can still be dropped.
    loop {
        let kept_count: usize = kept_groups.iter().map(Vec::len).sum();
        let dropped_count = total_rest_count.saturating_sub(kept_count);
        if dropped_count > 0 {
            let new_messages = build_trimmed_messages(&sys_msgs, &kept_groups, dropped_count);
            if let Some(arr) = payload
                .as_object_mut()
                .and_then(|obj| obj.get_mut("messages"))
                .and_then(|v| v.as_array_mut())
            {
                *arr = new_messages;
            }
            changed = true;
        }

        if kept_groups.len() <= 1 || effective_payload_serialized_bytes(payload) <= max_prompt_bytes
        {
            break;
        }
        kept_groups.pop_front();
    }

    changed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentCapReport {
    pub changed: bool,
    pub total_seen: usize,
    pub kept: usize,
    pub dropped: usize,
    pub explanation: Option<String>,
}

/// Keeps only the newest `max_attachments` attachment parts across `messages`
/// (preserving 1 slot for `message.txt`, so total <= 10) and preserves relative order
/// even when multiple attachments share identical filenames or URLs.
pub fn cap_attachments_in_messages_with_report(
    payload: &mut Value,
    max_attachments: usize,
) -> AttachmentCapReport {
    if max_attachments == 0 {
        return AttachmentCapReport {
            changed: false,
            total_seen: 0,
            kept: 0,
            dropped: 0,
            explanation: None,
        };
    }
    let Some(messages) = payload
        .as_object_mut()
        .and_then(|obj| obj.get_mut("messages"))
        .and_then(|v| v.as_array_mut())
    else {
        return AttachmentCapReport {
            changed: false,
            total_seen: 0,
            kept: 0,
            dropped: 0,
            explanation: None,
        };
    };

    let mut seen = 0usize;
    let mut dropped = 0usize;
    let mut changed = false;
    for msg in messages.iter_mut().rev() {
        let Some(content) = msg
            .as_object_mut()
            .and_then(|m| m.get_mut("content"))
            .and_then(|c| c.as_array_mut())
        else {
            continue;
        };
        for idx in (0..content.len()).rev() {
            let is_attachment = content[idx]
                .as_object()
                .and_then(|p| p.get("type"))
                .and_then(|t| t.as_str())
                .is_some_and(|t| ATTACHMENT_PART_TYPES.contains(&t));
            if is_attachment {
                seen += 1;
                if seen > max_attachments {
                    content[idx] = json!({
                        "type": "text",
                        "text": "[已省略较早的历史图片/文件附件，以满足网页端单次最多 10 个附件限制（已为 message.txt 预留 1 个槽位）]"
                    });
                    dropped += 1;
                    changed = true;
                }
            }
        }
    }

    let kept = seen.min(max_attachments);
    let explanation = if dropped > 0 {
        Some(format!(
            "单次请求最多保留最新 {} 个附件（为 message.txt 预留 1 个槽位），已自动省略 {} 个较早附件",
            max_attachments, dropped
        ))
    } else {
        None
    };

    AttachmentCapReport {
        changed,
        total_seen: seen,
        kept,
        dropped,
        explanation,
    }
}

pub fn cap_attachments_in_messages(payload: &mut Value, max_attachments: usize) -> bool {
    cap_attachments_in_messages_with_report(payload, max_attachments).changed
}

pub fn normalize_chat_request_body(
    path: &str,
    body: &[u8],
    max_prompt_bytes: usize,
) -> Option<Vec<u8>> {
    normalize_chat_request_body_with_media_scrub(path, body, max_prompt_bytes, true, false)
        .ok()
        .flatten()
}

pub fn normalize_chat_request_body_with_media_scrub(
    path: &str,
    body: &[u8],
    max_prompt_bytes: usize,
    scrub_media: bool,
    strict_media_scrub: bool,
) -> Result<Option<Vec<u8>>, String> {
    if body.is_empty() || path.split('?').next().unwrap_or(path) != "/v1/chat/completions" {
        return Ok(None);
    }
    let Ok(mut payload) = serde_json::from_slice::<Value>(body) else {
        return Ok(None);
    };
    let Some(obj) = payload.as_object_mut() else {
        return Ok(None);
    };

    let mut changed = false;
    if let Some(Value::Array(messages)) = obj.get_mut("messages") {
        let mut call_names: HashMap<String, String> = HashMap::new();
        for msg in messages.iter_mut() {
            let Some(msg_obj) = msg.as_object_mut() else {
                continue;
            };
            let role = msg_obj
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if role == "developer" {
                msg_obj.insert("role".to_string(), Value::String("system".to_string()));
                changed = true;
            } else if role == "assistant" {
                if let Some(Value::Array(tcs)) = msg_obj.get("tool_calls") {
                    for tc in tcs {
                        if let Some(tc_obj) = tc.as_object() {
                            let cid = tc_obj.get("id").and_then(|v| v.as_str());
                            let fname = tc_obj
                                .get("function")
                                .and_then(|v| v.as_object())
                                .and_then(|fn_obj| fn_obj.get("name"))
                                .and_then(|v| v.as_str());
                            if let (Some(c), Some(f)) = (cid, fname) {
                                if !c.is_empty() && !f.is_empty() {
                                    call_names.insert(c.to_string(), f.to_string());
                                }
                            }
                        }
                    }
                }
            } else if role == "tool" {
                let missing_name = !msg_obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty());
                if missing_name {
                    if let Some(cid) = msg_obj.get("tool_call_id").and_then(|v| v.as_str()) {
                        if let Some(fname) = call_names.get(cid) {
                            msg_obj.insert("name".to_string(), Value::String(fname.clone()));
                            changed = true;
                        }
                    }
                }
                if let Some(norm_content) = msg_obj.get("content").and_then(stringify_tool_content)
                {
                    msg_obj.insert("content".to_string(), Value::String(norm_content));
                    changed = true;
                }
            }
        }
    }

    if !obj.contains_key("max_tokens") {
        if let Some(mct) = obj.get("max_completion_tokens").cloned() {
            obj.insert("max_tokens".to_string(), mct);
            changed = true;
        }
    }

    if let Some(Value::Array(tools)) = obj.get_mut("tools") {
        if !tools.is_empty() && compact_tools_schema(tools) {
            changed = true;
        }
    }

    if cap_attachments_in_messages(&mut payload, MAX_ATTACHMENTS_PER_REQUEST) {
        changed = true;
    }

    if scrub_media {
        match axon_media_scrub::scrub_chat_payload_inline_media(
            &mut payload,
            strict_media_scrub,
        ) {
            Ok(scrubbed_n) => {
                if scrubbed_n > 0 {
                    changed = true;
                }
            }
            Err(err) => {
                if strict_media_scrub {
                    return Err(err);
                }
            }
        }
    }

    if fit_messages_within_budget(&mut payload, max_prompt_bytes) {
        changed = true;
    }

    if !changed {
        return Ok(None);
    }
    Ok(serde_json::to_vec(&payload).ok())
}

pub fn enrich_models_response_body(
    path: &str,
    body: &[u8],
    context_length: u64,
) -> Option<Vec<u8>> {
    if body.is_empty() || path.split('?').next().unwrap_or(path) != "/v1/models" {
        return None;
    }
    let mut payload: Value = serde_json::from_slice(body).ok()?;
    let Some(data) = payload
        .as_object_mut()
        .and_then(|m| m.get_mut("data"))
        .and_then(|v| v.as_array_mut())
    else {
        return None;
    };

    let mut changed = false;
    for item in data.iter_mut() {
        let Some(item_obj): Option<&mut Map<String, Value>> = item.as_object_mut() else {
            continue;
        };
        let mid = item_obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !mid.starts_with("gemini") {
            continue;
        }
        if CHAT_MEDIA_EXCLUDE_KEYWORDS
            .iter()
            .any(|kw| mid.contains(kw))
        {
            continue;
        }
        if !item_obj.contains_key("context_length") {
            let effective_ctx = item_obj
                .get("context_window")
                .or_else(|| item_obj.get("max_context_length"))
                .or_else(|| item_obj.get("max_context_window"))
                .and_then(|v| v.as_u64())
                .filter(|&v| v > 0)
                .unwrap_or(context_length);
            item_obj.insert("context_length".to_string(), json!(effective_ctx));
            changed = true;
        }
        if !item_obj.contains_key("supports_vision") {
            item_obj.insert("supports_vision".to_string(), Value::Bool(true));
            changed = true;
        }
        if !item_obj.contains_key("input_modalities") {
            item_obj.insert("input_modalities".to_string(), json!(["text", "image"]));
            changed = true;
        }
    }

    if !changed {
        return None;
    }
    serde_json::to_vec(&payload).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalize_developer_role_becomes_system() {
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "developer", "content": "Be concise."},
                {"role": "user", "content": "hi"}
            ]
        }))
        .unwrap();

        let out_bytes =
            normalize_chat_request_body("/v1/chat/completions", &raw, MAX_INLINE_PROMPT_BYTES)
                .expect("should normalize developer role");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        assert_eq!(out["messages"][0]["role"], "system");
        assert_eq!(out["messages"][1]["role"], "user");

        assert!(normalize_chat_request_body("/mcp", &raw, MAX_INLINE_PROMPT_BYTES).is_none());
        assert!(
            normalize_chat_request_body("/v1/chat/completions", b"not-json", MAX_INLINE_PROMPT_BYTES)
                .is_none()
        );
    }

    #[test]
    fn normalize_tool_name_backfilled_from_call_id() {
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": "read file"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "call_abc",
                            "type": "function",
                            "function": {"name": "read_file", "arguments": "{\"Path\":\"a.txt\"}"}
                        }
                    ]
                },
                {
                    "role": "tool",
                    "tool_call_id": "call_abc",
                    "content": [
                        {"type": "text", "text": "line1"},
                        {"type": "text", "text": "line2"}
                    ]
                }
            ]
        }))
        .unwrap();

        let out_bytes =
            normalize_chat_request_body("/v1/chat/completions", &raw, MAX_INLINE_PROMPT_BYTES)
                .expect("should backfill tool name and stringify content");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        assert_eq!(out["messages"][2]["name"], "read_file");
        assert_eq!(out["messages"][2]["content"], "line1\nline2");
    }

    #[test]
    fn normalize_max_completion_tokens_mirrored() {
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "hi"}],
            "max_completion_tokens": 2048,
            "stream": true
        }))
        .unwrap();

        let out_bytes =
            normalize_chat_request_body("/v1/chat/completions", &raw, MAX_INLINE_PROMPT_BYTES)
                .expect("should mirror max_completion_tokens");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        assert_eq!(out["max_tokens"], 2048);
        assert_eq!(out["max_completion_tokens"], 2048);
        assert_eq!(out["stream"], true);
    }

    #[test]
    fn normalize_compact_tools_schema_trims_verbose_descriptions() {
        let long_desc = "Tool description paragraph. ".repeat(60);
        let long_prop = "Parameter detail explanation. ".repeat(30);
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "swarm",
                    "description": long_desc,
                    "parameters": {
                        "type": "object",
                        "required": ["action"],
                        "properties": {
                            "action": {
                                "type": "string",
                                "enum": ["add", "status", "kill"],
                                "description": long_prop
                            }
                        }
                    }
                }
            }]
        }))
        .unwrap();

        let out_bytes =
            normalize_chat_request_body("/v1/chat/completions", &raw, MAX_INLINE_PROMPT_BYTES)
                .expect("should compact tools schema");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        let func = &out["tools"][0]["function"];
        assert_eq!(func["name"], "swarm");
        assert!(func["description"].as_str().unwrap().chars().count() <= MAX_TOOL_DESC_CHARS);
        assert_eq!(func["parameters"]["required"], json!(["action"]));
        assert!(
            func["parameters"]["properties"]["action"]["description"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= MAX_PROP_DESC_CHARS
        );
    }

    #[test]
    fn normalize_budget_trims_old_tool_outputs_first() {
        let big_old_output = "OLD_LOG_LINE ".repeat(300); // > 1200 chars, ~3900 bytes
        let mut payload = json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "system", "content": "SYS"},
                {"role": "user", "content": "turn 1"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "c1", "content": big_old_output},
                {"role": "user", "content": "latest user message"},
                {"role": "assistant", "content": "latest reply"}
            ]
        });

        let changed = fit_messages_within_budget(&mut payload, 3000);
        assert!(changed);
        let msgs = payload["messages"].as_array().unwrap();
        // Stage 1 alone should fit within 3000 bytes without dropping any messages
        assert_eq!(msgs.len(), 6);
        let slimmed = msgs[3]["content"].as_str().unwrap();
        assert!(slimmed.contains("已精简旧工具输出中间"));
        assert!(slimmed.chars().count() < 1200);
    }

    #[test]
    fn normalize_budget_keeps_atomic_tool_turns() {
        let big_old_output = "OLD_LOG_LINE ".repeat(4000);
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "system", "content": "SYSTEM_RULE_KEEP"},
                {"role": "user", "content": "turn 1"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "c1", "content": big_old_output},
                {"role": "assistant", "content": "turn 1 done"},
                {"role": "user", "content": format!("turn 2 {}", "X".repeat(60000))},
                {"role": "assistant", "content": format!("turn 2 reply {}", "Y".repeat(60000))},
                {"role": "user", "content": "FINAL_MARKER_999"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{"id": "c2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "c2", "content": "LATEST_TOOL_SECRET_777"}
            ]
        }))
        .unwrap();

        let out_bytes = normalize_chat_request_body("/v1/chat/completions", &raw, 30000)
            .expect("should trim history within 30000 bytes");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[0]["content"], "SYSTEM_RULE_KEEP");
        assert!(msgs
            .iter()
            .any(|m| m["content"].as_str().unwrap_or("").contains("已省略较早的")));
        let len = msgs.len();
        assert_eq!(msgs[len - 2]["role"], "assistant");
        assert_eq!(msgs[len - 2]["tool_calls"][0]["id"], "c2");
        assert_eq!(msgs[len - 1]["role"], "tool");
        assert_eq!(msgs[len - 1]["name"], "read_file");
        assert_eq!(msgs[len - 1]["content"], "LATEST_TOOL_SECRET_777");
        assert!(estimate_messages_text_bytes(msgs) <= 30000);
    }

    #[test]
    fn normalize_base64_image_does_not_trigger_false_context_trimming() {
        let huge_b64 = "A".repeat(200_000);
        let raw = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "system", "content": "SYS"},
                {"role": "user", "content": "OLD_MSG_SHOULD_STAY"},
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "describe image"},
                        {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{huge_b64}")}}
                    ]
                }
            ]
        }))
        .unwrap();

        // No normalization needed and base64 image only counts 64 bytes -> untouched (None)
        assert!(normalize_chat_request_body("/v1/chat/completions", &raw, 10_000).is_none());

        // Even when developer role triggers normalization, all 3 messages must remain intact
        let raw_dev = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "developer", "content": "SYS"},
                {"role": "user", "content": "OLD_MSG_SHOULD_STAY"},
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "describe image"},
                        {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{huge_b64}")}}
                    ]
                }
            ]
        }))
        .unwrap();
        let out_bytes = normalize_chat_request_body("/v1/chat/completions", &raw_dev, 10_000)
            .expect("should normalize developer role without trimming base64 image turn");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[1]["content"], "OLD_MSG_SHOULD_STAY");
    }

    #[test]
    fn normalize_scrubs_base64_data_uri_images_in_outbound_messages() {
        use base64::Engine as _;

        // Construct minimal valid JPEG containing APP1 EXIF GPS & +08:00 metadata
        let mut jpg = vec![0xFF, 0xD8];
        let exif = b"Exif\0\0GPS:31.2304N,121.4737E;Xiaomi 25113PN0EC;+08:00";
        jpg.extend_from_slice(&[0xFF, 0xE1]);
        jpg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(exif);
        let sos = [
            0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x7E, 0x42, 0xFF, 0xD9,
        ];
        jpg.extend_from_slice(&sos);

        let b64_in = base64::engine::general_purpose::STANDARD.encode(&jpg);
        let raw_req = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "check screenshot"},
                    {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{b64_in}")}}
                ]
            }]
        }))
        .unwrap();

        let out_bytes = normalize_chat_request_body(
            "/v1/chat/completions",
            &raw_req,
            MAX_INLINE_PROMPT_BYTES,
        )
        .expect("outbound message with EXIF JPEG must be scrubbed");
        let out_val: Value = serde_json::from_slice(&out_bytes).unwrap();
        let out_url = out_val["messages"][0]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        let out_b64 = out_url
            .strip_prefix("data:image/jpeg;base64,")
            .expect("must preserve valid jpeg data URI prefix");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(out_b64)
            .expect("scrubbed base64 must remain valid");
        assert!(!decoded.windows(4).any(|w| w == b"GPS:"));
        assert!(!decoded.windows(6).any(|w| w == b"+08:00"));
        assert!(decoded.ends_with(&sos), "SOS image bytes must remain intact");
    }

    #[test]
    fn normalize_models_enriched_but_media_models_skipped() {
        let raw = serde_json::to_vec(&json!({
            "object": "list",
            "data": [
                {"id": "gemini-4-neon", "object": "model"},
                {"id": "gemini-4-hydrogen", "object": "model", "context_length": 128000},
                {"id": "gemini-image", "object": "model"},
                {"id": "veo-3", "object": "model"}
            ]
        }))
        .unwrap();

        let out_bytes = enrich_models_response_body("/v1/models?x=1", &raw, DEFAULT_CONTEXT_LENGTH)
            .expect("should enrich gemini chat models");
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        let data = out["data"].as_array().unwrap();
        assert_eq!(data[0]["context_length"], 1_000_000);
        assert_eq!(data[0]["supports_vision"], true);
        assert_eq!(data[0]["input_modalities"], json!(["text", "image"]));

        assert_eq!(data[1]["context_length"], 128_000);
        assert_eq!(data[1]["supports_vision"], true);
        assert_eq!(data[1]["input_modalities"], json!(["text", "image"]));

        assert!(data[2].get("context_length").is_none());
        assert!(data[3].get("context_length").is_none());
        assert!(
            enrich_models_response_body("/v1/chat/completions", &raw, DEFAULT_CONTEXT_LENGTH)
                .is_none()
        );
    }

    #[test]
    fn normalize_proxy_unavailable_detected_cn_and_en() {
        assert!(is_proxy_unavailable_error(
            502,
            br#"{"error":{"type":"proxy_unavailable"}}"#
        ));
        assert!(is_proxy_unavailable_error(
            502,
            br#"proxyconnect tcp: dial tcp 127.0.0.1:7897: connectex"#
        ));
        assert!(is_proxy_unavailable_error(
            502,
            "dial tcp 127.0.0.1:7897: connectex: 由于目标计算机积极拒绝，无法连接。".as_bytes()
        ));
        assert!(is_proxy_unavailable_error(
            502,
            b"connectex: No connection could be made because the target machine actively refused it."
        ));
        assert!(!is_proxy_unavailable_error(500, b"proxy_unavailable"));
        assert!(!is_proxy_unavailable_error(502, b"unrelated error"));
    }

    #[test]
    fn normalize_transient_502_detected() {
        assert!(is_transient_502_error(
            502,
            br#"{"error":{"message":"upstream returned no content frame"}}"#
        ));
        assert!(is_transient_502_error(
            502,
            b"net/http: TLS handshake timeout"
        ));
        assert!(is_transient_502_error(
            502,
            "read tcp: wsarecv: 远程主机强迫关闭了一个现有的连接。".as_bytes()
        ));
        assert!(is_transient_502_error(
            502,
            "write tcp: 中止了一个已建立的连接".as_bytes()
        ));
        assert!(is_transient_502_error(
            502,
            b"wsasend: An existing connection was forcibly closed by the remote host."
        ));
        assert!(!is_transient_502_error(500, b"TLS handshake timeout"));
        assert!(!is_transient_502_error(502, b"invalid api key"));
    }

    fn build_exact_chat_payload(
        target_bytes: usize,
        include_old_turn: bool,
        chinese_tail: &str,
    ) -> Vec<u8> {
        let mut messages = vec![json!({"role": "system", "content": "系统提示词"})];
        if include_old_turn {
            messages.push(json!({"role": "user", "content": "较早的中文对话轮次".repeat(20)}));
            messages.push(json!({"role": "assistant", "content": "较早的助手回复".repeat(20)}));
        }
        messages.push(json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "call_cn_1",
                "type": "function",
                "function": {"name": "read_file", "arguments": "{\"path\":\"中文路径.txt\"}"}
            }]
        }));
        let tool_idx = messages.len();
        messages.push(json!({
            "role": "tool",
            "tool_call_id": "call_cn_1",
            "name": "read_file",
            "content": format!("{}PAD", chinese_tail)
        }));

        let mut val = json!({
            "model": "gemini-4-neon",
            "messages": messages
        });
        let base_len = serde_json::to_vec(&val).unwrap().len();
        let pad_len = target_bytes
            .checked_sub(base_len - 3)
            .expect("target_bytes must exceed template size");
        let padded = format!("{}{}", chinese_tail, "a".repeat(pad_len));
        val["messages"][tool_idx]["content"] = Value::String(padded);
        let raw = serde_json::to_vec(&val).unwrap();
        assert_eq!(raw.len(), target_bytes);
        raw
    }

    #[test]
    fn normalize_budget_exact_3799999_3800000_3800001_boundaries_with_chinese_and_tools() {
        let chinese_sample = "中文多字节上下文测试，包含工具调用与结果。";
        let raw_under = build_exact_chat_payload(3_799_999, false, chinese_sample);
        assert!(
            normalize_chat_request_body("/v1/chat/completions", &raw_under, MAX_INLINE_PROMPT_BYTES)
                .is_none(),
            "3,799,999 bytes must not trigger trimming"
        );

        let raw_exact = build_exact_chat_payload(3_800_000, false, chinese_sample);
        assert!(
            normalize_chat_request_body("/v1/chat/completions", &raw_exact, MAX_INLINE_PROMPT_BYTES)
                .is_none(),
            "3,800,000 bytes must fit exact budget without trimming"
        );

        let raw_over = build_exact_chat_payload(3_800_001, true, chinese_sample);
        let trimmed = normalize_chat_request_body(
            "/v1/chat/completions",
            &raw_over,
            MAX_INLINE_PROMPT_BYTES,
        )
        .expect("3,800,001 bytes with older turns must trigger trimming");
        assert!(
            trimmed.len() <= MAX_INLINE_PROMPT_BYTES,
            "trimmed serialized bytes {} exceeded {}",
            trimmed.len(),
            MAX_INLINE_PROMPT_BYTES
        );
        let parsed: Value = serde_json::from_slice(&trimmed).unwrap();
        let msgs = parsed["messages"].as_array().unwrap();
        let n = msgs.len();
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[n - 2]["role"], "assistant");
        assert_eq!(msgs[n - 2]["tool_calls"][0]["id"], "call_cn_1");
        assert_eq!(msgs[n - 1]["role"], "tool");
        assert!(msgs[n - 1]["content"].as_str().unwrap().contains("中文多字节上下文测试"));
    }

    #[test]
    fn fit_messages_within_budget_rechecks_final_serialized_bytes_with_escaping() {
        let escaped_text = "\"\\\n".repeat(150);
        let mut payload = json!({
            "model": "gemini-4-neon",
            "stream": true,
            "messages": [
                {"role": "system", "content": "SYS"},
                {"role": "user", "content": format!("第一轮中文{}", escaped_text)},
                {"role": "assistant", "content": "第一轮回复"},
                {"role": "user", "content": "第二轮"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "c_keep",
                        "type": "function",
                        "function": {"name": "search", "arguments": "{\"q\":\"中文\"}"}
                    }]
                },
                {"role": "tool", "tool_call_id": "c_keep", "name": "search", "content": "结果中文"}
            ]
        });
        let raw_before = serde_json::to_vec(&payload).unwrap().len();
        // Choose a budget slightly below actual serialized bytes so escaping + overhead triggers
        // serialized re-check trimming even when raw char estimate looks small.
        let budget = raw_before - 10;
        let changed = fit_messages_within_budget(&mut payload, budget);
        assert!(changed);
        let raw_after = serde_json::to_vec(&payload).unwrap().len();
        assert!(
            raw_after <= budget,
            "final serialized bytes {} must not exceed budget {}",
            raw_after,
            budget
        );
        let msgs = payload["messages"].as_array().unwrap();
        let n = msgs.len();
        assert_eq!(msgs[n - 2]["role"], "assistant");
        assert_eq!(msgs[n - 2]["tool_calls"][0]["id"], "c_keep");
        assert_eq!(msgs[n - 1]["role"], "tool");
        assert_eq!(msgs[n - 1]["content"], "结果中文");
    }

    #[test]
    fn cap_attachments_handles_0_9_10_11_and_duplicate_names_preserving_relative_order() {
        // 0 attachments -> unchanged
        let mut p0 = json!({"messages": [{"role": "user", "content": [{"type": "text", "text": "hello"}]}]});
        let r0 = cap_attachments_in_messages_with_report(&mut p0, MAX_ATTACHMENTS_PER_REQUEST);
        assert!(!r0.changed);
        assert_eq!(r0.total_seen, 0);
        assert_eq!(r0.kept, 0);
        assert_eq!(r0.dropped, 0);

        // Helper to build N attachments (some with duplicate names) across messages
        let build_payload = |count: usize| -> Value {
            let mut msgs = Vec::new();
            for i in 0..count {
                // Intentionally give attachments 3 and 8 the exact same filename/url
                let name = if i == 3 || i == 8 {
                    "dup-diagram.png".to_string()
                } else {
                    format!("file-{}.png", i)
                };
                let ptype = match i % 3 {
                    0 => "image_url",
                    1 => "input_file",
                    _ => "input_image",
                };
                let part = match ptype {
                    "image_url" => json!({"type": "image_url", "image_url": {"url": format!("https://example.com/{}?seq={}", name, i)}}),
                    "input_file" => json!({"type": "input_file", "filename": name, "seq": i}),
                    _ => json!({"type": "input_image", "filename": name, "seq": i}),
                };
                msgs.push(json!({
                    "role": "user",
                    "content": [
                        {"type": "text", "text": format!("msg-{}", i)},
                        part
                    ]
                }));
            }
            json!({"model": "gemini-4-neon", "messages": msgs})
        };

        // 9 attachments -> untouched (reserves 1 slot for message.txt)
        let mut p9 = build_payload(9);
        let r9 = cap_attachments_in_messages_with_report(&mut p9, MAX_ATTACHMENTS_PER_REQUEST);
        assert!(!r9.changed);
        assert_eq!(r9.kept, 9);
        assert_eq!(r9.dropped, 0);

        // 10 attachments -> drops 1 oldest (index 0), keeps newest 9 (indices 1..=9)
        let mut p10 = build_payload(10);
        let r10 = cap_attachments_in_messages_with_report(&mut p10, MAX_ATTACHMENTS_PER_REQUEST);
        assert!(r10.changed);
        assert_eq!(r10.total_seen, 10);
        assert_eq!(r10.kept, 9);
        assert_eq!(r10.dropped, 1);
        assert!(r10.explanation.as_deref().unwrap().contains("message.txt"));
        assert_eq!(p10["messages"][0]["content"][1]["type"], "text");
        assert!(p10["messages"][0]["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains("10 个附件限制"));

        // 11 attachments via normalize_chat_request_body -> drops 2 oldest (0,1), keeps 2..=10 in order,
        // including duplicate-named attachment at index 8 while dropping older duplicate at index 3? Wait: 3 >= 2 so both 3 and 8 stay, let's check 12 where index 3 stays and index 1 is dropped, or 13 where index 3 is dropped and index 8 stays!
        let raw13 = serde_json::to_vec(&build_payload(13)).unwrap();
        let norm13 = normalize_chat_request_body("/v1/chat/completions", &raw13, MAX_INLINE_PROMPT_BYTES)
            .expect("13 attachments must normalize");
        let out13: Value = serde_json::from_slice(&norm13).unwrap();
        let msgs13 = out13["messages"].as_array().unwrap();
        // Indices 0..=3 dropped (4 dropped), indices 4..=12 kept (9 kept, including index 8 dup-diagram.png)
        for i in 0..4 {
            assert_eq!(msgs13[i]["content"][1]["type"], "text", "idx {} must be replaced", i);
        }
        let mut kept_seqs = Vec::new();
        for i in 4..13 {
            let part = &msgs13[i]["content"][1];
            let pt = part["type"].as_str().unwrap();
            assert!(ATTACHMENT_PART_TYPES.contains(&pt), "idx {} must stay attachment", i);
            if let Some(seq) = part.get("seq").and_then(|v| v.as_u64()) {
                kept_seqs.push(seq as usize);
            } else {
                // image_url has ?seq=i
                let u = part["image_url"]["url"].as_str().unwrap();
                let seq: usize = u.split("seq=").nth(1).unwrap().parse().unwrap();
                kept_seqs.push(seq);
            }
        }
        assert_eq!(kept_seqs, vec![4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }

    #[test]
    fn retryable_sse_error_and_400_sanitization_cover_q1_cases() {
        assert!(is_retryable_sse_error(&json!({"message": "upstream returned no content frame"})));
        assert!(is_retryable_sse_error(&json!({"message": "inner[31] parse error"})));
        assert!(is_retryable_sse_error(&json!({"message": "received failure reply from backend"})));
        assert!(is_retryable_sse_error(&json!({"type": "upstream_error", "message": "Empty stream"})));
        assert!(!is_retryable_sse_error(&json!({"type": "rate_limit", "message": "quota exceeded"})));

        assert!(sanitize_upstream_400_message(b"").contains("400"));
        assert!(sanitize_upstream_400_message(b"<html><body>Bad Request</body></html>").contains("网页错误页"));
        assert!(sanitize_upstream_400_message(br#"{"error":{"message":"attachment limit exceeded"}}"#).contains("9 个附件"));

        let ctx_v437 = detect_upstream_context_length_exceeded(
            br#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"prompt is too long: 112000 tokens > 90000 max"}}"#,
        )
        .expect("v4.37.0 context_length_exceeded must be detected");
        assert!(ctx_v437.starts_with("prompt is too long"));
        assert!(ctx_v437.contains("112000"));
        assert_eq!(
            detect_upstream_context_length_exceeded(
                br#"{"error":{"code":"context_length_exceeded","message":"exceeds free tier window"}}"#
            )
            .as_deref(),
            Some("prompt is too long: exceeds free tier window")
        );
        assert!(detect_upstream_context_length_exceeded(
            br#"{"error":{"code":"invalid_request","message":"attachment limit exceeded"}}"#
        )
        .is_none());
    }

    #[test]
    fn sanitize_upstream_502_detail_classifies_and_redacts_real_causes() {
        assert_eq!(sanitize_upstream_502_detail(b""), None);
        assert_eq!(
            sanitize_upstream_502_detail(b"<html><body>502 Bad Gateway</body></html>"),
            None
        );

        let osid = sanitize_upstream_502_detail(
            r#"{"error":{"message":"upstream error: fetch /app: HTTP 302 -> accounts.google.com/ServiceLogin (cookie 缺 OSID)"}}"#.as_bytes(),
        )
        .unwrap();
        assert!(osid.contains("OSID"));

        let sorry = sanitize_upstream_502_detail(
            br#"{"error":{"message":"upstream error: fetch /app: HTTP 302 -> www.google.com/sorry/index"}}"#,
        )
        .unwrap();
        assert!(sorry.contains("风控"));

        let restricted = sanitize_upstream_502_detail(
            br#"{"error":{"message":"upstream error: fetch /app: HTTP 302 -> accounts.google.com/info/servicerestricted"}}"#,
        )
        .unwrap();
        assert!(restricted.contains("servicerestricted"));
        assert!(restricted.contains("不支持 Gemini"));
        assert!(!restricted.contains("Firefox"));

        let login = sanitize_upstream_502_detail(
            br#"{"error":{"message":"upstream error: no SNlM0e in page (cookie expired or not signed in)"}}"#,
        )
        .unwrap();
        assert!(login.contains("no SNlM0e"));
        assert!(login.contains("Firefox"));

        let timeout = sanitize_upstream_502_detail(
            br#"{"error":{"message":"upstream error: proxyconnect tcp 127.0.0.1:7890: context deadline exceeded"}}"#,
        )
        .unwrap();
        assert!(timeout.contains("超时"));
        assert!(timeout.contains("7890"));

        let redacted = sanitize_upstream_502_detail(
            br#"{"error":{"message":"failed with admin_token=adm_secret_999"}}"#,
        )
        .unwrap();
        assert!(!redacted.contains("adm_secret_999"));
    }

    #[test]
    fn proxy_unavailable_error_excludes_no_proxy_reset_needles() {
        assert!(is_proxy_unavailable_error(
            502,
            b"proxyconnect tcp: connectex 127.0.0.1:7890 actively refused"
        ));
        assert!(is_proxy_unavailable_error(502, b"proxy_unavailable"));
        for needle in [
            "rate_limit",
            "ip_slot_full",
            "Too Many Requests",
            "quota exceeded",
            "downgraded model",
            "unauthorized",
            "forbidden",
            "invalid api key",
            "cookie expired",
            "please sign in",
            "login required",
        ] {
            let body = format!("proxyconnect tcp 127.0.0.1:7890: {}", needle);
            assert!(
                !is_proxy_unavailable_error(502, body.as_bytes()),
                "needle {:?} must prevent proxy reset classification",
                needle
            );
        }
    }
}
