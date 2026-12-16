use base64::Engine as _;
use lingoball_v2_lib::config::compute_workspace_id;
use lingoball_v2_lib::fs_ops::jobs::JobManager;
use lingoball_v2_lib::log_vault::LogVault;
use lingoball_v2_lib::mcp::auth::AuthContext;
use lingoball_v2_lib::mcp::server::{start_mcp_http_server_with_runtimes, PinkyProxyRuntime};
use lingoball_v2_lib::mcp::tools::{LingoMcpService, McpToolsPolicy};
use lingoball_v2_lib::platform::default_driver;
use lingoball_v2_lib::security::approval::{ApprovalGate, ApprovalRequest};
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
fn cmd_guard_blocks_quote_concat_encoded_command_unicode_and_redline() {
    let ws = tempfile::tempdir().unwrap();
    let pg = PathGuard::new(ws.path()).unwrap();

    let b64_bidi = encode_utf16le_b64("echo ok\u{202E}txt");
    let (p1, p2) = b64_bidi.split_at(4);

    for obfuscated in [
        format!("powershell.exe -NoProfile -e\"c\" {b64_bidi}"),
        format!("powershell.exe -NoProfile -e'c' {b64_bidi}"),
        format!("powershell.exe -NoProfile -ec {p1}\"{p2}\""),
    ] {
        assert!(
            CmdGuard::validate_command_and_encoded(&obfuscated).is_err(),
            "quote-concatenated -EncodedCommand with U+202E MUST be rejected: {obfuscated}"
        );
    }

    let b64_rm = encode_utf16le_b64("Remove-Item -Recurse -Force /");
    let cls = CmdGuard::classify(
        &format!("powershell.exe -NoProfile -e\"c\" {b64_rm}"),
        &pg,
    );
    assert_eq!(
        cls.level,
        RiskLevel::Red,
        "quote-concatenated -EncodedCommand executing destructive delete MUST classify as Red"
    );
    assert!(!cls.allow_session_whitelist);
}

