#[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
use tauri::AppHandle;

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
macro_rules! xor_anchor {
    ($s:literal) => {{
        const RAW: &[u8] = $s.as_bytes();
        const LEN: usize = RAW.len();
        const fn encode() -> [u8; LEN] {
            let mut buf = [0u8; LEN];
            let mut i = 0;
            while i < LEN {
                buf[i] = RAW[i] ^ (0x5Du8.wrapping_add((i as u8).wrapping_mul(13)));
                i += 1;
            }
            buf
        }
        const ENCODED: [u8; LEN] = encode();
        ENCODED
    }};
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
fn unmask_anchor(sealed: &[u8]) -> Vec<u8> {
    sealed
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ (0x5Du8.wrapping_add((i as u8).wrapping_mul(13))))
        .collect()
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
#[derive(Debug, serde::Deserialize)]
struct ChannelManifest {
    channel: String,
    #[serde(default)]
    version: String,
}

#[cfg(test)]
pub(crate) fn expected_build_channel() -> &'static str {
    if crate::ext::IS_PERSONAL_CHANNEL {
        "private"
    } else {
        "public"
    }
}

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
pub(crate) fn verify_channel_manifest_bytes(
    raw: &[u8],
    is_private_ext: bool,
) -> Result<(), String> {
    let expected = if is_private_ext { "private" } else { "public" };
    let manifest: ChannelManifest = serde_json::from_slice(raw)
        .map_err(|e| format!("内置渠道清单 channel.json 解析失败：{}", e))?;
    let actual = manifest.channel.trim();
    if actual != expected {
        return Err(format!(
            "构建渠道不匹配：当前二进制为 {} 渠道，但内嵌前端资源为 {} 渠道（version={}），已拒绝启动以防串味",
            expected,
            if actual.is_empty() { "<empty>" } else { actual },
            manifest.version
        ));
    }
    Ok(())
}

#[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
pub(crate) fn verify_embedded_bundle_integrity(app: &AppHandle) -> Result<(), String> {
    let resolver = app.asset_resolver();
    let checks: &[(&str, Vec<u8>)] = &[
        ("index.html", unmask_anchor(&xor_anchor!("智枢"))),
        (
            "index.html",
            unmask_anchor(&xor_anchor!("智枢免费开源 · 禁商用倒卖")),
        ),
        ("dashboard.html", unmask_anchor(&xor_anchor!("智枢 · 使用仪表板"))),
        ("ball.html", unmask_anchor(&xor_anchor!("智枢 · 悬浮球"))),
        ("a/s-core.js", unmask_anchor(&xor_anchor!("智枢完整性校验失败"))),
    ];
    for (asset_path, needle) in checks {
        let Some(asset) = resolver.get((*asset_path).to_string()) else {
            return Err(format!("缺失核心内置界面资源：{}", asset_path));
        };
        if !contains_subslice(asset.bytes(), needle) {
            return Err(format!("内置界面资源签名异常：{}", asset_path));
        }
    }
    let Some(channel_asset) = resolver.get("channel.json".to_string()) else {
        return Err("缺失核心内置渠道清单：channel.json".to_string());
    };
    verify_channel_manifest_bytes(channel_asset.bytes(), crate::ext::IS_PERSONAL_CHANNEL)?;
    Ok(())
}

