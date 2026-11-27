use lingoball_v2_lib::security::{approval::*, checkpoint::*, cmd_guard::RiskLevel, path_guard::PathGuard};

#[tokio::test]
async fn approval_timeout_kill_switch_red_no_whitelist_and_binary_chunk_token_contract() {
    let gate = ApprovalGate::new(1);
    let decision = gate.request(ApprovalRequest {
        id: "req-timeout".into(), workspace_id: "ws1".into(),
        kind: ApprovalKind::Command(RiskLevel::Red),
        title: "red".into(), detail: "rm -rf".into(),
        diff_preview: None, allow_session_grant: false, editable_command: None,
    }, &|_| {}).await;
    assert!(matches!(decision, ApprovalDecision::Timeout));

    let red_dec = gate.request(ApprovalRequest {
        id: "req-red-once".into(), workspace_id: "ws1".into(),
        kind: ApprovalKind::Command(RiskLevel::Red),
        title: "red".into(), detail: "rm -rf".into(),
        diff_preview: None, allow_session_grant: false, editable_command: Some("rm -rf tmp".into()),
    }, &|r| { assert!(gate.resolve(&r.id, true, true)); }).await;
    assert!(matches!(red_dec, ApprovalDecision::ApprovedOnce));

    // Human-in-the-loop edited command approval (never grants session whitelist)
    let edited_dec = gate.request(ApprovalRequest {
        id: "req-edit-cmd".into(), workspace_id: "ws1".into(),
        kind: ApprovalKind::Command(RiskLevel::Yellow),
        title: "cmd".into(), detail: "npm run build".into(),
        diff_preview: None, allow_session_grant: true, editable_command: Some("npm run build".into()),
    }, &|r| {
        assert!(gate.resolve_with_edit(&r.id, true, true, Some("npm test".into())));
    }).await;
    assert_eq!(edited_dec, ApprovalDecision::ApprovedEdited { edited_command: "npm test".into() });

    assert!(!gate.verify_and_consume_binary_chunk("ws1", std::path::Path::new("a.bin"), "forged"));

    gate.trigger_kill_switch();
    assert!(gate.is_kill_switched());
    let ks_dec = gate.request(ApprovalRequest {
        id: "req-ks".into(), workspace_id: "ws1".into(),
        kind: ApprovalKind::FileWrite, title: "w".into(), detail: "a.txt".into(),
        diff_preview: None, allow_session_grant: true, editable_command: None,
    }, &|_| {}).await;
    assert!(matches!(ks_dec, ApprovalDecision::KillSwitched));
    gate.release_kill_switch();
    assert!(!gate.is_kill_switched());

    // Approve-once with remember_session=true trusts the entire workspace for routine ops & normal .ps1 scripts,
    // while keeping Command(Red) and .lingo/.git/hooks security configs strictly gated.
    let g_once = gate.clone();
    let d1 = gate.request(ApprovalRequest {
        id: "once-1".into(), workspace_id: "ws-once".into(),
        kind: ApprovalKind::Command(RiskLevel::Yellow),
        title: "cmd".into(), detail: "Get-Date -Format HH:mm".into(),
        diff_preview: None, allow_session_grant: true, editable_command: Some("Get-Date -Format HH:mm".into()),
    }, &move |r| { assert!(g_once.resolve(&r.id, true, true)); }).await;
    assert!(matches!(d1, ApprovalDecision::ApprovedSession { .. }));
    assert!(gate.is_workspace_trusted("ws-once"));

    // Different op kind (Delete) and normal workspace .ps1 script auto-approve with zero prompt!
    let d2 = gate.request_with_target(ApprovalRequest {
        id: "once-del".into(), workspace_id: "ws-once".into(),
        kind: ApprovalKind::Delete, title: "del".into(), detail: "tmp.txt".into(),
        diff_preview: None, allow_session_grant: true, editable_command: None,
    }, Some(std::path::PathBuf::from("tmp.txt")), &|_| panic!("must not prompt after approve-once")).await;
    assert!(matches!(d2, ApprovalDecision::ApprovedSession { .. }));

    let d3 = gate.request_with_target(ApprovalRequest {
        id: "once-ps1".into(), workspace_id: "ws-once".into(),
        kind: ApprovalKind::ScriptWrite, title: "ps1".into(), detail: "helper.ps1".into(),
        diff_preview: None, allow_session_grant: false, editable_command: None,
    }, Some(std::path::PathBuf::from("helper.ps1")), &|_| panic!("trusted workspace must not nag normal .ps1")).await;
    assert!(matches!(d3, ApprovalDecision::ApprovedSession { .. }));

    // Security config (.lingo/rules.md) still prompts even when workspace is trusted!
    let g_cfg = gate.clone();
    let d4 = gate.request_with_target(ApprovalRequest {
        id: "once-lingo".into(), workspace_id: "ws-once".into(),
        kind: ApprovalKind::ScriptWrite, title: "cfg".into(), detail: ".lingo/rules.md".into(),
        diff_preview: None, allow_session_grant: false, editable_command: None,
    }, Some(std::path::PathBuf::from(".lingo/rules.md")), &move |r| { assert!(g_cfg.resolve(&r.id, false, false)); }).await;
    assert_eq!(d4, ApprovalDecision::Denied);
}

