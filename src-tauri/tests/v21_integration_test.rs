use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    response::IntoResponse,
    routing::any,
    Router,
};
use base64::Engine as _;
use bytes::Bytes;
use futures_util::stream;
use lingoball_v2_lib::config::{
    AppConfig, AppearancePatch, WorkspaceSafetyPolicy,
};
use lingoball_v2_lib::fingerprint::should_inject_saved_relay_key;
use lingoball_v2_lib::hub::validate_pinky_one_time_token;
use lingoball_v2_lib::mcp::auth::AuthContext;
use lingoball_v2_lib::mcp::owner_notes::OwnerNotesQueue;
use lingoball_v2_lib::mcp::server::{
    start_mcp_http_server_with_pinky, PinkyProxyRuntime,
};
use lingoball_v2_lib::mcp::tools::LingoMcpService;
use lingoball_v2_lib::native_host::{
    owner_note_item_to_json, start_native_control_plane_at, NativeControlBackend,
};
use lingoball_v2_lib::platform::ui_zoom_factor;
use lingoball_v2_lib::security::approval::{
    ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, ApprovalRequest,
    VerifiedApprovalFacts,
};
use lingoball_v2_lib::security::cmd_guard::RiskLevel;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

fn pkce_pair(verifier: &str) -> String {
    let digest = lingoball_v2_lib::crypto_util::sha256_bytes(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

async fn issue_oauth_token_with_read_only(
    auth: &AuthContext,
    resource: Option<&str>,
    name: &str,
    read_only: bool,
) -> String {
    let pin = auth.oauth().start_pairing_window(120);
    let reg = auth
        .oauth()
        .register_client(
            Some(name),
            vec!["http://127.0.0.1:19876/cb".to_string()],
            None,
            None,
            None,
        )
        .expect("register_client");
    let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.-~";
    let challenge = pkce_pair(verifier);
    let (code, _, _) = auth
        .oauth()
        .issue_auth_code_direct_with_resource(
            &reg.client_id,
            "http://127.0.0.1:19876/cb",
            &challenge,
            "S256",
            &pin,
            read_only,
            None,
            resource,
            |_, _| async { true },
        )
        .await
        .expect("issue_auth_code_direct_with_resource");
    let issued = auth
        .oauth()
        .exchange_auth_code_with_resource(
            &code,
            &reg.client_id,
            "http://127.0.0.1:19876/cb",
            verifier,
            resource,
        )
        .expect("exchange_auth_code_with_resource");
    issued.access_token
}

async fn issue_oauth_token(
    auth: &AuthContext,
    resource: Option<&str>,
    name: &str,
) -> String {
    issue_oauth_token_with_read_only(auth, resource, name, false).await
}

#[tokio::test]
async fn pinky_mcp_blocks_oauth_and_gemini_tokens_and_enforces_security_boundaries() {
    #[derive(Clone, Default)]
    struct Seen {
        last_uri: Arc<Mutex<String>>,
        last_auth: Arc<Mutex<Option<String>>>,
        last_cookie: Arc<Mutex<Option<String>>>,
        last_host: Arc<Mutex<Option<String>>>,
        last_xfh: Arc<Mutex<Option<String>>>,
    }
    let seen = Seen::default();
    let seen_srv = seen.clone();

    let upstream_app = Router::new().fallback(any(move |req: Request| {
        let s = seen_srv.clone();
        async move {
            let uri = req.uri().to_string();
            *s.last_uri.lock().unwrap() = uri.clone();
            *s.last_auth.lock().unwrap() = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            *s.last_cookie.lock().unwrap() = req
                .headers()
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            *s.last_host.lock().unwrap() = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            *s.last_xfh.lock().unwrap() = req
                .headers()
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            let accept_sse = req
                .headers()
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("text/event-stream"));
            if uri.contains("sse=1") || accept_sse {
                let sstream = stream::iter(vec![
                    Ok::<Bytes, std::io::Error>(Bytes::from("data: chunk1\n\n")),
                    Ok::<Bytes, std::io::Error>(Bytes::from("data: chunk2\n\n")),
                ]);
                return (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(sstream),
                )
                    .into_response();
            }
            (StatusCode::OK, format!("ok:{}", uri)).into_response()
        }
    }));

    let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_app).await;
    });

    let ws = tempfile::tempdir().unwrap();
    let svc = Arc::new(LingoMcpService::new_for_test(ws.path()));
    let master_token = "master_tok_0000000000000000000000";
    let auth = Arc::new(AuthContext::new(master_token.to_string(), vec![], None, None));
    let gemini_token = auth.issue_gemini_token();
    let oauth_bound_token = issue_oauth_token(&auth, Some("/mcp"), "bound-client").await;
    let oauth_legacy_token = issue_oauth_token(&auth, None, "legacy-client").await;

    let pinky_proxy = Arc::new(PinkyProxyRuntime::new(
        true,
        Some("pinky_agent_secret_xyz".to_string()),
        up_port,
    ));
    let srv = start_mcp_http_server_with_pinky(
        0,
        Arc::clone(&svc),
        Arc::clone(&auth),
        5,
        Arc::clone(&pinky_proxy),
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.bound_addr);
    let client = reqwest::Client::new();

    // 1. Gemini token MUST be rejected with 403 on /pinky-mcp
    let gem_res = client
        .post(format!("{}/pinky-mcp/{}", base, gemini_token))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(gem_res.status(), StatusCode::FORBIDDEN);

    // 2. OAuth token bound to /mcp MUST be rejected with 403 on /pinky-mcp
    let oauth_bound_res = client
        .post(format!("{}/pinky-mcp", base))
        .bearer_auth(&oauth_bound_token)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(oauth_bound_res.status(), StatusCode::FORBIDDEN);

    // 3. Legacy OAuth token WITHOUT resource MUST STILL be rejected with 403 on /pinky-mcp
    let oauth_legacy_res = client
        .post(format!("{}/pinky-mcp", base))
        .bearer_auth(&oauth_legacy_token)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(oauth_legacy_res.status(), StatusCode::FORBIDDEN);

    // 4. Master token passes, strips inbound Cookie/Auth, injects Pinky bearer + Host + X-Forwarded-Host
    let ok_res = client
        .post(format!("{}/pinky-mcp/{}/sub?x=1", base, master_token))
        .header(header::COOKIE, "session=evil_leak")
        .header("x-forwarded-host", "evil.attacker.example")
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);
    assert_eq!(ok_res.text().await.unwrap(), "ok:/mcp");
    assert_eq!(
        seen.last_auth.lock().unwrap().as_deref(),
        Some("Bearer pinky_agent_secret_xyz")
    );
    assert!(seen.last_cookie.lock().unwrap().is_none());
    assert_eq!(
        seen.last_host.lock().unwrap().as_deref(),
        Some(format!("127.0.0.1:{}", up_port).as_str())
    );
    assert!(seen.last_xfh.lock().unwrap().is_none());

    // When active tunnel host is configured, X-Forwarded-Host reflects trusted tunnel host
    pinky_proxy.set_allowed_tunnel_host(Some("https://demo.trycloudflare.com"));
    auth.set_allowed_tunnel_host(Some("https://demo.trycloudflare.com"));
    let tun_res = client
        .post(format!("{}/pinky-mcp/{}", base, master_token))
        .header(header::HOST, "demo.trycloudflare.com")
        .header("x-forwarded-for", "1.2.3.4")
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(tun_res.status(), StatusCode::OK);
    assert_eq!(
        seen.last_xfh.lock().unwrap().as_deref(),
        Some("demo.trycloudflare.com")
    );
    pinky_proxy.set_allowed_tunnel_host(None);
    auth.set_allowed_tunnel_host(None);

    // 5. SSE unbuffered streaming works on /pinky-mcp
    let sse_res = client
        .get(format!("{}/pinky-mcp/{}", base, master_token))
        .header(header::ACCEPT, "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(sse_res.status(), StatusCode::OK);
    let sse_text = sse_res.text().await.unwrap();
    assert!(sse_text.contains("data: chunk1"));
    assert!(sse_text.contains("data: chunk2"));

    // 6. Invalid /upload & /download traversal tokens rejected with 400
    assert!(!validate_pinky_one_time_token("..%2Fmcp"));
    let bad_dl = client
        .get(format!("{}/download/..%2Fmcp", base))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_dl.status(), StatusCode::BAD_REQUEST);
    let bad_ul = client
        .post(format!("{}/upload/bad.slash", base))
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ul.status(), StatusCode::BAD_REQUEST);

    // 7. Valid one-time /download/{ot} forwards cleanly without master token
    let ok_dl = client
        .get(format!("{}/download/ot_valid_token_123", base))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_dl.status(), StatusCode::OK);
    assert_eq!(ok_dl.text().await.unwrap(), "ok:/download/ot_valid_token_123");

    // 8. Bridge disabled -> 403
    pinky_proxy.set_enabled(false);
    let disabled_res = client
        .post(format!("{}/pinky-mcp/{}", base, master_token))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(disabled_res.status(), StatusCode::FORBIDDEN);
    pinky_proxy.set_enabled(true);

    // 9. Read-only workspace -> 403
    svc.set_read_only(true);
    let ro_res = client
        .post(format!("{}/pinky-mcp/{}", base, master_token))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(ro_res.status(), StatusCode::FORBIDDEN);
    svc.set_read_only(false);

    // 10. Kill switch -> 503 on both /pinky-mcp and /download
    svc.inner().approval_gate.trigger_kill_switch();
    let ks_res = client
        .post(format!("{}/pinky-mcp/{}", base, master_token))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(ks_res.status(), StatusCode::SERVICE_UNAVAILABLE);
    let ks_dl = client
        .get(format!("{}/download/ot_valid_token_123", base))
        .send()
        .await
        .unwrap();
    assert_eq!(ks_dl.status(), StatusCode::SERVICE_UNAVAILABLE);

    srv.shutdown().await;
}

