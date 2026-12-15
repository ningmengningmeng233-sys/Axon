//! 执行字段与审批展示一致性守卫（P0-02）。
//!
//! 锁定 Unicode 标准版本：`16.0.0`（UAX #44 `DerivedGeneralCategory.txt`）。
//! 禁用类别：全量 `Cc`（Control）、`Cf`（Format）、`Zl`（Line Separator）、`Zp`（Paragraph Separator）。
//!
//! Unicode® Copyright and Terms of Use (Unicode License v3):
//! Copyright © 1991-2024 Unicode, Inc. All rights reserved.
//! Distributed under the Terms of Use in https://www.unicode.org/copyright.html
//! and https://www.unicode.org/license.txt (SPDX-License-Identifier: Unicode-3.0).

use std::cmp::Ordering;
use std::fmt;

pub const MAX_TOOL_NAME_UTF8_BYTES: usize = 128;
pub const MAX_PATH_UTF8_BYTES: usize = 4_096;
pub const MAX_COMMAND_UTF8_BYTES: usize = 4_096;
pub const UNICODE_TABLE_VERSION: &str = "16.0.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForbiddenUnicodeCategory {
    Cc,
    Cf,
    Zl,
    Zp,
}

impl ForbiddenUnicodeCategory {
    pub fn as_code(self) -> &'static str {
        match self {
            Self::Cc => "Cc",
            Self::Cf => "Cf",
            Self::Zl => "Zl",
            Self::Zp => "Zp",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Cc => "控制字符 (Cc)",
            Self::Cf => "不可见格式或双向控制字符 (Cf)",
            Self::Zl => "行分隔符 (Zl)",
            Self::Zp => "段分隔符 (Zp)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForbiddenUnicodeHit {
    pub byte_offset: usize,
    pub ch: char,
    pub code_point: u32,
    pub category: ForbiddenUnicodeCategory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalFieldKind {
    ToolName,
    Path,
    Command,
    DecodedCommand,
}

impl ApprovalFieldKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::ToolName => "工具名称",
            Self::Path => "路径参数",
            Self::Command => "执行命令",
            Self::DecodedCommand => "PowerShell -EncodedCommand 解码命令",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalInputError {
    Empty {
        field: ApprovalFieldKind,
    },
    TooLong {
        field: ApprovalFieldKind,
        actual_bytes: usize,
        max_bytes: usize,
    },
    ForbiddenChar {
        field: ApprovalFieldKind,
        hit: ForbiddenUnicodeHit,
    },
}

impl fmt::Display for ApprovalInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { field } => {
                write!(f, "{}不能为空，已拒绝执行", field.label_zh())
            }
            Self::TooLong {
                field,
                actual_bytes,
                max_bytes,
            } => write!(
                f,
                "{}长度超出限制（当前 {} 字节，上限 {} 字节），已直接拒绝，不会截断放行",
                field.label_zh(),
                actual_bytes,
                max_bytes
            ),
            Self::ForbiddenChar { field, hit } => write!(
                f,
                "{}包含禁止的 Unicode {} U+{:04X}（位于第 {} 字节），已拒绝执行",
                field.label_zh(),
                hit.category.label_zh(),
                hit.code_point,
                hit.byte_offset
            ),
        }
    }
}

impl std::error::Error for ApprovalInputError {}

/// Unicode 16.0.0 UAX #44 `DerivedGeneralCategory.txt` 全量 `Cc / Cf / Zl / Zp` 紧凑有序不相交区间表。
pub const FORBIDDEN_UNICODE_RANGES: &[(u32, u32, ForbiddenUnicodeCategory)] = &[
    (0x0000, 0x001F, ForbiddenUnicodeCategory::Cc),
    (0x007F, 0x009F, ForbiddenUnicodeCategory::Cc),
    (0x00AD, 0x00AD, ForbiddenUnicodeCategory::Cf),
    (0x0600, 0x0605, ForbiddenUnicodeCategory::Cf),
    (0x061C, 0x061C, ForbiddenUnicodeCategory::Cf),
    (0x06DD, 0x06DD, ForbiddenUnicodeCategory::Cf),
    (0x070F, 0x070F, ForbiddenUnicodeCategory::Cf),
    (0x0890, 0x0891, ForbiddenUnicodeCategory::Cf),
    (0x08E2, 0x08E2, ForbiddenUnicodeCategory::Cf),
    (0x180E, 0x180E, ForbiddenUnicodeCategory::Cf),
    (0x200B, 0x200F, ForbiddenUnicodeCategory::Cf),
    (0x2028, 0x2028, ForbiddenUnicodeCategory::Zl),
    (0x2029, 0x2029, ForbiddenUnicodeCategory::Zp),
    (0x202A, 0x202E, ForbiddenUnicodeCategory::Cf),
    (0x2060, 0x2064, ForbiddenUnicodeCategory::Cf),
    (0x2066, 0x206F, ForbiddenUnicodeCategory::Cf),
    (0xFEFF, 0xFEFF, ForbiddenUnicodeCategory::Cf),
    (0xFFF9, 0xFFFB, ForbiddenUnicodeCategory::Cf),
    (0x110BD, 0x110BD, ForbiddenUnicodeCategory::Cf),
    (0x110CD, 0x110CD, ForbiddenUnicodeCategory::Cf),
    (0x13430, 0x1343F, ForbiddenUnicodeCategory::Cf),
    (0x1BCA0, 0x1BCA3, ForbiddenUnicodeCategory::Cf),
    (0x1D173, 0x1D17A, ForbiddenUnicodeCategory::Cf),
    (0xE0001, 0xE0001, ForbiddenUnicodeCategory::Cf),
    (0xE0020, 0xE007F, ForbiddenUnicodeCategory::Cf),
];

