use crate::config::BudgetMode;
use serde_json::Value;
use std::collections::HashMap;

pub const DEFAULT_C_READ_BYTES: usize = 150_000;
pub const DEFAULT_RESERVE_BYTES: usize = 4_000;
pub const DEFAULT_INLINE_TARGET_BYTES: usize = 124_000;
pub const INLINE_WALL_BYTES: usize = 128_000;

pub const L1_TRIGGER_RESULT_BYTES: usize = 4_096;
pub const L1_HEAD_BYTES: usize = 1_024;
pub const L1_TAIL_BYTES: usize = 768;
pub const MARKER_MAX_BYTES: usize = 256;

pub const L1_MARKER_TAG: &str = "[上下文预算L1折叠:";
pub const L3_MARKER_TAG: &str = "[上下文预算L3已折叠:";

const ATTACHMENT_PART_TYPES: &[&str] = &[
    "image_url",
    "input_image",
    "file",
    "input_file",
    "input_audio",
    "audio_url",
];

/// 31 项严格无副作用、可重读只读工具白名单（仅允许精确小写 snake_case 命中）。
pub const READ_ONLY_TOOL_WHITELIST: [&str; 31] = [
    "read_file",
    "view_file",
    "view_file_outline",
    "view_code_item",
    "list_dir",
    "list_directory",
    "find_by_name",
    "grep_search",
    "ripgrep",
    "glob",
    "glob_search",
    "read_slices",
    "batch_search",
    "read_fixture",
    "get_file",
    "cat_file",
    "head_file",
    "tail_file",
    "stat_file",
    "tree_dir",
    "inspect_file",
    "verify_workspace",
    "search_files",
    "search_code",
    "file_search",
    "read_resource",
    "list_resources",
    "git_status",
    "git_diff",
    "git_log",
    "read_url_content",
];

