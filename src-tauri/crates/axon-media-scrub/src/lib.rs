use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn static_media_format(s: &str) -> &'static str {
    match s {
        "jpeg" => "jpeg",
        "png" => "png",
        "webp" => "webp",
        "pdf" => "pdf",
        "heic" => "heic",
        "raw" => "raw",
        "tiff_raw" => "tiff_raw",
        "empty" => "empty",
        _ => "unknown",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScrubReport {
    pub detected_format: &'static str,
    pub stripped_segments: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

impl<'de> Deserialize<'de> for ScrubReport {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            detected_format: String,
            stripped_segments: usize,
            bytes_before: usize,
            bytes_after: usize,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            detected_format: static_media_format(&w.detected_format),
            stripped_segments: w.stripped_segments,
            bytes_before: w.bytes_before,
            bytes_after: w.bytes_after,
        })
    }
}

fn detect_high_risk_heic_or_raw(raw: &[u8]) -> Option<&'static str> {
    // ISO Base Media File Format (HEIC / HEIF / AVIF / Canon CR3)
    if raw.len() >= 12 && &raw[4..8] == b"ftyp" {
        let scan_end = raw.len().min(64);
        let brands = &raw[8..scan_end];
        for chunk in brands.chunks(4) {
            if matches!(
                chunk,
                b"heic"
                    | b"heix"
                    | b"hevc"
                    | b"hevx"
                    | b"heim"
                    | b"heis"
                    | b"mif1"
                    | b"msf1"
                    | b"avif"
                    | b"avis"
            ) {
                return Some("heic");
            }
            if chunk == b"crx " {
                return Some("raw");
            }
        }
    }

    // TIFF / DNG / Canon CR2 / Nikon NEF / Sony ARW
    if raw.len() >= 4 && (&raw[..4] == b"II*\0" || &raw[..4] == b"MM\0*") {
        return Some("tiff_raw");
    }

    // Fujifilm RAF / Olympus ORF / Panasonic RW2
    if raw.starts_with(b"FUJIFILMCCD-RAW")
        || raw.starts_with(b"IIRO")
        || raw.starts_with(b"IIRS")
        || raw.starts_with(b"IIU\0")
    {
        return Some("raw");
    }

    None
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn scrub_jpeg_lossless(raw: &[u8]) -> Result<(Vec<u8>, ScrubReport), String> {
    if raw.len() < 4 || raw[0] != 0xFF || raw[1] != 0xD8 {
        return Err("无效的 JPEG 文件头".to_string());
    }

    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    let mut pos = 2usize;
    let mut stripped = 0usize;

    while pos < raw.len() {
        if raw[pos] != 0xFF {
            return Err("JPEG 段结构损坏（未对齐 0xFF 标记）".to_string());
        }
        while pos < raw.len() && raw[pos] == 0xFF {
            pos += 1;
        }
        let Some(&marker) = raw.get(pos) else {
            return Err("JPEG 标记半截截断".to_string());
        };
        pos += 1;

        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            return Ok((
                out.clone(),
                ScrubReport {
                    detected_format: "jpeg",
                    stripped_segments: stripped,
                    bytes_before: raw.len(),
                    bytes_after: out.len(),
                },
            ));
        }
        if marker == 0x00 || marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            out.extend_from_slice(&[0xFF, marker]);
            continue;
        }

        let Some(len_slice) = raw.get(pos..pos + 2) else {
            return Err("JPEG 段长度字段截断".to_string());
        };
        let seg_len = u16::from_be_bytes([len_slice[0], len_slice[1]]) as usize;
        if seg_len < 2 {
            return Err("JPEG 段长度非法（小于 2 字节）".to_string());
        }
        let Some(seg_end) = pos.checked_add(seg_len).filter(|&e| e <= raw.len()) else {
            return Err("JPEG 段内容半截损坏或越界".to_string());
        };

        if marker == 0xDA {
            // SOS (Start of Scan): ensure trailing entropy stream has an EOI (FF D9) and copy untouched!
            let entropy_and_tail = &raw[seg_end..];
            let has_eoi = entropy_and_tail
                .windows(2)
                .any(|w| w[0] == 0xFF && w[1] == 0xD9);
            if !has_eoi {
                return Err("JPEG 图像压缩扫描数据截断（缺少 EOI 结束标记）".to_string());
            }
            out.extend_from_slice(&[0xFF, 0xDA]);
            out.extend_from_slice(&raw[pos..]);
            return Ok((
                out.clone(),
                ScrubReport {
                    detected_format: "jpeg",
                    stripped_segments: stripped,
                    bytes_before: raw.len(),
                    bytes_after: out.len(),
                },
            ));
        }

        let payload = &raw[pos + 2..seg_end];
        let should_strip = match marker {
            // APP1 (EXIF / GPS / XMP), APP13 (Photoshop IPTC), COM (Comment), vendor APP3..APP12 / APP15
            0xE1 | 0xED | 0xFE | 0xE3..=0xEC | 0xEF => true,
            // APP2: preserve ICC_PROFILE color management only; strip FlashPix / MPF camera tags
            0xE2 => !payload.starts_with(b"ICC_PROFILE\0"),
            _ => false,
        };

        if should_strip {
            stripped += 1;
        } else {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&raw[pos..seg_end]);
        }
        pos = seg_end;
    }

    Err("JPEG 文件未正常闭合（缺少 SOS/EOI）".to_string())
}

