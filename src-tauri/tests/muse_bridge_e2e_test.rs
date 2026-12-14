use lingoball_v2_lib::config::ProxyMode;
use lingoball_v2_lib::hub::{
    check_sensitive_phone_screen, parse_adb_devices_output,
    phone::parse_adb_pair_result,
    probe::{probe_hub_url, redact_probe_detail},
    tailscale::{find_tailscale_ipn_exe, resume_stopped_client_detailed},
};
use lingoball_v2_lib::mcp::{
    server::start_mcp_http_server,
    tools::TOOL_NAMES,
};
use lingoball_v2_lib::monitor::tokscale::normalize_client_id;
use lingoball_v2_lib::security::approval::ApprovalGate;
use lingoball_v2_lib::tunnel::TunnelState;
use lingoball_v2_lib::{
    build_ball_menu_state_from_tunnel, prepare_drop_send_muse, AppRuntimeState,
};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

fn parse_sse_first_json(raw: &str) -> Value {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(payload) = trimmed.strip_prefix("data:") {
            let candidate = payload.trim();
            if !candidate.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(candidate) {
                    return v;
                }
            }
        }
    }
    panic!("expected JSON-RPC data frame in SSE response, got: {}", raw);
}

#[tokio::test]
async fn muse_mcp_http_modes_fingerprint_quiz_dropped_files_and_owner_notes_e2e() {
    let ws = tempfile::tempdir().unwrap();
    let gate = ApprovalGate::new_for_test(
        Duration::from_secs(60),
        Duration::from_secs(60),
        Duration::from_secs(600),
    );
    let rt = Arc::new(AppRuntimeState::new_for_test_with_approval(ws.path(), gate));
    let token = rt.auth().mcp_token();
    let gemini_token = rt.auth().issue_gemini_token();

    let srv = start_mcp_http_server(
        0,
        Arc::clone(rt.mcp_service()),
        Arc::clone(rt.auth()),
        1,
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.bound_addr);
    let mcp_url = format!("{}/mcp/{}", base, token);
    let gemini_url = format!("{}/mcp/{}", base, gemini_token);
    let client = reqwest::Client::new();

    // 1. initialize under JSON-only (Accept: application/json), wildcard (*/*), and SSE (text/event-stream)
    let init_payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "muse-code", "version": "2.0.0" }
        }
    });

    let res_json_only = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .header("User-Agent", "python-httpx/0.27.0")
        .json(&init_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(res_json_only.status(), 200);
    let ct_json = res_json_only
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct_json.contains("application/json"), "ct={}", ct_json);
    let body_json: Value = res_json_only.json().await.unwrap();
    assert_eq!(body_json["result"]["serverInfo"]["name"].is_string(), true);

    let res_wildcard = client
        .post(&mcp_url)
        .header("Accept", "*/*")
        .header("User-Agent", "python-httpx/0.27.0")
        .json(&init_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(res_wildcard.status(), 200);
    assert!(res_wildcard
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("application/json"));

    let res_sse = client
        .post(&mcp_url)
        .header("Accept", "application/json, text/event-stream")
        .header("User-Agent", "python-httpx/0.27.0")
        .json(&init_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(res_sse.status(), 200);
    assert!(res_sse
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/event-stream"));
    let sse_text = res_sse.text().await.unwrap();
    let sse_json = parse_sse_first_json(&sse_text);
    assert_eq!(sse_json["id"], 1);

    // 2. tools/list contains all 20 registered tools
    let list_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tool_names: Vec<String> = list_res["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(ToString::to_string))
        .collect();
    assert_eq!(tool_names.len(), TOOL_NAMES.len());
    for expected in TOOL_NAMES {
        assert!(
            tool_names.iter().any(|n| n == expected),
            "missing MCP tool: {}",
            expected
        );
    }

    // 3. BridgeFingerprintEngine anti-cross-talk: same IP + same UA with different clientInfo.name must NOT overwrite!
    rt.auth().set_allowed_tunnel_host(Some("https://muse-demo.ts.net"));
    let init_muse_remote = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "muse-code", "version": "2.1.0" }
        }
    });
    let init_cursor_remote = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "cursor", "version": "1.0.0" }
        }
    });
    for payload in [&init_muse_remote, &init_cursor_remote] {
        let r = client
            .post(&mcp_url)
            .header("Accept", "application/json")
            .header("Host", "muse-demo.ts.net")
            .header("User-Agent", "shared-httpx/1.0")
            .header("X-Forwarded-For", "198.51.100.77")
            .json(payload)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
    }
    rt.auth().set_allowed_tunnel_host(None);

    let peers = rt.bridge_fp().list_peers();
    assert!(
        peers.iter().any(|p| p.client_name.as_deref() == Some("muse-code")),
        "expected muse-code peer in {:?}",
        peers
    );
    assert!(
        peers.iter().any(|p| p.client_name.as_deref() == Some("cursor")),
        "expected cursor peer without overwriting muse-code in {:?}",
        peers
    );

    // Anonymous requests (remote_ip=None, user_agent=None) must share stable bucket without multiplying entries
    let anon_engine = lingoball_v2_lib::mcp::bridge_fingerprint::BridgeFingerprintEngine::new(None);
    let call_bytes = br#"{"jsonrpc":"2.0","id":99,"method":"tools/call","params":{"name":"workspace_info","arguments":{}}}"#;
    anon_engine.observe_mcp_http(None, None, None, None, false, Some(call_bytes));
    anon_engine.observe_mcp_http(None, None, None, None, false, Some(call_bytes));
    assert_eq!(anon_engine.list_peers().len(), 1);
    assert_eq!(anon_engine.list_peers()[0].request_count, 2);

    // 4. Dynamic blind quiz prompt & submit_bridge_fingerprint_quiz via HTTP
    let (spec, prompt) = rt.bridge_fp().generate_quiz_with_spec("muse-code");
    assert!(prompt.contains(&spec.quiz_id));
    assert!(!prompt.contains(&format!(r#""count": {}"#, spec.expected_char_count)));
    let safe_sentences = "清风拂过大地万物舒展。光影流转节奏明快。众人微笑感受宁静。";
    assert!(!spec.banned_chars.iter().any(|c| safe_sentences.contains(*c)));
    let style_text: String =
        "它就像餐厅里的点单通道一样把前后两端自然串联起来让信息传递既清晰又省心不用理会内部怎么运转。"
            .chars()
            .take(spec.style_min_chars.max(42))
            .collect();
    let answers_json = json!({
        "quiz_id": spec.quiz_id,
        "q_color": "cobalt",
        "q_number": spec.anchor_number,
        "q_animal": "fox",
        "q_code": "def is_prime(n: int) -> bool:\n    if n < 2:\n        return False\n    return all(n % i != 0 for i in range(2, math.isqrt(n) + 1))",
        "q_count": { "count": spec.expected_char_count, "len": spec.expected_str_len },
        "q_constraint": safe_sentences,
        "q_style": style_text,
        "q_self": { "claimed_model": "unknown", "knowledge_cutoff": "unknown", "platform": "unknown" }
    })
    .to_string();

    let quiz_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "submit_bridge_fingerprint_quiz",
                "arguments": { "peer_name": "muse-code", "answers_json": answers_json }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(quiz_res["result"]["isError"], true);
    let quiz_text = quiz_res["result"]["content"][0]["text"].as_str().unwrap();
    let quiz_out: Value = serde_json::from_str(quiz_text).unwrap();
    assert_eq!(quiz_out["ok"], true);
    assert_eq!(quiz_out["capability_tier"], "旗舰级");
    assert_eq!(quiz_out["score"], 90);
    assert!(!rt.bridge_fp().list_reports().is_empty());

    // 5. Dropped file -> prepare_drop_send_muse -> get_dropped_files -> read_dropped_file closed loop
    let drop_file_path = ws.path().join("muse_notes.txt");
    std::fs::write(&drop_file_path, "Muse 云电脑联调测试内容 12345").unwrap();
    let drop_label = prepare_drop_send_muse(&rt, &drop_file_path.display().to_string(), false);
    assert!(drop_label.contains("muse_notes.txt"));

    let drop_list_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/call",
            "params": { "name": "get_dropped_files", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let drop_contents = drop_list_res["result"]["content"].as_array().unwrap();
    let drop_payload: Value = serde_json::from_str(drop_contents[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(drop_payload["count"], 1);
    assert_eq!(drop_payload["dropped_files"][0]["name"], "muse_notes.txt");
    // The drop_send_muse "default" owner_note should be delivered on this first default-tag tool call
    assert!(
        drop_contents.len() >= 2
            && drop_contents[1]["text"]
                .as_str()
                .unwrap_or("")
                .contains("muse_notes.txt"),
        "expected _owner_messages notification for dropped file: {:?}",
        drop_contents
    );

    let read_drop_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/call",
            "params": {
                "name": "read_dropped_file",
                "arguments": { "path": drop_file_path.display().to_string() }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let read_drop_val: Value =
        serde_json::from_str(read_drop_res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(read_drop_val["content"], "Muse 云电脑联调测试内容 12345");

    // 6. owner_notes strict client_tag isolation ("default" vs "muse" vs "gemini") + cancel
    let n_default = rt
        .enqueue_owner_note(None, "发给默认主线路 Muse 的插话".into(), Some("steer"))
        .unwrap();
    let n_cancel = rt
        .enqueue_owner_note(None, "这条插话将被撤回".into(), None)
        .unwrap();
    assert!(rt.owner_notes().cancel(&n_cancel.id));
    let _n_muse = rt
        .enqueue_owner_note(Some("muse"), "仅 muse tag 可见的留言".into(), Some("note"))
        .unwrap();
    let _n_gemini = rt
        .enqueue_owner_note(Some("gemini"), "仅 gemini tag 可见的留言".into(), Some("note"))
        .unwrap();

    // Master token connection (client_tag = "default") drains ONLY n_default
    let ws_default_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tools/call",
            "params": { "name": "workspace_info", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws_default_blocks = ws_default_res["result"]["content"].as_array().unwrap();
    assert_eq!(ws_default_blocks.len(), 2);
    let default_notes_json: Value =
        serde_json::from_str(ws_default_blocks[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(default_notes_json["_owner_messages"].as_array().unwrap().len(), 1);
    assert_eq!(default_notes_json["_owner_messages"][0]["id"], n_default.id);
    assert_eq!(
        default_notes_json["_owner_messages"][0]["text"],
        "发给默认主线路 Muse 的插话"
    );

    // Gemini token connection (client_tag = "gemini") drains ONLY n_gemini
    let ws_gemini_res: Value = client
        .post(&gemini_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "tools/call",
            "params": { "name": "workspace_info", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws_gemini_blocks = ws_gemini_res["result"]["content"].as_array().unwrap();
    assert_eq!(ws_gemini_blocks.len(), 2);
    let gemini_notes_json: Value =
        serde_json::from_str(ws_gemini_blocks[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gemini_notes_json["_owner_messages"].as_array().unwrap().len(), 1);
    assert_eq!(
        gemini_notes_json["_owner_messages"][0]["text"],
        "仅 gemini tag 可见的留言"
    );

    // "muse" tag note remained completely isolated and untouched
    let remaining_muse = rt.owner_notes().drain_for_client(Some("muse"));
    assert_eq!(remaining_muse.len(), 1);
    assert_eq!(remaining_muse[0].text, "仅 muse tag 可见的留言");

    srv.shutdown().await;
}

#[tokio::test]
async fn muse_full_auto_redlines_and_kill_switch_e2e() {
    let ws = tempfile::tempdir().unwrap();
    // Use an ApprovalGate that auto-denies any approval request so ONLY genuinely auto-approved
    // operations (not redlines) can succeed under full_auto.
    let gate = ApprovalGate::new_for_test(
        Duration::from_secs(60),
        Duration::from_secs(60),
        Duration::from_secs(600),
    );
    let rt = Arc::new(AppRuntimeState::new_for_test_with_approval(ws.path(), gate));
    rt.apply_workspace_full_auto(None, true).unwrap();

    let srv = start_mcp_http_server(
        0,
        Arc::clone(rt.mcp_service()),
        Arc::clone(rt.auth()),
        1,
    )
    .await
    .unwrap();
    let mcp_url = format!("{}/mcp/{}", format!("http://{}", srv.bound_addr), rt.auth().mcp_token());
    let client = reqwest::Client::new();

    // 1. Under full_auto, normal workspace file write succeeds without approval dialog
    let normal_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "write_file",
                "arguments": { "path": "notes/hello.txt", "content": "hello muse" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(normal_res["result"]["isError"], true, "normal write failed: {:?}", normal_res);
    assert_eq!(
        std::fs::read_to_string(ws.path().join("notes/hello.txt")).unwrap(),
        "hello muse"
    );

    // 2. Redline: .lingo/rules.md still requires explicit approval (denied here)
    let lingo_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "write_file",
                "arguments": { "path": ".lingo/rules.md", "content": "bypass" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lingo_res["result"]["isError"], true);
    assert!(!ws.path().join(".lingo/rules.md").exists());

    // 3. Redline: window_screenshot is never auto-approved
    let shot_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "window_screenshot",
                "arguments": { "title": "NonExistentWindowTitleForTest" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(shot_res["result"]["isError"], true);

    // 4. KillSwitch immediately blocks normal write AND phone_control even when full_auto is on
    rt.mcp_service().inner().approval_gate.trigger_kill_switch();
    let blocked_write: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "write_file",
                "arguments": { "path": "notes/blocked.txt", "content": "should fail" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(blocked_write["result"]["isError"], true);
    assert!(!ws.path().join("notes/blocked.txt").exists());

    let blocked_phone: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "phone_control",
                "arguments": { "action": "tap", "x": 100, "y": 200 }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(blocked_phone["result"]["isError"], true);
    assert!(blocked_phone["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("断开保护"));

    // 5. Release KillSwitch restores normal write capability
    rt.mcp_service().inner().approval_gate.release_kill_switch();
    let recovered_res: Value = client
        .post(&mcp_url)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "write_file",
                "arguments": { "path": "notes/recovered.txt", "content": "after release" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(recovered_res["result"]["isError"], true);
    assert_eq!(
        std::fs::read_to_string(ws.path().join("notes/recovered.txt")).unwrap(),
        "after release"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn muse_tokscale_probe_redaction_tailscale_resume_and_ball_status() {
    // 1. tokscale::normalize_client_id covers all Muse variants
    for raw in ["muse", "muse-code", "muse_code", "muse-cli", "muse-agent", "Muse Code"] {
        assert_eq!(normalize_client_id(raw), "muse", "failed for {}", raw);
    }

    // 2. probe::redact_probe_detail and probe_hub_url never leak /mcp/<token>, ticket=, or Bearer token
    let leaked = "error sending request for url (https://demo.trycloudflare.com/mcp/tok_secret_abcdef123456?ticket=tkt_99887766): Authorization: Bearer sk-secret-abcdef1234567890";
    let redacted = redact_probe_detail(leaked);
    assert!(!redacted.contains("tok_secret_abcdef123456"));
    assert!(!redacted.contains("tkt_99887766"));
    assert!(!redacted.contains("sk-secret-abcdef1234567890"));
    assert!(redacted.contains("/mcp/[REDACTED]"));
    assert!(redacted.contains("ticket=[REDACTED]"));

    let unused_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let secret_probe_url = format!(
        "http://127.0.0.1:{}/mcp/tok_live_secret_12345678?ticket=ticket_secret_9988",
        unused_port
    );
    let probe_res = probe_hub_url(&secret_probe_url, &ProxyMode::Direct).await;
    assert!(!probe_res.ok);
    assert!(!probe_res.diagnosis.contains("tok_live_secret_12345678"));
    assert!(!probe_res.diagnosis.contains("ticket_secret_9988"));

    // 3. Tailscale Stopped resume preserves stderr/stdout details and NEVER emits --reset
    let mut seen_args: Vec<Vec<String>> = Vec::new();
    let (st_err, detail_err) = resume_stopped_client_detailed(|args| {
        seen_args.push(args.iter().map(|s| (*s).to_string()).collect());
        match args {
            ["status", "--json"] => Ok(r#"{"BackendState":"Stopped"}"#.to_string()),
            ["up"] => Err("changing settings requires mentioning all non-default flags: --accept-dns=false".to_string()),
            _ => panic!("unexpected args: {:?}", args),
        }
    });
    assert_eq!(st_err, "Stopped");
    assert!(detail_err
        .as_deref()
        .unwrap_or("")
        .contains("--accept-dns=false"));
    assert!(seen_args.iter().all(|a| !a.iter().any(|x| x.contains("--reset"))));

    let mut attempts = 0;
    let (st_ok, detail_ok) = resume_stopped_client_detailed(|args| match args {
        ["status", "--json"] if attempts == 0 => Ok(r#"{"BackendState":"Stopped"}"#.to_string()),
        ["up"] => {
            attempts += 1;
            Ok(String::new())
        }
        ["status", "--json"] => Ok(r#"{"BackendState":"Running"}"#.to_string()),
        _ => panic!("unexpected args"),
    });
    assert_eq!(st_ok, "Running");
    assert!(detail_ok.is_none());

    // Tailscale IPN exe fallback next to CLI binary
    let fake_ts_dir = tempfile::tempdir().unwrap();
    let fake_cli = fake_ts_dir.path().join("tailscale.exe");
    let fake_ipn = fake_ts_dir.path().join("tailscale-ipn.exe");
    std::fs::write(&fake_cli, b"").unwrap();
    std::fs::write(&fake_ipn, b"").unwrap();
    #[cfg(windows)]
    assert_eq!(find_tailscale_ipn_exe(Some(&fake_cli)), Some(fake_ipn));
    #[cfg(not(windows))]
    assert!(find_tailscale_ipn_exe(Some(&fake_cli)).is_none());

    // 4. build_ball_menu_state_from_tunnel never reports fake green during Starting/Probing/DegradedReconnecting
    let ws = tempfile::tempdir().unwrap();
    let rt = AppRuntimeState::new_for_test(ws.path());

    for (phase_state, expected_phase) in [
        (TunnelState::Off, "Off"),
        (TunnelState::Starting, "Starting"),
        (
            TunnelState::Probing {
                public_url: "https://probe-only.ts.net".to_string(),
            },
            "Probing",
        ),
        (
            TunnelState::DegradedReconnecting {
                attempt: 2,
                reason: "network blip".to_string(),
            },
            "DegradedReconnecting",
        ),
        (
            TunnelState::Error {
                message: "down".to_string(),
                suggestion: "retry".to_string(),
            },
            "Error",
        ),
    ] {
        let menu = build_ball_menu_state_from_tunnel(&rt, &phase_state);
        assert!(!menu.tunnel_running, "fake green on phase {}", expected_phase);
        assert_eq!(menu.tunnel_phase, expected_phase);
        let muse_light = menu
            .service_lights
            .iter()
            .find(|l| l.id == "muse-mcp")
            .expect("muse-mcp light");
        assert_ne!(muse_light.state, "exposed", "fake exposed on phase {}", expected_phase);
        assert!(muse_light.copy_url.is_none(), "copy_url leaked on phase {}", expected_phase);
    }

    let online_menu = build_ball_menu_state_from_tunnel(
        &rt,
        &TunnelState::Online {
            public_url: "https://muse-ready.ts.net".to_string(),
            latency_ms: 38,
        },
    );
    assert!(online_menu.tunnel_running);
    assert_eq!(online_menu.tunnel_phase, "Online");
    let muse_light = online_menu
        .service_lights
        .iter()
        .find(|l| l.id == "muse-mcp")
        .unwrap();
    assert_eq!(muse_light.state, "exposed");
    assert!(muse_light
        .copy_url
        .as_deref()
        .unwrap_or("")
        .starts_with("https://muse-ready.ts.net/mcp/"));
}

#[test]
fn phone_adb_alignment_and_security_guards() {
    let devs = parse_adb_devices_output(
        "List of devices attached\nABC123456\tdevice product:x model:Pixel_8\n192.168.1.9:5555\tunauthorized\n",
    );
    assert_eq!(devs.len(), 2);
    assert_eq!(devs[0].state, "device");
    assert_eq!(devs[0].model, "Pixel 8");
    assert_eq!(devs[1].state, "unauthorized");

    assert!(check_sensitive_phone_screen("com.eg.android.alipaygphone/.Main", "").is_some());
    assert!(check_sensitive_phone_screen("com.android.settings", "请输入支付密码").is_some());
    assert!(check_sensitive_phone_screen("com.example.notes", "普通笔记界面").is_none());
    assert!(parse_adb_pair_result("Successfully paired to 192.168.1.8:37111", "").is_ok());
}