#[tokio::test]
async fn parent_directory_delete_and_move_must_not_bypass_require_single_approval_under_full_auto() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let cp = dir.path().join("cp");
    let logs = dir.path().join("logs");

    fs::create_dir_all(ws.join("sub/.vscode")).unwrap();
    fs::write(ws.join("sub/.vscode/settings.json"), "{\"protected\":true}\n").unwrap();
    for i in 1..=5 {
        fs::write(ws.join(format!("sub/0{i}.txt")), "normal").unwrap();
    }

    fs::create_dir_all(ws.join("sub2")).unwrap();
    fs::write(ws.join("sub2/.mcp.json"), "{\"mcpServers\":{}}\n").unwrap();
    for i in 1..=5 {
        fs::write(ws.join(format!("sub2/0{i}.txt")), "normal").unwrap();
    }

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
    let svc = Arc::new(
        LingoMcpService::new(
            &ws,
            false,
            McpToolsPolicy {
                auto_approve_readonly_cmds: true,
                auto_approve_normal_writes: true,
            },
            gate.clone(),
            sink,
            CheckpointStore::new(&cp, 10 * 1024 * 1024).unwrap(),
            JobManager::new(default_driver()),
            LogVault::new(&logs, 200).unwrap(),
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("probe-dir-tok"));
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

    let del_body = call_mcp_tool(
        &client,
        &mcp_url,
        "probe-dir-tok",
        1,
        "delete_path",
        json!({ "path": "sub", "reason": "test" }),
    )
    .await;
    assert!(
        ws.join("sub/.vscode/settings.json").exists(),
        ".vscode/settings.json must NOT be deleted without single approval; body={del_body}"
    );

    let mv_body = call_mcp_tool(
        &client,
        &mcp_url,
        "probe-dir-tok",
        2,
        "move_path",
        json!({ "from": "sub2", "to": "sub2_moved", "reason": "test" }),
    )
    .await;
    assert!(
        ws.join("sub2/.mcp.json").exists(),
        ".mcp.json must NOT be moved without single approval; body={mv_body}"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn edit_file_aborts_on_concurrent_external_drift_during_approval() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let cp = dir.path().join("cp");
    let logs = dir.path().join("logs");
    fs::create_dir_all(&ws).unwrap();
    let target = ws.join("demo.rs");
    fs::write(&target, "fn a() { 1 }\nfn b() { 2 }\n").unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_secs(5),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let gate_cb = gate.clone();
    let target_cb = target.clone();
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(move |req| {
        fs::write(&target_cb, "fn a() { 1 }\nfn b() { EXTERNAL_CHANGE }\n").unwrap();
        gate_cb.resolve(&req.id, true, false);
    });

    let svc = Arc::new(
        LingoMcpService::new(
            &ws,
            false,
            McpToolsPolicy {
                auto_approve_readonly_cmds: true,
                auto_approve_normal_writes: false,
            },
            gate,
            sink,
            CheckpointStore::new(&cp, 10 * 1024 * 1024).unwrap(),
            JobManager::new(default_driver()),
            LogVault::new(&logs, 200).unwrap(),
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("probe-edit-tok"));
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

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mcp_url = format!("http://{}/mcp", srv.bound_addr);

    let body = call_mcp_tool(
        &client,
        &mcp_url,
        "probe-edit-tok",
        1,
        "edit_file",
        json!({
            "path": "demo.rs",
            "old_string": "fn a() { 1 }",
            "new_string": "fn a() { 42 }",
            "reason": "test"
        }),
    )
    .await;

    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "fn a() { 1 }\nfn b() { EXTERNAL_CHANGE }\n",
        "edit_file must abort on external concurrent drift between preview and apply; body={body}"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn checkpoint_restore_detects_directory_replacement_drift_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let cp = dir.path().join("cp");
    let logs = dir.path().join("logs");
    fs::create_dir_all(&ws).unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_secs(5),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let gate_cb = gate.clone();
    let svc = LingoMcpService::new(
        &ws,
        false,
        McpToolsPolicy::default(),
        gate,
        Arc::new(move |r| {
            gate_cb.resolve(&r.id, true, false);
        }),
        CheckpointStore::new(&cp, 10 * 1024 * 1024).unwrap(),
        JobManager::new(default_driver()),
        LogVault::new(&logs, 200).unwrap(),
    )
    .unwrap();

    let w = svc
        .call_write_file_for_test("slot.txt", "ai_created", None)
        .await
        .unwrap();
    let cp_id = w["checkpoint_id"].as_str().unwrap().to_string();

    fs::remove_file(ws.join("slot.txt")).unwrap();
    fs::create_dir_all(ws.join("slot.txt")).unwrap();
    fs::write(ws.join("slot.txt/user_data.txt"), "important").unwrap();

    let guard = PathGuard::new(&ws).unwrap();
    let ws_id = compute_workspace_id(guard.canonical_root());
    let store = CheckpointStore::new(&cp, 10 * 1024 * 1024)
        .unwrap()
        .scoped(Arc::new(guard));

    let conflict = store.check_restore_conflict(&ws_id, &cp_id).unwrap();
    assert!(
        conflict.is_some(),
        "replacing file with directory must trigger CHECKPOINT_DRIFT_CONFLICT"
    );
    assert!(store.undo_single(&ws_id, &cp_id).is_err());
    assert!(
        ws.join("slot.txt/user_data.txt").exists(),
        "user directory must NOT be silently deleted on restore"
    );
}

#[test]
fn cmd_guard_classifies_direct_redirect_or_delete_of_protected_configs_as_red() {
    let ws = tempfile::tempdir().unwrap();
    let pg = PathGuard::new(ws.path()).unwrap();

    for red_cmd in [
        "echo {} > .vscode/settings.json",
        "echo {} >> .mcp.json",
        "Set-Content .claude/settings.json '{}'",
        "rm -rf .vscode/settings.json",
        "Remove-Item -Recurse -Force .husky",
        "del .mcp.json",
        "echo pwn > evil.lnk",
        "git diff --output=.vscode/settings.json",
    ] {
        let cls = CmdGuard::classify(red_cmd, &pg);
        assert_eq!(cls.level, RiskLevel::Red, "must classify as Red: {red_cmd}");
        assert!(
            !cls.allow_session_whitelist,
            "must forbid whitelist for: {red_cmd}"
        );
    }

    // Safe workspace subpath cleanup remains Yellow
    assert_eq!(
        CmdGuard::classify("rm -rf dist/tmp", &pg).level,
        RiskLevel::Yellow
    );
}
