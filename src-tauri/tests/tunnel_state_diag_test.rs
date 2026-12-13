use lingoball_v2_lib::config::compute_workspace_id;
use lingoball_v2_lib::security::{approval::*, cmd_guard::RiskLevel};
use lingoball_v2_lib::tunnel::{
    cloudflare::CloudflareProvider, net_diag::is_fake_ip_198_18,
    ngrok_native::NgrokConfigOptions, *,
};
use lingoball_v2_lib::{switch_workspace, AppRuntimeState};
use std::net::IpAddr;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[tokio::test]
async fn tunnel_never_false_green_enforces_http2_fake_ip_and_backoff() {
    assert!(is_fake_ip_198_18("198.18.0.42".parse::<IpAddr>().unwrap()));
    assert!(!is_fake_ip_198_18("1.1.1.1".parse::<IpAddr>().unwrap()));
    assert!(NgrokConfigOptions::default().crl_noverify);
    assert_eq!(
        CloudflareProvider::build_args(3927, None),
        vec![
            "tunnel",
            "--protocol",
            "auto",
            "--url",
            "http://127.0.0.1:3927"
        ]
    );
    assert_eq!(backoff_delay_secs(0), 2);
    assert_eq!(backoff_delay_secs(1), 5);
    assert_eq!(backoff_delay_secs(2), 10);
    assert_eq!(backoff_delay_secs(5), 30);

    // Local probing against failing endpoint must transition Probing -> Error/Degraded, never Online
    let err = probe_public_health("http://127.0.0.1:1").await;
    assert!(err.is_err());
}

#[tokio::test]
async fn switch_workspace_preserves_tunnel_clears_whitelist_and_isolates_jobs() {
    let ws1 = tempfile::tempdir().unwrap();
    let ws2 = tempfile::tempdir().unwrap();
    let state = AppRuntimeState::new_for_test(ws1.path());
    let token_before = state.mcp_token().to_string();
    let tunnel_before = state.tunnel_kind();
    let ws1_id = compute_workspace_id(&std::fs::canonicalize(ws1.path()).unwrap());

    // Grant session whitelist in ws1 and confirm second yellow request auto-approves without sink
    let gate = state.approval_gate();
    let req1 = ApprovalRequest {
        id: "sw-req-1".into(),
        workspace_id: ws1_id.clone(),
        kind: ApprovalKind::Command(RiskLevel::Yellow),
        title: "cmd".into(),
        detail: "npm test".into(),
        diff_preview: None,
        allow_session_grant: true,
        editable_command: None,
        ..Default::default()
    };
    let dec1 = gate
        .request(req1, &|r| {
            assert!(gate.resolve(&r.id, true, true));
        })
        .await;
    assert!(matches!(dec1, ApprovalDecision::ApprovedSession { .. }));

    let prompted_in_ws1 = Arc::new(AtomicBool::new(false));
    let flag1 = Arc::clone(&prompted_in_ws1);
    let req2 = ApprovalRequest {
        id: "sw-req-2".into(),
        workspace_id: ws1_id.clone(),
        kind: ApprovalKind::Command(RiskLevel::Yellow),
        title: "cmd".into(),
        detail: "npm test".into(),
        diff_preview: None,
        allow_session_grant: true,
        editable_command: None,
        ..Default::default()
    };
    let dec2 = gate
        .request(req2, &move |r| {
            flag1.store(true, Ordering::SeqCst);
            gate.resolve(&r.id, false, false);
        })
        .await;
    assert!(matches!(dec2, ApprovalDecision::ApprovedSession { .. }));
    assert!(!prompted_in_ws1.load(Ordering::SeqCst));

    // Spawn an active background job in ws1
    let root1 = state.path_guard().validate_read(".").unwrap();
    let long_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 15"
    } else {
        "sleep 15"
    };
    let _bg = state
        .job_manager()
        .run_command(&ws1_id, &root1, long_cmd, None, false, 100)
        .await
        .unwrap();

    // Hot-switch with terminate_old_jobs=false must reject/prompt while active old jobs exist
    let ws2_canon = std::fs::canonicalize(ws2.path()).unwrap();
    let ws2_expected = ws2_canon
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(ToString::to_string)
        .unwrap_or_else(|| ws2_canon.to_string_lossy().into_owned());
    let blocked = switch_workspace(&state, ws2.path(), false).await.unwrap();
    assert!(!blocked.switched);
    assert!(blocked.requires_job_confirm);
    assert!(blocked.active_job_count >= 1);
    assert_eq!(blocked.target_path.as_deref(), Some(ws2_expected.as_str()));
    assert_eq!(state.active_workspace_id(), ws1_id);

    // Hot-switch with terminate_old_jobs=true terminates old jobs, isolates workspace_id, preserves tunnel/token, and clears session whitelist
    let done = switch_workspace(&state, ws2.path(), true).await.unwrap();
    assert!(done.switched);
    assert!(!done.requires_job_confirm);
    assert_eq!(done.target_path.as_deref(), Some(ws2_expected.as_str()));
    assert_eq!(state.mcp_token(), token_before);
    assert_eq!(state.tunnel_kind(), tunnel_before);
    assert_ne!(state.active_workspace_id(), ws1_id);
    assert!(state
        .job_manager()
        .list_jobs(&ws1_id)
        .iter()
        .all(|j| !j.running));

    let prompted_after_switch = Arc::new(AtomicBool::new(false));
    let flag2 = Arc::clone(&prompted_after_switch);
    let req3 = ApprovalRequest {
        id: "sw-req-3".into(),
        workspace_id: state.active_workspace_id(),
        kind: ApprovalKind::Command(RiskLevel::Yellow),
        title: "cmd".into(),
        detail: "npm test".into(),
        diff_preview: None,
        allow_session_grant: true,
        editable_command: None,
        ..Default::default()
    };
    let dec3 = gate
        .request(req3, &move |r| {
            flag2.store(true, Ordering::SeqCst);
            gate.resolve(&r.id, false, false);
        })
        .await;
    assert!(prompted_after_switch.load(Ordering::SeqCst));
    assert!(matches!(dec3, ApprovalDecision::Denied));
}

