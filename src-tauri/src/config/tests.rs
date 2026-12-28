use super::secrets_iface::{KeyringBackend, KeyringStoreWithBackend};
use super::*;
use crate::AppError;
use base64::Engine as _;
use std::collections::HashMap;
use std::fs;

#[test]
fn legacy_config_json_deserializes_with_all_new_merge_defaults() {
    let legacy_json = r#"{
        "port": 3999,
        "tunnel_kind": "ngrok",
        "skin": "plasma",
        "theme": "obsidian",
        "auto_connect": true
    }"#;
    let cfg: AppConfig =
        serde_json::from_slice(legacy_json.as_bytes()).expect("legacy AppConfig");
    assert_eq!(cfg.port, 3999);
    assert_eq!(cfg.tunnel_kind, TunnelKind::Ngrok);
    assert_eq!(cfg.window_behavior, WindowBehavior::Normal);
    assert_eq!(cfg.toggle_panel_shortcut, "Ctrl+Shift+Space");
    assert!(!cfg.edge_dock_enabled);
    assert_eq!(cfg.edge_dock_side, "right");
    assert!(cfg.auto_reconnect_tunnel);
    assert_eq!(cfg.last_active_tunnel_kind, None);
    assert_eq!(cfg.panel_bounds, None);
    assert_eq!(cfg.appearance.theme_preset, "obsidian-prism");
    assert_eq!(cfg.appearance.glass_opacity, 95);
    assert_eq!(cfg.appearance.glass_blur, 18);
    assert_eq!(cfg.appearance.ui_zoom, 100);
    assert_eq!(cfg.appearance.windows_backdrop, WindowsBackdrop::Acrylic);
    assert_eq!(cfg.appearance.background_opacity, 28);
    assert_eq!(cfg.monitor.currency, CurrencyCode::CNY);
    assert_eq!(cfg.monitor.default_period, UsagePeriodKey::Today);
    assert_eq!(cfg.monitor.refresh_interval_sec, 300);
    assert_eq!(cfg.monitor.home_modules.len(), 5);
}

