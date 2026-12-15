use super::approval::*;
use super::checkpoint::*;
use super::cmd_guard::RiskLevel;
use super::path_guard::{PathGuard, PathGuardError};
use super::write_policy::*;
use crate::fs_ops::codec::{read_text_lossless, LineEnding, TextEncodingKind};
use crate::fs_ops::jobs::JobManager;
use crate::log_vault::LogVault;
use crate::mcp::tools::{LingoMcpService, McpToolsPolicy};
use crate::platform::default_driver;
use base64::Engine as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn build_test_service(
    ws_root: &Path,
    cp_root: &Path,
    log_root: &Path,
    auto_normal_writes: bool,
    gate: ApprovalGate,
    sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync>,
) -> LingoMcpService {
    let checkpoints = CheckpointStore::new(cp_root, 10 * 1024 * 1024).unwrap();
    let log_vault = LogVault::new(log_root, 500).unwrap();
    let jobs = JobManager::new(default_driver());
    LingoMcpService::new(
        ws_root,
        false,
        McpToolsPolicy {
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: auto_normal_writes,
        },
        gate,
        sink,
        checkpoints,
        jobs,
        log_vault,
    )
    .unwrap()
}

#[test]
fn write_policy_classifies_all_shell_files_and_dev_configs_and_negative_controls() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();

    // 1. All 6 HardBlocked patterns (case-insensitive, nested, trailing dot/space)
    let hard_blocked_cases = [
        "evil.lnk",
        "sub/EVIL.LNK",
        "evil.lnk.",
        "evil.lnk ",
        "link.url",
        "sub/LINK.URL",
        "lib.library-ms",
        "sub/LIB.LIBRARY-MS",
        "conn.searchConnector-ms",
        "sub/CONN.SEARCHCONNECTOR-MS",
        "cmd.scf",
        "sub/CMD.SCF",
        "desktop.ini",
        "sub/DESKTOP.INI",
        "desktop.ini.",
        "desktop.ini ",
    ];
    for rel in hard_blocked_cases {
        for op in [
            WriteOpKind::CreateOrOverwrite,
            WriteOpKind::Edit,
            WriteOpKind::BinaryWrite { append: false },
            WriteOpKind::BinaryWrite { append: true },
            WriteOpKind::MoveDst,
            WriteOpKind::ClientManagedWrite,
        ] {
            let checked = guard.resolve_checked(rel, op).unwrap();
            let dec = evaluate_target(&checked, op);
            assert_eq!(
                dec.tier,
                WritePolicyTier::HardBlocked,
                "expected HardBlocked for {:?} ({:?})",
                rel,
                op
            );
            assert!(!dec.allow_session_grant);
            assert!(!dec.allow_auto_approve);
            assert!(!dec.reason.is_empty());
        }

        // Delete & MoveSrc on existing shell files must NOT be HardBlocked (retain existing protections)
        for op in [WriteOpKind::Delete, WriteOpKind::MoveSrc] {
            let dec = classify_path_with_op(Path::new(rel), op);
            assert_eq!(
                dec.tier,
                WritePolicyTier::Normal,
                "expected Normal (existing delete/move-out protection) for {:?} ({:?})",
                rel,
                op
            );
        }
    }

    // 2. All RequireSingleApproval configs
    let single_approval_cases = [
        ".vscode/tasks.json",
        ".vscode/settings.json",
        ".vscode/launch.json",
        ".vscode/mcp.json",
        "packages/web/.vscode/settings.json",
        ".VSCODE/SETTINGS.JSON.",
        ".devcontainer/devcontainer.json",
        ".devcontainer/sub/Dockerfile",
        ".idea/workspace.xml",
        ".idea/runConfigurations/dev.xml",
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".claude/settings-ci.json",
        ".mcp.json",
        "sub/.mcp.json",
        ".cursor/mcp.json",
        ".cursor/rules/core.mdc",
        ".codex/config.toml",
        ".gemini/settings.json",
        ".envrc",
        ".husky/pre-commit",
        ".husky/_/husky.sh",
        ".githooks/post-checkout",
        ".pre-commit-config.yaml",
        "lefthook.yml",
        "lefthook.yaml",
        "lefthook.toml",
        "lefthook.json",
        "mise.toml",
        ".yarnrc.yml",
        ".pnpmfile.cjs",
        ".cargo/config",
        ".cargo/config.toml",
        ".lfsconfig",
        ".lingo/rules.md",
        ".git/hooks/pre-commit",
    ];
    for rel in single_approval_cases {
        for op in [
            WriteOpKind::CreateOrOverwrite,
            WriteOpKind::Edit,
            WriteOpKind::BinaryWrite { append: false },
            WriteOpKind::BinaryWrite { append: true },
            WriteOpKind::Delete,
            WriteOpKind::MoveSrc,
            WriteOpKind::MoveDst,
        ] {
            let checked = guard.resolve_checked(rel, op).unwrap();
            let dec = evaluate_target(&checked, op);
            assert_eq!(
                dec.tier,
                WritePolicyTier::RequireSingleApproval,
                "expected RequireSingleApproval for {:?} ({:?})",
                rel,
                op
            );
            assert!(!dec.allow_session_grant);
            assert!(!dec.allow_similar_prefix);
            assert!(!dec.allow_auto_approve);
        }
    }

    // 3. ClientManagedWrite is always RequireSingleApproval (unless HardBlocked)
    let client_dec = classify_path_with_op(
        Path::new("C:/Users/demo/AppData/Roaming/AGY Lab/model-connections.json"),
        WriteOpKind::ClientManagedWrite,
    );
    assert_eq!(client_dec.tier, WritePolicyTier::RequireSingleApproval);
    assert!(!client_dec.allow_session_grant);

    // 4. Negative controls stay Normal
    let normal_cases = [
        "src/main.rs",
        "README.md",
        ".vscode/extensions.json",
        ".vscode/c_cpp_properties.json",
        ".claude/CLAUDE.md",
        ".codex/notes.txt",
        ".gemini/notes.txt",
        ".cargo/other.toml",
        "lefthook",
        "notes.lnk.txt",
        "desktop.ini.bak",
    ];
    for rel in normal_cases {
        let checked = guard
            .resolve_checked(rel, WriteOpKind::CreateOrOverwrite)
            .unwrap();
        let dec = evaluate_target(&checked, WriteOpKind::CreateOrOverwrite);
        assert_eq!(
            dec.tier,
            WritePolicyTier::Normal,
            "expected Normal for {:?}",
            rel
        );
    }
}

