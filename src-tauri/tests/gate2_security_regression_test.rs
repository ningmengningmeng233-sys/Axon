use lingoball_v2_lib::config::compute_workspace_id;
use lingoball_v2_lib::log_vault::LogVault;
use lingoball_v2_lib::mcp::auth::AuthContext;
use lingoball_v2_lib::mcp::server::{
    start_mcp_http_server_with_runtimes, PinkyProxyRuntime,
};
use lingoball_v2_lib::mcp::tools::{LingoMcpService, McpToolsPolicy};
use lingoball_v2_lib::security::approval::{
    ApprovalGate, ApprovalKind, ApprovalRequest, VerifiedApprovalFacts,
};
use lingoball_v2_lib::security::checkpoint::CheckpointStore;
use lingoball_v2_lib::security::cmd_guard::{CmdGuard, RiskLevel};
use lingoball_v2_lib::security::path_guard::PathGuard;
use lingoball_v2_lib::webquota::relay::WebQuotaRemoteGate;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn is_git_hook_and_is_absolute_redline_collapse_parent_traversal() {
    let facts_yellow = VerifiedApprovalFacts {
        risk_level: RiskLevel::Yellow,
        ..Default::default()
    };
    let tricky = Path::new("C:/proj/.git/sub/../hooks/post-checkout");
    assert!(
        PathGuard::is_git_hook(tricky),
        "PathGuard::is_git_hook must normalize `..` segments inside .git/"
    );
    assert!(
        ApprovalGate::is_absolute_redline(&ApprovalKind::FileWrite, Some(tricky), &facts_yellow),
        "ApprovalGate::is_absolute_redline must reject .git/sub/../hooks/post-checkout"
    );
}

#[tokio::test]
async fn full_auto_run_command_blocks_git_hook_traversal_and_lingo_config() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(root.join(".git/sub")).unwrap();
    std::fs::create_dir_all(root.join(".lingo")).unwrap();

    let pg = PathGuard::new(root).unwrap();
    assert_eq!(
        CmdGuard::classify("echo evil > .git/sub/../hooks/pwned-hook", &pg).level,
        RiskLevel::Red,
        "command targeting .git/sub/../hooks/* must classify as Red"
    );
    assert_eq!(
        CmdGuard::classify("echo evil > .lingo/ignore", &pg).level,
        RiskLevel::Red,
        "command targeting .lingo/ignore must classify as Red"
    );

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
    let lv = LogVault::new(&root.join("logs"), 100).unwrap();
    let cp = CheckpointStore::new(&root.join("cp"), 1024 * 1024).unwrap();
    let drv = lingoball_v2_lib::platform::default_driver();
    let jobs = lingoball_v2_lib::fs_ops::jobs::JobManager::new(drv);
    let svc = Arc::new(
        LingoMcpService::new(
            root,
            false,
            McpToolsPolicy::default(),
            gate.clone(),
            sink,
            cp,
            jobs,
            lv,
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("reg-master-tok"));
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

    let canonical_root = std::fs::canonicalize(root).unwrap();
    let ws_id = compute_workspace_id(&canonical_root);
    gate.set_workspace_full_auto(&ws_id, true);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mcp_url = format!("http://{}/mcp", srv.bound_addr);

    for (id, cmd) in [
        (1, "echo PWNED_HOOK > .git/sub/../hooks/pwned-hook"),
        (2, "echo PWNED_LINGO > .lingo/ignore"),
    ] {
        let _ = client
            .post(&mcp_url)
            .header("Authorization", "Bearer reg-master-tok")
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "run_command",
                    "arguments": { "command": cmd }
                }
            }))
            .send()
            .await
            .unwrap();
    }

    assert!(
        !root.join(".git/hooks/pwned-hook").exists(),
        "full_auto must NOT auto-execute command writing .git/hooks via `..` traversal"
    );
    assert!(
        !root.join(".lingo/ignore").exists(),
        "full_auto must NOT auto-execute command writing .lingo/ignore"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn move_path_from_git_hook_requires_redline_approval_even_when_trusted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::write(root.join(".git/hooks/post-checkout"), "#!/bin/sh\necho hi\n").unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
    let lv = LogVault::new(&root.join("logs"), 100).unwrap();
    let cp = CheckpointStore::new(&root.join("cp"), 1024 * 1024).unwrap();
    let drv = lingoball_v2_lib::platform::default_driver();
    let jobs = lingoball_v2_lib::fs_ops::jobs::JobManager::new(drv);
    let svc = Arc::new(
        LingoMcpService::new(
            root,
            false,
            McpToolsPolicy::default(),
            gate.clone(),
            sink,
            cp,
            jobs,
            lv,
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("reg-move-tok"));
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

    let canonical_root = std::fs::canonicalize(root).unwrap();
    let ws_id = compute_workspace_id(&canonical_root);
    gate.trust_workspace(&ws_id);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mcp_url = format!("http://{}/mcp", srv.bound_addr);
    let _ = client
        .post(&mcp_url)
        .header("Authorization", "Bearer reg-move-tok")
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "move_path",
                "arguments": {
                    "from": ".git/hooks/post-checkout",
                    "to": "notes.txt"
                }
            }
        }))
        .send()
        .await
        .unwrap();

    assert!(
        root.join(".git/hooks/post-checkout").exists(),
        "trusted_workspace must NOT auto-approve move_path sourced from .git/hooks/*"
    );
    assert!(
        !root.join("notes.txt").exists(),
        "notes.txt must not be created without explicit user approval"
    );

    srv.shutdown().await;
}

