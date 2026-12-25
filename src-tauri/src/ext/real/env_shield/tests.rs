use super::subscription::infer_country_code_from_name;
use super::*;
use base64::Engine as _;
use std::collections::HashSet;

#[test]
fn manager_persists_nodes_with_encrypted_secrets_and_redacted_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    let mgr = EnvShieldManager::new(shield_dir.clone());

    let snap1 = mgr
        .save_node_or_chain(
            SaveNodeChainReq {
                action: Some("add_static_node".into()),
                node_name: Some("美西静态住宅 #1".into()),
                protocol: Some("socks5".into()),
                server: Some("203.0.113.77".into()),
                port: Some(10800),
                username: Some("res_u1".into()),
                secret: Some("SUPER_SECRET_RES_PW_999".into()),
                expected_country: Some("US".into()),
                ..Default::default()
            },
            None,
        )
        .expect("adding static residential node must succeed");

    assert!(snap1.enabled);
    assert_eq!(snap1.nodes.len(), 1);
    assert_eq!(snap1.nodes[0].name, "美西静态住宅 #1");
    assert_eq!(snap1.slots.len(), 3);

    // Snapshot JSON and topology.json on disk must NEVER contain the plaintext password!
    let snap_json = serde_json::to_string(&snap1).unwrap();
    assert!(!snap_json.contains("SUPER_SECRET_RES_PW_999"));
    let topo_disk = std::fs::read_to_string(shield_dir.join("topology.json")).unwrap();
    assert!(!topo_disk.contains("SUPER_SECRET_RES_PW_999"));
    let sealed_disk = std::fs::read(shield_dir.join("node_secrets.lhsnap")).unwrap();
    assert_eq!(&sealed_disk[..8], b"LHSNAP01");
    assert!(!sealed_disk
        .windows("SUPER_SECRET_RES_PW_999".len())
        .any(|w| w == b"SUPER_SECRET_RES_PW_999"));

    // Reloading manager from disk restores topology and blocks capsule launch while Stopped
    let mgr2 = EnvShieldManager::new(shield_dir);
    let snap2 = mgr2.snapshot(None);
    assert_eq!(snap2.nodes.len(), 1);
    let launch_err = mgr2
        .open_slot_capsule("claude_primary", "browser")
        .expect_err("must block launching browser before channel is Protected");
    assert!(launch_err.to_string().contains("尚未启动"));
}

#[test]
fn parse_subscription_nodes_handles_yaml_base64_and_plaintext_uris() {
    let empty = HashSet::new();
    // 1. Clash/Mihomo YAML subscription (block + inline + unsupported type skipped)
    let yaml = r#"
proxies:
  - name: "日本东京高速"
    type: trojan
    server: jp.example.com
    port: 443
    password: "tr_secret_pw"
  - { name: "美国洛杉矶住宅", type: socks5, server: 198.51.100.12, port: 10808, username: "u1", password: "s5_secret_pw" }
  - { name: "SkipUnsupported", type: hysteria2, server: h2.example.com, port: 443 }
"#;
    let yaml_nodes = parse_subscription_nodes(yaml, &empty);
    assert_eq!(yaml_nodes.len(), 2);
    assert_eq!(yaml_nodes[0].0.protocol, "trojan");
    assert_eq!(yaml_nodes[0].0.expected_country.as_deref(), Some("JP"));
    assert_eq!(yaml_nodes[0].1.as_deref(), Some("tr_secret_pw"));
    assert_eq!(yaml_nodes[1].0.protocol, "socks5");
    assert_eq!(yaml_nodes[1].0.expected_country.as_deref(), Some("US"));
    assert_eq!(yaml_nodes[1].1.as_deref(), Some("s5_secret_pw"));

    // 2. Base64-encoded URI list
    let vmess_json = r#"{"ps":"新加坡中转","add":"sg.example.com","port":8443,"id":"11111111-2222-3333-4444-555555555555"}"#;
    let vmess_uri = format!(
        "vmess://{}",
        base64::engine::general_purpose::STANDARD.encode(vmess_json)
    );
    let ss_cred = base64::engine::general_purpose::STANDARD.encode("aes-256-gcm:ss_pw_123");
    let plain_list = format!(
        "socks5://alice:bobpw@203.0.113.5:1080#US-Home\n{}\nss://{}@kr.example.com:8388#韩国首尔\n",
        vmess_uri, ss_cred
    );
    let b64_sub = base64::engine::general_purpose::STANDARD.encode(&plain_list);
    let b64_nodes = parse_subscription_nodes(&b64_sub, &empty);
    assert_eq!(b64_nodes.len(), 3);
    assert_eq!(b64_nodes[0].0.expected_country.as_deref(), Some("US"));
    assert_eq!(b64_nodes[0].1.as_deref(), Some("bobpw"));
    assert_eq!(b64_nodes[1].0.protocol, "vmess");
    assert_eq!(b64_nodes[1].0.expected_country.as_deref(), Some("SG"));
    assert_eq!(b64_nodes[2].0.protocol, "ss");
    assert_eq!(b64_nodes[2].0.expected_country.as_deref(), Some("KR"));
}