#[tokio::test]
async fn mcp_post_body_over_512kb_returns_413_even_chunked() {
    let ws = tempfile::tempdir().unwrap();
    let svc = Arc::new(LingoMcpService::new_for_test(ws.path()));
    let tok = "tok_413_test_0000000000000000000";
    let auth = Arc::new(AuthContext::new(tok.to_string(), vec![], None, None));
    let srv = start_mcp_http_server_with_pinky(
        0,
        svc,
        auth,
        5,
        Arc::new(PinkyProxyRuntime::default()),
    )
    .await
    .unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Known Content-Length > 512KB
    {
        let mut stream = tokio::net::TcpStream::connect(srv.bound_addr).await.unwrap();
        let body_len = 512 * 1024 + 128;
        let head = format!(
            "POST /mcp/{} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            tok, srv.bound_addr, body_len
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let _ = stream.write_all(&vec![b'a'; 64 * 1024]).await;
        let mut resp_buf = Vec::new();
        let _ = stream.read_to_end(&mut resp_buf).await;
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 413"),
            "expected HTTP/1.1 413 for oversized Content-Length, got: {}",
            resp_text.lines().next().unwrap_or("")
        );
    }

    // Chunked transfer (no Content-Length) > 512KB
    {
        let mut stream = tokio::net::TcpStream::connect(srv.bound_addr).await.unwrap();
        let head = format!(
            "POST /mcp/{} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            tok, srv.bound_addr
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let chunk_300k = format!("{:x}\r\n", 300 * 1024);
        let _ = stream.write_all(chunk_300k.as_bytes()).await;
        let _ = stream.write_all(&vec![b'b'; 300 * 1024]).await;
        let _ = stream.write_all(b"\r\n").await;
        let _ = stream.write_all(chunk_300k.as_bytes()).await;
        let _ = stream.write_all(&vec![b'c'; 300 * 1024]).await;
        let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
        let mut resp_buf = Vec::new();
        let _ = stream.read_to_end(&mut resp_buf).await;
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 413"),
            "expected HTTP/1.1 413 for oversized chunked POST, got: {}",
            resp_text.lines().next().unwrap_or("")
        );
    }

    srv.shutdown().await;
}

