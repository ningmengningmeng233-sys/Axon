use lingoball_v2_lib::config::*;

#[test]
fn portable_flag_routes_all_paths_into_exe_data_dir() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    assert!(paths.is_portable);
    assert_eq!(paths.root, dir.path().join("data"));
    assert_eq!(paths.webview_dir, dir.path().join("data").join("webview2"));
    assert_eq!(paths.secrets_file, dir.path().join("data").join("secrets.enc"));
    assert_eq!(paths.token_stats_file, dir.path().join("data").join("token_stats.json"));
}

#[cfg(windows)]
#[test]
fn mcp_token_is_192bit_unpadded_base64url_and_dpapi_corrupt_returns_reauth() {
    let tok = generate_mcp_token_192bit();
    assert_eq!(tok.len(), 32);
    assert!(tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    let store = default_secrets_store(&paths);
    let bundle = SecretsBundle {
        mcp_token: tok.clone(),
        ngrok_authtoken: Some("tok_test_placeholder_00000000".into()),
        cloudflare_token: None,
        custom_token: None,
        oauth_clients: vec![],
        ..Default::default()
    };
    store.save(&bundle).unwrap();
    let raw = std::fs::read(&paths.secrets_file).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("tok_test_placeholder_00000000"));
    assert_eq!(store.load().unwrap().mcp_token, tok);

    std::fs::write(&paths.secrets_file, b"corrupted-foreign-machine-dpapi-blob").unwrap();
    assert!(matches!(store.load(), Err(SecretsLoadError::DecryptFailedReauthRequired(_))));
}

#[test]
fn legacy_import_is_strictly_readonly_and_does_not_leak_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("config.json");
    let raw_json = r#"{"Root":"D:\\demo\\proj","Tunnel":"ngrok","NgrokAuthtoken":"dummy_legacy_secret_value","Token":"dummy_legacy_mcp_tok"}"#;
    std::fs::write(&legacy, raw_json).unwrap();
    let mut perms = std::fs::metadata(&legacy).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&legacy, perms).unwrap();
    let before = std::fs::read(&legacy).unwrap();
    let preview = import_legacy_config_readonly(&legacy).unwrap();
    let after = std::fs::read(&legacy).unwrap();
    assert_eq!(before, after);
    assert_eq!(preview.workspace.as_deref(), Some(std::path::Path::new(r"D:\demo\proj")));
    assert_eq!(preview.tunnel_kind, Some(TunnelKind::Ngrok));
    assert!(preview.has_ngrok_token);
    assert!(!preview.has_cf_token);
    let dbg = format!("{:?}", preview);
    assert!(!dbg.contains("dummy_legacy_secret_value"));
    assert!(!dbg.contains("dummy_legacy_mcp_tok"));
}

#[cfg(windows)]
#[test]
fn data_dir_triggers_portable_and_load_or_rotate_recovers_corrupt_secrets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    assert!(paths.is_portable);

    let store = default_secrets_store(&paths);
    let (initial, rotated_first) = load_or_rotate_secrets(store.as_ref()).unwrap();
    assert!(!rotated_first);
    assert_eq!(initial.mcp_token.len(), 32);

    let with_tunnel = SecretsBundle {
        mcp_token: initial.mcp_token.clone(),
        ngrok_authtoken: Some("ngrok_secret_abc".into()),
        cloudflare_token: Some("cf_secret_def".into()),
        custom_token: Some("custom_secret_ghi".into()),
        oauth_clients: vec![OAuthClientRecord {
            client_id: "c1".into(),
            name: "client".into(),
            token_hash: "hash_secret_xyz".into(),
            read_only: true,
            expires_at_unix: 9999999999,
        }],
        ..Default::default()
    };
    let dbg_str = format!("{:?}", with_tunnel);
    assert!(!dbg_str.contains("ngrok_secret_abc"));
    assert!(!dbg_str.contains("cf_secret_def"));
    assert!(!dbg_str.contains("custom_secret_ghi"));
    assert!(!dbg_str.contains("hash_secret_xyz"));
    assert!(!dbg_str.contains(&initial.mcp_token));
    store.save(&with_tunnel).unwrap();

    // Simulate copying portable data dir to another machine (DPAPI decrypt fails)
    std::fs::write(&paths.secrets_file, b"foreign-dpapi-blob").unwrap();
    let (rotated, was_rotated) = load_or_rotate_secrets(store.as_ref()).unwrap();
    assert!(was_rotated);
    assert_eq!(rotated.mcp_token.len(), 32);
    assert_ne!(rotated.mcp_token, initial.mcp_token);
    assert!(rotated.ngrok_authtoken.is_none());
    assert!(rotated.cloudflare_token.is_none());
    assert!(rotated.custom_token.is_none());
    assert!(rotated.oauth_clients.is_empty());
    assert_eq!(store.load().unwrap(), rotated);
}