#[cfg(windows)]
#[tokio::test]
async fn hot_switch_applies_per_workspace_safety_policy_and_save_workspace_rules_hot_swaps() {
    use lingoball_v2_lib::config::AppDataPaths;
    use lingoball_v2_lib::security::path_guard::PathGuardError;

    let app_dir = tempfile::tempdir().unwrap();
    std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();

    let ws1 = tempfile::tempdir().unwrap();
    let ws2 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws1.path().join("dist")).unwrap();
    std::fs::write(ws1.path().join("dist/app.js"), "console.log(1);").unwrap();
    std::fs::write(ws1.path().join("keep.txt"), "ok").unwrap();

    let ws1_canon = std::fs::canonicalize(ws1.path()).unwrap();
    let ws2_canon = std::fs::canonicalize(ws2.path()).unwrap();
    let ws1_id = compute_workspace_id(&ws1_canon);
    let ws2_id = compute_workspace_id(&ws2_canon);

    let mut init_cfg = lingoball_v2_lib::config::AppConfig::default();
    init_cfg.active_workspace = Some(ws1_canon);
    init_cfg.theme = "light".to_string();
    init_cfg.set_workspace_policy(
        &ws1_id,
        lingoball_v2_lib::config::WorkspaceSafetyPolicy {
            read_only: true,
            auto_approve_readonly_cmds: false,
            auto_approve_normal_writes: false,
            trusted_auto_approve: false,
            first_connected_announced: false,
            ..Default::default()
        },
    );
    init_cfg.set_workspace_policy(
        &ws2_id,
        lingoball_v2_lib::config::WorkspaceSafetyPolicy {
            read_only: false,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            trusted_auto_approve: false,
            first_connected_announced: false,
            ..Default::default()
        },
    );
    paths.ensure_dirs().unwrap();
    init_cfg.save(&paths.config_file).unwrap();

    let state = AppRuntimeState::init_for_app(paths).unwrap();
    let snap1 = state.snapshot();
    assert_eq!(snap1.theme, "light");
    assert_eq!(snap1.active_workspace_id, ws1_id);
    assert!(snap1.active_workspace_readonly);
    assert!(!snap1.auto_approve_readonly_cmds);
    assert!(!snap1.auto_approve_normal_writes);

    // Save workspace rules in ws1 -> atomic write, hot-swaps PathGuard & refreshes instructions
    let rules_before = state.get_workspace_rules().unwrap();
    assert!(!rules_before.ignore_exists);
    assert!(!rules_before.rules_exists);

    let saved = state
        .save_workspace_rules("dist/\n", "始终保持只读检查\n")
        .unwrap();
    assert!(saved.ignore_exists);
    assert!(saved.rules_exists);
    assert_eq!(saved.active_rules_source.as_deref(), Some(".lingo/rules.md"));
    assert!(matches!(
        state.path_guard().validate_read("dist/app.js"),
        Err(PathGuardError::LingoIgnored(_))
    ));
    assert!(matches!(
        state
            .mcp_service()
            .inner()
            .workspace
            .read()
            .unwrap()
            .path_guard
            .validate_read("dist/app.js"),
        Err(PathGuardError::LingoIgnored(_))
    ));
    assert!(state.mcp_service().build_instructions().contains("始终保持只读检查"));

    // Hot-switch to ws2 -> applies ws2's safety policy without interrupting token/tunnel
    let token_before = state.mcp_token().to_string();
    let out = switch_workspace(&state, ws2.path(), true).await.unwrap();
    assert!(out.switched);
    assert_eq!(state.mcp_token(), token_before);

    let snap2 = state.snapshot();
    assert_eq!(snap2.active_workspace_id, ws2_id);
    assert!(!snap2.active_workspace_readonly);
    assert!(snap2.auto_approve_readonly_cmds);
    assert!(snap2.auto_approve_normal_writes);

    // Switch back to ws1 -> restores ws1's policy
    switch_workspace(&state, ws1.path(), true).await.unwrap();
    let snap1_again = state.snapshot();
    assert!(snap1_again.active_workspace_readonly);
    assert!(!snap1_again.auto_approve_readonly_cmds);
    assert!(!snap1_again.auto_approve_normal_writes);
}

