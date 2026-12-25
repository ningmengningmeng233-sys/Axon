use super::middleware::{
    apply_cors_headers, build_oauth_redirect_url, escape_html, extract_client_ip,
    parse_form_urlencoded,
};
use super::routes_mcp::normalize_sse_keepalive_chunk;
use super::routes_pinky::has_pinky_subpath_traversal;
use super::*;
use crate::log_vault::LogVault;
use crate::security::approval::{ApprovalGate, ApprovalRequest};
use crate::security::checkpoint::CheckpointStore;
use axum::http::{header, HeaderMap, HeaderValue};
use bytes::Bytes;
use std::collections::HashSet;

fn test_mcp_service(root: &std::path::Path) -> (Arc<LingoMcpService>, Arc<AuthContext>, LogVault) {
    let gate = ApprovalGate::new_default();
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
    let lv = LogVault::new(&root.join("logs"), 100).unwrap();
    let cp = CheckpointStore::new(&root.join("cp"), 1024 * 1024).unwrap();
    let drv = crate::platform::default_driver();
    let jobs = crate::fs_ops::jobs::JobManager::new(drv);
    let svc = Arc::new(
        LingoMcpService::new(
            root,
            false,
            crate::mcp::tools::McpToolsPolicy::default(),
            gate,
            sink,
            cp,
            jobs,
            lv.clone(),
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("master-mcp-token-xyz"));
    (svc, auth, lv)
}

#[test]
fn route_table_snapshot_matches_all_registered_routes() {
    const EXPECTED_ROUTES: &[&str] = &[
        // MCP core & health (5)
        "/health",
        "/mcp",
        "/mcp/",
        "/mcp/{token}",
        "/mcp/{token}/",
        // Pinky proxy (5)
        "/pinky-mcp",
        "/pinky-mcp/",
        "/pinky-mcp/{token}",
        "/pinky-mcp/{token}/",
        "/pinky-mcp/{token}/{*rest}",
        // File upload/download transfers (6)
        "/upload",
        "/upload/",
        "/upload/{*rest}",
        "/download",
        "/download/",
        "/download/{*rest}",
        // OAuth discovery & flow (5)
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-authorization-server",
        "/register",
        "/authorize",
        "/token",
    ];

    let actual = registered_routes();
    assert_eq!(actual.as_slice(), EXPECTED_ROUTES);
    let unique: HashSet<&str> = actual.iter().copied().collect();
    assert_eq!(
        unique.len(),
        actual.len(),
        "registered route table must not contain duplicate paths"
    );
}

#[tokio::test]
async fn all_registered_routes_dispatch_and_preserve_auth_and_status_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let (svc, auth, _lv) = test_mcp_service(tmp.path());
    let srv = start_mcp_http_server_with_runtimes(
        0,
        Arc::clone(&svc),
        Arc::clone(&auth),
        1,
        Arc::new(PinkyProxyRuntime::default()),
        None,
    )
    .await
    .unwrap();
    let base = format!("http://{}", srv.bound_addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. /health
    let health = client.get(format!("{}/health", base)).send().await.unwrap();
    assert_eq!(health.status(), reqwest::StatusCode::OK);
    assert_eq!(health.text().await.unwrap(), "ok");

    // 2. /mcp, /mcp/, /mcp/{token}, /mcp/{token}/ — unauth 401
    for path in ["/mcp", "/mcp/", "/mcp/wrong-tok", "/mcp/wrong-tok/"] {
        let resp = client
            .post(format!("{}{}", base, path))
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "path {} should return 401 when unauthorized",
            path
        );
    }

    // Valid MCP OPTIONS preflight + JSON-RPC initialize on /mcp/{token}/
    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/mcp/master-mcp-token-xyz", base),
        )
        .header("Origin", "http://127.0.0.1:1420")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), reqwest::StatusCode::NO_CONTENT);
    assert!(preflight
        .headers()
        .contains_key("access-control-allow-origin"));

    let init_resp = client
        .post(format!("{}/mcp/master-mcp-token-xyz/", base))
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "route-snapshot-test", "version": "1.0.0" }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), reqwest::StatusCode::OK);

    // 3. /pinky-mcp* — unauth 401, disabled 403, traversal 400
    for path in [
        "/pinky-mcp",
        "/pinky-mcp/",
        "/pinky-mcp/bad-tok",
        "/pinky-mcp/bad-tok/",
        "/pinky-mcp/bad-tok/subpath",
    ] {
        let resp = client.get(format!("{}{}", base, path)).send().await.unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "pinky path {} should return 401 when unauthorized",
            path
        );
    }
    for path in [
        "/pinky-mcp/master-mcp-token-xyz",
        "/pinky-mcp/master-mcp-token-xyz/",
        "/pinky-mcp/master-mcp-token-xyz/subpath",
    ] {
        let resp = client.get(format!("{}{}", base, path)).send().await.unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "pinky path {} should return 403 when pinky bridge disabled",
            path
        );
    }
    let trav = client
        .get(format!("{}/pinky-mcp/master-mcp-token-xyz/..%2fetc", base))
        .send()
        .await
        .unwrap();
    assert_eq!(trav.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. /upload*, /download* — missing/invalid OT 400, valid OT when pinky disabled -> 403
    for path in [
        "/upload",
        "/upload/",
        "/upload/short",
        "/download",
        "/download/",
        "/download/short",
    ] {
        let resp = client.get(format!("{}{}", base, path)).send().await.unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "transfer path {} should return 400 for missing/invalid OT",
            path
        );
    }
    let valid_ot = "0123456789abcdef0123456789abcdef";
    for path in [
        format!("/upload/{}", valid_ot),
        format!("/download/{}", valid_ot),
    ] {
        let resp = client.get(format!("{}{}", base, path)).send().await.unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "transfer path {} with valid OT should reach handler and return 403 when disabled",
            path
        );
    }

    // 5. OAuth endpoints — window closed -> 403; /token unsupported grant -> 400
    for (method, path) in [
        (reqwest::Method::GET, "/.well-known/oauth-protected-resource"),
        (
            reqwest::Method::GET,
            "/.well-known/oauth-authorization-server",
        ),
        (reqwest::Method::POST, "/register"),
        (reqwest::Method::GET, "/authorize"),
    ] {
        let resp = client
            .request(method.clone(), format!("{}{}", base, path))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "OAuth {} {} must return 403 when pairing window is closed",
            method,
            path
        );
    }

    let token_bad_grant = client
        .post(format!("{}/token", base))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=client_credentials")
        .send()
        .await
        .unwrap();
    assert_eq!(token_bad_grant.status(), reqwest::StatusCode::BAD_REQUEST);
    let token_json: serde_json::Value = token_bad_grant.json().await.unwrap();
    assert_eq!(token_json["error"], "unsupported_grant_type");

    // Open OAuth pairing window -> well-known discovery returns 200 OK
    let _pin = auth.oauth().start_pairing_window(60);
    let pr = client
        .get(format!("{}/.well-known/oauth-protected-resource", base))
        .send()
        .await
        .unwrap();
    assert_eq!(pr.status(), reqwest::StatusCode::OK);
    let pr_json: serde_json::Value = pr.json().await.unwrap();
    assert_eq!(pr_json["resource"], "/mcp");

    let as_meta = client
        .get(format!("{}/.well-known/oauth-authorization-server", base))
        .send()
        .await
        .unwrap();
    assert_eq!(as_meta.status(), reqwest::StatusCode::OK);
    let as_json: serde_json::Value = as_meta.json().await.unwrap();
    assert_eq!(as_json["code_challenge_methods_supported"], serde_json::json!(["S256"]));

    let authz_bad = client
        .get(format!("{}/authorize?response_type=token", base))
        .send()
        .await
        .unwrap();
    assert_eq!(authz_bad.status(), reqwest::StatusCode::BAD_REQUEST);

    // 6. Unregistered route returns 404
    let missing = client
        .get(format!("{}/unknown-route-snapshot", base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);

    srv.shutdown().await;
}