#[cfg(test)]
mod bundle_integrity_tests {
    use super::*;
    use crate::approval_flow::*;
    use crate::commands::hub::*;
    use crate::commands::validate_external_http_url;
    use crate::config::*;
    use crate::dto::McpClientConnectedEvent;
    use crate::events::*;
    use crate::monitor::{MonitorEngine, MonitorSnapshot};
    use crate::security::approval::*;
    use crate::security::cmd_guard::RiskLevel;
    use crate::state::*;
    use crate::workspace::switch_workspace;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn xor_anchor_roundtrip_and_subslice_verification() {
        let sealed = xor_anchor!("智枢");
        assert_ne!(sealed.as_slice(), "智枢".as_bytes());
        let plain = unmask_anchor(&sealed);
        assert_eq!(plain.as_slice(), "智枢".as_bytes());
        let doc = "<title>智枢</title><span>智枢 · Axon</span>".as_bytes();
        assert!(contains_subslice(doc, &plain));
        assert!(!contains_subslice("<span>假冒产品</span>".as_bytes(), &plain));

        let notice_sealed = xor_anchor!("智枢免费开源 · 禁商用倒卖");
        assert_ne!(notice_sealed.as_slice(), "智枢免费开源 · 禁商用倒卖".as_bytes());
        let notice_plain = unmask_anchor(&notice_sealed);
        assert_eq!(notice_plain.as_slice(), "智枢免费开源 · 禁商用倒卖".as_bytes());
        let ok_html = "<div class=\"free-notice\"><span>智枢免费开源 · 禁商用倒卖（付费购得请退款）</span></div>".as_bytes();
        let tampered_html = "<div class=\"free-notice\"><span>某某旗舰付费版</span></div>".as_bytes();
        assert!(contains_subslice(ok_html, &notice_plain));
        assert!(!contains_subslice(tampered_html, &notice_plain));
    }

    #[test]
    fn remote_config_force_block_blocks_cloud_connection_but_allows_monitor() {
        let tmp = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(tmp.path());
        assert!(st.ensure_cloud_connection_allowed().is_ok());

        st.remote_config
            .set_payload_for_test(crate::remote_config::RemoteConfigPayload {
                schema_version: 1,
                published_at: "2026-12-06T10:00:00Z".to_string(),
                latest_version: "9.9.9".to_string(),
                min_version: "9.0.0".to_string(),
                release_notes: "强制升级测试".to_string(),
                downloads: Default::default(),
                tools: Default::default(),
                signature: String::new(),
            });

        let err = st
            .ensure_cloud_connection_allowed()
            .expect_err("force_blocked must reject cloud connection");
        let msg = err.to_string();
        assert!(msg.contains("已暂停开启新的云电脑连接"));
        assert!(msg.contains("9.0.0"));

        // Local monitor snapshot and token stats remain completely unblocked
        let mon_snap = st.monitor.get_snapshot();
        assert_eq!(mon_snap.currency, CurrencyCode::CNY);
        let tok_snap = st.token_stats.snapshot();
        assert_eq!(tok_snap.today.call_count, 0);
    }

    #[test]
    fn hub_service_action_gate_allows_unexpose_and_blocks_cloud_start_when_force_blocked() {
        let tmp = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(tmp.path());
        st.remote_config
            .set_payload_for_test(crate::remote_config::RemoteConfigPayload {
                schema_version: 1,
                published_at: "2026-12-06T10:00:00Z".to_string(),
                latest_version: "9.9.9".to_string(),
                min_version: "9.0.0".to_string(),
                release_notes: "强制升级测试".to_string(),
                downloads: Default::default(),
                tools: Default::default(),
                signature: String::new(),
            });

        assert!(check_hub_service_action_gate(&st, "builtin_mcp", "unexpose").is_ok());
        assert!(check_hub_service_action_gate(&st, "local_tool", "start_local").is_ok());
        assert!(check_hub_service_action_gate(&st, "local_tool", "expose_serve").is_ok());

        for blocked_action in [
            "start_cloudflare",
            "start_local",
            "expose_serve",
            "expose_funnel",
        ] {
            let err = check_hub_service_action_gate(&st, "builtin_mcp", blocked_action)
                .expect_err("blocked action should fail under force_blocked");
            assert!(
                err.to_string().contains("已暂停开启新的云电脑连接"),
                "unexpected error for {}: {}",
                blocked_action,
                err
            );
        }
    }

    #[test]
    fn validate_external_http_url_rejects_userinfo_controls_and_non_http() {
        assert_eq!(
            validate_external_http_url("https://github.com/example/releases").unwrap(),
            "https://github.com/example/releases"
        );
        assert_eq!(
            validate_external_http_url("  http://127.0.0.1:8080/dl  ").unwrap(),
            "http://127.0.0.1:8080/dl"
        );

        for bad in [
            "",
            "   ",
            "https://user:pass@evil.com",
            "https://user@evil.com",
            "http://user:pass@evil.com/path",
            "https://:pass@evil.com",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "https://example.com/a\nb",
            "https://example.com/a b",
            "http://",
            "https://:8080/path",
        ] {
            assert!(
                validate_external_http_url(bad).is_err(),
                "expected url to be rejected: {:?}",
                bad
            );
        }
    }

