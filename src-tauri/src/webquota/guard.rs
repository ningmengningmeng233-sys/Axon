use crate::config::GuardMode;
use crate::webquota::normalize::is_retryable_sse_error;
use bytes::Bytes;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_RELAY_UPSTREAM_ATTEMPTS: u8 = 2;
pub const MAX_NON_IDEMPOTENT_UPSTREAM_ATTEMPTS: u8 = 1;
pub const MAX_TOOL_CALLS: usize = 16;
pub const MAX_TOOL_ARGS_TOTAL_BYTES: usize = 256 * 1024;

pub const FENCE_NUDGE_TEXT: &str = concat!(
    "[System reminder: Do NOT invoke any native/internal default_api function call — ",
    "the web backend silently drops native function calls and returns an empty response. ",
    "To call any tool, output visible text with a fenced block:\n",
    "```tool_call\n{\"name\": \"tool_name\", \"arguments\": {...}}\n```\n",
    "Otherwise reply directly in visible plain text.]"
);

pub const PLAIN_TEXT_ESCAPE_TEXT: &str = concat!(
    "[System reminder: Tool calls are disabled for this recovery turn. ",
    "Reply directly to the user in clear visible plain text (if you need clarification, ask directly in plain text).]"
);

const TERMINAL_BODY_NEEDLES: &[&[u8]] = &[
    b"ip_slot_full",
    b"concurrent",
    b"rate_limit",
    b"too many requests",
    b"unauthorized",
    b"forbidden",
    b"invalid api key",
];

fn contains_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// 请求级上游尝试账本：
/// - 非幂等请求（如 `POST`）在中继侧总上游发出次数严格 `<= 1`；只读幂等请求（如 `GET`）严格 `<= 2`；
/// - 一旦已向客户端刷出响应头、心跳或首个数据块（`headers_flushed == true`），永久禁止任何重试；
/// - 遇到 `400/401/403/429` 或剩余截止时间为 0 时立即停手。
#[derive(Debug, Clone)]
pub struct AttemptLedger {
    attempts_issued: u8,
    max_attempts: u8,
    committed: bool,
    halted: bool,
    halt_reason: Option<String>,
}

impl Default for AttemptLedger {
    fn default() -> Self {
        Self {
            attempts_issued: 0,
            max_attempts: MAX_RELAY_UPSTREAM_ATTEMPTS,
            committed: false,
            halted: false,
            halt_reason: None,
        }
    }
}

