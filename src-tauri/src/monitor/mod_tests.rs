use super::*;
use super::aggregate::merge_recent_records_with_history;
use super::refresh::{
    build_tokscale_graph_args, build_tokscale_window_args, parse_windows_output_strict,
    should_preserve_cached_snapshot, should_try_tokscale_online,
};
use super::state::PUSHED_PLANS_FILE;
use crate::monitor::limits::default_unconfigured_limits;
use crate::monitor::tokscale::{parse_tokscale_graph_json, parse_tokscale_windowed_models_json};
use crate::token_stats::days_from_civil;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

mod tests {
    use super::*;
    use crate::monitor::tokscale::parse_tokscale_models_json;
    use crate::token_stats::{local_stamp_from_parts, TokenDelta, TokenStatsEngine};

    #[test]
    fn aggregates_periods_merges_imported_history_and_computes_streaks() {
        let today = days_from_civil(2026, 11, 28); // Saturday
        let live = vec![
            DailyClientModelRecord {
                date: "2026-11-28".into(),
                client_id: "claude".into(),
                model: "claude-opus-5-5".into(),
                provider: "anthropic".into(),
                input_tokens: 1000,
                output_tokens: 500,
                cache_read_tokens: 3000,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 4500,
                cost_usd: 0.35,
                message_count: 3,
                source: "tokscale".into(),
            },
            DailyClientModelRecord {
                date: "2026-11-27".into(),
                client_id: "codex".into(),
                model: "gpt-5".into(),
                provider: "openai".into(),
                input_tokens: 2000,
                output_tokens: 1000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 400,
                total_tokens: 3400,
                cost_usd: 0.25,
                message_count: 5,
                source: "tokscale".into(),
            },
        ];
        let imported = vec![
            // Duplicate date/client/model with lower tokens should NOT double-count
            DailyClientModelRecord {
                date: "2026-11-28".into(),
                client_id: "claude".into(),
                model: "claude-opus-5-5".into(),
                provider: "anthropic".into(),
                input_tokens: 500,
                output_tokens: 200,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 700,
                cost_usd: 0.05,
                message_count: 1,
                source: "imported".into(),
            },
            // Older historical day beyond 30d window
            DailyClientModelRecord {
                date: "2026-10-10".into(),
                client_id: "antigravity".into(),
                model: "gemini-4-neon".into(),
                provider: "google".into(),
                input_tokens: 5000,
                output_tokens: 1000,
                cache_read_tokens: 4000,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 10000,
                cost_usd: 1.50,
                message_count: 10,
                source: "imported".into(),
            },
        ];

        let ts_engine = TokenStatsEngine::new_in_memory();
        let stamp = local_stamp_from_parts(2026, 11, 28, 12, 0, 1_795_000_000_000);
        ts_engine.record_tool_call_at(
            "read_file",
            TokenDelta {
                read_context: 500,
                cmd_output: 0,
                tool_args: 50,
                saved_tokens: 200,
            },
            stamp.clone(),
        );
        let lb_snap = ts_engine.snapshot_at(&stamp);

        let (periods, daily, kpis) =
            aggregate_monitor_data(&live, &imported, &[], &lb_snap, &[], today);

        let p_today = periods.get("today").unwrap();
        assert_eq!(p_today.total_tokens, 4500 + 550);
        assert_eq!(p_today.clients.len(), 2); // claude + axon

        let p_last7 = periods.get("last7d").unwrap();
        assert_eq!(p_last7.total_tokens, 4500 + 3400 + 550);

        let p_all = periods.get("all").unwrap();
        assert_eq!(p_all.total_tokens, 4500 + 3400 + 10000 + 550);
        assert_eq!(daily.len(), 3);
        assert_eq!(kpis.active_days, 3);
        assert_eq!(kpis.current_streak, 2);
        assert_eq!(kpis.longest_streak, 2);
        assert_eq!(kpis.peak_day_date.as_deref(), Some("2026-10-10"));
        assert_eq!(kpis.peak_day_tokens, 10000);
        assert_eq!(kpis.axon_saved_tokens, 200);
        assert_eq!(kpis.axon_calls, 1);
    }