pub fn classify_forbidden_code_point(cp: u32) -> Option<ForbiddenUnicodeCategory> {
    FORBIDDEN_UNICODE_RANGES
        .binary_search_by(|&(start, end, _)| {
            if cp < start {
                Ordering::Greater
            } else if cp > end {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        })
        .ok()
        .map(|idx| FORBIDDEN_UNICODE_RANGES[idx].2)
}

pub fn classify_forbidden_unicode(ch: char) -> Option<ForbiddenUnicodeCategory> {
    classify_forbidden_code_point(ch as u32)
}

pub fn find_forbidden_unicode(input: &str) -> Option<ForbiddenUnicodeHit> {
    for (byte_offset, ch) in input.char_indices() {
        if let Some(category) = classify_forbidden_unicode(ch) {
            return Some(ForbiddenUnicodeHit {
                byte_offset,
                ch,
                code_point: ch as u32,
                category,
            });
        }
    }
    None
}

/// 仅用于普通文本/Diff 预览安全提示：豁免代码与文档常见的 `\t`、`\n`、`\r`。
pub fn find_forbidden_unicode_in_preview(input: &str) -> Option<ForbiddenUnicodeHit> {
    for (byte_offset, ch) in input.char_indices() {
        if matches!(ch, '\t' | '\n' | '\r') {
            continue;
        }
        if let Some(category) = classify_forbidden_unicode(ch) {
            return Some(ForbiddenUnicodeHit {
                byte_offset,
                ch,
                code_point: ch as u32,
                category,
            });
        }
    }
    None
}

fn validate_field_common(
    value: &str,
    field: ApprovalFieldKind,
    max_bytes: usize,
    reject_empty: bool,
) -> Result<(), ApprovalInputError> {
    if let Some(hit) = find_forbidden_unicode(value) {
        return Err(ApprovalInputError::ForbiddenChar { field, hit });
    }
    if value.len() > max_bytes {
        return Err(ApprovalInputError::TooLong {
            field,
            actual_bytes: value.len(),
            max_bytes,
        });
    }
    if reject_empty && value.trim().is_empty() {
        return Err(ApprovalInputError::Empty { field });
    }
    Ok(())
}

pub fn validate_tool_name(name: &str) -> Result<(), ApprovalInputError> {
    validate_field_common(
        name,
        ApprovalFieldKind::ToolName,
        MAX_TOOL_NAME_UTF8_BYTES,
        true,
    )
}

pub fn validate_path_input(path: &str) -> Result<(), ApprovalInputError> {
    validate_field_common(path, ApprovalFieldKind::Path, MAX_PATH_UTF8_BYTES, true)
}

pub fn validate_command_input(command: &str) -> Result<(), ApprovalInputError> {
    validate_field_common(
        command,
        ApprovalFieldKind::Command,
        MAX_COMMAND_UTF8_BYTES,
        false,
    )
}

pub fn validate_command_non_empty(command: &str) -> Result<(), ApprovalInputError> {
    validate_field_common(
        command,
        ApprovalFieldKind::Command,
        MAX_COMMAND_UTF8_BYTES,
        true,
    )
}

pub fn validate_decoded_command_input(decoded: &str) -> Result<(), ApprovalInputError> {
    validate_field_common(
        decoded,
        ApprovalFieldKind::DecodedCommand,
        MAX_COMMAND_UTF8_BYTES,
        true,
    )
}