fn scrub_png_lossless(raw: &[u8]) -> Result<(Vec<u8>, ScrubReport), String> {
    if !raw.starts_with(PNG_SIG) {
        return Err("无效的 PNG 文件头".to_string());
    }

    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(PNG_SIG);
    let mut pos = 8usize;
    let mut stripped = 0usize;
    let mut saw_ihdr = false;
    let mut saw_iend = false;

    while pos < raw.len() {
        let Some(hdr) = raw.get(pos..pos + 8) else {
            return Err("PNG 数据块头截断".to_string());
        };
        let chunk_len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let chunk_type = &hdr[4..8];
        let Some(data_end) = (pos + 8)
            .checked_add(chunk_len)
            .filter(|&e| e <= raw.len())
        else {
            return Err("PNG 数据块内容半截损坏".to_string());
        };
        let Some(crc_end) = data_end.checked_add(4).filter(|&e| e <= raw.len()) else {
            return Err("PNG 数据块 CRC 字段截断".to_string());
        };

        if !saw_ihdr {
            if chunk_type != b"IHDR" {
                return Err("PNG 首块不是 IHDR".to_string());
            }
            saw_ihdr = true;
        }

        let should_strip = matches!(
            chunk_type,
            b"eXIf" | b"tEXt" | b"zTXt" | b"iTXt" | b"tIME"
        );
        if should_strip {
            stripped += 1;
        } else {
            let type_and_data = &raw[pos + 4..data_end];
            let fresh_crc = crc32_ieee(type_and_data);
            out.extend_from_slice(&(chunk_len as u32).to_be_bytes());
            out.extend_from_slice(type_and_data);
            out.extend_from_slice(&fresh_crc.to_be_bytes());
        }

        pos = crc_end;
        if chunk_type == b"IEND" {
            saw_iend = true;
            break;
        }
    }

    if !saw_ihdr || !saw_iend {
        return Err("PNG 文件未正常闭合（缺少 IEND 结束块）".to_string());
    }

    Ok((
        out.clone(),
        ScrubReport {
            detected_format: "png",
            stripped_segments: stripped,
            bytes_before: raw.len(),
            bytes_after: out.len(),
        },
    ))
}