#[test]
fn middleware_and_routing_helpers_behave_deterministically() {
    assert_eq!(
        normalize_tunnel_host_authority("https://Demo.Example.COM:8443/path").as_deref(),
        Some("demo.example.com:8443")
    );
    assert_eq!(
        normalize_tunnel_host_authority("tunnel.trycloudflare.com").as_deref(),
        Some("tunnel.trycloudflare.com")
    );
    assert_eq!(normalize_tunnel_host_authority("http://127.0.0.1:8080"), None);
    assert_eq!(normalize_tunnel_host_authority("   "), None);

    assert!(!has_pinky_subpath_traversal("/pinky-mcp/tok/v1/tools", Some("v1/tools")));
    assert!(has_pinky_subpath_traversal("/pinky-mcp/tok/..%2fetc", None));
    assert!(has_pinky_subpath_traversal("/pinky-mcp/tok/a", Some("a\\b")));
    assert!(has_pinky_subpath_traversal("/pinky-mcp/tok/a%00b", None));

    assert_eq!(
        normalize_sse_keepalive_chunk(Bytes::from_static(b":\n\n")),
        Bytes::from_static(b": keepalive\n\n")
    );
    assert_eq!(
        normalize_sse_keepalive_chunk(Bytes::from_static(b"data: ok\n:\n\n")),
        Bytes::from_static(b"data: ok\n: keepalive\n\n")
    );

    let form = parse_form_urlencoded(b"a=hello+world&b=%E4%B8%AD%E6%96%87&empty=");
    assert_eq!(form.get("a").map(String::as_str), Some("hello world"));
    assert_eq!(form.get("b").map(String::as_str), Some("中文"));
    assert_eq!(form.get("empty").map(String::as_str), Some(""));

    assert_eq!(
        build_oauth_redirect_url("https://app.example/cb", "c/1", Some("s&t")),
        "https://app.example/cb?code=c%2F1&state=s%26t"
    );
    assert_eq!(
        build_oauth_redirect_url("https://app.example/cb?x=1", "abc", None),
        "https://app.example/cb?x=1&code=abc"
    );
    assert_eq!(
        escape_html("<script>\"'&</script>"),
        "&lt;script&gt;&quot;&#39;&amp;&lt;/script&gt;"
    );

    let auth = AuthContext::new_for_test("tok");
    let mut hdrs = HeaderMap::new();
    hdrs.insert(header::HOST, HeaderValue::from_static("127.0.0.1:18490"));
    hdrs.insert("cf-connecting-ip", HeaderValue::from_static("9.9.9.9"));
    assert_eq!(extract_client_ip(&hdrs, &auth), "local");

    let mut cors_hdrs = HeaderMap::new();
    apply_cors_headers(&mut cors_hdrs, Some("https://claude.ai"), Some("Authorization"));
    assert_eq!(
        cors_hdrs
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://claude.ai")
    );
    assert_eq!(
        cors_hdrs
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|v| v.to_str().ok()),
        Some("Authorization")
    );
}

