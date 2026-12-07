use lingoball_v2_lib::{fs_ops::codec::*, security::path_guard::PathGuard};

#[test]
fn gbk_utf16le_utf8bom_crlf_roundtrip_etag_lock_and_minified_guard() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();

    let (gbk_bytes, _, _) = encoding_rs::GBK.encode("你好世界\r\n第二行");
    std::fs::write(dir.path().join("gbk.txt"), &gbk_bytes).unwrap();
    let gbk_p = guard.validate_read("gbk.txt").unwrap();
    let dec = read_text_lossless(&gbk_p, 20 * 1024).unwrap();
    assert_eq!(dec.encoding, TextEncodingKind::Gbk);
    assert_eq!(dec.line_ending, LineEnding::Crlf);
    assert_eq!(dec.text, "你好世界\n第二行");

    let bad = write_text_atomic_lossless(&gbk_p, "改写", dec.encoding, dec.line_ending, Some("00000000"));
    assert!(matches!(bad, Err(CodecError::EtagMismatch { .. })));
    assert_eq!(std::fs::read(gbk_p.as_path()).unwrap(), gbk_bytes.as_ref());

    write_text_atomic_lossless(&gbk_p, "你好世界\n第三行", dec.encoding, dec.line_ending, Some(&dec.etag)).unwrap();
    let (expected_gbk, _, _) = encoding_rs::GBK.encode("你好世界\r\n第三行");
    assert_eq!(std::fs::read(gbk_p.as_path()).unwrap(), expected_gbk.as_ref());

    let mut u8bom = vec![0xEFu8, 0xBB, 0xBF];
    u8bom.extend_from_slice("灵桥\r\n测试".as_bytes());
    std::fs::write(dir.path().join("bom.txt"), &u8bom).unwrap();
    let bom_p = guard.validate_read("bom.txt").unwrap();
    let bom_dec = read_text_lossless(&bom_p, 20 * 1024).unwrap();
    assert_eq!(bom_dec.encoding, TextEncodingKind::Utf8Bom);
    write_text_atomic_lossless(&bom_p, "灵桥\n完成", bom_dec.encoding, bom_dec.line_ending, Some(&bom_dec.etag)).unwrap();
    let bom_after = std::fs::read(bom_p.as_path()).unwrap();
    assert!(bom_after.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(String::from_utf8_lossy(&bom_after[3..]).contains("\r\n"));

    let mut utf16 = vec![0xFFu8, 0xFE];
    for u in "灵桥".encode_utf16() { utf16.extend_from_slice(&u.to_le_bytes()); }
    std::fs::write(dir.path().join("u16.txt"), &utf16).unwrap();
    assert_eq!(read_text_lossless(&guard.validate_read("u16.txt").unwrap(), 20 * 1024).unwrap().encoding, TextEncodingKind::Utf16Le);

    std::fs::write(dir.path().join("raw.bin"), &[0x89u8, 0x50, 0x4E, 0x47, 0x00, 0x00, 0x01]).unwrap();
    assert!(matches!(read_text_lossless(&guard.validate_read("raw.bin").unwrap(), 20 * 1024), Err(CodecError::BinaryFile)));

    std::fs::write(dir.path().join("min.js"), "x".repeat(21 * 1024)).unwrap();
    assert!(matches!(read_text_lossless(&guard.validate_read("min.js").unwrap(), 20 * 1024), Err(CodecError::MinifiedLineTooLong(_))));
}

#[test]
fn corrupted_utf8_returns_decode_failed_and_never_rewrites_as_gbk() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();

    // Predominantly valid UTF-8 Chinese text with a stray 0xFF byte at the end
    let mut stray_ff = "中文测试内容需要保持原样不被破坏，防止误判为GB18030编码导致乱码。".as_bytes().to_vec();
    stray_ff.push(0xFF);
    std::fs::write(dir.path().join("corrupt_ff.txt"), &stray_ff).unwrap();
    let p_ff = guard.validate_read("corrupt_ff.txt").unwrap();
    let res_ff = read_text_lossless(&p_ff, 20 * 1024);
    assert!(
        matches!(res_ff, Err(CodecError::DecodeFailed(_))),
        "corrupted UTF-8 with stray 0xFF must fail decoding rather than falling back to GB18030, got: {:?}",
        res_ff
    );
    assert_eq!(std::fs::read(p_ff.as_path()).unwrap(), stray_ff);

    // Truncated multi-byte UTF-8 sequence at end of file
    let full = "中文测试边界内容：智枢安全编码校验".as_bytes();
    let truncated = full[..full.len() - 1].to_vec();
    std::fs::write(dir.path().join("corrupt_trunc.txt"), &truncated).unwrap();
    let p_trunc = guard.validate_read("corrupt_trunc.txt").unwrap();
    let res_trunc = read_text_lossless(&p_trunc, 20 * 1024);
    assert!(
        matches!(res_trunc, Err(CodecError::DecodeFailed(_))),
        "truncated UTF-8 must fail decoding rather than falling back to GB18030, got: {:?}",
        res_trunc
    );
    assert_eq!(std::fs::read(p_trunc.as_path()).unwrap(), truncated);
}

#[test]
fn gb18030_four_byte_char_roundtrips_losslessly() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();

    // 𠮷 (U+20BB7) is a 4-byte GB18030 character paired with normal Chinese context
    let sample = "中文测试𠮷名字与常规编码内容\r\n第二行𠮷";
    let (gb18030_bytes, _, had_err) = encoding_rs::GB18030.encode(sample);
    assert!(!had_err);
    std::fs::write(dir.path().join("gb18030.txt"), &gb18030_bytes).unwrap();

    let p = guard.validate_read("gb18030.txt").unwrap();
    let dec = read_text_lossless(&p, 20 * 1024).unwrap();
    assert_eq!(dec.encoding, TextEncodingKind::Gbk);
    assert_eq!(dec.line_ending, LineEnding::Crlf);
    assert!(dec.text.contains('𠮷'));

    write_text_atomic_lossless(&p, &dec.text, dec.encoding, dec.line_ending, Some(&dec.etag)).unwrap();
    assert_eq!(std::fs::read(p.as_path()).unwrap(), gb18030_bytes.as_ref());
}