fn scrub_webp_lossless(raw: &[u8]) -> Result<(Vec<u8>, ScrubReport), String> {
    if raw.len() < 12 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WEBP" {
        return Err("无效的 WebP RIFF 文件头".to_string());
    }

    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&[0u8; 4]); // placeholder for updated RIFF length
    out.extend_from_slice(b"WEBP");

    let mut pos = 12usize;
    let mut stripped = 0usize;
    let mut kept_chunks = 0usize;

    while pos < raw.len() {
        let Some(hdr) = raw.get(pos..pos + 8) else {
            return Err("WebP 子块头部半截损坏".to_string());
        };
        let fourcc = &hdr[0..4];
        let chunk_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let Some(data_end) = (pos + 8)
            .checked_add(chunk_len)
            .filter(|&e| e <= raw.len())
        else {
            return Err("WebP 子块负载半截损坏".to_string());
        };
        let pad = chunk_len & 1;
        let next_pos = if pad == 1 && data_end < raw.len() {
            data_end + 1
        } else {
            data_end
        };

        if matches!(fourcc, b"EXIF" | b"XMP ") {
            stripped += 1;
        } else {
            kept_chunks += 1;
            out.extend_from_slice(fourcc);
            out.extend_from_slice(&(chunk_len as u32).to_le_bytes());
            if fourcc == b"VP8X" && chunk_len == 10 {
                let mut vp8x = [0u8; 10];
                vp8x.copy_from_slice(&raw[pos + 8..data_end]);
                // Clear EXIF (0x08) and XMP (0x04) presence bits in VP8X flags byte
                vp8x[0] &= !(0x08 | 0x04);
                out.extend_from_slice(&vp8x);
            } else {
                out.extend_from_slice(&raw[pos + 8..data_end]);
            }
            if pad == 1 {
                out.push(0u8);
            }
        }
        pos = next_pos;
    }

    if kept_chunks == 0 {
        return Err("WebP 缺少有效图像块".to_string());
    }

    let riff_payload_len = u32::try_from(out.len().saturating_sub(8))
        .map_err(|_| "WebP 文件长度溢出".to_string())?;
    out[4..8].copy_from_slice(&riff_payload_len.to_le_bytes());

    Ok((
        out.clone(),
        ScrubReport {
            detected_format: "webp",
            stripped_segments: stripped,
            bytes_before: raw.len(),
            bytes_after: out.len(),
        },
    ))
}

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from + needle.len() > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| from + rel)
}

fn scrub_pdf_info_and_xmp_in_place(raw: &[u8]) -> Result<(Vec<u8>, ScrubReport), String> {
    if !raw.starts_with(b"%PDF-") {
        return Err("无效的 PDF 文件头".to_string());
    }
    if find_subslice(raw, b"%%EOF", 0).is_none() {
        return Err("PDF 文件半截损坏（缺少 %%EOF 尾部标记）".to_string());
    }

    // Preserve exact byte length so PDF `xref` byte-offset tables never shift or break!
    let mut out = raw.to_vec();
    let mut stripped = 0usize;

    const PDF_META_KEYS: &[&[u8]] = &[
        b"/Author",
        b"/Creator",
        b"/Producer",
        b"/Title",
        b"/Subject",
        b"/Keywords",
        b"/CreationDate",
        b"/ModDate",
        b"/Company",
        b"/SourceModified",
    ];

    for key in PDF_META_KEYS {
        let mut search_from = 0usize;
        while let Some(key_pos) = find_subslice(&out, key, search_from) {
            let mut cursor = key_pos + key.len();
            // Ensure key boundary (not a prefix of another key like /AuthorExtra)
            if let Some(&next_b) = out.get(cursor) {
                if next_b.is_ascii_alphabetic() {
                    search_from = cursor;
                    continue;
                }
            }
            while cursor < out.len() && matches!(out[cursor], b' ' | b'\t' | b'\r' | b'\n') {
                cursor += 1;
            }
            if cursor >= out.len() {
                break;
            }

            if out[cursor] == b'(' {
                // Literal PDF string `(...)` with escape and nested paren tracking
                let val_start = cursor;
                cursor += 1;
                let mut depth = 1usize;
                let mut escaped = false;
                while cursor < out.len() && depth > 0 {
                    let b = out[cursor];
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                    }
                    cursor += 1;
                }
                if depth == 0 && cursor > val_start + 2 {
                    // Replace `(sensitive...)` with `()` followed by spaces of identical byte width
                    out[val_start] = b'(';
                    out[val_start + 1] = b')';
                    for b in &mut out[val_start + 2..cursor] {
                        *b = b' ';
                    }
                    stripped += 1;
                }
                search_from = cursor;
            } else if out[cursor] == b'<' && out.get(cursor + 1) != Some(&b'<') {
                // Hex PDF string `<FEFF...>`
                let val_start = cursor;
                cursor += 1;
                while cursor < out.len() && out[cursor] != b'>' {
                    cursor += 1;
                }
                if cursor < out.len() && out[cursor] == b'>' {
                    cursor += 1;
                    if cursor > val_start + 2 {
                        out[val_start] = b'<';
                        out[val_start + 1] = b'>';
                        for b in &mut out[val_start + 2..cursor] {
                            *b = b' ';
                        }
                        stripped += 1;
                    }
                }
                search_from = cursor;
            } else {
                search_from = cursor;
            }
        }
    }

    // Blank inline XMP `<x:xmpmeta ... </x:xmpmeta>` metadata streams with spaces (preserving xref length)
    let mut xmp_from = 0usize;
    while let Some(start) = find_subslice(&out, b"<x:xmpmeta", xmp_from) {
        if let Some(end_tag) = find_subslice(&out, b"</x:xmpmeta>", start) {
            let end = end_tag + b"</x:xmpmeta>".len();
            for b in &mut out[start..end] {
                if *b != b'\n' && *b != b'\r' {
                    *b = b' ';
                }
            }
            stripped += 1;
            xmp_from = end;
        } else {
            break;
        }
    }

    Ok((
        out,
        ScrubReport {
            detected_format: "pdf",
            stripped_segments: stripped,
            bytes_before: raw.len(),
            bytes_after: raw.len(),
        },
    ))
}

