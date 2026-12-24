use crate::config::{compute_workspace_id, AppConfig, WorkspaceBookmark};
use crate::dto::SwitchWorkspaceOutcome;
use crate::mcp::tools::McpToolsPolicy;
use crate::security::path_guard::PathGuard;
use crate::state::{now_unix_secs, ActiveWorkspace, AppRuntimeState, ROOT_CHANGE_LOCK};
use crate::AppError;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) fn build_guard(root: &Path, cfg: &AppConfig, data: Option<&Path>, startup: bool) -> Result<Arc<PathGuard>, AppError> {
    let mut guard = PathGuard::new(root)?;
    if let Some(path) = data { guard.protect_data(path); }
    for p in &cfg.extra_workspaces {
        let pol = cfg.policy_for_workspace(&compute_workspace_id(p));
        if let Err(e) = guard.add_root(p, pol.read_only, pol.auto_approve_normal_writes, pol.auto_approve_readonly_cmds) {
            // An unplugged drive must not prevent startup or widen access.
            if !startup { return Err(e); }
        }
    }
    Ok(Arc::new(guard))
}

pub fn switch_workspace_sync(
    state: &AppRuntimeState,
    new_root: &Path,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    let outcome = {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let canonical = PathGuard::new(new_root)?.canonical_root().to_owned();
        PathGuard::check_project_root(&canonical)?;
        let old_ws_id = state.active_workspace().workspace_id.clone();

        let mut settings = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        settings
            .extra_workspaces
            .retain(|p| compute_workspace_id(p) != compute_workspace_id(&canonical));
        let new_guard = build_guard(
            &canonical,
            &settings,
            state.paths.as_ref().map(|p| p.root.as_path()),
            false,
        )?;
        let new_ws_id = compute_workspace_id(new_guard.canonical_root());

        let target_path = Some(new_guard.canonical_root().to_string_lossy().into_owned());
        let active_jobs = state.jobs.active_job_count(&old_ws_id);
        if active_jobs > 0 && !terminate_old_jobs {
            return Ok(SwitchWorkspaceOutcome {
                switched: false,
                requires_job_confirm: true,
                active_job_count: active_jobs,
                workspace_id: old_ws_id,
                previous_workspace_id: None,
                target_path,
            });
        }

        if active_jobs > 0 && terminate_old_jobs {
            let _ = state.jobs.kill_workspace_jobs(&old_ws_id);
        }

        let new_extra = settings.extra_workspaces;
        let canonical_root = new_guard.canonical_root().to_path_buf();
        let ws_policy = state.update_config(|cfg| {
            let pol = cfg.policy_for_workspace(&new_ws_id);
            cfg.extra_workspaces = new_extra;
            cfg.active_workspace = Some(canonical_root.clone());
            cfg.set_workspace_policy(&new_ws_id, pol.clone());
            cfg.record_workspace(WorkspaceBookmark {
                workspace_id: new_ws_id.clone(),
                path: canonical_root,
                read_only: pol.read_only,
                last_used_unix: now_unix_secs(),
            });
            pol
        })?;
        let read_only = ws_policy.read_only;

        // Always clear session whitelist & deny pending approvals in old workspace on switch; preserve tunnel & MCP token!
        state.approval_gate.deny_all_and_clear_passes();
        state.approval_gate.clear_session_whitelist();
        *state
            .last_mcp_connected
            .write()
            .unwrap_or_else(|p| p.into_inner()) = None;

        *state
            .active_workspace
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Arc::new(ActiveWorkspace {
            workspace_id: new_ws_id.clone(),
            path_guard: Arc::clone(&new_guard),
            read_only,
        });

        state
            .mcp_service
            .swap_workspace(new_guard, new_ws_id.clone(), read_only);
        state.mcp_service.update_policy(McpToolsPolicy {
            auto_approve_readonly_cmds: ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: ws_policy.auto_approve_normal_writes,
        });

        SwitchWorkspaceOutcome {
            switched: true,
            requires_job_confirm: false,
            active_job_count: 0,
            workspace_id: new_ws_id,
            previous_workspace_id: Some(old_ws_id),
            target_path,
        }
    };
    let latest_policies = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_policies
        .clone();
    state.approval_gate.sync_workspace_policies(&latest_policies);

    Ok(outcome)
}