impl AttemptLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn new_for_method(is_safe_idempotent: bool) -> Self {
        Self {
            max_attempts: if is_safe_idempotent {
                MAX_RELAY_UPSTREAM_ATTEMPTS
            } else {
                MAX_NON_IDEMPOTENT_UPSTREAM_ATTEMPTS
            },
            ..Self::default()
        }
    }

    pub fn try_acquire(
        &mut self,
        headers_flushed: bool,
        status_hint: Option<u16>,
        remaining_deadline: Duration,
    ) -> bool {
        if headers_flushed {
            self.committed = true;
            return false;
        }
        if self.committed || self.halted {
            return false;
        }
        if let Some(code) = status_hint {
            if matches!(code, 400 | 401 | 403 | 429) {
                self.halted = true;
                self.halt_reason = Some(format!("http_{}", code));
                return false;
            }
        }
        if remaining_deadline.is_zero() {
            self.halted = true;
            self.halt_reason = Some("deadline_expired".to_string());
            return false;
        }
        if self.attempts_issued >= self.max_attempts {
            return false;
        }
        self.attempts_issued += 1;
        true
    }

    pub fn attempts(&self) -> u8 {
        self.attempts_issued
    }

    pub fn mark_headers_flushed(&mut self) {
        self.committed = true;
    }

    pub fn is_headers_flushed(&self) -> bool {
        self.committed
    }

    pub fn mark_halted(&mut self, reason: impl Into<String>) {
        self.halted = true;
        if self.halt_reason.is_none() {
            self.halt_reason = Some(reason.into());
        }
    }

    pub fn halt_reason(&self) -> Option<&str> {
        self.halt_reason.as_deref()
    }

    pub fn check_terminal_error(&mut self, status: u16, body: &[u8]) -> bool {
        if matches!(status, 400 | 401 | 403 | 429) {
            self.mark_halted(format!("http_{}", status));
            return true;
        }
        if !body.is_empty()
            && TERMINAL_BODY_NEEDLES
                .iter()
                .any(|n| contains_ascii_ignore_case(body, n))
        {
            self.mark_halted("slot_or_auth_or_rate_limit");
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolContractSpec {
    AutoOrNone,
    RequiredAny(HashSet<String>),
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamOutcome {
    Ok,
    IncompleteStream,
    GuardContractError(String),
    EmptyFrameDefaultApiTrap,
    UpstreamError(u16),
}

pub fn extract_declared_tool_names(payload: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(tools) = payload.get("tools").and_then(|v| v.as_array()) else {
        return out;
    };
    for spec in tools {
        let Some(obj) = spec.as_object() else {
            continue;
        };
        let fn_obj = obj
            .get("function")
            .and_then(|v| v.as_object())
            .unwrap_or(obj);
        if let Some(name) = fn_obj.get("name").and_then(|v| v.as_str()) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                out.insert(trimmed.to_string());
            }
        }
    }
    out
}

pub fn parse_tool_contract_spec(payload: &Value) -> ToolContractSpec {
    let Some(tc) = payload.get("tool_choice") else {
        return ToolContractSpec::AutoOrNone;
    };
    match tc {
        Value::String(s) => {
            if s.trim().eq_ignore_ascii_case("required") {
                ToolContractSpec::RequiredAny(extract_declared_tool_names(payload))
            } else {
                ToolContractSpec::AutoOrNone
            }
        }
        Value::Object(obj) => {
            let named = obj
                .get("function")
                .and_then(|f| f.get("name"))
                .or_else(|| obj.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(name) = named {
                ToolContractSpec::Named(name.to_string())
            } else {
                ToolContractSpec::RequiredAny(extract_declared_tool_names(payload))
            }
        }
        _ => ToolContractSpec::AutoOrNone,
    }
}

/// 校验返回工具名列表是否满足请求的 `ToolContractSpec`（与 `GuardMode::Observe` 解耦，始终强制校验）。
pub fn validate_tool_contract(
    spec: &ToolContractSpec,
    returned_tool_names: &[String],
) -> Result<(), String> {
    match spec {
        ToolContractSpec::AutoOrNone => {
            if returned_tool_names.iter().any(|n| n.trim().is_empty()) {
                return Err("missing_function_name".to_string());
            }
            Ok(())
        }
        ToolContractSpec::RequiredAny(allowed) => {
            if returned_tool_names.is_empty() {
                return Err("required_tool_call_missing".to_string());
            }
            for name in returned_tool_names {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Err("missing_function_name".to_string());
                }
                if !allowed.is_empty() && !allowed.contains(trimmed) {
                    return Err(format!("undeclared_tool:{}", trimmed));
                }
            }
            Ok(())
        }
        ToolContractSpec::Named(expected) => {
            if returned_tool_names.is_empty() {
                return Err(format!("named_tool_call_missing:{}", expected));
            }
            for name in returned_tool_names {
                let trimmed = name.trim();
                if trimmed != expected {
                    return Err(format!(
                        "wrong_named_tool:expected={},got={}",
                        expected, trimmed
                    ));
                }
            }
            Ok(())
        }
    }
}

/// 校验单个完整 `tool_calls` 数组的结构完整性（ID 非空无重复、工具已声明、参数为合法 JSON 对象）与工具名契约。
pub fn validate_tool_calls_list(
    tool_calls: &[Value],
    spec: &ToolContractSpec,
    declared_tools: &HashSet<String>,
) -> Result<(), String> {
    if tool_calls.is_empty() {
        return validate_tool_contract(spec, &[]);
    }
    if tool_calls.len() > MAX_TOOL_CALLS {
        return Err("too_many_tool_calls".to_string());
    }

    let mut seen_ids = HashSet::with_capacity(tool_calls.len());
    let mut returned_names = Vec::with_capacity(tool_calls.len());
    let mut total_args_bytes = 0usize;

    for (idx, tc) in tool_calls.iter().enumerate() {
        let Some(obj) = tc.as_object() else {
            return Err(format!("invalid_call_item_{}", idx));
        };
        let cid = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if cid.is_empty() {
            return Err(format!("missing_call_id_{}", idx));
        }
        if !seen_ids.insert(cid.to_string()) {
            return Err(format!("duplicate_call_id:{}", cid));
        }
        let Some(fn_obj) = obj.get("function").and_then(|v| v.as_object()) else {
            return Err(format!("missing_function_{}", idx));
        };
        let fname = fn_obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if fname.is_empty() {
            return Err(format!("missing_function_name_{}", idx));
        }
        if !declared_tools.is_empty() && !declared_tools.contains(fname) {
            return Err(format!("undeclared_tool:{}", fname));
        }

        match fn_obj.get("arguments") {
            Some(Value::String(raw_args)) => {
                total_args_bytes = total_args_bytes.saturating_add(raw_args.len());
                if total_args_bytes > MAX_TOOL_ARGS_TOTAL_BYTES {
                    return Err("tool_args_size_exceeded".to_string());
                }
                let parsed: Value = serde_json::from_str(raw_args)
                    .map_err(|_| format!("invalid_arguments_json_{}", idx))?;
                if !parsed.is_object() {
                    return Err(format!("arguments_not_object_{}", idx));
                }
            }
            Some(Value::Object(map)) => {
                let encoded = serde_json::to_string(map)
                    .map_err(|_| format!("invalid_arguments_object_{}", idx))?;
                total_args_bytes = total_args_bytes.saturating_add(encoded.len());
                if total_args_bytes > MAX_TOOL_ARGS_TOTAL_BYTES {
                    return Err("tool_args_size_exceeded".to_string());
                }
            }
            _ => return Err(format!("invalid_arguments_type_{}", idx)),
        }

        returned_names.push(fname.to_string());
    }

    validate_tool_contract(spec, &returned_names)
}

/// 校验非流式 OpenAI `chat.completion` JSON 响应的工具契约。
pub fn validate_nonstream_completion_contract(
    completion: &Value,
    spec: &ToolContractSpec,
    declared_tools: &HashSet<String>,
) -> Result<(), String> {
    let tool_calls_opt = completion
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c0| c0.get("message"))
        .and_then(|m| m.get("tool_calls"))
        .and_then(|v| v.as_array());

    match tool_calls_opt {
        Some(tcs) if !tcs.is_empty() => validate_tool_calls_list(tcs, spec, declared_tools),
        _ => validate_tool_contract(spec, &[]),
    }
}