#[test]
fn path_guard_ads_parent_traversal_reparse_hardlink_and_restricted_target_checks() {
    let parent = tempfile::tempdir().unwrap();
    let ws = parent.path().join("ws");
    let outside = parent.path().join("outside");
    fs::create_dir_all(ws.join(".vscode")).unwrap();
    fs::create_dir_all(ws.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "topsecret").unwrap();
    fs::write(ws.join("plain.txt"), "hello").unwrap();

    let guard = PathGuard::new(&ws).unwrap();

    // ADS colon stream blocked at PathGuard AND classified defensively at write_policy
    for ads in [
        "evil.lnk:hidden",
        "desktop.ini::$DATA",
        ".vscode/settings.json:stream",
    ] {
        assert!(matches!(
            guard.resolve_checked(ads, WriteOpKind::CreateOrOverwrite),
            Err(PathGuardError::WindowsReservedOrAds(_))
        ));
        assert_ne!(
            classify_path_with_op(Path::new(ads), WriteOpKind::CreateOrOverwrite).tier,
            WritePolicyTier::Normal
        );
    }

    // Legacy .lingoignore / .git/config / .npmrc / auth.json semantics preserved
    for ignored in [".git/config", ".npmrc", "auth.json", ".env", "sub/.env.local"] {
        assert!(matches!(
            guard.resolve_checked(ignored, WriteOpKind::CreateOrOverwrite),
            Err(PathGuardError::LingoIgnored(_))
        ));
    }

    // Parent traversal collapsing inside workspace still catches protected files
    let trav = guard
        .resolve_checked("sub/../.vscode/settings.json.", WriteOpKind::Edit)
        .unwrap();
    assert_eq!(
        evaluate_target(&trav, WriteOpKind::Edit).tier,
        WritePolicyTier::RequireSingleApproval
    );

    // Hard link detection blocks write/edit/MoveDst to hard-linked file
    let hard = ws.join("hard_alias.txt");
    fs::hard_link(ws.join("plain.txt"), &hard).unwrap();
    assert!(matches!(
        guard.resolve_checked("hard_alias.txt", WriteOpKind::CreateOrOverwrite),
        Err(PathGuardError::HardLinkDisallowed(_))
    ));
    assert!(matches!(
        guard.resolve_checked("hard_alias.txt", WriteOpKind::Edit),
        Err(PathGuardError::HardLinkDisallowed(_))
    ));
    assert!(matches!(
        guard.resolve_checked("hard_alias.txt", WriteOpKind::MoveDst),
        Err(PathGuardError::HardLinkDisallowed(_))
    ));

    // Reparse point / NTFS junction inside workspace pointing to .vscode -> canonical catches RequireSingleApproval!
    let junc_vscode = ws.join("alias_dir");
    let junc_outside = ws.join("escape_junc");
    #[cfg(windows)]
    {
        let out1 = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_vscode.to_string_lossy(),
                &ws.join(".vscode").to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out1.status.success());

        let out2 = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_outside.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out2.status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(ws.join(".vscode"), &junc_vscode).unwrap();
        std::os::unix::fs::symlink(&outside, &junc_outside).unwrap();
    }

    let junc_target = guard
        .resolve_checked("alias_dir/settings.json", WriteOpKind::CreateOrOverwrite)
        .unwrap();
    assert_eq!(
        evaluate_target(&junc_target, WriteOpKind::CreateOrOverwrite).tier,
        WritePolicyTier::RequireSingleApproval
    );
    assert!(matches!(
        guard.resolve_checked("escape_junc/pwn.txt", WriteOpKind::CreateOrOverwrite),
        Err(PathGuardError::SymlinkEscape(_))
    ));

    // RestrictedTarget checks (does not expand workspace, rejects relative/UNC/ADS/HardBlocked/reparse/hardlink)
    let client_cfg = outside.join("model-connections.json");
    fs::write(&client_cfg, "{}").unwrap();
    let ok_rt = RestrictedTarget::resolve_client_config(&client_cfg, "antigravity_lab").unwrap();
    assert_eq!(ok_rt.allowlisted_kind(), "antigravity_lab");
    // Workspace guard still rejects outside file!
    assert!(matches!(
        guard.resolve_checked(&client_cfg.to_string_lossy(), WriteOpKind::CreateOrOverwrite),
        Err(PathGuardError::OutsideWorkspace(_))
    ));

    assert!(RestrictedTarget::resolve_client_config(
        Path::new("relative/model-connections.json"),
        "bad"
    )
    .is_err());
    assert!(RestrictedTarget::resolve_client_config(
        Path::new(r"\\127.0.0.1\share\model-connections.json"),
        "bad"
    )
    .is_err());
    assert!(RestrictedTarget::resolve_client_config(
        &outside.join("bad.lnk"),
        "bad"
    )
    .is_err());
    assert!(RestrictedTarget::resolve_client_config(
        &junc_outside.join("secret.txt"),
        "bad"
    )
    .is_err());
    let hard_ext = outside.join("hard_cfg.json");
    fs::hard_link(&client_cfg, &hard_ext).unwrap();
    assert!(matches!(
        RestrictedTarget::resolve_client_config(&hard_ext, "bad"),
        Err(PathGuardError::HardLinkDisallowed(_))
    ));
}