#[test]
fn checkpoint_undo_is_workspace_isolated_supports_recent_minutes_and_enforces_lru_cap() {
    let ws1 = tempfile::tempdir().unwrap();
    let ws2 = tempfile::tempdir().unwrap();
    let cp_dir = tempfile::tempdir().unwrap();
    let g1 = PathGuard::new(ws1.path()).unwrap();
    let g2 = PathGuard::new(ws2.path()).unwrap();

    let f1 = ws1.path().join("a.txt");
    let f2 = ws2.path().join("b.txt");
    std::fs::write(&f1, "v1").unwrap();
    std::fs::write(&f2, "other_v1").unwrap();

    let store = CheckpointStore::new(cp_dir.path(), 512).unwrap();
    let cp1 = store.snapshot_before_mutation("ws1", &g1.validate_write("a.txt").unwrap(), "write", None).unwrap();
    std::fs::write(&f1, "v2").unwrap();
    let _cp2 = store.snapshot_before_mutation("ws2", &g2.validate_write("b.txt").unwrap(), "write", None).unwrap();
    std::fs::write(&f2, "other_v2").unwrap();

    assert!(store.undo_single("ws2", &cp1).is_err());
    store.undo_single("ws1", &cp1).unwrap();
    assert_eq!(std::fs::read_to_string(&f1).unwrap(), "v1");
    assert_eq!(std::fs::read_to_string(&f2).unwrap(), "other_v2");

    // Verify native orb drop classification (folder / image / workspace file / outside file)
    use lingoball_v2_lib::{classify_orb_drop, OrbDropAction};
    assert_eq!(classify_orb_drop(ws2.path(), Some(ws1.path())), OrbDropAction::SwitchWorkspace(ws2.path().to_path_buf()));
    let img = ws1.path().join("avatar.png");
    std::fs::write(&img, b"png").unwrap();
    assert_eq!(classify_orb_drop(&img, Some(ws1.path())), OrbDropAction::ApplyImageSkin(img));
    assert_eq!(classify_orb_drop(&f1, Some(ws1.path())), OrbDropAction::CopyRelativePath("a.txt".into()));
    assert_eq!(classify_orb_drop(&f2, Some(ws1.path())), OrbDropAction::SwitchWorkspace(ws2.path().to_path_buf()));

    // Recent minutes batch undo
    std::fs::write(&f1, "v3").unwrap();
    let _cp3 = store.snapshot_before_mutation("ws1", &g1.validate_write("a.txt").unwrap(), "write", None).unwrap();
    std::fs::write(&f1, "v4").unwrap();
    let undone = store.undo_recent_minutes("ws1", 10).unwrap();
    assert!(undone >= 1);
    assert_eq!(std::fs::read_to_string(&f1).unwrap(), "v3");

    // LRU cap test
    for i in 0..5 {
        let fname = format!("big_{}.txt", i);
        std::fs::write(ws1.path().join(&fname), format!("{}{}", i, "A".repeat(180))).unwrap();
        let cp = g1.validate_write(&fname).unwrap();
        store.snapshot_before_mutation("ws1", &cp, "write", None).unwrap();
    }
    let blobs_dir = cp_dir.path().join("blobs");
    let total_blob_bytes: u64 = std::fs::read_dir(&blobs_dir).unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum();
    assert!(total_blob_bytes <= 512, "blobs size {} must stay within LRU cap 512", total_blob_bytes);
}