fn append_trailing_reminder(messages: &mut Vec<Value>, reminder: &str) {
    if let Some(last_obj) = messages.last_mut().and_then(|m| m.as_object_mut()) {
        if last_obj.get("role").and_then(|v| v.as_str()) == Some("user") {
            if let Some(existing_str) = last_obj
                .get("content")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
            {
                last_obj.insert(
                    "content".to_string(),
                    Value::String(format!("{}\n\n{}", existing_str, reminder)),
                );
                return;
            }
            if let Some(parts) = last_obj.get_mut("content").and_then(|v| v.as_array_mut()) {
                parts.push(json!({
                    "type": "text",
                    "text": format!("\n\n{}", reminder),
                }));
                return;
            }
        }
    }
    messages.push(json!({
        "role": "user",
        "content": reminder,
    }));
}

/// 构造 `default_api` 空尾两级逃生请求载荷：
/// - `stage == 1`：转单次非流式（`stream = false`，移除 `stream_options`），保留完整 `tools` 与 `tool_choice`，
///   并在末尾追加禁 `default_api` 围栏提醒；
/// - `stage == 2`：若 `spec` 为 `RequiredAny` 或 `Named`，**绝不剥离 `tools` 降级成纯文本**（返回 `None`）；
///   仅在 `AutoOrNone` 下允许生成纯文本恢复载荷。
pub fn build_default_api_escape_payload(
    original: &Value,
    spec: &ToolContractSpec,
    stage: u8,
) -> Option<Value> {
    if !matches!(stage, 1 | 2) {
        return None;
    }
    let obj = original.as_object()?;
    if !obj.get("messages").is_some_and(|v| v.is_array()) {
        return None;
    }

    if stage == 2 && matches!(spec, ToolContractSpec::RequiredAny(_) | ToolContractSpec::Named(_)) {
        return None;
    }

    let mut cloned = original.clone();
    let out_obj = cloned.as_object_mut()?;
    out_obj.insert("stream".to_string(), Value::Bool(false));
    out_obj.remove("stream_options");

    if stage == 1 {
        let has_tools = out_obj
            .get("tools")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
        if has_tools {
            if let Some(msgs) = out_obj.get_mut("messages").and_then(|v| v.as_array_mut()) {
                append_trailing_reminder(msgs, FENCE_NUDGE_TEXT);
            }
        }
    } else {
        // stage == 2 under AutoOrNone
        out_obj.remove("tools");
        out_obj.remove("tool_choice");
        if let Some(msgs) = out_obj.get_mut("messages").and_then(|v| v.as_array_mut()) {
            append_trailing_reminder(msgs, PLAIN_TEXT_ESCAPE_TEXT);
        }
    }

    Some(cloned)
}