/// 写操作、执行与副作用敏感词根黑名单（拆词后命中任一词根即 100% 硬保护）。
const RISKY_TOOL_NAME_TOKENS: &[&str] = &[
    "write",
    "edit",
    "patch",
    "replace",
    "delete",
    "remove",
    "unlink",
    "rmdir",
    "rm",
    "mv",
    "move",
    "rename",
    "copy",
    "cp",
    "create",
    "mkdir",
    "touch",
    "append",
    "save",
    "run",
    "exec",
    "execute",
    "shell",
    "bash",
    "cmd",
    "powershell",
    "terminal",
    "command",
    "spawn",
    "kill",
    "stop",
    "restart",
    "start",
    "send",
    "post",
    "put",
    "submit",
    "approve",
    "deploy",
    "commit",
    "push",
    "merge",
    "checkout",
    "install",
    "uninstall",
    "apply",
    "update",
    "set",
    "modify",
    "mutate",
    "upload",
    "sync",
    "reset",
    "clear",
    "drop",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetOutcome {
    pub payload: Value,
    pub original_bytes: usize,
    pub final_bytes: usize,
    pub inline_ready: bool,
    pub folded_l1_count: usize,
    pub folded_l3_count: usize,
}

fn serialized_len(val: &Value) -> usize {
    serde_json::to_vec(val).map(|v| v.len()).unwrap_or(0)
}

/// 在合法 UTF-8 字符边界上截取不超过 `max_bytes` 的头部前缀（末尾 30% 内优先按换行对齐）。
pub fn utf8_slice_head(text: &str, max_bytes: usize) -> &str {
    if max_bytes == 0 || text.is_empty() {
        return "";
    }
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = &text[..end];
    let min_nl_pos = (cut.len() * 7) / 10;
    if let Some(rel_nl) = cut.as_bytes()[min_nl_pos..]
        .iter()
        .rposition(|&b| b == b'\n')
    {
        let abs_nl = min_nl_pos + rel_nl;
        if abs_nl > 0 {
            return &cut[..abs_nl];
        }
    }
    cut
}

/// 在合法 UTF-8 字符边界上截取不超过 `max_bytes` 的尾部后缀（前部 30% 内优先按换行对齐）。
pub fn utf8_slice_tail(text: &str, max_bytes: usize) -> &str {
    if max_bytes == 0 || text.is_empty() {
        return "";
    }
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let cut = &text[start..];
    let max_nl_pos = (cut.len() * 3) / 10;
    if let Some(nl) = cut.as_bytes()[..max_nl_pos]
        .iter()
        .position(|&b| b == b'\n')
    {
        if nl + 1 < cut.len() {
            return &cut[nl + 1..];
        }
    }
    cut
}

fn cap_marker(marker: String, max_bytes: usize) -> String {
    if marker.len() <= max_bytes {
        return marker;
    }
    let keep = max_bytes.saturating_sub(4).max(16);
    let head = utf8_slice_head(&marker, keep).trim_end();
    format!("{}...]", head)
}

fn sanitize_tool_label(tool_name: &str) -> String {
    let clean: String = tool_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(32)
        .collect();
    if clean.is_empty() {
        "readonly".to_string()
    } else {
        clean
    }
}

pub fn build_l1_folded_content(text: &str, tool_name: &str) -> String {
    if text.contains(L1_MARKER_TAG) || text.contains(L3_MARKER_TAG) {
        return text.to_string();
    }
    let orig_b = text.len();
    if orig_b <= L1_TRIGGER_RESULT_BYTES {
        return text.to_string();
    }
    let head = utf8_slice_head(text, L1_HEAD_BYTES);
    let tail = utf8_slice_tail(text, L1_TAIL_BYTES);
    let omitted_b = orig_b.saturating_sub(head.len() + tail.len());
    let safe_tool = sanitize_tool_label(tool_name);
    let marker = cap_marker(
        format!(
            "{} 原 {} B, 已略中段 {} B, 工具={}; 如需中段请重读]",
            L1_MARKER_TAG, orig_b, omitted_b, safe_tool
        ),
        MARKER_MAX_BYTES,
    );
    format!("{}\n{}\n{}", head, marker, tail)
}

fn parse_original_bytes_from_l1_marker(text: &str) -> Option<usize> {
    let idx = text.find(L1_MARKER_TAG)?;
    let after = &text[idx + L1_MARKER_TAG.len()..];
    let orig_pos = after.find("原 ")?;
    let num_part = &after[orig_pos + "原 ".len()..];
    let digits: String = num_part
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<usize>().ok()
}

pub fn build_l3_compact_marker(text: &str, tool_name: &str) -> String {
    if text.contains(L3_MARKER_TAG) {
        return text.to_string();
    }
    let orig_b = parse_original_bytes_from_l1_marker(text).unwrap_or(text.len());
    let safe_tool = sanitize_tool_label(tool_name);
    cap_marker(
        format!(
            "{} 原 {} B, 工具={}, 仅保留调用壳与ID; 如需内容请重新调用只读工具读取]",
            L3_MARKER_TAG, orig_b, safe_tool
        ),
        MARKER_MAX_BYTES,
    )
}

/// 将驼峰 / PascalCase / 连字符 / 点分隔工具名拆分为小写词根，用于敏感写/执行词根拦截。
fn split_tool_tokens(name: &str) -> Vec<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut normalized = String::with_capacity(trimmed.len() + 8);
    for i in 0..chars.len() {
        let ch = chars[i];
        if !ch.is_ascii_alphanumeric() {
            normalized.push('_');
            continue;
        }
        if i > 0 && ch.is_ascii_uppercase() {
            let prev = chars[i - 1];
            let next_is_lower = chars
                .get(i + 1)
                .is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_is_lower)
            {
                normalized.push('_');
            }
        }
        normalized.push(ch.to_ascii_lowercase());
    }
    normalized
        .split('_')
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn has_risky_tool_token(name: &str) -> bool {
    let tokens = split_tool_tokens(name);
    if tokens.is_empty() {
        return true;
    }
    tokens
        .iter()
        .any(|tok| RISKY_TOOL_NAME_TOKENS.contains(&tok.as_str()))
}

fn index_declared_tool_specs(payload: &Value) -> HashMap<String, Value> {
    let mut map = HashMap::new();
    let Some(tools) = payload.get("tools").and_then(|v| v.as_array()) else {
        return map;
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
                map.insert(trimmed.to_string(), spec.clone());
            }
        }
    }
    map
}

