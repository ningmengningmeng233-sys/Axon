#![cfg(feature = "private-ext")]

use axon_desktop_lib::config::WebQuotaConfig;
use axon_desktop_lib::security::approval::{
    ApprovalDecision, ApprovalGate, ApprovalKind, ApprovalRequest, PlanApprovalBinding,
    VerifiedApprovalFacts,
};
use axon_desktop_lib::security::cmd_guard::RiskLevel;
use axon_desktop_lib::webquota::client_tx::{
    ClientAction, ClientAttachConfig, ClientTargetId, ClientTargetPaths, ClientTxCoordinator,
    FusionErrorCode, PreparedClientPlan,
};
use axon_desktop_lib::webquota::metrics::{InstanceRef, WqAction};
use axon_desktop_lib::webquota::relay::WebQuotaRemoteGate;
use axon_desktop_lib::webquota::route::{
    ReadyAcceptOutcome, ReadyRole, ReadyChannelState, ReadyV1, WebQuotaMode,
};
use axon_desktop_lib::webquota::WebQuotaManager;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

fn all_slot_keys_for_short_id(short_id: &str) -> Vec<String> {
    let mut keys = Vec::with_capacity(24);
    let efforts = ["", "-low", "-medium", "-high", "-minimal", "-xhigh"];
    for eff in efforts {
        keys.push(format!("agy-ext-{}{}", short_id, eff));
    }
    for eff in efforts {
        keys.push(format!("agy-ext--exec-{}{}", short_id, eff));
    }
    for win in [0, 1] {
        for eff in efforts {
            keys.push(format!("agy-ext--exec-{}{}--window{}", short_id, eff, win));
        }
    }
    keys
}

async fn approve_plan(gate: &ApprovalGate, plan: &PreparedClientPlan, req_id: &str) {
    let binding = PlanApprovalBinding {
        plan_id: plan.plan_id.clone(),
        plan_digest: plan.plan_digest,
        instance_id: plan.instance_id.clone(),
        epoch: plan.epoch,
        expires_at_unix_ms: plan.expires_at_unix_ms,
    };
    let req = ApprovalRequest {
        id: req_id.to_string(),
        kind: ApprovalKind::FileWrite,
        title: "Gate2 Probe".to_string(),
        detail: "Gate2 Probe".to_string(),
        verified_facts: VerifiedApprovalFacts {
            risk_level: RiskLevel::Yellow,
            ..Default::default()
        },
        ..Default::default()
    };
    let gate_cb = gate.clone();
    let dec = gate
        .request_plan_approval(
            req,
            binding,
            Duration::from_secs(5),
            &move |r| {
                gate_cb.resolve(&r.id, true, false);
            },
        )
        .await;
    assert_eq!(dec, ApprovalDecision::ApprovedOnce);
}