#[derive(Debug, Default, Clone)]
struct ToolCallSlot {
    id: String,
    call_type: String,
    name: String,
    arguments: String,
}

/// 增量 SSE 帧检查与工具调用聚合器（严禁伪造 `data: [DONE]`）。
#[derive(Debug, Default)]
pub struct SseStreamInspector {
    line_buf: Vec<u8>,
    data_lines: Vec<String>,
    saw_done: bool,
    saw_content: bool,
    saw_tool_calls: bool,
    saw_error_frame: bool,
    saw_retryable_empty_error: bool,
    finish_reason: Option<String>,
    slots: BTreeMap<(usize, usize), ToolCallSlot>,
    total_args_bytes: usize,
    overflowed: bool,
}

impl SseStreamInspector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn saw_done(&self) -> bool {
        self.saw_done
    }

    pub fn saw_output(&self) -> bool {
        self.saw_content || self.saw_tool_calls
    }

    pub fn saw_retryable_empty_error(&self) -> bool {
        self.saw_retryable_empty_error
    }

    pub fn feed_chunk(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        self.line_buf.extend_from_slice(chunk);
        while let Some(nl_pos) = self.line_buf.iter().position(|&b| b == b'\n') {
            let mut raw_line: Vec<u8> = self.line_buf.drain(..=nl_pos).collect();
            while matches!(raw_line.last(), Some(b'\n' | b'\r')) {
                raw_line.pop();
            }
            let line = String::from_utf8_lossy(&raw_line).into_owned();
            self.handle_line(&line);
        }
        if self.line_buf.len() > 256 * 1024 {
            self.overflowed = true;
            self.line_buf.clear();
        }
    }

    fn handle_line(&mut self, line: &str) {
        if line.is_empty() {
            if !self.data_lines.is_empty() {
                self.dispatch_event();
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(payload.to_string());
        }
    }

    fn dispatch_event(&mut self) {
        let data_str = self.data_lines.join("\n");
        self.data_lines.clear();
        let trimmed = data_str.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == "[DONE]" {
            self.saw_done = true;
            return;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };
        if let Some(err_val) = obj.get("error") {
            if !err_val.is_null() {
                self.saw_error_frame = true;
                if is_retryable_sse_error(err_val) {
                    self.saw_retryable_empty_error = true;
                }
                return;
            }
        }
        let Some(choices) = obj.get("choices").and_then(|v| v.as_array()) else {
            return;
        };
        for ch in choices {
            let Some(ch_obj) = ch.as_object() else {
                continue;
            };
            let c_idx = ch_obj
                .get("index")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            if let Some(fr) = ch_obj
                .get("finish_reason")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                self.finish_reason = Some(fr.to_string());
            }
            if let Some(delta) = ch_obj.get("delta").and_then(|v| v.as_object()) {
                if delta
                    .get("content")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty())
                {
                    self.saw_content = true;
                }
                if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                    if !tcs.is_empty() {
                        self.saw_tool_calls = true;
                        self.feed_tool_deltas(c_idx, tcs);
                    }
                }
            }
            if let Some(msg) = ch_obj.get("message").and_then(|v| v.as_object()) {
                if msg
                    .get("content")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty())
                {
                    self.saw_content = true;
                }
                if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                    if !tcs.is_empty() {
                        self.saw_tool_calls = true;
                        self.feed_tool_deltas(c_idx, tcs);
                    }
                }
            }
        }
    }

    fn feed_tool_deltas(&mut self, choice_idx: usize, delta_calls: &[Value]) {
        for item in delta_calls {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let t_idx = obj
                .get("index")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let key = (choice_idx, t_idx);
            if !self.slots.contains_key(&key) {
                if self.slots.len() >= MAX_TOOL_CALLS {
                    self.overflowed = true;
                    continue;
                }
                self.slots.insert(
                    key,
                    ToolCallSlot {
                        id: String::new(),
                        call_type: "function".to_string(),
                        name: String::new(),
                        arguments: String::new(),
                    },
                );
            }
            let Some(slot) = self.slots.get_mut(&key) else {
                continue;
            };
            if let Some(id_part) = obj.get("id").and_then(|v| v.as_str()) {
                slot.id.push_str(id_part);
            }
            if let Some(t_str) = obj
                .get("type")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                slot.call_type = t_str.to_string();
            }
            if let Some(fn_obj) = obj.get("function").and_then(|v| v.as_object()) {
                if let Some(n_part) = fn_obj.get("name").and_then(|v| v.as_str()) {
                    slot.name.push_str(n_part);
                }
                if let Some(a_part) = fn_obj.get("arguments").and_then(|v| v.as_str()) {
                    self.total_args_bytes = self.total_args_bytes.saturating_add(a_part.len());
                    if self.total_args_bytes > MAX_TOOL_ARGS_TOTAL_BYTES {
                        self.overflowed = true;
                    } else {
                        slot.arguments.push_str(a_part);
                    }
                }
            }
        }
    }

    pub fn materialize_tool_calls(&self) -> Vec<Value> {
        self.slots
            .values()
            .map(|slot| {
                json!({
                    "id": slot.id,
                    "type": slot.call_type,
                    "function": {
                        "name": slot.name,
                        "arguments": slot.arguments,
                    }
                })
            })
            .collect()
    }

    pub fn returned_tool_names(&self) -> Vec<String> {
        self.slots.values().map(|s| s.name.clone()).collect()
    }

    fn flush_trailing_buffer(&mut self) {
        if !self.line_buf.is_empty() {
            let mut rem = std::mem::take(&mut self.line_buf);
            while matches!(rem.last(), Some(b'\n' | b'\r')) {
                rem.pop();
            }
            let line = String::from_utf8_lossy(&rem).into_owned();
            self.handle_line(&line);
        }
        if !self.data_lines.is_empty() {
            self.dispatch_event();
        }
    }

    pub fn finalize(&mut self, spec: &ToolContractSpec, guard_mode: GuardMode) -> StreamOutcome {
        let empty = HashSet::new();
        self.finalize_with_declared(spec, &empty, guard_mode)
    }

    pub fn finalize_with_declared(
        &mut self,
        spec: &ToolContractSpec,
        declared_tools: &HashSet<String>,
        guard_mode: GuardMode,
    ) -> StreamOutcome {
        self.flush_trailing_buffer();

        if !self.saw_content
            && !self.saw_tool_calls
            && (self.saw_retryable_empty_error || self.saw_done)
        {
            return StreamOutcome::EmptyFrameDefaultApiTrap;
        }

        if self.saw_error_frame {
            return StreamOutcome::UpstreamError(502);
        }

        // 未收到上游真实 `data: [DONE]` 帧：严禁伪造补发，一律记为 IncompleteStream
        if !self.saw_done {
            return StreamOutcome::IncompleteStream;
        }

        if self.overflowed {
            return StreamOutcome::GuardContractError("tool_args_size_exceeded".to_string());
        }

        if guard_mode != GuardMode::Off {
            let calls = self.materialize_tool_calls();
            if !calls.is_empty() {
                if let Err(err) = validate_tool_calls_list(&calls, spec, declared_tools) {
                    return StreamOutcome::GuardContractError(err);
                }
            } else if let Err(err) = validate_tool_contract(spec, &[]) {
                return StreamOutcome::GuardContractError(err);
            }
        }

        StreamOutcome::Ok
    }
}

