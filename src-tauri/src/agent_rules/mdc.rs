//! 最小保真 MDC Frontmatter 解析器与作用域分析（P2-01 / 裁决 7）。
//!
//! 约束：
//! - 原始 Frontmatter 字节整体保留（注释、未知键、字段顺序、BOM、换行全保真）；
//! - 仅提取明确支持形式的 `description`、`globs`、`alwaysApply`；
//! - 重复键、复杂多行、边界不明或作用域无法确定时标为 `Unanalyzable`，
//!   停止自动转换或写入，允许只读预览及另存；绝不默认强改为 `alwaysApply: true`；
//! - 整文件镜像（`full_mirror`）与格式转换严格分离。

use super::managed_block::{decode_utf8_lossless, detect_text_meta, UTF8_BOM};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MdcStatus {
    NoFrontmatter,
    Valid,
    Unanalyzable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MdcScope {
    Always,
    AutoAttached,
    AgentRequested,
    Manual,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdcMeta {
    pub status: MdcStatus,
    pub has_frontmatter: bool,
    pub scope: MdcScope,
    pub description: Option<String>,
    pub globs: Vec<String>,
    pub always_apply: Option<bool>,
    pub unknown_keys: Vec<String>,
    /// Byte offset in the original raw file where the Markdown body starts (immediately after closing `---` line).
    pub body_start_byte: usize,
    /// Exact original frontmatter bytes slice length (from BOM end to `body_start_byte`).
    pub frontmatter_byte_len: usize,
    pub reason: Option<String>,
}

fn trim_eol(line: &str) -> &str {
    if let Some(r) = line.strip_suffix("\r\n") {
        r
    } else if let Some(r) = line.strip_suffix('\n') {
        r
    } else {
        line
    }
}

fn is_delimiter_line(content: &str) -> bool {
    let t = content.trim_end_matches(|c| c == ' ' || c == '\t');
    t == "---"
}

fn strip_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if !in_double && b == b'\'' {
            in_single = !in_single;
            continue;
        }
        if !in_single && b == b'"' {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double && b == b'#' {
            if idx == 0 || bytes[idx - 1] == b' ' || bytes[idx - 1] == b'\t' {
                return val[..idx].trim_end();
            }
        }
    }
    val.trim_end()
}

fn is_block_scalar_indicator(val: &str) -> bool {
    let t = val.trim();
    matches!(t, "|" | ">" | "|-" | ">-" | "|+" | ">+")
        || t.starts_with("| ")
        || t.starts_with("> ")
        || t.starts_with("|- ")
        || t.starts_with(">- ")
        || t.starts_with("|+ ")
        || t.starts_with(">+ ")
}

fn has_yaml_anchor_or_tag(val: &str) -> bool {
    let t = val.trim();
    t.starts_with('&') || t.starts_with('*') || t.starts_with("!!") || t.starts_with('!')
}

fn parse_simple_scalar(raw_val: &str) -> Result<String, &'static str> {
    let cleaned = strip_inline_comment(raw_val).trim();
    if cleaned.is_empty() {
        return Ok(String::new());
    }
    if is_block_scalar_indicator(cleaned) {
        return Err("complex_multiline_yaml");
    }
    if has_yaml_anchor_or_tag(cleaned) {
        return Err("unsupported_yaml_anchor_or_tag");
    }
    if cleaned.starts_with('"') {
        if cleaned.len() < 2 || !cleaned.ends_with('"') {
            return Err("unclosed_double_quote");
        }
        let inner = &cleaned[1..cleaned.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => return Err("dangling_escape"),
                }
            } else {
                out.push(ch);
            }
        }
        return Ok(out);
    }
    if cleaned.starts_with('\'') {
        if cleaned.len() < 2 || !cleaned.ends_with('\'') {
            return Err("unclosed_single_quote");
        }
        let inner = &cleaned[1..cleaned.len() - 1];
        return Ok(inner.replace("''", "'"));
    }
    if cleaned.starts_with('{') || cleaned.starts_with('[') {
        return Err("unexpected_flow_collection");
    }
    Ok(cleaned.to_string())
}

fn parse_inline_globs_array(cleaned: &str) -> Result<Vec<String>, &'static str> {
    if !cleaned.starts_with('[') || !cleaned.ends_with(']') {
        return Err("malformed_globs_array");
    }
    let inner = cleaned[1..cleaned.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            cur.push(ch);
            escaped = true;
            continue;
        }
        if !in_double && ch == '\'' {
            in_single = !in_single;
            cur.push(ch);
            continue;
        }
        if !in_single && ch == '"' {
            in_double = !in_double;
            cur.push(ch);
            continue;
        }
        if !in_single && !in_double {
            if ch == '[' || ch == ']' || ch == '{' || ch == '}' {
                return Err("nested_globs_collection");
            }
            if ch == ',' {
                let s = parse_simple_scalar(&cur)?;
                if !s.is_empty() {
                    items.push(s);
                }
                cur.clear();
                continue;
            }
        }
        cur.push(ch);
    }
    if in_single || in_double {
        return Err("unclosed_quote_in_globs_array");
    }
    let last = parse_simple_scalar(&cur)?;
    if !last.is_empty() {
        items.push(last);
    }
    Ok(items)
}

