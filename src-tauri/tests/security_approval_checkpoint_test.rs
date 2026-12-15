use lingoball_v2_lib::security::{approval::*, checkpoint::*, cmd_guard::RiskLevel, path_guard::PathGuard};

#[tokio::test]
async fn approval_parked_retry_reminder_kill_switch_red_no_whitelist_and_binary_chunk_token_contract() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(40),
        Duration::from_millis(90),
        Duration::from_secs(60),
    );
    let reminders = Arc::new(AtomicUsize::new(0));
    let rem_cb = Arc::clone(&reminders);
    gate.set_reminder_sink(Arc::new(move |_| {
        rem_cb.fetch_add(1, Ordering::SeqCst);
    }));

    let fp = ApprovalFingerprint {
        workspace_id: "ws1".into(),
        tool_name: "run_command".into(),
        canonical_args_hash: "yellow_cmd_hash".into(),
    };
    let decision = gate
        .request(
            ApprovalRequest {
                id: "req-park".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "yellow".into(),
                detail: "npm run build".into(),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: None,
                fingerprint: Some(fp.clone()),
                ..Default::default()
            },
            &|_| {},
        )
        .await;
    assert!(matches!(decision, ApprovalDecision::ParkedRetry));
    assert_eq!(gate.pending_count(), 1);

    // Wait past remind_after (90ms) while still pending -> reminder fires once (bounded poll avoids Windows timer jitter)
    let poll_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while reminders.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < poll_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(reminders.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(reminders.load(Ordering::SeqCst), 1);

    // Approve parked item -> issues 10-min single-use pass for same non-redline fingerprint
    assert!(gate.resolve("req-park", true, false));
    assert_eq!(gate.pending_count(), 0);

    // Same fingerprint retry consumes single-use pass without prompting
    let pass_dec = gate
        .request(
            ApprovalRequest {
                id: "req-park-retry".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "yellow".into(),
                detail: "npm run build".into(),
                fingerprint: Some(fp.clone()),
                ..Default::default()
            },
            &|_| panic!("same-fingerprint retry should consume one-time pass"),
        )
        .await;
    assert_eq!(pass_dec, ApprovalDecision::ApprovedOnce);

    // Different args fingerprint must still prompt even right after
    let g_diff = gate.clone();
    let diff_dec = gate
        .request(
            ApprovalRequest {
                id: "req-diff-args".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "yellow".into(),
                detail: "npm run test".into(),
                fingerprint: Some(ApprovalFingerprint {
                    workspace_id: "ws1".into(),
                    tool_name: "run_command".into(),
                    canonical_args_hash: "other_hash".into(),
                }),
                ..Default::default()
            },
            &move |r| {
                assert!(g_diff.resolve(&r.id, false, false));
            },
        )
        .await;
    assert_eq!(diff_dec, ApprovalDecision::Denied);

    // Hard redline Command(Red) must NEVER grant one-time pass even after parked resolution
    let red_fp = ApprovalFingerprint {
        workspace_id: "ws1".into(),
        tool_name: "run_command".into(),
        canonical_args_hash: "rm_rf_hash".into(),
    };
    let red_parked = gate
        .request(
            ApprovalRequest {
                id: "req-red-park".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Red),
                title: "red".into(),
                detail: "rm -rf".into(),
                fingerprint: Some(red_fp.clone()),
                ..Default::default()
            },
            &|_| {},
        )
        .await;
    assert!(matches!(red_parked, ApprovalDecision::ParkedRetry));
    assert!(gate.resolve("req-red-park", true, false));
    let g_red_retry = gate.clone();
    let prompted_again = Arc::new(AtomicUsize::new(0));
    let pa = Arc::clone(&prompted_again);
    let red_retry = gate
        .request(
            ApprovalRequest {
                id: "req-red-park-retry".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Red),
                title: "red".into(),
                detail: "rm -rf".into(),
                fingerprint: Some(red_fp),
                ..Default::default()
            },
            &move |r| {
                pa.fetch_add(1, Ordering::SeqCst);
                assert!(g_red_retry.resolve(&r.id, false, false));
            },
        )
        .await;
    assert_eq!(prompted_again.load(Ordering::SeqCst), 1);
    assert_eq!(red_retry, ApprovalDecision::Denied);

    let red_dec = gate
        .request(
            ApprovalRequest {
                id: "req-red-once".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Red),
                title: "red".into(),
                detail: "rm -rf".into(),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: Some("rm -rf tmp".into()),
                ..Default::default()
            },
            &|r| {
                assert!(gate.resolve(&r.id, true, true));
            },
        )
        .await;
    assert!(matches!(red_dec, ApprovalDecision::ApprovedOnce));

    // Human-in-the-loop edited command approval (never grants session whitelist)
    let edited_dec = gate
        .request(
            ApprovalRequest {
                id: "req-edit-cmd".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "cmd".into(),
                detail: "npm run build".into(),
                diff_preview: None,
                allow_session_grant: true,
                editable_command: Some("npm run build".into()),
                ..Default::default()
            },
            &|r| {
                assert!(gate.resolve_with_edit(&r.id, true, true, Some("npm test".into())));
            },
        )
        .await;
    assert_eq!(
        edited_dec,
        ApprovalDecision::ApprovedEdited {
            edited_command: "npm test".into()
        }
    );

    assert!(!gate.verify_and_consume_binary_chunk(
        "ws1",
        std::path::Path::new("a.bin"),
        "forged"
    ));

    gate.trigger_kill_switch();
    assert!(gate.is_kill_switched());
    let ks_dec = gate
        .request(
            ApprovalRequest {
                id: "req-ks".into(),
                workspace_id: "ws1".into(),
                kind: ApprovalKind::FileWrite,
                title: "w".into(),
                detail: "a.txt".into(),
                diff_preview: None,
                allow_session_grant: true,
                editable_command: None,
                ..Default::default()
            },
            &|_| {},
        )
        .await;
    assert!(matches!(ks_dec, ApprovalDecision::KillSwitched));
    gate.release_kill_switch();
    assert!(!gate.is_kill_switched());

    // 1) resolve(remember_session=true, trust_workspace=false) grants YellowCommand only without trusting whole workspace
    let g_kind = gate.clone();
    let d0 = gate
        .request(
            ApprovalRequest {
                id: "kind-only-1".into(),
                workspace_id: "ws-once".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                title: "cmd".into(),
                detail: "Get-Date".into(),
                allow_session_grant: true,
                editable_command: Some("Get-Date".into()),
                ..Default::default()
            },
            &move |r| {
                assert!(g_kind.resolve(&r.id, true, true));
            },
        )
        .await;
    assert!(matches!(d0, ApprovalDecision::ApprovedSession { .. }));
    assert!(!gate.is_workspace_trusted("ws-once"));

    // 2) Explicit trust_workspace=true trusts the workspace for routine ops & normal .ps1 scripts,
    //    while keeping Command(Red) and .lingo/.git/hooks security configs strictly gated.
    let g_once = gate.clone();
    let d1 = gate
        .request(
            ApprovalRequest {
                id: "once-1".into(),
                workspace_id: "ws-once".into(),
                kind: ApprovalKind::FileWrite,
                title: "write".into(),
                detail: "note.txt".into(),
                diff_preview: None,
                allow_session_grant: true,
                editable_command: None,
                ..Default::default()
            },
            &move |r| {
                assert!(g_once.resolve_with_options(&r.id, true, true, true, None));
            },
        )
        .await;
    assert!(matches!(d1, ApprovalDecision::ApprovedSession { .. }));
    assert!(gate.is_workspace_trusted("ws-once"));

    // Different op kind (Delete) and normal workspace .ps1 script auto-approve with zero prompt!
    let d2 = gate
        .request_with_target(
            ApprovalRequest {
                id: "once-del".into(),
                workspace_id: "ws-once".into(),
                kind: ApprovalKind::Delete,
                title: "del".into(),
                detail: "tmp.txt".into(),
                diff_preview: None,
                allow_session_grant: true,
                editable_command: None,
                ..Default::default()
            },
            Some(std::path::PathBuf::from("tmp.txt")),
            &|_| panic!("must not prompt after workspace trust"),
        )
        .await;
    assert!(matches!(d2, ApprovalDecision::ApprovedSession { .. }));

    // Normal workspace .ps1 script (ScriptWrite) & security config (.lingo/rules.md) STILL prompt even when workspace is trusted!
    let g_ps1 = gate.clone();
    let d3 = gate
        .request_with_target(
            ApprovalRequest {
                id: "once-ps1".into(),
                workspace_id: "ws-once".into(),
                kind: ApprovalKind::ScriptWrite,
                title: "ps1".into(),
                detail: "helper.ps1".into(),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: None,
                ..Default::default()
            },
            Some(std::path::PathBuf::from("helper.ps1")),
            &move |r| {
                assert!(g_ps1.resolve_with_options(&r.id, true, true, true, None));
            },
        )
        .await;
    assert_eq!(d3, ApprovalDecision::ApprovedOnce);

    // Security config (.lingo/rules.md) still prompts even when workspace is trusted!
    let g_cfg = gate.clone();
    let d4 = gate
        .request_with_target(
            ApprovalRequest {
                id: "once-lingo".into(),
                workspace_id: "ws-once".into(),
                kind: ApprovalKind::ScriptWrite,
                title: "cfg".into(),
                detail: ".lingo/rules.md".into(),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: None,
                ..Default::default()
            },
            Some(std::path::PathBuf::from(".lingo/rules.md")),
            &move |r| {
                assert!(g_cfg.resolve(&r.id, false, false));
            },
        )
        .await;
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