#[tokio::test]
async fn partial_write_failure_on_withdraw_rolls_back_first_file_and_releases_locks() {
    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("state");
    let client_dir = tmp.path().join("AGY Lab");
    fs::create_dir_all(&client_dir).unwrap();
    let conn_path = client_dir.join("model-connections.json");
    let slots_path = client_dir.join("native-model-slots.json");
    fs::write(&conn_path, b"[\n  {\"id\":\"user-keep\",\"model\":\"claude\"}\n]\n").unwrap();
    fs::write(&slots_path, b"{\"officialSlots\":{}}\n").unwrap();

    let coord = ClientTxCoordinator::new(&state_dir, "inst-rollback")
        .with_lock_timeout(Duration::from_millis(500));
    let gate = ApprovalGate::new_default();
    let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);
    let cfg = ClientAttachConfig {
        relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
        api_key: "sk-probe".to_string(),
        models: vec!["gemini-4-neon".to_string()],
    };

    let attach_plan = coord
        .preview(
            &paths,
            ClientAction::Attach,
            Some(&cfg),
            Some("http://127.0.0.1:18084/v1"),
            None,
            None,
        )
        .unwrap();
    approve_plan(&gate, &attach_plan, "req-rb-attach").await;
    coord
        .commit_with_receipt(&gate, &attach_plan.plan_id, "req-rb-attach")
        .unwrap();

    let mut slots_obj = serde_json::Map::new();
    slots_obj.insert("officialSlots".into(), serde_json::json!({}));
    for k in all_slot_keys_for_short_id("axonwebquota") {
        slots_obj.insert(k, serde_json::json!({"model": "gemini-4-neon"}));
    }
    let slots_with_orphans = serde_json::to_vec_pretty(&serde_json::Value::Object(slots_obj)).unwrap();
    fs::write(&slots_path, &slots_with_orphans).unwrap();
    let attached_conn_bytes = fs::read(&conn_path).unwrap();

    let withdraw_plan = coord
        .preview(&paths, ClientAction::Withdraw, None, None, None, None)
        .unwrap();
    assert_eq!(
        withdraw_plan.preview.change_count, 2,
        "Withdraw with orphans must plan 2 file mutations"
    );
    approve_plan(&gate, &withdraw_plan, "req-rb-withdraw-1").await;

    fs::remove_file(&slots_path).unwrap();
    fs::create_dir_all(&slots_path).unwrap();

    let res1 = coord.commit_with_receipt(&gate, &withdraw_plan.plan_id, "req-rb-withdraw-1");
    assert!(res1.is_err(), "commit must fail when 2nd target file is a directory");
    assert_eq!(
        fs::read(&conn_path).unwrap(),
        attached_conn_bytes,
        "1st file must roll back to pre-Withdraw bytes after 2nd file fails"
    );

    fs::remove_dir(&slots_path).unwrap();
    fs::write(&slots_path, &slots_with_orphans).unwrap();
    let withdraw_plan2 = coord
        .preview(&paths, ClientAction::Withdraw, None, None, None, None)
        .unwrap();
    approve_plan(&gate, &withdraw_plan2, "req-rb-withdraw-2").await;
    let res2 = coord.commit_with_receipt(&gate, &withdraw_plan2.plan_id, "req-rb-withdraw-2");
    assert!(
        res2.is_ok(),
        "subsequent commit after rolled-back failure must acquire locks cleanly: {res2:?}"
    );
}

#[tokio::test]
async fn multi_target_concurrent_commits_never_poison_or_corrupt() {
    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("state");
    let lab_dir = tmp.path().join("Lab");
    let orig_dir = tmp.path().join("Original");
    fs::create_dir_all(&lab_dir).unwrap();
    fs::create_dir_all(&orig_dir).unwrap();

    let lab_conn = lab_dir.join("model-connections.json");
    let orig_conn = orig_dir.join("model-connections.json");
    fs::write(&lab_conn, b"[]").unwrap();
    fs::write(&orig_conn, b"[]").unwrap();

    let coord = Arc::new(
        ClientTxCoordinator::new(&state_dir, "inst-conc")
            .with_lock_timeout(Duration::from_secs(3)),
    );
    let gate = Arc::new(ApprovalGate::new_default());
    let cfg = ClientAttachConfig {
        relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
        api_key: "sk-probe".to_string(),
        models: vec!["gemini-4-neon".to_string()],
    };

    let p_lab = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &lab_conn);
    let p_orig = ClientTargetPaths::from_connections_path(ClientTargetId::Original, &orig_conn);

    let plan_lab = coord
        .preview(&p_lab, ClientAction::Attach, Some(&cfg), Some("http://127.0.0.1:18084/v1"), None, None)
        .unwrap();
    let plan_orig = coord
        .preview(&p_orig, ClientAction::Attach, Some(&cfg), Some("http://127.0.0.1:18084/v1"), None, None)
        .unwrap();

    approve_plan(&gate, &plan_lab, "req-conc-lab").await;
    approve_plan(&gate, &plan_orig, "req-conc-orig").await;

    let c1 = Arc::clone(&coord);
    let g1 = Arc::clone(&gate);
    let id1 = plan_lab.plan_id.clone();
    let h1 = tokio::task::spawn_blocking(move || c1.commit_with_receipt(&g1, &id1, "req-conc-lab"));

    let c2 = Arc::clone(&coord);
    let g2 = Arc::clone(&gate);
    let id2 = plan_orig.plan_id.clone();
    let h2 = tokio::task::spawn_blocking(move || c2.commit_with_receipt(&g2, &id2, "req-conc-orig"));

    let r1 = h1.await.unwrap();
    let r2 = h2.await.unwrap();
    assert!(r1.is_ok(), "Lab commit failed: {r1:?}");
    assert!(r2.is_ok(), "Original commit failed: {r2:?}");
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&lab_conn).unwrap()).is_ok());
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&orig_conn).unwrap()).is_ok());
}