#[test]
fn mcp_token_format_data_dir_portable_and_load_or_rotate_with_mock_store() {
    use std::sync::Mutex;

    struct MemSecretsStore {
        state: Mutex<Result<SecretsBundle, SecretsLoadError>>,
    }
    impl SecretsStore for MemSecretsStore {
        fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
            self.state.lock().unwrap().clone()
        }
        fn save(&self, bundle: &SecretsBundle) -> Result<(), lingoball_v2_lib::AppError> {
            *self.state.lock().unwrap() = Ok(bundle.clone());
            Ok(())
        }
    }

    let tok = generate_mcp_token_192bit();
    assert_eq!(tok.len(), 32);
    assert!(tok
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    assert!(paths.is_portable);

    let store = MemSecretsStore {
        state: Mutex::new(Err(SecretsLoadError::NotFound)),
    };
    let (initial, rotated_first) = load_or_rotate_secrets(&store).unwrap();
    assert!(!rotated_first);
    assert_eq!(initial.mcp_token.len(), 32);

    let with_tunnel = SecretsBundle {
        mcp_token: initial.mcp_token.clone(),
        ngrok_authtoken: Some("ngrok_secret_abc".into()),
        cloudflare_token: Some("cf_secret_def".into()),
        custom_token: Some("custom_secret_ghi".into()),
        oauth_clients: vec![OAuthClientRecord {
            client_id: "c1".into(),
            name: "client".into(),
            token_hash: "hash_secret_xyz".into(),
            read_only: true,
            expires_at_unix: 9999999999,
        }],
        ..Default::default()
    };
    let dbg_str = format!("{:?}", with_tunnel);
    assert!(!dbg_str.contains("ngrok_secret_abc"));
    assert!(!dbg_str.contains("cf_secret_def"));
    assert!(!dbg_str.contains("custom_secret_ghi"));
    assert!(!dbg_str.contains("hash_secret_xyz"));
    assert!(!dbg_str.contains(&initial.mcp_token));
    store.save(&with_tunnel).unwrap();

    *store.state.lock().unwrap() =
        Err(SecretsLoadError::DecryptFailedReauthRequired("corrupted".into()));
    let (rotated, was_rotated) = load_or_rotate_secrets(&store).unwrap();
    assert!(was_rotated);
    assert_eq!(rotated.mcp_token.len(), 32);
    assert_ne!(rotated.mcp_token, initial.mcp_token);
    assert!(rotated.ngrok_authtoken.is_none());
    assert!(rotated.oauth_clients.is_empty());
    assert_eq!(store.load().unwrap(), rotated);
}

#[test]
fn app_config_roundtrip_bookmarks_cap_and_workspace_id() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("data").join("config.json");
    let mut cfg = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(cfg.port, 3927);
    assert_eq!(cfg.tunnel_kind, TunnelKind::Cloudflare);
    assert!(cfg.custom_tunnel_config.is_none());

    cfg.custom_tunnel_config = Some(std::path::PathBuf::from("frpc.toml"));
    cfg.cf_named_tunnel = true;
    for i in 0..7u64 {
        let p = std::path::PathBuf::from(format!(r"D:\ws\proj_{}", i));
        let wid = compute_workspace_id(&p);
        assert_eq!(wid.len(), 16);
        assert!(wid.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        cfg.record_workspace(WorkspaceBookmark {
            workspace_id: wid,
            path: p,
            read_only: false,
            last_used_unix: 100 + i,
        });
    }
    assert_eq!(cfg.recent_workspaces.len(), 5);
    assert_eq!(compute_workspace_id(std::path::Path::new(r"D:\ws\proj_6")), cfg.recent_workspaces[0].workspace_id);

    cfg.save(&cfg_path).unwrap();
    let reloaded = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(reloaded, cfg);
}