    #[test]
    fn parses_tokscale_graph_and_models_json() {
        let graph_json = r#"{
            "contributions": [
                {
                    "date": "2026-11-28",
                    "clients": [
                        {
                            "client": "antigravity-extension",
                            "modelId": "gemini-4-neon",
                            "tokens": { "input": 100, "output": 50, "cacheRead": 200, "cacheWrite": 0, "reasoning": 10 },
                            "cost": 0.12,
                            "messages": 2
                        }
                    ]
                }
            ]
        }"#;
        let rows = parse_tokscale_graph_json(graph_json).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].client_id, "antigravity");
        assert_eq!(rows[0].total_tokens, 350);
        assert_eq!(rows[0].provider, "google");

        let models_json = r#"{
            "entries": [
                {
                    "client": "codex",
                    "model": "gpt-5",
                    "provider": "openai",
                    "input": 100,
                    "output": 40,
                    "cacheRead": 20,
                    "cacheWrite": 0,
                    "reasoning": 10,
                    "messageCount": 1,
                    "cost": 0.05,
                    "performance": { "msPer1KTokens": 75.5 }
                }
            ]
        }"#;
        let samples = parse_tokscale_models_json(models_json).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].total_tokens, 170); // codex has disjoint reasoning
        assert_eq!(samples[0].ms_per_1k_tokens, Some(75.5));
    }

    #[test]
    fn aggregates_windowed_project_usage_cleanly() {
        let windowed_json = r#"{
            "schemaVersion": 1,
            "windows": {
                "today": {
                    "entries": [
                        {
                            "client": "antigravity-extension",
                            "workspaceKey": "D:/demo/workspace",
                            "workspaceLabel": "D:/demo/workspace",
                            "sessionId": "sess-1",
                            "model": "gemini-4-neon",
                            "provider": "google",
                            "input": 1000,
                            "output": 200,
                            "cacheRead": 8000,
                            "cacheWrite": 0,
                            "reasoning": 50,
                            "messageCount": 4,
                            "cost": 1.25
                        },
                        {
                            "client": "zcode",
                            "workspaceKey": "D:/demo/workspace",
                            "workspaceLabel": "workspace",
                            "sessionId": "sess-2",
                            "model": "glm-5",
                            "provider": "zhipu",
                            "input": 500,
                            "output": 300,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "reasoning": 100,
                            "messageCount": 2,
                            "cost": 0.25
                        }
                    ]
                }
            }
        }"#;
        let map = parse_tokscale_windowed_models_json(windowed_json).unwrap();
        let entries = map.get("today").unwrap();
        let projects = aggregate_projects_for_entries(entries, &HashSet::new());
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].label, "workspace");
        assert_eq!(projects[0].session_count, 2);
        assert_eq!(projects[0].clients.len(), 2);
        assert_eq!(projects[0].clients[0].id, "antigravity");
        assert_eq!(projects[0].total_tokens, 9200 + 900);
    }

    #[test]
    fn preserves_cached_snapshot_on_timeout_when_live_records_empty() {
        let mut snap = MonitorSnapshot::empty(CurrencyCode::USD);
        assert!(!should_preserve_cached_snapshot(&snap, true, true));

        snap.daily_history.push(DailyUsageBucket {
            date: "2026-11-29".into(),
            weekday: 6,
            total_tokens: 1_500_000,
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cache_read_tokens: 0,
            cost_usd: 1.25,
            message_count: 10,
            by_client: HashMap::new(),
            by_client_cost: HashMap::new(),
        });
        assert!(should_preserve_cached_snapshot(&snap, true, true));
        assert!(!should_preserve_cached_snapshot(&snap, false, true));
        assert!(!should_preserve_cached_snapshot(&snap, true, false));
    }

    #[test]
    fn tokscale_online_strategy_skips_online_when_empty_or_prior_failed() {
        assert!(!should_try_tokscale_online(false, false));
        assert!(!should_try_tokscale_online(false, true));
        assert!(!should_try_tokscale_online(true, true));
        assert!(should_try_tokscale_online(true, false));
    }

    #[test]
    fn update_limits_during_loading_never_persists_loading_true_to_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");
        let engine = MonitorEngine::new(
            None,
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        );
        {
            let mut g = engine.snapshot.write().unwrap();
            g.loading = true;
        }
        let mem_snap = engine.update_limits(default_unconfigured_limits());
        assert!(mem_snap.loading);

        let disk_raw = fs::read_to_string(&cache_path).unwrap();
        let disk_snap: MonitorSnapshot = serde_json::from_str(&disk_raw).unwrap();
        assert!(!disk_snap.loading);
    }

    #[test]
    fn axon_today_tokens_yields_estimated_cny_when_tokscale_cost_is_zero() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        engine.sync_axon_today_tokens(165_000);
        let snap = engine.update_limits(default_unconfigured_limits());
        assert_eq!(snap.daily_spend.actual_cny, 0.0);
        assert!(!snap.daily_spend.has_actual);
        assert!(snap.daily_spend.has_estimated);
        assert!((snap.daily_spend.estimated_usd - 0.165).abs() < 1e-6);
        assert!(snap.daily_spend.estimated_cny > 0.0);

        // When external tokscale cost_usd > 0 exists, do not override or double-count
        let mut periods = HashMap::new();
        let mut p_today = PeriodMonitorStats::empty(UsagePeriodKey::Today);
        p_today.cost_usd = 1.25;
        periods.insert("today".to_string(), p_today);
        assert!((effective_today_estimated_usd(&periods, 165_000) - 1.25).abs() < 1e-6);
    }

    #[test]
    fn cold_start_rebuild_preserves_cache_and_skips_disk_persist_until_first_scan_done() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");

        let mut cached = MonitorSnapshot::empty(CurrencyCode::USD);
        cached.daily_history.push(DailyUsageBucket {
            date: "2026-12-01".into(),
            weekday: 2,
            total_tokens: 12_000,
            input_tokens: 8_000,
            output_tokens: 4_000,
            cache_read_tokens: 0,
            cost_usd: 1.80,
            message_count: 5,
            by_client: HashMap::new(),
            by_client_cost: HashMap::new(),
        });
        if let Some(p_all) = cached.periods.get_mut("all") {
            p_all.total_tokens = 12_000;
            p_all.cost_usd = 1.80;
        }
        cached.kpis.active_days = 1;
        let initial_bytes = serde_json::to_vec(&cached).unwrap();
        fs::write(&cache_path, &initial_bytes).unwrap();

        let engine = MonitorEngine::new(
            None,
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        assert!(!engine.first_scan_done.load(Ordering::Acquire));
        assert!(!engine.pending_force_rescan.load(Ordering::Acquire));

        let mut cfg = AppConfig::default();
        cfg.monitor.currency = CurrencyCode::CNY;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap.currency, CurrencyCode::CNY);
        assert_eq!(snap.daily_history.len(), 1);
        assert_eq!(snap.periods.get("all").unwrap().total_tokens, 12_000);
        assert_eq!(snap.kpis.active_days, 1);
        // Disk cache must NOT be overwritten while first_scan_done == false
        assert_eq!(fs::read(&cache_path).unwrap(), initial_bytes);

        // Once first_scan_done is true, rebuild_from_cached_sources reflects empty live sources and persists
        engine.first_scan_done.store(true, Ordering::Release);
        let snap_after = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap_after.periods.get("all").unwrap().total_tokens, 0);
        assert_ne!(fs::read(&cache_path).unwrap(), initial_bytes);
    }

    #[test]
    fn apply_cost_adjustments_scales_projects_and_skips_free_local_models() {
        let mut periods = HashMap::new();
        let mut p_today = PeriodMonitorStats::empty(UsagePeriodKey::Today);
        p_today.clients = vec![
            ClientUsageItem {
                id: "claude".into(),
                label: "Claude Code".into(),
                input_tokens: 1_000_000,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 1_000_000,
                cost_usd: 0.0,
                message_count: 1,
                ms_per_1k_tokens: None,
                source: "tokscale".into(),
                models: vec![ModelUsageItem {
                    model: "claude-sonnet-4-5".into(),
                    provider: "anthropic".into(),
                    client_id: "claude".into(),
                    input_tokens: 1_000_000,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: 1_000_000,
                    cost_usd: 0.0,
                    message_count: 1,
                    ms_per_1k_tokens: None,
                }],
            },
            ClientUsageItem {
                id: "ollama".into(),
                label: "Ollama".into(),
                input_tokens: 1_000_000,
                output_tokens: 500_000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 1_500_000,
                cost_usd: 0.0,
                message_count: 2,
                ms_per_1k_tokens: None,
                source: "tokscale".into(),
                models: vec![ModelUsageItem {
                    model: "qwen3-8b".into(),
                    provider: "local".into(),
                    client_id: "ollama".into(),
                    input_tokens: 1_000_000,
                    output_tokens: 500_000,
                    cache_read_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: 1_500_000,
                    cost_usd: 0.0,
                    message_count: 2,
                    ms_per_1k_tokens: None,
                }],
            },
        ];
        p_today.models = vec![
            p_today.clients[0].models[0].clone(),
            p_today.clients[1].models[0].clone(),
        ];
        p_today.projects = vec![ProjectUsageItem {
            key: "proj-1".into(),
            label: "proj-1".into(),
            path: None,
            input_tokens: 2_000_000,
            output_tokens: 500_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 2_500_000,
            cost_usd: 0.0,
            message_count: 3,
            session_count: 1,
            clients: vec![
                ProjectClientShare {
                    id: "claude".into(),
                    label: "Claude Code".into(),
                    total_tokens: 1_000_000,
                    cost_usd: 0.0,
                },
                ProjectClientShare {
                    id: "ollama".into(),
                    label: "Ollama".into(),
                    total_tokens: 1_500_000,
                    cost_usd: 0.0,
                },
            ],
            models: vec![
                p_today.clients[0].models[0].clone(),
                p_today.clients[1].models[0].clone(),
            ],
        }];
        periods.insert("today".to_string(), p_today);

        let mut daily = Vec::new();
        apply_cost_adjustments(&mut periods, &mut daily, 150);

        let stats = periods.get("today").unwrap();
        // Sonnet input is $3.0/1M -> * 1.5 = $4.5
        assert!((stats.cost_usd - 4.5).abs() < 1e-6);
        assert_eq!(stats.clients[1].cost_usd, 0.0);
        assert_eq!(stats.models[1].cost_usd, 0.0);
        assert!((stats.projects[0].cost_usd - 4.5).abs() < 1e-6);
        assert!((stats.projects[0].clients[0].cost_usd - 4.5).abs() < 1e-6);
        assert_eq!(stats.projects[0].clients[1].cost_usd, 0.0);
        assert_eq!(stats.projects[0].models[1].cost_usd, 0.0);
    }

    #[test]
    fn parse_windows_json_error_is_preserved_not_swallowed() {
        let res = parse_windows_output_strict(Ok("not-valid-json".to_string()));
        assert!(res.is_err());
    }

    fn compile_mock_tokscale(dir: &Path, today_iso: &str) -> PathBuf {
        let bin_name = if cfg!(windows) {
            "tokscale.exe"
        } else {
            "tokscale"
        };
        let bin_path = dir.join(bin_name);
        let src_path = dir.join("mock_tokscale.rs");
        let src = format!(
            r###"
use std::env;
use std::fs;
use std::process;

fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {{
        println!("tokscale 0.1.0-mock");
        return;
    }}
    if args.iter().any(|a| a == "sync") {{
        return;
    }}
    let exe = env::current_exe().unwrap();
    let mode_path = exe.parent().unwrap().join("mock_mode.txt");
    let mode = fs::read_to_string(&mode_path).unwrap_or_default();
    let mode = mode.trim();
    if mode == "error" {{
        eprintln!("simulated tokscale scan failure");
        process::exit(1);
    }}
    if args.iter().any(|a| a == "graph") {{
        if mode == "empty" {{
            println!("{{}}", r#"{{"contributions":[]}}"#);
        }} else {{
            println!(
                "{{}}",
                r#"{{"contributions":[{{"date":"{today}","clients":[{{"client":"claude","modelId":"claude-sonnet-4-5","tokens":{{"input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0}},"cost":2.5,"messages":3}}]}}]}}"#
            );
        }}
        return;
    }}
    if args.iter().any(|a| a == "--window") {{
        if mode == "empty" {{
            println!("{{}}", r#"{{"windows":{{"today":[],"all":[]}}}}"#);
        }} else {{
            println!(
                "{{}}",
                r#"{{"schemaVersion":1,"windows":{{"today":{{"entries":[{{"client":"claude","workspaceKey":"D:/proj/demo","workspaceLabel":"demo","sessionId":"s1","model":"claude-sonnet-4-5","provider":"anthropic","input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0,"messageCount":3,"cost":2.5}}]}},"all":{{"entries":[{{"client":"claude","workspaceKey":"D:/proj/demo","workspaceLabel":"demo","sessionId":"s1","model":"claude-sonnet-4-5","provider":"anthropic","input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0,"messageCount":3,"cost":2.5}}]}}}}}}"#
            );
        }}
        return;
    }}
}}
"###,
            today = today_iso
        );
        fs::write(&src_path, src).unwrap();
        let rustc = option_env!("RUSTC").unwrap_or("rustc");
        let mut cmd = std::process::Command::new(rustc);
        cmd.arg(&src_path).arg("-o").arg(&bin_path);
        if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
            if !linker.trim().is_empty() {
                cmd.arg("-C").arg(format!("linker={}", linker.trim()));
            }
        }
        let status = cmd.status().expect("invoke rustc for mock tokscale");
        assert!(status.success(), "rustc failed compiling mock tokscale");
        bin_path
    }

    #[tokio::test]
    async fn refresh_usage_clears_cached_totals_when_subsequent_scan_returns_valid_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let today_iso = epoch_days_to_iso(current_local_stamp().epoch_days);
        let _bin = compile_mock_tokscale(tmp.path(), &today_iso);
        let mode_path = tmp.path().join("mock_mode.txt");
        let cache_path = tmp.path().join("monitor_cache.json");

        fs::write(&mode_path, "populated").unwrap();

        let engine = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap1 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(engine.first_scan_done.load(Ordering::Acquire));
        assert!(snap1.last_error.is_none());
        let all1 = snap1.periods.get("all").unwrap();
        assert_eq!(all1.total_tokens, 1_000_000);
        assert!(!all1.projects.is_empty());

        // Second scan: all clients cleared, tokscale exits 0 with valid empty JSON
        fs::write(&mode_path, "empty").unwrap();
        let snap2 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_none());
        let all2 = snap2.periods.get("all").unwrap();
        assert_eq!(all2.total_tokens, 0);
        assert!(all2.projects.is_empty());
        assert!(snap2.daily_history.is_empty());

        let rebuilt = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(rebuilt.periods.get("all").unwrap().total_tokens, 0);
        let disk_snap: MonitorSnapshot =
            serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert_eq!(disk_snap.periods.get("all").unwrap().total_tokens, 0);
    }

    #[tokio::test]
    async fn refresh_usage_preserves_cached_totals_when_subsequent_scan_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let today_iso = epoch_days_to_iso(current_local_stamp().epoch_days);
        let _bin = compile_mock_tokscale(tmp.path(), &today_iso);
        let mode_path = tmp.path().join("mock_mode.txt");
        let cache_path = tmp.path().join("monitor_cache.json");

        fs::write(&mode_path, "populated").unwrap();

        let engine = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap1 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(engine.first_scan_done.load(Ordering::Acquire));
        assert!(snap1.last_error.is_none());
        assert_eq!(snap1.periods.get("all").unwrap().total_tokens, 1_000_000);

        // Second scan: tokscale fails -> scan_err.is_some(), must preserve prior cached usage
        fs::write(&mode_path, "error").unwrap();
        let snap2 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_some());
        let all2 = snap2.periods.get("all").unwrap();
        assert_eq!(all2.total_tokens, 1_000_000);
        assert!(!all2.projects.is_empty());
        assert!(!snap2.daily_history.is_empty());
    }

    #[test]
    fn fast_scan_args_attach_since_and_offline_and_preserve_history() {
        let today = days_from_civil(2026, 12, 14);
        let since_iso = epoch_days_to_iso(today - 29);

        let graph_args = build_tokscale_graph_args(true, Some(&since_iso));
        assert!(graph_args.contains(&"--since".to_string()));
        assert!(graph_args.contains(&since_iso));
        assert!(graph_args.contains(&"--offline".to_string()));

        let win_args = build_tokscale_window_args(true, today, true);
        assert!(
            !win_args.contains(&"--since".to_string()),
            "tokscale forbids --since together with --window"
        );
        assert!(win_args.contains(&"--offline".to_string()));
        assert!(win_args.contains(&format!("all:{}:", since_iso)));

        let old_rec = DailyClientModelRecord {
            date: "2026-10-01".into(),
            client_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
            provider: "anthropic".into(),
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 150,
            cost_usd: 0.01,
            message_count: 1,
            source: "tokscale".into(),
        };
        let recent_old = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 200,
            ..old_rec.clone()
        };
        let recent_new = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 500,
            ..old_rec.clone()
        };
        let merged = merge_recent_records_with_history(
            &[old_rec.clone(), recent_old],
            &[recent_new],
            &since_iso,
        );
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().any(|r| r.date == "2026-10-01" && r.total_tokens == 150));
        assert!(merged.iter().any(|r| r.date == "2026-12-10" && r.total_tokens == 500));
    }

    #[test]
    fn monitor_snapshot_deserializes_legacy_json_without_fast_scan_fields() {
        let legacy = serde_json::json!({
            "loading": false,
            "tokscale_available": true,
            "tokscale_version": "0.1.0",
            "currency": "CNY",
            "usd_to_cny": 7.2,
            "rate_source": "cached",
            "periods": {},
            "daily_history": [],
            "limits": [],
            "kpis": {
                "active_days": 0,
                "current_streak": 0,
                "longest_streak": 0,
                "peak_day_date": null,
                "peak_day_tokens": 0,
                "top_client_id": null,
                "top_client_label": null,
                "top_model": null,
                "lingoball_saved_tokens": 120,
                "lingoball_calls": 5
            },
            "local_runtimes": [],
            "last_scan_ms": 0,
            "last_error": null
        });
        let snap: MonitorSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(!snap.fast_scan_active);
        assert!(snap.scan_fallback_note.is_none());
        assert_eq!(snap.kpis.axon_saved_tokens, 120);
        assert_eq!(snap.kpis.axon_calls, 5);
    }

    #[test]
    fn monitor_merges_webquota_records() {
        struct StubExternalUsage(Vec<DailyClientModelRecord>);
        impl ExternalUsageSource for StubExternalUsage {
            fn to_daily_records(&self) -> Vec<DailyClientModelRecord> {
                self.0.clone()
            }
        }

        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        let today_date = current_local_stamp().date;
        let store = Arc::new(StubExternalUsage(vec![DailyClientModelRecord {
            date: today_date,
            client_id: "webquota".to_string(),
            model: "gemini-4-neon".to_string(),
            provider: "google".to_string(),
            input_tokens: 1200,
            output_tokens: 300,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 1500,
            cost_usd: 0.0,
            message_count: 1,
            source: "axon".to_string(),
        }]));
        engine.set_webquota_usage(Arc::clone(&store));

        let cfg = AppConfig::default();
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();
        // Even before first_scan_done == true, webquota records must render
        let snap = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        let today = snap.periods.get("today").expect("today period");
        let wq = today
            .clients
            .iter()
            .find(|c| c.id == "webquota")
            .expect("webquota client must appear in periods.today");
        assert_eq!(wq.label, "网页额度");
        assert_eq!(wq.total_tokens, 1500);
        assert_eq!(wq.cost_usd, 0.0);
        assert_eq!(wq.source, "axon");
    }

    fn compile_mock_tokscale_history(dir: &Path) -> PathBuf {
        let bin_name = if cfg!(windows) {
            "tokscale.exe"
        } else {
            "tokscale"
        };
        let bin_path = dir.join(bin_name);
        let src_path = dir.join("mock_tokscale_hist.rs");
        let src = r###"
use std::env;
use std::fs;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("tokscale 0.1.0-mock");
        return;
    }
    if args.iter().any(|a| a == "sync") {
        return;
    }
    let exe = env::current_exe().unwrap();
    let base = exe.parent().unwrap();
    let mode = fs::read_to_string(base.join("mock_mode.txt"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let has_since = args.iter().any(|a| a == "--since");
    let has_bounded_all = args
        .iter()
        .any(|a| a.starts_with("all:") && a != "all::");
    let has_window = args.iter().any(|a| a == "--window");
    if has_since && has_window {
        eprintln!("error: the argument '--since <SINCE>' cannot be used with '--window <NAME:SINCE:UNTIL>'");
        process::exit(2);
    }

    if mode == "timeout_full_ok_30d" && !has_since && !has_bounded_all {
        eprintln!("tokscale timed out after 120s");
        process::exit(1);
    }

    if args.iter().any(|a| a == "graph") {
        let file = if has_since {
            "mock_recent_graph.json"
        } else {
            "mock_full_graph.json"
        };
        let body = fs::read_to_string(base.join(file)).unwrap();
        println!("{}", body);
        return;
    }

    if args.iter().any(|a| a == "--window") {
        let body = fs::read_to_string(base.join("mock_windows.json")).unwrap();
        println!("{}", body);
        return;
    }
}
"###;
        fs::write(&src_path, src).unwrap();
        let rustc = option_env!("RUSTC").unwrap_or("rustc");
        let mut cmd = std::process::Command::new(rustc);
        cmd.arg(&src_path).arg("-o").arg(&bin_path);
        if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
            if !linker.trim().is_empty() {
                cmd.arg("-C").arg(format!("linker={}", linker.trim()));
            }
        }
        let status = cmd.status().expect("invoke rustc for mock tokscale hist");
        assert!(status.success(), "rustc failed compiling mock tokscale hist");
        bin_path
    }

    #[tokio::test]
    async fn cold_start_timeout_fallback_preserves_90d_history_across_restarts() {
        let tmp = tempfile::tempdir().unwrap();
        let today_epoch = current_local_stamp().epoch_days;
        let today_iso = epoch_days_to_iso(today_epoch);
        let yesterday_iso = epoch_days_to_iso(today_epoch - 1);
        let _bin = compile_mock_tokscale_history(tmp.path());
        let cache_path = tmp.path().join("monitor_cache.json");

        let mut full_contribs = Vec::new();
        let mut recent_contribs = Vec::new();
        for offset in (0..90i64).rev() {
            let day_iso = epoch_days_to_iso(today_epoch - offset);
            let idx = (89 - offset) as u64;
            let input = 1_000 + idx * 100;
            let output = 500 + idx * 50;
            let cost = 0.10 + (idx as f64) * 0.01;
            let item = serde_json::json!({
                "date": day_iso,
                "clients": [{
                    "client": "claude",
                    "modelId": "claude-sonnet-4-5",
                    "tokens": {
                        "input": input,
                        "output": output,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                        "reasoning": 0
                    },
                    "cost": cost,
                    "messages": 2
                }]
            });
            full_contribs.push(item.clone());
            if offset <= 29 {
                recent_contribs.push(item);
            }
        }

        fs::write(
            tmp.path().join("mock_full_graph.json"),
            serde_json::to_vec(&serde_json::json!({ "contributions": full_contribs })).unwrap(),
        )
        .unwrap();
        fs::write(
            tmp.path().join("mock_recent_graph.json"),
            serde_json::to_vec(&serde_json::json!({ "contributions": recent_contribs })).unwrap(),
        )
        .unwrap();
        let today_input = 1_000 + 89 * 100;
        let today_output = 500 + 89 * 50;
        let today_cost = 0.10 + 89.0 * 0.01;
        fs::write(
            tmp.path().join("mock_windows.json"),
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": 1,
                "windows": {
                    "today": { "entries": [{
                        "client": "claude",
                        "workspaceKey": "D:/proj/demo",
                        "workspaceLabel": "demo",
                        "sessionId": "s1",
                        "model": "claude-sonnet-4-5",
                        "provider": "anthropic",
                        "input": today_input,
                        "output": today_output,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                        "reasoning": 0,
                        "messageCount": 2,
                        "cost": today_cost
                    }]},
                    "all": { "entries": [] }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(tmp.path().join("mock_mode.txt"), "full").unwrap();

        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        cfg.monitor.relay_price_percent = 150;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        // 1. Cold start 1: full 90-day scan succeeds and persists snapshot + raw records
        let engine1 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine1.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let snap1 = engine1.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap1.last_error.is_none());
        assert_eq!(snap1.daily_history.len(), 90);
        let first1 = snap1.daily_history.first().unwrap().clone();
        let last1 = snap1.daily_history.last().unwrap().clone();
        let yest1 = snap1
            .daily_history
            .iter()
            .find(|d| d.date == yesterday_iso)
            .unwrap()
            .clone();
        let all1 = snap1.periods.get("all").unwrap().clone();
        let today1 = snap1.periods.get("today").unwrap().clone();
        assert_eq!(last1.date, today_iso);

        // 2. Restart -> full scan times out -> 30-day fallback returns non-empty
        fs::write(tmp.path().join("mock_mode.txt"), "timeout_full_ok_30d").unwrap();
        let engine2 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine2.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let snap2 = engine2.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_none());
        assert!(snap2.fast_scan_active);
        assert!(
            snap2
                .scan_fallback_note
                .as_deref()
                .is_some_and(|n| n.contains("历史数据已保留")),
            "expected preserved-history note, got {:?}",
            snap2.scan_fallback_note
        );
        let assert_bucket_eq = |actual: &DailyUsageBucket, expected: &DailyUsageBucket| {
            assert_eq!(actual.date, expected.date);
            assert_eq!(actual.weekday, expected.weekday);
            assert_eq!(actual.total_tokens, expected.total_tokens);
            assert_eq!(actual.input_tokens, expected.input_tokens);
            assert_eq!(actual.output_tokens, expected.output_tokens);
            assert_eq!(actual.cache_read_tokens, expected.cache_read_tokens);
            assert_eq!(actual.message_count, expected.message_count);
            assert_eq!(actual.by_client, expected.by_client);
            assert!(
                (actual.cost_usd - expected.cost_usd).abs() < 1e-9,
                "cost_usd mismatch for {}: {} vs {}",
                actual.date,
                actual.cost_usd,
                expected.cost_usd
            );
            assert_eq!(actual.by_client_cost.len(), expected.by_client_cost.len());
            for (k, exp_v) in &expected.by_client_cost {
                let act_v = actual
                    .by_client_cost
                    .get(k)
                    .copied()
                    .expect("missing client cost key");
                assert!(
                    (act_v - exp_v).abs() < 1e-9,
                    "by_client_cost[{}] mismatch for {}: {} vs {}",
                    k,
                    actual.date,
                    act_v,
                    exp_v
                );
            }
        };

        assert_eq!(snap2.daily_history.len(), 90);
        assert_bucket_eq(snap2.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap2.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap2.daily_history.iter().find(|d| d.date == yesterday_iso).unwrap(),
            &yest1,
        );
        let all2 = snap2.periods.get("all").unwrap();
        let today2 = snap2.periods.get("today").unwrap();
        assert_eq!(all2.total_tokens, all1.total_tokens);
        assert!((all2.cost_usd - all1.cost_usd).abs() < 1e-6);
        assert_eq!(today2.total_tokens, today1.total_tokens);
        assert!((today2.cost_usd - today1.cost_usd).abs() < 1e-6);

        // 3. Restart again -> cold snapshot and rebuild_from_cached_sources remain 100% consistent
        let engine3 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        let snap3_disk = engine3.get_snapshot();
        assert_eq!(snap3_disk.daily_history.len(), 90);
        assert_bucket_eq(snap3_disk.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap3_disk.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap3_disk
                .daily_history
                .iter()
                .find(|d| d.date == yesterday_iso)
                .unwrap(),
            &yest1,
        );
        assert_eq!(
            snap3_disk.periods.get("all").unwrap().total_tokens,
            all1.total_tokens
        );
        assert!(
            (snap3_disk.periods.get("all").unwrap().cost_usd - all1.cost_usd).abs() < 1e-6
        );
        assert_eq!(
            snap3_disk.periods.get("today").unwrap().total_tokens,
            today1.total_tokens
        );

        let snap3_rebuilt = engine3.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap3_rebuilt.daily_history.len(), 90);
        assert_bucket_eq(snap3_rebuilt.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap3_rebuilt.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap3_rebuilt
                .daily_history
                .iter()
                .find(|d| d.date == yesterday_iso)
                .unwrap(),
            &yest1,
        );
        assert_eq!(
            snap3_rebuilt.periods.get("all").unwrap().total_tokens,
            all1.total_tokens
        );
        assert!(
            (snap3_rebuilt.periods.get("all").unwrap().cost_usd - all1.cost_usd).abs() < 1e-6
        );
        assert_eq!(
            snap3_rebuilt.periods.get("today").unwrap().total_tokens,
            today1.total_tokens
        );
    }

    #[test]
    fn merge_recent_records_replaces_only_covered_source_and_dates() {
        let base_rec = DailyClientModelRecord {
            date: "2026-10-01".into(),
            client_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
            provider: "anthropic".into(),
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 150,
            cost_usd: 0.01,
            message_count: 1,
            source: "tokscale".into(),
        };
        let other_source_recent = DailyClientModelRecord {
            date: "2026-12-10".into(),
            source: "imported".into(),
            total_tokens: 300,
            ..base_rec.clone()
        };
        let tokscale_recent_old = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 200,
            ..base_rec.clone()
        };
        let tokscale_recent_new = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 500,
            ..base_rec.clone()
        };

        let merged = merge_recent_records_with_history(
            &[base_rec.clone(), other_source_recent, tokscale_recent_old],
            &[tokscale_recent_new],
            "2026-11-15",
        );
        assert_eq!(merged.len(), 3);
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-10-01" && r.source == "tokscale" && r.total_tokens == 150));
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-12-10" && r.source == "imported" && r.total_tokens == 300));
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-12-10" && r.source == "tokscale" && r.total_tokens == 500));
    }
}