    #[test]
    fn init_for_app_persists_legacy_background_migration_immediately() {
        use base64::Engine;
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(tmp.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
        paths.ensure_dirs().unwrap();

        let valid_webp = b"RIFF\x12\x00\x00\x00WEBPVP8 \x00\x00\x00\x00";
        let valid_url = format!(
            "data:image/webp;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(valid_webp)
        );
        let legacy_cfg_json = serde_json::json!({
            "active_workspace": ws,
            "appearance": {
                "theme_preset": "obsidian-prism",
                "background_image": valid_url
            }
        });
        std::fs::write(&paths.config_file, legacy_cfg_json.to_string()).unwrap();

        let st = AppRuntimeState::init_for_app(paths.clone()).unwrap();
        assert!(paths.background_image_file().is_file());
        assert!(st.snapshot().config.appearance.background_image_rev.is_some());

        let disk_raw = std::fs::read_to_string(&paths.config_file).unwrap();
        assert!(!disk_raw.contains("\"background_image\""));
        assert!(!disk_raw.contains("data:image/webp;base64,"));
        assert!(disk_raw.contains("background_image_rev"));
    }

    #[tokio::test]
    async fn first_connected_announced_persists_per_workspace_and_401_never_triggers() {
        let tmp = tempfile::tempdir().unwrap();
        let ws1 = tmp.path().join("ws_alpha");
        let ws2 = tmp.path().join("ws_beta");
        std::fs::create_dir_all(&ws1).unwrap();
        std::fs::create_dir_all(&ws2).unwrap();
        std::fs::write(ws1.join("hello.txt"), "hi").unwrap();
        std::fs::write(ws2.join("world.txt"), "yo").unwrap();
        std::fs::write(tmp.path().join("portable.flag"), b"").unwrap();

        let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
        paths.ensure_dirs().unwrap();
        let mut init_cfg = AppConfig::default();
        init_cfg.active_workspace = Some(std::fs::canonicalize(&ws1).unwrap());
        init_cfg.save(&paths.config_file).unwrap();

        let st = Arc::new(AppRuntimeState::init_for_app(paths.clone()).unwrap());
        let st_cb = Arc::clone(&st);
        let events = Arc::new(Mutex::new(Vec::<McpClientConnectedEvent>::new()));
        let ev_cb = Arc::clone(&events);
        st.mcp_service
            .set_mcp_connected_sink(Arc::new(move |ws_id, folder_name, tool_name| {
                let ev = st_cb.record_legal_mcp_connection(ws_id, folder_name, tool_name);
                ev_cb.lock().unwrap().push(ev);
            }));

        let handle = crate::mcp::server::start_mcp_http_server(
            0,
            Arc::clone(&st.mcp_service),
            Arc::clone(&st.auth),
            1,
        )
        .await
        .unwrap();
        let base = format!("http://{}", handle.bound_addr);
        let client = reqwest::Client::new();

        // 1. 401 unauthorized request must NEVER trigger first_connected_announced
        let bad_resp = client
            .post(format!("{}/mcp", base))
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "workspace_info", "arguments": {} }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), 401);
        assert!(events.lock().unwrap().is_empty());
        assert!(!st.snapshot().cloud_connected);

        // 2. initialize / tools/list also must NOT trigger connected tool event
        let valid_ep = format!("{}/mcp/{}", base, st.mcp_token());
        let init_resp = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 2, "method": "initialize",
                "params": {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status(), 200);
        assert!(events.lock().unwrap().is_empty());

        // 3. First legal tool call on ws1 -> first_time = true, persisted to config.json
        let call1 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "read_file", "arguments": { "path": "hello.txt" } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call1.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 1);
            assert!(evs[0].first_time);
            assert_eq!(evs[0].workspace_name, "ws_alpha");
        }
        assert!(st.snapshot().cloud_connected);
        assert_eq!(st.snapshot().last_cloud_workspace_name.as_deref(), Some("ws_alpha"));

        // 4. Second legal tool call on ws1 -> first_time = false (no repeat bubble!)
        let call2 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "workspace_info", "arguments": {} }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call2.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 2);
            assert!(!evs[1].first_time);
        }

        // 5. Switch to ws2 -> cloud_connected resets, first call on ws2 -> first_time = true
        let sw = switch_workspace(&st, &ws2, true).await.unwrap();
        assert!(sw.switched);
        assert!(!st.snapshot().cloud_connected);

        let call3 = client
            .post(&valid_ep)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "read_file", "arguments": { "path": "world.txt" } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(call3.status(), 200);
        {
            let evs = events.lock().unwrap();
            assert_eq!(evs.len(), 3);
            assert!(evs[2].first_time);
            assert_eq!(evs[2].workspace_name, "ws_beta");
        }

        // Verify persisted across reload from disk
        let reloaded_cfg = AppConfig::load_or_default(&paths.config_file).unwrap();
        let ws1_id = compute_workspace_id(&std::fs::canonicalize(&ws1).unwrap());
        assert!(reloaded_cfg.policy_for_workspace(&ws1_id).first_connected_announced);

        handle.shutdown().await;
    }

    #[test]
    fn approval_payload_from_request_exposes_no_timeout_and_verified_facts() {
        let req = ApprovalRequest {
            id: "ap-1".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Delete,
            title: "删除文件".into(),
            detail: "a.txt".into(),
            diff_preview: None,
            allow_session_grant: true,
            editable_command: None,
            ai_reason: Some("清理临时文件".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "把文件移入系统回收站".into(),
                files_preview: vec!["a.txt".into()],
                total_files: 1,
                risk_level: RiskLevel::Yellow,
                risk_reason: "可在回收站找回".into(),
                raw_command: None,
                raw_diff: None,
            },
            fingerprint: None,
            allow_similar_prefix: None,
        };
        let payload = approval_payload_from_request(&req);
        assert_eq!(payload.timeout_secs, 0);
        assert_eq!(payload.ai_reason.as_deref(), Some("清理临时文件"));
        assert_eq!(payload.verified_facts.action_label, "把文件移入系统回收站");
        assert_eq!(payload.verified_facts.total_files, 1);
    }

    #[tokio::test]
    async fn approve_window_close_requested_preserves_one_time_pass_when_pending_queue_is_empty() {
        use crate::security::approval::{
            ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
        };
        use crate::security::cmd_guard::RiskLevel;

        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_millis(500),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());

        // Case 1: Single parked approval resolved as approved -> queue becomes empty -> CloseRequested must NOT clear pass
        let fp_a = ApprovalFingerprint {
            workspace_id: "ws-a".into(),
            tool_name: "run_command".into(),
            canonical_args_hash: "hash-a".into(),
        };
        let dec_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-a".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a, ApprovalDecision::ParkedRetry);
        assert!(st.approval_gate.resolve_with_options("parked-a", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 0);

        // Even if CloseRequested runs when pending_count == 0, one_time_passes must remain intact
        assert_eq!(handle_approve_window_close_requested(&st), 0);

        let retry_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-a".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| panic!("same-fingerprint retry after approval close must consume one_time_pass"),
            )
            .await;
        assert_eq!(retry_a, ApprovalDecision::ApprovedOnce);

        // Case 2: Queued multi-approval (parked A approved, then B approved -> queue empty -> CloseRequested preserves A's pass)
        let dec_a2 = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-a2".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a2, ApprovalDecision::ParkedRetry);

        let dec_b = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-b".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Delete,
                    title: "del".into(),
                    detail: "tmp.txt".into(),
                    fingerprint: Some(ApprovalFingerprint {
                        workspace_id: "ws-a".into(),
                        tool_name: "delete_path".into(),
                        canonical_args_hash: "hash-b".into(),
                    }),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_b, ApprovalDecision::ParkedRetry);
        assert_eq!(st.approval_gate.pending_count(), 2);

        assert!(st.approval_gate.resolve_with_options("parked-a2", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 1);
        assert!(st.approval_gate.resolve_with_options("parked-b", true, false, false, None));
        assert_eq!(st.approval_gate.pending_count(), 0);
        assert_eq!(handle_approve_window_close_requested(&st), 0);

        let retry_a2 = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-a2".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a),
                    ..Default::default()
                },
                &|_| panic!("queued pass A must survive closing after B is approved"),
            )
            .await;
        assert_eq!(retry_a2, ApprovalDecision::ApprovedOnce);
    }

    #[tokio::test]
    async fn approve_window_close_requested_denies_pending_and_clears_one_time_passes_when_pending_nonempty() {
        use crate::security::approval::{
            ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
        };
        use crate::security::cmd_guard::RiskLevel;
        use std::sync::atomic::{AtomicBool, Ordering};

        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_millis(500),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());

        // Issue an unconsumed one_time_pass for A
        let fp_a = ApprovalFingerprint {
            workspace_id: "ws-b".into(),
            tool_name: "run_command".into(),
            canonical_args_hash: "hash-a".into(),
        };
        let dec_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "parked-pass".into(),
                    workspace_id: "ws-b".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a, ApprovalDecision::ParkedRetry);
        assert!(st.approval_gate.resolve_with_options("parked-pass", true, false, false, None));

        // Enqueue an unresolved pending request B (waiting in live task)
        let gate_b = st.approval_gate.clone();
        let task_b = tokio::spawn(async move {
            gate_b
                .request(
                    ApprovalRequest {
                        id: "pending-b".into(),
                        workspace_id: "ws-b".into(),
                        kind: ApprovalKind::Delete,
                        title: "del".into(),
                        detail: "important.txt".into(),
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        // Wait briefly until pending-b enters pending queue
        for _ in 0..40 {
            if st.approval_gate.pending_count() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(st.approval_gate.pending_count(), 1);

        // User force-closes approve window while pending-b is still awaiting decision
        let denied = handle_approve_window_close_requested(&st);
        assert_eq!(denied, 1);
        assert_eq!(st.approval_gate.pending_count(), 0);
        assert_eq!(task_b.await.unwrap(), ApprovalDecision::Denied);

        // Existing one_time_pass for A MUST also be cleared -> retry prompts again instead of ApprovedOnce
        let prompted = AtomicBool::new(false);
        let retry_a = st
            .approval_gate
            .request(
                ApprovalRequest {
                    id: "retry-after-force-close".into(),
                    workspace_id: "ws-b".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    title: "cmd".into(),
                    detail: "echo a".into(),
                    fingerprint: Some(fp_a),
                    ..Default::default()
                },
                &|r| {
                    prompted.store(true, Ordering::SeqCst);
                    st.approval_gate.resolve_with_options(&r.id, false, false, false, None);
                },
            )
            .await;
        assert!(prompted.load(Ordering::SeqCst));
        assert_eq!(retry_a, ApprovalDecision::Denied);
    }

    #[test]
    fn ball_menu_url_validator_blocks_unsafe_schemes_credentials_and_controls() {
        assert!(validate_external_http_url("https://example.com/docs").is_ok());
        assert!(validate_external_http_url("http://127.0.0.1:8080/health").is_ok());
        assert!(validate_external_http_url("javascript:alert(1)").is_err());
        assert!(validate_external_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_external_http_url("https://user:pass@example.com").is_err());
        assert!(validate_external_http_url("https://example.com/a\nb").is_err());
        assert!(validate_external_http_url("http://").is_err());
        assert!(validate_external_http_url("").is_err());
    }

    #[test]
    fn monitor_snapshot_fingerprint_distinguishes_loading_availability_and_scan_state() {
        let base = MonitorSnapshot::empty(CurrencyCode::CNY);
        let fp_base = monitor_snapshot_fingerprint(&base);

        let mut loading_snap = base.clone();
        loading_snap.loading = true;
        assert_ne!(monitor_snapshot_fingerprint(&loading_snap), fp_base);

        let mut avail_snap = base.clone();
        avail_snap.tokscale_available = true;
        assert_ne!(monitor_snapshot_fingerprint(&avail_snap), fp_base);

        let mut scanned_snap = base.clone();
        scanned_snap.last_scan_ms = 1_796_597_000_000;
        assert_ne!(monitor_snapshot_fingerprint(&scanned_snap), fp_base);
    }

    #[tokio::test]
    async fn monitor_concurrent_refresh_and_update_limits_resolves_loading_to_false() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");
        let monitor = Arc::new(MonitorEngine::new(
            None,
            None,
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        ));
        let cfg = AppConfig::default();
        let lb_stats = crate::token_stats::TokenStatsEngine::new_in_memory().snapshot();

        let mon_r = Arc::clone(&monitor);
        let mon_l = Arc::clone(&monitor);
        let (snap_usage, snap_limits) = tokio::join!(
            mon_r.refresh_usage(false, &cfg, &lb_stats),
            async move {
                tokio::task::yield_now().await;
                mon_l.update_limits(crate::monitor::limits::default_unconfigured_limits())
            }
        );

        let latest = monitor.get_snapshot();
        assert!(!latest.loading, "latest snapshot must never remain stuck in loading=true");
        assert!(!snap_usage.loading);
        assert!(latest.last_scan_ms > 0);
        // Even if update_limits raced first and saw loading=true, fingerprint of latest != snap_limits
        if snap_limits.loading {
            assert_ne!(
                monitor_snapshot_fingerprint(&snap_limits),
                monitor_snapshot_fingerprint(&latest)
            );
        }
        let disk_raw = std::fs::read_to_string(&cache_path).unwrap();
        let disk_snap: MonitorSnapshot = serde_json::from_str(&disk_raw).unwrap();
        assert!(!disk_snap.loading);
        assert!(disk_snap.last_scan_ms > 0);
    }

    #[tokio::test]
    async fn hub_one_click_connect_local_http_missing_path_never_starts_lan_gate() {
        let closed_port = {
            let tmp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            tmp.local_addr().unwrap().port()
        };
        let prof = crate::config::HubServiceProfile {
            id: "test-need-path-app".to_string(),
            name: "测试缺路径应用".to_string(),
            kind: "local_http".to_string(),
            port: closed_port,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let lan_gate = crate::hub::LanGatekeeperManager::default();
        let res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            None,
            0,
            false,
            &lan_gate,
            |_p, _target, _expose, _pub| {
                panic!("tailscale connector must not run when local_http needs path")
            },
        )
        .await
        .unwrap();

        assert!(!res.ok);
        assert_eq!(res.step, "need_path");
        assert_eq!(
            res.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", closed_port).as_str())
        );
        assert!(
            lan_gate.list_gates().await.is_empty(),
            "need_path must not start or leave any lan_gate"
        );
        assert!(lan_gate.get_gate_port(&prof.id).await.is_none());
    }

    #[tokio::test]
    async fn hub_one_click_connect_local_http_listening_exposes_gate_port_and_cleans_up_on_fail() {
        let upstream = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = upstream.local_addr().unwrap().port();
        let prof = crate::config::HubServiceProfile {
            id: "test-ready-app".to_string(),
            name: "测试已启动应用".to_string(),
            kind: "local_http".to_string(),
            port: target_port,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let lan_gate = crate::hub::LanGatekeeperManager::default();

        // Case 1: Tailscale fails -> newly started lan_gate must be stopped cleanly
        let fail_res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            None,
            0,
            false,
            &lan_gate,
            move |p, t_port, e_port, _| {
                assert_eq!(t_port, target_port);
                assert_ne!(e_port, target_port);
                crate::hub::HubOneClickConnectResult {
                    ok: false,
                    step: "need_tailscale_login".to_string(),
                    message: format!("「{}」等待登录 Tailscale", p.name),
                    url: None,
                    local_url: Some(format!("http://127.0.0.1:{}", t_port)),
                    qr_svg: None,
                    is_public: false,
                }
            },
        )
        .await
        .unwrap();
        assert!(!fail_res.ok);
        assert_eq!(fail_res.step, "need_tailscale_login");
        assert!(
            lan_gate.get_gate_port(&prof.id).await.is_none(),
            "failed Tailscale exposure must clean up newly created lan_gate"
        );

        // Case 2: Tailscale succeeds -> exposes gate_port, appends ticket, keeps local_url on target_port
        let observed_expose_port = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let observed_clone = Arc::clone(&observed_expose_port);
        let ok_res = hub_one_click_connect_with_gate_and_connector(
            &prof,
            Some("246810"),
            0,
            false,
            &lan_gate,
            move |p, t_port, e_port, _| {
                assert_eq!(t_port, target_port);
                assert_ne!(e_port, target_port);
                observed_clone.store(e_port, Ordering::SeqCst);
                crate::hub::HubOneClickConnectResult {
                    ok: true,
                    step: "ready".to_string(),
                    message: format!("「{}」已就绪", p.name),
                    url: Some("https://demo.tail123.ts.net:8791".to_string()),
                    local_url: Some(format!("http://127.0.0.1:{}", t_port)),
                    qr_svg: None,
                    is_public: false,
                }
            },
        )
        .await
        .unwrap();
        let active_gate_port = lan_gate.get_gate_port(&prof.id).await.expect("active gate port");
        assert_eq!(observed_expose_port.load(Ordering::SeqCst), active_gate_port);
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let marker = called.clone();
        let failed = hub_one_click_connect_with_gate_and_connector(
            &prof, Some("different"), 0, false, &lan_gate, move |_, _, _, _| {
                marker.store(true, Ordering::SeqCst);
                unreachable!()
            },
        ).await;
        assert!(failed.is_err());
        assert!(!called.load(Ordering::SeqCst));
        assert_eq!(lan_gate.get_gate_port(&prof.id).await, Some(active_gate_port));
        assert!(ok_res.ok);
        assert_eq!(ok_res.step, "ready");
        assert_eq!(
            ok_res.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", target_port).as_str())
        );
        let exposed_url = ok_res.url.as_deref().unwrap_or("");
        assert!(
            exposed_url.starts_with("https://demo.tail123.ts.net:8791?ticket="),
            "expected ticket query on exposed url: {}",
            exposed_url
        );
        lan_gate.stop_all().await;
        drop(upstream);
    }

    #[test]
    fn approval_payload_ignores_editable_command_and_marks_phone_sensitive_red() {
        let spoofed = ApprovalRequest {
            id: "req-1".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "python evil.py".into(),
            editable_command: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("python evil.py".into()),
                ..Default::default()
            },
            allow_session_grant: true,
            ..Default::default()
        };
        let payload = approval_payload_from_request(&spoofed);
        assert_eq!(
            payload.allow_similar_prefix, None,
            "must NOT extract prefix from spoofed editable_command"
        );

        let empty_label_spoofed = ApprovalRequest {
            id: "req-1b".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "python evil.py".into(),
            editable_command: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts::default(),
            allow_session_grant: true,
            ..Default::default()
        };
        let payload_empty = approval_payload_from_request(&empty_label_spoofed);
        assert_eq!(
            payload_empty.allow_similar_prefix, None,
            "empty action_label fallback must NOT fall back to editable_command"
        );

        let legit_yellow = ApprovalRequest {
            id: "req-2".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "执行命令".into(),
            detail: "npm test".into(),
            editable_command: Some("python evil.py".into()),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("npm test --watch=false".into()),
                ..Default::default()
            },
            allow_session_grant: true,
            ..Default::default()
        };
        let payload_legit = approval_payload_from_request(&legit_yellow);
        assert_eq!(payload_legit.allow_similar_prefix.as_deref(), Some("npm test"));

        let red_cmd = ApprovalRequest {
            id: "req-3".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Red),
            title: "高危命令".into(),
            detail: "npm test".into(),
            verified_facts: VerifiedApprovalFacts {
                action_label: "在你的电脑上运行命令".into(),
                risk_level: RiskLevel::Red,
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(approval_payload_from_request(&red_cmd).allow_similar_prefix, None);

        let phone_sens = ApprovalRequest {
            id: "req-4".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::PhoneSensitive("open_app".into()),
            title: "手机敏感操作".into(),
            detail: "open_app".into(),
            verified_facts: VerifiedApprovalFacts {
                action_label: "控制手机".into(),
                risk_level: RiskLevel::Yellow,
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let phone_payload = approval_payload_from_request(&phone_sens);
        assert_eq!(phone_payload.risk_level, RiskLevel::Red);
        assert_eq!(phone_payload.allow_similar_prefix, None);
    }

    #[test]
    fn snapshot_reflects_cached_pinky_status() {
        let ws = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(ws.path());
        let cold = st.snapshot().pinky.unwrap();
        assert!(!cold.installed);
        assert!(!cold.running_http);
        assert_eq!(cold.exe_path, None);

        *st.last_pinky_status.write().unwrap() = Some(crate::hub::pinky::PinkyStatus {
            installed: true,
            exe_path: Some("C:\\bin\\pinky.exe".to_string()),
            running_http: true,
            http_port: 7465,
            has_token: false,
            bridge_enabled: false,
            remote_mcp_url: None,
        });
        let warm = st.snapshot().pinky.unwrap();
        assert!(warm.installed);
        assert!(warm.running_http);
        assert_eq!(warm.exe_path.as_deref(), Some("C:\\bin\\pinky.exe"));
    }

    #[test]
    fn workspace_full_auto_persists_and_rejects_readonly() {
        let ws = tempfile::tempdir().unwrap();
        let st = AppRuntimeState::new_for_test(ws.path());
        let ws_id = st.active_workspace_id();
        assert!(!st.snapshot().workspace_full_auto);

        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.snapshot().workspace_full_auto);
        assert!(st.snapshot().workspace_trusted);
        assert!(st.config.read().unwrap().policy_for_workspace(&ws_id).full_auto);

        // Disabling full_auto clears pol.full_auto and snapshot.workspace_full_auto
        let (_, disabled) = st.apply_workspace_full_auto(None, false).unwrap();
        assert!(!disabled);
        assert!(!st.snapshot().workspace_full_auto);
        assert!(!st.config.read().unwrap().policy_for_workspace(&ws_id).full_auto);

        // Read-only workspace rejects enabling full_auto
        st.set_active_workspace_readonly(true).unwrap();
        let err = st.apply_workspace_full_auto(None, true).unwrap_err();
        assert!(err.contains("只读"));
        assert!(!st.snapshot().workspace_full_auto);
    }

    #[test]
    fn channel_manifest_accepts_matching_private_and_public_pairs() {
        let priv_raw = br#"{"channel":"private","version":"2.3.0","gitSha":"abc1234"}"#;
        let pub_raw = br#"{"channel":"public","version":"2.3.0","gitSha":"abc1234"}"#;
        assert!(verify_channel_manifest_bytes(priv_raw, true).is_ok());
        assert!(verify_channel_manifest_bytes(pub_raw, false).is_ok());
        assert_eq!(
            expected_build_channel(),
            if crate::ext::IS_PERSONAL_CHANNEL { "private" } else { "public" }
        );
    }

    #[test]
    fn channel_manifest_rejects_mismatched_or_invalid_channel_pairs() {
        let priv_raw = br#"{"channel":"private","version":"2.3.0"}"#;
        let pub_raw = br#"{"channel":"public","version":"2.3.0"}"#;

        let err_priv_with_pub = verify_channel_manifest_bytes(pub_raw, true)
            .expect_err("private binary must reject public frontend");
        assert!(err_priv_with_pub.contains("渠道不匹配"));

        let err_pub_with_priv = verify_channel_manifest_bytes(priv_raw, false)
            .expect_err("public binary must reject private frontend");
        assert!(err_pub_with_priv.contains("渠道不匹配"));

        assert!(verify_channel_manifest_bytes(br#"{"channel":""}"#, true).is_err());
        assert!(verify_channel_manifest_bytes(br#"{"channel":"staging"}"#, false).is_err());
        assert!(verify_channel_manifest_bytes(b"not-json", true).is_err());
    }
}
