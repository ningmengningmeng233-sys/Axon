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
