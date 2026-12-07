use lingoball_v2_lib::mcp::{
    auth::AuthContext, server::start_mcp_http_server, tools::LingoMcpService,
};
use std::sync::Arc;

#[tokio::test]
async fn streamable_http_health_initialize_tools_list_and_sse_keepalive() {
    let ws = tempfile::tempdir().unwrap();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = occupied.local_addr().unwrap().port();

    let svc = Arc::new(
        LingoMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_req| true),
    );
    let auth = Arc::new(AuthContext::new_for_test(
        "tok_test_placeholder_000000003344",
    ));
    let handle = start_mcp_http_server(busy_port, Arc::clone(&svc), Arc::clone(&auth), 1)
        .await
        .unwrap();
    assert_ne!(handle.bound_addr.port(), busy_port);

    let base = format!("http://{}", handle.bound_addr);
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .get(format!("{}/health", base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(
        client
            .get(format!("{}/sse", base))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        client
            .post(format!("{}/mcp", base))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    let init_res = client
        .post(format!("{}/mcp/tok_test_placeholder_000000003344", base))
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_res.status(), 200);

    // Verify SSE keepalive frame is actually emitted on a >1.5s tool call
    let sleep_cmd = if cfg!(windows) {
        "Start-Sleep -Milliseconds 2200; Write-Output done"
    } else {
        "sleep 2.2 && echo done"
    };
    let slow_res = client
        .post(format!("{}/mcp/tok_test_placeholder_000000003344", base))
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"run_command","arguments":{"command":sleep_cmd,"background":false}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(slow_res.status(), 200);
    let slow_body = slow_res.text().await.unwrap();
    assert!(
        slow_body.contains(": keepalive") || slow_body.contains(":\n"),
        "expected SSE keepalive heartbeat frame in response, got: {}",
        slow_body
    );

    // P0-3: When no tunnel is active, forged X-Forwarded-For + cross-origin must be 403 Forbidden
    let forged_preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/mcp/tok_test_placeholder_000000003344/", base),
        )
        .header("Origin", "https://muse.example.com")
        .header("X-Forwarded-For", "1.2.3.4")
        .header("X-Forwarded-Host", "evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(forged_preflight.status(), 403);

    // Web client compatibility when tunnel IS active & Host matches: trailing slash + custom CORS preflight headers
    auth.set_allowed_tunnel_host(Some("https://muse-tunnel.trycloudflare.com"));
    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/mcp/tok_test_placeholder_000000003344/", base),
        )
        .header("Host", "Muse-Tunnel.TryCloudflare.com")
        .header("Origin", "https://muse.example.com")
        .header("X-Forwarded-For", "1.2.3.4")
        .header(
            "Access-Control-Request-Headers",
            "content-type, ngrok-skip-browser-warning, authorization",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), 204);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://muse.example.com")
    );
    let allow_hdrs = preflight
        .headers()
        .get("access-control-allow-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        allow_hdrs.contains("ngrok-skip-browser-warning"),
        "expected preflight to allow ngrok-skip-browser-warning, got: {}",
        allow_hdrs
    );
    auth.set_allowed_tunnel_host(None);

    let json_only_res = client
        .post(format!("{}/mcp/tok_test_placeholder_000000003344/", base))
        .header("Accept", "application/json")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"workspace_info","arguments":{}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(json_only_res.status(), 200);
    let ct = json_only_res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("application/json"),
        "expected JSON response for JSON-only Accept, got: {}",
        ct
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn oauth21_pkce_s256_and_dns_rebinding_http_enforcement() {
    use lingoball_v2_lib::mcp::auth::compute_pkce_s256;

    let ws = tempfile::tempdir().unwrap();
    let svc = Arc::new(
        LingoMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_req| true),
    );
    let auth = Arc::new(AuthContext::new_for_test(
        "tok_test_oauth_master_0000000099",
    ));
    let handle = start_mcp_http_server(0, svc, Arc::clone(&auth), 1)
        .await
        .unwrap();
    let base = format!("http://{}", handle.bound_addr);
    let no_redirect_client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let _pin = auth.oauth().start_pairing_window(300);

    // 1. P0-3: forged X-Forwarded-* on OAuth endpoints when no tunnel is active -> 403
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-protected-resource",
        "/register",
        "/authorize",
        "/token",
    ] {
        let resp = no_redirect_client
            .get(format!("{}{}", base, path))
            .header("Origin", "https://evil.example")
            .header("X-Forwarded-For", "1.2.3.4")
            .header("CF-Connecting-IP", "1.2.3.4")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "expected 403 for {}", path);
    }

    // 2. Metadata endpoints return PKCE S256 & /token
    let meta: serde_json::Value = no_redirect_client
        .get(format!("{}/.well-known/oauth-authorization-server", base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(meta["token_endpoint"].as_str().unwrap().ends_with("/token"));
    assert_eq!(meta["code_challenge_methods_supported"][0], "S256");

    // 3. POST /register rejects dangerous redirect_uris and accepts valid https/loopback
    for bad_uri in ["javascript:alert(1)", "http://evil.example/cb"] {
        let bad_reg = no_redirect_client
            .post(format!("{}/register", base))
            .json(&serde_json::json!({
                "client_name": "evil",
                "redirect_uris": [bad_uri],
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_reg.status(), 400, "must reject redirect_uri {}", bad_uri);
    }
    let reg_resp = no_redirect_client
        .post(format!("{}/register", base))
        .json(&serde_json::json!({
            "client_name": "Claude Web",
            "redirect_uris": ["https://claude.ai/api/mcp/auth_callback"],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), 201);
    let reg_json: serde_json::Value = reg_resp.json().await.unwrap();
    let client_id = reg_json["client_id"].as_str().unwrap().to_string();

    // 4. GET /authorize rejects unregistered redirect_uri and accepts valid PKCE S256
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk_extra_len";
    let challenge = compute_pkce_s256(verifier);

    let bad_auth = no_redirect_client
        .get(format!(
            "{}/authorize?response_type=code&client_id={}&redirect_uri=https%3A%2F%2Fevil.com%2Fcb&code_challenge={}&code_challenge_method=S256",
            base, client_id, challenge
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_auth.status(), 400);

    let auth_page = no_redirect_client
        .get(format!(
            "{}/authorize?response_type=code&client_id={}&redirect_uri=https%3A%2F%2Fclaude.ai%2Fapi%2Fmcp%2Fauth_callback&code_challenge={}&code_challenge_method=S256&state=st_123",
            base, client_id, challenge
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(auth_page.status(), 200);
    let html = auth_page.text().await.unwrap();
    let tx_marker = "name=\"tx_id\" value=\"";
    let tx_start = html.find(tx_marker).unwrap() + tx_marker.len();
    let tx_id = html[tx_start..].split('"').next().unwrap().to_string();

    // Wrong PIN returns 403
    let bad_pin_resp = no_redirect_client
        .post(format!("{}/authorize", base))
        .form(&[("tx_id", tx_id.as_str()), ("pin", "000000"), ("read_only", "true")])
        .send()
        .await
        .unwrap();
    assert_eq!(bad_pin_resp.status(), 403);

    // Valid PIN redirects 302 with single-use authorization code (no access_token in /authorize!)
    let pin2 = auth.oauth().start_pairing_window(300);
    let ok_auth = no_redirect_client
        .post(format!("{}/authorize", base))
        .form(&[("tx_id", tx_id.as_str()), ("pin", pin2.as_str()), ("read_only", "false")])
        .send()
        .await
        .unwrap();
    assert_eq!(ok_auth.status(), 302);
    let loc = ok_auth
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(loc.starts_with("https://claude.ai/api/mcp/auth_callback?code="));
    assert!(loc.contains("&state=st_123"));
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();

    // 5. POST /token with wrong verifier fails and consumes code (anti-replay)
    let bad_tok = no_redirect_client
        .post(format!("{}/token", base))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("code_verifier", "wrong_verifier_abcdefghijklmnopqrstuvwxyz_0123456789"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", "https://claude.ai/api/mcp/auth_callback"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tok.status(), 400);

    // Re-authorize and exchange with correct code_verifier -> Bearer token works on /mcp
    let pin3 = auth.oauth().start_pairing_window(300);
    let auth_json_res: serde_json::Value = no_redirect_client
        .post(format!("{}/authorize", base))
        .json(&serde_json::json!({
            "client_id": client_id,
            "redirect_uri": "https://claude.ai/api/mcp/auth_callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "pin": pin3,
            "read_only": true,
            "state": "st_ok",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code2 = auth_json_res["code"].as_str().unwrap().to_string();

    let tok_resp = no_redirect_client
        .post(format!("{}/token", base))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code2.as_str()),
            ("code_verifier", verifier),
            ("client_id", client_id.as_str()),
            ("redirect_uri", "https://claude.ai/api/mcp/auth_callback"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), 200);
    assert_eq!(
        tok_resp.headers().get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let tok_json: serde_json::Value = tok_resp.json().await.unwrap();
    let bearer = tok_json["access_token"].as_str().unwrap().to_string();
    assert_eq!(tok_json["token_type"], "Bearer");
    assert_eq!(tok_json["scope"], "read");

    // Replaying code2 must fail
    let replay = no_redirect_client
        .post(format!("{}/token", base))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code2.as_str()),
            ("code_verifier", verifier),
            ("client_id", client_id.as_str()),
            ("redirect_uri", "https://claude.ai/api/mcp/auth_callback"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 400);

    // Bearer token accesses /mcp successfully
    let mcp_ok = no_redirect_client
        .post(format!("{}/mcp", base))
        .header("Authorization", format!("Bearer {}", bearer))
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"oauth","version":"1"}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mcp_ok.status(), 200);

    // P0-3: Raw TCP multiple Host header smuggling must be rejected with 403 Forbidden
    // even when the first Host header is valid loopback.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for raw_req in [
        format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nHost: evil.example.com\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            handle.bound_addr, bearer
        ),
        format!(
            "OPTIONS /mcp HTTP/1.1\r\nHost: {}\r\nHost: evil.example.com\r\nOrigin: http://{}\r\nConnection: close\r\n\r\n",
            handle.bound_addr, handle.bound_addr
        ),
        format!(
            "GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: {}\r\nHost: evil.example.com\r\nConnection: close\r\n\r\n",
            handle.bound_addr
        ),
    ] {
        let mut stream = tokio::net::TcpStream::connect(handle.bound_addr)
            .await
            .unwrap();
        stream.write_all(raw_req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let resp_text = String::from_utf8_lossy(&buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 403 Forbidden"),
            "expected 403 Forbidden for dual Host header smuggling, got:\n{}",
            resp_text
        );
    }

    handle.shutdown().await;
}
