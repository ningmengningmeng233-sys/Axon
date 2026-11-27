use lingoball_v2_lib::log_vault::{redact_str, ActivityEvent, ActivityStatus, LogVault};

#[test]
fn redact_covers_all_token_env_query_header_and_jwt_patterns() {
    let input = concat!(
        "url=https://demo.trycloudflare.com/mcp/AbCdEfGhIjKlMnOpQrStUvWxYz ",
        "Authorization: Bearer hdr_bearer_secret_999 ",
        "Authorization: Basic dXNlcjpwYXNzd29yZA== ",
        "Authorization: Token tok_header_secret_111 ",
        "Bearer standalone_bearer_secret_222 ",
        "authtoken=ngrok_auth_secret_333 ",
        "--token cli_long_token_444 -t cli_short_token_555 ",
        "TUNNEL_TOKEN=env_tunnel_666 NGROK_AUTHTOKEN=env_ngrok_777 ",
        "CF_TUNNEL_TOKEN=env_cf_888 MCP_TOKEN=env_mcp_999 ",
        "API_KEY=env_api_000 SECRET=env_sec_111 ",
        "https://example.com/cb?token=q_tok_222&access_token=q_acc_333&auth=q_auth_444&key=q_key_555 ",
        "cf_1234567890abcdef ngrok_1234567890abcdef tok_1234567890abcdef ",
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature_part_xyz"
    );

    let out1 = LogVault::redact(input);
    let out2 = redact_str(input);
    assert_eq!(out1, out2);

    for secret in [
        "AbCdEfGhIjKlMnOpQrStUvWxYz",
        "hdr_bearer_secret_999",
        "dXNlcjpwYXNzd29yZA==",
        "tok_header_secret_111",
        "standalone_bearer_secret_222",
        "ngrok_auth_secret_333",
        "cli_long_token_444",
        "cli_short_token_555",
        "env_tunnel_666",
        "env_ngrok_777",
        "env_cf_888",
        "env_mcp_999",
        "env_api_000",
        "env_sec_111",
        "q_tok_222",
        "q_acc_333",
        "q_auth_444",
        "q_key_555",
        "cf_1234567890abcdef",
        "ngrok_1234567890abcdef",
        "tok_1234567890abcdef",
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
        "signature_part_xyz",
    ] {
        assert!(!out1.contains(secret), "leaked secret: {}", secret);
    }
    assert!(out1.contains("/mcp/[REDACTED]"));
    assert!(out1.contains("[REDACTED_JWT]"));
}

#[test]
fn emit_log_and_push_activity_redact_disk_and_isolate_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let vault = LogVault::new_with_max_bytes(dir.path(), 3, 256).unwrap();

    for i in 0..6 {
        vault.emit_log(
            "WARN",
            "tunnel",
            &format!("line {} TUNNEL_TOKEN=secret_tok_{} ?token=qs_{}", i, i, i),
        );
    }

    let disk_cur = std::fs::read_to_string(dir.path().join("lingoball.log")).unwrap();
    let disk_rot = std::fs::read_to_string(dir.path().join("lingoball.log.1")).unwrap();
    assert!(!disk_cur.contains("secret_tok_"));
    assert!(!disk_cur.contains("qs_"));
    assert!(!disk_rot.contains("secret_tok_"));
    assert!(!disk_rot.contains("qs_"));
    assert_eq!(vault.recent_logs().len(), 3);

    vault.push_activity(ActivityEvent {
        id: "ev1".into(),
        ts_unix_ms: 100,
        workspace_id: "ws_one".into(),
        tool: "edit_file".into(),
        summary: "wrote /mcp/superSecretPathToken123".into(),
        status: ActivityStatus::Success,
        checkpoint_id: Some("cp_1".into()),
        diff_preview: Some("+API_KEY=my_leaked_key_999".into()),
    });
    vault.push_activity(ActivityEvent {
        id: "ev2".into(),
        ts_unix_ms: 200,
        workspace_id: "ws_two".into(),
        tool: "run_command".into(),
        summary: "ok".into(),
        status: ActivityStatus::Running,
        checkpoint_id: None,
        diff_preview: None,
    });

    let one = vault.list_activities("ws_one");
    assert_eq!(one.len(), 1);
    assert!(!one[0].summary.contains("superSecretPathToken123"));
    assert!(!one[0]
        .diff_preview
        .as_deref()
        .unwrap()
        .contains("my_leaked_key_999"));
    assert_eq!(vault.list_activities("ws_two").len(), 1);
    assert!(vault.list_activities("ws_missing").is_empty());
}

#[test]
fn redact_handles_cli_equals_flags_and_json_quoted_keys_without_corrupting_keys() {
    let cli_cf = LogVault::redact("cloudflared tunnel run --token=raw_equals_cf_secret_111");
    assert!(
        !cli_cf.contains("raw_equals_cf_secret_111"),
        "leaked --token= value in: {}",
        cli_cf
    );

    let cli_short = LogVault::redact("tool -t=raw_short_eq_secret_222");
    assert!(
        !cli_short.contains("raw_short_eq_secret_222"),
        "leaked -t= value in: {}",
        cli_short
    );

    let json_auth = LogVault::redact(r#"{"authtoken": "json_raw_ngrok_secret_333"}"#);
    assert!(
        !json_auth.contains("json_raw_ngrok_secret_333"),
        "leaked json authtoken value in: {}",
        json_auth
    );
    assert!(
        json_auth.contains("\"authtoken\""),
        "json key authtoken was corrupted in: {}",
        json_auth
    );

    let json_ngrok = LogVault::redact(r#"{"ngrok_authtoken": "json_raw_ngrok_secret_444"}"#);
    assert!(
        !json_ngrok.contains("json_raw_ngrok_secret_444"),
        "leaked json ngrok_authtoken value in: {}",
        json_ngrok
    );
    assert!(
        json_ngrok.contains("\"ngrok_authtoken\""),
        "json key ngrok_authtoken was corrupted in: {}",
        json_ngrok
    );

    let json_multi =
        LogVault::redact(r#"{"cloudflare_token": "cf_raw_val_555", "api_key": "key_raw_val_666"}"#);
    assert!(
        !json_multi.contains("cf_raw_val_555"),
        "leaked cloudflare_token value in: {}",
        json_multi
    );
    assert!(
        !json_multi.contains("key_raw_val_666"),
        "leaked api_key value in: {}",
        json_multi
    );
    assert!(
        json_multi.contains("\"cloudflare_token\""),
        "json key cloudflare_token was corrupted in: {}",
        json_multi
    );
    assert!(
        json_multi.contains("\"api_key\""),
        "json key api_key was corrupted in: {}",
        json_multi
    );
}
