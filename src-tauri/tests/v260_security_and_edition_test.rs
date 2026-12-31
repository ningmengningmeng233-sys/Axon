//! v2.6.0 接线安全边界、非桌面零提权、草稿防回收与双轨版别集成回归测试（P0-03 / P0-07 / P2-04）。

use axon_core::ipc_error::FusionErrorCode;
use axon_desktop_lib::mcp::tools::TOOL_NAMES;
use axon_desktop_lib::security::window_origin::{
    verify_app_window_origin, verify_main_only_window_origin,
};
use axon_desktop_lib::updater::edition::{
    current_edition_marker, detect_binary_edition, BuildEdition, CURRENT_EDITION,
};
use axon_desktop_lib::{
    AppRuntimeState, EVENT_DASHBOARD_CLOSE_CHECK, EVENT_DASHBOARD_RULES_NAV,
};

#[test]
fn non_desktop_mcp_and_events_preserve_zero_privilege_escalation() {
    // MCP 暴露工具面严守 31 项，绝不向外部 MCP/网页桥/远程工具暴露规则或多开写权限
    assert_eq!(TOOL_NAMES.len(), 31);
    for tool in TOOL_NAMES {
        assert!(
            !tool.contains("agent_rules") && !tool.contains("multi_instance"),
            "MCP tool surface must NEVER expose rules or multi-instance tool: {}",
            tool
        );
    }

    assert_eq!(EVENT_DASHBOARD_RULES_NAV, "dashboard://rules-nav");
    assert_eq!(EVENT_DASHBOARD_CLOSE_CHECK, "dashboard://close-check");
}

#[test]
fn window_origin_acl_enforces_strict_main_only_and_dash_only_bundled_origins() {
    // MainOnly：仅允许随包 main (/index.html 或 /)，拒绝 dashboard/ball/approve 与外部 HTTPS
    assert!(verify_main_only_window_origin(
        "main",
        "http://tauri.localhost/index.html",
        false,
        "denied",
        FusionErrorCode::Denied,
    )
    .is_ok());
    assert!(verify_main_only_window_origin(
        "main",
        "tauri://localhost/",
        false,
        "denied",
        FusionErrorCode::Denied,
    )
    .is_ok());

    for (bad_label, bad_url) in [
        ("dashboard", "http://tauri.localhost/dashboard.html"),
        ("ball", "http://tauri.localhost/ball.html"),
        ("ball-menu", "http://tauri.localhost/ball-menu.html"),
        ("edge-dock", "http://tauri.localhost/edge-dock.html"),
        ("approve", "http://tauri.localhost/approve.html"),
        ("main", "http://tauri.localhost/dashboard.html"),
        ("main", "https://attacker.example/index.html"),
        ("main", "http://localhost:1420/index.html"), // release 模式拒绝 dev 端口
    ] {
        assert!(
            verify_main_only_window_origin(
                bad_label,
                bad_url,
                false,
                "denied",
                FusionErrorCode::Denied,
            )
            .is_err(),
            "MainOnly must reject label={} url={}",
            bad_label,
            bad_url
        );
    }

    // DashOnly（allow_main=false）：仅允许随包 dashboard (/dashboard.html)
    assert!(verify_app_window_origin(
        "dashboard",
        "http://tauri.localhost/dashboard.html",
        false,
        false,
        "denied",
        FusionErrorCode::Denied,
    )
    .is_ok());
    for (bad_label, bad_url) in [
        ("main", "http://tauri.localhost/index.html"),
        ("ball", "http://tauri.localhost/ball.html"),
        ("approve", "http://tauri.localhost/approve.html"),
        ("dashboard", "http://tauri.localhost/index.html"),
        ("dashboard", "https://evil.example/dashboard.html"),
    ] {
        assert!(
            verify_app_window_origin(
                bad_label,
                bad_url,
                false,
                false,
                "denied",
                FusionErrorCode::Denied,
            )
            .is_err(),
            "DashOnly must reject label={} url={}",
            bad_label,
            bad_url
        );
    }
}

