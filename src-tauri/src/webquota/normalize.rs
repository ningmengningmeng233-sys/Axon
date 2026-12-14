use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};

pub const DEFAULT_CONTEXT_LENGTH: u64 = 1_000_000;
/// 最终转发预算：规范化与裁剪后允许发往上游网关的最终 JSON 序列化字节硬上限（3.8 MB）。
/// 与 `relay.rs` 中的入口读取上限 `MAX_RELAY_BODY_BYTES`（7,600,000 字节）严格区分。
pub const MAX_INLINE_PROMPT_BYTES: usize = 3_800_000;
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

pub fn is_proxy_unavailable_error(status: u16, body: &[u8]) -> bool {
    if status != 502 {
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
        || contains_bytes(body, "远程主机强迫关闭".as_bytes())
        || contains_bytes(body, "中止了一个已建立的连接".as_bytes())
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

pub fn normalize_chat_request_body(
    path: &str,
    body: &[u8],
    max_prompt_bytes: usize,
) -> Option<Vec<u8>> {
    if body.is_empty() || path.split('?').next().unwrap_or(path) != "/v1/chat/completions" {
        return None;
    }
    let mut payload: Value = serde_json::from_slice(body).ok()?;
    let Some(obj) = payload.as_object_mut() else {
        return None;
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

    if fit_messages_within_budget(&mut payload, max_prompt_bytes) {
        changed = true;
    }

    if !changed {
        return None;
    }
    serde_json::to_vec(&payload).ok()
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
            item_obj.insert("context_length".to_string(), json!(context_length));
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
}