pub fn is_whitelisted_readonly_tool(raw_name: &str, tool_specs: &HashMap<String, Value>) -> bool {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    // 硬保护任何驼峰命名工具（如 writeFile / readFile）与任何含写/执行词根的工具
    if trimmed.chars().any(|c| c.is_ascii_uppercase()) {
        return false;
    }
    if has_risky_tool_token(trimmed) {
        return false;
    }
    if let Some(spec) = tool_specs.get(trimmed) {
        if let Some(ann) = spec.get("annotations").and_then(|v| v.as_object()) {
            if ann.get("destructiveHint").and_then(|v| v.as_bool()) == Some(true)
                || ann.get("readOnlyHint").and_then(|v| v.as_bool()) == Some(false)
            {
                return false;
            }
        }
        if spec.get("read_only").and_then(|v| v.as_bool()) == Some(false) {
            return false;
        }
    }
    READ_ONLY_TOOL_WHITELIST.contains(&trimmed)
}

fn message_has_attachment_or_data_uri(msg: &Value) -> bool {
    let Some(content) = msg.get("content") else {
        return false;
    };
    match content {
        Value::Array(parts) => parts.iter().any(|part| {
            part.get("type")
                .and_then(|v| v.as_str())
                .is_some_and(|t| ATTACHMENT_PART_TYPES.contains(&t))
        }),
        Value::String(s) => {
            let trimmed = s.trim_start();
            trimmed.starts_with("data:image/")
                || trimmed.starts_with("data:application/pdf;base64,")
                || s.contains("\"image_url\"")
                || s.contains(";base64,") && s.contains("data:image/")
        }
        _ => false,
    }
}

#[derive(Debug)]
struct ToolGroup {
    assistant_msg_idx: usize,
    tool_names: Vec<String>,
    tool_msg_indices: Vec<usize>,
    hard_protected: bool,
}

fn analyze_tool_groups(messages: &[Value], tool_specs: &HashMap<String, Value>) -> Vec<ToolGroup> {
    let last_user_idx = messages
        .iter()
        .rposition(|m| m.get("role").and_then(|v| v.as_str()) == Some("user"));

    let mut tool_msgs_by_id: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg.get("role").and_then(|v| v.as_str()) == Some("tool") {
            if let Some(cid) = msg
                .get("tool_call_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                tool_msgs_by_id
                    .entry(cid.to_string())
                    .or_default()
                    .push(idx);
            }
        }
    }

    let mut groups: Vec<ToolGroup> = Vec::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg.get("role").and_then(|v| v.as_str()) != Some("assistant") {
            continue;
        }
        let Some(tcs) = msg
            .get("tool_calls")
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
        else {
            continue;
        };

        let mut call_ids = Vec::with_capacity(tcs.len());
        let mut tool_names = Vec::with_capacity(tcs.len());
        let mut malformed = false;

        for tc in tcs {
            let Some(tc_obj) = tc.as_object() else {
                malformed = true;
                continue;
            };
            let cid = tc_obj
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let fname = tc_obj
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if cid.is_empty() || fname.is_empty() {
                malformed = true;
            }
            call_ids.push(cid);
            tool_names.push(fname);
        }

        let mut matched_indices = Vec::new();
        let mut missing_result = malformed;
        for cid in &call_ids {
            if let Some(indices) = tool_msgs_by_id.get(cid) {
                for &ti in indices {
                    if !matched_indices.contains(&ti) {
                        matched_indices.push(ti);
                    }
                }
            } else {
                missing_result = true;
            }
        }
        matched_indices.sort_unstable();

        // 混合并行工具轮规则：组内只要有任何一个工具非白名单（含 role=="tool" 上的 name），整组硬保护
        let mut all_whitelisted = !tool_names.is_empty()
            && tool_names
                .iter()
                .all(|n| is_whitelisted_readonly_tool(n, tool_specs));

        let mut has_non_plain_or_attachment = message_has_attachment_or_data_uri(msg);
        for &ti in &matched_indices {
            let tmsg = &messages[ti];
            if !tmsg.get("content").is_some_and(|v| v.is_string())
                || message_has_attachment_or_data_uri(tmsg)
            {
                has_non_plain_or_attachment = true;
            }
            if let Some(tname) = tmsg
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                if !is_whitelisted_readonly_tool(tname, tool_specs) {
                    all_whitelisted = false;
                }
            }
        }

        let hard_protected = missing_result || !all_whitelisted || has_non_plain_or_attachment;
        groups.push(ToolGroup {
            assistant_msg_idx: idx,
            tool_names,
            tool_msg_indices: matched_indices,
            hard_protected,
        });
    }

    // 硬保护最新一轮活跃工具输出（位于最后一条 user 消息之后的最后一个 ToolGroup）
    if let Some(last_grp) = groups.last_mut() {
        let is_after_last_user = match last_user_idx {
            Some(u_idx) => {
                last_grp.assistant_msg_idx > u_idx
                    || last_grp.tool_msg_indices.iter().any(|&ti| ti > u_idx)
            }
            None => true,
        };
        if is_after_last_user {
            last_grp.hard_protected = true;
        }
    }

    groups
}