fn split_top_level_key_val(line: &str) -> Option<(&str, &str)> {
    // Top-level YAML mapping key must not be indented or start with '-'.
    if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('-') {
        return None;
    }
    let colon = line.find(':')?;
    let key = line[..colon].trim();
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return None;
    }
    let after = &line[colon + 1..];
    // YAML requires colon followed by EOF or whitespace.
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    Some((key, after))
}

fn make_unanalyzable(
    reason: &str,
    has_frontmatter: bool,
    body_start_byte: usize,
    frontmatter_byte_len: usize,
    unknown_keys: Vec<String>,
) -> MdcMeta {
    MdcMeta {
        status: MdcStatus::Unanalyzable,
        has_frontmatter,
        scope: MdcScope::Undetermined,
        description: None,
        globs: Vec::new(),
        always_apply: None,
        unknown_keys,
        body_start_byte,
        frontmatter_byte_len,
        reason: Some(reason.to_string()),
    }
}

/// Losslessly parse MDC Frontmatter metadata without altering original bytes.
pub fn parse_mdc(raw: &[u8]) -> Result<MdcMeta, AppError> {
    let (has_bom, text) = decode_utf8_lossless(raw)?;
    let bom_len = if has_bom { UTF8_BOM.len() } else { 0 };

    // Collect line byte offsets relative to `raw`.
    let mut lines: Vec<(&str, usize, usize)> = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let end = idx + 1;
            lines.push((trim_eol(&text[start..end]), bom_len + start, bom_len + end));
            start = end;
        }
    }
    if start < bytes.len() {
        lines.push((
            trim_eol(&text[start..]),
            bom_len + start,
            bom_len + bytes.len(),
        ));
    }

    let Some(&(first_line, _, _)) = lines.first() else {
        return Ok(MdcMeta {
            status: MdcStatus::NoFrontmatter,
            has_frontmatter: false,
            scope: MdcScope::Undetermined,
            description: None,
            globs: Vec::new(),
            always_apply: None,
            unknown_keys: Vec::new(),
            body_start_byte: bom_len,
            frontmatter_byte_len: 0,
            reason: None,
        });
    };

    if !is_delimiter_line(first_line) {
        return Ok(MdcMeta {
            status: MdcStatus::NoFrontmatter,
            has_frontmatter: false,
            scope: MdcScope::Undetermined,
            description: None,
            globs: Vec::new(),
            always_apply: None,
            unknown_keys: Vec::new(),
            body_start_byte: bom_len,
            frontmatter_byte_len: 0,
            reason: None,
        });
    }

    // Find closing `---` delimiter line.
    let mut closing_idx: Option<usize> = None;
    for (idx, &(content, _, _)) in lines.iter().enumerate().skip(1) {
        if is_delimiter_line(content) {
            closing_idx = Some(idx);
            break;
        }
    }

    let Some(close_i) = closing_idx else {
        return Ok(make_unanalyzable(
            "unclosed_frontmatter_delimiter",
            true,
            bom_len,
            0,
            Vec::new(),
        ));
    };

    let body_start_byte = lines[close_i].2;
    let frontmatter_byte_len = body_start_byte.saturating_sub(bom_len);

    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut unknown_keys: Vec<String> = Vec::new();
    let mut description: Option<String> = None;
    let mut globs: Vec<String> = Vec::new();
    let mut always_apply: Option<bool> = None;

    let fm_lines = &lines[1..close_i];
    let mut idx = 0usize;
    while idx < fm_lines.len() {
        let content = fm_lines[idx].0;
        let trimmed = content.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }

        let Some((key, raw_after)) = split_top_level_key_val(content) else {
            return Ok(make_unanalyzable(
                "ambiguous_or_malformed_frontmatter_line",
                true,
                body_start_byte,
                frontmatter_byte_len,
                unknown_keys,
            ));
        };

        if !seen_keys.insert(key.to_string()) {
            return Ok(make_unanalyzable(
                "duplicate_frontmatter_key",
                true,
                body_start_byte,
                frontmatter_byte_len,
                unknown_keys,
            ));
        }

        let val_no_comment = strip_inline_comment(raw_after).trim();
        if is_block_scalar_indicator(val_no_comment) {
            return Ok(make_unanalyzable(
                "complex_multiline_yaml",
                true,
                body_start_byte,
                frontmatter_byte_len,
                unknown_keys,
            ));
        }
        if has_yaml_anchor_or_tag(val_no_comment) {
            return Ok(make_unanalyzable(
                "unsupported_yaml_anchor_or_tag",
                true,
                body_start_byte,
                frontmatter_byte_len,
                unknown_keys,
            ));
        }

        match key {
            "description" => {
                if val_no_comment.is_empty() {
                    // Reject indented multiline continuation for description as unanalyzable.
                    if idx + 1 < fm_lines.len()
                        && (fm_lines[idx + 1].0.starts_with(' ')
                            || fm_lines[idx + 1].0.starts_with('\t'))
                    {
                        return Ok(make_unanalyzable(
                            "complex_multiline_description",
                            true,
                            body_start_byte,
                            frontmatter_byte_len,
                            unknown_keys,
                        ));
                    }
                    description = Some(String::new());
                } else {
                    match parse_simple_scalar(raw_after) {
                        Ok(s) => description = Some(s),
                        Err(reason) => {
                            return Ok(make_unanalyzable(
                                reason,
                                true,
                                body_start_byte,
                                frontmatter_byte_len,
                                unknown_keys,
                            ));
                        }
                    }
                }
                idx += 1;
            }
            "alwaysApply" => {
                match val_no_comment {
                    "true" => always_apply = Some(true),
                    "false" => always_apply = Some(false),
                    _ => {
                        return Ok(make_unanalyzable(
                            "invalid_always_apply_value",
                            true,
                            body_start_byte,
                            frontmatter_byte_len,
                            unknown_keys,
                        ));
                    }
                }
                idx += 1;
            }
            "globs" => {
                if val_no_comment.is_empty() {
                    // Parse simple indented YAML sequence (`- pattern`).
                    idx += 1;
                    while idx < fm_lines.len() {
                        let sub = fm_lines[idx].0;
                        let sub_trim = sub.trim();
                        if sub_trim.is_empty() || sub_trim.starts_with('#') {
                            idx += 1;
                            continue;
                        }
                        if !(sub.starts_with(' ') || sub.starts_with('\t')) {
                            break;
                        }
                        let Some(item_rest) = sub_trim.strip_prefix('-') else {
                            return Ok(make_unanalyzable(
                                "complex_multiline_globs",
                                true,
                                body_start_byte,
                                frontmatter_byte_len,
                                unknown_keys,
                            ));
                        };
                        if !item_rest.is_empty()
                            && !item_rest.starts_with(' ')
                            && !item_rest.starts_with('\t')
                        {
                            return Ok(make_unanalyzable(
                                "malformed_globs_list_item",
                                true,
                                body_start_byte,
                                frontmatter_byte_len,
                                unknown_keys,
                            ));
                        }
                        match parse_simple_scalar(item_rest) {
                            Ok(pat) if !pat.is_empty() => globs.push(pat),
                            Ok(_) => {
                                return Ok(make_unanalyzable(
                                    "empty_or_nested_globs_item",
                                    true,
                                    body_start_byte,
                                    frontmatter_byte_len,
                                    unknown_keys,
                                ));
                            }
                            Err(reason) => {
                                return Ok(make_unanalyzable(
                                    reason,
                                    true,
                                    body_start_byte,
                                    frontmatter_byte_len,
                                    unknown_keys,
                                ));
                            }
                        }
                        idx += 1;
                    }
                } else if val_no_comment.starts_with('[') {
                    match parse_inline_globs_array(val_no_comment) {
                        Ok(list) => globs = list,
                        Err(reason) => {
                            return Ok(make_unanalyzable(
                                reason,
                                true,
                                body_start_byte,
                                frontmatter_byte_len,
                                unknown_keys,
                            ));
                        }
                    }
                    idx += 1;
                } else {
                    match parse_simple_scalar(raw_after) {
                        Ok(single) => {
                            for part in single.split(',') {
                                let p = part.trim();
                                if !p.is_empty() {
                                    globs.push(p.to_string());
                                }
                            }
                        }
                        Err(reason) => {
                            return Ok(make_unanalyzable(
                                reason,
                                true,
                                body_start_byte,
                                frontmatter_byte_len,
                                unknown_keys,
                            ));
                        }
                    }
                    idx += 1;
                }
            }
            other => {
                // Unknown keys are recorded and passed through verbatim,
                // unless their value introduces ambiguous multiline / unclosed structure.
                unknown_keys.push(other.to_string());
                if val_no_comment.starts_with('{') || val_no_comment.starts_with('[') {
                    let balanced = (val_no_comment.starts_with('{')
                        && val_no_comment.ends_with('}'))
                        || (val_no_comment.starts_with('[') && val_no_comment.ends_with(']'));
                    if !balanced {
                        return Ok(make_unanalyzable(
                            "multiline_flow_in_unknown_key",
                            true,
                            body_start_byte,
                            frontmatter_byte_len,
                            unknown_keys,
                        ));
                    }
                }
                idx += 1;
                // Allow simple indented list items under an unknown key if value was empty;
                // reject arbitrary nested mapping continuations to avoid misparsing boundaries.
                while idx < fm_lines.len() {
                    let sub = fm_lines[idx].0;
                    let sub_trim = sub.trim();
                    if sub_trim.is_empty() || sub_trim.starts_with('#') {
                        idx += 1;
                        continue;
                    }
                    if !(sub.starts_with(' ') || sub.starts_with('\t')) {
                        break;
                    }
                    if !val_no_comment.is_empty() {
                        return Ok(make_unanalyzable(
                            "ambiguous_multiline_unknown_key",
                            true,
                            body_start_byte,
                            frontmatter_byte_len,
                            unknown_keys,
                        ));
                    }
                    // Simple `- item` under empty unknown key is allowed; nested objects fail closed.
                    if !sub_trim.starts_with("- ") {
                        return Ok(make_unanalyzable(
                            "complex_nested_unknown_key",
                            true,
                            body_start_byte,
                            frontmatter_byte_len,
                            unknown_keys,
                        ));
                    }
                    idx += 1;
                }
            }
        }
    }

    let has_desc = description
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    let scope = if always_apply == Some(true) {
        MdcScope::Always
    } else if !globs.is_empty() {
        MdcScope::AutoAttached
    } else if always_apply == Some(false) && has_desc {
        MdcScope::AgentRequested
    } else if always_apply == Some(false) {
        MdcScope::Manual
    } else {
        MdcScope::Undetermined
    };

    if scope == MdcScope::Undetermined {
        return Ok(MdcMeta {
            status: MdcStatus::Unanalyzable,
            has_frontmatter: true,
            scope,
            description,
            globs,
            always_apply,
            unknown_keys,
            body_start_byte,
            frontmatter_byte_len,
            reason: Some("scope_cannot_be_statically_determined".into()),
        });
    }

    Ok(MdcMeta {
        status: MdcStatus::Valid,
        has_frontmatter: true,
        scope,
        description,
        globs,
        always_apply,
        unknown_keys,
        body_start_byte,
        frontmatter_byte_len,
        reason: None,
    })
}