#[tokio::test]
async fn matrix_6_shells_x_5_entrypoints_x_4_auth_states_equals_120_cases() {
    #[derive(Clone, Copy)]
    enum AuthMode {
        AutoWriteOnly,
        TrustedWorkspace,
        FullAuto,
        DenyDefault,
    }
    #[derive(Clone, Copy)]
    enum Entry {
        WriteFile,
        EditFile,
        WriteBinary,
        DeletePath,
        MoveDst,
    }

    let shells = [
        "shell_a.lnk",
        "shell_b.url",
        "shell_c.library-ms",
        "shell_d.searchConnector-ms",
        "shell_e.scf",
        "desktop.ini",
    ];
    let entries = [
        Entry::WriteFile,
        Entry::EditFile,
        Entry::WriteBinary,
        Entry::DeletePath,
        Entry::MoveDst,
    ];
    let auths = [
        AuthMode::AutoWriteOnly,
        AuthMode::TrustedWorkspace,
        AuthMode::FullAuto,
        AuthMode::DenyDefault,
    ];

    let mut total_cases = 0usize;
    for auth in auths {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        let cp_dir = dir.path().join("cp");
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(&ws_dir).unwrap();

        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(20),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let gate_cb = gate.clone();
        let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = match auth {
            AuthMode::DenyDefault => Arc::new(move |r| {
                gate_cb.resolve(&r.id, false, false);
            }),
            _ => Arc::new(|_| {}),
        };
        let svc = build_test_service(
            &ws_dir,
            &cp_dir,
            &log_dir,
            !matches!(auth, AuthMode::DenyDefault),
            gate.clone(),
            sink,
        );
        let guard = PathGuard::new(&ws_dir).unwrap();
        let ws_id = crate::config::compute_workspace_id(guard.canonical_root());
        match auth {
            AuthMode::TrustedWorkspace => gate.trust_workspace(&ws_id),
            AuthMode::FullAuto => gate.set_workspace_full_auto(&ws_id, true),
            _ => {}
        }

        for shell in shells {
            for entry in entries {
                total_cases += 1;
                match entry {
                    Entry::WriteFile => {
                        let res = svc
                            .call_write_file_for_test(shell, "malicious", None)
                            .await;
                        assert!(res.is_err(), "WriteFile must HardBlock {shell}");
                        assert!(!ws_dir.join(shell).exists());
                    }
                    Entry::EditFile => {
                        let res = svc
                            .edit_file_for_test(shell, "a", "b")
                            .await;
                        assert!(res.is_err(), "EditFile must HardBlock {shell}");
                    }
                    Entry::WriteBinary => {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(b"MZ");
                        let res = svc
                            .call_write_binary_for_test(shell, &b64, false, None)
                            .await;
                        assert!(res.is_err(), "WriteBinary must HardBlock {shell}");
                        assert!(!ws_dir.join(shell).exists());
                    }
                    Entry::MoveDst => {
                        let src_name = format!("src_{total_cases}.txt");
                        fs::write(ws_dir.join(&src_name), "payload").unwrap();
                        let res = svc.move_path_for_test(&src_name, shell).await;
                        assert!(res.is_err(), "MoveDst must HardBlock {shell}");
                        assert!(ws_dir.join(&src_name).exists());
                        assert!(!ws_dir.join(shell).exists());
                    }
                    Entry::DeletePath => {
                        // DeletePath on non-existent or unapproved shell must fail in DenyDefault / AutoWriteOnly (no delete grant),
                        // and even in Trusted/FullAuto is governed by normal Delete rules (NOT HardBlocked).
                        let dec = classify_path_with_op(Path::new(shell), WriteOpKind::Delete);
                        assert_eq!(dec.tier, WritePolicyTier::Normal);
                        // Ensure deleting an existing shell file in DenyDefault fails without deleting
                        let existing_del = format!("del_{total_cases}_{shell}");
                        fs::write(ws_dir.join(&existing_del), "x").unwrap();
                        if matches!(auth, AuthMode::DenyDefault | AuthMode::AutoWriteOnly) {
                            let res = svc.delete_path_for_test(&existing_del).await;
                            assert!(res.is_err());
                            assert!(ws_dir.join(&existing_del).exists());
                        }
                        let _ = fs::remove_file(ws_dir.join(&existing_del));
                    }
                }
            }
        }
        gate.deny_all_and_clear_passes();
    }
    assert_eq!(total_cases, 120);
}