mod pushed_plan_tests {
    use super::*;

    fn sample_pushed(id: &str, label: &str, bal: f64) -> LimitProviderStatus {
        LimitProviderStatus {
            id: id.into(),
            label: label.into(),
            status: "ok".into(),
            plan_label: Some("Plus".into()),
            windows: vec![LimitWindowItem {
                label: "7天窗口".into(),
                used_percent: 40.0,
                remaining_percent: 60.0,
                reset_at_unix: None,
                reset_text: String::new(),
                balance_text: Some(format!("${:.2}", bal)),
                burn_rate_per_hour: None,
            }],
            error_message: None,
            updated_at_ms: 1_700_000_000_000,
            has_credential: true,
            credential_source: "browser_push".into(),
            unavailable_reason: None,
            billing_mode: "subscription".into(),
            native_balance: Some(bal),
            native_currency: Some("USD".into()),
            console_url: Some("https://open-design.ai/cloud/dashboard".into()),
            cred_fingerprint: None,
        }
    }

    #[test]
    fn sanitize_console_url_enforces_scheme_host_query_and_length() {
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("   ", None),
            ("javascript:alert(1)", None),
            ("JAVASCRIPT:alert(1)", None),
            ("data:text/html,<script>alert(1)</script>", None),
            ("file:///C:/Windows/System32/cmd.exe", None),
            ("ftp://example.com/dashboard", None),
            ("http://example.com/dashboard", None),
            ("http://192.168.1.1/admin", None),
            ("https://user:pass@example.com/dashboard", None),
            ("https://user@example.com/dashboard", None),
            ("https://example.com/path with space", None),
            ("https://example.com/path\r\nInject: 1", None),
            (
                "https://open-design.ai/cloud/dashboard?workspaceId=abc&token=secret",
                Some("https://open-design.ai/cloud/dashboard?workspaceId=abc"),
            ),
            (
                "https://open-design.ai/cloud/dashboard?access_token=a&api_key=b&key=c&secret=d&code=e&auth=f&password=g&session=h&tab=billing&workspaceId=ws1",
                Some("https://open-design.ai/cloud/dashboard?tab=billing&workspaceId=ws1"),
            ),
            (
                "https://relay.example.com/panel?API-KEY=bad&auth_token=bad2",
                Some("https://relay.example.com/panel"),
            ),
            (
                "https://relay.example.com/#/billing",
                Some("https://relay.example.com/#/billing"),
            ),
            (
                "https://relay.example.com/callback#access_token=leak123&token_type=bearer",
                Some("https://relay.example.com/callback"),
            ),
            (
                "http://127.0.0.1:3000/panel?session_id=abc&view=quota",
                Some("http://127.0.0.1:3000/panel?view=quota"),
            ),
            (
                "http://localhost:8080/dashboard",
                Some("http://localhost:8080/dashboard"),
            ),
            (
                "  https://platform.deepseek.com/usage  ",
                Some("https://platform.deepseek.com/usage"),
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(
                sanitize_console_url(input).as_deref(),
                *expected,
                "unexpected sanitize_console_url result for {:?}",
                input
            );
        }

        // Exact length boundary (<= 512 accepted, > 512 rejected)
        let prefix = "https://example.com/";
        let ok_512 = format!("{}{}", prefix, "a".repeat(512 - prefix.len()));
        assert_eq!(ok_512.len(), 512);
        assert_eq!(sanitize_console_url(&ok_512).as_deref(), Some(ok_512.as_str()));

        let too_long_513 = format!("{}{}", prefix, "a".repeat(513 - prefix.len()));
        assert_eq!(too_long_513.len(), 513);
        assert_eq!(sanitize_console_url(&too_long_513), None);
    }