/// Explicitly convert plain Markdown into an `.mdc` document.
/// Strictly separated from `full_mirror`, and NEVER forces `alwaysApply: true` by default.
pub fn convert_plain_to_mdc(
    plain_raw: &[u8],
    description: Option<&str>,
    globs: &[String],
    always_apply: bool,
) -> Result<Vec<u8>, AppError> {
    let existing = parse_mdc(plain_raw)?;
    if existing.status == MdcStatus::Unanalyzable {
        return Err(AppError::State(format!(
            "cannot auto-convert unanalyzable MDC document: {}",
            existing
                .reason
                .unwrap_or_else(|| "unknown_frontmatter_error".into())
        )));
    }
    if existing.has_frontmatter {
        // Already has valid frontmatter: preserve verbatim without forcing alwaysApply.
        return Ok(plain_raw.to_vec());
    }

    let meta = detect_text_meta(plain_raw)?;
    let (has_bom, body_text) = decode_utf8_lossless(plain_raw)?;
    let eol = meta.eol_style.preferred_str();

    let mut out = Vec::with_capacity(plain_raw.len() + 128);
    if has_bom {
        out.extend_from_slice(UTF8_BOM);
    }
    out.extend_from_slice(format!("---{}", eol).as_bytes());
    if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = desc.replace('\\', "\\\\").replace('"', "\\\"");
        out.extend_from_slice(format!("description: \"{}\"{}", escaped, eol).as_bytes());
    }
    if !globs.is_empty() {
        let joined: Vec<String> = globs
            .iter()
            .map(|g| format!("\"{}\"", g.replace('\\', "\\\\").replace('"', "\\\"")))
            .collect();
        out.extend_from_slice(format!("globs: [{}]{}", joined.join(", "), eol).as_bytes());
    }
    out.extend_from_slice(format!("alwaysApply: {}{}", always_apply, eol).as_bytes());
    out.extend_from_slice(format!("---{}", eol).as_bytes());
    out.extend_from_slice(body_text.as_bytes());
    Ok(out)
}