#[tokio::test]
async fn require_single_approval_blocks_all_bypasses_coalescing_full_auto_switch_and_chunk_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("ws");
    let cp_dir = dir.path().join("cp");
    let log_dir = dir.path().join("logs");
    fs::create_dir_all(ws_dir.join(".vscode")).unwrap();
    fs::create_dir_all(ws_dir.join(".claude")).unwrap();
    fs::create_dir_all(ws_dir.join(".husky")).unwrap();
    fs::write(ws_dir.join(".vscode/settings.json"), "{\"a\":1}\n").unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(40),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let captured = Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));
    let cap_cb = Arc::clone(&captured);
    let svc = build_test_service(
        &ws_dir,
        &cp_dir,
        &log_dir,
        true,
        gate.clone(),
        Arc::new(move |req| {
            cap_cb.lock().unwrap().push(req.clone());
        }),
    );

    let guard = PathGuard::new(&ws_dir).unwrap();
    let ws_id = crate::config::compute_workspace_id(guard.canonical_root());
    // Enable both trusted_workspaces AND full_auto_workspaces before calling RequireSingleApproval targets!
    gate.trust_workspace(&ws_id);
    gate.set_workspace_full_auto(&ws_id, true);

    let protected_configs = [
        ".vscode/tasks.json",
        ".vscode/settings.json",
        ".vscode/launch.json",
        ".vscode/mcp.json",
        ".devcontainer/devcontainer.json",
        ".idea/workspace.xml",
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".mcp.json",
        ".cursor/mcp.json",
        ".codex/config.toml",
        ".gemini/settings.json",
        ".envrc",
        ".husky/pre-commit",
        ".githooks/pre-push",
        ".pre-commit-config.yaml",
        "lefthook.yml",
        "mise.toml",
        ".yarnrc.yml",
        ".pnpmfile.cjs",
        ".cargo/config.toml",
        ".lfsconfig",
    ];

    // 1. Even under auto_approve_normal_writes + trusted_workspaces + full_auto, ALL 22 config targets MUST park (prompt) with Red + !allow_session_grant!
    for cfg in protected_configs {
        let res = svc
            .call_write_file_for_test(cfg, "modified", None)
            .await;
        assert!(
            matches!(res, Err(crate::AppError::ApprovalParked(_))),
            "{cfg} must NOT auto-approve under full_auto/trusted"
        );
    }
    {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), protected_configs.len());
        for r in reqs.iter() {
            assert_eq!(r.verified_facts.risk_level, RiskLevel::Red);
            assert!(!r.allow_session_grant);
            assert_eq!(r.allow_similar_prefix, None);
            assert!(ApprovalGate::is_absolute_redline_request(r));
            assert!(ApprovalGate::is_hard_redline_request(r));
        }
    }
    gate.deny_all_and_clear_passes();
    captured.lock().unwrap().clear();

    // 2. Concurrent identical RequireSingleApproval requests MUST NOT coalesce (must produce 2 independent PendingEntry items)
    let gate_conc = ApprovalGate::new_for_test(
        Duration::from_millis(500),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let sink_hits = Arc::new(AtomicUsize::new(0));
    let fp = ApprovalFingerprint {
        workspace_id: ws_id.clone(),
        tool_name: "write_file".into(),
        canonical_args_hash: "same_vscode_hash".into(),
    };
    let g1 = gate_conc.clone();
    let s1 = Arc::clone(&sink_hits);
    let fp1 = fp.clone();
    let w1 = ws_id.clone();
    let h1 = tokio::spawn(async move {
        g1.request_with_target(
            ApprovalRequest {
                id: "conc-1".into(),
                workspace_id: w1,
                kind: ApprovalKind::FileWrite,
                allow_session_grant: true,
                fingerprint: Some(fp1),
                ..Default::default()
            },
            Some(PathBuf::from(".vscode/settings.json")),
            &move |_| {
                s1.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await
    });
    while gate_conc.pending_count() == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let g2 = gate_conc.clone();
    let s2 = Arc::clone(&sink_hits);
    let fp2 = fp.clone();
    let w2 = ws_id.clone();
    let h2 = tokio::spawn(async move {
        g2.request_with_target(
            ApprovalRequest {
                id: "conc-2".into(),
                workspace_id: w2,
                kind: ApprovalKind::FileWrite,
                allow_session_grant: true,
                fingerprint: Some(fp2),
                ..Default::default()
            },
            Some(PathBuf::from(".vscode/settings.json")),
            &move |_| {
                s2.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(sink_hits.load(Ordering::SeqCst), 2, "must NOT coalesce RequireSingleApproval");
    assert_eq!(gate_conc.pending_count(), 2);

    // Switching workspace to full_auto + trusted while queued MUST NOT drain or release either pending item!
    gate_conc.trust_workspace(&ws_id);
    gate_conc.set_workspace_full_auto(&ws_id, true);
    assert!(!gate_conc.resolve_with_full_auto("conc-1", true));
    assert_eq!(gate_conc.pending_count(), 2);

    // Resolving conc-1 only resolves conc-1; conc-2 must still require its own independent confirmation!
    assert!(gate_conc.resolve_with_options("conc-1", true, true, true, None));
    assert_eq!(h1.await.unwrap(), ApprovalDecision::ApprovedOnce);
    assert_eq!(gate_conc.pending_count(), 1);
    assert!(gate_conc.resolve("conc-2", false, false));
    assert_eq!(h2.await.unwrap(), ApprovalDecision::Denied);

    // 3. chunk_token NEVER issued or consumed across all branches for RequireSingleApproval & HardBlocked
    gate.revoke_workspace_trust(&ws_id);
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"{\"ok\":true}");
    let g_bin = gate.clone();
    svc.set_approval_sink(Arc::new(move |r| {
        g_bin.resolve_with_options(&r.id, true, true, true, None);
    }));
    let bin_ok = svc
        .call_write_binary_for_test(".mcp.json", &b64, false, None)
        .await
        .unwrap();
    assert!(
        bin_ok["chunk_token"].is_null(),
        "RequireSingleApproval binary write must NEVER issue chunk_token: {:?}",
        bin_ok
    );

    // Forged or directly requested chunk_token is ALWAYS rejected for RequireSingleApproval & HardBlocked
    assert!(gate
        .try_issue_binary_chunk_token(&ws_id, Path::new(".vscode/settings.json"))
        .is_none());
    assert!(gate
        .try_issue_binary_chunk_token(&ws_id, Path::new("evil.lnk"))
        .is_none());
    assert_eq!(
        gate.issue_binary_chunk_token(&ws_id, Path::new(".mcp.json")),
        ""
    );
    assert!(!gate.verify_and_consume_binary_chunk(
        &ws_id,
        Path::new(".mcp.json"),
        "anything"
    ));

    // Even direct ApprovalGate calls with BinaryWrite on .mcp.json under one_time_pass / full_auto / trusted / resolve never issue chunk_token
    let bin_fp = ApprovalFingerprint {
        workspace_id: ws_id.clone(),
        tool_name: "write_binary_file".into(),
        canonical_args_hash: "bin_mcp".into(),
    };
    let g_b1 = gate.clone();
    let d_b1 = gate
        .request_with_target(
            ApprovalRequest {
                id: "bin-mcp-1".into(),
                workspace_id: ws_id.clone(),
                kind: ApprovalKind::BinaryWrite { chunk_token: None },
                allow_session_grant: true,
                fingerprint: Some(bin_fp.clone()),
                ..Default::default()
            },
            Some(PathBuf::from(".mcp.json")),
            &move |r| {
                assert!(g_b1.resolve_with_options(&r.id, true, true, true, None));
            },
        )
        .await;
    assert_eq!(d_b1, ApprovalDecision::ApprovedOnce);
    // Second request must still prompt (no one_time_pass, no session grant)
    let g_b2 = gate.clone();
    let d_b2 = gate
        .request_with_target(
            ApprovalRequest {
                id: "bin-mcp-2".into(),
                workspace_id: ws_id.clone(),
                kind: ApprovalKind::BinaryWrite { chunk_token: None },
                fingerprint: Some(bin_fp),
                ..Default::default()
            },
            Some(PathBuf::from(".mcp.json")),
            &move |r| {
                assert!(g_b2.resolve(&r.id, false, false));
            },
        )
        .await;
    assert_eq!(d_b2, ApprovalDecision::Denied);
}

#[tokio::test]
async fn ntfs_16_plus_real_file_ops_and_checkpoint_01c_drift_absent_move_lru_and_legacy_compat() {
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
    let g_ok = gate.clone();
    let svc = build_test_service(
        &ws,
        &cp,
        &logs,
        true,
        gate.clone(),
        Arc::new(move |r| {
            g_ok.resolve(&r.id, true, false);
        }),
    );
    let guard = PathGuard::new(&ws).unwrap();
    let ws_id = crate::config::compute_workspace_id(guard.canonical_root());
    let store = CheckpointStore::new(&cp, 10 * 1024 * 1024)
        .unwrap()
        .scoped(Arc::new(guard.clone()));

    // Ops 1-2: Create new file (Absent -> present) and undo safely deletes exclusive AI file
    let w1 = svc
        .call_write_file_for_test("ntfs_new.txt", "created_by_ai\n", None)
        .await
        .unwrap();
    let cp1 = w1["checkpoint_id"].as_str().unwrap().to_string();
    assert!(ws.join("ntfs_new.txt").exists());
    assert!(store.check_restore_conflict(&ws_id, &cp1).unwrap().is_none());
    store.undo_single(&ws_id, &cp1).unwrap();
    assert!(!ws.join("ntfs_new.txt").exists());

    // Ops 3-4: Create new file -> user edits it -> undo MUST fail with structured CHECKPOINT_DRIFT_CONFLICT!
    let w2 = svc
        .call_write_file_for_test("ntfs_new_drift.txt", "ai_v1\n", None)
        .await
        .unwrap();
    let cp2 = w2["checkpoint_id"].as_str().unwrap().to_string();
    fs::write(ws.join("ntfs_new_drift.txt"), "human_edit\n").unwrap();
    let conflict2 = store.check_restore_conflict(&ws_id, &cp2).unwrap().unwrap();
    assert_eq!(conflict2.code, "CHECKPOINT_DRIFT_CONFLICT");
    let err2 = store.undo_single(&ws_id, &cp2).unwrap_err().to_string();
    assert!(err2.contains("CHECKPOINT_DRIFT_CONFLICT"));
    assert_eq!(fs::read_to_string(ws.join("ntfs_new_drift.txt")).unwrap(), "human_edit\n");

    // Ops 5-6: Overwrite existing file -> exact byte restore (preserving UTF-8 BOM & CRLF!)
    let bom_crlf = "\u{feff}line1\r\nline2\r\n";
    fs::write(ws.join("bom_crlf.txt"), bom_crlf.as_bytes()).unwrap();
    let w3 = svc
        .call_write_file_for_test("bom_crlf.txt", "line1\nchanged\n", None)
        .await
        .unwrap();
    let cp3 = w3["checkpoint_id"].as_str().unwrap().to_string();
    let dec_after = read_text_lossless(&guard.validate_read("bom_crlf.txt").unwrap(), usize::MAX).unwrap();
    assert_eq!(dec_after.encoding, TextEncodingKind::Utf8Bom);
    assert_eq!(dec_after.line_ending, LineEnding::Crlf);
    store.undo_single(&ws_id, &cp3).unwrap();
    assert_eq!(fs::read(ws.join("bom_crlf.txt")).unwrap(), bom_crlf.as_bytes());

    // Ops 7-8: Edit file -> human modifies file -> undo MUST fail with drift conflict without overwriting human change
    fs::write(ws.join("editable.rs"), "fn demo() { 1 }\n").unwrap();
    let e1 = svc
        .edit_file_for_test("editable.rs", "1", "2")
        .await
        .unwrap();
    let cp_e1 = e1["checkpoint_id"].as_str().unwrap().to_string();
    fs::write(ws.join("editable.rs"), "fn demo() { 999 }\n").unwrap();
    let err_e1 = store.undo_single(&ws_id, &cp_e1).unwrap_err().to_string();
    assert!(err_e1.contains("CHECKPOINT_DRIFT_CONFLICT"));
    assert_eq!(fs::read_to_string(ws.join("editable.rs")).unwrap(), "fn demo() { 999 }\n");

    // Ops 9-10: Edit file -> no human change -> clean restore
    fs::write(ws.join("editable2.rs"), "let x = 10;\n").unwrap();
    let e2 = svc
        .edit_file_for_test("editable2.rs", "10", "20")
        .await
        .unwrap();
    let cp_e2 = e2["checkpoint_id"].as_str().unwrap().to_string();
    assert_eq!(fs::read_to_string(ws.join("editable2.rs")).unwrap(), "let x = 20;\n");
    store.undo_single(&ws_id, &cp_e2).unwrap();
    assert_eq!(fs::read_to_string(ws.join("editable2.rs")).unwrap(), "let x = 10;\n");

    // Ops 11-12: Binary write & append + restore
    let b1 = base64::engine::general_purpose::STANDARD.encode(b"\x00\x01\x02");
    fs::write(ws.join("bin.dat"), b"\xff\xfe").unwrap();
    let wb = svc
        .call_write_binary_for_test("bin.dat", &b1, true, None)
        .await
        .unwrap();
    let cp_wb = wb["checkpoint_id"].as_str().unwrap().to_string();
    assert_eq!(fs::read(ws.join("bin.dat")).unwrap(), b"\xff\xfe\x00\x01\x02");
    store.undo_single(&ws_id, &cp_wb).unwrap();
    assert_eq!(fs::read(ws.join("bin.dat")).unwrap(), b"\xff\xfe");

    // Ops 13-14: Move overwriting existing target -> restore restores BOTH moved_from AND overwritten target!
    fs::write(ws.join("mv_src.txt"), "SOURCE_DATA").unwrap();
    fs::write(ws.join("mv_dst.txt"), "OLD_DST_DATA").unwrap();
    let mv1 = svc.move_path_for_test("mv_src.txt", "mv_dst.txt").await.unwrap();
    let cp_mv1 = mv1["checkpoint_id"].as_str().unwrap().to_string();
    assert!(!ws.join("mv_src.txt").exists());
    assert_eq!(fs::read_to_string(ws.join("mv_dst.txt")).unwrap(), "SOURCE_DATA");
    store.undo_single(&ws_id, &cp_mv1).unwrap();
    assert_eq!(fs::read_to_string(ws.join("mv_src.txt")).unwrap(), "SOURCE_DATA");
    assert_eq!(fs::read_to_string(ws.join("mv_dst.txt")).unwrap(), "OLD_DST_DATA");

    // Ops 15-16: Move -> user recreates file at mv_src OR edits mv_dst -> drift conflict blocks restore!
    let mv2 = svc.move_path_for_test("mv_src.txt", "mv_dst.txt").await.unwrap();
    let cp_mv2 = mv2["checkpoint_id"].as_str().unwrap().to_string();
    fs::write(ws.join("mv_src.txt"), "HUMAN_RECREATED").unwrap();
    let err_mv2 = store.undo_single(&ws_id, &cp_mv2).unwrap_err().to_string();
    assert!(err_mv2.contains("CHECKPOINT_DRIFT_CONFLICT"));
    assert_eq!(fs::read_to_string(ws.join("mv_src.txt")).unwrap(), "HUMAN_RECREATED");

    // Op 17: Move existing shell file OUT (MoveSrc=Normal, MoveDst=Normal) + HardBlocked restore prohibition
    fs::write(ws.join("legacy.lnk"), b"LNK_BYTES").unwrap();
    let mv_lnk = svc.move_path_for_test("legacy.lnk", "legacy_backup.bin").await.unwrap();
    let cp_lnk = mv_lnk["checkpoint_id"].as_str().unwrap().to_string();
    assert!(!ws.join("legacy.lnk").exists());
    assert_eq!(fs::read(ws.join("legacy_backup.bin")).unwrap(), b"LNK_BYTES");
    // Attempting to restore must NEVER recreate legacy.lnk!
    let err_lnk_restore = store.undo_single(&ws_id, &cp_lnk).unwrap_err().to_string();
    assert!(err_lnk_restore.contains("CHECKPOINT_HARDBLOCKED_RESTORE_FORBIDDEN"));
    assert!(!ws.join("legacy.lnk").exists());

    // Op 18: Delete-like post_write_absent drift (user recreates deleted file -> conflict blocks silent overwrite)
    fs::write(ws.join("del_target.txt"), "BEFORE_DEL").unwrap();
    let del_canon = guard.validate_write("del_target.txt").unwrap();
    let cp_del = store
        .snapshot_tx_before_mutation(&ws_id, &del_canon, "delete", None)
        .unwrap();
    fs::remove_file(ws.join("del_target.txt")).unwrap();
    store.record_post_write(&ws_id, &cp_del, &del_canon).unwrap();
    fs::write(ws.join("del_target.txt"), "HUMAN_NEW_CONTENT").unwrap();
    let err_del = store.undo_single(&ws_id, &cp_del).unwrap_err().to_string();
    assert!(err_del.contains("CHECKPOINT_DRIFT_CONFLICT"));
    assert_eq!(fs::read_to_string(ws.join("del_target.txt")).unwrap(), "HUMAN_NEW_CONTENT");

    // Op 19: Legacy index.json without post_write_sha256/before_state/moved_from_sha256 deserializes and restores cleanly
    let legacy_cp = dir.path().join("legacy_cp");
    let legacy_ws = dir.path().join("legacy_ws");
    fs::create_dir_all(&legacy_ws).unwrap();
    let legacy_file = legacy_ws.join("old.txt");
    fs::write(&legacy_file, "new_data").unwrap();
    let legacy_store = CheckpointStore::new(&legacy_cp, 1024 * 1024).unwrap();
    let legacy_ws_id = "ws_legacy";
    let old_bytes = b"old_data";
    use sha2::Digest;
    let old_sha = hex::encode(sha2::Sha256::digest(old_bytes));
    fs::write(legacy_cp.join("blobs").join(&old_sha), old_bytes).unwrap();
    fs::create_dir_all(legacy_cp.join("workspaces").join(legacy_ws_id)).unwrap();
    let legacy_index = serde_json::json!({
        "entries": [{
            "id": "cp_legacy_1",
            "workspace_id": legacy_ws_id,
            "ts_unix_secs": 1700000000u64,
            "op": "write",
            "target_path": legacy_file,
            "existed_before": true,
            "blob_sha256": old_sha,
            "moved_from": null,
            "undone": false
        }]
    });
    fs::write(
        legacy_cp
            .join("workspaces")
            .join(legacy_ws_id)
            .join("index.json"),
        serde_json::to_vec_pretty(&legacy_index).unwrap(),
    )
    .unwrap();
    legacy_store.undo_single(legacy_ws_id, "cp_legacy_1").unwrap();
    assert_eq!(fs::read_to_string(&legacy_file).unwrap(), "old_data");

    // Op 20: In-flight transaction snapshot is protected from concurrent LRU eviction before commit!
    let lru_cp = dir.path().join("lru_cp");
    let lru_ws = dir.path().join("lru_ws");
    fs::create_dir_all(&lru_ws).unwrap();
    let lru_guard = PathGuard::new(&lru_ws).unwrap();
    let lru_store = CheckpointStore::new(&lru_cp, 300).unwrap();
    fs::write(lru_ws.join("tx1.txt"), "A".repeat(200)).unwrap();
    let tx1_canon = lru_guard.validate_write("tx1.txt").unwrap();
    let tx1_id = lru_store
        .snapshot_tx_before_mutation("ws_lru", &tx1_canon, "write", None)
        .unwrap();
    let tx1_sha = hex::encode(sha2::Sha256::digest("A".repeat(200).as_bytes()));
    // Concurrent tx2 writes 200 bytes (200 + 200 = 400 > 300 cap): tx1's in-flight blob MUST NOT be evicted while tx1 is uncommitted!
    fs::write(lru_ws.join("tx2.txt"), "B".repeat(200)).unwrap();
    let tx2_canon = lru_guard.validate_write("tx2.txt").unwrap();
    let tx2_id = lru_store
        .snapshot_tx_before_mutation("ws_lru", &tx2_canon, "write", None)
        .unwrap();
    assert!(
        lru_cp.join("blobs").join(&tx1_sha).exists(),
        "in-flight tx1 snapshot must NOT be evicted before tx1 commits"
    );
    fs::write(lru_ws.join("tx1.txt"), "tx1_new").unwrap();
    lru_store.record_post_write("ws_lru", &tx1_id, &tx1_canon).unwrap();
    fs::write(lru_ws.join("tx2.txt"), "tx2_new").unwrap();
    lru_store.record_post_write("ws_lru", &tx2_id, &tx2_canon).unwrap();
}

#[tokio::test]
async fn edit_delete_and_move_enforce_single_approval_and_move_src_dst_asymmetry() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let cp = dir.path().join("cp");
    let logs = dir.path().join("logs");
    fs::create_dir_all(ws.join(".vscode")).unwrap();
    fs::create_dir_all(ws.join(".husky")).unwrap();
    fs::write(ws.join(".vscode/settings.json"), "{\"a\":1}\n").unwrap();
    fs::write(ws.join(".husky/pre-commit"), "echo ok\n").unwrap();
    fs::write(ws.join("plain.txt"), "hi\n").unwrap();
    fs::write(ws.join("old.lnk"), b"LNK").unwrap();

    let gate = ApprovalGate::new_for_test(
        Duration::from_millis(30),
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let captured = Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));
    let cap_cb = Arc::clone(&captured);
    let svc = build_test_service(
        &ws,
        &cp,
        &logs,
        true,
        gate.clone(),
        Arc::new(move |r| {
            cap_cb.lock().unwrap().push(r.clone());
        }),
    );

    let guard = PathGuard::new(&ws).unwrap();
    let ws_id = crate::config::compute_workspace_id(guard.canonical_root());
    gate.trust_workspace(&ws_id);
    gate.set_workspace_full_auto(&ws_id, true);

    // 1. edit_file, delete_path, move_path on RequireSingleApproval MUST park (prompt Red, !allow_session_grant) even under full_auto
    assert!(matches!(
        svc.edit_file_for_test(".vscode/settings.json", "1", "2").await,
        Err(crate::AppError::ApprovalParked(_))
    ));
    assert!(matches!(
        svc.delete_path_for_test(".husky/pre-commit").await,
        Err(crate::AppError::ApprovalParked(_))
    ));
    assert!(matches!(
        svc.move_path_for_test(".vscode/settings.json", "plain.txt").await,
        Err(crate::AppError::ApprovalParked(_))
    ));
    assert!(matches!(
        svc.move_path_for_test("plain.txt", ".vscode/tasks.json").await,
        Err(crate::AppError::ApprovalParked(_))
    ));

    {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 4);
        for r in reqs.iter() {
            assert_eq!(r.verified_facts.risk_level, RiskLevel::Red);
            assert!(!r.allow_session_grant);
            assert_eq!(r.allow_similar_prefix, None);
        }
    }
    gate.deny_all_and_clear_passes();
    captured.lock().unwrap().clear();

    // 2. MoveSrc = .vscode/settings.json & MoveDst = evil.lnk -> HardBlocked wins!
    let err = svc
        .move_path_for_test(".vscode/settings.json", "evil.lnk")
        .await
        .unwrap_err();
    assert!(matches!(err, crate::AppError::Security(_)));
    assert!(captured.lock().unwrap().is_empty(), "HardBlocked must reject before prompting");

    // 3. MoveSrc = old.lnk & MoveDst = .vscode/mcp.json -> RequireSingleApproval wins!
    assert!(matches!(
        svc.move_path_for_test("old.lnk", ".vscode/mcp.json").await,
        Err(crate::AppError::ApprovalParked(_))
    ));
    assert_eq!(captured.lock().unwrap().len(), 1);
    assert_eq!(captured.lock().unwrap()[0].verified_facts.risk_level, RiskLevel::Red);
    gate.deny_all_and_clear_passes();

    // 4. MoveSrc = old.lnk & MoveDst = old.lnk.bak under full_auto -> Normal move succeeds (not HardBlocked)!
    let mv_out = svc
        .move_path_for_test("old.lnk", "old.lnk.bak")
        .await
        .unwrap();
    assert_eq!(mv_out["to"], "old.lnk.bak");
    assert!(!ws.join("old.lnk").exists());
    assert!(ws.join("old.lnk.bak").exists());
}