#[test]
fn runtime_snapshot_and_edition_marker_match_compile_features() {
    let ws = tempfile::tempdir().expect("tempdir");
    let st = AppRuntimeState::new_for_test(ws.path());
    let snap = st.snapshot();

    assert_eq!(snap.build_edition, CURRENT_EDITION.as_str());
    assert_eq!(snap.feat_agent_rules, cfg!(feature = "agent-rules"));
    assert_eq!(snap.feat_multi_instance, cfg!(feature = "multi-instance"));

    let marker = current_edition_marker();
    assert_eq!(detect_binary_edition(marker), Some(CURRENT_EDITION));
    assert_ne!(detect_binary_edition(marker), Some(CURRENT_EDITION.other()));

    // 双标记并存（身份冲突）必须 fail-closed 返回 None
    let mut mixed = BuildEdition::Lite.marker_bytes_vec();
    mixed.extend_from_slice(&BuildEdition::Full.marker_bytes_vec());
    assert_eq!(detect_binary_edition(&mixed), None);
}

#[cfg(feature = "agent-rules")]
#[test]
fn agent_rules_nav_token_dedup_consume_and_draft_reclaim_protection() {
    use axon_desktop_lib::agent_rules::draft::{DraftCloseAckRequest, DraftSyncRequest};

    let ws = tempfile::tempdir().expect("tempdir");
    let st = AppRuntimeState::new_for_test(ws.path());

    // 1. 一次性导航令牌去重与领取即毁
    let _first = st
        .agent_rules
        .set_dashboard_rules_nav(Some("inst-old".into()), None);
    let _second = st
        .agent_rules
        .set_dashboard_rules_nav(Some("inst-new".into()), Some("target-1".into()));
    let consumed = st
        .agent_rules
        .consume_dashboard_rules_nav()
        .expect("latest nav hint must be consumable once");
    assert_eq!(consumed.instance_id.as_deref(), Some("inst-new"));
    assert_eq!(consumed.target_id.as_deref(), Some("target-1"));
    assert!(
        st.agent_rules.consume_dashboard_rules_nav().is_none(),
        "second consume must return None"
    );

    // 2. 草稿进入脏态后开启 15s 销毁保护，IME 组字中拒关，清空后释放保护
    assert!(!st.agent_rules.has_protected_draft());
    let sync = st
        .agent_rules
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 1,
            content: "rule draft content".into(),
            dirty: true,
            ime_composing: true,
            persist_enabled: Some(false),
        })
        .expect("draft sync");
    assert!(sync.accepted);
    assert!(st.agent_rules.has_protected_draft());

    let ime_ack = st.agent_rules.draft_close_ack(DraftCloseAckRequest {
        close_req_id: "req-1".into(),
        session_id: "sess-1".into(),
        ack_version: 1,
        allow_hide: true,
        reason: None,
    });
    assert!(
        !ime_ack.can_hide,
        "IME composing must prevent dashboard hide"
    );

    // 结束组字后允许隐藏但继续保持 15s 销毁保护（因为 dirty 仍为 true）
    let _ = st
        .agent_rules
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 2,
            content: "rule draft content!".into(),
            dirty: true,
            ime_composing: false,
            persist_enabled: Some(false),
        })
        .expect("draft sync v2");
    let dirty_ack = st.agent_rules.draft_close_ack(DraftCloseAckRequest {
        close_req_id: "req-2".into(),
        session_id: "sess-1".into(),
        ack_version: 2,
        allow_hide: true,
        reason: None,
    });
    assert!(dirty_ack.can_hide);
    assert!(dirty_ack.protected_from_reclaim);
    assert!(st.agent_rules.has_protected_draft());

    // 主动清理草稿后释放 15s 销毁保护
    let cleared = st
        .agent_rules
        .draft_clear("sess-1", 2)
        .expect("draft clear");
    assert!(cleared.cleared);
    assert!(!st.agent_rules.has_protected_draft());
}

#[cfg(feature = "multi-instance")]
#[test]
fn multi_instance_summary_projection_contains_zero_sensitive_fields() {
    use axon_desktop_lib::multi_instance::{InstanceRuntimeStatus, InstanceSummaryItem};

    let item = InstanceSummaryItem {
        instance_id: "11111111-1111-4111-8111-111111111111".into(),
        adapter_id: "codex".into(),
        display_index: 2,
        status: InstanceRuntimeStatus::Stopped,
        rules_capable: true,
    };
    let val = serde_json::to_value(&item).expect("serialize summary");
    let obj = val.as_object().expect("summary must be JSON object");
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "adapter_id",
            "display_index",
            "instance_id",
            "rules_capable",
            "status"
        ]
    );
}