    #[test]
    fn pushed_plans_atomic_persist_reload_and_remove_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let persisted_path = data_dir.join(PUSHED_PLANS_FILE);

        // 1. In-memory engine never writes pushed_plans.json
        let mem = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        assert!(mem.pushed_plans_path.is_none());
        let mut dirty = sample_pushed("webplan-mem", "Mem Site", 3.0);
        dirty.console_url = Some("javascript:alert(1)".into());
        let mem_snap = mem.upsert_pushed_plan_limit(dirty).expect("mem upsert");
        let mem_item = mem_snap
            .limits
            .iter()
            .find(|l| l.id == "webplan-mem")
            .expect("mem item");
        assert_eq!(mem_item.console_url, None);
        assert!(!persisted_path.exists());

        // 2. Disk-backed engine atomically writes sanitized pushed_plans.json
        {
            let engine1 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
            let mut od = sample_pushed("webplan-od", "OpenDesign", 12.5);
            od.console_url = Some(
                "https://open-design.ai/cloud/dashboard?workspaceId=ws99&token=TOP_SECRET_TOK"
                    .into(),
            );
            od.cred_fingerprint = Some("should-never-persist".into());
            let snap = engine1.upsert_pushed_plan_limit(od).expect("upsert od");
            let item = snap
                .limits
                .iter()
                .find(|l| l.id == "webplan-od")
                .expect("od in snap");
            assert_eq!(
                item.console_url.as_deref(),
                Some("https://open-design.ai/cloud/dashboard?workspaceId=ws99")
            );
            assert!(item.cred_fingerprint.is_none());

            let mut bad_url_plan = sample_pushed("plan-relay", "Relay", 5.0);
            bad_url_plan.console_url = Some("javascript:alert(1)".into());
            engine1
                .upsert_pushed_plan_limit(bad_url_plan)
                .expect("upsert relay");
        }