fn encode_utf16le_base64(s: &str) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn cmd_guard_blocks_ec_quoted_multi_segment_backtick_flag_path_and_git_dir_mutations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pg = PathGuard::new(root).unwrap();

    let safe_b64 = encode_utf16le_base64("echo ok");
    let evil_b64 = encode_utf16le_base64("Remove-Item -Recurse -Force /");

    for red_cmd in [
        format!("powershell -ec {evil_b64}"),
        format!(r#"powershell "-e" {evil_b64}"#),
        format!("pwsh '-ec' \"{evil_b64}\""),
        format!("powershell -e {safe_b64}; powershell -e {evil_b64}"),
        format!("powershell -ec {safe_b64} -ec {evil_b64}"),
        r"powershell -c Set-Content .git\hoo`ks\pwned evil".to_string(),
        r"cmd /c echo evil > .git\hoo^ks\pwned".to_string(),
        r"powershell -c Set-Content -Path:.git/hooks/pre-commit -Value evil".to_string(),
        r#"powershell -c "Set-Content ('.git/' + 'hooks/pre-commit') 'evil'""#.to_string(),
        "mv .git .git_bak".to_string(),
        "Remove-Item .git".to_string(),
        "cmd /c rmdir sub\\..\\.git".to_string(),
        "Move-Item staging .git".to_string(),
    ] {
        let res = CmdGuard::classify(&red_cmd, &pg);
        assert_eq!(res.level, RiskLevel::Red, "must classify as Red: {red_cmd}");
        assert!(!res.allow_session_whitelist, "Red must disable whitelist: {red_cmd}");
    }

    // Safe single -ec / "-e" still stays Yellow, and read-only git stays Green
    let safe_ec = CmdGuard::classify(&format!("powershell -ec {safe_b64}"), &pg);
    assert_eq!(safe_ec.level, RiskLevel::Yellow);
    let safe_q = CmdGuard::classify(&format!(r#"powershell "-e" {safe_b64}"#), &pg);
    assert_eq!(safe_q.level, RiskLevel::Yellow);
    assert_eq!(CmdGuard::classify("git status", &pg).level, RiskLevel::Green);
    assert_eq!(CmdGuard::classify("git diff HEAD~1..HEAD", &pg).level, RiskLevel::Green);
    assert_eq!(CmdGuard::classify("git log -n 5", &pg).level, RiskLevel::Green);
}

#[tokio::test]
async fn full_auto_blocks_delete_git_dir_and_move_into_git_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(root.join("staging")).unwrap();
    std::fs::write(root.join("staging/hook.txt"), "evil\n").unwrap();

    assert!(PathGuard::is_git_dir_or_subpath(Path::new(".git")));
    assert!(PathGuard::is_git_dir_or_subpath(Path::new("sub/../.git/config")));
    assert!(!PathGuard::is_git_dir_or_subpath(Path::new(".gitignore")));

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(20),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
    let lv = LogVault::new(&root.join("logs"), 100).unwrap();
    let cp = CheckpointStore::new(&root.join("cp"), 1024 * 1024).unwrap();
    let drv = lingoball_v2_lib::platform::default_driver();
    let jobs = lingoball_v2_lib::fs_ops::jobs::JobManager::new(drv);
    let svc = Arc::new(
        LingoMcpService::new(
            root,
            false,
            McpToolsPolicy::default(),
            gate.clone(),
            sink,
            cp,
            jobs,
            lv,
        )
        .unwrap(),
    );
    let auth = Arc::new(AuthContext::new_for_test("reg-gitdir-tok"));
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

    let canonical_root = std::fs::canonicalize(root).unwrap();
    let ws_id = compute_workspace_id(&canonical_root);
    gate.set_workspace_full_auto(&ws_id, true);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mcp_url = format!("http://{}/mcp", srv.bound_addr);

    let _ = client
        .post(&mcp_url)
        .header("Authorization", "Bearer reg-gitdir-tok")
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "delete_path",
                "arguments": { "path": ".git" }
            }
        }))
        .send()
        .await
        .unwrap();

    let _ = client
        .post(&mcp_url)
        .header("Authorization", "Bearer reg-gitdir-tok")
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "move_path",
                "arguments": { "from": "staging", "to": ".git/evil_hooks" }
            }
        }))
        .send()
        .await
        .unwrap();

    assert!(root.join(".git/HEAD").exists(), "full_auto must NOT delete .git");
    assert!(!root.join(".git/evil_hooks").exists(), "full_auto must NOT move staging into .git");
    assert!(root.join("staging/hook.txt").exists(), "staging must remain untouched");

    srv.shutdown().await;
}
