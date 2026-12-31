//! 托管区块解析、保真写入/撤回、损坏识别与手动修复（P0-05）。
//!
//! 配对标记格式：
//! `<!-- axon-rules:begin id="<id>" ver="1" sha256="<64-hex>" -->`
//! `<!-- axon-rules:end id="<id>" -->`

use crate::crypto_util::sha256_hex;
use crate::AppError;
use serde::{Deserialize, Serialize};

pub const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
pub const MANAGED_BLOCK_VERSION: &str = "1";
pub const DEFAULT_PROFILE_ID: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EolStyle {
    Lf,
    Crlf,
    Mixed,
    None,
}

impl EolStyle {
    pub fn preferred_str(self) -> &'static str {
        match self {
            Self::Crlf => "\r\n",
            Self::Lf | Self::Mixed | Self::None => "\n",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextMeta {
    pub byte_len: usize,
    pub char_count: usize,
    pub has_bom: bool,
    pub eol_style: EolStyle,
    pub has_trailing_newline: bool,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedBlockStatus {
    Absent,
    Valid,
    Drifted,
    Corrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedBlockIssue {
    MissingEnd,
    MissingBegin,
    DuplicateId,
    NestedBlock,
    FenceAmbiguity,
    MalformedMarker,
    HistoryDrift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairSpan {
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBlockSpan {
    pub id: String,
    pub version: String,
    pub declared_sha256: String,
    pub actual_body_sha256: String,
    /// Full block start offset in the raw file bytes (starts at `<!-- axon-rules:begin`).
    pub block_start: usize,
    /// Full block end offset in the raw file bytes (ends after `<!-- axon-rules:end ... -->` and its own EOL if present).
    pub block_end: usize,
    /// Inner body byte range in the raw file bytes.
    pub body_start: usize,
    pub body_end: usize,
    /// Whether the end marker line itself carried a trailing EOL.
    pub end_line_has_eol: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBlockReport {
    pub status: ManagedBlockStatus,
    pub issue: Option<ManagedBlockIssue>,
    pub detail: Option<String>,
    pub block: Option<ManagedBlockSpan>,
    pub suggested_span: Option<RepairSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBlockConflict {
    pub issue: ManagedBlockIssue,
    pub detail: String,
    pub baseline: Option<String>,
    pub disk: String,
    pub draft: String,
    pub suggested_span: Option<RepairSpan>,
}

pub fn validate_profile_id(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(AppError::Config(
            "profile_id must be 1..=64 ASCII characters".into(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(AppError::Config(
            "profile_id may only contain ASCII letters, digits, '_', '-', '.'".into(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn detect_text_meta(raw: &[u8]) -> Result<TextMeta, AppError> {
    let has_bom = raw.starts_with(UTF8_BOM);
    let text_bytes = if has_bom { &raw[UTF8_BOM.len()..] } else { raw };
    let text = std::str::from_utf8(text_bytes)
        .map_err(|_| AppError::Config("target file is not valid UTF-8".into()))?;

    let mut crlf_count = 0usize;
    let mut lf_only_count = 0usize;
    let b = text.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'\r' && i + 1 < b.len() && b[i + 1] == b'\n' {
            crlf_count += 1;
            i += 2;
        } else if b[i] == b'\n' {
            lf_only_count += 1;
            i += 1;
        } else {
            i += 1;
        }
    }

    let eol_style = match (crlf_count, lf_only_count) {
        (0, 0) => EolStyle::None,
        (_, 0) => EolStyle::Crlf,
        (0, _) => EolStyle::Lf,
        _ => EolStyle::Mixed,
    };
    let has_trailing_newline = text_bytes.ends_with(b"\n");

    Ok(TextMeta {
        byte_len: raw.len(),
        char_count: text.chars().count(),
        has_bom,
        eol_style,
        has_trailing_newline,
        sha256: sha256_hex(raw),
    })
}

pub fn decode_utf8_lossless(raw: &[u8]) -> Result<(bool, &str), AppError> {
    let has_bom = raw.starts_with(UTF8_BOM);
    let slice = if has_bom { &raw[UTF8_BOM.len()..] } else { raw };
    let text = std::str::from_utf8(slice)
        .map_err(|_| AppError::Config("file is not valid UTF-8".into()))?;
    Ok((has_bom, text))
}

fn normalize_to_lf(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                out.push('\n');
                i += 2;
                continue;
            }
            out.push('\n');
            i += 1;
            continue;
        }
        // Safe because we only split at ASCII '\r' and advance across full UTF-8 chars otherwise.
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn trim_trailing_single_eol(s: &str) -> &str {
    if let Some(r) = s.strip_suffix("\r\n") {
        r
    } else if let Some(r) = s.strip_suffix('\n') {
        r
    } else {
        s
    }
}

fn canonical_body_for_hash(body: &str) -> String {
    let lf = normalize_to_lf(body);
    lf.trim_end_matches('\n').to_string()
}

pub fn compute_managed_body_sha256(body: &str) -> String {
    let canon = canonical_body_for_hash(body);
    sha256_hex(canon.as_bytes())
}

fn apply_eol(lf_text: &str, eol: &str) -> String {
    if eol == "\n" {
        lf_text.to_string()
    } else {
        lf_text.replace('\n', eol)
    }
}

pub fn render_managed_block(
    profile_id: &str,
    body: &str,
    eol: &str,
    trailing_eol: bool,
) -> Result<String, AppError> {
    let id = validate_profile_id(profile_id)?;
    let canon_lf = canonical_body_for_hash(body);
    let body_hash = sha256_hex(canon_lf.as_bytes());
    let rendered_body = apply_eol(&canon_lf, eol);

    let mut out = String::new();
    out.push_str(&format!(
        "<!-- axon-rules:begin id=\"{}\" ver=\"{}\" sha256=\"{}\" -->{}",
        id, MANAGED_BLOCK_VERSION, body_hash, eol
    ));
    if !rendered_body.is_empty() {
        out.push_str(&rendered_body);
        out.push_str(eol);
    }
    out.push_str(&format!("<!-- axon-rules:end id=\"{}\" -->", id));
    if trailing_eol {
        out.push_str(eol);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct LineSlice<'a> {
    content: &'a str,
    start_byte: usize,
    end_byte: usize,
    has_eol: bool,
}

fn split_lines_with_offsets(text: &str, base_offset: usize) -> Vec<LineSlice<'_>> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let end = i + 1;
            let raw = &text[start..end];
            let content = trim_trailing_single_eol(raw);
            lines.push(LineSlice {
                content,
                start_byte: base_offset + start,
                end_byte: base_offset + end,
                has_eol: true,
            });
            start = end;
        }
        i += 1;
    }
    if start < bytes.len() {
        let raw = &text[start..];
        lines.push(LineSlice {
            content: raw,
            start_byte: base_offset + start,
            end_byte: base_offset + bytes.len(),
            has_eol: false,
        });
    }
    lines
}

fn detect_fence_marker(line: &str) -> Option<(u8, usize, bool)> {
    let trimmed_start = line.trim_start_matches(' ');
    let leading_spaces = line.len() - trimmed_start.len();
    if leading_spaces > 3 {
        return None;
    }
    let first = trimmed_start.as_bytes().first().copied()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed_start
        .as_bytes()
        .iter()
        .take_while(|&&c| c == first)
        .count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed_start[count..];
    // Backtick fence info string cannot contain backticks in CommonMark.
    if first == b'`' && rest.as_bytes().contains(&b'`') {
        return None;
    }
    let is_pure_closing = rest.trim().is_empty();
    Some((first, count, is_pure_closing))
}

#[derive(Debug, Clone)]
enum ParsedMarker {
    Begin {
        id: String,
        ver: String,
        sha256: String,
    },
    End {
        id: String,
    },
    Malformed(String),
}

fn parse_attr<'a>(input: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let rest = input.trim_start();
    let after_key = rest.strip_prefix(key)?;
    let after_eq = after_key.strip_prefix("=\"")?;
    let end_quote = after_eq.find('"')?;
    Some((&after_eq[..end_quote], &after_eq[end_quote + 1..]))
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_marker_line(content: &str) -> Option<ParsedMarker> {
    let trimmed = content.trim();
    let has_begin = trimmed.contains("<!-- axon-rules:begin");
    let has_end = trimmed.contains("<!-- axon-rules:end");
    if !has_begin && !has_end {
        return None;
    }
    if has_begin && has_end {
        return Some(ParsedMarker::Malformed(
            "begin and end markers on the same line".into(),
        ));
    }
    if let Some(inner) = trimmed
        .strip_prefix("<!-- axon-rules:begin")
        .and_then(|s| s.strip_suffix("-->"))
    {
        let (id, r1) = match parse_attr(inner, "id") {
            Some(v) => v,
            None => return Some(ParsedMarker::Malformed("missing id attribute".into())),
        };
        let (ver, r2) = match parse_attr(r1, "ver") {
            Some(v) => v,
            None => return Some(ParsedMarker::Malformed("missing ver attribute".into())),
        };
        let (sha, r3) = match parse_attr(r2, "sha256") {
            Some(v) => v,
            None => return Some(ParsedMarker::Malformed("missing sha256 attribute".into())),
        };
        if !r3.trim().is_empty()
            || validate_profile_id(id).is_err()
            || ver != MANAGED_BLOCK_VERSION
            || !is_valid_sha256_hex(sha)
        {
            return Some(ParsedMarker::Malformed(
                "invalid begin marker attributes".into(),
            ));
        }
        return Some(ParsedMarker::Begin {
            id: id.to_string(),
            ver: ver.to_string(),
            sha256: sha.to_string(),
        });
    }
    if let Some(inner) = trimmed
        .strip_prefix("<!-- axon-rules:end")
        .and_then(|s| s.strip_suffix("-->"))
    {
        let (id, rest) = match parse_attr(inner, "id") {
            Some(v) => v,
            None => return Some(ParsedMarker::Malformed("missing end id attribute".into())),
        };
        if !rest.trim().is_empty() || validate_profile_id(id).is_err() {
            return Some(ParsedMarker::Malformed(
                "invalid end marker attributes".into(),
            ));
        }
        return Some(ParsedMarker::End { id: id.to_string() });
    }
    Some(ParsedMarker::Malformed(
        "marker must occupy its own line without surrounding content".into(),
    ))
}

#[derive(Debug, Clone)]
struct OpenBlock {
    id: String,
    ver: String,
    sha256: String,
    block_start: usize,
    body_start: usize,
}

/// Inspect raw file bytes for managed block integrity with respect to `profile_id`.
/// Scans the full range `search_from..raw.len()` (e.g. after BOM or after MDC frontmatter).
pub fn inspect_managed_block_in_slice(
    raw: &[u8],
    search_from: usize,
    profile_id: &str,
) -> Result<ManagedBlockReport, AppError> {
    let target_id = validate_profile_id(profile_id)?;
    let (has_bom, full_text) = decode_utf8_lossless(raw)?;
    let bom_len = if has_bom { UTF8_BOM.len() } else { 0 };
    let effective_from = search_from.max(bom_len);
    if effective_from > raw.len() {
        return Err(AppError::State("invalid search_from byte offset".into()));
    }
    let slice_offset_in_text = effective_from - bom_len;
    if !full_text.is_char_boundary(slice_offset_in_text) {
        return Err(AppError::State("search_from is not a UTF-8 boundary".into()));
    }
    let text = &full_text[slice_offset_in_text..];
    let lines = split_lines_with_offsets(text, effective_from);

    let mut active_fence: Option<(u8, usize)> = None;
    let mut open: Option<OpenBlock> = None;
    let mut found_blocks: Vec<ManagedBlockSpan> = Vec::new();
    let mut first_marker_start: Option<usize> = None;
    let mut last_marker_end: Option<usize> = None;

    for line in &lines {
        if let Some((f_ch, f_len)) = active_fence {
            if let Some((ch, len, pure_close)) = detect_fence_marker(line.content) {
                if ch == f_ch && len >= f_len && pure_close {
                    active_fence = None;
                    continue;
                }
            }
            if parse_marker_line(line.content).is_some() {
                let span = Some(RepairSpan {
                    start_byte: line.start_byte,
                    end_byte: line.end_byte,
                });
                return Ok(ManagedBlockReport {
                    status: ManagedBlockStatus::Corrupted,
                    issue: Some(ManagedBlockIssue::FenceAmbiguity),
                    detail: Some(
                        "managed block marker detected inside a Markdown code fence".into(),
                    ),
                    block: None,
                    suggested_span: span,
                });
            }
            continue;
        }

        if let Some((ch, len, _)) = detect_fence_marker(line.content) {
            active_fence = Some((ch, len));
            continue;
        }

        let Some(marker) = parse_marker_line(line.content) else {
            continue;
        };
        if first_marker_start.is_none() {
            first_marker_start = Some(line.start_byte);
        }
        last_marker_end = Some(line.end_byte);

        match marker {
            ParsedMarker::Malformed(reason) => {
                return Ok(ManagedBlockReport {
                    status: ManagedBlockStatus::Corrupted,
                    issue: Some(ManagedBlockIssue::MalformedMarker),
                    detail: Some(reason),
                    block: None,
                    suggested_span: Some(RepairSpan {
                        start_byte: first_marker_start.unwrap_or(line.start_byte),
                        end_byte: line.end_byte,
                    }),
                });
            }
            ParsedMarker::Begin { id, ver, sha256 } => {
                if let Some(prev) = open {
                    return Ok(ManagedBlockReport {
                        status: ManagedBlockStatus::Corrupted,
                        issue: Some(ManagedBlockIssue::NestedBlock),
                        detail: Some(format!(
                            "nested begin marker '{}' inside open block '{}'",
                            id, prev.id
                        )),
                        block: None,
                        suggested_span: Some(RepairSpan {
                            start_byte: prev.block_start,
                            end_byte: raw.len(),
                        }),
                    });
                }
                open = Some(OpenBlock {
                    id,
                    ver,
                    sha256,
                    block_start: line.start_byte,
                    body_start: line.end_byte,
                });
            }
            ParsedMarker::End { id } => {
                let Some(cur) = open.take() else {
                    return Ok(ManagedBlockReport {
                        status: ManagedBlockStatus::Corrupted,
                        issue: Some(ManagedBlockIssue::MissingBegin),
                        detail: Some(format!("unexpected end marker for id '{}'", id)),
                        block: None,
                        suggested_span: Some(RepairSpan {
                            start_byte: line.start_byte,
                            end_byte: line.end_byte,
                        }),
                    });
                };
                if cur.id != id {
                    return Ok(ManagedBlockReport {
                        status: ManagedBlockStatus::Corrupted,
                        issue: Some(ManagedBlockIssue::MissingEnd),
                        detail: Some(format!(
                            "mismatched end marker: expected '{}', got '{}'",
                            cur.id, id
                        )),
                        block: None,
                        suggested_span: Some(RepairSpan {
                            start_byte: cur.block_start,
                            end_byte: line.end_byte,
                        }),
                    });
                }
                let body_slice = std::str::from_utf8(&raw[cur.body_start..line.start_byte])
                    .unwrap_or_default();
                let actual_body_sha256 = compute_managed_body_sha256(body_slice);
                found_blocks.push(ManagedBlockSpan {
                    id: cur.id,
                    version: cur.ver,
                    declared_sha256: cur.sha256,
                    actual_body_sha256,
                    block_start: cur.block_start,
                    block_end: line.end_byte,
                    body_start: cur.body_start,
                    body_end: line.start_byte,
                    end_line_has_eol: line.has_eol,
                });
            }
        }
    }

    if let Some(unclosed) = open {
        return Ok(ManagedBlockReport {
            status: ManagedBlockStatus::Corrupted,
            issue: Some(ManagedBlockIssue::MissingEnd),
            detail: Some(format!(
                "missing end marker for managed block '{}'",
                unclosed.id
            )),
            block: None,
            suggested_span: Some(RepairSpan {
                start_byte: unclosed.block_start,
                end_byte: raw.len(),
            }),
        });
    }

    // Check duplicate IDs across all blocks (scoped so `seen_ids` borrow ends before `into_iter`).
    {
        let mut seen_ids = std::collections::HashSet::new();
        for blk in &found_blocks {
            if !seen_ids.insert(blk.id.as_str()) {
                return Ok(ManagedBlockReport {
                    status: ManagedBlockStatus::Corrupted,
                    issue: Some(ManagedBlockIssue::DuplicateId),
                    detail: Some(format!("duplicate managed block id '{}'", blk.id)),
                    block: None,
                    suggested_span: Some(RepairSpan {
                        start_byte: first_marker_start.unwrap_or(effective_from),
                        end_byte: last_marker_end.unwrap_or(raw.len()),
                    }),
                });
            }
        }
    }

    let Some(matched) = found_blocks.into_iter().find(|b| b.id == target_id) else {
        return Ok(ManagedBlockReport {
            status: ManagedBlockStatus::Absent,
            issue: None,
            detail: None,
            block: None,
            suggested_span: None,
        });
    };

    if matched.declared_sha256 != matched.actual_body_sha256 {
        let span = Some(RepairSpan {
            start_byte: matched.block_start,
            end_byte: matched.block_end,
        });
        return Ok(ManagedBlockReport {
            status: ManagedBlockStatus::Drifted,
            issue: Some(ManagedBlockIssue::HistoryDrift),
            detail: Some(format!(
                "managed block '{}' body sha256 mismatch (declared {}, actual {})",
                matched.id, matched.declared_sha256, matched.actual_body_sha256
            )),
            block: Some(matched),
            suggested_span: span,
        });
    }

    Ok(ManagedBlockReport {
        status: ManagedBlockStatus::Valid,
        issue: None,
        detail: None,
        block: Some(matched),
        suggested_span: None,
    })
}

pub fn inspect_managed_block(
    raw: &[u8],
    profile_id: &str,
) -> Result<ManagedBlockReport, AppError> {
    inspect_managed_block_in_slice(raw, 0, profile_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedApplyOutcome {
    Ready(Vec<u8>),
    Conflict(ManagedBlockConflict),
}

/// Apply (insert or replace) a managed block into `raw`, preserving BOM, line endings outside the block,
/// and no-trailing-newline fidelity so that subsequent withdrawal restores the original bytes identically.
pub fn apply_managed_block_in_slice(
    raw: &[u8],
    search_from: usize,
    profile_id: &str,
    draft_body: &str,
    repair_span: Option<RepairSpan>,
) -> Result<ManagedApplyOutcome, AppError> {
    let meta = detect_text_meta(raw)?;
    let (_, disk_text) = decode_utf8_lossless(raw)?;
    let bom_len = if meta.has_bom { UTF8_BOM.len() } else { 0 };
    let effective_from = search_from.max(bom_len);
    let eol = meta.eol_style.preferred_str();

    if let Some(span) = repair_span {
        if span.start_byte < effective_from
            || span.end_byte < span.start_byte
            || span.end_byte > raw.len()
        {
            return Err(AppError::Config(
                "repair_span is out of valid writable byte range".into(),
            ));
        }
        let text_start = span.start_byte - bom_len;
        let text_end = span.end_byte - bom_len;
        if !disk_text.is_char_boundary(text_start) || !disk_text.is_char_boundary(text_end) {
            return Err(AppError::Config(
                "repair_span must align to UTF-8 character boundaries".into(),
            ));
        }
        let trailing_eol = raw[span.start_byte..span.end_byte].ends_with(b"\n")
            || span.end_byte < raw.len()
            || meta.has_trailing_newline;
        let block = render_managed_block(profile_id, draft_body, eol, trailing_eol)?;
        let mut out = Vec::with_capacity(raw.len() + block.len());
        out.extend_from_slice(&raw[..span.start_byte]);
        if span.start_byte > effective_from && !raw[..span.start_byte].ends_with(b"\n") {
            out.extend_from_slice(eol.as_bytes());
        }
        out.extend_from_slice(block.as_bytes());
        out.extend_from_slice(&raw[span.end_byte..]);

        // Re-verify the repaired result is clean.
        let verify = inspect_managed_block_in_slice(&out, effective_from, profile_id)?;
        if verify.status != ManagedBlockStatus::Valid {
            return Ok(ManagedApplyOutcome::Conflict(ManagedBlockConflict {
                issue: verify.issue.unwrap_or(ManagedBlockIssue::MalformedMarker),
                detail: verify.detail.unwrap_or_else(|| {
                    "repaired document still contains unresolved managed block anomalies".into()
                }),
                baseline: None,
                disk: disk_text.to_string(),
                draft: draft_body.to_string(),
                suggested_span: verify.suggested_span,
            }));
        }
        return Ok(ManagedApplyOutcome::Ready(out));
    }

    let report = inspect_managed_block_in_slice(raw, effective_from, profile_id)?;
    match report.status {
        ManagedBlockStatus::Corrupted | ManagedBlockStatus::Drifted => {
            let baseline = report.block.as_ref().map(|b| {
                format!(
                    "expected managed block '{}' sha256={}",
                    b.id, b.declared_sha256
                )
            });
            return Ok(ManagedApplyOutcome::Conflict(ManagedBlockConflict {
                issue: report.issue.unwrap_or(ManagedBlockIssue::MalformedMarker),
                detail: report
                    .detail
                    .unwrap_or_else(|| "managed block integrity check failed".into()),
                baseline,
                disk: disk_text.to_string(),
                draft: draft_body.to_string(),
                suggested_span: report.suggested_span,
            }));
        }
        ManagedBlockStatus::Valid => {
            let blk = report.block.expect("valid report must contain block");
            let rendered =
                render_managed_block(profile_id, draft_body, eol, blk.end_line_has_eol)?;
            let mut out = Vec::with_capacity(raw.len() + rendered.len());
            out.extend_from_slice(&raw[..blk.block_start]);
            out.extend_from_slice(rendered.as_bytes());
            out.extend_from_slice(&raw[blk.block_end..]);
            return Ok(ManagedApplyOutcome::Ready(out));
        }
        ManagedBlockStatus::Absent => {
            // Append cleanly while preserving exact reversibility on withdraw.
            let body_slice = &raw[effective_from..];
            let mut out = Vec::with_capacity(raw.len() + draft_body.len() + 160);
            out.extend_from_slice(raw);

            if body_slice.is_empty() {
                // Empty body (possibly empty file, BOM-only, or Frontmatter-only).
                if effective_from > bom_len && !raw[..effective_from].ends_with(b"\n") {
                    out.extend_from_slice(eol.as_bytes());
                }
                let rendered = render_managed_block(profile_id, draft_body, eol, false)?;
                out.extend_from_slice(rendered.as_bytes());
            } else if meta.has_trailing_newline {
                // Original already ends with a newline; end marker carries a trailing EOL.
                let rendered = render_managed_block(profile_id, draft_body, eol, true)?;
                out.extend_from_slice(rendered.as_bytes());
            } else {
                // Original has NO trailing newline; insert one separator EOL before begin
                // and omit trailing EOL after end so withdraw removes both cleanly.
                out.extend_from_slice(eol.as_bytes());
                let rendered = render_managed_block(profile_id, draft_body, eol, false)?;
                out.extend_from_slice(rendered.as_bytes());
            }
            return Ok(ManagedApplyOutcome::Ready(out));
        }
    }
}

/// Losslessly withdraw a valid managed block, restoring the original bytes byte-for-byte
/// when no external edits occurred.
pub fn withdraw_managed_block_in_slice(
    raw: &[u8],
    search_from: usize,
    profile_id: &str,
) -> Result<ManagedApplyOutcome, AppError> {
    let meta = detect_text_meta(raw)?;
    let (_, disk_text) = decode_utf8_lossless(raw)?;
    let bom_len = if meta.has_bom { UTF8_BOM.len() } else { 0 };
    let effective_from = search_from.max(bom_len);

    let report = inspect_managed_block_in_slice(raw, effective_from, profile_id)?;
    match report.status {
        ManagedBlockStatus::Absent => Ok(ManagedApplyOutcome::Ready(raw.to_vec())),
        ManagedBlockStatus::Corrupted | ManagedBlockStatus::Drifted => {
            Ok(ManagedApplyOutcome::Conflict(ManagedBlockConflict {
                issue: report.issue.unwrap_or(ManagedBlockIssue::MalformedMarker),
                detail: report
                    .detail
                    .unwrap_or_else(|| "cannot auto-withdraw damaged or drifted block".into()),
                baseline: report.block.as_ref().map(|b| {
                    format!(
                        "expected managed block '{}' sha256={}",
                        b.id, b.declared_sha256
                    )
                }),
                disk: disk_text.to_string(),
                draft: String::new(),
                suggested_span: report.suggested_span,
            }))
        }
        ManagedBlockStatus::Valid => {
            let blk = report.block.expect("valid report must contain block");
            let mut cut_start = blk.block_start;
            let cut_end = blk.block_end;

            // If block sits at EOF without trailing EOL and follows an inserted separator EOL,
            // strip exactly that single preceding EOL to restore original no-trailing-newline bytes.
            if cut_end == raw.len() && !blk.end_line_has_eol && cut_start > effective_from {
                if cut_start >= effective_from + 2 && &raw[cut_start - 2..cut_start] == b"\r\n" {
                    cut_start -= 2;
                } else if raw[cut_start - 1] == b'\n' {
                    cut_start -= 1;
                }
            }

            let mut out = Vec::with_capacity(raw.len().saturating_sub(cut_end - cut_start));
            out.extend_from_slice(&raw[..cut_start]);
            out.extend_from_slice(&raw[cut_end..]);
            Ok(ManagedApplyOutcome::Ready(out))
        }
    }
}