/// 将单次非流式 OpenAI `chat.completion` JSON 转换为标准 SSE 帧序列（末尾含 `data: [DONE]\n\n`）。
pub fn completion_json_to_sse_bytes(completion: &Value) -> Option<Bytes> {
    let choice0 = completion.get("choices")?.get(0)?.as_object()?;
    let message = choice0.get("message")?.as_object()?;
    let content = message
        .get("content")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let reasoning = message
        .get("reasoning_content")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let tool_calls = message
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty());

    if content.is_none() && tool_calls.is_none() {
        return None;
    }

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let chunk_id = completion
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("chatcmpl-escape-{}", now_sec));
    let created = completion
        .get("created")
        .and_then(|v| v.as_u64())
        .unwrap_or(now_sec);
    let model = completion
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let make_event = |delta: Value, finish_reason: Option<&str>, usage: Option<&Value>| -> String {
        let mut frame = json!({
            "id": chunk_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason,
            }],
        });
        if let (Some(u), Some(f_obj)) = (usage, frame.as_object_mut()) {
            f_obj.insert("usage".to_string(), u.clone());
        }
        format!("data: {}\n\n", serde_json::to_string(&frame).unwrap_or_default())
    };

    let mut out = String::with_capacity(512);
    out.push_str(&make_event(json!({"role": "assistant"}), None, None));
    if let Some(r_txt) = reasoning {
        out.push_str(&make_event(json!({"reasoning_content": r_txt}), None, None));
    }
    if let Some(c_txt) = content {
        out.push_str(&make_event(json!({"content": c_txt}), None, None));
    }
    if let Some(tcs) = tool_calls {
        let mut indexed = Vec::with_capacity(tcs.len());
        for (idx, tc) in tcs.iter().enumerate() {
            let Some(tc_obj) = tc.as_object() else {
                continue;
            };
            let mut item = json!({
                "index": idx,
                "type": tc_obj.get("type").and_then(|v| v.as_str()).unwrap_or("function"),
                "function": tc_obj.get("function").cloned().unwrap_or_else(|| json!({})),
            });
            if let (Some(id_val), Some(it_obj)) = (tc_obj.get("id"), item.as_object_mut()) {
                it_obj.insert("id".to_string(), id_val.clone());
            }
            indexed.push(item);
        }
        if !indexed.is_empty() {
            out.push_str(&make_event(json!({"tool_calls": indexed}), None, None));
        }
    }

    let finish_reason = choice0
        .get("finish_reason")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(if tool_calls.is_some() {
            "tool_calls"
        } else {
            "stop"
        });
    let usage = completion.get("usage").filter(|u| u.is_object());
    out.push_str(&make_event(json!({}), Some(finish_reason), usage));
    out.push_str("data: [DONE]\n\n");
    Some(Bytes::from(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_never_retries_after_headers_flushed_and_marks_missing_done_incomplete() {
        let mut ledger = AttemptLedger::new();
        assert!(ledger.try_acquire(false, None, Duration::from_secs(30)));
        assert_eq!(ledger.attempts(), 1);
        // Once headers or first chunk flushed, second attempt MUST be permanently denied
        assert!(!ledger.try_acquire(true, None, Duration::from_secs(30)));
        assert!(!ledger.try_acquire(false, None, Duration::from_secs(30)));
        assert_eq!(ledger.attempts(), 1);

        // SSE stream ending mid-way without `data: [DONE]` must return IncompleteStream and never fabricate `[DONE]`
        let partial_sse =
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"}}]}\n\n";
        let mut inspector = SseStreamInspector::new();
        inspector.feed_chunk(partial_sse);
        let outcome = inspector.finalize(&ToolContractSpec::AutoOrNone, GuardMode::Observe);
        assert_eq!(outcome, StreamOutcome::IncompleteStream);
        assert!(!inspector.saw_done());
    }

    #[test]
    fn observe_mode_still_enforces_required_and_named_tool_contract_with_422() {
        let allowed: HashSet<String> = ["read_file".to_string(), "list_dir".to_string()]
            .into_iter()
            .collect();
        let req_spec = ToolContractSpec::RequiredAny(allowed);
        // Empty tool list when tool_choice == "required" -> contract error
        assert!(validate_tool_contract(&req_spec, &[]).is_err());
        // Undeclared tool -> contract error
        assert!(validate_tool_contract(&req_spec, &["exec_cmd".to_string()]).is_err());
        // Valid declared tool -> ok
        assert!(validate_tool_contract(&req_spec, &["read_file".to_string()]).is_ok());

        let named_spec = ToolContractSpec::Named("read_file".to_string());
        // Named("read_file") receiving ["read_file", "list_dir"] -> must fail!
        assert!(
            validate_tool_contract(
                &named_spec,
                &["read_file".to_string(), "list_dir".to_string()]
            )
            .is_err()
        );
        assert!(validate_tool_contract(&named_spec, &[]).is_err());
        assert!(validate_tool_contract(&named_spec, &["read_file".to_string()]).is_ok());

        // Decoupled from GuardMode::Observe: full SSE plain-text reply under RequiredAny still yields GuardContractError
        let plain_sse = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"我直接用文字回答\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut inspector = SseStreamInspector::new();
        inspector.feed_chunk(plain_sse.as_bytes());
        match inspector.finalize(&req_spec, GuardMode::Observe) {
            StreamOutcome::GuardContractError(_) => {}
            other => panic!("expected GuardContractError under Observe mode, got {:?}", other),
        }
    }

    #[test]
    fn ledger_caps_total_attempts_at_two_and_stops_on_4xx_or_expired_deadline() {
        let mut ledger = AttemptLedger::new();
        assert!(ledger.try_acquire(false, None, Duration::from_secs(10)));
        assert!(ledger.try_acquire(false, Some(502), Duration::from_secs(8)));
        // 3rd attempt strictly forbidden
        assert!(!ledger.try_acquire(false, None, Duration::from_secs(5)));
        assert_eq!(ledger.attempts(), 2);

        for code in [400u16, 401, 403, 429] {
            let mut l4 = AttemptLedger::new();
            assert!(l4.try_acquire(false, None, Duration::from_secs(10)));
            assert!(
                !l4.try_acquire(false, Some(code), Duration::from_secs(9)),
                "status {} must halt retries immediately",
                code
            );
            assert_eq!(l4.attempts(), 1);
        }

        let mut l_exp = AttemptLedger::new();
        assert!(l_exp.try_acquire(false, None, Duration::from_secs(5)));
        assert!(!l_exp.try_acquire(false, None, Duration::ZERO));
        assert_eq!(l_exp.attempts(), 1);

        // Non-idempotent method ledger (POST) strictly caps attempts at 1 even on 502.
        let mut l_post = AttemptLedger::new_for_method(false);
        assert!(l_post.try_acquire(false, None, Duration::from_secs(10)));
        assert!(!l_post.try_acquire(false, Some(502), Duration::from_secs(9)));
        assert_eq!(l_post.attempts(), 1);
    }

    #[test]
    fn empty_frame_escape_injects_no_default_api_reminder_without_stripping_required_tools() {
        let orig = json!({
            "model": "gemini-4-neon",
            "stream": true,
            "stream_options": {"include_usage": true},
            "messages": [{"role": "user", "content": "读取 Cargo.toml"}],
            "tools": [{
                "type": "function",
                "function": {"name": "read_file", "parameters": {"type": "object"}}
            }],
            "tool_choice": "required"
        });
        let spec = parse_tool_contract_spec(&orig);
        assert!(matches!(spec, ToolContractSpec::RequiredAny(_)));

        let stage1 = build_default_api_escape_payload(&orig, &spec, 1).expect("stage 1 payload");
        assert_eq!(stage1["stream"], json!(false));
        assert!(stage1.get("stream_options").is_none());
        assert_eq!(stage1["tools"], orig["tools"]);
        assert_eq!(stage1["tool_choice"], json!("required"));
        let last_msg = stage1["messages"].as_array().unwrap().last().unwrap();
        let content_str = last_msg["content"].as_str().unwrap();
        assert!(content_str.contains("default_api"));

        // Stage 2 MUST NOT strip tools or downgrade RequiredAny/Named into plain text
        assert!(build_default_api_escape_payload(&orig, &spec, 2).is_none());
        let named_spec = ToolContractSpec::Named("read_file".to_string());
        assert!(build_default_api_escape_payload(&orig, &named_spec, 2).is_none());

        // AutoOrNone allows stage 2 plain-text escape
        let auto_spec = ToolContractSpec::AutoOrNone;
        let stage2_auto =
            build_default_api_escape_payload(&orig, &auto_spec, 2).expect("stage 2 auto");
        assert_eq!(stage2_auto["stream"], json!(false));
        assert!(stage2_auto.get("tools").is_none());
    }
}
