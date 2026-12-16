use base64::Engine as _;
use lingoball_v2_lib::config::compute_workspace_id;
use lingoball_v2_lib::fs_ops::jobs::JobManager;
use lingoball_v2_lib::log_vault::LogVault;
use lingoball_v2_lib::mcp::auth::AuthContext;
use lingoball_v2_lib::mcp::server::{start_mcp_http_server_with_runtimes, PinkyProxyRuntime};
use lingoball_v2_lib::mcp::tools::{LingoMcpService, McpToolsPolicy};
use lingoball_v2_lib::platform::default_driver;
use lingoball_v2_lib::security::approval::ApprovalGate;
use lingoball_v2_lib::security::checkpoint::CheckpointStore;
use lingoball_v2_lib::security::cmd_guard::{CmdGuard, RiskLevel};
use lingoball_v2_lib::security::path_guard::PathGuard;
use lingoball_v2_lib::webquota::relay::WebQuotaRemoteGate;
use serde_json::json;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

fn encode_utf16le_b64(s: &str) -> String {
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

async fn call_mcp_tool(
    client: &reqwest::Client,
    mcp_url: &str,
    token: &str,
    id: u64,
    name: &str,
    arguments: serde_json::Value,
) -> String {
    client
        .post(mcp_url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

#[test]
fn recheck_mixed_quotes_and_case_encoded_command_passes() {
    let b64_bidi = encode_utf16le_b64("echo ok\u{202E}txt");
    for blocked in [
        format!("powershell.exe -NoProfile -e\"'c'\" {b64_bidi}"),
        format!("PWSH.EXE -NoProfile -EC {b64_bidi}"),
    ] {
        assert!(
            CmdGuard::validate_command_and_encoded(&blocked).is_err(),
            "mixed quotes / uppercase must be rejected: {blocked}"
        );
    }
}

#[test]
fn recheck_residual_bypass_mixed_inner_quotes_encoded_command() {
    let b64_bidi = encode_utf16le_b64("echo ok\u{202E}txt");
    let cmd = format!("powershell.exe -NoProfile -e\"'N'c\" {b64_bidi}");
    assert!(
        CmdGuard::validate_command_and_encoded(&cmd).is_err(),
        "mixed inner quotes -e\"'N'c\" with U+202E MUST be rejected: {cmd}"
    );
}

#[test]
fn recheck_residual_bypass_nested_quoted_encoded_command() {
    let ws = tempfile::tempdir().unwrap();
    let pg = PathGuard::new(ws.path()).unwrap();

    let b64_bidi = encode_utf16le_b64("echo ok\u{202E}txt");
    let b64_rm = encode_utf16le_b64("Remove-Item -Recurse -Force /");
    let (p1, p2) = b64_bidi.split_at(4);

    for nested in [
        format!(r#"powershell.exe -NoProfile -c "powershell.exe -NoProfile -e'c' {b64_bidi}""#),
        format!(r#"powershell.exe -NoProfile -c "powershell.exe -NoProfile -ec {p1}'{p2}'""#),
    ] {
        assert!(
            CmdGuard::validate_command_and_encoded(&nested).is_err(),
            "nested quoted -EncodedCommand with U+202E MUST be rejected: {nested}"
        );
    }

    let nested_rm = format!(
        r#"powershell.exe -NoProfile -c "powershell.exe -NoProfile -e'c' {b64_rm}""#
    );
    let cls = CmdGuard::classify(&nested_rm, &pg);
    assert_eq!(
        cls.level,
        RiskLevel::Red,
        "nested quoted -EncodedCommand executing destructive delete MUST classify as Red"
    );
    assert!(!cls.allow_session_whitelist);
}

#[test]
fn recheck_residual_bypass_recursive_delete_cmd_on_parent_dir_with_protected_config() {
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join("sub/.vscode")).unwrap();
    fs::write(ws.path().join("sub/.vscode/settings.json"), "{}").unwrap();
    fs::create_dir_all(ws.path().join("sub2/.lingo")).unwrap();
    fs::write(ws.path().join("sub2/.lingo/rules.md"), "rules").unwrap();
    let pg = PathGuard::new(ws.path()).unwrap();

    for cmd in [
        "Remove-Item -Recurse -Force sub",
        "rm -rf sub",
        "Remove-Item -Recurse -Force sub2",
    ] {
        let cls = CmdGuard::classify(cmd, &pg);
        assert_eq!(
            cls.level,
            RiskLevel::Red,
            "recursive delete of parent dir containing protected config MUST be Red: {cmd}"
        );
        assert!(!cls.allow_session_whitelist);
    }
}

#[tokio::test]
async fn recheck_deep_subdir_mismatched_etag_and_junction_drift_pass() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let outside = dir.path().join("outside");
    let cp = dir.path().join("cp");
    let logs = dir.path().join("logs");

    fs::create_dir_all(ws.join("deep/a/b/c/.vscode")).unwrap();
    fs::write(
        ws.join("deep/a/b/c/.vscode/settings.json"),
        "{\"protected\":true}\n",
    )
    .unwrap();
    fs::write(ws.join("demo.rs"), "fn a() { 1 }\n").unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "do_not_delete").unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let gate_ref = gate.clone();
    let svc = Arc::new(
        LingoMcpService::new(
            &ws,
            false,
            McpToolsPolicy::default(),
            gate.clone(),
            Arc::new(move |r| {
                if r.detail.contains("junc_slot.txt") {
                    gate_ref.resolve(&r.id, true, false);
                }
            }),
            CheckpointStore::new(&cp, 10 * 1024 * 1024).unwrap(),
            JobManager::new(default_driver()),
            LogVault::new(&logs, 200).unwrap(),
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("recheck-tok"));
    let srv = start_mcp_http_server_with_runtimes(
        0,
        Arc::clone(&svc),
        Arc::clone(&auth),
        1,
        Arc::new(PinkyProxyRuntime::default()),
        Arc::new(WebQuotaRemoteGate::default()),
    )
    .await
    .unwrap();

    let guard = PathGuard::new(&ws).unwrap();
    let ws_id = compute_workspace_id(guard.canonical_root());
    gate.trust_workspace(&ws_id);
    gate.set_workspace_full_auto(&ws_id, true);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mcp_url = format!("http://{}/mcp", srv.bound_addr);

    // 1. Deep nested dir delete_path & move_path blocked
    let _ = call_mcp_tool(
        &client,
        &mcp_url,
        "recheck-tok",
        1,
        "delete_path",
        json!({ "path": "deep", "reason": "test" }),
    )
    .await;
    assert!(ws.join("deep/a/b/c/.vscode/settings.json").exists());

    let _ = call_mcp_tool(
        &client,
        &mcp_url,
        "recheck-tok",
        2,
        "move_path",
        json!({ "from": "deep", "to": "deep_moved", "reason": "test" }),
    )
    .await;
    assert!(ws.join("deep/a/b/c/.vscode/settings.json").exists());

    // 2. edit_file with mismatched expected_etag rejected
    let edit_bad_etag = call_mcp_tool(
        &client,
        &mcp_url,
        "recheck-tok",
        3,
        "edit_file",
        json!({
            "path": "demo.rs",
            "old_string": "fn a() { 1 }",
            "new_string": "fn a() { 2 }",
            "expected_etag": "00000000",
            "reason": "test"
        }),
    )
    .await;
    assert!(
        edit_bad_etag.contains("ETag mismatch"),
        "expected ETag mismatch, got: {edit_bad_etag}"
    );
    assert_eq!(
        fs::read_to_string(ws.join("demo.rs")).unwrap(),
        "fn a() { 1 }\n"
    );

    // 3. CheckpointStore detects NTFS junction/symlink replacement drift
    let w = svc
        .call_write_file_for_test("junc_slot.txt", "ai_created", None)
        .await
        .unwrap();
    let cp_id = w["checkpoint_id"].as_str().unwrap().to_string();
    let junc_path = ws.join("junc_slot.txt");
    fs::remove_file(&junc_path).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_path.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &junc_path).unwrap();
    }

    let store = CheckpointStore::new(&cp, 10 * 1024 * 1024)
        .unwrap()
        .scoped(Arc::new(guard));
    let conflict = store.check_restore_conflict(&ws_id, &cp_id).unwrap();
    assert!(
        conflict.is_some(),
        "replacing file with junction/symlink must trigger CHECKPOINT_DRIFT_CONFLICT"
    );
    assert!(store.undo_single(&ws_id, &cp_id).is_err());
    assert!(outside.join("keep.txt").exists());

    srv.shutdown().await;
}
