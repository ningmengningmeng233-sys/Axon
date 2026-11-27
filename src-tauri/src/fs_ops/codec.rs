use crate::security::path_guard::CanonicalPath;
use chardetng::EncodingDetector;
use encoding_rs::{Encoding, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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
    let digest = Sha256::digest(bytes);
    hex::encode(&digest[..4])
}

pub fn read_text_lossless(
    path: &CanonicalPath,
    max_line_bytes: usize,
) -> Result<DecodedTextFile, CodecError> {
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

    if raw.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, had_err) = UTF_16LE.decode(&raw[2..]);
        if had_err {
            return Err(CodecError::DecodeFailed("invalid UTF-16LE sequence".into()));
        }
        return Ok((TextEncodingKind::Utf16Le, cow.into_owned()));
    }

    if raw.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, had_err) = UTF_16BE.decode(&raw[2..]);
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

    // Use chardetng + GBK/GB18030 detection
    let mut detector = EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(raw, true);
    let guessed = detector.guess(None, chardetng::Utf8Detection::Allow);

    let enc: &'static Encoding = if guessed == GBK || guessed == GB18030 {
        GBK
    } else {
        // Test GBK strict decode first if non-UTF8 (common on Windows CN)
        let (gbk_cow, _, gbk_err) = GBK.decode(raw);
        if !gbk_err {
            return Ok((TextEncodingKind::Gbk, gbk_cow.into_owned()));
        }
        guessed
    };

    let (cow, _, had_err) = enc.decode(raw);
    if had_err {
        return Err(CodecError::DecodeFailed(format!(
            "decoding failed with {}",
            enc.name()
        )));
    }
    let kind = if enc == GBK || enc == GB18030 {
        TextEncodingKind::Gbk
    } else if enc == UTF_8 {
        TextEncodingKind::Utf8
    } else {
        TextEncodingKind::Gbk
    };
    Ok((kind, cow.into_owned()))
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
            let (cow, _, _) = GBK.encode(text);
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