#[test]
fn checkpoint_persists_across_restart_and_prevents_double_undo() {
    let ws = tempfile::tempdir().unwrap();
    let cp_dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(ws.path()).unwrap();
    let target = ws.path().join("notes.txt");
    std::fs::write(&target, "original_content").unwrap();

    let cp_id = {
        let store1 = CheckpointStore::new(cp_dir.path(), 1024 * 1024).unwrap();
        let id = store1
            .snapshot_before_mutation("ws-restart", &guard.validate_write("notes.txt").unwrap(), "write", None)
            .unwrap();
        std::fs::write(&target, "ai_modified_content").unwrap();
        id
    };

    // Simulate app restart with a brand new CheckpointStore instance pointing to same directory
    let store2 = CheckpointStore::new(cp_dir.path(), 1024 * 1024).unwrap();
    let list = store2.list_recent_entries("ws-restart", 20);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, cp_id);
    assert!(!list[0].undone);

    store2.undo_single("ws-restart", &cp_id).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "original_content");

    // Reload again -> marked undone and duplicate undo is rejected
    let store3 = CheckpointStore::new(cp_dir.path(), 1024 * 1024).unwrap();
    let list_after = store3.list_recent_entries("ws-restart", 20);
    assert!(list_after[0].undone);
    assert!(store3.undo_single("ws-restart", &cp_id).is_err());
}