#[cfg(feature = "private-ext")]
mod private_ext_tests {
    use super::*;
    use crate::webquota::relay::{RelayRuntime, WebQuotaRemoteExtension, WebQuotaRemoteGate};
    use crate::webquota::usage::WebQuotaUsageStore;
    use axum::{extract::State, routing::get, Json};
    use std::sync::Mutex as StdMutex;

    #[tokio::test]
    async fn remote_route_404_when_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let (svc, auth, _lv) = test_mcp_service(tmp.path());
        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:1".into(),
                "gw-secret".into(),
                "adm".into(),
                "local-k".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let remote_gate = Arc::new(WebQuotaRemoteGate::new(false, "remote-secret-123".into()));
        remote_gate.set_relay(Some(rt));

        let ext: Arc<dyn HttpExtension> = Arc::new(WebQuotaRemoteExtension::new(
            Arc::clone(&remote_gate),
            Arc::clone(&auth),
            Arc::clone(&svc),
        ));
        let srv = start_mcp_http_server_with_runtimes(
            0,
            Arc::clone(&svc),
            Arc::clone(&auth),
            1,
            Arc::new(PinkyProxyRuntime::default()),
            Some(ext),
        )
        .await
        .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // Disabled -> 404
        let disabled_resp = client
            .get(format!(
                "http://{}/webquota/remote-secret-123/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(disabled_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Enabled but wrong key -> identical 404
        remote_gate.set_enabled(true);
        let wrong_key_resp = client
            .get(format!(
                "http://{}/webquota/wrong-secret-key/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_key_resp.status(), reqwest::StatusCode::NOT_FOUND);
        assert_eq!(
            disabled_resp.status(),
            wrong_key_resp.status(),
            "disabled and wrong key must return identical 404"
        );

        // Cloudflare Cf-Connecting-Ip -> 404
        let cf_hdr_resp = client
            .get(format!(
                "http://{}/webquota/remote-secret-123/v1/models",
                srv.bound_addr
            ))
            .header("Cf-Connecting-Ip", "1.2.3.4")
            .send()
            .await
            .unwrap();
        assert_eq!(cf_hdr_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Cloudflare-only mode -> 404
        remote_gate.set_cloudflare_only(true);
        let cf_mode_resp = client
            .get(format!(
                "http://{}/webquota/remote-secret-123/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(cf_mode_resp.status(), reqwest::StatusCode::NOT_FOUND);
        remote_gate.set_cloudflare_only(false);

        // Kill switch -> 404
        svc.inner().approval_gate.trigger_kill_switch();
        let ks_resp = client
            .get(format!(
                "http://{}/webquota/remote-secret-123/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(ks_resp.status(), reqwest::StatusCode::NOT_FOUND);

        srv.shutdown().await;
    }

    #[tokio::test]
    async fn remote_route_forwards_with_valid_key() {
        #[derive(Clone, Default)]
        struct UpstreamSeen {
            auth: Arc<StdMutex<Option<String>>>,
        }
        let seen = UpstreamSeen::default();
        let up_app = Router::new()
            .route(
                "/v1/models",
                get(|State(s): State<UpstreamSeen>, headers: HeaderMap| async move {
                    *s.auth.lock().unwrap() = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(ToString::to_string);
                    Json(serde_json::json!({
                        "object": "list",
                        "data": [{"id": "gemini-4-neon", "object": "model"}]
                    }))
                }),
            )
            .with_state(seen.clone());
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let (svc, auth, lv) = test_mcp_service(tmp.path());
        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-upstream-secret-999".into(),
                "adm".into(),
                "local-secret-unused".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let remote_gate = Arc::new(WebQuotaRemoteGate::new(
            true,
            "remote-valid-key-abc".into(),
        ));
        remote_gate.set_relay(Some(rt));

        let ext: Arc<dyn HttpExtension> = Arc::new(WebQuotaRemoteExtension::new(
            Arc::clone(&remote_gate),
            Arc::clone(&auth),
            Arc::clone(&svc),
        ));
        let srv = start_mcp_http_server_with_runtimes(
            0,
            Arc::clone(&svc),
            Arc::clone(&auth),
            1,
            Arc::new(PinkyProxyRuntime::default()),
            Some(ext),
        )
        .await
        .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .get(format!(
                "http://{}/webquota/remote-valid-key-abc/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["data"][0]["context_length"], 1_000_000);
        assert_eq!(
            seen.auth.lock().unwrap().as_deref(),
            Some("Bearer gw-upstream-secret-999")
        );

        // Hot-swap remote key invalidates old key immediately
        remote_gate.set_key("remote-valid-key-rotated".into());
        let old_resp = client
            .get(format!(
                "http://{}/webquota/remote-valid-key-abc/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(old_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Logs must never contain the raw remote key
        for line in lv.recent_logs() {
            assert!(!line.contains("remote-valid-key-abc"));
            assert!(!line.contains("remote-valid-key-rotated"));
        }

        let new_resp = client
            .get(format!(
                "http://{}/webquota/remote-valid-key-rotated/v1/models",
                srv.bound_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(new_resp.status(), reqwest::StatusCode::OK);

        srv.shutdown().await;
        up_task.abort();
    }
}