        assert!(persisted_path.is_file(), "pushed_plans.json must be created");
        let raw_disk = fs::read_to_string(&persisted_path).expect("read pushed_plans.json");
        assert!(!raw_disk.contains("TOP_SECRET_TOK"));
        assert!(!raw_disk.contains("should-never-persist"));
        assert!(!raw_disk.contains("javascript:"));
        assert!(raw_disk.contains("workspaceId=ws99"));

        // 3. Restarting MonitorEngine::new restores persisted plans into initial snapshot & map
        {
            let engine2 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
            let list = engine2.list_pushed_plan_limits();
            assert_eq!(list.len(), 2);
            let snap2 = engine2.get_snapshot();
            let od = snap2
                .limits
                .iter()
                .find(|l| l.id == "webplan-od")
                .expect("od restored into initial limits");
            assert_eq!(od.native_balance, Some(12.5));
            assert_eq!(
                od.console_url.as_deref(),
                Some("https://open-design.ai/cloud/dashboard?workspaceId=ws99")
            );
            let relay = snap2
                .limits
                .iter()
                .find(|l| l.id == "plan-relay")
                .expect("relay restored");
            assert_eq!(relay.console_url, None);

            // 4. Removing webplan-od updates disk immediately
            let removed = engine2
                .remove_pushed_plan_limit("webplan-od")
                .expect("remove ok");
            assert!(removed.is_some());
            assert!(engine2
                .get_snapshot()
                .limits
                .iter()
                .all(|l| l.id != "webplan-od"));
        }