#[test]
fn appearance_and_monitor_patches_clamp_and_clear_nullable_fields() {
    let mut app = AppearanceConfig::default();
    let patch: AppearancePatch = serde_json::from_str(
        r#"{"glass_opacity": 200, "glass_blur": 99, "ui_zoom": 50, "accent_color": " #ff8800 ", "background_image_rev": " bg_0123456789abcdef "}"#,
    )
    .unwrap();
    app.apply_patch(patch);
    assert_eq!(app.glass_opacity, 100);
    assert_eq!(app.glass_blur, 64);
    assert_eq!(app.ui_zoom, 75);

    let zoom_high: AppearancePatch =
        serde_json::from_slice(r#"{"ui_zoom": 220}"#.as_bytes()).unwrap();
    app.apply_patch(zoom_high);
    assert_eq!(app.ui_zoom, 150);

    let mut cfg_sync = AppConfig::default();
    cfg_sync.apply_appearance_patch(AppearancePatch {
        theme_preset: Some("daylight-crystal".into()),
        ..Default::default()
    });
    assert_eq!(cfg_sync.normalized_theme(), "light");
    cfg_sync.apply_appearance_patch(AppearancePatch {
        theme_preset: Some("smoked-glass".into()),
        ..Default::default()
    });
    assert_eq!(cfg_sync.normalized_theme(), "dark");
    assert_eq!(app.accent_color.as_deref(), Some("#ff8800"));
    assert_eq!(
        app.background_image_rev.as_deref(),
        Some("bg_0123456789abcdef")
    );

    let clear_patch: AppearancePatch = serde_json::from_str(
        r#"{"accent_color": null, "background_image_rev": null}"#,
    )
    .unwrap();
    app.apply_patch(clear_patch);
    assert_eq!(app.accent_color, None);
    assert_eq!(app.background_image_rev, None);

    let bad_rev_patch: AppearancePatch = serde_json::from_str(
        r#"{"background_image_rev": "../etc/passwd"}"#,
    )
    .unwrap();
    app.apply_patch(bad_rev_patch);
    assert_eq!(app.background_image_rev, None);

    let mut mon = MonitorConfig::default();
    let mon_patch: MonitorConfigPatch = serde_json::from_str(
        r#"{"currency": "USD", "refresh_interval_sec": 5, "default_period": "last30d"}"#,
    )
    .unwrap();
    mon.apply_patch(mon_patch);
    assert_eq!(mon.currency, CurrencyCode::USD);
    assert_eq!(mon.refresh_interval_sec, 15);
    assert_eq!(mon.default_period, UsagePeriodKey::Last30d);
}

#[test]
fn bg_image_validation_and_legacy_config_migration_work() {
    let valid_webp = b"RIFF\x12\x00\x00\x00WEBPVP8 \x00\x00\x00\x00";
    let valid_url = format!(
        "data:image/webp;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(valid_webp)
    );
    let (decoded, mime) = decode_and_validate_bg_data_url(&valid_url).unwrap();
    assert_eq!(mime, "image/webp");
    assert_eq!(decoded, valid_webp);

    // Reject SVG/HTML masquerading as PNG
    let fake_png = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(b"<svg onload=alert(1)>")
    );
    assert!(decode_and_validate_bg_data_url(&fake_png).is_err());
    assert!(decode_and_validate_bg_data_url("data:image/svg+xml;base64,PHN2Zz4=").is_err());

    // Reject oversized (>750_000 bytes) payload
    let mut huge = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    huge.resize(MAX_BG_IMAGE_BYTES + 1, 0);
    let huge_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&huge)
    );
    assert!(decode_and_validate_bg_data_url(&huge_url).is_err());

    // Legacy config.json auto-migration to data/bg.webp and stripping background_image
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(tmp.path()).unwrap();
    paths.ensure_dirs().unwrap();
    let legacy_cfg_json = serde_json::json!({
        "appearance": {
            "theme_preset": "obsidian-prism",
            "background_image": valid_url
        }
    });
    fs::write(&paths.config_file, legacy_cfg_json.to_string()).unwrap();

    let mut cfg = AppConfig::load_or_default(&paths.config_file).unwrap();
    assert!(cfg.appearance.legacy_background_image.is_some());
    assert!(migrate_legacy_background_image(&mut cfg, &paths));
    cfg.save(&paths.config_file).unwrap();

    assert!(paths.background_image_file().is_file());
    assert!(cfg.appearance.background_image_rev.is_some());
    let saved_raw = fs::read_to_string(&paths.config_file).unwrap();
    assert!(!saved_raw.contains("data:image/webp;base64,"));
    assert!(!saved_raw.contains("\"background_image\""));
    assert!(saved_raw.contains("background_image_rev"));

    let loaded =
        read_background_image_payload(&paths, cfg.appearance.background_image_rev.as_deref())
            .unwrap()
            .expect("bg payload");
    assert_eq!(loaded.data_url, valid_url);
    assert_eq!(Some(loaded.rev), cfg.appearance.background_image_rev);

    // Orphaned background_image_rev (when data/bg.webp is missing) must be cleaned and return dirty=true
    fs::remove_file(paths.background_image_file()).unwrap();
    assert!(migrate_legacy_background_image(&mut cfg, &paths));
    assert_eq!(cfg.appearance.background_image_rev, None);
    assert!(!migrate_legacy_background_image(&mut cfg, &paths));
}

#[cfg(windows)]
#[test]
fn limit_credentials_roundtrip_encrypted_in_secrets_enc_preserving_bundle() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    paths.ensure_dirs().unwrap();
    let store = default_secrets_store(&paths);

    let (bundle, _) = load_or_rotate_secrets(store.as_ref()).unwrap();
    let mut creds = HashMap::new();
    creds.insert(
        "deepseek".to_string(),
        StoredLimitCredential {
            secret: "sk-test-ds-0001".into(),
            base_url: None,
            source: "manual".into(),
        },
    );
    store.save_limit_credentials(&creds).unwrap();

    let raw = std::fs::read(&paths.secrets_file).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("sk-test-ds-0001"));
    assert_eq!(store.load().unwrap().mcp_token, bundle.mcp_token);
    let loaded = store.load_limit_credentials().unwrap();
    assert_eq!(
        loaded.get("deepseek").map(|c| c.secret.as_str()),
        Some("sk-test-ds-0001")
    );
    // Saving SecretsBundle again must NOT wipe limit credentials
    store.save(&bundle).unwrap();
    let loaded_after = store.load_limit_credentials().unwrap();
    assert!(loaded_after.contains_key("deepseek"));

    // Saving DPAPI-encrypted relay stations preserves bundle & limit credentials and masks key
    let relays = vec![SavedRelayRecord {
        id: "relay_1".into(),
        name: "测试中转站".into(),
        protocol: "auto".into(),
        base_url: "https://api.example.com/v1".into(),
        api_key: "sk-relay-secret-998877".into(),
        default_model: "claude-sonnet-4-5".into(),
        last_verdict: Some("verified".into()),
        last_score: Some(96),
        last_model: Some("claude-sonnet-4-5".into()),
        last_checked_ms: Some(1_700_000_000_000),
    }];
    store.save_saved_relays(&relays).unwrap();
    let raw_after = std::fs::read(&paths.secrets_file).unwrap();
    assert!(!String::from_utf8_lossy(&raw_after).contains("sk-relay-secret-998877"));
    let loaded_relays = store.load_saved_relays().unwrap();
    assert_eq!(loaded_relays.len(), 1);
    assert_eq!(loaded_relays[0].to_info().key_masked, "sk-r••••8877");
    assert!(store.load_limit_credentials().unwrap().contains_key("deepseek"));
}