pub(crate) async fn switch_workspace_async(
    state: Arc<AppRuntimeState>,
    new_root: PathBuf,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    tokio::task::spawn_blocking(move || switch_workspace_sync(&state, &new_root, terminate_old_jobs))
        .await
        .map_err(|e| AppError::Platform(format!("切换工作区任务异常终止: {}", e)))?
}

pub async fn switch_workspace(
    state: &AppRuntimeState,
    new_root: &Path,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    switch_workspace_sync(state, new_root, terminate_old_jobs)
}

pub(crate) fn sync_extra_workspaces_full_auto(
    cfg: &mut AppConfig,
    active_ws: &str,
    exclude_ws: &str,
    enabled: bool,
) -> (Vec<String>, bool) {
    let mut synced_ids = Vec::new();
    let mut changed = false;
    let extra_paths = cfg.extra_workspaces.clone();
    for extra_path in extra_paths {
        let extra_id = compute_workspace_id(&extra_path);
        if extra_id == exclude_ws || extra_id == active_ws {
            continue;
        }
        let mut extra_pol = cfg.policy_for_workspace(&extra_id);
        if extra_pol.read_only {
            continue;
        }
        if extra_pol.full_auto != enabled || (enabled && !extra_pol.trusted_auto_approve) {
            extra_pol.full_auto = enabled;
            if enabled {
                extra_pol.trusted_auto_approve = true;
            }
            cfg.set_workspace_policy(&extra_id, extra_pol);
            changed = true;
        }
        synced_ids.push(extra_id);
    }
    if changed {
        let active_pol = cfg.policy_for_workspace(active_ws);
        cfg.auto_approve_readonly_cmds = active_pol.auto_approve_readonly_cmds;
        cfg.auto_approve_normal_writes = active_pol.auto_approve_normal_writes;
    }
    (synced_ids, changed)
}