/// Inspects binary magic bytes (never trusting file extensions) and losslessly strips
/// EXIF GPS coordinates, camera/device models, `+08:00` timezones, XMP/IPTC blocks, and PDF author tags.
/// When `strict_block_unsupported == true`, disguised high-risk formats (`HEIC`/`RAW`) or unknown/corrupted
/// blobs are rejected with a plain-Chinese explanation.
pub fn scrub_media_bytes(
    raw: &[u8],
    strict_block_unsupported: bool,
) -> Result<(Vec<u8>, ScrubReport), String> {
    if raw.is_empty() {
        if strict_block_unsupported {
            return Err("附件内容为空，已由防风控净身器拦截".to_string());
        }
        return Ok((
            Vec::new(),
            ScrubReport {
                detected_format: "empty",
                stripped_segments: 0,
                bytes_before: 0,
                bytes_after: 0,
            },
        ));
    }

    if let Some(risky_kind) = detect_high_risk_heic_or_raw(raw) {
        if strict_block_unsupported {
            return Err(format!(
                "严格防风控拦截：检测到疑似 {} 原片格式（含拍摄定位与硬件序列号风险，改后缀名无效），请先另存为标准 PNG 或 JPEG 后再上传",
                risky_kind.to_ascii_uppercase()
            ));
        }
        return Ok((
            raw.to_vec(),
            ScrubReport {
                detected_format: risky_kind,
                stripped_segments: 0,
                bytes_before: raw.len(),
                bytes_after: raw.len(),
            },
        ));
    }

    if raw.len() >= 3 && raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF {
        return scrub_jpeg_lossless(raw);
    }
    if raw.starts_with(PNG_SIG) {
        return scrub_png_lossless(raw);
    }
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        return scrub_webp_lossless(raw);
    }
    if raw.starts_with(b"%PDF-") {
        return scrub_pdf_info_and_xmp_in_place(raw);
    }

    // Check truncated headers of known formats so half-corrupted uploads never slip through silently
    if raw.starts_with(&[0xFF, 0xD8])
        || raw.starts_with(b"\x89PNG")
        || raw.starts_with(b"RIFF")
        || raw.starts_with(b"%PDF")
    {
        return Err("附件二进制头部截断或半截损坏，无法安全剥离元数据".to_string());
    }

    if strict_block_unsupported {
        return Err(
            "严格防风控拦截：暂不支持对该附件格式做无损元数据净身，请转换为标准 PNG、JPEG、WebP 或 PDF 后再上传"
                .to_string(),
        );
    }

    Ok((
        raw.to_vec(),
        ScrubReport {
            detected_format: "unknown",
            stripped_segments: 0,
            bytes_before: raw.len(),
            bytes_after: raw.len(),
        },
    ))
}