#[test]
fn attached_readonly_mode_rejects_unauthorized_mutations_and_isolates_epochs() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = WebQuotaManager::new_for_instance(
        "inst-att",
        None,
        Some(tmp.path().to_path_buf()),
        Arc::new(WebQuotaRemoteGate::default()),
    );
    let epoch = mgr.route_table().next_epoch();
    mgr.route_table().set_mode(WebQuotaMode::Attached);

    let mut tracker = ReadyChannelState::new("inst-att", epoch);
    let ready = ReadyV1 {
        schema: 1,
        instance_id: "inst-att".to_string(),
        epoch,
        role: ReadyRole::Relay,
        seq: 1,
        port: 18084,
        capabilities: vec!["attached_external".to_string()],
    };
    assert_eq!(tracker.ingest(ready.clone()), ReadyAcceptOutcome::Accepted);
    assert_eq!(
        tracker.ingest(ReadyV1 { epoch: epoch.saturating_sub(1), ..ready.clone() }),
        ReadyAcceptOutcome::DroppedStaleEpoch
    );
    assert_eq!(
        tracker.ingest(ReadyV1 { instance_id: "other".into(), ..ready.clone() }),
        ReadyAcceptOutcome::DroppedWrongInstance
    );

    let snap = mgr.build_wq_snapshot(&WebQuotaConfig::default(), "inst-att").unwrap();
    assert_eq!(snap.mode, WebQuotaMode::Attached);
    assert!(!snap.capability_flags.can_start_stop_engine);
    assert!(!snap.capability_flags.can_toggle_account);

    let inst = InstanceRef { instance_id: "inst-att".into(), epoch };
    for denied_action in [WqAction::Start, WqAction::Stop, WqAction::Enable, WqAction::Disable] {
        let res = mgr.wq_planner().plan(
            &inst,
            WebQuotaMode::Attached,
            epoch,
            denied_action,
            vec!["账号 #0".into()],
            None,
            None,
        );
        assert_eq!(
            res.err().map(|e| e.code),
            Some(FusionErrorCode::Denied),
            "Attached mode must deny {denied_action:?}"
        );
    }
}

#[tokio::test]
async fn execute_verified_plan_does_not_self_deadlock_on_unfinished_journal() {
    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("state");
    let client_dir = tmp.path().join("AGY Lab");
    fs::create_dir_all(&client_dir).unwrap();
    let conn_path = client_dir.join("model-connections.json");
    let slots_path = client_dir.join("native-model-slots.json");
    fs::write(&conn_path, b"[]\n").unwrap();
    fs::write(&slots_path, b"{}\n").unwrap();

    let coord = ClientTxCoordinator::new(&state_dir, "inst-deadlock")
        .with_lock_timeout(Duration::from_millis(300));
    let gate = ApprovalGate::new_default();
    let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);
    let cfg = ClientAttachConfig {
        relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
        api_key: "sk-probe".to_string(),
        models: vec!["gemini-4-neon".to_string()],
    };

    let plan1 = coord
        .preview(&paths, ClientAction::Attach, Some(&cfg), Some("http://127.0.0.1:18084/v1"), None, None)
        .unwrap();
    let plan2 = coord
        .preview(&paths, ClientAction::Attach, Some(&cfg), Some("http://127.0.0.1:18084/v1"), None, None)
        .unwrap();
    approve_plan(&gate, &plan1, "req-dl-1").await;
    approve_plan(&gate, &plan2, "req-dl-2").await;

    let owner_obstacle = coord
        .fusion_root()
        .join("owners")
        .join(format!("{}.json", plan1.target_id));
    fs::create_dir_all(&owner_obstacle).unwrap();

    let res1 = coord.commit_with_receipt(&gate, &plan1.plan_id, "req-dl-1");
    assert!(res1.is_err(), "plan1 should fail at save_owner_ledger");

    fs::remove_dir_all(&owner_obstacle).unwrap();

    let res2 = coord.commit_with_receipt(&gate, &plan2.plan_id, "req-dl-2");
    assert!(
        res2.is_ok(),
        "commit_with_receipt must NOT self-deadlock (FusionErrorCode::Busy) when recovering unfinished journal: {res2:?}"
    );
}