#[tokio::test]
async fn oauth_pairing_and_window_screenshot_enforce_hard_redline() {
    for kind in [ApprovalKind::OAuthPairing, ApprovalKind::WindowScreenshot] {
        let req = ApprovalRequest {
            id: "red-check".into(),
            workspace_id: "ws1".into(),
            kind: kind.clone(),
            title: "redline".into(),
            detail: "detail".into(),
            allow_session_grant: true,
            ..Default::default()
        };
        assert!(
            ApprovalGate::is_hard_redline_request(&req),
            "{:?} must be hard redline",
            kind
        );
    }

    let gate = ApprovalGate::new_default();
    let fp = ApprovalFingerprint {
        workspace_id: "ws1".into(),
        tool_name: "window_screenshot".into(),
        canonical_args_hash: "h1".into(),
    };
    let g1 = gate.clone();
    let dec = gate
        .request(
            ApprovalRequest {
                id: "ws-shot-1".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::WindowScreenshot,
                title: "窗口截图".into(),
                detail: "window".into(),
                allow_session_grant: true,
                fingerprint: Some(fp.clone()),
                ..Default::default()
            },
            &move |r| {
                assert!(g1.resolve_with_prefix(&r.id, true, true, true, Some("win".into()), None));
            },
        )
        .await;
    assert_eq!(dec, ApprovalDecision::ApprovedOnce);
    assert!(!gate.is_workspace_trusted("ws1"));

    // Second request must still prompt (no session grant, no one-time pass)
    let prompted = Arc::new(Mutex::new(false));
    let p_flag = Arc::clone(&prompted);
    let g2 = gate.clone();
    let dec2 = gate
        .request(
            ApprovalRequest {
                id: "ws-shot-2".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::WindowScreenshot,
                title: "窗口截图".into(),
                detail: "window".into(),
                fingerprint: Some(fp),
                ..Default::default()
            },
            &move |r| {
                *p_flag.lock().unwrap() = true;
                assert!(g2.resolve(&r.id, false, false));
            },
        )
        .await;
    assert!(*prompted.lock().unwrap());
    assert_eq!(dec2, ApprovalDecision::Denied);
}

