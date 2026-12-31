//! 编译期构建版别身份（`Lite` / `Full`）与零执行静态二进制标记扫描（P0-01 / P2-04 / 裁决 1）。
//!
//! 关键不变量：
//! - 静态扫描逻辑**绝不在源码常量区拼出完整的另一版字面量**（如 `AXON_BUILD_EDITION=lite\0` 与 `...=full\0`），
//!   确保编译产物 `.rdata` 中有且仅有本版唯一一条 `AXON_BUILD_EDITION=<edition>\0` 标记；
//! - `detect_binary_edition` 若同时检出两版标记或均未检出，一律返回 `None`（身份不明 -> 拒绝自动安装）。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 编译期构建版别（与 `channel` 发布渠道解耦）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildEdition {
    Lite,
    Full,
}

impl BuildEdition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lite => "lite",
            Self::Full => "full",
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::Lite => Self::Full,
            Self::Full => Self::Lite,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("lite") {
            Some(Self::Lite)
        } else if trimmed.eq_ignore_ascii_case("full") {
            Some(Self::Full)
        } else {
            None
        }
    }

    /// 运行时在堆/栈上构造目标版别标记字节（不将双版完整字面量写入二进制 `.rdata`）。
    pub fn marker_bytes_vec(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(PREFIX_HEAD);
        out.extend_from_slice(PREFIX_TAIL);
        out.extend_from_slice(self.as_str().as_bytes());
        out.push(0);
        out
    }
}

impl fmt::Display for BuildEdition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// 拆分为两段独立常量，避免扫描器代码本身在二进制 `.rdata` 中留下完整的假标记。
const PREFIX_HEAD: &[u8] = b"AXON_BUILD";
const PREFIX_TAIL: &[u8] = b"_EDITION=";
const PREFIX_LEN: usize = 19; // PREFIX_HEAD.len() + PREFIX_TAIL.len()

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn resolve_compile_edition() -> BuildEdition {
    match option_env!("AXON_RESOLVED_EDITION") {
        Some(raw) if bytes_eq(raw.as_bytes(), b"lite") => BuildEdition::Lite,
        Some(raw) if bytes_eq(raw.as_bytes(), b"full") => BuildEdition::Full,
        _ => {
            if cfg!(feature = "personal-gateways")
                || (cfg!(feature = "agent-rules") && cfg!(feature = "multi-instance"))
            {
                BuildEdition::Full
            } else {
                BuildEdition::Lite
            }
        }
    }
}

/// 当前编译产物的唯一版别身份（由 `build.rs` 输出的 `AXON_RESOLVED_EDITION` 与 Cargo 特性决定）。
pub const CURRENT_EDITION: BuildEdition = resolve_compile_edition();

const fn build_edition_marker_array(ed: BuildEdition) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut idx = 0usize;

    let mut i = 0usize;
    while i < PREFIX_HEAD.len() {
        out[idx] = PREFIX_HEAD[i];
        idx += 1;
        i += 1;
    }

    let mut j = 0usize;
    while j < PREFIX_TAIL.len() {
        out[idx] = PREFIX_TAIL[j];
        idx += 1;
        j += 1;
    }

    let ed_bytes = ed.as_str().as_bytes();
    let mut k = 0usize;
    while k < ed_bytes.len() && idx < 31 {
        out[idx] = ed_bytes[k];
        idx += 1;
        k += 1;
    }

    out[idx] = 0;
    out
}

/// 嵌入可执行文件只读段的 32 字节版别静态标记（形如 `AXON_BUILD_EDITION=lite\0...` 或 `...=full\0...`）。
/// 供 `scripts/package_release.mjs` 与 `updater/swap.rs` 零执行静态扫描校验。
#[used]
#[no_mangle]
pub static AXON_BUILD_EDITION_MARKER: [u8; 32] = build_edition_marker_array(CURRENT_EDITION);

/// 读取嵌入当前二进制的静态版别标记切片（同时防止 LTO 误裁剪 `AXON_BUILD_EDITION_MARKER`）。
pub fn current_edition_marker() -> &'static [u8; 32] {
    std::hint::black_box(&AXON_BUILD_EDITION_MARKER)
}

/// 零执行静态扫描二进制字节流中的 `AXON_BUILD_EDITION=<lite|full>\0` 标记。
///
/// - 仅命中 `lite` -> `Some(BuildEdition::Lite)`
/// - 仅命中 `full` -> `Some(BuildEdition::Full)`
/// - 未命中或同时命中两版（身份冲突/损坏） -> `None`（fail-closed）
pub fn detect_binary_edition(bytes: &[u8]) -> Option<BuildEdition> {
    if bytes.len() < PREFIX_LEN + 5 {
        return None;
    }
    let mut saw_lite = false;
    let mut saw_full = false;
    let last_start = bytes.len() - (PREFIX_LEN + 5);
    let mut pos = 0usize;

    while pos <= last_start {
        if bytes[pos] == PREFIX_HEAD[0]
            && bytes[pos..pos + PREFIX_HEAD.len()] == *PREFIX_HEAD
            && bytes[pos + PREFIX_HEAD.len()..pos + PREFIX_LEN] == *PREFIX_TAIL
        {
            let suffix = &bytes[pos + PREFIX_LEN..pos + PREFIX_LEN + 5];
            if suffix == b"lite\0" {
                saw_lite = true;
            } else if suffix == b"full\0" {
                saw_full = true;
            }
            if saw_lite && saw_full {
                return None;
            }
            pos += PREFIX_LEN + 5;
        } else {
            pos += 1;
        }
    }

    match (saw_lite, saw_full) {
        (true, false) => Some(BuildEdition::Lite),
        (false, true) => Some(BuildEdition::Full),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{current_edition_marker, detect_binary_edition, BuildEdition, CURRENT_EDITION};

    #[test]
    fn embedded_marker_matches_current_edition_uniquely() {
        let marker = current_edition_marker();
        assert_eq!(detect_binary_edition(marker), Some(CURRENT_EDITION));
        assert_ne!(detect_binary_edition(marker), Some(CURRENT_EDITION.other()));
    }

    #[test]
    fn detect_binary_edition_handles_lite_full_missing_and_ambiguous() {
        let mut lite_bin = b"MZ\x90\x00padding".to_vec();
        lite_bin.extend_from_slice(&BuildEdition::Lite.marker_bytes_vec());
        lite_bin.extend_from_slice(b"tail");
        assert_eq!(detect_binary_edition(&lite_bin), Some(BuildEdition::Lite));

        let mut full_bin = b"MZ\x90\x00padding".to_vec();
        full_bin.extend_from_slice(&BuildEdition::Full.marker_bytes_vec());
        assert_eq!(detect_binary_edition(&full_bin), Some(BuildEdition::Full));

        // Missing marker -> None
        assert_eq!(detect_binary_edition(b"MZ\x90\x00NO_MARKER_HERE"), None);

        // Ambiguous (both markers present) -> fail-closed None
        let mut both = lite_bin.clone();
        both.extend_from_slice(&BuildEdition::Full.marker_bytes_vec());
        assert_eq!(detect_binary_edition(&both), None);
    }
}