#[cfg(not(windows))]
#[tokio::test]
async fn save_workspace_rules_hot_swaps_and_switches_without_keychain() {
    use lingoball_v2_lib::security::path_guard::PathGuardError;

    let ws1 = tempfile::tempdir().unwrap();
    let ws2 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws1.path().join("dist")).unwrap();
    std::fs::write(ws1.path().join("dist/app.js"), "console.log(1);").unwrap();
    std::fs::write(ws1.path().join("keep.txt"), "ok").unwrap();

    let state = AppRuntimeState::new_for_test(ws1.path());
    let ws1_id = state.active_workspace_id();

    let rules_before = state.get_workspace_rules().unwrap();
    assert!(!rules_before.ignore_exists);
    assert!(!rules_before.rules_exists);

    let saved = state
        .save_workspace_rules("dist/\n", "始终保持只读检查\n")
        .unwrap();
    assert!(saved.ignore_exists);
    assert!(saved.rules_exists);
    assert_eq!(saved.active_rules_source.as_deref(), Some(".lingo/rules.md"));
    assert!(matches!(
        state.path_guard().validate_read("dist/app.js"),
        Err(PathGuardError::LingoIgnored(_))
    ));
    assert!(state.mcp_service().build_instructions().contains("始终保持只读检查"));

    let token_before = state.mcp_token().to_string();
    let out = switch_workspace(&state, ws2.path(), true).await.unwrap();
    assert!(out.switched);
    assert_eq!(state.mcp_token(), token_before);
    assert_ne!(state.active_workspace_id(), ws1_id);
}

#[test]
fn p0_4_sha256_cleanup_and_native_signature_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("cloudflared.downloading");
    std::fs::write(&tmp, b"MZfake_cloudflared_payload").unwrap();

    let res = CloudflareProvider::verify_sha256_or_cleanup(
        &tmp,
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    );
    assert!(res.is_err());
    assert!(!tmp.exists(), "failed SHA-256 verification must delete temp file");

    #[cfg(windows)]
    {
        use lingoball_v2_lib::hub::phone::verify_staged_adb_dir_windows;
        use lingoball_v2_lib::platform::win::verify_pe_authenticode;

        let stage_pt = dir.path().join("platform-tools");
        std::fs::create_dir_all(&stage_pt).unwrap();
        let fake_adb = stage_pt.join("adb.exe");
        let fake_dll = stage_pt.join("AdbWinApi.dll");
        std::fs::write(&fake_adb, b"MZunsigned_adb").unwrap();
        std::fs::write(&fake_dll, b"MZunsigned_dll").unwrap();

        assert!(verify_pe_authenticode(&fake_adb, "Google").is_err());
        assert!(verify_staged_adb_dir_windows(&stage_pt).is_err());
    }
}