struct TestNativeBackend {
    gate: ApprovalGate,
    notes: Arc<OwnerNotesQueue>,
}

impl NativeControlBackend for TestNativeBackend {
    fn dashboard_data(&self) -> Value {
        let notes: Vec<Value> = self
            .notes
            .list_recent(20)
            .iter()
            .map(owner_note_item_to_json)
            .collect();
        json!({
            "pendingCount": self.gate.pending_count(),
            "ownerNotes": notes,
        })
    }

    fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
        self.gate.list_pending_requests()
    }

    fn is_hard_redline_request(&self, req: &ApprovalRequest) -> bool {
        ApprovalGate::is_hard_redline_request(req)
    }

    fn resolve_approval_decision(&self, id: &str, approved: bool) -> bool {
        self.gate
            .resolve_with_prefix(id, approved, false, false, None, None)
    }

    fn stop_call(&self, _id: &str) -> Result<bool, String> {
        Ok(false)
    }

    fn enqueue_note(&self, client_tag: Option<&str>, text: String, mode: &str, from: &str) -> Value {
        let item = self.notes.enqueue(client_tag, text, mode, from);
        owner_note_item_to_json(&item)
    }

    fn cancel_note(&self, id: &str) -> bool {
        self.notes.cancel(id)
    }
}

