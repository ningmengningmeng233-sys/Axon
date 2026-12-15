use super::approval::{
    ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
    VerifiedApprovalFacts,
};
use super::approval_input::{
    classify_forbidden_code_point, classify_forbidden_unicode, find_forbidden_unicode,
    find_forbidden_unicode_in_preview, validate_command_input, validate_command_non_empty,
    validate_decoded_command_input, validate_path_input, validate_tool_name, ApprovalFieldKind,
    ApprovalInputError, ForbiddenUnicodeCategory, FORBIDDEN_UNICODE_RANGES,
    MAX_COMMAND_UTF8_BYTES, MAX_PATH_UTF8_BYTES, MAX_TOOL_NAME_UTF8_BYTES, UNICODE_TABLE_VERSION,
};
use super::cmd_guard::{CmdGuard, RiskLevel};
use super::path_guard::PathGuard;
use crate::mcp::tools::{
    FindFilesArgs, LingoMcpService, ListDirectoryArgs, ManageJobArgs, ReadDroppedFileArgs,
    ReadFilesArgs, ReadFilesItem, RunCommandArgs, SearchTextArgs, TOOL_NAMES,
};
use crate::{resolve_approval_core, AppRuntimeState};
use base64::Engine as _;
use std::time::Duration;

fn encode_utf16le_b64(s: &str) -> String {
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn unicode_16_table_is_sorted_disjoint_and_covers_all_range_boundaries() {
    assert_eq!(UNICODE_TABLE_VERSION, "16.0.0");
    assert_eq!(FORBIDDEN_UNICODE_RANGES.len(), 25);

    let mut prev_end: Option<u32> = None;
    let mut tested_boundaries = 0usize;

    for &(start, end, cat) in FORBIDDEN_UNICODE_RANGES {
        assert!(start <= end);
        if let Some(pe) = prev_end {
            assert!(start > pe, "区间必须严格递增且互不重叠: {start:#X} <= {pe:#X}");
        }
        prev_end = Some(end);

        // 区间起点与终点必须命中预期类别
        assert_eq!(classify_forbidden_code_point(start), Some(cat));
        assert_eq!(classify_forbidden_code_point(end), Some(cat));
        tested_boundaries += 2;

        // 区间外邻接码点（若不落入其它禁用区间）必须放行
        if start > 0 {
            let before = start - 1;
            let in_other = FORBIDDEN_UNICODE_RANGES
                .iter()
                .any(|&(s, e, _)| before >= s && before <= e);
            if !in_other {
                assert_eq!(
                    classify_forbidden_code_point(before),
                    None,
                    "U+{before:04X} 不应被误判为禁用字符"
                );
                tested_boundaries += 1;
            }
        }
        if end < 0x10_FFFF {
            let after = end + 1;
            let in_other = FORBIDDEN_UNICODE_RANGES
                .iter()
                .any(|&(s, e, _)| after >= s && after <= e);
            if !in_other {
                assert_eq!(
                    classify_forbidden_code_point(after),
                    None,
                    "U+{after:04X} 不应被误判为禁用字符"
                );
                tested_boundaries += 1;
            }
        }
    }

    assert!(tested_boundaries >= 90);
}

#[test]
fn all_cc_cf_zl_zp_code_points_and_bidi_zero_width_are_classified_accurately() {
    // 全量 Cc: 0x00..=0x1F 与 0x7F..=0x9F
    let mut cc_count = 0usize;
    for cp in (0x0000u32..=0x001F).chain(0x007F..=0x009F) {
        let ch = char::from_u32(cp).unwrap();
        assert_eq!(
            classify_forbidden_unicode(ch),
            Some(ForbiddenUnicodeCategory::Cc),
            "U+{cp:04X} 应识别为 Cc"
        );
        cc_count += 1;
    }
    assert_eq!(cc_count, 65);

    // 关键 Cf（含双向覆盖、零宽字符、Unicode 16.0 新增/保留 Cf）
    let cf_samples: &[(u32, &str)] = &[
        (0x00AD, "SHY"),
        (0x0600, "Arabic Number Sign"),
        (0x0605, "Arabic Number Mark Above"),
        (0x061C, "ALM"),
        (0x06DD, "Arabic End of Ayah"),
        (0x070F, "Syriac Abbreviation Mark"),
        (0x0890, "Arabic Pound Mark Above"),
        (0x0891, "Arabic Piastre Mark Above"),
        (0x08E2, "Arabic Disputed End of Ayah"),
        (0x180E, "Mongolian Vowel Separator"),
        (0x200B, "ZWSP"),
        (0x200C, "ZWNJ"),
        (0x200D, "ZWJ"),
        (0x200E, "LRM"),
        (0x200F, "RLM"),
        (0x202A, "LRE"),
        (0x202B, "RLE"),
        (0x202C, "PDF"),
        (0x202D, "LRO"),
        (0x202E, "RLO"),
        (0x2060, "WJ"),
        (0x2061, "Function Application"),
        (0x2064, "Invisible Plus"),
        (0x2066, "LRI"),
        (0x2067, "RLI"),
        (0x2068, "FSI"),
        (0x2069, "PDI"),
        (0x206F, "Nominal Digit Shapes"),
        (0xFEFF, "BOM / ZWNBSP"),
        (0xFFF9, "Interlinear Anchor"),
        (0xFFFB, "Interlinear Terminator"),
        (0x110BD, "Kaithi Number Sign"),
        (0x110CD, "Kaithi Number Sign Above"),
        (0x13430, "Egyptian Hieroglyph Vertical Joiner"),
        (0x1343F, "Egyptian Hieroglyph End Walled Enclosure"),
        (0x1BCA0, "Shorthand Format Letter Overlap"),
        (0x1BCA3, "Shorthand Format Up Step"),
        (0x1D173, "Musical Symbol Begin Beam"),
        (0x1D17A, "Musical Symbol End Phrase"),
        (0xE0001, "Language Tag"),
        (0xE0020, "Tag Space"),
        (0xE007F, "Cancel Tag"),
    ];
    for &(cp, desc) in cf_samples {
        let ch = char::from_u32(cp).unwrap();
        assert_eq!(
            classify_forbidden_unicode(ch),
            Some(ForbiddenUnicodeCategory::Cf),
            "U+{cp:04X} ({desc}) 应识别为 Cf"
        );
    }

    // Zl / Zp
    assert_eq!(
        classify_forbidden_unicode('\u{2028}'),
        Some(ForbiddenUnicodeCategory::Zl)
    );
    assert_eq!(
        classify_forbidden_unicode('\u{2029}'),
        Some(ForbiddenUnicodeCategory::Zp)
    );

    // 正常可见字符（ASCII、中文、Emoji、NBSP）不得误杀
    for ok_ch in [' ', 'a', 'Z', '0', '/', '\\', '-', '_', '.', '中', '文', '\u{00A0}', '😀']
    {
        assert_eq!(classify_forbidden_unicode(ok_ch), None);
    }
}

#[test]
fn utf8_byte_limits_enforce_exact_boundaries_without_truncation() {
    // 1. 工具名 127 / 128 / 129 B（ASCII 与多字节中文）
    assert_eq!(MAX_TOOL_NAME_UTF8_BYTES, 128);
    assert!(validate_tool_name(&"a".repeat(127)).is_ok());
    assert!(validate_tool_name(&"a".repeat(128)).is_ok());
    let tool_129 = "a".repeat(129);
    let err_t = validate_tool_name(&tool_129).unwrap_err();
    assert!(matches!(
        err_t,
        ApprovalInputError::TooLong {
            field: ApprovalFieldKind::ToolName,
            actual_bytes: 129,
            max_bytes: 128
        }
    ));
    assert!(err_t.to_string().contains("129"));
    assert!(err_t.to_string().contains("128"));

    // 多字节中文工具名：42 * 3 + 2 = 128 B 允许；43 * 3 = 129 B 拒绝
    let tool_cn_128 = format!("{}ab", "工".repeat(42));
    assert_eq!(tool_cn_128.len(), 128);
    assert!(validate_tool_name(&tool_cn_128).is_ok());
    let tool_cn_129 = "工".repeat(43);
    assert_eq!(tool_cn_129.len(), 129);
    assert!(validate_tool_name(&tool_cn_129).is_err());
    assert!(validate_tool_name("").is_err());
    assert!(validate_tool_name("   ").is_err());

    // 2. 路径 4095 / 4096 / 4097 B（ASCII 与多字节中文）
    assert_eq!(MAX_PATH_UTF8_BYTES, 4_096);
    assert!(validate_path_input(&"p".repeat(4_095)).is_ok());
    assert!(validate_path_input(&"p".repeat(4_096)).is_ok());
    let path_4097 = "p".repeat(4_097);
    let err_p = validate_path_input(&path_4097).unwrap_err();
    assert!(matches!(
        err_p,
        ApprovalInputError::TooLong {
            field: ApprovalFieldKind::Path,
            actual_bytes: 4_097,
            max_bytes: 4_096
        }
    ));

    let path_cn_4096 = format!("{}a", "文".repeat(1365)); // 1365*3 + 1 = 4096
    assert_eq!(path_cn_4096.len(), 4_096);
    assert!(validate_path_input(&path_cn_4096).is_ok());
    let path_cn_4097 = format!("{}ab", "文".repeat(1365)); // 4097
    assert_eq!(path_cn_4097.len(), 4_097);
    assert!(validate_path_input(&path_cn_4097).is_err());
    assert!(validate_path_input("").is_err());

    // 3. 命令 4095 / 4096 / 4097 B（ASCII 与多字节中文）
    assert_eq!(MAX_COMMAND_UTF8_BYTES, 4_096);
    assert!(validate_command_input(&"c".repeat(4_095)).is_ok());
    assert!(validate_command_input(&"c".repeat(4_096)).is_ok());
    let cmd_4097 = "c".repeat(4_097);
    let err_c = validate_command_input(&cmd_4097).unwrap_err();
    assert!(matches!(
        err_c,
        ApprovalInputError::TooLong {
            field: ApprovalFieldKind::Command,
            actual_bytes: 4_097,
            max_bytes: 4_096
        }
    ));

    let cmd_cn_4096 = format!("echo {}a", "字".repeat(1363)); // 5 + 4089 + 1 = 4095
    assert_eq!(cmd_cn_4096.len(), 4_095);
    assert!(validate_command_input(&cmd_cn_4096).is_ok());
    let cmd_cn_exact = format!("echo {}ab", "字".repeat(1363)); // 4096
    assert_eq!(cmd_cn_exact.len(), 4_096);
    assert!(validate_command_input(&cmd_cn_exact).is_ok());
    let cmd_cn_over = format!("echo {}abc", "字".repeat(1363)); // 4097
    assert_eq!(cmd_cn_over.len(), 4_097);
    assert!(validate_command_input(&cmd_cn_over).is_err());
    assert!(validate_command_non_empty("   ").is_err());
}

#[test]
fn registered_backend_tool_names_pass_validation_and_error_messages_are_chinese_without_leaks() {
    for name in TOOL_NAMES {
        assert!(validate_tool_name(name).is_ok(), "工具名 {name} 必须合法");
    }
    let router = LingoMcpService::build_tool_router();
    for name in router.map.keys() {
        assert!(validate_tool_name(name.as_ref()).is_ok());
    }

    let secret_path = "C:\\Users\\Alice\\secret\\id_rsa\u{202E}txt";
    let err = validate_path_input(secret_path).unwrap_err().to_string();
    assert!(err.contains("路径参数"));
    assert!(err.contains("U+202E"));
    assert!(!err.contains("Alice"), "错误文案不得泄露个人路径");
    assert!(!err.contains("id_rsa"), "错误文案不得泄露文件名");
}

#[test]
fn cmd_guard_blocks_raw_and_powershell_encoded_command_hidden_unicode_and_oversize() {
    let ws = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(ws.path()).unwrap();

    // 1. 直接命令包含 Cc / Cf / Zl / Zp（含末尾换行/制表/行段分隔）
    for bad_cmd in [
        "git status\0",
        "git status\t",
        "git status\nrm -rf /",
        "git status\rdir",
        "echo \x1b[31mred",
        "echo \u{007F}",
        "echo \u{0085}",
        "echo \u{00AD}hi",
        "echo \u{061C}hi",
        "echo \u{200B}hi",
        "echo \u{202E}txt.exe",
        "echo \u{2066}hi\u{2069}",
        "echo \u{FEFF}hi",
        "echo \u{2028}hi",
        "echo \u{2029}hi",
        "echo \u{13430}hi",
        "echo \u{E0001}hi",
    ] {
        let cls = CmdGuard::classify(bad_cmd, &guard);
        assert_eq!(cls.level, RiskLevel::Red, "应判为 Red: {bad_cmd:?}");
        assert!(!cls.allow_session_whitelist);
        assert!(CmdGuard::validate_command_and_encoded(bad_cmd).is_err());
    }

    // 2. PowerShell -EncodedCommand 及其缩写变体在 UTF-16LE 解码后含隐藏 Cc/Cf/Zl/Zp
    let hidden_payloads = [
        "echo ok\u{0000}",
        "echo ok\t--flag",
        "echo ok\nrm -rf /",
        "echo ok\r\nwhoami",
        "echo ok\u{0085}",
        "echo ok\u{200B}",
        "echo ok\u{202E}exe",
        "echo ok\u{2069}",
        "echo ok\u{061C}",
        "echo ok\u{FEFF}",
        "\u{2028}echo ok",
        "echo ok\u{2029}",
        "echo ok\u{13430}",
        "echo ok\u{E0001}",
    ];
    for flag in ["-EncodedCommand", "-ec", "-enc", "-e", "-en", "-e^c"] {
        for payload in hidden_payloads {
            let b64 = encode_utf16le_b64(payload);
            let cmd = format!("powershell {flag} {b64}");
            let cls = CmdGuard::classify(&cmd, &guard);
            assert_eq!(
                cls.level,
                RiskLevel::Red,
                "解码含隐藏禁用字符必须拦截: {flag} / {payload:?}"
            );
            assert!(!cls.allow_session_whitelist);
            assert!(
                CmdGuard::validate_command_and_encoded(&cmd).is_err(),
                "validate_command_and_encoded 必须拒绝: {flag} / {payload:?}"
            );
        }
    }

    // 3. 原始 Base64 < 4096 B，但解码成 UTF-8 后超过 4096 B（1500 个中文 = 3000B UTF-16LE = 4000B Base64 -> 4500B UTF-8）
    let cn_1500 = "中".repeat(1500);
    let b64_cn_over = encode_utf16le_b64(&cn_1500);
    let ps_over = format!("pwsh -enc {b64_cn_over}");
    assert!(ps_over.len() <= MAX_COMMAND_UTF8_BYTES);
    assert_eq!(CmdGuard::classify(&ps_over, &guard).level, RiskLevel::Red);
    assert!(CmdGuard::validate_command_and_encoded(&ps_over).is_err());

    // 4. 普通非 PowerShell 的 `-e` 参数不会误杀
    assert!(CmdGuard::validate_command_and_encoded("grep -e main src/").is_ok());
    assert!(validate_decoded_command_input("echo ok").is_ok());
}

#[tokio::test]
async fn mcp_tools_reject_invalid_paths_and_commands_on_entry_and_never_execute() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("ok.txt"), "hello\n").unwrap();
    let svc = LingoMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_| true);

    let bad_paths = [
        format!("a{}.txt", "b".repeat(4_096)),
        "bad\u{202E}txt".to_string(),
        "bad\u{200B}file.txt".to_string(),
        "bad\0file.txt".to_string(),
        "bad\tfile.txt".to_string(),
        "bad\nfile.txt".to_string(),
        "bad\u{2028}file.txt".to_string(),
        "bad\u{2029}file.txt".to_string(),
    ];

    for bad_path in &bad_paths {
        assert!(svc.call_read_file_for_test(bad_path, None).await.is_err());
        assert!(svc
            .call_write_file_for_test(bad_path, "content", None)
            .await
            .is_err());
        assert!(svc
            .call_write_binary_for_test(bad_path, "AQID", false, None)
            .await
            .is_err());
        assert!(svc
            .edit_file_for_test(bad_path, "a", "b")
            .await
            .is_err());
        assert!(svc.delete_path_for_test(bad_path).await.is_err());
        assert!(svc.move_path_for_test("ok.txt", bad_path).await.is_err());
        assert!(svc.move_path_for_test(bad_path, "dst.txt").await.is_err());

        let r_list = svc
            .list_directory_for_test(ListDirectoryArgs {
                path: Some(bad_path.clone()),
                depth: None,
            })
            .await
            .unwrap();
        assert_eq!(r_list.is_error, Some(true));

        let r_find = svc
            .find_files_for_test(FindFilesArgs {
                workspace_root: Some(bad_path.clone()),
                pattern: "*".into(),
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(r_find.is_error, Some(true));

        let r_search = svc
            .search_text_for_test(SearchTextArgs {
                workspace_root: Some(bad_path.clone()),
                query: "hello".into(),
                is_regex: None,
                glob: None,
                max_results: None,
                context_lines: None,
            })
            .await
            .unwrap();
        assert_eq!(r_search.is_error, Some(true));

        let r_reads = svc
            .read_files_for_test(ReadFilesArgs {
                files: vec![ReadFilesItem {
                    path: bad_path.clone(),
                    start_line: None,
                    end_line: None,
                    if_none_match: None,
                }],
            })
            .await
            .unwrap();
        assert_eq!(r_reads.is_error, Some(true));

        let r_job = svc
            .manage_job_for_test(ManageJobArgs {
                workspace_root: Some(bad_path.clone()),
                action: "list".into(),
                job_id: None,
                offset: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(r_job.is_error, Some(true));

        let r_drop = svc
            .read_dropped_file_for_test(ReadDroppedFileArgs {
                path: Some(bad_path.clone()),
            })
            .await
            .unwrap();
        assert_eq!(r_drop.is_error, Some(true));
    }

    // run_command 拒绝对超长命令、含禁用字符命令、含隐藏禁用字符的 -EncodedCommand、非法 cwd
    let marker = ws.path().join("must_not_exist.txt");
    let b64_bidi = encode_utf16le_b64("echo pwn\u{202E}ok");
    for bad_cmd in [
        format!("echo {}", "x".repeat(4_097)),
        "echo hi\u{202E}there".to_string(),
        "echo hi\u{200B}there".to_string(),
        "echo hi\u{2028}there".to_string(),
        "echo hi\nNew-Item must_not_exist.txt".to_string(),
        format!("powershell -ec {b64_bidi}"),
    ] {
        let res = svc
            .run_command_for_test(RunCommandArgs {
                command: bad_cmd,
                cwd: None,
                background: None,
                reason: Some("非法命令拦截测试".into()),
            })
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true));
        assert!(!marker.exists());
    }

    let bad_cwd = svc
        .run_command_for_test(RunCommandArgs {
            command: "git status".into(),
            cwd: Some("sub\u{202E}dir".into()),
            background: None,
            reason: Some("非法 cwd 测试".into()),
        })
        .await
        .unwrap();
    assert_eq!(bad_cwd.is_error, Some(true));
}

#[tokio::test]
async fn resolve_approval_rejects_invalid_edited_command_without_truncating_or_falling_back() {
    let tmp = tempfile::tempdir().unwrap();
    let gate = ApprovalGate::new_for_test(
        Duration::from_secs(5),
        Duration::from_secs(600),
        Duration::from_secs(600),
    );
    let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());
    let ws_id = st.active_workspace_id();

    let b64_hidden_cf = encode_utf16le_b64("echo ok\u{200B}");
    let invalid_edits = [
        "echo \u{202E}rm -rf /".to_string(),
        "echo ok\u{2028}".to_string(),
        "\u{2028}".to_string(),
        "\t".to_string(),
        "echo a\nb".to_string(),
        "echo \u{0085}".to_string(),
        "a".repeat(4_097),
        format!("powershell -enc {b64_hidden_cf}"),
    ];

    for (idx, bad_edit) in invalid_edits.iter().enumerate() {
        let req_id = format!("req-invalid-edit-{idx}");
        let fp = ApprovalFingerprint {
            workspace_id: ws_id.clone(),
            tool_name: "run_command".into(),
            canonical_args_hash: format!("hash-{idx}"),
        };

        let gate_wait = gate.clone();
        let fp_wait = fp.clone();
        let req_id_wait = req_id.clone();
        let ws_wait = ws_id.clone();
        let waiter = tokio::spawn(async move {
            gate_wait
                .request(
                    ApprovalRequest {
                        id: req_id_wait,
                        workspace_id: ws_wait,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        title: "执行命令".into(),
                        detail: "echo safe".into(),
                        allow_session_grant: true,
                        editable_command: Some("echo safe".into()),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("echo safe".into()),
                            ..Default::default()
                        },
                        fingerprint: Some(fp_wait),
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 1);

        // 即使同时传入 full_auto / trust_workspace，也必须立即拒批且不得回退执行原命令
        let res = resolve_approval_core(
            &st,
            &req_id,
            true,
            true,
            Some(bad_edit.clone()),
            Some(true),
            Some("echo safe".into()),
            Some("full_auto".into()),
        );
        assert!(res.is_err(), "非法编辑命令必须返回拒绝错误: {bad_edit:?}");
        assert_eq!(gate.pending_count(), 0);
        assert!(!gate.is_workspace_full_auto(&ws_id));
        assert!(!gate.is_workspace_trusted(&ws_id));
        assert!(gate.list_allowed_command_prefixes(&ws_id).is_empty());

        let decision = waiter.await.unwrap();
        assert_eq!(
            decision,
            ApprovalDecision::Denied,
            "等待方必须收到 Denied，绝不可回退放行原命令: {bad_edit:?}"
        );
    }

    // ApprovalGate::request 本身也拦截非法 tool_name / path / editable_command
    let denied_tool = gate
        .request(
            ApprovalRequest {
                id: "bad-tool".into(),
                workspace_id: ws_id.clone(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                fingerprint: Some(ApprovalFingerprint {
                    workspace_id: ws_id.clone(),
                    tool_name: "bad\u{202E}tool".into(),
                    canonical_args_hash: "h".into(),
                }),
                ..Default::default()
            },
            &|_| panic!("非法工具名不应触发审批弹窗"),
        )
        .await;
    assert_eq!(denied_tool, ApprovalDecision::Denied);

    let denied_cmd = gate
        .request(
            ApprovalRequest {
                id: "bad-cmd".into(),
                workspace_id: ws_id,
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                editable_command: Some("echo \u{200B}hi".into()),
                ..Default::default()
            },
            &|_| panic!("非法命令不应触发审批弹窗"),
        )
        .await;
    assert_eq!(denied_cmd, ApprovalDecision::Denied);
}

#[tokio::test]
async fn ordinary_file_content_preserves_chinese_tabs_and_crlf_byte_for_byte() {
    let ws = tempfile::tempdir().unwrap();
    let svc = LingoMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_| true);

    // 1. 新建文件包含中文 + 制表符 \t + CRLF \r\n，且长度超过 4096 B，必须逐字节往返一致
    let mut big_body = String::from("fn 示例函数() {\r\n\tlet 问候 = \"你好，智枢\";\r\n");
    for i in 0..200 {
        big_body.push_str(&format!("\tprintln!(\"第 {i} 行\\t制表\");\r\n"));
    }
    big_body.push_str("}\r\n");
    assert!(big_body.len() > MAX_COMMAND_UTF8_BYTES);

    svc.call_write_file_for_test("demo.rs", &big_body, None)
        .await
        .expect("普通代码正文应合法保留中文、\\t 与 \\r\\n");

    let disk_bytes = std::fs::read(ws.path().join("demo.rs")).unwrap();
    assert_eq!(disk_bytes, big_body.as_bytes());

    let read_back = svc.call_read_file_for_test("demo.rs", None).await.unwrap();
    assert_eq!(read_back.line_ending, "Crlf");

    // 2. edit_file 在中文 + \t + \r\n 正文下同样保持 CRLF 与制表符逐字节一致
    svc.edit_file_for_test(
        "demo.rs",
        "\tlet 问候 = \"你好，智枢\";",
        "\tlet 问候 = \"欢迎使用智枢 v2.2.0\";\r\n\tlet 状态 = true;",
    )
    .await
    .expect("普通中文与制表符编辑应成功");

    let edited_bytes = std::fs::read(ws.path().join("demo.rs")).unwrap();
    let expected = big_body.replace(
        "\tlet 问候 = \"你好，智枢\";",
        "\tlet 问候 = \"欢迎使用智枢 v2.2.0\";\r\n\tlet 状态 = true;",
    );
    assert_eq!(edited_bytes, expected.as_bytes());

    // 3. 预览提示扫描豁免普通 \t / \r / \n，但仍检出 Cf/Zl/Zp/其余 Cc
    assert_eq!(find_forbidden_unicode_in_preview(&expected), None);
    assert!(find_forbidden_unicode("a\tb\r\nc").is_some());
    assert!(find_forbidden_unicode_in_preview("a\u{202E}b").is_some());
    assert!(find_forbidden_unicode_in_preview("a\u{200B}b").is_some());
    assert!(find_forbidden_unicode_in_preview("a\u{2028}b").is_some());
    assert!(find_forbidden_unicode_in_preview("a\x07b").is_some());
}

#[tokio::test]
async fn parked_request_with_invalid_edited_command_issues_no_pass_and_rejects_cleanly() {
    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(600),
        Duration::from_secs(60),
    );
    let fp = ApprovalFingerprint {
        workspace_id: "ws-park".into(),
        tool_name: "run_command".into(),
        canonical_args_hash: "park-hash".into(),
    };
    let dec = gate
        .request(
            ApprovalRequest {
                id: "parked-1".into(),
                workspace_id: "ws-park".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "执行命令".into(),
                detail: "echo safe".into(),
                editable_command: Some("echo safe".into()),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some("echo safe".into()),
                    ..Default::default()
                },
                fingerprint: Some(fp.clone()),
                ..Default::default()
            },
            &|_| {},
        )
        .await;
    assert_eq!(dec, ApprovalDecision::ParkedRetry);
    assert_eq!(gate.pending_count(), 1);

    let err = gate
        .resolve_with_prefix_checked(
            "parked-1",
            true,
            true,
            true,
            Some("echo safe".into()),
            Some("echo safe\u{202E}".into()),
        )
        .unwrap_err();
    assert!(err.to_string().contains("U+202E"));
    assert_eq!(gate.pending_count(), 0);

    // 同一指纹重试绝不可凭 one_time_pass 自动放行
    let gate_retry = gate.clone();
    let retry_dec = gate
        .request(
            ApprovalRequest {
                id: "parked-retry".into(),
                workspace_id: "ws-park".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "执行命令".into(),
                detail: "echo safe".into(),
                editable_command: Some("echo safe".into()),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some("echo safe".into()),
                    ..Default::default()
                },
                fingerprint: Some(fp),
                ..Default::default()
            },
            &move |r| {
                assert!(gate_retry.resolve(&r.id, false, false));
            },
        )
        .await;
    assert_eq!(retry_dec, ApprovalDecision::Denied);
}
