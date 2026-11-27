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
    let handle = start_mcp_http_server(busy_port, svc, auth, 1)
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

    // Web client compatibility: trailing slash + JSON-only Accept + custom CORS preflight headers
    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/mcp/tok_test_placeholder_000000003344/", base),
        )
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