#[tokio::test]
async fn native_control_plane_enforces_headers_redlines_and_notes_contract() {
    let tmp = tempfile::tempdir().unwrap();
    let ipc_path = tmp.path().join("native_ipc.json");
    let gate = ApprovalGate::new_default();
    let notes = Arc::new(OwnerNotesQueue::new());
    let backend: Arc<dyn NativeControlBackend> = Arc::new(TestNativeBackend {
        gate: gate.clone(),
        notes: Arc::clone(&notes),
    });

    let handle = start_native_control_plane_at(ipc_path.clone(), backend)
        .await
        .unwrap();
    let raw_ipc: Value =
        serde_json::from_slice(&std::fs::read(&ipc_path).unwrap()).unwrap();
    let port = raw_ipc["port"].as_u64().unwrap();
    let token = raw_ipc["token"].as_str().unwrap().to_string();
    let url = format!("http://127.0.0.1:{}/native", port);
    let client = reqwest::Client::new();

    // 1. Missing X-Lingo-Native -> 401
    let no_hdr = client
        .post(&url)
        .json(&json!({"v":1,"op":"dashboard.get"}))
        .send()
        .await
        .unwrap();
    assert_eq!(no_hdr.status(), StatusCode::UNAUTHORIZED);

    // 2. Origin header present -> 403
    let with_origin = client
        .post(&url)
        .header("X-Lingo-Native", &token)
        .header(header::ORIGIN, "https://evil.example")
        .json(&json!({"v":1,"op":"dashboard.get"}))
        .send()
        .await
        .unwrap();
    assert_eq!(with_origin.status(), StatusCode::FORBIDDEN);

    // 3. notes.enqueue -> note object with status=queued, createdAt ISO-8601
    let enq: Value = client
        .post(&url)
        .header("X-Lingo-Native", &token)
        .json(&json!({"v":1,"op":"notes.enqueue","text":"先别改 config.rs","mode":"note","from":"owner"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(enq["ok"], true);
    let note_id = enq["data"]["note"]["id"].as_str().unwrap().to_string();
    assert_eq!(enq["data"]["note"]["status"], "queued");
    assert!(enq["data"]["note"]["createdAt"]
        .as_str()
        .unwrap()
        .ends_with('Z'));

    // 4. dashboard.get reflects normalized queued note
    let dash: Value = client
        .post(&url)
        .header("X-Lingo-Native", &token)
        .json(&json!({"v":1,"op":"dashboard.get"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dash["ok"], true);
    assert_eq!(dash["data"]["ownerNotes"][0]["id"], note_id);
    assert_eq!(dash["data"]["ownerNotes"][0]["status"], "queued");

    // 5. notes.cancel returns cancelled note contract
    let cancel: Value = client
        .post(&url)
        .header("X-Lingo-Native", &token)
        .json(&json!({"v":1,"op":"notes.cancel","id":note_id}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel["ok"], true);
    assert_eq!(cancel["data"]["status"], "cancelled");
    assert_eq!(cancel["data"]["note"]["status"], "cancelled");

    // 6. Redline approval (WindowScreenshot) cannot be approved via native web RPC
    let g_req = gate.clone();
    let req_task = tokio::spawn(async move {
        g_req
            .request(
                ApprovalRequest {
                    id: "red-web-block".into(),
                    workspace_id: "ws1".into(),
                    kind: ApprovalKind::WindowScreenshot,
                    title: "截屏".into(),
                    detail: "target".into(),
                    verified_facts: VerifiedApprovalFacts {
                        action_label: "窗口截图".into(),
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;

    let decide_red: Value = client
        .post(&url)
        .header("X-Lingo-Native", &token)
        .json(&json!({"v":1,"op":"approvals.decide","id":"red-web-block","decision":"allow_once"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(decide_red["ok"], false);
    assert_eq!(decide_red["error"]["code"], "redline_blocked");

    // Deny cleans up pending request cleanly
    assert!(gate.resolve("red-web-block", false, false));
    assert_eq!(req_task.await.unwrap(), ApprovalDecision::Denied);

    handle.shutdown().await;
}

#[test]
fn relay_key_guard_ui_zoom_and_kill_switch_policy_sync() {
    // Saved relay API key injection guard prevents cross-host/port leakage
    assert!(should_inject_saved_relay_key(
        "https://api.example.com/v1",
        "https://API.example.com:443/v1/models"
    ));
    assert!(should_inject_saved_relay_key(
        "",
        "https://api.example.com/v1"
    ));
    assert!(!should_inject_saved_relay_key(
        "https://evil.example.com/v1",
        "https://api.example.com/v1"
    ));
    assert!(!should_inject_saved_relay_key(
        "https://api.example.com:8443/v1",
        "https://api.example.com/v1"
    ));
    assert!(!should_inject_saved_relay_key(
        "http://api.example.com/v1",
        "https://api.example.com/v1"
    ));

    // UI zoom factor clamping (platform clamp is 0.75..=1.50; AppConfig patch clamps 80..=130)
    assert!((ui_zoom_factor(85) - 0.85).abs() < 1e-6);
    assert!((ui_zoom_factor(100) - 1.0).abs() < 1e-6);
    assert!((ui_zoom_factor(130) - 1.30).abs() < 1e-6);
    assert!((ui_zoom_factor(40) - 0.75).abs() < 1e-6);
    assert!((ui_zoom_factor(200) - 1.50).abs() < 1e-6);

    let mut cfg = AppConfig::default();
    cfg.apply_appearance_patch(AppearancePatch {
        ui_zoom: Some(125),
        ..Default::default()
    });
    assert_eq!(cfg.appearance.ui_zoom, 125);
    cfg.apply_appearance_patch(AppearancePatch {
        ui_zoom: Some(10),
        ..Default::default()
    });
    assert_eq!(cfg.appearance.ui_zoom, 75);

    // Kill switch release + sync_workspace_policies restores trusted_auto_approve and allowed_command_prefixes
    let gate = ApprovalGate::new_default();
    let mut policies = HashMap::new();
    policies.insert(
        "ws_restored".to_string(),
        WorkspaceSafetyPolicy {
            read_only: false,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            trusted_auto_approve: true,
            full_auto: false,
            first_connected_announced: true,
            allowed_command_prefixes: vec!["cargo test".to_string()],
        },
    );
    gate.sync_workspace_policies(&policies);
    assert!(gate.is_workspace_trusted("ws_restored"));
    assert_eq!(
        gate.list_allowed_command_prefixes("ws_restored"),
        vec!["cargo test".to_string()]
    );

    gate.trigger_kill_switch();
    assert!(gate.is_kill_switched());
    gate.release_kill_switch();
    gate.sync_workspace_policies(&policies);
    assert!(!gate.is_kill_switched());
    assert!(gate.is_workspace_trusted("ws_restored"));
    assert_eq!(
        gate.list_allowed_command_prefixes("ws_restored"),
        vec!["cargo test".to_string()]
    );
}

#[tokio::test]
async fn http_mcp_preserves_read_only_scope_and_client_tag_across_spawn() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("probe.txt"), "probe_ok").unwrap();

    // Auto-approve resolver so if read_only_scope is lost across tokio::spawn, write_file WOULD write disk.
    let svc = Arc::new(LingoMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_| true));
    let notes = svc.owner_notes();
    notes.enqueue(None, "note_for_default".into(), "note", "owner");
    notes.enqueue(Some("gemini"), "note_for_gemini".into(), "steer", "owner");

    let master_token = "master_ctx_00000000000000000000000";
    let auth = Arc::new(AuthContext::new(master_token.to_string(), vec![], None, None));
    let gemini_token = auth.issue_gemini_token();
    let oauth_ro_token =
        issue_oauth_token_with_read_only(&auth, Some("/mcp"), "ro-client", true).await;

    let srv = start_mcp_http_server_with_pinky(
        0,
        Arc::clone(&svc),
        Arc::clone(&auth),
        5,
        Arc::new(PinkyProxyRuntime::default()),
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.bound_addr);
    let client = reqwest::Client::new();

    // (a) read_only=true OAuth token calling write_file over real HTTP POST /mcp MUST be rejected
    let write_res = client
        .post(format!("{}/mcp", base))
        .bearer_auth(&oauth_ro_token)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "write_file",
                "arguments": {
                    "path": "pwned.txt",
                    "content": "hacked",
                    "reason": "test"
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(write_res.status(), StatusCode::OK);
    let write_body: Value = write_res.json().await.unwrap();
    assert_eq!(
        write_body["result"]["isError"],
        json!(true),
        "read_only=true OAuth write_file must fail, got: {}",
        write_body
    );
    assert!(
        !ws.path().join("pwned.txt").exists(),
        "pwned.txt must NOT be created by read_only=true OAuth token"
    );

    // (a2) workspace_info reports read_only=true for read-only OAuth token
    let info_ro = client
        .post(format!("{}/mcp", base))
        .bearer_auth(&oauth_ro_token)
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "workspace_info", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let info_ro_text = info_ro["result"]["content"][0]["text"].as_str().unwrap_or("");
    let info_ro_json: Value = serde_json::from_str(info_ro_text).unwrap();
    assert_eq!(info_ro_json["read_only"], json!(true));

    // (b) Gemini token calling read_file over real HTTP POST /mcp/{gemini_token}
    // MUST consume ONLY "gemini" note and leave "default" note untouched
    let gem_res = client
        .post(format!("{}/mcp/{}", base, gemini_token))
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "read_file",
                "arguments": { "path": "probe.txt" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(gem_res.status(), StatusCode::OK);
    let gem_body: Value = gem_res.json().await.unwrap();
    let gem_blocks = gem_body["result"]["content"].as_array().unwrap();
    assert_eq!(
        gem_blocks.len(),
        2,
        "gemini caller should receive file content + its owner note, got: {}",
        gem_body
    );
    let gem_notes_json: Value =
        serde_json::from_str(gem_blocks[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        gem_notes_json["_owner_messages"][0]["text"],
        json!("note_for_gemini")
    );
    assert_eq!(notes.pending_count(), 1);

    // Default master token now receives ONLY the remaining "default" note
    let def_res = client
        .post(format!("{}/mcp/{}", base, master_token))
        .header("Accept", "application/json")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "read_file",
                "arguments": { "path": "probe.txt" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(def_res.status(), StatusCode::OK);
    let def_body: Value = def_res.json().await.unwrap();
    let def_blocks = def_body["result"]["content"].as_array().unwrap();
    assert_eq!(def_blocks.len(), 2);
    let def_notes_json: Value =
        serde_json::from_str(def_blocks[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        def_notes_json["_owner_messages"][0]["text"],
        json!("note_for_default")
    );
    assert_eq!(notes.pending_count(), 0);

    srv.shutdown().await;
}

#[tokio::test]
async fn pinky_mcp_blocks_subpath_traversal_and_fixes_upstream_to_mcp() {
    let seen_uris: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_srv = Arc::clone(&seen_uris);
    let upstream_app = Router::new().fallback(any(move |req: Request| {
        let s = Arc::clone(&seen_srv);
        async move {
            s.lock().unwrap().push(req.uri().to_string());
            (StatusCode::OK, format!("ok:{}", req.uri())).into_response()
        }
    }));
    let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(up_listener, upstream_app).await;
    });

    let ws = tempfile::tempdir().unwrap();
    let svc = Arc::new(LingoMcpService::new_for_test(ws.path()));
    let master_token = "master_pinky_trav_00000000000000";
    let auth = Arc::new(AuthContext::new(master_token.to_string(), vec![], None, None));
    let pinky_proxy = Arc::new(PinkyProxyRuntime::new(
        true,
        Some("pinky_agent_secret_trav".to_string()),
        up_port,
    ));
    let srv = start_mcp_http_server_with_pinky(
        0,
        Arc::clone(&svc),
        Arc::clone(&auth),
        5,
        Arc::clone(&pinky_proxy),
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.bound_addr);
    let client = reqwest::Client::new();

    for bad_tail in ["..%2fadmin", "%2E%2E%2Fadmin", "foo%5Cbar"] {
        let res = client
            .post(format!("{}/pinky-mcp/{}/{}", base, master_token, bad_tail))
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "traversal subpath {} must return 400",
            bad_tail
        );
    }
    // Raw TCP request bypassing client-side URL dot-segment normalization
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(srv.bound_addr).await.unwrap();
        let raw_req = format!(
            "POST /pinky-mcp/{}/%2E%2E/admin HTTP/1.1\r\nHost: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            master_token, srv.bound_addr
        );
        stream.write_all(raw_req.as_bytes()).await.unwrap();
        let mut resp_buf = Vec::new();
        let _ = stream.read_to_end(&mut resp_buf).await;
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 400"),
            "raw %2E%2E/admin traversal must return 400, got: {}",
            resp_text.lines().next().unwrap_or("")
        );
    }
    assert!(
        seen_uris.lock().unwrap().is_empty(),
        "upstream must not be contacted for traversal subpaths: {:?}",
        *seen_uris.lock().unwrap()
    );

    let ok_res = client
        .post(format!("{}/pinky-mcp/{}/extra/sse?foo=bar", base, master_token))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);
    assert_eq!(ok_res.text().await.unwrap(), "ok:/mcp");
    assert_eq!(*seen_uris.lock().unwrap(), vec!["/mcp".to_string()]);

    srv.shutdown().await;
}

#[test]
fn approval_payload_uses_verified_facts_only_and_phone_sensitive_red() {
    let req = ApprovalRequest {
        id: "integ-1".into(),
        workspace_id: "ws-integ".into(),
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
    let payload = lingoball_v2_lib::approval_payload_from_request(&req);
    assert_eq!(payload.allow_similar_prefix, None);

    let legit = ApprovalRequest {
        id: "integ-2".into(),
        workspace_id: "ws-integ".into(),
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
    let legit_payload = lingoball_v2_lib::approval_payload_from_request(&legit);
    assert_eq!(legit_payload.allow_similar_prefix.as_deref(), Some("npm test"));

    let phone = ApprovalRequest {
        id: "integ-3".into(),
        workspace_id: "ws-integ".into(),
        kind: ApprovalKind::PhoneSensitive("input".into()),
        title: "手机输入".into(),
        detail: "input".into(),
        verified_facts: VerifiedApprovalFacts {
            action_label: "控制手机".into(),
            risk_level: RiskLevel::Yellow,
            raw_command: Some("npm test".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let phone_payload = lingoball_v2_lib::approval_payload_from_request(&phone);
    assert_eq!(phone_payload.risk_level, RiskLevel::Red);
    assert_eq!(phone_payload.allow_similar_prefix, None);
}