#[test]
fn recovers_cleanly_from_corrupt_config_json() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    std::fs::write(&cfg_path, "{broken json!!").unwrap();
    let recovered = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(recovered.port, 3927);
    assert!(!cfg_path.exists());
    let has_backup = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
    assert!(has_backup);
}

#[test]
fn normalizes_three_gear_ball_size_with_md_default() {
    assert_eq!(AppConfig::default().ball_size, "md");
    assert_eq!(normalize_ball_size("sm"), "sm");
    assert_eq!(normalize_ball_size("LARGE"), "lg");
    assert_eq!(normalize_ball_size("md"), "md");
    assert_eq!(normalize_ball_size("weird"), "md");

    let mut legacy = vec![
        BallMenuShortcut {
            id: "snip".into(),
            label: "区域截屏".into(),
            kind: "builtin".into(),
            target: "capture_screenshot".into(),
        },
        BallMenuShortcut {
            id: "dash".into(),
            label: "使用仪表板".into(),
            kind: "builtin".into(),
            target: "open_dashboard".into(),
        },
    ];
    assert!(migrate_ball_menu_shortcuts(&mut legacy));
    assert_eq!(legacy[0].target, "toggle_tunnel");
    assert_eq!(legacy[0].label, "开始/停止连接");
    assert!(!legacy.iter().any(|x| x.target == "capture_screenshot"));
}

#[test]
fn keyring_store_fails_closed_on_non_not_found_read_errors_without_overwriting() {
    use std::sync::Mutex as StdMutex;

    struct MockBackend {
        payload: StdMutex<Result<String, SecretsLoadError>>,
        writes: StdMutex<usize>,
    }

    impl KeyringBackend for MockBackend {
        fn get_secret(&self) -> Result<String, SecretsLoadError> {
            self.payload.lock().unwrap().clone()
        }

        fn set_secret(&self, raw: &str) -> Result<(), AppError> {
            *self.writes.lock().unwrap() += 1;
            *self.payload.lock().unwrap() = Ok(raw.to_string());
            Ok(())
        }
    }

    let initial_bundle = SecretsBundle {
        mcp_token: "existing_192bit_token_keep_safe".into(),
        gemini_token_hash: Some("hash_abc".into()),
        pinky_agent_token: Some("pinky_secret".into()),
        ..Default::default()
    };
    let dbg = format!("{:?}", initial_bundle);
    assert!(!dbg.contains("hash_abc"));
    assert!(!dbg.contains("pinky_secret"));

    // Transient Io read failure must fail closed and NEVER overwrite keyring
    let store = KeyringStoreWithBackend {
        backend: MockBackend {
            payload: StdMutex::new(Err(SecretsLoadError::Io(
                "keychain temporarily locked".into(),
            ))),
            writes: StdMutex::new(0),
        },
    };
    assert!(store.save(&initial_bundle).is_err());
    assert!(store.save_limit_credentials(&HashMap::new()).is_err());
    assert!(store.save_saved_relays(&[]).is_err());
    assert_eq!(*store.backend.writes.lock().unwrap(), 0);

    // Corrupt JSON payload must also fail closed on save/save_limit_credentials/save_saved_relays
    *store.backend.payload.lock().unwrap() =
        Err(SecretsLoadError::DecryptFailedReauthRequired("corrupted".into()));
    assert!(store.save(&initial_bundle).is_err());
    assert!(store.save_limit_credentials(&HashMap::new()).is_err());
    assert!(store.save_saved_relays(&[]).is_err());
    assert_eq!(*store.backend.writes.lock().unwrap(), 0);

    // NotFound initializes cleanly and preserves bundle across subsequent save
    *store.backend.payload.lock().unwrap() = Err(SecretsLoadError::NotFound);
    store.save(&initial_bundle).unwrap();
    assert_eq!(*store.backend.writes.lock().unwrap(), 1);
    let loaded = store.load().unwrap();
    assert_eq!(loaded.mcp_token, "existing_192bit_token_keep_safe");
    assert_eq!(loaded.gemini_token_hash.as_deref(), Some("hash_abc"));
}