#[tokio::test]
async fn apply_action_import_subscription_fetches_encrypts_and_rejects_empty_body() {
    use axum::{routing::get, Router};

    let app = Router::new()
        .route(
            "/sub",
            get(|| async {
                "proxies:\n  - { name: \"日本高速前置\", type: trojan, server: jp-relay.example.com, port: 443, password: \"SUB_TOP_SECRET_888\" }\n"
            }),
        )
        .route("/empty", get(|| async { "not a valid subscription" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    let mgr = EnvShieldManager::new(shield_dir.clone());

    // Empty/invalid subscription must error and NOT corrupt state
    let err = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("import_subscription".into()),
                subscription_url: Some(format!("http://{}/empty", addr)),
                ..Default::default()
            },
            None,
            false,
            None,
            Some(tmp.path()),
            None,
        )
        .await
        .expect_err("invalid subscription must return error");
    assert!(err.to_string().contains("未从订阅内容中识别到支持的节点"));

    // Valid remote subscription imports cleanly and seals both URL and node password
    let sub_url = format!("http://{}/sub?token=MY_PRIVATE_SUB_TOKEN", addr);
    let snap = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("import_subscription".into()),
                subscription_url: Some(sub_url.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            Some(tmp.path()),
            None,
        )
        .await
        .expect("valid remote subscription must import");
    assert_eq!(snap.nodes.len(), 1);
    assert_eq!(snap.nodes[0].name, "日本高速前置");
    assert_eq!(snap.nodes[0].expected_country.as_deref(), Some("JP"));

    let snap_json = serde_json::to_string(&snap).unwrap();
    assert!(!snap_json.contains("SUB_TOP_SECRET_888"));
    assert!(!snap_json.contains("MY_PRIVATE_SUB_TOKEN"));
    let topo_disk = std::fs::read_to_string(shield_dir.join("topology.json")).unwrap();
    assert!(!topo_disk.contains("SUB_TOP_SECRET_888"));
    assert!(!topo_disk.contains("MY_PRIVATE_SUB_TOKEN"));
    let sealed_disk = std::fs::read(shield_dir.join("node_secrets.lhsnap")).unwrap();
    assert!(!sealed_disk
        .windows("SUB_TOP_SECRET_888".len())
        .any(|w| w == b"SUB_TOP_SECRET_888"));

    srv.abort();
}

#[tokio::test]
async fn bind_chain_preserves_per_slot_bindings_unknown_action_errors_and_delete_unbinds() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = EnvShieldManager::new(tmp.path().join("env_shield"));

    // Starter slots must all initialize with ShieldTierGroup::Unknown (B3)
    let init_snap = mgr.snapshot(None);
    assert!(init_snap
        .slots
        .iter()
        .all(|s| s.last_known_tier == ShieldTierGroup::Unknown));

    // Add node A (US) and node B (JP)
    let s1 = mgr
        .save_node_or_chain(
            SaveNodeChainReq {
                action: Some("add_static_node".into()),
                node_name: Some("US-Res-A".into()),
                protocol: Some("socks5".into()),
                server: Some("203.0.113.11".into()),
                port: Some(1080),
                expected_country: Some("US".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let node_a = s1.nodes[0].id.clone();
    let s2 = mgr
        .save_node_or_chain(
            SaveNodeChainReq {
                action: Some("add_static_node".into()),
                node_name: Some("JP-Res-B".into()),
                protocol: Some("socks5".into()),
                server: Some("203.0.113.22".into()),
                port: Some(1080),
                expected_country: Some("JP".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let node_b = s2.nodes[1].id.clone();

    // Bind claude_primary -> node_a, codex_primary -> node_b
    mgr.apply_action(
        SaveNodeChainReq {
            action: Some("bind_slot_node".into()),
            slot_id: Some("claude_primary".into()),
            landing_node_id: Some(node_a.clone()),
            ..Default::default()
        },
        None,
        false,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    mgr.apply_action(
        SaveNodeChainReq {
            action: Some("bind_slot_node".into()),
            slot_id: Some("codex_primary".into()),
            landing_node_id: Some(node_b.clone()),
            ..Default::default()
        },
        None,
        false,
        None,
        None,
        None,
    )
    .await
    .unwrap();

    // B2: bind_chain (node_a -> node_b) WITHOUT slot_id MUST NOT overwrite claude_primary or codex_primary!
    let chained = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("bind_chain".into()),
                front_node_id: Some(node_a.clone()),
                landing_node_id: Some(node_b.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        chained
            .slots
            .iter()
            .find(|s| s.slot_id == "claude_primary")
            .unwrap()
            .bound_node_id
            .as_deref(),
        Some(node_a.as_str())
    );
    assert_eq!(
        chained
            .slots
            .iter()
            .find(|s| s.slot_id == "codex_primary")
            .unwrap()
            .bound_node_id
            .as_deref(),
        Some(node_b.as_str())
    );
    assert_eq!(
        chained
            .nodes
            .iter()
            .find(|n| n.id == node_b)
            .unwrap()
            .dialer_proxy_id
            .as_deref(),
        Some(node_a.as_str())
    );

    // M8: unknown action MUST return explicit error
    let unk_err = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("totally_unknown_action".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect_err("unknown action must error");
    assert!(unk_err.to_string().contains("不支持的环境防护操作类型"));

    // M2: delete_node(node_b) MUST set codex_primary.bound_node_id = None (NEVER silently rebind to node_a!)
    let after_del = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("delete_node".into()),
                landing_node_id: Some(node_b.clone()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        after_del
            .slots
            .iter()
            .find(|s| s.slot_id == "codex_primary")
            .unwrap()
            .bound_node_id,
        None
    );

    // B1: reset_cli_preserve_assets and restore_cli_backup MUST reject GeminiWeb
    let gw_err = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("reset_cli_preserve_assets".into()),
                slot_id: Some("gemini_wq_1".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect_err("GeminiWeb reset must be rejected");
    assert!(gw_err.to_string().contains("Gemini 网页额度槽位"));
}

#[tokio::test]
async fn start_channels_errors_when_all_slots_unbound_and_multi_account_auto_creates_slots() {
    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    let mgr = EnvShieldManager::new(shield_dir.clone());

    // M8: start_channels with zero bound slots returns explicit error
    let err = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("start_channels".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect_err("start_channels with no bound slot must fail");
    assert!(err.to_string().contains("请先给至少一个账号槽位选择节点"));

    // B3: multi-account GeminiWeb sync auto-creates independent slots instead of collapsing onto slot #1!
    let mk_payload = |authuser: u32, label: &str| crate::webquota::session::WebQuotaSessionPayload {
        authuser,
        label: label.to_string(),
        account_id: None,
        cookies: vec![crate::webquota::session::SessionCookie {
            name: "__Secure-1PSID".to_string(),
            value: format!("psid_{}", authuser),
            domain: ".google.com".to_string(),
            path: "/".to_string(),
        }],
    };
    assert!(mgr
        .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Ultra)
        .is_ok());
    assert!(mgr
        .verify_gemini_web_session_sync(mk_payload(1, "bob@gmail.com"), ShieldTierGroup::Free)
        .is_ok());

    let snap = mgr.snapshot(None);
    let alice = snap.slots.iter().find(|s| s.label == "alice@gmail.com").unwrap();
    let bob = snap.slots.iter().find(|s| s.label == "bob@gmail.com").unwrap();
    assert_ne!(alice.slot_id, bob.slot_id);
    assert_ne!(alice.dedicated_port, bob.dedicated_port);
    assert!(alice.active_alert.is_none());
    assert!(bob.active_alert.is_none());

    // B3: Ultra -> Free freezes alice, then unfreeze_slot resets tier to Unknown so Free sync succeeds!
    let freeze_err = mgr
        .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Free)
        .expect_err("Ultra -> Free must freeze");
    assert!(freeze_err.contains("已冻结覆盖"));

    mgr.apply_action(
        SaveNodeChainReq {
            action: Some("unfreeze_slot".into()),
            slot_id: Some(alice.slot_id.clone()),
            ..Default::default()
        },
        None,
        false,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let after_unfreeze = mgr.snapshot(None);
    let alice_unfrozen = after_unfreeze
        .slots
        .iter()
        .find(|s| s.slot_id == alice.slot_id)
        .unwrap();
    assert_eq!(alice_unfrozen.last_known_tier, ShieldTierGroup::Unknown);
    assert!(alice_unfrozen.active_alert.is_none());
    assert!(mgr
        .verify_gemini_web_session_sync(mk_payload(0, "alice@gmail.com"), ShieldTierGroup::Free)
        .is_ok());
}

#[test]
fn country_inference_word_boundaries_and_corrupt_state_backup() {
    // M12: word-boundary inference prevents Ukraine->UK, Seaside->SEA, France->FRA
    assert_eq!(infer_country_code_from_name("Ukraine-Node-01"), None);
    assert_eq!(infer_country_code_from_name("Seaside-Tunnel"), None);
    assert_eq!(infer_country_code_from_name("France-Paris-01").as_deref(), Some("FR"));
    assert_eq!(infer_country_code_from_name("UK-London-02").as_deref(), Some("GB"));
    assert_eq!(infer_country_code_from_name("US-SEA-03").as_deref(), Some("US"));
    assert_eq!(infer_country_code_from_name("DE-FRA-04").as_deref(), Some("DE"));

    // M9: corrupt topology.json & node_secrets.lhsnap are backed up to .corrupt.<ts>.bak instead of silently wiped
    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    std::fs::create_dir_all(&shield_dir).unwrap();
    std::fs::write(shield_dir.join("topology.json"), b"{invalid json!!!").unwrap();
    std::fs::write(shield_dir.join("node_secrets.lhsnap"), b"corrupt_blob").unwrap();

    let _mgr = EnvShieldManager::new(shield_dir.clone());
    let entries: Vec<String> = std::fs::read_dir(&shield_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        entries
            .iter()
            .any(|n| n.starts_with("topology.json.corrupt.") && n.ends_with(".bak")),
        "corrupt topology.json must be backed up, got: {:?}",
        entries
    );
    assert!(
        entries
            .iter()
            .any(|n| n.starts_with("node_secrets.lhsnap.corrupt.") && n.ends_with(".bak")),
        "corrupt node_secrets.lhsnap must be backed up, got: {:?}",
        entries
    );

    // M5: subscription parsing extracts TLS/SNI/WS/flow/skip-cert-verify & skips missing-credential nodes
    let empty = HashSet::new();
    let uri_list = concat!(
        "vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=tls&sni=sni.example.com&type=ws&path=%2Fws&host=h.example.com&flow=xtls-rprx-vision&allowInsecure=1#US-VLESS\n",
        "vless://no-uuid.example.com:443#BrokenVLESS\n",
        "trojan://tr_pw_99@tr.example.com:443?sni=tr.sni.net#JP-Trojan\n"
    );
    let parsed = parse_subscription_nodes(uri_list, &empty);
    assert_eq!(parsed.len(), 2, "broken vless without uuid must be skipped");
    assert_eq!(parsed[0].0.tls, Some(true));
    assert_eq!(parsed[0].0.sni.as_deref(), Some("sni.example.com"));
    assert_eq!(parsed[0].0.network.as_deref(), Some("ws"));
    assert_eq!(parsed[0].0.ws_path.as_deref(), Some("/ws"));
    assert_eq!(parsed[0].0.ws_host.as_deref(), Some("h.example.com"));
    assert_eq!(parsed[0].0.flow.as_deref(), Some("xtls-rprx-vision"));
    assert_eq!(parsed[0].0.skip_cert_verify, Some(true));
    assert_eq!(parsed[1].0.sni.as_deref(), Some("tr.sni.net"));
}

#[tokio::test]
async fn r2_2_cli_reset_and_restore_target_slot_isolated_home_only() {
    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    let mgr = EnvShieldManager::new(shield_dir.clone());

    // Uninitialized slot isolated home returns honest error (never touches global ~/.claude)
    let init_err = mgr
        .apply_action(
            SaveNodeChainReq {
                action: Some("reset_cli_preserve_assets".into()),
                slot_id: Some("claude_primary".into()),
                ..Default::default()
            },
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .expect_err("uninitialized slot cli_home must not touch global ~/.claude");
    assert!(init_err.to_string().contains("专属终端隔离目录尚未登录初始化"));

    // Seed isolated slot CLI home with credentials + user assets
    let slot_claude_dir = shield_dir.join("cli_homes").join("claude_primary").join("claude");
    std::fs::create_dir_all(slot_claude_dir.join("projects")).unwrap();
    std::fs::write(
        slot_claude_dir.join(".credentials.json"),
        br#"{"token":"sec123"}"#,
    )
    .unwrap();
    std::fs::write(slot_claude_dir.join("CLAUDE.md"), b"# My rules").unwrap();
    std::fs::write(slot_claude_dir.join("projects").join("chat.jsonl"), b"{}").unwrap();

    mgr.apply_action(
        SaveNodeChainReq {
            action: Some("reset_cli_preserve_assets".into()),
            slot_id: Some("claude_primary".into()),
            ..Default::default()
        },
        None,
        false,
        None,
        None,
        None,
    )
    .await
    .expect("isolated slot reset must succeed");

    assert!(!slot_claude_dir.join(".credentials.json").exists());
    assert!(slot_claude_dir.join("CLAUDE.md").exists());
    assert!(slot_claude_dir.join("projects").join("chat.jsonl").exists());

    // Restore backup recovers credentials into the exact same isolated slot CLI home
    mgr.apply_action(
        SaveNodeChainReq {
            action: Some("restore_cli_backup".into()),
            slot_id: Some("claude_primary".into()),
            ..Default::default()
        },
        None,
        false,
        None,
        None,
        None,
    )
    .await
    .expect("isolated slot restore must succeed");
    assert_eq!(
        std::fs::read_to_string(slot_claude_dir.join(".credentials.json")).unwrap(),
        r#"{"token":"sec123"}"#
    );
}