/// 对出站请求深拷贝应用 WO-03 三层只读白名单上下文预算。
///
/// 铁律：
/// - `BudgetMode::Off` 原样克隆返回，0 修改；
/// - 100% 硬保护所有 `user` / `system` 原话、所有附件、所有写/执行工具、所有驼峰/未知工具、
///   所有混合并行工具轮及最新一轮活跃工具输出；
/// - 多字节 UTF-8 中文/Emoji 边界安全切分，零 `\u{FFFD}` 替换乱码。
pub fn apply_three_layer_budget(payload: &Value, mode: BudgetMode) -> BudgetOutcome {
    let original_bytes = serialized_len(payload);
    if mode == BudgetMode::Off {
        return BudgetOutcome {
            payload: payload.clone(),
            original_bytes,
            final_bytes: original_bytes,
            inline_ready: original_bytes <= DEFAULT_INLINE_TARGET_BYTES,
            folded_l1_count: 0,
            folded_l3_count: 0,
        };
    }

    let mut working = payload.clone();
    let tool_specs = index_declared_tool_specs(&working);
    let groups = match working.get("messages").and_then(|v| v.as_array()) {
        Some(msgs) if !msgs.is_empty() => analyze_tool_groups(msgs, &tool_specs),
        _ => {
            return BudgetOutcome {
                payload: working,
                original_bytes,
                final_bytes: original_bytes,
                inline_ready: original_bytes <= DEFAULT_INLINE_TARGET_BYTES,
                folded_l1_count: 0,
                folded_l3_count: 0,
            };
        }
    };

    let mut folded_l1_count = 0usize;
    let mut folded_l3_count = 0usize;

    // L1: 对所有非最新轮、非硬保护且单条 > 4096 B 的只读工具输出做头 1024B + 尾 768B 折叠
    if let Some(messages) = working
        .as_object_mut()
        .and_then(|o| o.get_mut("messages"))
        .and_then(|v| v.as_array_mut())
    {
        for grp in &groups {
            if grp.hard_protected {
                continue;
            }
            let fallback_tool = grp.tool_names.first().map(String::as_str).unwrap_or("readonly");
            for &ti in &grp.tool_msg_indices {
                let Some(msg_obj) = messages.get_mut(ti).and_then(|m| m.as_object_mut()) else {
                    continue;
                };
                let tname = msg_obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(fallback_tool)
                    .to_string();
                let Some(content_str) = msg_obj.get("content").and_then(|v| v.as_str()) else {
                    continue;
                };
                if content_str.len() > L1_TRIGGER_RESULT_BYTES {
                    let folded = build_l1_folded_content(content_str, &tname);
                    if folded != content_str {
                        msg_obj.insert("content".to_string(), Value::String(folded));
                        folded_l1_count += 1;
                    }
                }
            }
        }
    }

    let mut cur_bytes = serialized_len(&working);

    // L3: 若 L1 后总序列化字节仍超过 124,000 B（内联目标），对更早的历史只读轮执行 L3 滑窗摘要折叠
    if cur_bytes > DEFAULT_INLINE_TARGET_BYTES {
        let eligible_group_positions: Vec<usize> = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| !g.hard_protected)
            .map(|(i, _)| i)
            .collect();

        // 先保留最近 2 个历史只读组作为滑窗，若仍超 DEFAULT_C_READ_BYTES 或 DEFAULT_INLINE_TARGET_BYTES 则向前推进
        let window_keep = 2usize;
        let first_pass_end = eligible_group_positions.len().saturating_sub(window_keep);
        let ordered_positions: Vec<usize> = eligible_group_positions[..first_pass_end]
            .iter()
            .chain(eligible_group_positions[first_pass_end..].iter())
            .copied()
            .collect();

        for g_pos in ordered_positions {
            if cur_bytes <= DEFAULT_INLINE_TARGET_BYTES {
                break;
            }
            let grp = &groups[g_pos];
            let fallback_tool = grp
                .tool_names
                .first()
                .map(String::as_str)
                .unwrap_or("readonly");
            let mut group_changed = false;

            if let Some(messages) = working
                .as_object_mut()
                .and_then(|o| o.get_mut("messages"))
                .and_then(|v| v.as_array_mut())
            {
                for &ti in &grp.tool_msg_indices {
                    let Some(msg_obj) = messages.get_mut(ti).and_then(|m| m.as_object_mut()) else {
                        continue;
                    };
                    let tname = msg_obj
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(fallback_tool)
                        .to_string();
                    let Some(content_str) = msg_obj.get("content").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let compacted = build_l3_compact_marker(content_str, &tname);
                    if compacted.len() < content_str.len() {
                        msg_obj.insert("content".to_string(), Value::String(compacted));
                        folded_l3_count += 1;
                        group_changed = true;
                    }
                }
            }

            if group_changed {
                cur_bytes = serialized_len(&working);
            }
            // 若在第一阶段滑窗外折叠后已满足可读上限 <= 150,000 B 且已到达最近 2 组滑窗边界，仅在仍 > 124,000 B 时继续压入内联区
            let _ = DEFAULT_C_READ_BYTES;
        }
    }

    BudgetOutcome {
        payload: working,
        original_bytes,
        final_bytes: cur_bytes,
        inline_ready: cur_bytes <= DEFAULT_INLINE_TARGET_BYTES,
        folded_l1_count,
        folded_l3_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn budget_off_returns_byte_identical_clone() {
        let large_ro = "只读日志行-αβγ-1234567890\n".repeat(400);
        let input = json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": "读取历史文件"},
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_ro_1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{\"path\":\"src/main.rs\"}"}
                    }]
                },
                {"role": "tool", "tool_call_id": "call_ro_1", "name": "read_file", "content": large_ro},
                {"role": "user", "content": "现在总结"}
            ]
        });
        let before_bytes = serde_json::to_vec(&input).unwrap();
        let out = apply_three_layer_budget(&input, BudgetMode::Off);
        let after_bytes = serde_json::to_vec(&out.payload).unwrap();
        assert_eq!(out.payload, input);
        assert_eq!(before_bytes, after_bytes);
        assert_eq!(out.original_bytes, before_bytes.len());
        assert_eq!(out.final_bytes, before_bytes.len());
        assert_eq!(out.folded_l1_count, 0);
        assert_eq!(out.folded_l3_count, 0);
        assert!(out.inline_ready);
    }

    #[test]
    fn budget_folds_large_whitelisted_readonly_tool_outputs_below_124k() {
        // 1) L1 folding brings 2 * 80 KB historical read_file/grep_search down below 124 KB
        let chunk_80k = "只读源码片段_中文多字节边界测试_0123456789\n".repeat(1700);
        assert!(chunk_80k.len() > 75_000);
        let payload_l1 = json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "system", "content": "你是代码助手"},
                {"role": "user", "content": "先检查两个模块"},
                {
                    "role": "assistant",
                    "tool_calls": [
                        {"id": "c_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.rs\"}"}},
                        {"id": "c_2", "type": "function", "function": {"name": "grep_search", "arguments": "{\"query\":\"fn\"}"}}
                    ]
                },
                {"role": "tool", "tool_call_id": "c_1", "name": "read_file", "content": chunk_80k},
                {"role": "tool", "tool_call_id": "c_2", "name": "grep_search", "content": chunk_80k},
                {"role": "assistant", "content": "已读完两个模块"},
                {"role": "user", "content": "请给出最终重构建议"}
            ]
        });

        let out_l1 = apply_three_layer_budget(&payload_l1, BudgetMode::Apply);
        assert!(out_l1.original_bytes > DEFAULT_INLINE_TARGET_BYTES);
        assert!(out_l1.final_bytes <= DEFAULT_INLINE_TARGET_BYTES);
        assert!(out_l1.inline_ready);
        assert_eq!(out_l1.folded_l1_count, 2);
        assert_eq!(out_l1.folded_l3_count, 0);

        let folded_c1 = out_l1.payload["messages"][3]["content"].as_str().unwrap();
        assert!(folded_c1.contains(L1_MARKER_TAG));
        assert!(!folded_c1.contains('\u{FFFD}'));
        assert!(folded_c1.len() <= L1_HEAD_BYTES + L1_TAIL_BYTES + MARKER_MAX_BYTES + 8);
        assert_eq!(out_l1.payload["messages"][3]["tool_call_id"], "c_1");
        assert_eq!(out_l1.payload["messages"][4]["tool_call_id"], "c_2");

        // 2) L3 window folding kicks in when L1-folded outputs alone would still exceed 124 KB
        let chunk_8k = "历史只读检索行_ABCDEFGHIJKLMNOPQRSTUVWXYZ_中文校验\n".repeat(160);
        assert!(chunk_8k.len() > 8_000);
        let mut msgs = vec![json!({"role": "user", "content": "批量扫描仓库"})];
        for i in 0..75 {
            let cid = format!("call_hist_{}", i);
            msgs.push(json!({
                "role": "assistant",
                "tool_calls": [{"id": cid, "type": "function", "function": {"name": "read_slices", "arguments": "{}"}}]
            }));
            msgs.push(json!({
                "role": "tool",
                "tool_call_id": cid,
                "name": "read_slices",
                "content": chunk_8k
            }));
        }
        msgs.push(json!({"role": "user", "content": "汇总所有扫描结果"}));
        let payload_l3 = json!({
            "model": "gemini-4-neon",
            "messages": msgs
        });

        let out_l3 = apply_three_layer_budget(&payload_l3, BudgetMode::Apply);
        assert!(out_l3.original_bytes > 500_000);
        assert!(out_l3.final_bytes <= DEFAULT_INLINE_TARGET_BYTES);
        assert!(out_l3.inline_ready);
        assert!(out_l3.folded_l1_count > 0);
        assert!(out_l3.folded_l3_count > 0);
        let oldest_tool_text = out_l3.payload["messages"][2]["content"].as_str().unwrap();
        assert!(oldest_tool_text.contains(L3_MARKER_TAG));
    }

    #[test]
    fn budget_hard_protects_write_camelcase_unknown_and_mixed_parallel_tools() {
        let big_write_file = "WRITE_FILE_EXACT_PAYLOAD_".repeat(300);
        let big_edit_file = "EDIT_FILE_EXACT_PAYLOAD_".repeat(300);
        let big_unknown = "CUSTOM_OP_EXACT_PAYLOAD_".repeat(300);
        let big_camel_read = "CAMEL_READ_EXACT_PAYLOAD_".repeat(300);
        let big_mixed_ro = "MIXED_TURN_RO_PAYLOAD_".repeat(300);
        let big_mixed_rw = "MIXED_TURN_RW_PAYLOAD_".repeat(300);

        let payload = json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": "执行一系列操作"},
                // 1. camelCase write tool: writeFile
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "w1", "type": "function", "function": {"name": "writeFile", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "w1", "name": "writeFile", "content": big_write_file},
                // 2. snake_case write tool: edit_file
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "w2", "type": "function", "function": {"name": "edit_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "w2", "name": "edit_file", "content": big_edit_file},
                // 3. unknown tool: custom_operation
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "u1", "type": "function", "function": {"name": "custom_operation", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "u1", "name": "custom_operation", "content": big_unknown},
                // 4. camelCase non-exact tool: readFile
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "cm1", "type": "function", "function": {"name": "readFile", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "cm1", "name": "readFile", "content": big_camel_read},
                // 5. mixed parallel turn: read_file + edit_file together -> ENTIRE turn hard-protected!
                {
                    "role": "assistant",
                    "tool_calls": [
                        {"id": "m_ro", "type": "function", "function": {"name": "read_file", "arguments": "{}"}},
                        {"id": "m_rw", "type": "function", "function": {"name": "edit_file", "arguments": "{}"}}
                    ]
                },
                {"role": "tool", "tool_call_id": "m_ro", "name": "read_file", "content": big_mixed_ro},
                {"role": "tool", "tool_call_id": "m_rw", "name": "edit_file", "content": big_mixed_rw},
                {"role": "user", "content": "继续下一步"}
            ]
        });

        let out = apply_three_layer_budget(&payload, BudgetMode::Apply);
        assert_eq!(out.folded_l1_count, 0);
        assert_eq!(out.folded_l3_count, 0);
        assert_eq!(out.payload, payload);
    }

    #[test]
    fn budget_never_truncates_user_messages_latest_turn_or_attachments() {
        // Multi-byte 3-byte Chinese + 4-byte emoji characters across exact 1024/768 boundaries
        let tricky_utf8_ro = "你好世界🦀智枢满血网关测试".repeat(350);
        let user_original_1 = "用户第一句原话：请一字不漏保留我的所有需求描述！".repeat(200);
        let user_original_2 = "用户最新原话：核对最新工具输出与截图附件！".repeat(150);
        let latest_tool_output = "最新一轮只读工具输出_绝对不可折叠_".repeat(350);
        let fake_b64_img = format!("data:image/png;base64,{}", "QUJDREVGRw==".repeat(600));

        let payload = json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": user_original_1},
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "old_ro", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "old_ro", "name": "read_file", "content": tricky_utf8_ro},
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": user_original_2},
                        {"type": "image_url", "image_url": {"url": fake_b64_img}},
                        {"type": "input_file", "filename": "spec.pdf", "file_data": "JVBERi0xLjQK"}
                    ]
                },
                {
                    "role": "assistant",
                    "tool_calls": [{"id": "latest_ro", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]
                },
                {"role": "tool", "tool_call_id": "latest_ro", "name": "read_file", "content": latest_tool_output}
            ]
        });

        let out = apply_three_layer_budget(&payload, BudgetMode::Apply);
        // Old read_file was folded cleanly on UTF-8 boundary without any U+FFFD
        assert_eq!(out.folded_l1_count, 1);
        let folded_old = out.payload["messages"][2]["content"].as_str().unwrap();
        assert!(folded_old.contains(L1_MARKER_TAG));
        assert!(!folded_old.contains('\u{FFFD}'));

        // User messages, attachments, and latest tool turn are 100% byte-for-byte intact
        assert_eq!(out.payload["messages"][0]["content"], user_original_1);
        assert_eq!(out.payload["messages"][3], payload["messages"][3]);
        assert_eq!(out.payload["messages"][5]["content"], latest_tool_output);
    }

    #[test]
    fn budget_whitelist_has_exact_31_readonly_entries_and_zero_risky_tokens() {
        assert_eq!(READ_ONLY_TOOL_WHITELIST.len(), 31);
        let empty_specs = HashMap::new();
        for &name in &READ_ONLY_TOOL_WHITELIST {
            assert!(!has_risky_tool_token(name), "{} hit risky token!", name);
            assert!(is_whitelisted_readonly_tool(name, &empty_specs));
        }
        assert!(has_risky_tool_token("writeFile"));
        assert!(has_risky_tool_token("execCommand"));
        assert!(has_risky_tool_token("delete_resource"));
    }
}
