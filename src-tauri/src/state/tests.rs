use super::AppRuntimeState;
use crate::config::{AppConfig, AppDataPaths};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[test]
fn two_runtime_states_have_isolated_workspace_change_locks() {
    let dir = tempfile::tempdir().unwrap();
    let root_a = dir.path().join("ws_a");
    let root_b = dir.path().join("ws_b");
    let extra_b = dir.path().join("extra_b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();
    std::fs::create_dir(&extra_b).unwrap();

    let state_a = Arc::new(AppRuntimeState::new_for_test(&root_a));
    let state_b = Arc::new(AppRuntimeState::new_for_test(&root_b));

    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let state_a_holder = Arc::clone(&state_a);
    let holder = std::thread::spawn(move || {
        let _guard_a = state_a_holder.lock_workspace_change();
        locked_tx.send(()).unwrap();
        release_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("holder thread should receive release signal");
    });

    locked_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("holder thread should acquire state_a workspace change lock");

    let (b_done_tx, b_done_rx) = mpsc::channel();
    let state_b_worker = Arc::clone(&state_b);
    let extra_b_worker = extra_b.clone();
    let worker_b = std::thread::spawn(move || {
        {
            let _guard_b = state_b_worker.lock_workspace_change();
        }
        let (_, ro, _) = state_b_worker.set_active_workspace_readonly(true).unwrap();
        assert!(ro);
        state_b_worker.change_extra(extra_b_worker, true).unwrap();
        b_done_tx.send(()).unwrap();
    });

    // While state_a's workspace change lock is still held, state_b must complete without blocking.
    b_done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("state_b WorkspaceStore change lock must not be blocked by state_a");

    release_tx.send(()).unwrap();
    holder.join().unwrap();
    worker_b.join().unwrap();

    assert!(!state_a.active_workspace().read_only);
    assert!(state_b.active_workspace().read_only);
    assert_eq!(state_b.config.read().unwrap().extra_workspaces.len(), 1);
}

#[test]
fn concurrent_lock_ordering_workspace_change_persist_and_config_never_deadlocks() {
    let app_dir = tempfile::tempdir().unwrap();
    std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
    let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
    let config_file = paths.config_file.clone();

    let ws_dir = tempfile::tempdir().unwrap();
    let extra_dir = ws_dir.path().join("extra_concurrent");
    std::fs::create_dir(&extra_dir).unwrap();

    let state = Arc::new(AppRuntimeState::init_for_app(paths).unwrap());
    let (done_tx, done_rx) = mpsc::channel();

    let st_runner = Arc::clone(&state);
    let extra_path = extra_dir.clone();
    let runner = std::thread::spawn(move || {
        let s1 = Arc::clone(&st_runner);
        let t_policy = std::thread::spawn(move || {
            for i in 0..20 {
                let ro = i % 2 == 0;
                let (_, actual_ro, _) = s1.set_active_workspace_readonly(ro).unwrap();
                assert_eq!(actual_ro, ro);
                if !ro {
                    let _ = s1.apply_workspace_full_auto(None, i % 4 == 1).unwrap();
                }
            }
        });

        let s2 = Arc::clone(&st_runner);
        let extra_p = extra_path.clone();
        let t_extra = std::thread::spawn(move || {
            for _ in 0..10 {
                s2.change_extra(extra_p.clone(), true).unwrap();
                s2.change_extra(extra_p.clone(), false).unwrap();
            }
        });

        let s3 = Arc::clone(&st_runner);
        let t_sync_cfg = std::thread::spawn(move || {
            for i in 0..25u16 {
                s3.update_config(|cfg| {
                    cfg.port = 4100 + i;
                })
                .unwrap();
            }
        });

        let s4 = Arc::clone(&st_runner);
        let t_deferred_and_read = std::thread::spawn(move || {
            for i in 1..=25i32 {
                s4.update_config_deferred(|cfg| {
                    cfg.panel_bounds = Some([i, i * 2, 800 + i, 600 + i]);
                });
                let _snap = s4.snapshot();
                if i % 5 == 0 {
                    s4.flush_deferred_config().unwrap();
                }
            }
            s4.flush_deferred_config().unwrap();
        });

        t_policy.join().unwrap();
        t_extra.join().unwrap();
        t_sync_cfg.join().unwrap();
        t_deferred_and_read.join().unwrap();
        let _ = done_tx.send(());
    });

    done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("concurrent workspace_store.change_lock -> CONFIG_PERSIST_LOCK -> config must never deadlock");
    runner.join().unwrap();

    state.flush_deferred_config().unwrap();

    let live_cfg = state.config.read().unwrap().clone();
    let disk_cfg = AppConfig::load_or_default(&config_file).unwrap();
    let active_ws = state.active_workspace();

    assert_eq!(live_cfg.port, 4124);
    assert_eq!(disk_cfg.port, 4124);
    assert_eq!(live_cfg.panel_bounds, Some([25, 50, 825, 625]));
    assert_eq!(disk_cfg.panel_bounds, Some([25, 50, 825, 625]));
    assert!(live_cfg.extra_workspaces.is_empty());
    assert!(disk_cfg.extra_workspaces.is_empty());
    assert_eq!(
        active_ws.read_only,
        disk_cfg.policy_for_workspace(&active_ws.workspace_id).read_only
    );
}

#[test]
fn combined_live_rate_merges_mcp_watchdog_and_webquota_sources() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppRuntimeState::new_for_test(dir.path());
    assert_eq!(state.combined_live_rate_tok_per_min(), 0);
    assert_eq!(state.token_stats_snapshot_with_live_rate().rate_tok_per_min, 0.0);

    // 1. MCP token_stats contributes directly.
    state.token_stats.record_tool_call(
        "read_file",
        crate::token_stats::TokenDelta {
            read_context: 1_200,
            cmd_output: 500,
            tool_args: 300,
            saved_tokens: 0,
        },
    );
    assert_eq!(state.combined_live_rate_tok_per_min(), 2_000);

    // 2. WebQuota relay adds on top when private-ext is enabled.
    #[cfg(feature = "private-ext")]
    {
        state.ext.webquota.usage_store().record("gemini-4-neon", 2_500, 1_500);
        assert_eq!(state.combined_live_rate_tok_per_min(), 6_000);
        assert_eq!(state.token_stats_snapshot_with_live_rate().rate_tok_per_min, 6_000.0);
    }

    // 3. Watchdog pulse lifts rate when external AI client runs faster.
    let wd_rate = state
        .task_watchdog
        .note_live_pulse(12_000)
        .expect("watchdog pulse should produce live rate");
    assert!(wd_rate > 6_000);
    assert_eq!(state.combined_live_rate_tok_per_min(), wd_rate);
    assert_eq!(
        state.token_stats_snapshot_with_live_rate().rate_tok_per_min,
        wd_rate as f64
    );
}
