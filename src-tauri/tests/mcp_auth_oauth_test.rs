use axon_desktop_lib::mcp::auth::*;

#[tokio::test]
async fn auth_constant_time_cors_split_and_oauth_two_factor_window() {
    let ctx = AuthContext::new_for_test("tok_test_placeholder_000000001122");
    assert!(
        ctx.verify_bearer_or_path(Some("tok_test_placeholder_000000001122"), None)
            .authorized
    );
    assert!(!ctx.verify_bearer_or_path(Some("wrong_token"), None).authorized);

    // Localhost evil origin must be rejected (DNS Rebinding protection)
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("127.0.0.1:3927"),
            Some("https://evil.example"),
            false,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));
    // Userinfo @, bracket suffix, invalid port, query/fragment/path spoofing must be rejected
    for spoof_origin in [
        "http://127.0.0.1:80@evil.com",
        "http://localhost:3927@evil.com",
        "http://[::1]:3927@evil.com",
        "http://[::1]evil.com",
        "http://127.0.0.1:99999",
        "http://127.0.0.1?@evil.com",
        "http://127.0.0.1#@evil.com",
        "http://127.0.0.1/evil",
    ] {
        assert!(
            matches!(
                ctx.check_host_and_cors(Some("127.0.0.1:3927"), Some(spoof_origin), false, true),
                CorsDecision::RejectDnsRebinding(_)
            ),
            "spoofed origin must be rejected: {}",
            spoof_origin
        );
    }
    for spoof_host in [
        "127.0.0.1:80@evil.com",
        "localhost:3927@evil.com",
        "[::1]:3927@evil.com",
        "[::1]evil.com",
        "127.0.0.1:80:90",
    ] {
        assert!(
            matches!(
                ctx.check_host_and_cors(Some(spoof_host), None, false, true),
                CorsDecision::RejectDnsRebinding(_)
            ),
            "spoofed host must be rejected: {}",
            spoof_host
        );
    }
    for valid_origin in [
        "http://127.0.0.1:3927",
        "http://[::1]:3927",
        "tauri://localhost",
    ] {
        assert_eq!(
            ctx.check_host_and_cors(Some("127.0.0.1:3927"), Some(valid_origin), false, true),
            CorsDecision::AllowLocal,
            "valid local origin should be allowed: {}",
            valid_origin
        );
    }
    // Un-tunneled forwarded headers must NEVER bypass loopback Origin/Host checks (P0-3)
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("demo.ngrok-free.app"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("127.0.0.1:3927"),
            Some("https://evil.com"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));
    assert!(matches!(
        ctx.check_host_and_cors(None, None, false, true),
        CorsDecision::RejectDnsRebinding(_)
    ));

    // TunnelKind::None loopback URL must normalize to None
    ctx.set_allowed_tunnel_host(Some("http://127.0.0.1:3927"));
    assert!(!ctx.has_active_tunnel());

    // Tunnel-forwarded authenticated web AI origin allowed ONLY when active tunnel matches Host
    ctx.set_allowed_tunnel_host(Some("https://demo.ngrok-free.app"));
    assert!(ctx.has_active_tunnel());
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("Demo.Ngrok-Free.app"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::AllowTunnelCors
    ));
    // Even with active tunnel: evil Host, localhost+evil Origin, and Origin: null must be rejected
    assert!(matches!(
        ctx.check_host_and_cors(Some("evil.com"), Some("https://claude.ai"), true, true),
        CorsDecision::RejectDnsRebinding(_)
    ));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("127.0.0.1:3927"),
            Some("https://evil.com"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("demo.ngrok-free.app"),
            Some("null"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));

    // Non-443 tunnel port must match strictly
    ctx.set_allowed_tunnel_host(Some("https://box.tail1234.ts.net:8443"));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("box.tail1234.ts.net:8443"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::AllowTunnelCors
    ));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("box.tail1234.ts.net:9999"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("box.tail1234.ts.net"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));

    // Clearing tunnel revokes old tunnel host immediately
    ctx.set_allowed_tunnel_host(None);
    assert!(matches!(
        ctx.check_host_and_cors(
            Some("box.tail1234.ts.net:8443"),
            Some("https://claude.ai"),
            true,
            true
        ),
        CorsDecision::RejectDnsRebinding(_)
    ));

    // OAuth redirect_uri validation
    assert!(is_valid_oauth_redirect_uri("https://claude.ai/api/mcp/auth_callback"));
    assert!(is_valid_oauth_redirect_uri("http://127.0.0.1:54321/callback"));
    assert!(is_valid_oauth_redirect_uri("http://[::1]:8080/cb"));
    assert!(!is_valid_oauth_redirect_uri("javascript:alert(1)"));
    assert!(!is_valid_oauth_redirect_uri("http://evil.example/cb"));
    assert!(!is_valid_oauth_redirect_uri("https://evil.example/cb#frag"));
    assert!(!is_valid_oauth_redirect_uri("https://127.0.0.1@evil.example/cb"));

    // OAuth window closed by default; wrong PIN rejected; valid PIN + desktop confirm issues and closes window
    assert!(!ctx.oauth().is_window_open());
    assert!(matches!(
        ctx.oauth()
            .submit_authorize("000000", "web", false, || async { true })
            .await,
        Err(OAuthError::WindowClosed)
    ));
    let pin = ctx.oauth().start_pairing_window(300);
    assert!(ctx.oauth().is_window_open());
    let wrong = ctx
        .oauth()
        .submit_authorize("999999", "web", false, || async { true })
        .await;
    assert!(matches!(wrong, Err(OAuthError::InvalidPin)));
    let issued = ctx
        .oauth()
        .submit_authorize(&pin, "claude-web", true, || async { true })
        .await
        .unwrap();
    assert!(issued.read_only);
    assert!(!ctx.oauth().is_window_open());
    assert!(
        ctx.verify_bearer_or_path(None, Some(&format!("Bearer {}", issued.access_token)))
            .read_only_scope
    );
    assert!(ctx.oauth().revoke_client(&issued.client_id));
    assert!(
        !ctx.verify_bearer_or_path(None, Some(&format!("Bearer {}", issued.access_token)))
            .authorized
    );
}
