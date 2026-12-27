use super::*;
use super::ssrf_guard::resolve_safe_host;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validate_plan_probe_url_enforces_strict_ssrf_guardrails() {
        let allowed = [
            "https://api.siliconflow.cn/v1/user/info",
            "https://amr-api.open-design.ai/api/v1/workspaces/ws_demo/billing/snapshot",
            "https://1.1.1.1/status",
            "http://127.0.0.1:8788/api/usage",
            "https://127.0.0.1:8443/api/usage",
            "http://localhost:3000/v1/credits",
            "https://localhost/v1/credits",
        ];
        for url in allowed {
            assert!(
                validate_plan_probe_url(url).is_ok(),
                "expected allowed URL: {}",
                url
            );
        }

        let blocked = [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://example.com/quota",
            "javascript:alert(1)",
            "http://api.example.com/v1/credits",
            "https://user:pass@api.example.com/v1/credits",
            "https://169.254.169.254/latest/meta-data/",
            "http://169.254.169.254/latest/meta-data/",
            "https://10.0.0.1/api",
            "https://172.16.0.5/api",
            "https://192.168.1.1/api",
            "https://100.64.0.1/api",
            "https://0.0.0.0/api",
            "http://127.0.0.2:8080/api",
            "http://[::1]:8080/api",
            "https://[::1]/api",
            "https://[fc00::1]/api",
            "https://[fe80::1]/api",
            "https://[2002:0a00:0001::1]/api",
            "https://[2001:0000:4136:e378::1]/api",
            "https://[::ffff:169.254.169.254]/api",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://printer.local/api",
            "https://service.internal/api",
            "https://sub.localhost/api",
            "https://intranet/api",
            "https://api.example.com/a\r\nb",
        ];
        for url in blocked {
            assert!(
                validate_plan_probe_url(url).is_err(),
                "expected blocked URL: {}",
                url
            );
        }
    }

    #[test]
    fn parse_curl_handles_bash_and_cmd_devtools_formats_and_isolates_secrets() {
        // 1. Chrome DevTools Copy as cURL (bash) with Cookie + noise headers
        let bash_curl = r#"curl 'https://amr-api.open-design.ai/api/v1/workspaces/ws_demo_01/billing/snapshot' \
  -H 'accept: */*' \
  -H 'accept-language: zh-CN,zh;q=0.9' \
  -H 'sec-ch-ua: "Chromium";v="130"' \
  -H 'sec-fetch-mode: cors' \
  -H 'user-agent: Mozilla/5.0' \
  -H 'x-workspace-id: ws_demo_01' \
  -b 'od_session=secret_cookie_val_9911; theme=dark' \
  --compressed"#;
        let d1 = parse_curl_to_plan_draft(bash_curl).expect("bash curl");
        assert_eq!(
            d1.endpoint_url,
            "https://amr-api.open-design.ai/api/v1/workspaces/ws_demo_01/billing/snapshot"
        );
        assert_eq!(d1.http_method, "GET");
        assert_eq!(d1.auth_kind, "cookie");
        assert_eq!(d1.auth_header, None);
        assert_eq!(
            d1.secret.as_deref(),
            Some("od_session=secret_cookie_val_9911; theme=dark")
        );
        assert_eq!(d1.extra_headers.get("x-workspace-id").map(String::as_str), Some("ws_demo_01"));
        assert!(!d1.extra_headers.contains_key("accept"));
        assert!(!d1.extra_headers.contains_key("user-agent"));
        assert!(!d1.extra_headers.contains_key("cookie"));
        // Debug redacts secret
        let dbg = format!("{:?}", d1);
        assert!(!dbg.contains("secret_cookie_val_9911"));
        assert!(dbg.contains("[REDACTED]"));

        // 2. Chrome DevTools Copy as cURL (cmd) with Bearer + JSON POST body
        let cmd_curl = concat!(
            "curl ^\"https://api.example.com/v1/quota/query^\" ^\r\n",
            "  -H ^\"authorization: Bearer sk-cmd-secret-778899^\" ^\r\n",
            "  -H ^\"x-token: should_not_leak_x_token^\" ^\r\n",
            "  -H ^\"token: should_not_leak_token^\" ^\r\n",
            "  -H ^\"content-type: application/json^\" ^\r\n",
            "  -H ^\"x-tenant: team-alpha^\" ^\r\n",
            "  -b ^\"sid=should_not_leak_to_extra^\" ^\r\n",
            "  --data-raw ^\"^{^\\^\"scope^\\^\":^\\^\"month^\\^\"^}^\" ^\r\n",
            "  --compressed"
        );
        let d2 = parse_curl_to_plan_draft(cmd_curl).expect("cmd curl");
        assert_eq!(d2.endpoint_url, "https://api.example.com/v1/quota/query");
        assert_eq!(d2.http_method, "POST");
        assert_eq!(d2.auth_kind, "bearer");
        assert_eq!(d2.secret.as_deref(), Some("sk-cmd-secret-778899"));
        assert_eq!(d2.request_body.as_deref(), Some(r#"{"scope":"month"}"#));
        assert_eq!(d2.extra_headers.get("x-tenant").map(String::as_str), Some("team-alpha"));
        assert!(!d2.extra_headers.contains_key("authorization"));
        assert!(!d2.extra_headers.contains_key("cookie"));
        assert!(!d2.extra_headers.contains_key("x-token"));
        assert!(!d2.extra_headers.contains_key("token"));

        // 3. Custom X-API-Key header
        let hdr_curl = r#"curl -X GET "https://api.example.com/billing" -H "X-API-Key: my_custom_key_42""#;
        let d3 = parse_curl_to_plan_draft(hdr_curl).expect("custom header curl");
        assert_eq!(d3.auth_kind, "header");
        assert_eq!(d3.auth_header.as_deref(), Some("X-API-Key"));
        assert_eq!(d3.secret.as_deref(), Some("my_custom_key_42"));
        assert!(d3.extra_headers.is_empty());

        // 4. SSRF blocked inside cURL
        assert!(parse_curl_to_plan_draft("curl http://169.254.169.254/latest/meta-data/").is_err());
    }

    #[test]
    fn extract_json_path_supports_dot_array_bracket_and_pointer_syntax() {
        let sample = serde_json::json!({
            "plan": { "tier": "plus" },
            "designPlanWindows": [
                { "kind": "7d", "remainingCredits": "15000", "limitCredits": "200000" },
                { "kind": "5h", "remainingCredits": "0", "limitCredits": "50000" }
            ],
            "apiWallet": { "balanceUsd": "6.7478" }
        });
        assert_eq!(
            extract_json_path(&sample, "plan.tier").and_then(Value::as_str),
            Some("plus")
        );
        assert_eq!(
            extract_json_path(&sample, "designPlanWindows.0.remainingCredits").and_then(Value::as_str),
            Some("15000")
        );
        assert_eq!(
            extract_json_path(&sample, "designPlanWindows[1].limitCredits").and_then(Value::as_str),
            Some("50000")
        );
        assert_eq!(
            extract_json_path(&sample, "/designPlanWindows/0/kind").and_then(Value::as_str),
            Some("7d")
        );
        assert_eq!(
            extract_json_path(&sample, "$.apiWallet.balanceUsd").and_then(Value::as_str),
            Some("6.7478")
        );
        assert!(extract_json_path(&sample, "designPlanWindows.9.kind").is_none());
        assert!(extract_json_path(&sample, "").is_none());
    }

    #[test]
    fn parse_opendesign_billing_snapshot_extracts_tier_windows_and_wallet() {
        let body = serde_json::json!({
            "plan": {
                "tier": "plus",
                "interval": "year",
                "currentPeriodEnd": "2027-01-01T00:00:00Z"
            },
            "designPlanWindows": [
                {
                    "kind": "7d",
                    "windowStart": "2026-12-20T00:00:00Z",
                    "resetsAt": "2026-12-27T00:00:00Z",
                    "remainingCredits": "0",
                    "limitCredits": "200000"
                },
                {
                    "kind": "5h",
                    "windowStart": "2026-12-26T00:00:00Z",
                    "resetsAt": "2026-12-26T05:00:00Z",
                    "remainingCredits": "25000",
                    "limitCredits": "50000"
                }
            ],
            "apiWallet": {
                "balanceUsd": "6.7478",
                "memberGrantBalanceUsd": "2.00"
            }
        });
        let st = parse_opendesign_billing_snapshot(
            "plan-opendesign",
            "OpenDesign Cloud",
            "custom_plan",
            &body,
        )
        .expect("opendesign parsed");
        assert_eq!(st.status, "ok");
        assert_eq!(st.plan_label.as_deref(), Some("Plus"));
        assert_eq!(st.billing_mode, "subscription");
        assert_eq!(st.native_balance, Some(6.7478));
        assert_eq!(st.native_currency.as_deref(), Some("USD"));
        assert_eq!(st.windows.len(), 3);
        assert_eq!(st.windows[0].label, "7天窗口");
        assert_eq!(st.windows[0].used_percent, 100.0);
        assert!(st.windows[0].reset_at_unix.is_some());
        assert_eq!(st.windows[1].label, "5h 窗口");
        assert_eq!(st.windows[1].used_percent, 50.0);
        assert_eq!(st.windows[2].label, "API 钱包");
        assert_eq!(st.windows[2].balance_text.as_deref(), Some("$6.75"));
    }

    #[test]
    fn auto_detect_json_fields_recommends_paths_and_redacts_sensitive_keys() {
        let unknown = serde_json::json!({
            "account": {
                "tier": "pro",
                "api_key": "sk-super-secret-value-12345",
                "email": "user@example.com"
            },
            "quota": {
                "remaining_credits": 1200,
                "limit_credits": 5000,
                "used_credits": 3800,
                "reset_at": "2026-12-31T23:59:59Z"
            }
        });
        let detected = auto_detect_json_fields(&unknown);
        assert_eq!(detected.plan_name_path.as_deref(), Some("account.tier"));
        assert_eq!(detected.remaining_path.as_deref(), Some("quota.remaining_credits"));
        assert_eq!(detected.total_path.as_deref(), Some("quota.limit_credits"));
        assert_eq!(detected.used_path.as_deref(), Some("quota.used_credits"));
        assert_eq!(detected.reset_at_path.as_deref(), Some("quota.reset_at"));
        assert_eq!(detected.unit, "credits");

        for prev in &detected.field_previews {
            assert!(!prev.sample.contains("sk-super-secret-value-12345"));
            assert!(!prev.sample.contains("user@example.com"));
        }
        let raw_prev = build_redacted_json_preview(&unknown, Some("sk-super-secret-value-12345"));
        assert!(!raw_prev.contains("sk-super-secret-value-12345"));
        assert!(!raw_prev.contains("user@example.com"));
    }

    #[tokio::test]
    async fn probe_protocols_and_redirect_ssrf_guard_work_end_to_end() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, extra_hdr, body) = if path == "/v1/user/info" {
                        (
                            "200 OK",
                            "",
                            r#"{"code":20000,"status":true,"data":{"balance":"12.50","chargeBalance":"30.00","totalBalance":"42.50","role":"normal"}}"#,
                        )
                    } else if path == "/api/v1/workspaces/ws_demo/billing/snapshot" {
                        (
                            "200 OK",
                            "",
                            r#"{"plan":{"tier":"pro"},"designPlanWindows":[{"kind":"7d","remainingCredits":"500","limitCredits":"1000","resetsAt":"2026-12-30T00:00:00Z"}],"apiWallet":{"balanceUsd":"8.50"}}"#,
                        )
                    } else if path == "/v1/dashboard/billing/subscription" {
                        (
                            "200 OK",
                            "",
                            r#"{"hard_limit_usd":100.0,"plan":{"title":"Pay-as-you-go"}}"#,
                        )
                    } else if path.starts_with("/v1/dashboard/billing/usage") {
                        ("200 OK", "", r#"{"total_usage":2550.0}"#)
                    } else if path == "/custom/json-plan" {
                        (
                            "200 OK",
                            "",
                            r#"{"meta":{"tier":"Team"},"stats":{"rem":250000,"tot":1000000,"reset":"2026-12-29T12:00:00Z"}}"#,
                        )
                    } else if path == "/redirect-evil" {
                        (
                            "302 Found",
                            "Location: http://169.254.169.254/latest/meta-data/\r\n",
                            "",
                        )
                    } else {
                        ("404 Not Found", "", r#"{"error":"not found"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let cli = build_safe_plan_http_client(None, Duration::from_secs(2), Duration::from_secs(5))
            .expect("safe cli");
        let short_cli =
            build_safe_plan_http_client(None, Duration::from_secs(2), Duration::from_secs(3))
                .expect("safe short cli");
        let base = format!("http://{}", addr);

        // 1. SiliconFlow probe
        let sf = probe_siliconflow_with_key(
            &cli,
            "plan-sf",
            "SiliconFlow",
            "custom_plan".into(),
            "sk-sf-demo",
            Some(&base),
        )
        .await;
        assert_eq!(sf.status, "ok", "sf: {:?}", sf);
        assert_eq!(sf.native_balance, Some(42.5));
        assert_eq!(sf.native_currency.as_deref(), Some("CNY"));

        // 2. OpenDesign via auto mode
        let od_plan = CustomApiPlanConfig {
            id: "plan-od".into(),
            label: "OpenDesign".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/api/v1/workspaces/ws_demo/billing/snapshot", base),
            auth_kind: "cookie".into(),
            ..Default::default()
        };
        let od_res = probe_custom_api_plan(&cli, &short_cli, &od_plan, Some("sid=demo123")).await;
        assert_eq!(od_res.status, "ok", "od: {:?}", od_res);
        assert_eq!(od_res.plan_label.as_deref(), Some("Pro"));
        assert_eq!(od_res.native_balance, Some(8.5));

        // 3. OpenAI Billing via base URL auto discovery
        let oai_plan = CustomApiPlanConfig {
            id: "plan-oai".into(),
            label: "OpenAI Compat".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/v1", base),
            auth_kind: "bearer".into(),
            ..Default::default()
        };
        let oai_res = probe_custom_api_plan(&cli, &short_cli, &oai_plan, Some("sk-oai-demo")).await;
        assert_eq!(oai_res.status, "ok", "oai: {:?}", oai_res);
        assert_eq!(oai_res.native_balance, Some(74.5));
        assert_eq!(oai_res.native_currency.as_deref(), Some("USD"));

        // 4. Custom JSON path mode with scale_divisor
        let json_plan = CustomApiPlanConfig {
            id: "plan-custom".into(),
            label: "My Plan".into(),
            mode: "json".into(),
            endpoint_url: format!("{}/custom/json-plan", base),
            auth_kind: "none".into(),
            plan_name_path: Some("meta.tier".into()),
            remaining_path: Some("stats.rem".into()),
            total_path: Some("stats.tot".into()),
            reset_at_path: Some("stats.reset".into()),
            window_label: Some("月度池".into()),
            unit: "usd".into(),
            scale_divisor: Some(10_000.0),
            ..Default::default()
        };
        let json_res = probe_custom_api_plan(&cli, &short_cli, &json_plan, None).await;
        assert_eq!(json_res.status, "ok", "json: {:?}", json_res);
        assert_eq!(json_res.plan_label.as_deref(), Some("Team"));
        assert_eq!(json_res.native_balance, Some(25.0));
        assert_eq!(json_res.windows[0].label, "月度池");
        assert_eq!(json_res.windows[0].used_percent, 75.0);

        // 5. Browser push mode returns waiting status without network call
        let push_plan = CustomApiPlanConfig {
            id: "webplan-console".into(),
            label: "Console Plan".into(),
            mode: "browser_push".into(),
            endpoint_url: "https://console.example.com/billing".into(),
            ..Default::default()
        };
        let push_res = probe_custom_api_plan(&cli, &short_cli, &push_plan, None).await;
        assert_eq!(push_res.status, "unavailable");
        assert_eq!(push_res.credential_source, "browser_push");
        assert!(push_res.unavailable_reason.is_some());

        // 6. Cross-host SSRF redirect must be blocked
        let redir_plan = CustomApiPlanConfig {
            id: "plan-evil".into(),
            label: "Evil".into(),
            mode: "auto".into(),
            endpoint_url: format!("{}/redirect-evil", base),
            auth_kind: "none".into(),
            ..Default::default()
        };
        let redir_res = probe_custom_api_plan(&cli, &short_cli, &redir_plan, None).await;
        assert_eq!(redir_res.status, "error");

        // 7. test_custom_api_plan_probe with cURL returns redacted preview without secret
        let curl = format!(
            "curl '{}/api/v1/workspaces/ws_demo/billing/snapshot' -b 'session=my_very_secret_cookie_999'",
            base
        );
        let test_res = test_custom_api_plan_probe(
            &CustomApiPlanConfig::default(),
            None,
            Some(&curl),
            &ProxyMode::Direct,
        )
        .await;
        assert!(test_res.ok, "test_res: {:?}", test_res);
        assert!(test_res.parsed_draft.as_ref().is_some_and(|d| d.has_secret));
        assert!(test_res.detected_fields.is_some());
        let serialized = serde_json::to_string(&test_res).unwrap();
        assert!(!serialized.contains("my_very_secret_cookie_999"));

        srv.abort();
    }

    #[tokio::test]
    async fn safe_dns_resolver_fails_closed_on_private_and_unresolvable_hosts() {
        let loc = resolve_safe_host("localhost", None).await.expect("localhost");
        assert_eq!(loc, vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]);

        let lo_ip = resolve_safe_host("127.0.0.1", None).await.expect("127.0.0.1");
        assert_eq!(lo_ip, vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]);

        let pub_ip = resolve_safe_host("1.1.1.1", None).await.expect("public ip");
        assert_eq!(pub_ip, vec![SocketAddr::from((Ipv4Addr::new(1, 1, 1, 1), 0))]);

        for blocked in [
            "169.254.169.254",
            "10.0.0.1",
            "192.168.1.1",
            "2002:0a00:0001::1",
            "2001:0000:4136:e378::1",
            "::1",
            "nonexistent.invalid",
        ] {
            assert!(
                resolve_safe_host(blocked, None).await.is_err(),
                "expected DNS resolver to fail closed on {}",
                blocked
            );
        }
    }

    #[test]
    fn derive_console_url_from_endpoint_maps_official_and_collapses_api_paths() {
        assert_eq!(
            derive_console_url_from_endpoint("https://api.siliconflow.cn/v1/user/info").as_deref(),
            Some("https://cloud.siliconflow.cn/account/ak")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://open-design.ai/api/v1/workspaces/ws1/billing/snapshot").as_deref(),
            Some("https://open-design.ai/cloud/dashboard")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://relay.example.com/v1/user/info?token=secret").as_deref(),
            Some("https://relay.example.com/")
        );
        assert_eq!(
            derive_console_url_from_endpoint("https://console.example.com/billing?tab=plan&api_key=leak").as_deref(),
            Some("https://console.example.com/billing?tab=plan")
        );
        assert_eq!(
            derive_console_url_from_endpoint("javascript:alert(1)"),
            None
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("deepseek").as_deref(),
            Some("https://platform.deepseek.com/usage")
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("claude").as_deref(),
            Some("https://claude.ai/settings/usage")
        );
        assert_eq!(
            crate::monitor::limits::default_console_url_for("codex").as_deref(),
            Some("https://chatgpt.com/codex/settings/usage")
        );
    }

    #[tokio::test]
    async fn r5_manual_test_entry_enforces_four_proxy_modes_post_no_retry_and_discovery_distinction() {
        use crate::infra::http::{ProxyConfigError, ScopedTestDnsOverride};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Proxy server behavior selector:
        // 0 = 200 valid SiliconFlow JSON
        // 1 = 502 Bad Gateway
        // 2 = 200 malformed JSON `{broken`
        // 3 = 302 cross-host SSRF redirect
        // 4 = drop body mid-stream (Content-Length mismatch)
        // 5 = stall > 4.5s (ambiguous timeout)
        // 6 = 404 Not Found (for base-URL multi-endpoint discovery test)
        let proxy_behavior = Arc::new(AtomicUsize::new(0));
        let wire_hits: Arc<std::sync::Mutex<Vec<(String, String, String)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct_addr = direct_listener.local_addr().unwrap();

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_proxy_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let hits_px = Arc::clone(&wire_hits);
        let beh_px = Arc::clone(&proxy_behavior);
        let px_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = proxy_listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hits_px);
                let beh = beh_px.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    hits.lock().unwrap().push(("proxy".into(), method, uri));

                    match beh {
                        0 => {
                            let body = r#"{"code":20000,"status":true,"data":{"totalBalance":"66.00"}}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        1 => {
                            let body = r#"{"error":"bad gateway"}"#;
                            let resp = format!(
                                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        2 => {
                            let body = "{malformed_json";
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        3 => {
                            let resp = "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        4 => {
                            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{\"partial\":";
                            let _ = sock.write_all(resp.as_bytes()).await;
                            drop(sock);
                        }
                        5 => {
                            tokio::time::sleep(Duration::from_secs(11)).await;
                        }
                        _ => {
                            let body = r#"{"error":"not found"}"#;
                            let resp = format!(
                                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                    }
                });
            }
        });

        let hits_dir = Arc::clone(&wire_hits);
        let dir_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = direct_listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hits_dir);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let uri = parts.next().unwrap_or("").to_string();
                    hits.lock().unwrap().push(("direct".into(), method, uri));

                    let body = r#"{"code":20000,"status":true,"data":{"totalBalance":"99.00"}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let ext_host = format!("r5-manual-{}.example.test", direct_addr.port());
        let _dns_guard = ScopedTestDnsOverride::register(&ext_host, direct_addr);

        let count_routes = || -> (usize, usize) {
            let g = wire_hits.lock().unwrap();
            let px = g.iter().filter(|(r, _, _)| r == "proxy").count();
            let dir = g.iter().filter(|(r, _, _)| r == "direct").count();
            (px, dir)
        };

        let get_plan = CustomApiPlanConfig {
            id: "plan-r5-manual-get".into(),
            label: "R5 Manual GET".into(),
            mode: "auto".into(),
            endpoint_url: format!("http://{}:{}/v1/user/info", ext_host, direct_addr.port()),
            http_method: "GET".into(),
            auth_kind: "bearer".into(),
            enabled: true,
            ..Default::default()
        };
        let post_plan = CustomApiPlanConfig {
            id: "plan-r5-manual-post".into(),
            label: "R5 Manual POST".into(),
            mode: "auto".into(),
            endpoint_url: format!("http://{}:{}/v1/quota/query", ext_host, direct_addr.port()),
            http_method: "POST".into(),
            request_body: Some(r#"{"scope":"month"}"#.into()),
            auth_kind: "bearer".into(),
            enabled: true,
            ..Default::default()
        };

        // 1. Direct -> proxy=0, direct=1
        wire_hits.lock().unwrap().clear();
        let r_direct = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::DirectOnly,
        )
        .await;
        assert!(r_direct.ok);
        assert_eq!(r_direct.status.native_balance, Some(99.0));
        assert_eq!(count_routes(), (0, 1));

        // 2. Custom invalid -> proxy=0, direct=0
        wire_hits.lock().unwrap().clear();
        let r_bad_custom = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::BlockedExternal(ProxyConfigError::InvalidCustomProxy("bad".into())),
        )
        .await;
        assert!(!r_bad_custom.ok);
        assert_eq!(count_routes(), (0, 0));

        // 3. Custom dead proxy (ProxyStrict) -> proxy=0, direct=0 (NEVER falls back to direct!)
        wire_hits.lock().unwrap().clear();
        let r_dead_strict = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &ProbeProxyPlan::ProxyStrict {
                proxy_url: format!("http://{}", dead_proxy_addr),
            },
        )
        .await;
        assert!(!r_dead_strict.ok);
        assert_eq!(count_routes(), (0, 0));

        // 4. System missing proxy -> external blocked (0, 0), loopback exception still succeeds (0, 1)!
        wire_hits.lock().unwrap().clear();
        let sys_missing = ProbeProxyPlan::BlockedExternal(ProxyConfigError::SystemProxyNotConfigured);
        let r_sys_ext = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &sys_missing,
        )
        .await;
        assert!(!r_sys_ext.ok);
        assert_eq!(count_routes(), (0, 0));

        let mut loopback_plan = get_plan.clone();
        loopback_plan.endpoint_url = format!("http://127.0.0.1:{}/v1/user/info", direct_addr.port());
        let r_sys_lo = test_custom_api_plan_probe_with_proxy_plan(
            &loopback_plan,
            Some("sk-r5"),
            None,
            &sys_missing,
        )
        .await;
        assert!(r_sys_lo.ok);
        assert_eq!(count_routes(), (0, 1));

        // 5. Auto with dead proxy (pre-send connect error): GET allows 1 restricted direct retry; POST has 0 direct retries!
        let auto_dead = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", dead_proxy_addr),
        };
        wire_hits.lock().unwrap().clear();
        let r_auto_get = test_custom_api_plan_probe_with_proxy_plan(
            &get_plan,
            Some("sk-r5"),
            None,
            &auto_dead,
        )
        .await;
        assert!(r_auto_get.ok);
        assert_eq!(r_auto_get.status.native_balance, Some(99.0));
        assert_eq!(count_routes(), (0, 1));

        wire_hits.lock().unwrap().clear();
        let r_auto_post = test_custom_api_plan_probe_with_proxy_plan(
            &post_plan,
            Some("sk-r5"),
            None,
            &auto_dead,
        )
        .await;
        assert!(!r_auto_post.ok);
        assert_eq!(count_routes(), (0, 0), "POST must NEVER auto-retry on direct route");

        // 6. Auto with live proxy failing on HTTP 502 / bad JSON / SSRF redirect / dropped body / timeout -> direct=0!
        let auto_live = ProbeProxyPlan::ProxyWithRestrictedAutoFallback {
            proxy_url: format!("http://{}", proxy_addr),
        };
        for beh in [1usize, 2, 3, 4, 5] {
            proxy_behavior.store(beh, Ordering::SeqCst);
            wire_hits.lock().unwrap().clear();
            let res = test_custom_api_plan_probe_with_proxy_plan(
                &get_plan,
                Some("sk-r5"),
                None,
                &auto_live,
            )
            .await;
            assert!(!res.ok, "behavior {} expected error", beh);
            let (px_c, dir_c) = count_routes();
            assert_eq!(px_c, 1, "behavior {} expected 1 proxy hit", beh);
            assert_eq!(dir_c, 0, "behavior {} must NOT trigger direct fallback", beh);
        }

        // 7. Auto base-URL multi-endpoint discovery with live proxy returning 404 -> probes multiple discovery paths via proxy, direct=0!
        proxy_behavior.store(6, Ordering::SeqCst);
        wire_hits.lock().unwrap().clear();
        let mut base_disc_plan = get_plan.clone();
        base_disc_plan.endpoint_url = format!("http://{}:{}/v1", ext_host, direct_addr.port());
        let r_disc = test_custom_api_plan_probe_with_proxy_plan(
            &base_disc_plan,
            Some("sk-r5"),
            None,
            &auto_live,
        )
        .await;
        assert!(!r_disc.ok);
        let (px_disc, dir_disc) = count_routes();
        assert!(px_disc >= 2, "expected multiple discovery endpoints queried via proxy, got {}", px_disc);
        assert_eq!(dir_disc, 0, "multi-endpoint 404 discovery must NEVER replay on direct route");

        px_srv.abort();
        dir_srv.abort();
    }