        // 5. Restarting again confirms removed plan stays gone (never resurrected)
        let engine3 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
        let list3 = engine3.list_pushed_plan_limits();
        assert_eq!(list3.len(), 1);
        assert_eq!(list3[0].id, "plan-relay");
        assert!(engine3
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-od"));
    }

    #[test]
    fn pushed_plan_limits_enforces_prefix_and_survives_update_limits() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);

        // Reject built-in or malformed IDs
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("claude", "Bad", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("dsh-prov-1", "Bad", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("plan-", "Empty", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("webplan-bad/id", "Slash", 1.0))
            .is_err());
        assert!(engine.remove_pushed_plan_limit("claude").is_err());

        // Accept webplan- and plan-
        let snap1 = engine
            .upsert_pushed_plan_limit(sample_pushed("webplan-opendesign", "OpenDesign", 6.75))
            .expect("upsert webplan");
        assert!(snap1.limits.iter().any(|l| l.id == "webplan-opendesign"));

        let snap2 = engine
            .upsert_pushed_plan_limit(sample_pushed("plan-ark", "Ark", 20.0))
            .expect("upsert plan");
        assert_eq!(engine.list_pushed_plan_limits().len(), 2);
        assert!(snap2.limits.iter().any(|l| l.id == "plan-ark"));

        // update_limits preserves pushed plans even when caller doesn't include them
        let after_update = engine.update_limits(default_unconfigured_limits());
        assert!(after_update.limits.iter().any(|l| l.id == "webplan-opendesign"));
        assert!(after_update.limits.iter().any(|l| l.id == "plan-ark"));

        // Remove cleans both store and snapshot
        let removed = engine
            .remove_pushed_plan_limit("webplan-opendesign")
            .expect("remove ok");
        assert!(removed.is_some());
        assert_eq!(engine.list_pushed_plan_limits().len(), 1);
        assert!(engine
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-opendesign"));

        // Pushed plan must NOT overwrite an active non-browser_push custom_plan probe in update_limits
        let mut custom_probe = sample_pushed("plan-ark", "Ark API Probe", 88.0);
        custom_probe.credential_source = "custom_plan".into();
        custom_probe.updated_at_ms = 1_600_000_000_000; // older than pushed
        let after_probe = engine.update_limits(vec![custom_probe]);
        let ark = after_probe
            .limits
            .iter()
            .find(|l| l.id == "plan-ark")
            .expect("ark present");
        assert_eq!(ark.credential_source, "custom_plan");
        assert_eq!(ark.native_balance, Some(88.0));

        // Evicting oldest pushed plan at 32-item cap also removes it from snapshot.limits (no ghost card)
        let evict_engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        for i in 0..33u64 {
            let mut p = sample_pushed(&format!("webplan-site-{}", i), &format!("Site {}", i), 10.0);
            p.updated_at_ms = 1_700_000_000_000 + i;
            evict_engine.upsert_pushed_plan_limit(p).expect("upsert");
        }
        assert_eq!(evict_engine.list_pushed_plan_limits().len(), 32);
        assert!(evict_engine
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-site-0"));
        assert!(evict_engine
            .get_snapshot()
            .limits
            .iter()
            .any(|l| l.id == "webplan-site-32"));
    }

    #[test]
    fn r1_refresh_commit_barrier_rejects_late_stale_probes_deleted_cards_and_isolates_rebind_spend() {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let cache_path = data_dir.join("monitor_cache.json");
        let engine = Arc::new(MonitorEngine::new(
            None,
            Some(data_dir.clone()),
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        ));

        // Initial configured plans: 1 direct custom plan + 1 waiting browser_push placeholder
        let mut active_plans = vec![
            CustomApiPlanConfig {
                id: "plan-direct-a".into(),
                label: "Direct A".into(),
                mode: "auto".into(),
                endpoint_url: "https://api.example.com/v1/quota".into(),
                enabled: true,
                ..Default::default()
            },
            CustomApiPlanConfig {
                id: "webplan-wait".into(),
                label: "Waiting Web".into(),
                mode: "browser_push".into(),
                endpoint_url: "https://wait.example.com/console".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        engine.sync_configured_custom_plans(&active_plans);

        // Bind webplan-live explicitly (b1, payg balance $100 -> spend $0)
        let mut p_b1 = sample_pushed("webplan-live", "Live Web", 100.0);
        p_b1.billing_mode = "payg".into();
        let (b1_out, _) = engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: p_b1.clone(),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://live.example.com".into()),
                source_host: Some("live.example.com".into()),
            })
            .expect("bind b1");

        // 1. Refresh A starts first (ticket_a), Refresh B starts second (ticket_b)
        let ticket_a = engine.begin_limits_refresh(None);
        let ticket_b = engine.begin_limits_refresh(None);

        // Refresh B finishes first with newer deepseek=$40 & plan-direct-a=$70
        let mut ds_new = sample_pushed("deepseek", "DeepSeek", 40.0);
        ds_new.credential_source = "manual".into();
        ds_new.billing_mode = "payg".into();
        let mut dir_new = sample_pushed("plan-direct-a", "Direct A", 70.0);
        dir_new.credential_source = "custom_plan".into();
        dir_new.billing_mode = "payg".into();

        let snap_b = engine.commit_limits_refresh(
            &ticket_b,
            vec![ds_new, dir_new],
            &active_plans,
        );
        assert!(snap_b.limits.iter().any(|l| l.id == "webplan-wait" && l.status == "unavailable"));
        assert!(snap_b.limits.iter().any(|l| l.id == "webplan-live" && l.native_balance == Some(100.0)));

        // Meanwhile, before Refresh A arrives:
        // - User deletes `webplan-live` AND rebinds `webplan-live` to a different account `b2` ($30)
        // - User deletes `plan-direct-a` and `webplan-wait` from config!
        engine
            .revoke_pushed_plan_binding("webplan-live", Some(&b1_out.binding_id), None)
            .expect("revoke b1");
        let mut p_b2 = sample_pushed("webplan-live", "Live Web Account 2", 30.0);
        p_b2.billing_mode = "payg".into();
        let (b2_out, snap_rebound) = engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: p_b2,
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://live.example.com".into()),
                source_host: Some("live.example.com".into()),
            })
            .expect("rebind b2");
        assert_ne!(b1_out.binding_id, b2_out.binding_id);
        // Switching binding_id resets DailySpend baseline instead of counting $100 -> $30 ($70) as spend!
        assert_eq!(snap_rebound.daily_spend.actual_usd, 0.0);

        engine.invalidate_provider_generation("plan-direct-a");
        active_plans.clear();

        // Now Refresh A finishes LATE carrying stale deepseek=$999, deleted plan-direct-a=$999,
        // deleted webplan-wait placeholder, and stale b1 webplan-live=$100!
        let mut ds_stale = sample_pushed("deepseek", "DeepSeek", 999.0);
        ds_stale.credential_source = "manual".into();
        ds_stale.billing_mode = "payg".into();
        let mut dir_stale = sample_pushed("plan-direct-a", "Direct A", 999.0);
        dir_stale.credential_source = "custom_plan".into();
        let mut wait_stale = sample_pushed("webplan-wait", "Waiting Web", 0.0);
        wait_stale.status = "unavailable".into();

        let snap_after_late_a = engine.commit_limits_refresh(
            &ticket_a,
            vec![ds_stale, dir_stale, wait_stale, p_b1],
            &active_plans,
        );

        // B's newer deepseek ($40) stands; deleted plan-direct-a & webplan-wait are GONE; rebound b2 ($30) stands!
        let ds_final = snap_after_late_a
            .limits
            .iter()
            .find(|l| l.id == "deepseek")
            .expect("deepseek present");
        assert_eq!(ds_final.native_balance, Some(40.0));
        assert!(snap_after_late_a.limits.iter().all(|l| l.id != "plan-direct-a"));
        assert!(snap_after_late_a.limits.iter().all(|l| l.id != "webplan-wait"));
        let live_final = snap_after_late_a
            .limits
            .iter()
            .find(|l| l.id == "webplan-live")
            .expect("rebound webplan-live present");
        assert_eq!(live_final.native_balance, Some(30.0));
        assert_eq!(snap_after_late_a.daily_spend.actual_usd, 0.0);

        // Delete webplan-live completely, then run parallel barrier threads racing late refreshes against revocations
        let ticket_race = engine.begin_limits_refresh(None);
        let barrier = Arc::new(Barrier::new(2));
        let eng_del = Arc::clone(&engine);
        let bar_del = Arc::clone(&barrier);
        let t_del = std::thread::spawn(move || {
            bar_del.wait();
            eng_del
                .revoke_pushed_plan_binding("webplan-live", None, None)
                .expect("concurrent revoke");
        });
        let eng_ref = Arc::clone(&engine);
        let bar_ref = Arc::clone(&barrier);
        let ticket_race_bg = ticket_race.clone();
        let t_ref = std::thread::spawn(move || {
            bar_ref.wait();
            let stale_web = sample_pushed("webplan-live", "Ghost", 88.0);
            eng_ref.commit_limits_refresh(&ticket_race_bg, vec![stale_web], &[]);
        });
        t_del.join().unwrap();
        t_ref.join().unwrap();
        // Run one post-barrier commit to ensure even after revoke completes, late stale refresh never revives it
        let final_snap = engine.commit_limits_refresh(
            &ticket_race,
            vec![sample_pushed("webplan-live", "Ghost", 88.0)],
            &[],
        );
        assert!(final_snap.limits.iter().all(|l| l.id != "webplan-live"));

        // Cached snapshot on disk and fresh engine reload must also have zero ghost webplan-live!
        let reloaded = MonitorEngine::new(
            None,
            Some(data_dir),
            Some(cache_path),
            CurrencyCode::CNY,
        );
        assert!(reloaded
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-live"));
    }

    #[test]
    fn r2_startup_never_resurrects_browser_push_from_cache_and_write_failure_keeps_snapshot_atomic() {
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().expect("tempdir");
        let cache_path = dir.path().join("monitor_cache.json");

        // Prepare a monitor_cache.json containing a stale browser_push card
        let mut cached_snap = MonitorSnapshot::empty(CurrencyCode::CNY);
        cached_snap
            .limits
            .push(sample_pushed("webplan-cached-ghost", "Cached Ghost", 42.0));
        fs::write(&cache_path, serde_json::to_vec(&cached_snap).unwrap()).unwrap();

        // Across NotCreated, ValidEmpty, Corrupted, and UnknownFutureVersion:
        // MonitorEngine::new must NEVER resurrect `webplan-cached-ghost` from monitor_cache.json!
        for (idx, pushed_bytes_opt) in [
            None,
            Some(&br#"{"version":2,"items":[],"revocations":[]}"#[..]),
            Some(&b"{corrupted_json"[..]),
            Some(&br#"{"version":7,"items":[]}"#[..]),
        ]
        .into_iter()
        .enumerate()
        {
            let sub_dir = dir.path().join(format!("case_{}", idx));
            fs::create_dir_all(&sub_dir).unwrap();
            let pushed_file = sub_dir.join(PUSHED_PLANS_FILE);
            if let Some(raw) = pushed_bytes_opt {
                fs::write(&pushed_file, raw).unwrap();
            }
            let eng = MonitorEngine::new(
                None,
                Some(sub_dir),
                Some(cache_path.clone()),
                CurrencyCode::CNY,
            );
            assert!(
                eng.get_snapshot()
                    .limits
                    .iter()
                    .all(|l| l.id != "webplan-cached-ghost"),
                "case {} resurrected browser_push card from monitor_cache.json!",
                idx
            );
            assert!(eng.list_pushed_plan_limits().is_empty());
            if idx >= 2 {
                assert!(
                    eng.get_snapshot().last_error.is_some(),
                    "case {} expected corruption/future-version warning in snapshot.last_error",
                    idx
                );
                assert_eq!(
                    fs::read(&pushed_file).unwrap(),
                    pushed_bytes_opt.unwrap(),
                    "case {} must preserve original pushed_plans.json untouched",
                    idx
                );
            }
        }

        // Write failure injection on MonitorEngine: failing disk write leaves commit_version & snapshot untouched
        let fail_flag = Arc::new(AtomicBool::new(false));
        let mem_disk: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let r_disk = Arc::clone(&mem_disk);
        let w_disk = Arc::clone(&mem_disk);
        let w_fail = Arc::clone(&fail_flag);

        let eng_io = MonitorEngine::new_with_pushed_store_io(
            None,
            None,
            None,
            CurrencyCode::CNY,
            Arc::new(FnPushedStoreIo::new(
                move || match r_disk.lock().unwrap().clone() {
                    Some(b) => Ok(RawStoreRead::Bytes(b)),
                    None => Ok(RawStoreRead::NotFound),
                },
                move |b| {
                    if w_fail.load(Ordering::SeqCst) {
                        return Err(crate::AppError::Io("simulated disk write failure".into()));
                    }
                    *w_disk.lock().unwrap() = Some(b.to_vec());
                    Ok(())
                },
            )),
        );

        eng_io
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-keep", "Keep", 25.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://keep.example.com".into()),
                source_host: Some("keep.example.com".into()),
            })
            .expect("initial push ok");
        assert_eq!(eng_io.pushed_store().commit_version(), 1);

        fail_flag.store(true, Ordering::SeqCst);
        assert!(eng_io
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-fail", "Fail", 99.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://fail.example.com".into()),
                source_host: Some("fail.example.com".into()),
            })
            .is_err());
        assert_eq!(eng_io.pushed_store().commit_version(), 1);
        assert!(eng_io
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-fail"));

        assert!(eng_io
            .revoke_pushed_plan_binding("webplan-keep", None, None)
            .is_err());
        assert_eq!(eng_io.pushed_store().commit_version(), 1);
        assert!(eng_io
            .get_snapshot()
            .limits
            .iter()
            .any(|l| l.id == "webplan-keep"));
    }

    #[test]
    fn r4_evicting_33rd_pushed_card_preserves_same_id_direct_probe_and_revocation_tombstones() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        engine.sync_configured_custom_plans(&[CustomApiPlanConfig {
            id: "plan-dual-0".into(),
            label: "Direct Probe Dual 0".into(),
            mode: "auto".into(),
            endpoint_url: "https://api.example.com/v1/quota".into(),
            enabled: true,
            ..Default::default()
        }]);

        // Seed a tombstone so we verify 32+1 eviction never drops tombstones
        engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-revoked-keep", "Revoked", 5.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://revoked.example.com".into()),
                source_host: Some("revoked.example.com".into()),
            })
            .unwrap();
        engine
            .revoke_pushed_plan_binding("webplan-revoked-keep", None, None)
            .unwrap();

        // Seed oldest pushed card with same ID `plan-dual-0` as the direct custom probe
        let mut oldest_web = sample_pushed("plan-dual-0", "Web Dual 0", 1.0);
        oldest_web.updated_at_ms = 1_700_000_000_000;
        engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: oldest_web,
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://dual0.example.com".into()),
                source_host: Some("dual0.example.com".into()),
            })
            .unwrap();

        // Commit direct probe result for `plan-dual-0` ($88.0, credential_source = "custom_plan")
        let mut direct_card = sample_pushed("plan-dual-0", "Direct Probe Dual 0", 88.0);
        direct_card.credential_source = "custom_plan".into();
        engine.update_limits(vec![direct_card]);

        // Push 32 newer web cards to evict `plan-dual-0` from pushed_store
        for i in 1..=32u64 {
            let mut p = sample_pushed(
                &format!("webplan-evict-{}", i),
                &format!("Evict {}", i),
                10.0,
            );
            p.updated_at_ms = 1_700_000_000_000 + i;
            engine
                .push_plan_quota_with_meta(PlanPushRequest {
                    status: p,
                    binding_id: None,
                    seq: Some(1),
                    explicit_bind: true,
                    origin: Some(format!("https://evict-{}.example.com", i)),
                    source_host: Some(format!("evict-{}.example.com", i)),
                })
                .unwrap();
        }

        // `plan-dual-0` was evicted from pushed_store, BUT the direct `custom_plan` card ($88) MUST still be in snapshot.limits!
        assert!(!engine.pushed_store().has_active_provider("plan-dual-0"));
        let snap = engine.get_snapshot();
        let kept_direct = snap
            .limits
            .iter()
            .find(|l| l.id == "plan-dual-0")
            .expect("direct custom_plan card must survive web eviction");
        assert_eq!(kept_direct.credential_source, "custom_plan");
        assert_eq!(kept_direct.native_balance, Some(88.0));
        assert_eq!(engine.list_pending_plan_revocations().len(), 1);
    }
}