#[test]
fn legacy_app_config_deserializes_with_theme_and_workspace_policy_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    let legacy_json = r#"{
        "port": 4010,
        "auto_approve_readonly_cmds": false,
        "auto_approve_normal_writes": true,
        "recent_workspaces": [
            {
                "workspace_id": "ws1234",
                "path": "D:\\demo\\ws1",
                "read_only": true,
                "last_used_unix": 12345
            }
        ]
    }"#;
    std::fs::write(&cfg_path, legacy_json).unwrap();
    let mut cfg = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(cfg.theme, "obsidian");
    assert_eq!(cfg.normalized_theme(), "obsidian");
    assert!(cfg.monitor.allow_third_party_cred_scan);
    assert!(cfg.monitor.cred_scan_default_migrated);
    assert!(cfg.workspace_policies.is_empty());

    let pol = cfg.policy_for_workspace("ws1234");
    assert!(pol.read_only);
    assert!(!pol.auto_approve_readonly_cmds);
    assert!(pol.auto_approve_normal_writes);

    cfg.theme = "light".to_string();
    cfg.set_workspace_policy(
        "ws1234",
        WorkspaceSafetyPolicy {
            read_only: false,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: false,
            trusted_auto_approve: false,
            first_connected_announced: false,
            ..Default::default()
        },
    );
    cfg.save(&cfg_path).unwrap();

    let reloaded = AppConfig::load_or_default(&cfg_path).unwrap();
    assert_eq!(reloaded.theme, "light");
    let pol2 = reloaded.policy_for_workspace("ws1234");
    assert!(!pol2.read_only);
    assert!(pol2.auto_approve_readonly_cmds);
    assert!(!pol2.auto_approve_normal_writes);
    assert!(!reloaded.recent_workspaces[0].read_only);
}

#[cfg(windows)]
#[test]
fn dpapi_valid_ciphertext_with_invalid_json_returns_reauth_and_rotates() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(dir.path()).unwrap();
    paths.ensure_dirs().unwrap();

    let bad_json = b"not valid json payload";
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: bad_json.len() as u32,
        pbData: bad_json.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .unwrap();
    }
    let ciphertext = unsafe {
        let slice =
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        slice
    };
    std::fs::write(&paths.secrets_file, &ciphertext).unwrap();

    let store = default_secrets_store(&paths);
    assert!(matches!(
        store.load(),
        Err(SecretsLoadError::DecryptFailedReauthRequired(_))
    ));

    let (rotated, was_rotated) = load_or_rotate_secrets(store.as_ref()).unwrap();
    assert!(was_rotated);
    assert_eq!(rotated.mcp_token.len(), 32);
    assert!(rotated.ngrok_authtoken.is_none());
    assert!(rotated.cloudflare_token.is_none());
    assert!(rotated.custom_token.is_none());
    assert!(rotated.oauth_clients.is_empty());
    assert_eq!(store.load().unwrap(), rotated);
}

#[test]
fn monitor_cred_scan_defaults_true_migrates_legacy_once_and_persists_user_opt_out() {
    let def = AppConfig::default();
    assert!(def.monitor.allow_third_party_cred_scan);
    assert!(def.monitor.cred_scan_default_migrated);

    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");

    // Legacy config without allow_third_party_cred_scan defaults to true via serde default
    std::fs::write(&cfg_path, r#"{ "monitor": {} }"#).unwrap();

    let defaulted = AppConfig::load_or_default(&cfg_path).unwrap();
    assert!(defaulted.monitor.allow_third_party_cred_scan);
    assert!(defaulted.monitor.cred_scan_default_migrated);
    let saved_default = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(saved_default.contains("cred_scan_default_migrated"));

    // Explicit allow_third_party_cred_scan=false without migration flag must be preserved
    std::fs::write(
        &cfg_path,
        r#"{
            "monitor": {
                "allow_third_party_cred_scan": false
            }
        }"#,
    )
    .unwrap();

    let mut migrated = AppConfig::load_or_default(&cfg_path).unwrap();
    assert!(!migrated.monitor.allow_third_party_cred_scan);
    assert!(migrated.monitor.cred_scan_default_migrated);

    // Ensure migration flag was persisted atomically to disk without overwriting explicit false
    let saved_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(saved_raw.contains("cred_scan_default_migrated"));

    // User subsequently opts in and then opts out -> both persist across reloads
    let patch_on: MonitorConfigPatch =
        serde_json::from_str(r#"{"allow_third_party_cred_scan": true}"#).unwrap();
    migrated.monitor.apply_patch(patch_on);
    assert!(migrated.monitor.allow_third_party_cred_scan);
    migrated.save(&cfg_path).unwrap();

    let patch: MonitorConfigPatch =
        serde_json::from_str(r#"{"allow_third_party_cred_scan": false}"#).unwrap();
    migrated.monitor.apply_patch(patch);
    assert!(!migrated.monitor.allow_third_party_cred_scan);
    assert!(migrated.monitor.cred_scan_default_migrated);
    migrated.save(&cfg_path).unwrap();

    let reloaded = AppConfig::load_or_default(&cfg_path).unwrap();
    assert!(!reloaded.monitor.allow_third_party_cred_scan);
    assert!(reloaded.monitor.cred_scan_default_migrated);
}
