use crate::security::path_guard::CanonicalPath;
use chardetng::EncodingDetector;
use encoding_rs::{Encoding, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextEncodingKind {
    Utf8,
    Utf8Bom,
    Gbk,
    Utf16Le,
    Utf16Be,
}

impl TextEncodingKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf8Bom => "utf-8-bom",
            Self::Gbk => "gbk",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    Lf,
    Crlf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedTextFile {
    pub text: String,
    pub encoding: TextEncodingKind,
    pub line_ending: LineEnding,
    pub etag: String,
    pub total_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    #[error("file appears to be binary")]
    BinaryFile,
    #[error("minified single line exceeds limit: {0} bytes")]
    MinifiedLineTooLong(usize),
    #[error("ETag mismatch (concurrent modification detected): expected {expected}, actual {actual}")]
    EtagMismatch { expected: String, actual: String },
    #[error("failed to decode text: {0}")]
    DecodeFailed(String),
    #[error("io error: {0}")]
    Io(String),
}

pub fn compute_etag(bytes: &[u8]) -> String {
    let digest = crate::crypto_util::sha256_bytes(bytes);
    crate::crypto_util::hex_encode(&digest[..4])
}

pub const MAX_TEXT_FILE_BYTES: u64 = 4 * 1024 * 1024;

pub fn read_text_lossless(
    path: &CanonicalPath,
    max_line_bytes: usize,
) -> Result<DecodedTextFile, CodecError> {
    let meta = fs::metadata(path.as_path()).map_err(|e| CodecError::Io(e.to_string()))?;
    if meta.len() > MAX_TEXT_FILE_BYTES {
        return Err(CodecError::Io(format!(
            "file too large ({} bytes > {} bytes limit)",
            meta.len(),
            MAX_TEXT_FILE_BYTES
        )));
    }
    let raw = fs::read(path.as_path()).map_err(|e| CodecError::Io(e.to_string()))?;
    let etag = compute_etag(&raw);

    let (encoding, decoded_raw) = decode_bytes(&raw)?;

    let line_ending = if decoded_raw.contains("\r\n") {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    };

    let normalized = if line_ending == LineEnding::Crlf {
        decoded_raw.replace("\r\n", "\n")
    } else {
        decoded_raw
    };

    for line in normalized.split('\n') {
        if line.len() > max_line_bytes {
            return Err(CodecError::MinifiedLineTooLong(line.len()));
        }
    }

    let total_lines = if normalized.is_empty() {
        0
    } else {
        normalized.split('\n').count()
    };

    Ok(DecodedTextFile {
        text: normalized,
        encoding,
        line_ending,
        etag,
        total_lines,
    })
}

pub fn write_text_atomic_lossless(
    path: &CanonicalPath,
    utf8_text: &str,
    encoding: TextEncodingKind,
    line_ending: LineEnding,
    expected_etag: Option<&str>,
) -> Result<String, CodecError> {
    let target = path.as_path();

    if let Some(expected) = expected_etag {
        if !target.exists() {
            return Err(CodecError::EtagMismatch {
                expected: expected.to_string(),
                actual: "<missing>".to_string(),
            });
        }
        let current = fs::read(target).map_err(|e| CodecError::Io(e.to_string()))?;
        let actual = compute_etag(&current);
        if actual != expected {
            return Err(CodecError::EtagMismatch {
                expected: expected.to_string(),
                actual,
            });
        }
    }

    let restored_text = match line_ending {
        LineEnding::Lf => utf8_text.replace("\r\n", "\n"),
        LineEnding::Crlf => utf8_text.replace("\r\n", "\n").replace('\n', "\r\n"),
    };

    let bytes = encode_bytes(&restored_text, encoding);
    let new_etag = compute_etag(&bytes);

    let parent = target
        .parent()
        .ok_or_else(|| CodecError::Io("target path has no parent directory".into()))?;
    fs::create_dir_all(parent).map_err(|e| CodecError::Io(e.to_string()))?;

    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp_path = parent.join(format!(".{}.lb_tmp.{}", fname, uuid::Uuid::new_v4().simple()));

    let write_res = (|| -> Result<(), CodecError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| CodecError::Io(e.to_string()))?;
        f.write_all(&bytes)
            .map_err(|e| CodecError::Io(e.to_string()))?;
        f.sync_all().map_err(|e| CodecError::Io(e.to_string()))?;
        drop(f);
        fs::rename(&tmp_path, target).map_err(|e| CodecError::Io(e.to_string()))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res?;
    Ok(new_etag)
}

fn decode_bytes(raw: &[u8]) -> Result<(TextEncodingKind, String), CodecError> {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let body = &raw[3..];
        if body.iter().take(8192).any(|&b| b == 0) {
            return Err(CodecError::BinaryFile);
        }
        let s = std::str::from_utf8(body)
            .map_err(|e| CodecError::DecodeFailed(e.to_string()))?
            .to_string();
        return Ok((TextEncodingKind::Utf8Bom, s));
    }

    // Check UTF-32 BOM before UTF-16LE (FF FE 00 00 starts with FF FE!)
    if raw.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) || raw.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return Err(CodecError::DecodeFailed(
            "UTF-32 encoded text is not supported; convert to UTF-8 first".into(),
        ));
    }

    if raw.starts_with(&[0xFF, 0xFE]) {
        let (cow, had_err) = UTF_16LE.decode_with_bom_removal(&raw);
        if had_err {
            return Err(CodecError::DecodeFailed("invalid UTF-16LE sequence".into()));
        }
        return Ok((TextEncodingKind::Utf16Le, cow.into_owned()));
    }

    if raw.starts_with(&[0xFE, 0xFF]) {
        let (cow, had_err) = UTF_16BE.decode_with_bom_removal(&raw);
        if had_err {
            return Err(CodecError::DecodeFailed("invalid UTF-16BE sequence".into()));
        }
        return Ok((TextEncodingKind::Utf16Be, cow.into_owned()));
    }

    // Check for NUL bytes (binary file)
    if raw.iter().take(8192).any(|&b| b == 0) {
        return Err(CodecError::BinaryFile);
    }

    if let Ok(s) = std::str::from_utf8(raw) {
        return Ok((TextEncodingKind::Utf8, s.to_string()));
    }

    // Use chardetng cleanly without forcing unrelated encodings (Windows-1252 / Shift-JIS) or corrupted UTF-8 through GBK
    let mut detector = EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(raw, true);
    let guessed = detector.guess(None, chardetng::Utf8Detection::Allow);

    if guessed == UTF_8 {
        return Err(CodecError::DecodeFailed(
            "invalid UTF-8 byte sequence; refusing lossy GB18030 fallback".into(),
        ));
    }

    let enc: &'static Encoding = if guessed == GBK || guessed == GB18030 {
        GB18030
    } else {
        return Err(CodecError::DecodeFailed(format!(
            "unsupported non-UTF-8 encoding for lossless roundtrip: {}",
            guessed.name()
        )));
    };

    let (cow, _, had_err) = enc.decode(raw);
    if had_err {
        return Err(CodecError::DecodeFailed(format!(
            "decoding failed with {}",
            enc.name()
        )));
    }
    Ok((TextEncodingKind::Gbk, cow.into_owned()))
}

fn encode_bytes(text: &str, encoding: TextEncodingKind) -> Vec<u8> {
    match encoding {
        TextEncodingKind::Utf8 => text.as_bytes().to_vec(),
        TextEncodingKind::Utf8Bom => {
            let mut v = Vec::with_capacity(text.len() + 3);
            v.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            v.extend_from_slice(text.as_bytes());
            v
        }
        TextEncodingKind::Gbk => {
            // Use GB18030 (superset of GBK, identical byte output for GBK range without HTML-entity mangling)
            let (cow, _, _) = GB18030.encode(text);
            cow.into_owned()
        }
        TextEncodingKind::Utf16Le => {
            let mut v = Vec::with_capacity(text.len() * 2 + 2);
            v.extend_from_slice(&[0xFF, 0xFE]);
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        }
        TextEncodingKind::Utf16Be => {
            let mut v = Vec::with_capacity(text.len() * 2 + 2);
            v.extend_from_slice(&[0xFE, 0xFF]);
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_be_bytes());
            }
            v
        }
    }
}