#[test]
fn workspace_safety_policy_supports_allowed_command_prefixes_and_pinky_default() {
    let cfg: AppConfig = serde_json::from_slice("{}".as_bytes()).unwrap();
    assert!(!cfg.pinky_bridge_enabled);
    let pol = cfg.policy_for_workspace("ws_new");
    assert!(pol.allowed_command_prefixes.is_empty());

    let mut cfg2 = AppConfig::default();
    let mut pol2 = WorkspaceSafetyPolicy::default();
    pol2.allowed_command_prefixes = vec!["npm test".into(), "cargo test".into()];
    cfg2.set_workspace_policy("ws_a", pol2);
    assert_eq!(
        cfg2.policy_for_workspace("ws_a").allowed_command_prefixes,
        vec!["npm test", "cargo test"]
    );
}

#[test]
fn monitor_config_backwards_compat_fast_scan_and_muted_providers() {
    let legacy: MonitorConfig = serde_json::from_slice(
        r#"{"currency":"USD","refresh_interval_sec":120}"#.as_bytes(),
    )
    .unwrap();
    assert!(!legacy.fast_scan_recent_only);
    assert!(legacy.muted_limit_providers.is_empty());

    let mut cfg = MonitorConfig::default();
    cfg.apply_patch(MonitorConfigPatch {
        fast_scan_recent_only: Some(true),
        muted_limit_providers: Some(vec![
            " Antigravity ".into(),
            "antigravity".into(),
            "Claude".into(),
            "  ".into(),
        ]),
        ..Default::default()
    });
    assert!(cfg.fast_scan_recent_only);
    assert_eq!(cfg.muted_limit_providers, vec!["antigravity", "claude"]);
}

