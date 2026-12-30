#![cfg(feature = "private-ext")]

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use base64::Engine as _;
use bytes::Bytes;
use axon_desktop_lib::{
    config::{BudgetMode, GuardMode, QuotaSourceMode},
    env_shield::{
        capsule::{
            build_isolated_chromium_args, build_sanitized_child_env, capsule_for_country,
            write_hardened_chromium_preferences,
        },
        config_gen::{
            ensure_no_active_tun_conflict, generate_mihomo_config_yaml, ChannelListenerSpec,
            ProxyNodeSpec,
        },
        net_iface::select_physical_outbound_iface,
        slots::{
            load_or_create_shield_master_key, open_account_snapshot_aes_gcm,
            reset_cli_state_preserving_user_assets, seal_account_snapshot_aes_gcm, ShieldTierGroup,
            SlotSyncAlert, SNAPSHOT_MAGIC,
        },
        verify_env_shield_window_label_and_url,
        watchdog::{ChannelGuardState, EnvShieldWatchdog, ExitObservation},
        EnvShieldError, EnvShieldManager,
    },
    log_vault::LogVault,
    mcp::{
        auth::AuthContext,
        server::start_mcp_http_server,
        tools::{AxonMcpService, McpToolsPolicy},
    },
    platform::default_driver,
    security::{approval::ApprovalGate, checkpoint::CheckpointStore},
    token_stats::TokenStatsEngine,
    webquota::{
        client_tx::FusionErrorCode,
        guard::StreamOutcome,
        real_quota::{AccountTierGroup, RealQuotaGovernor},
        relay::{start_local_relay, RelayRuntime},
        session::{SessionCookie, WebQuotaSessionPayload},
        usage::WebQuotaUsageStore,
    },
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use tokio::net::TcpListener;

fn build_jpeg_with_exif_gps_and_tz() -> (Vec<u8>, Vec<u8>) {
    let mut jpg = Vec::new();
    jpg.extend_from_slice(&[0xFF, 0xD8]);
    let app0_payload = b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
    jpg.extend_from_slice(&[0xFF, 0xE0]);
    jpg.extend_from_slice(&((app0_payload.len() + 2) as u16).to_be_bytes());
    jpg.extend_from_slice(app0_payload);

    let exif_payload =
        b"Exif\0\0GPS:31.2304N,121.4737E;Model=Xiaomi 25113PN0EC;OffsetTime=+08:00";
    jpg.extend_from_slice(&[0xFF, 0xE1]);
    jpg.extend_from_slice(&((exif_payload.len() + 2) as u16).to_be_bytes());
    jpg.extend_from_slice(exif_payload);

    let dqt_payload = [0u8; 65];
    jpg.extend_from_slice(&[0xFF, 0xDB]);
    jpg.extend_from_slice(&((dqt_payload.len() + 2) as u16).to_be_bytes());
    jpg.extend_from_slice(&dqt_payload);

    let mut sos_and_entropy = Vec::new();
    let sos_hdr = [0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00];
    sos_and_entropy.extend_from_slice(&[0xFF, 0xDA]);
    sos_and_entropy.extend_from_slice(&sos_hdr);
    sos_and_entropy.extend_from_slice(&[0xA5, 0x5A, 0xFF, 0x00, 0x12, 0x34, 0x99]);
    sos_and_entropy.extend_from_slice(&[0xFF, 0xD9]);
    jpg.extend_from_slice(&sos_and_entropy);

    (jpg, sos_and_entropy)
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Scenario 1:
/// Single end-to-end relay pass verifying:
/// 1) 3-layer read-only context budget folding (<124KB target, UTF-8 Chinese intact, write tools & latest turn untouched)
/// 2) Lossless EXIF GPS/+08:00/device stripping on inline Base64 JPEG + strict 422 rejection of disguised HEIC
/// 3) HTTP 422 tool contract enforcement even under `GuardMode::Observe` when `tool_choice = "required"` is violated
/// 4) Missing `data: [DONE]` recorded as `StreamOutcome::IncompleteStream` without fabricating fake `[DONE]`
#[tokio::test]
async fn e2e_v22_relay_folds_readonly_context_enforces_422_contract_and_scrubs_image_gps() {
    #[derive(Clone)]
    struct MockUpstreamState {
        mode: Arc<Mutex<&'static str>>,
        captured_bodies: Arc<Mutex<Vec<Value>>>,
    }

    let state = MockUpstreamState {
        mode: Arc::new(Mutex::new("ok_tool")),
        captured_bodies: Arc::new(Mutex::new(Vec::new())),
    };

    let upstream_app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(st): State<MockUpstreamState>, req: Request| async move {
                let body_bytes = axum::body::to_bytes(req.into_body(), 8 * 1024 * 1024)
                    .await
                    .unwrap();
                let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                st.captured_bodies.lock().unwrap().push(parsed);

                let mode = *st.mode.lock().unwrap();
                match mode {
                    "ok_tool" => Json(json!({
                        "id": "chatcmpl-e2e-1",
                        "object": "chat.completion",
                        "model": "gemini-2.5-pro",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "call_valid_1",
                                    "type": "function",
                                    "function": {
                                        "name": "read_file",
                                        "arguments": "{\"Path\":\"README.md\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 120, "completion_tokens": 25 }
                    }))
                    .into_response(),
                    "wrong_tool_in_observe" => Json(json!({
                        "id": "chatcmpl-e2e-bad",
                        "object": "chat.completion",
                        "model": "gemini-2.5-pro",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "call_bad_1",
                                    "type": "function",
                                    "function": {
                                        "name": "undeclared_shell_exec",
                                        "arguments": "{}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }]
                    }))
                    .into_response(),
                    "incomplete_sse" => {
                        // Valid SSE chunk WITHOUT `data: [DONE]` before EOF
                        let chunk = concat!(
                            "data: {\"id\":\"chatcmpl-inc\",\"object\":\"chat.completion.chunk\",",
                            "\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"半截流输出\"},\"finish_reason\":null}]}\n\n"
                        );
                        let stream = futures_util::stream::once(async move {
                            Ok::<Bytes, std::io::Error>(Bytes::from_static(chunk.as_bytes()))
                        });
                        let mut resp = Response::new(Body::from_stream(stream));
                        *resp.status_mut() = StatusCode::OK;
                        resp.headers_mut().insert(
                            header::CONTENT_TYPE,
                            header::HeaderValue::from_static("text/event-stream"),
                        );
                        resp
                    }
                    _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                }
            }),
        )
        .with_state(state.clone());

    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(upstream_listener, upstream_app).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let usage = Arc::new(WebQuotaUsageStore::from_data_dir(Some(tmp.path())));
    let local_key = "lk_e2e_v23_secret_token_123456";
    let rt = Arc::new(
        RelayRuntime::new(
            format!("http://{}", upstream_addr),
            "gw_key_e2e".to_string(),
            "adm_tok_e2e".to_string(),
            local_key.to_string(),
            usage,
            None,
        )
        .unwrap()
        .with_v23_modes(BudgetMode::Apply, GuardMode::Observe)
        .with_media_scrub_policy(true, true),
    );
    let relay_handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
    let relay_url = format!(
        "http://{}/v1/chat/completions",
        relay_handle.bound_addr
    );

    let (jpg_raw, expected_sos_entropy) = build_jpeg_with_exif_gps_and_tz();
    let jpg_data_uri = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&jpg_raw)
    );

    // 175KB historical whitelisted read-only output with multi-byte Chinese characters
    let huge_readonly_out = format!(
        "头部保留锚点_中文无损\n{}\n尾部保留锚点_结束行",
        "只读源码行_多字节汉字边界测试_0123456789\n".repeat(3600)
    );
    assert!(huge_readonly_out.len() > 165_000);
    let protected_write_out = "WRITE_FILE_EXACT_RECEIPT_DO_NOT_FOLD_998877";
    let latest_turn_out = "LATEST_ACTIVE_TURN_FULL_OUTPUT_KEEP_100_PCT";

    let tools_decl = json!([
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a file",
                "parameters": { "type": "object", "properties": { "Path": { "type": "string" } } }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Write a file",
                "parameters": { "type": "object", "properties": { "Path": { "type": "string" } } }
            }
        }
    ]);

    let req_payload = json!({
        "model": "gemini-2.5-pro",
        "stream": false,
        "tools": tools_decl,
        "tool_choice": "required",
        "messages": [
            { "role": "system", "content": "You are a strict coding agent." },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": "USER_VERBATIM_PROMPT_NEVER_TOUCH" },
                    { "type": "image_url", "image_url": { "url": jpg_data_uri } }
                ]
            },
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{ "id": "c_ro_old", "type": "function", "function": { "name": "read_file", "arguments": "{}" } }]
            },
            { "role": "tool", "tool_call_id": "c_ro_old", "name": "read_file", "content": huge_readonly_out },
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{ "id": "c_wr_old", "type": "function", "function": { "name": "write_file", "arguments": "{}" } }]
            },
            { "role": "tool", "tool_call_id": "c_wr_old", "name": "write_file", "content": protected_write_out },
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{ "id": "c_ro_latest", "type": "function", "function": { "name": "read_file", "arguments": "{}" } }]
            },
            { "role": "tool", "tool_call_id": "c_ro_latest", "name": "read_file", "content": latest_turn_out }
        ]
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Pass A: Valid contract -> 200 OK, verify budget folding + JPEG EXIF GPS removal at upstream
    let resp_ok = client
        .post(&relay_url)
        .bearer_auth(local_key)
        .json(&req_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_ok.status(), StatusCode::OK);

    let forwarded = state.captured_bodies.lock().unwrap().last().cloned().unwrap();
    let forwarded_bytes = serde_json::to_vec(&forwarded).unwrap();
    assert!(
        forwarded_bytes.len() < 124_000,
        "3-layer budget must fold 175KB historical read_file payload below 124KB, got {}",
        forwarded_bytes.len()
    );
    let msgs = forwarded["messages"].as_array().unwrap();
    let folded_ro = msgs[3]["content"].as_str().unwrap();
    assert!(!folded_ro.contains('\u{FFFD}'), "UTF-8 boundary must produce zero replacement chars");
    assert!(folded_ro.len() < 4096);
    assert_eq!(msgs[5]["content"].as_str().unwrap(), protected_write_out);
    assert_eq!(msgs[7]["content"].as_str().unwrap(), latest_turn_out);
    assert_eq!(
        msgs[1]["content"][0]["text"].as_str().unwrap(),
        "USER_VERBATIM_PROMPT_NEVER_TOUCH"
    );

    // Verify forwarded inline JPEG has zero GPS/+08:00/device model while keeping SOS entropy lossless
    let scrubbed_uri = msgs[1]["content"][1]["image_url"]["url"].as_str().unwrap();
    let b64_part = scrubbed_uri.strip_prefix("data:image/jpeg;base64,").unwrap();
    let scrubbed_jpg = base64::engine::general_purpose::STANDARD
        .decode(b64_part)
        .unwrap();
    assert!(!contains_bytes(&scrubbed_jpg, b"GPS:"));
    assert!(!contains_bytes(&scrubbed_jpg, b"+08:00"));
    assert!(!contains_bytes(&scrubbed_jpg, b"Xiaomi 25113PN0EC"));
    assert!(scrubbed_jpg.ends_with(&expected_sos_entropy));

    // Pass B: Disguised HEIC (`ftypheic` renamed to `image/jpeg`) blocked with 422 in strict mode
    let disguised_heic_uri = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD
            .encode(b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heicGPS:+08:00")
    );
    let heic_resp = client
        .post(&relay_url)
        .bearer_auth(local_key)
        .json(&json!({
            "model": "gemini-2.5-pro",
            "messages": [{
                "role": "user",
                "content": [{ "type": "image_url", "image_url": { "url": disguised_heic_uri } }]
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(heic_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Pass C: GuardMode::Observe MUST STILL return HTTP 422 when `tool_choice = "required"` calls undeclared tool
    *state.mode.lock().unwrap() = "wrong_tool_in_observe";
    let bad_tool_resp = client
        .post(&relay_url)
        .bearer_auth(local_key)
        .json(&json!({
            "model": "gemini-2.5-pro",
            "stream": false,
            "tools": tools_decl,
            "tool_choice": "required",
            "messages": [{ "role": "user", "content": "Read README.md" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tool_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bad_body: Value = bad_tool_resp.json().await.unwrap();
    assert_eq!(bad_body["error"]["code"], "guard_contract_error");

    // Pass D: Streaming EOF without `data: [DONE]` recorded as `IncompleteStream` and never fabricates `[DONE]`
    *state.mode.lock().unwrap() = "incomplete_sse";
    let sse_resp = client
        .post(&relay_url)
        .bearer_auth(local_key)
        .json(&json!({
            "model": "gemini-2.5-pro",
            "stream": true,
            "messages": [{ "role": "user", "content": "stream test" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let sse_text = sse_resp.text().await.unwrap();
    assert!(sse_text.contains("半截流输出"));
    assert!(
        !sse_text.contains("[DONE]"),
        "relay must never fabricate fake [DONE] on truncated stream"
    );
    assert_eq!(
        rt.last_stream_outcome(),
        Some(StreamOutcome::IncompleteStream)
    );
    assert!(rt.load_snapshot().incomplete_stream_count >= 1);

    relay_handle.shutdown().await;
}

/// Scenario 2:
/// Verifies `RealQuotaGovernor` atomically persists `<data>/webquota/quota_rate_ledger.json` BEFORE sending HTTP,
/// skips 100% of requests when `panel_visible == false`, and enforces the 15-minute (`900_000 ms`) cooldown
/// across full manager/application restarts.
#[tokio::test]
async fn e2e_real_quota_governor_persists_15m_rate_limit_across_restart() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_route = Arc::clone(&hits);

    let mock_gw = Router::new().route(
        "/admin/api/quota",
        get(move || {
            let c = hits_route.fetch_add(1, Ordering::SeqCst) + 1;
            async move {
                Json(json!({
                    "accounts": [
                        {
                            "id": 1,
                            "label": "Ultra#1",
                            "email": "never_expose_me@gmail.com",
                            "tier": 2,
                            "credits": 2500,
                            "buckets": [
                                { "window": "5h", "remaining": 82, "capacity": 100 },
                                { "window": "7d", "remaining": 910, "capacity": 1000 }
                            ]
                        },
                        {
                            "id": 2,
                            "buckets": [
                                { "window": "5h", "remaining": 450, "capacity": 600 },
                                { "window": "7d", "remaining": 10000, "capacity": 12096 }
                            ]
                        }
                    ],
                    "seq": c
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_gw).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let t0: u64 = 1_800_000_000_000;

    // Process Lifespan #1
    {
        let gov1 = RealQuotaGovernor::new(Some(tmp.path().to_path_buf()));
        // Hidden panel -> zero network traffic
        let hidden_out = gov1
            .refresh_if_allowed(&gw_base, "adm_tok", t0, false)
            .await
            .unwrap();
        assert!(hidden_out.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        // Visible panel at t0 -> 1st upstream fetch & ledger persisted
        let out1 = gov1
            .refresh_if_allowed(&gw_base, "adm_tok", t0, true)
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(gov1.effective_quota_source(), QuotaSourceMode::WebReal);
        assert_eq!(out1.len(), 2);
        assert_eq!(out1[0].tier_group, AccountTierGroup::Ultra);
        assert_eq!(out1[0].remain_5h_pct, Some(82));
        assert_eq!(out1[1].tier_group, AccountTierGroup::Free);
        assert!(!serde_json::to_string(&out1)
            .unwrap()
            .contains("never_expose_me@gmail.com"));
        assert!(tmp
            .path()
            .join("webquota")
            .join("quota_rate_ledger.json")
            .is_file());
    }

    // Process Lifespan #2 (simulating cold restart 5 minutes later: t0 + 300_000 ms < 900_000 ms)
    {
        let gov2 = RealQuotaGovernor::new(Some(tmp.path().to_path_buf()));
        let _ = gov2
            .refresh_if_allowed(&gw_base, "adm_tok", t0 + 300_000, true)
            .await
            .unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "15-minute cooldown MUST survive process restart without leaking an upstream call"
        );

        // Advance past 15 minutes (t0 + 900_001 ms) -> allowed to fetch 2nd time
        let out2 = gov2
            .refresh_if_allowed(&gw_base, "adm_tok", t0 + 900_001, true)
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(out2.len(), 2);
    }
}

/// Scenario 3:
/// Verifies physical NIC anti-nesting selection (rejecting Clash/Meta virtual adapters),
/// `dialer-proxy` chained YAML generation (IPv6 off, STUN/QUIC blocked, zero business `DIRECT`),
/// and millisecond-grade hot-switch to `REJECT` + `DELETE /connections` on residential IP drift.
#[tokio::test]
async fn e2e_chained_proxy_binds_physical_nic_and_watchdog_trips_reject_on_ip_drift() {
    let active_adapters = vec![
        "Meta".to_string(),
        "utun3".to_string(),
        "Ethernet".to_string(),
    ];
    // EnhancedTun blocked when Clash Meta TUN is already running
    assert!(matches!(
        ensure_no_active_tun_conflict(true, &active_adapters),
        Err(EnvShieldError::ActiveTunConflict(_))
    ));
    // Default WorkspacePorts mode allowed alongside Clash TUN
    assert!(ensure_no_active_tun_conflict(false, &active_adapters).is_ok());

    let candidates = vec![
        ("Meta".to_string(), true, true),
        ("Clash TUN".to_string(), true, true),
        ("Ethernet".to_string(), true, true),
    ];
    let physical = select_physical_outbound_iface(&candidates, None).unwrap();
    assert_eq!(physical, "Ethernet");

    // Only virtual interfaces up -> hard block (never nest into Clash TUN)
    let virtual_only = vec![
        ("Meta".to_string(), true, true),
        ("utun9".to_string(), true, true),
    ];
    assert_eq!(
        select_physical_outbound_iface(&virtual_only, None),
        Err(EnvShieldError::NoPhysicalInterface)
    );

    let nodes = vec![
        ProxyNodeSpec {
            id: "front_hk".into(),
            name: "香港专线前置".into(),
            protocol: "socks5".into(),
            server: "198.18.0.10".into(),
            port: 1080,
            expected_country: Some("SG".into()),
            ..Default::default()
        },
        ProxyNodeSpec {
            id: "land_us".into(),
            name: "美西静态住宅".into(),
            protocol: "socks5".into(),
            server: "203.0.113.50".into(),
            port: 10800,
            username: Some("u1".into()),
            secret_ref: Some("sec1".into()),
            dialer_proxy_id: Some("front_hk".into()),
            expected_country: Some("US".into()),
            is_residential: true,
            ..Default::default()
        },
    ];
    let mut secrets = HashMap::new();
    secrets.insert("sec1".to_string(), "pw_res_123".to_string());
    let listeners = vec![ChannelListenerSpec {
        channel_id: "claude_primary".into(),
        local_port: 17901,
        bound_node_id: Some("land_us".into()),
        force_reject: false,
    }];

    let yaml = generate_mihomo_config_yaml(
        19091,
        "ctrl_sec_e2e",
        &physical,
        false,
        &nodes,
        &secrets,
        &listeners,
    )
    .unwrap();
    assert!(yaml.contains("ipv6: false"));
    assert!(yaml.contains("interface-name: \"Ethernet\""));
    assert!(yaml.contains("dialer-proxy: \"香港专线前置\""));
    assert!(yaml.contains("3478"));
    assert!(yaml.contains("19302-19309"));
    assert!(
        !yaml.contains(",DIRECT"),
        "anti-risk YAML must contain zero business DIRECT fallback rules"
    );

    // Mock Mihomo REST controller to verify hot-switch to REJECT + DELETE /connections on IP drift
    let put_selector_hits = Arc::new(Mutex::new(Vec::<Value>::new()));
    let delete_conn_hits = Arc::new(AtomicUsize::new(0));
    let put_sel_clone = Arc::clone(&put_selector_hits);
    let del_conn_clone = Arc::clone(&delete_conn_hits);

    let ctrl_app = Router::new()
        .route(
            "/proxies/{name}",
            put(move |Json(body): Json<Value>| {
                let put_sel = Arc::clone(&put_sel_clone);
                async move {
                    put_sel.lock().unwrap().push(body);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .route("/configs", put(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/connections",
            delete(move || {
                del_conn_clone.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::NO_CONTENT }
            }),
        );
    let ctrl_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ctrl_port = ctrl_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(ctrl_listener, ctrl_app).await;
    });

    let wd = EnvShieldWatchdog::new();
    wd.configure_controller_context(
        ctrl_port,
        "ctrl_sec_e2e",
        &physical,
        false,
        nodes,
        secrets,
        listeners,
        None,
    );
    wd.register_channel_policy_with_lock(
        "claude_primary",
        17901,
        true,
        None,
        Some("US".into()),
        ChannelGuardState::Verifying,
    );

    // First clean observation locks the static residential IP
    let st1 = wd
        .inspect_channel_observation(
            "claude_primary",
            Ok(&ExitObservation {
                ip: "203.0.113.50".into(),
                country_code: "US".into(),
                latency_ms: 95,
            }),
        )
        .await;
    assert_eq!(
        st1,
        ChannelGuardState::Protected {
            exit_ip: "203.0.113.50".into(),
            country: "US".into()
        }
    );
    assert_eq!(delete_conn_hits.load(Ordering::SeqCst), 0);

    // Residential IP drifts to `.99` -> instant REJECT + DELETE /connections!
    let st2 = wd
        .inspect_channel_observation(
            "claude_primary",
            Ok(&ExitObservation {
                ip: "203.0.113.99".into(),
                country_code: "US".into(),
                latency_ms: 110,
            }),
        )
        .await;
    assert!(matches!(st2, ChannelGuardState::TrippedReject { .. }));
    let selectors = put_selector_hits.lock().unwrap();
    assert_eq!(selectors.len(), 1);
    assert_eq!(selectors[0]["name"], "REJECT");
    assert_eq!(delete_conn_hits.load(Ordering::SeqCst), 1);
}

/// Scenario 4:
/// Verifies process-level timezone/locale capsule (`TZ`, `LANG`, `--lang`, `--host-resolver-rules`,
/// `--disable-quic`, WebRTC non-proxied UDP off), strips self-exposing env vars, blocks launch
/// when channel is not `Protected`, and never mutates the host OS clock or environment.
#[test]
fn e2e_capsule_isolates_tz_lang_blocks_local_dns_and_never_touches_host_clock() {
    let host_tz_before = std::env::var("TZ").ok();

    let cap_us = capsule_for_country("US", None);
    assert_eq!(cap_us.iana_tz, "America/Los_Angeles");
    assert_eq!(cap_us.bcp47_lang, "en-US");

    let polluted_parent_env = vec![
        ("PATH".into(), "/usr/bin".into()),
        ("AXON_DEV_TOKEN".into(), "secret_1".into()),
        ("WEBQUOTA_LOCAL_KEY".into(), "secret_2".into()),
        ("CLASH_API_SECRET".into(), "secret_3".into()),
        ("CAGE_PIPE".into(), "secret_4".into()),
        ("TZ".into(), "Asia/Shanghai".into()),
    ];
    let child_env = build_sanitized_child_env(&polluted_parent_env, 17901, &cap_us);
    let env_map: HashMap<String, String> = child_env.into_iter().collect();

    assert_eq!(env_map.get("TZ").map(String::as_str), Some("America/Los_Angeles"));
    assert_eq!(env_map.get("LANG").map(String::as_str), Some("en_US.UTF-8"));
    assert_eq!(
        env_map.get("HTTPS_PROXY").map(String::as_str),
        Some("http://127.0.0.1:17901")
    );
    assert!(!env_map.contains_key("AXON_DEV_TOKEN"));
    assert!(!env_map.contains_key("WEBQUOTA_LOCAL_KEY"));
    assert!(!env_map.contains_key("CLASH_API_SECRET"));
    assert!(!env_map.contains_key("CAGE_PIPE"));

    let tmp = tempfile::tempdir().unwrap();
    let profile_dir = tmp.path().join("chrome_slot_us");
    std::fs::create_dir_all(profile_dir.join("Default")).unwrap();
    std::fs::write(
        profile_dir.join("Default").join("Preferences"),
        r#"{"profile":{"name":"ExistingPaidProfile"}}"#,
    )
    .unwrap();

    write_hardened_chromium_preferences(&profile_dir, &cap_us).unwrap();
    let prefs: Value = serde_json::from_slice(
        &std::fs::read(profile_dir.join("Default").join("Preferences")).unwrap(),
    )
    .unwrap();
    assert_eq!(prefs["profile"]["name"], "ExistingPaidProfile");
    assert_eq!(
        prefs["webrtc"]["ip_handling_policy"],
        "disable_non_proxied_udp"
    );
    assert_eq!(prefs["webrtc"]["nonproxied_udp_enabled"], false);
    assert_eq!(prefs["dns_over_https"]["mode"], "off");

    let args = build_isolated_chromium_args(&profile_dir, 17901, &cap_us, "https://claude.ai");
    assert!(args
        .iter()
        .any(|a| a == "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"));
    assert!(args.iter().any(|a| a == "--disable-quic"));
    assert!(args
        .iter()
        .any(|a| a == "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    assert!(args.iter().any(|a| a == "--lang=en-US"));

    // Manager refuses launching capsule while channel is not Protected
    let mgr = EnvShieldManager::new(tmp.path().join("shield"));
    assert!(mgr.open_slot_capsule("claude_primary", "browser").is_err());

    // Host process TZ environment variable remains 100% untouched
    assert_eq!(std::env::var("TZ").ok(), host_tz_before);
}

/// Scenario 5:
/// Verifies `EnvShieldManager::verify_gemini_web_session_sync` freezes on cross-account cookie mixup
/// and `Ultra -> Free` downgrade, `LHSNAP01` AES-256-GCM AAD blocks cross-slot replay, and CLI reset
/// preserves `skills/`, `hooks/`, `CLAUDE.md`, and non-credential `settings.json` preferences.
#[test]
fn e2e_slot_anti_mixup_blocks_free_tier_overwrite_and_preserves_assets_on_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let shield_dir = tmp.path().join("env_shield");
    let mgr = EnvShieldManager::new(shield_dir.clone());

    let mk_cookie = |name: &str, value: &str| SessionCookie {
        name: name.to_string(),
        value: value.to_string(),
        domain: ".google.com".to_string(),
        path: "/".to_string(),
    };

    let ultra_acc_a = WebQuotaSessionPayload {
        authuser: 0,
        label: "Gemini 网页额度 #1".to_string(),
        account_id: None,
        cookies: vec![
            mk_cookie("__Secure-1PSID", "psid_ultra_owner_a"),
            mk_cookie("SAPISID", "sapisid_ultra_owner_a"),
        ],
    };

    // 1. Initial Ultra sync binds identity fingerprint cleanly
    mgr.verify_gemini_web_session_sync(ultra_acc_a.clone(), ShieldTierGroup::Ultra)
        .expect("first Ultra bind must succeed");
    assert!(mgr.active_slot_alerts().is_empty());

    // 2. Different account B with its own label auto-creates an independent GeminiWeb slot (B3)
    let acc_b = WebQuotaSessionPayload {
        authuser: 1,
        label: "other@gmail.com".to_string(),
        account_id: None,
        cookies: vec![
            mk_cookie("__Secure-1PSID", "psid_foreign_account_b"),
            mk_cookie("SAPISID", "sapisid_foreign_account_b"),
        ],
    };
    mgr.verify_gemini_web_session_sync(acc_b, ShieldTierGroup::Free)
        .expect("second account must get its own independent slot");
    assert!(mgr.active_slot_alerts().is_empty());

    // 3. Same account A downgraded from Ultra to Free -> frozen to protect paid slot state
    let drop_err = mgr
        .verify_gemini_web_session_sync(ultra_acc_a, AccountTierGroup::Free.into())
        .expect_err("Ultra -> Free drop must freeze overwrite");
    assert!(drop_err.contains("已冻结覆盖"));
    let alerts = mgr.active_slot_alerts();
    assert_eq!(alerts.len(), 1);
    assert!(matches!(
        alerts[0].alert,
        SlotSyncAlert::IdentityOrTierDrift { .. }
    ));

    // 4. LHSNAP01 AES-256-GCM snapshot binds slot_id in AAD (cross-slot swap rejected)
    let key = load_or_create_shield_master_key(&shield_dir).unwrap();
    let sealed_a =
        seal_account_snapshot_aes_gcm(&key, "slot_alpha", br#"{"oauth":"secret_a"}"#).unwrap();
    assert_eq!(&sealed_a[..8], SNAPSHOT_MAGIC);
    assert!(open_account_snapshot_aes_gcm(&key, "slot_beta", &sealed_a).is_err());
    let opened_a = open_account_snapshot_aes_gcm(&key, "slot_alpha", &sealed_a).unwrap();
    assert_eq!(opened_a, br#"{"oauth":"secret_a"}"#);

    // 5. CLI reset wipes auth tokens/caches while preserving skills/, hooks/, CLAUDE.md, and theme prefs
    let cli_home = tmp.path().join("mock_claude_home");
    std::fs::create_dir_all(cli_home.join("skills").join("my-skill")).unwrap();
    std::fs::create_dir_all(cli_home.join("hooks")).unwrap();
    std::fs::create_dir_all(cli_home.join("statsig_cache")).unwrap();
    std::fs::write(
        cli_home.join("skills").join("my-skill").join("SKILL.md"),
        "# Keep Me",
    )
    .unwrap();
    std::fs::write(cli_home.join("hooks").join("pre.sh"), "echo ok").unwrap();
    std::fs::write(cli_home.join("CLAUDE.md"), "Project rules").unwrap();
    std::fs::write(cli_home.join(".credentials.json"), r#"{"accessToken":"tok_secret"}"#).unwrap();
    std::fs::write(
        cli_home.join("settings.json"),
        r#"{"theme":"dark","oauthAccount":{"email":"a@b.com"},"apiKey":"test_key_redacted","editorMode":"vim"}"#,
    )
    .unwrap();

    let backup_blob = tmp.path().join("reset_backup.lhsnap");
    let preserved =
        reset_cli_state_preserving_user_assets(&cli_home, &backup_blob, &key).unwrap();
    assert!(preserved >= 4);
    assert!(backup_blob.is_file());
    assert!(!cli_home.join(".credentials.json").exists());
    // Strict whitelist: directories are NEVER deleted!
    assert!(cli_home.join("statsig_cache").is_dir());
    assert!(cli_home
        .join("skills")
        .join("my-skill")
        .join("SKILL.md")
        .is_file());
    assert!(cli_home.join("hooks").join("pre.sh").is_file());
    assert_eq!(
        std::fs::read_to_string(cli_home.join("CLAUDE.md")).unwrap(),
        "Project rules"
    );
    let clean_settings: Value =
        serde_json::from_slice(&std::fs::read(cli_home.join("settings.json")).unwrap()).unwrap();
    assert_eq!(clean_settings["theme"], "dark");
    assert_eq!(clean_settings["editorMode"], "vim");
    assert!(clean_settings.get("oauthAccount").is_none());
    assert!(clean_settings.get("apiKey").is_none());
}

/// Scenario 6:
/// Verifies window-label & origin whitelist rejects `ball`, `edge-dock`, `ball-menu`, `approve`,
/// and any remote/HTTP URLs, and confirms neither WebQuota Relay HTTP nor MCP HTTP/JSON-RPC
/// exposes any `env_shield_*` or `webquota_refresh_real_quota` endpoints/tools.
#[tokio::test]
async fn e2e_non_allowed_windows_and_remote_routes_cannot_invoke_env_shield_commands() {
    // 1. Authorized local windows pass
    assert!(verify_env_shield_window_label_and_url(
        "main",
        "tauri://localhost/index.html",
        false
    )
    .is_ok());
    assert!(verify_env_shield_window_label_and_url(
        "dashboard",
        "https://tauri.localhost/dashboard.html",
        false
    )
    .is_ok());

    // 2. All non-whitelisted windows and forged/remote origins are strictly rejected with Denied
    for (label, url) in [
        ("ball", "tauri://localhost/ball.html"),
        ("edge-dock", "tauri://localhost/edge-dock.html"),
        ("ball-menu", "tauri://localhost/ball-menu.html"),
        ("approve", "tauri://localhost/approve.html"),
        ("unknown", "tauri://localhost/index.html"),
        ("main", "https://evil.example/index.html"),
        ("dashboard", "http://127.0.0.1:1420/dashboard.html"),
        ("main", "tauri://localhost/ball.html"),
    ] {
        let err = verify_env_shield_window_label_and_url(label, url, false)
            .expect_err("non-whitelisted window or untrusted URL must be rejected");
        assert_eq!(
            err.code,
            FusionErrorCode::Denied,
            "failed on ({}, {})",
            label,
            url
        );
    }

    // 3. Probe live WebQuota Relay HTTP server & live MCP HTTP server for zero remote route/tool exposure
    let tmp = tempfile::tempdir().unwrap();
    let usage = Arc::new(WebQuotaUsageStore::from_data_dir(Some(tmp.path())));
    let local_key = "lk_route_isolation_key";
    let rt = Arc::new(
        RelayRuntime::new(
            "http://127.0.0.1:9".to_string(),
            String::new(),
            String::new(),
            local_key.to_string(),
            usage,
            None,
        )
        .unwrap(),
    );
    let relay_handle = start_local_relay(rt, 0).await.unwrap();

    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let mcp_token = "mcp_route_isolation_token_192bit_abcdef123456";
    let auth = Arc::new(AuthContext::new(
        mcp_token.to_string(),
        Vec::new(),
        None,
        None,
    ));
    let gate = ApprovalGate::new_default();
    let checkpoints = CheckpointStore::new(&tmp.path().join("cp"), 4 * 1024 * 1024).unwrap();
    let jobs = axon_desktop_lib::fs_ops::jobs::JobManager::new(default_driver());
    let logs = LogVault::new(&tmp.path().join("logs"), 50).unwrap();
    let stats = Arc::new(TokenStatsEngine::new_in_memory());
    let mcp_service = Arc::new(
        AxonMcpService::new_with_token_stats(
            &ws_dir,
            true,
            McpToolsPolicy::default(),
            gate,
            Arc::new(|_| {}),
            checkpoints,
            jobs,
            logs,
            stats,
        )
        .unwrap(),
    );
    let mcp_handle = start_mcp_http_server(0, mcp_service, auth, 30)
        .await
        .unwrap();

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let forbidden_cmds = [
        "env_shield_snapshot",
        "env_shield_save_node_or_chain",
        "env_shield_open_slot_capsule",
        "env_shield_run_check",
        "webquota_refresh_real_quota",
    ];

    for cmd in forbidden_cmds {
        let r_relay = client
            .post(format!("http://{}/{}", relay_handle.bound_addr, cmd))
            .bearer_auth(local_key)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_relay.status(), StatusCode::NOT_FOUND);

        let r_mcp_rest = client
            .post(format!("http://{}/{}", mcp_handle.bound_addr, cmd))
            .bearer_auth(mcp_token)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert!(
            matches!(
                r_mcp_rest.status(),
                StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ),
            "MCP server must never expose /{} REST route (got {})",
            cmd,
            r_mcp_rest.status()
        );
    }

    // Also inspect MCP JSON-RPC `initialize` + `tools/list` to confirm zero env_shield tools exist
    let mcp_url = format!("http://{}/mcp", mcp_handle.bound_addr);
    let _ = client
        .post(&mcp_url)
        .bearer_auth(mcp_token)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "e2e-audit", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .unwrap();

    let tools_resp = client
        .post(&mcp_url)
        .bearer_auth(mcp_token)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    let tools_body = tools_resp.text().await.unwrap();
    for cmd in forbidden_cmds {
        assert!(
            !tools_body.contains(cmd),
            "MCP tools/list must never expose local-only command {}",
            cmd
        );
    }

    relay_handle.shutdown().await;
    mcp_handle.shutdown().await;
}