#[cfg(test)]
mod multi_root_tests {
    use super::*;
    use crate::approval_flow::*;
    use crate::ball::encode_utf16_clipboard_no_bom;
    use crate::config::*;
    use crate::security::approval::*;
    use crate::security::cmd_guard::RiskLevel;
    use crate::security::path_guard::PathGuard;
    use std::time::Duration;
    #[test]
    fn legacy_config_and_hot_grants() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("proj_a");
        let b = dir.path().join("proj_b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut old = serde_json::to_value(AppConfig::default()).unwrap();
        old.as_object_mut().unwrap().remove("extra_workspaces");
        assert!(serde_json::from_value::<AppConfig>(old).unwrap().extra_workspaces.is_empty());
        let state = AppRuntimeState::new_for_test(&a);
        let id = state.active_workspace_id();
        state.change_extra(b.clone(), true).unwrap();
        let cfg = state.config.read().unwrap().clone();
        let decoded: AppConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.extra_workspaces.len(), 1);
        let canonical = decoded.extra_workspaces[0].clone();
        assert!(state.path_guard().validate_read(&canonical.to_string_lossy()).is_ok());
        assert!(state.change_extra(b, true).is_err());
        state.change_extra(canonical.clone(), false).unwrap();
        assert!(state.path_guard().validate_read(&canonical.to_string_lossy()).is_err());
        assert_eq!(id, state.active_workspace_id());
    }

    #[test]
    fn clipboard_utf16_encoder_has_no_bom_and_ends_with_nul() {
        let wide = encode_utf16_clipboard_no_bom("e9c0ba7e5f319727");
        assert_eq!(wide.first().copied(), Some('e' as u16));
        assert_ne!(wide.first().copied(), Some(0xFEFF));
        assert_eq!(wide.last().copied(), Some(0));
        assert_eq!(wide.len(), "e9c0ba7e5f319727".len() + 1);

        let zh = encode_utf16_clipboard_no_bom("智枢");
        assert_ne!(zh.first().copied(), Some(0xFEFF));
        assert_eq!(zh.last().copied(), Some(0));
        assert_eq!(String::from_utf16(&zh[..zh.len() - 1]).unwrap(), "智枢");
    }

    #[tokio::test]
    async fn resolve_approval_core_rejects_whitespace_only_edited_command_without_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(600),
            Duration::from_secs(600),
        );
        let st = AppRuntimeState::new_for_test_with_approval(tmp.path(), gate.clone());
        let ws_id = st.active_workspace_id();

        let gate_wait = gate.clone();
        let ws_wait = ws_id.clone();
        let waiter = tokio::spawn(async move {
            gate_wait
                .request(
                    ApprovalRequest {
                        id: "req-ws-only-edit".into(),
                        workspace_id: ws_wait,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        title: "执行命令".into(),
                        detail: "echo safe".into(),
                        allow_session_grant: true,
                        editable_command: Some("echo safe".into()),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("echo safe".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 1);

        let err = resolve_approval_core(
            &st,
            "req-ws-only-edit",
            true,
            false,
            Some("   ".into()),
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(err.contains("空白字符"));
        assert_eq!(gate.pending_count(), 0);
        assert_eq!(
            waiter.await.unwrap(),
            crate::security::approval::ApprovalDecision::Denied
        );
    }

    #[test]
    fn change_extra_preserves_and_propagates_full_auto_without_losing_state() {
        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        let extra_ro = dir.path().join("extra_ro");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();
        std::fs::create_dir(&extra_ro).unwrap();

        let st = AppRuntimeState::new_for_test(&main_ws);
        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);
        let extra_ro_canon = PathGuard::new(&extra_ro).unwrap().canonical_root().to_owned();
        let extra_ro_id = compute_workspace_id(&extra_ro_canon);

        // 1. 主工作区开启全自动
        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);

        // 预设 extra_ro 为只读工作区策略
        {
            let mut cfg = st.config.write().unwrap();
            let mut ro_pol = cfg.policy_for_workspace(&extra_ro_id);
            ro_pol.read_only = true;
            cfg.set_workspace_policy(&extra_ro_id, ro_pol);
        }

        // 2. 添加非只读额外目录：主工作区全自动不能丢失，且新额外目录同步开启全自动
        st.change_extra(extra_rw.clone(), true).unwrap();
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(st.approval_gate.is_workspace_trusted(&extra_rw_id));
        {
            let cfg = st.config.read().unwrap();
            let pol = cfg.policy_for_workspace(&extra_rw_id);
            assert!(pol.full_auto);
            assert!(pol.trusted_auto_approve);
        }

        // 3. 添加只读额外目录：只读目录不得被开启全自动，主目录与可写额外目录保持全自动
        st.change_extra(extra_ro.clone(), true).unwrap();
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));

        // 4. 移除额外目录：主工作区全自动依然保持开启
        st.change_extra(extra_rw_canon, false).unwrap();
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.snapshot().workspace_full_auto);
    }

    #[tokio::test]
    async fn full_auto_links_extra_workspaces_and_keeps_absolute_redlines_blocked() {
        use crate::security::approval::{ApprovalDecision, ApprovalKind, VerifiedApprovalFacts};
        use crate::security::cmd_guard::{CmdGuard, RiskLevel};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        let extra_ro = dir.path().join("extra_ro");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();
        std::fs::create_dir(&extra_ro).unwrap();

        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(80),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(&main_ws, gate.clone());
        st.mcp_service.update_policy(McpToolsPolicy {
            auto_approve_readonly_cmds: false,
            auto_approve_normal_writes: false,
        });

        let sink_calls = Arc::new(AtomicUsize::new(0));
        let sink_counter = Arc::clone(&sink_calls);
        let gate_sink = gate.clone();
        st.mcp_service.set_approval_sink(Arc::new(move |req| {
            sink_counter.fetch_add(1, Ordering::SeqCst);
            gate_sink.resolve(&req.id, false, false);
        }));

        st.change_extra(extra_rw.clone(), true).unwrap();
        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);
        let extra_ro_canon = PathGuard::new(&extra_ro).unwrap().canonical_root().to_owned();
        let extra_ro_id = compute_workspace_id(&extra_ro_canon);

        {
            let mut cfg = st.config.write().unwrap();
            let mut ro_pol = cfg.policy_for_workspace(&extra_ro_id);
            ro_pol.read_only = true;
            cfg.set_workspace_policy(&extra_ro_id, ro_pol);
        }
        st.change_extra(extra_ro.clone(), true).unwrap();

        // 主面板一键开启全自动：主目录 + 非只读额外目录联动生效，只读目录保持不变
        let (_, enabled) = st.apply_workspace_full_auto(None, true).unwrap();
        assert!(enabled);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        {
            let cfg = st.config.read().unwrap();
            assert!(cfg.policy_for_workspace(&main_id).full_auto);
            assert!(cfg.policy_for_workspace(&extra_rw_id).full_auto);
            assert!(!cfg.policy_for_workspace(&extra_ro_id).full_auto);
        }

        // 1. 常规写文件（主目录 + 额外目录）静默放行
        st.mcp_service
            .call_write_file_for_test("normal.txt", "main-ok", None)
            .await
            .unwrap();
        let extra_normal = extra_rw_canon.join("extra_normal.txt");
        st.mcp_service
            .call_write_file_for_test(&extra_normal.to_string_lossy(), "extra-ok", None)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(main_ws.join("normal.txt")).unwrap(), "main-ok");
        assert_eq!(std::fs::read_to_string(&extra_normal).unwrap(), "extra-ok");

        // 2. 脚本写入（主目录 + 额外目录）静默放行
        st.mcp_service
            .call_write_file_for_test("run_task.ps1", "Write-Output 'ok'\n", None)
            .await
            .unwrap();
        let extra_script = extra_rw_canon.join("deploy.py");
        st.mcp_service
            .call_write_file_for_test(&extra_script.to_string_lossy(), "print('ok')\n", None)
            .await
            .unwrap();
        assert!(main_ws.join("run_task.ps1").is_file());
        assert!(extra_script.is_file());

        // 3. 常规 Yellow 命令在主目录与额外目录均静默放行
        let guard = st.path_guard();
        for cmd in [
            "ssh -n user@example.com hostname",
            "foreach ($i in 1..2) { Write-Output $i }",
            "Get-CimInstance Win32_OperatingSystem",
            "python a.py",
        ] {
            let class = CmdGuard::classify(cmd, &guard);
            assert_eq!(class.level, RiskLevel::Yellow, "expected Yellow for `{cmd}`");
            for ws_id in [&main_id, &extra_rw_id] {
                let sc = Arc::clone(&sink_calls);
                let dec = st
                    .approval_gate
                    .request(
                        ApprovalRequest {
                            id: format!("fa-yellow-{ws_id}-{cmd}"),
                            workspace_id: ws_id.clone(),
                            kind: ApprovalKind::Command(RiskLevel::Yellow),
                            verified_facts: VerifiedApprovalFacts {
                                raw_command: Some(cmd.into()),
                                risk_level: RiskLevel::Yellow,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                        &move |_| {
                            sc.fetch_add(1, Ordering::SeqCst);
                        },
                    )
                    .await;
                assert!(
                    matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                    "expected silent approval for `{cmd}` in `{ws_id}`"
                );
            }
        }
        assert_eq!(sink_calls.load(Ordering::SeqCst), 0);

        // 4. 绝对红线依然严格拦截（.lingo/rules.md、~/.ssh 凭证读取、rm -rf /）
        assert!(st
            .mcp_service
            .call_write_file_for_test(".lingo/rules.md", "hijack", None)
            .await
            .is_err());
        let extra_lingo = extra_rw_canon.join(".lingo").join("rules.md");
        assert!(st
            .mcp_service
            .call_write_file_for_test(&extra_lingo.to_string_lossy(), "hijack", None)
            .await
            .is_err());
        assert!(!main_ws.join(".lingo").join("rules.md").exists());
        assert!(!extra_lingo.exists());

        for red_cmd in ["cat ~/.ssh/id_rsa", "rm -rf /"] {
            let class = CmdGuard::classify(red_cmd, &guard);
            assert_eq!(class.level, RiskLevel::Red, "expected Red for `{red_cmd}`");
            let before = sink_calls.load(Ordering::SeqCst);
            let sc = Arc::clone(&sink_calls);
            let gate_reject = st.approval_gate.clone();
            let dec = st
                .approval_gate
                .request(
                    ApprovalRequest {
                        id: format!("fa-red-{red_cmd}"),
                        workspace_id: main_id.clone(),
                        kind: ApprovalKind::Command(RiskLevel::Red),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some(red_cmd.into()),
                            risk_level: RiskLevel::Red,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &move |req| {
                        sc.fetch_add(1, Ordering::SeqCst);
                        gate_reject.resolve(&req.id, false, false);
                    },
                )
                .await;
            assert_eq!(dec, ApprovalDecision::Denied);
            assert_eq!(sink_calls.load(Ordering::SeqCst), before + 1);
        }

        // 5. 关闭全自动时，主目录与非只读额外目录同步关闭，只读目录策略保持不变
        let (_, disabled) = st.apply_workspace_full_auto(None, false).unwrap();
        assert!(!disabled);
        assert!(!st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(!st.approval_gate.is_workspace_full_auto(&extra_ro_id));
        assert!(st.config.read().unwrap().policy_for_workspace(&extra_ro_id).read_only);
    }

    #[tokio::test]
    async fn resolve_with_full_auto_drains_pending_across_main_and_extra_workspaces() {
        use crate::security::approval::{ApprovalDecision, ApprovalKind, VerifiedApprovalFacts};
        use crate::security::cmd_guard::RiskLevel;

        let dir = tempfile::tempdir().unwrap();
        let main_ws = dir.path().join("main");
        let extra_rw = dir.path().join("extra_rw");
        std::fs::create_dir(&main_ws).unwrap();
        std::fs::create_dir(&extra_rw).unwrap();

        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let st = AppRuntimeState::new_for_test_with_approval(&main_ws, gate.clone());
        st.change_extra(extra_rw.clone(), true).unwrap();

        let main_id = st.active_workspace_id();
        let extra_rw_canon = PathGuard::new(&extra_rw).unwrap().canonical_root().to_owned();
        let extra_rw_id = compute_workspace_id(&extra_rw_canon);

        // 队列中同时存在主目录与额外目录的非红线待审项，以及 1 个额外目录的绝对红线待审项
        let g1 = gate.clone();
        let m1 = main_id.clone();
        let h_main_cmd = tokio::spawn(async move {
            g1.request(
                ApprovalRequest {
                    id: "q-main-cmd".into(),
                    workspace_id: m1,
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("python a.py".into()),
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        let g2 = gate.clone();
        let e2 = extra_rw_id.clone();
        let script_path = extra_rw_canon.join("build.ps1");
        let h_extra_script = tokio::spawn(async move {
            g2.request_with_target(
                ApprovalRequest {
                    id: "q-extra-script".into(),
                    workspace_id: e2,
                    kind: ApprovalKind::ScriptWrite,
                    allow_session_grant: true,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(script_path),
                &|_| {},
            )
            .await
        });

        let g3 = gate.clone();
        let e3 = extra_rw_id.clone();
        let h_extra_cmd = tokio::spawn(async move {
            g3.request(
                ApprovalRequest {
                    id: "q-extra-cmd".into(),
                    workspace_id: e3,
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("ssh -n user@host uptime".into()),
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        let g4 = gate.clone();
        let e4 = extra_rw_id.clone();
        let h_extra_red = tokio::spawn(async move {
            g4.request(
                ApprovalRequest {
                    id: "q-extra-red".into(),
                    workspace_id: e4,
                    kind: ApprovalKind::Command(RiskLevel::Red),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("rm -rf /".into()),
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 4);

        // 点击「以后全自动」放行主目录请求 -> 同时开启主目录与非只读额外目录全自动，并排空跨目录非红线队列
        let out = resolve_approval_core(
            &st,
            "q-main-cmd",
            true,
            false,
            None,
            None,
            None,
            Some("full_auto".into()),
        )
        .unwrap();
        assert!(out.resolved);
        assert!(out.now_full_auto);
        assert!(out.policy_dirty);

        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        {
            let cfg = st.config.read().unwrap();
            assert!(cfg.policy_for_workspace(&main_id).full_auto);
            assert!(cfg.policy_for_workspace(&extra_rw_id).full_auto);
        }

        // 仅剩绝对红线 q-extra-red，其余 3 项均已被即时排空放行
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(
            gate.next_pending_request().map(|r| r.id),
            Some("q-extra-red".to_string())
        );
        assert!(matches!(h_main_cmd.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_extra_script.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_extra_cmd.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));

        // 拒绝剩余红线项后队列彻底清空
        let red_out = resolve_approval_core(
            &st,
            "q-extra-red",
            false,
            false,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(red_out.resolved);
        assert_eq!(gate.pending_count(), 0);
        assert_eq!(h_extra_red.await.unwrap(), ApprovalDecision::Denied);

        // 反向场景：在全新未信任状态下的额外目录请求上点击「以后全自动」也会同步开启并排空主目录待审项
        let _ = st.apply_workspace_full_auto(None, false).unwrap();
        gate.revoke_workspace_trust(&main_id);
        gate.revoke_workspace_trust(&extra_rw_id);
        {
            let mut cfg = st.config.write().unwrap();
            for ws_id in [&main_id, &extra_rw_id] {
                let mut pol = cfg.policy_for_workspace(ws_id);
                pol.trusted_auto_approve = false;
                pol.full_auto = false;
                cfg.set_workspace_policy(ws_id, pol);
            }
        }
        let g_rev1 = gate.clone();
        let e_rev = extra_rw_id.clone();
        let h_rev_extra = tokio::spawn(async move {
            g_rev1
                .request(
                    ApprovalRequest {
                        id: "q-rev-extra".into(),
                        workspace_id: e_rev,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("Get-CimInstance Win32_BIOS".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        let g_rev2 = gate.clone();
        let m_rev = main_id.clone();
        let h_rev_main = tokio::spawn(async move {
            g_rev2
                .request(
                    ApprovalRequest {
                        id: "q-rev-main".into(),
                        workspace_id: m_rev,
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("foreach ($x in 1..2) { $x }".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 2);

        let rev_out = resolve_approval_core(
            &st,
            "q-rev-extra",
            true,
            false,
            None,
            None,
            None,
            Some("full_auto".into()),
        )
        .unwrap();
        assert!(rev_out.resolved);
        assert!(rev_out.now_full_auto);
        assert_eq!(gate.pending_count(), 0);
        assert!(st.approval_gate.is_workspace_full_auto(&main_id));
        assert!(st.approval_gate.is_workspace_full_auto(&extra_rw_id));
        assert!(matches!(h_rev_extra.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(h_rev_main.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
    }

    #[test]
    fn update_config_surfaces_save_error_and_never_reenters() {
        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let st = AppRuntimeState::init_for_app(paths).unwrap();
        let initial_port = st.config.read().unwrap().port;
        let initial_skin = st.config.read().unwrap().skin.clone();

        // 1. Copy-on-write allows reading live config inside mutate closure without re-entrant write-lock deadlock
        let updated_port = st
            .update_config(|cfg| {
                let live_port = st.config.read().unwrap().port;
                assert_eq!(live_port, initial_port);
                cfg.port = initial_port.saturating_add(1);
                cfg.port
            })
            .unwrap();
        assert_eq!(updated_port, initial_port.saturating_add(1));
        assert_eq!(st.config.read().unwrap().port, updated_port);
        assert_eq!(
            AppConfig::load_or_default(&config_file).unwrap().port,
            updated_port
        );

        // 2. Replace config.json with a non-empty directory so save() fails deterministically on all OSes
        let saved_bytes = std::fs::read(&config_file).unwrap();
        std::fs::remove_file(&config_file).unwrap();
        std::fs::create_dir_all(config_file.join("blocking_subdir")).unwrap();

        let save_err = st
            .update_config(|cfg| {
                cfg.port = 59999;
                cfg.skin = "broken-skin".to_string();
            })
            .unwrap_err();
        assert!(
            !save_err.to_string().is_empty(),
            "save failure must surface an explicit error"
        );
        // Live memory must remain intact (rolled back / never committed on save error)
        {
            let live = st.config.read().unwrap();
            assert_eq!(live.port, updated_port);
            assert_eq!(live.skin, initial_skin);
        }

        // 3. Closure error in try_update_config aborts without mutating live memory
        let abort_err = st
            .try_update_config::<()>(|cfg| {
                cfg.port = 58888;
                Err(AppError::Config("aborted".into()))
            })
            .unwrap_err();
        assert!(abort_err.to_string().contains("aborted"));
        assert_eq!(st.config.read().unwrap().port, updated_port);

        // 4. Restore writable config file and verify subsequent updates succeed
        std::fs::remove_dir_all(&config_file).unwrap();
        std::fs::write(&config_file, saved_bytes).unwrap();
        st.update_config(|cfg| {
            cfg.port = initial_port;
        })
        .unwrap();
        assert_eq!(st.config.read().unwrap().port, initial_port);
        assert_eq!(
            AppConfig::load_or_default(&config_file).unwrap().port,
            initial_port
        );
    }

    #[test]
    fn concurrent_workspace_switch_and_readonly_toggle_never_cross_contaminates() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let ws_root = tempfile::tempdir().unwrap();
        let ws_a = ws_root.path().join("ws_a");
        let ws_b = ws_root.path().join("ws_b");
        std::fs::create_dir(&ws_a).unwrap();
        std::fs::create_dir(&ws_b).unwrap();
        let ws_a_canon = PathGuard::new(&ws_a).unwrap().canonical_root().to_owned();
        let ws_b_canon = PathGuard::new(&ws_b).unwrap().canonical_root().to_owned();
        let ws_a_id = compute_workspace_id(&ws_a_canon);
        let ws_b_id = compute_workspace_id(&ws_b_canon);

        let st = Arc::new(AppRuntimeState::init_for_app(paths).unwrap());
        switch_workspace_sync(&st, &ws_a, true).unwrap();

        let done = Arc::new(AtomicBool::new(false));
        let observed = Arc::new(AtomicUsize::new(0));

        let st_switch = Arc::clone(&st);
        let ws_a_t = ws_a.clone();
        let ws_b_t = ws_b.clone();
        let t_switch = std::thread::spawn(move || {
            for i in 0..40 {
                let target = if i % 2 == 0 { &ws_b_t } else { &ws_a_t };
                let out = switch_workspace_sync(&st_switch, target, true).unwrap();
                assert!(out.switched);
            }
        });

        let st_toggle = Arc::clone(&st);
        let t_toggle = std::thread::spawn(move || {
            for i in 0..40 {
                let target_ro = i % 2 == 0;
                let (_ws_id, actual_ro, _) = st_toggle
                    .set_active_workspace_readonly(target_ro)
                    .unwrap();
                assert_eq!(actual_ro, target_ro);
            }
        });

        let st_obs = Arc::clone(&st);
        let done_obs = Arc::clone(&done);
        let obs_count = Arc::clone(&observed);
        let id_a = ws_a_id.clone();
        let id_b = ws_b_id.clone();
        let t_obs = std::thread::spawn(move || {
            while !done_obs.load(Ordering::Relaxed) {
                let snap = st_obs.active_workspace();
                let derived_id = compute_workspace_id(snap.path_guard.canonical_root());
                assert_eq!(
                    derived_id, snap.workspace_id,
                    "active_workspace triple tore between path_guard and workspace_id"
                );
                assert!(
                    snap.workspace_id == id_a || snap.workspace_id == id_b,
                    "unexpected workspace id: {}",
                    snap.workspace_id
                );
                obs_count.fetch_add(1, Ordering::Relaxed);
                std::thread::yield_now();
            }
        });

        t_switch.join().unwrap();
        t_toggle.join().unwrap();
        done.store(true, Ordering::Release);
        t_obs.join().unwrap();

        assert!(observed.load(Ordering::Relaxed) > 0);

        // Verify exact parity between active_workspace snapshot, live config, and persisted config.json
        let final_ws = st.active_workspace();
        assert_eq!(
            compute_workspace_id(final_ws.path_guard.canonical_root()),
            final_ws.workspace_id
        );
        let mem_cfg = st.config.read().unwrap().clone();
        let disk_cfg = AppConfig::load_or_default(&config_file).unwrap();
        for id in [&ws_a_id, &ws_b_id] {
            assert_eq!(
                mem_cfg.policy_for_workspace(id).read_only,
                disk_cfg.policy_for_workspace(id).read_only,
                "live config and persisted config diverged for {}",
                id
            );
        }
        assert_eq!(
            final_ws.read_only,
            mem_cfg.policy_for_workspace(&final_ws.workspace_id).read_only
        );
        assert_eq!(
            final_ws.read_only,
            disk_cfg.policy_for_workspace(&final_ws.workspace_id).read_only
        );
        assert_eq!(
            disk_cfg.active_workspace.as_deref(),
            Some(final_ws.path_guard.canonical_root())
        );

        // Deterministic isolation check: setting ws_a readonly=true and ws_b readonly=false never cross-contaminates
        switch_workspace_sync(&st, &ws_a, true).unwrap();
        st.set_active_workspace_readonly(true).unwrap();
        switch_workspace_sync(&st, &ws_b, true).unwrap();
        st.set_active_workspace_readonly(false).unwrap();
        switch_workspace_sync(&st, &ws_a, true).unwrap();

        let after_ws = st.active_workspace();
        assert_eq!(after_ws.workspace_id, ws_a_id);
        assert!(after_ws.read_only);
        let final_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert!(final_disk.policy_for_workspace(&ws_a_id).read_only);
        assert!(!final_disk.policy_for_workspace(&ws_b_id).read_only);
    }
}