fn canonical_mime_for_format(fmt: &str) -> Option<&'static str> {
    match fmt {
        "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        "pdf" => Some("application/pdf"),
        _ => None,
    }
}

fn scrub_single_data_uri(uri: &str, strict_mode: bool) -> Result<Option<String>, String> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("data:") {
        return Ok(None);
    }
    let Some((header, b64_part)) = trimmed.split_once(";base64,") else {
        return Ok(None);
    };
    let declared_mime = &header["data:".len()..];
    if !declared_mime.starts_with("image/") && declared_mime != "application/pdf" {
        return Ok(None);
    }

    let compact_b64: String = b64_part.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let decoded = match base64::engine::general_purpose::STANDARD
        .decode(&compact_b64)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact_b64))
    {
        Ok(b) => b,
        Err(_) => {
            if strict_mode {
                return Err("内联附件 Base64 数据损坏，已拦截发送".to_string());
            }
            return Ok(None);
        }
    };

    let (clean_bytes, report) = match scrub_media_bytes(&decoded, strict_mode) {
        Ok(res) => res,
        Err(e) => {
            if strict_mode {
                return Err(e);
            }
            return Ok(None);
        }
    };

    if report.stripped_segments == 0 {
        return Ok(None);
    }

    let out_mime = canonical_mime_for_format(report.detected_format).unwrap_or(declared_mime);
    let reencoded = base64::engine::general_purpose::STANDARD.encode(&clean_bytes);
    Ok(Some(format!("data:{};base64,{}", out_mime, reencoded)))
}