#[test]
fn webquota_config_defaults_and_legacy_compat() {
    let cfg: AppConfig = serde_json::from_slice(r#"{"port": 4000}"#.as_bytes()).unwrap();
    assert!(!cfg.webquota.enabled);
    assert!(!cfg.webquota.remote_enabled);
    assert_eq!(cfg.webquota.gateway_port, 18083);
    assert_eq!(cfg.webquota.relay_port, 18084);
    assert_eq!(cfg.webquota.proxy_url, "auto");
    assert!(cfg.webquota.disabled_accounts.is_empty());
    assert!(cfg.webquota.reuse_existing);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    assert_eq!(paths.webquota_dir(), paths.root.join("webquota"));
    assert_eq!(
        paths.webquota_usage_file(),
        paths.root.join("webquota_usage.json")
    );
}

#[test]
fn ensure_webquota_secrets_fills_missing_only() {
    let mut bundle = SecretsBundle {
        mcp_token: "mcp_tok".into(),
        webquota_local_key: Some("existing-local-key-keep-me".into()),
        webquota_remote_key: None,
        webquota_gateway_api_key: Some("   ".into()),
        webquota_admin_token: None,
        ..Default::default()
    };
    assert!(ensure_webquota_secrets(&mut bundle));
    assert_eq!(
        bundle.webquota_local_key.as_deref(),
        Some("existing-local-key-keep-me")
    );
    for generated in [
        bundle.webquota_remote_key.as_deref(),
        bundle.webquota_gateway_api_key.as_deref(),
        bundle.webquota_admin_token.as_deref(),
    ] {
        let val = generated.expect("secret generated");
        assert_eq!(val.len(), 64);
        assert!(val
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }
    // Calling a second time when all keys exist must be a no-op returning false.
    let snapshot = bundle.clone();
    assert!(!ensure_webquota_secrets(&mut bundle));
    assert_eq!(bundle, snapshot);
}

#[test]
fn secrets_debug_redacts_webquota_keys() {
    let bundle = SecretsBundle {
        mcp_token: "secret-mcp-val".into(),
        webquota_local_key: Some("secret-wq-local-9981".into()),
        webquota_remote_key: Some("secret-wq-remote-9982".into()),
        webquota_gateway_api_key: Some("secret-wq-gw-9983".into()),
        webquota_admin_token: Some("secret-wq-admin-9984".into()),
        ..Default::default()
    };
    let dbg = format!("{:?}", bundle);
    assert!(!dbg.contains("secret-wq-local-9981"));
    assert!(!dbg.contains("secret-wq-remote-9982"));
    assert!(!dbg.contains("secret-wq-gw-9983"));
    assert!(!dbg.contains("secret-wq-admin-9984"));
    assert!(dbg.contains("[REDACTED]"));
}

#[test]
fn v23_config_defaults_and_legacy_json_compat() {
    let legacy_json = r#"{"port": 4000, "webquota": {"enabled": true}}"#;
    let cfg: AppConfig = serde_json::from_slice(legacy_json.as_bytes()).unwrap();
    assert!(cfg.webquota.enabled);
    assert_eq!(cfg.webquota.budget_mode, BudgetMode::Apply);
    assert_eq!(cfg.webquota.overflow_mode, OverflowMode::Window);
    assert_eq!(cfg.webquota.guard_mode, GuardMode::Observe);
    assert_eq!(cfg.webquota.quota_source, QuotaSourceMode::WebReal);
    assert!(cfg.webquota.scrub_upload_metadata);

    assert!(!cfg.env_shield.enabled);
    assert_eq!(cfg.env_shield.mode, EnvProxyMode::WorkspacePorts);
    assert_eq!(cfg.env_shield.preferred_physical_iface, None);
    assert!(cfg.env_shield.strict_media_scrub);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    assert_eq!(paths.env_shield_dir(), paths.root.join("env_shield"));
}

#[test]
fn empty_axon_or_lingohub_dir_does_not_shadow_legacy_data_roots() {
    let base = tempfile::tempdir().unwrap();
    // Fresh install defaults to Axon
    assert_eq!(resolve_non_portable_data_root(base.path()), base.path().join("Axon"));

    let legacy_lb = base.path().join("LingoBall-v2");
    let legacy_lh = base.path().join("LingoHub");
    let axon_dir = base.path().join("Axon");
    std::fs::create_dir_all(&legacy_lb).unwrap();
    std::fs::create_dir_all(&legacy_lh).unwrap();
    std::fs::create_dir_all(&axon_dir).unwrap();

    // Empty Axon / LingoHub directories must NOT shadow legacy LingoBall-v2!
    assert_eq!(resolve_non_portable_data_root(base.path()), legacy_lb);

    // Real data in LingoHub takes precedence over LingoBall-v2 when Axon is still empty
    std::fs::write(legacy_lh.join("config.json"), b"{}").unwrap();
    assert_eq!(resolve_non_portable_data_root(base.path()), legacy_lh);

    // Once Axon has actual config.json (or secrets.enc), Axon takes top precedence
    std::fs::write(axon_dir.join("config.json"), b"{}").unwrap();
    assert_eq!(resolve_non_portable_data_root(base.path()), axon_dir);

    std::fs::remove_file(axon_dir.join("config.json")).unwrap();
    std::fs::write(axon_dir.join("secrets.enc"), b"enc").unwrap();
    assert_eq!(resolve_non_portable_data_root(base.path()), axon_dir);
}

#[test]
fn default_hub_services_includes_dreamskin_prism_local_only_without_guide_url() {
    let services = default_hub_services();
    let ds = services
        .iter()
        .find(|s| s.id == "dreamskin-prism")
        .expect("dreamskin-prism must be present in default_hub_services");
    assert_eq!(ds.name, "梦境换肤 Prism");
    assert_eq!(ds.kind, "local_http");
    assert_eq!(ds.port, 17420);
    assert_eq!(ds.exposure, "none");
    assert_eq!(ds.tailscale_port, 0);
    assert_eq!(ds.guide_url, None);
    assert!(!ds.pinned_in_menu);
}

#[test]
fn legacy_config_without_dreamskin_prism_migrates_only_when_detected() {
    let legacy_json = r#"{
        "port": 3927,
        "hub_services": [
            {
                "id": "muse-mcp",
                "name": "Muse / 云电脑连接",
                "kind": "builtin_mcp",
                "port": 0,
                "exposure": "funnel",
                "tailscale_port": 443,
                "description": "legacy",
                "pinned_in_menu": true
            }
        ]
    }"#;
    let mut cfg: AppConfig = serde_json::from_slice(legacy_json.as_bytes()).unwrap();
    assert!(cfg.hub_removed_builtin_ids.is_empty());
    assert!(!cfg.hub_services.iter().any(|s| s.id == "dreamskin-prism"));

    // 未检测到本机安装时不误补
    assert!(!super::persist::migrate_builtin_hub_services(&mut cfg, false));
    assert!(!cfg.hub_services.iter().any(|s| s.id == "dreamskin-prism"));

    // 检测到本机安装时自动补齐
    assert!(super::persist::migrate_builtin_hub_services(&mut cfg, true));
    let added = cfg
        .hub_services
        .iter()
        .find(|s| s.id == "dreamskin-prism")
        .expect("dreamskin-prism should be appended");
    assert_eq!(added, &super::model::dreamskin_prism_profile());

    // 重复调用保持幂等，不产生重复条目
    assert!(!super::persist::migrate_builtin_hub_services(&mut cfg, true));
    assert_eq!(
        cfg.hub_services
            .iter()
            .filter(|s| s.id == "dreamskin-prism")
            .count(),
        1
    );
}

#[test]
fn dreamskin_prism_tombstone_prevents_resurrection_and_roundtrips_json() {
    let json = serde_json::json!({
        "port": 3927,
        "hub_services": [
            {
                "id": "muse-mcp",
                "name": "Muse / 云电脑连接",
                "kind": "builtin_mcp",
                "port": 0,
                "exposure": "funnel",
                "tailscale_port": 443,
                "description": "legacy",
                "pinned_in_menu": true
            }
        ],
        "hub_removed_builtin_ids": ["dreamskin-prism"]
    });
    let mut cfg: AppConfig = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(
        cfg.hub_removed_builtin_ids,
        vec!["dreamskin-prism".to_string()]
    );
    assert!(!super::persist::migrate_builtin_hub_services(&mut cfg, true));
    assert!(!cfg.hub_services.iter().any(|s| s.id == "dreamskin-prism"));

    // 序列化往返保持墓碑字段；load_or_default 命中墓碑时不复活也不触发补齐
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    cfg.save(&cfg_path).unwrap();
    let loaded = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(
        loaded.hub_removed_builtin_ids,
        vec!["dreamskin-prism".to_string()]
    );
    assert!(!loaded.hub_services.iter().any(|s| s.id == "dreamskin-prism"));
}

#[test]
fn sync_hub_removed_builtin_ids_tracks_builtins_dedups_and_clears_on_readd() {
    let mut prev = default_hub_services();
    prev.push(HubServiceProfile {
        id: "custom-local-tool".to_string(),
        name: "自定义工具".to_string(),
        kind: "local_http".to_string(),
        port: 19999,
        launch_path: None,
        launch_args: Vec::new(),
        exposure: "none".to_string(),
        tailscale_port: 0,
        description: "user custom".to_string(),
        guide_url: None,
        pinned_in_menu: false,
    });
    let next: Vec<HubServiceProfile> = prev
        .iter()
        .filter(|s| {
            !matches!(
                s.id.as_str(),
                "dreamskin-prism"
                    | "antigravity-usage-monitor"
                    | "muse-mcp"
                    | "custom-local-tool"
            )
        })
        .cloned()
        .collect();

    let mut removed = Vec::new();
    super::model::sync_hub_removed_builtin_ids(&prev, &next, &mut removed);
    assert!(removed.iter().any(|id| id == "dreamskin-prism"));
    assert!(removed.iter().any(|id| id == "antigravity-usage-monitor"));
    assert!(!removed.iter().any(|id| id == "muse-mcp"));
    assert!(!removed.iter().any(|id| id == "custom-local-tool"));

    // 重复保存相同差异必须去重
    let count_after_first = removed.len();
    super::model::sync_hub_removed_builtin_ids(&prev, &next, &mut removed);
    assert_eq!(removed.len(), count_after_first);

    // 后续无关保存不得丢失已有墓碑
    super::model::sync_hub_removed_builtin_ids(&next, &next, &mut removed);
    assert!(removed.iter().any(|id| id == "dreamskin-prism"));
    assert!(removed.iter().any(|id| id == "antigravity-usage-monitor"));

    // 重新添加 dreamskin-prism 须清除其墓碑，同时保留其它墓碑
    let mut readded = next.clone();
    readded.push(super::model::dreamskin_prism_profile());
    super::model::sync_hub_removed_builtin_ids(&next, &readded, &mut removed);
    assert!(!removed.iter().any(|id| id == "dreamskin-prism"));
    assert!(removed.iter().any(|id| id == "antigravity-usage-monitor"));

    // 再次移除会重新写入墓碑
    super::model::sync_hub_removed_builtin_ids(&readded, &next, &mut removed);
    assert!(removed.iter().any(|id| id == "dreamskin-prism"));
}