/// Automatically scrubs inline `data:image/...;base64,...` and `data:application/pdf;base64,...`
/// parts inside OpenAI-compatible `messages` payloads, returning the count of scrubbed attachments.
pub fn scrub_chat_payload_inline_media(
    payload: &mut Value,
    strict_mode: bool,
) -> Result<usize, String> {
    let Some(messages) = payload
        .as_object_mut()
        .and_then(|o| o.get_mut("messages"))
        .and_then(|v| v.as_array_mut())
    else {
        return Ok(0);
    };

    let mut scrubbed_count = 0usize;
    for msg in messages.iter_mut() {
        let Some(parts) = msg
            .as_object_mut()
            .and_then(|m| m.get_mut("content"))
            .and_then(|c| c.as_array_mut())
        else {
            continue;
        };

        for part in parts.iter_mut() {
            let Some(pobj) = part.as_object_mut() else {
                continue;
            };
            // 1. {"type": "image_url", "image_url": {"url": "data:..."}}
            if let Some(url_val) = pobj
                .get_mut("image_url")
                .and_then(|iu| iu.as_object_mut())
                .and_then(|iu| iu.get_mut("url"))
            {
                if let Some(s) = url_val.as_str() {
                    if let Some(clean_uri) = scrub_single_data_uri(s, strict_mode)? {
                        *url_val = Value::String(clean_uri);
                        scrubbed_count += 1;
                        continue;
                    }
                }
            }
            // 2. {"type": "input_image", "image_url": "data:..."}
            if let Some(url_val) = pobj.get_mut("image_url") {
                if let Some(s) = url_val.as_str() {
                    if let Some(clean_uri) = scrub_single_data_uri(s, strict_mode)? {
                        *url_val = Value::String(clean_uri);
                        scrubbed_count += 1;
                        continue;
                    }
                }
            }
            // 3. {"type": "file" | "input_file", "file": {"file_data": "data:..."}}
            if let Some(fd_val) = pobj
                .get_mut("file")
                .and_then(|f| f.as_object_mut())
                .and_then(|f| f.get_mut("file_data"))
            {
                if let Some(s) = fd_val.as_str() {
                    if let Some(clean_uri) = scrub_single_data_uri(s, strict_mode)? {
                        *fd_val = Value::String(clean_uri);
                        scrubbed_count += 1;
                    }
                }
            }
        }
    }

    Ok(scrubbed_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    pub(crate) fn build_sample_jpeg_with_exif_gps() -> (Vec<u8>, Vec<u8>) {
        let mut jpg = Vec::new();
        // SOI
        jpg.extend_from_slice(&[0xFF, 0xD8]);
        // APP0 JFIF (16 bytes)
        let app0_payload = b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
        jpg.extend_from_slice(&[0xFF, 0xE0]);
        jpg.extend_from_slice(&((app0_payload.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(app0_payload);
        // APP1 EXIF with GPS coordinates, device model, and +08:00 timezone
        let exif_payload =
            b"Exif\0\0GPS:31.2304N,121.4737E;Model=Xiaomi 25113PN0EC;OffsetTime=+08:00";
        jpg.extend_from_slice(&[0xFF, 0xE1]);
        jpg.extend_from_slice(&((exif_payload.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(exif_payload);
        // DQT minimal table
        let dqt_payload = [0u8; 65];
        jpg.extend_from_slice(&[0xFF, 0xDB]);
        jpg.extend_from_slice(&((dqt_payload.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(&dqt_payload);
        // SOS header + compressed entropy stream + EOI
        let mut sos_and_entropy = Vec::new();
        let sos_hdr = [0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00];
        sos_and_entropy.extend_from_slice(&[0xFF, 0xDA]);
        sos_and_entropy.extend_from_slice(&sos_hdr);
        sos_and_entropy.extend_from_slice(&[0xA5, 0x5A, 0xFF, 0x00, 0x12, 0x34, 0x99]);
        sos_and_entropy.extend_from_slice(&[0xFF, 0xD9]);
        jpg.extend_from_slice(&sos_and_entropy);

        (jpg, sos_and_entropy)
    }

    fn make_png_chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = Vec::with_capacity(12 + data.len());
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(ctype);
        chunk.extend_from_slice(data);
        let crc = crc32_ieee(&chunk[4..]);
        chunk.extend_from_slice(&crc.to_be_bytes());
        chunk
    }

    fn build_sample_png_with_exif_and_text() -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(PNG_SIG);
        png.extend_from_slice(&make_png_chunk(
            b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0],
        ));
        png.extend_from_slice(&make_png_chunk(
            b"eXIf",
            b"MM\0*GPS:39.9042N,116.4074E;Xiaomi 25113PN0EC;+08:00",
        ));
        png.extend_from_slice(&make_png_chunk(
            b"tEXt",
            b"Creation Time\02026-12-19T11:00:00+08:00 Xiaomi 25113PN0EC",
        ));
        png.extend_from_slice(&make_png_chunk(b"IDAT", &[0x78, 0x9C, 0x63, 0x00, 0x00]));
        png.extend_from_slice(&make_png_chunk(b"IEND", &[]));
        png
    }

    fn build_sample_webp_with_exif() -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        // VP8X chunk with EXIF (0x08) and XMP (0x04) bits set
        let vp8x_data = [0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&(vp8x_data.len() as u32).to_le_bytes());
        body.extend_from_slice(&vp8x_data);
        // VP8 image chunk
        let vp8_data = [0x9D, 0x01, 0x2A, 0x01, 0x00, 0x01, 0x00, 0x00];
        body.extend_from_slice(b"VP8 ");
        body.extend_from_slice(&(vp8_data.len() as u32).to_le_bytes());
        body.extend_from_slice(&vp8_data);
        // EXIF chunk
        let exif_data = b"Exif\0\0Xiaomi 25113PN0EC GPS:22.5431N,114.0579E +08:00";
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&(exif_data.len() as u32).to_le_bytes());
        body.extend_from_slice(exif_data);
        if exif_data.len() % 2 == 1 {
            body.push(0);
        }

        let mut riff = Vec::with_capacity(8 + body.len());
        riff.extend_from_slice(b"RIFF");
        riff.extend_from_slice(&(body.len() as u32).to_le_bytes());
        riff.extend_from_slice(&body);
        riff
    }

    fn build_sample_pdf_with_info() -> Vec<u8> {
        b"%PDF-1.7\n1 0 obj\n<< /Author (Xiaomi 25113PN0EC LocalUser) /CreationDate (D:20261219120000+08'00') /ModDate (D:20261219120000+08:00) >>\nendobj\n<x:xmpmeta>GPS:31.23N +08:00 Xiaomi 25113PN0EC</x:xmpmeta>\n%%EOF\n".to_vec()
    }

    #[test]
    fn meta_scrub_strips_jpeg_png_webp_gps_and_blocks_disguised_heic_in_strict_mode() {
        let sensitive_markers: &[&[u8]] = &[
            b"Xiaomi 25113PN0EC",
            b"+08:00",
            b"+08'00'",
            b"GPS:",
        ];

        // 1. JPEG: APP1 EXIF stripped, SOS entropy stream byte-for-byte identical
        let (jpg_in, expected_sos_tail) = build_sample_jpeg_with_exif_gps();
        let (jpg_clean, jpg_rep) =
            scrub_media_bytes(&jpg_in, true).expect("valid JPEG must scrub cleanly");
        assert_eq!(jpg_rep.detected_format, "jpeg");
        assert!(jpg_rep.stripped_segments >= 1);
        for m in sensitive_markers {
            assert!(!contains_subslice(&jpg_clean, m), "JPEG leaked {:?}", m);
        }
        assert!(
            jpg_clean.ends_with(&expected_sos_tail),
            "JPEG SOS compressed entropy stream must remain byte-for-byte untouched"
        );

        // 2. PNG: eXIf & tEXt stripped, valid IHDR/IDAT/IEND kept
        let png_in = build_sample_png_with_exif_and_text();
        let (png_clean, png_rep) =
            scrub_media_bytes(&png_in, true).expect("valid PNG must scrub cleanly");
        assert_eq!(png_rep.detected_format, "png");
        assert_eq!(png_rep.stripped_segments, 2);
        for m in sensitive_markers {
            assert!(!contains_subslice(&png_clean, m), "PNG leaked {:?}", m);
        }

        // 3. WebP: EXIF chunk stripped, VP8X EXIF/XMP flags cleared, RIFF header length updated
        let webp_in = build_sample_webp_with_exif();
        let (webp_clean, webp_rep) =
            scrub_media_bytes(&webp_in, true).expect("valid WebP must scrub cleanly");
        assert_eq!(webp_rep.detected_format, "webp");
        assert_eq!(webp_rep.stripped_segments, 1);
        let updated_riff_len = u32::from_le_bytes([
            webp_clean[4],
            webp_clean[5],
            webp_clean[6],
            webp_clean[7],
        ]) as usize;
        assert_eq!(updated_riff_len + 8, webp_clean.len());
        assert_eq!(webp_clean[20] & (0x08 | 0x04), 0, "VP8X EXIF/XMP bits must be cleared");
        for m in sensitive_markers {
            assert!(!contains_subslice(&webp_clean, m), "WebP leaked {:?}", m);
        }

        // 4. PDF: /Info & XMP wiped in-place while preserving exact xref byte length
        let pdf_in = build_sample_pdf_with_info();
        let (pdf_clean, pdf_rep) =
            scrub_media_bytes(&pdf_in, true).expect("valid PDF must scrub cleanly");
        assert_eq!(pdf_rep.detected_format, "pdf");
        assert_eq!(pdf_clean.len(), pdf_in.len(), "PDF byte offsets must not shift");
        for m in sensitive_markers {
            assert!(!contains_subslice(&pdf_clean, m), "PDF leaked {:?}", m);
        }

        // 5. Disguised HEIC (`ftypheic` renamed to `.jpg`) blocked in strict mode
        let disguised_heic = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heicGPS:+08:00";
        let heic_err = scrub_media_bytes(disguised_heic, true)
            .expect_err("disguised HEIC must be blocked in strict mode");
        assert!(heic_err.contains("HEIC") && heic_err.contains("PNG"));

        // 6. Half-truncated inputs never panic
        for truncated in [
            &jpg_in[..10],
            &png_in[..18],
            &webp_in[..15],
            &pdf_in[..24],
            b"\xFF\xD8\xFF\xE1\xFF",
        ] {
            assert!(scrub_media_bytes(truncated, true).is_err());
        }
    }
}
