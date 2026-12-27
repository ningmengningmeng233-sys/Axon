use crate::commands::{spawn_blocking_ipc, verify_env_shield_window_app_err};
use crate::approval_flow::approval_payload_from_request;
use crate::ball::copy_text_to_clipboard_hidden;
use crate::config::TunnelKind;
use crate::events::{emit_ball_state, EVENT_APPROVAL_REQUEST};
use crate::security::approval::ApprovalRequest;
use crate::state::AppRuntimeState;
use crate::windows::show_or_create_window_bg;
use crate::AppError;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

fn ensure_webquota_secrets_in_state(
    state: &AppRuntimeState,
) -> Result<crate::webquota::WebQuotaSecrets, AppError> {
    let (wq_secrets, changed) = {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        let changed = crate::config::ensure_webquota_secrets(&mut sec);
        (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
    };
    if changed {
        state.persist_secrets()?;
    }
    Ok(wq_secrets)
}

fn current_webquota_tunnel_context(state: &AppRuntimeState) -> (Option<String>, bool) {
    let ts = state.tunnel_manager.state();
    let public_url = ts.public_url().map(str::to_string);
    let cf_only = public_url.as_deref().is_some_and(|u| {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        u.contains("trycloudflare.com")
            || (cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel)
    });
    (public_url, cf_only)
}

pub async fn get_webquota_status(
    state: Arc<AppRuntimeState>,
) -> Result<crate::webquota::WebQuotaStatus, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(&state)?;
    let (wq_cfg, strict_scrub) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (cfg.webquota.clone(), cfg.env_shield.strict_media_scrub)
    };
    let (tunnel_url, cf_only) = current_webquota_tunnel_context(&state);
    state.webquota_remote.set_cloudflare_only(cf_only);
    state
        .webquota
        .sync_media_scrub_policy(wq_cfg.scrub_upload_metadata, strict_scrub);
    state
        .webquota
        .refresh_metadata_if_due(&wq_secrets.local_key, &wq_secrets.admin_token)
        .await;
    let mut status = state
        .webquota
        .build_status(&wq_cfg, tunnel_url.as_deref());
    let alerts = state.env_shield.active_slot_alerts();
    if !alerts.is_empty() {
        status.slot_alerts = Some(alerts);
    }
    Ok(status)
}

pub async fn webquota_enable(
    state: Arc<AppRuntimeState>,
    enabled: bool,
) -> Result<crate::webquota::WebQuotaStatus, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(&state)?;
    let (wq_cfg, strict_scrub) = state.update_config(|cfg| {
        cfg.webquota.enabled = enabled;
        (cfg.webquota.clone(), cfg.env_shield.strict_media_scrub)
    })?;
    let (tunnel_url, cf_only) = current_webquota_tunnel_context(&state);
    state.webquota_remote.set_cloudflare_only(cf_only);
    let mut status = if enabled {
        let s = state
            .webquota
            .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
            .await;
        state
            .webquota
            .sync_media_scrub_policy(wq_cfg.scrub_upload_metadata, strict_scrub);
        s
    } else {
        state
            .webquota
            .disable(&wq_cfg, tunnel_url.as_deref())
            .await
    };
    let alerts = state.env_shield.active_slot_alerts();
    if !alerts.is_empty() {
        status.slot_alerts = Some(alerts);
    }
    Ok(status)
}

pub fn webquota_copy_key(
    state: State<'_, Arc<AppRuntimeState>>,
    kind: String,
) -> Result<bool, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
    let key_val = match kind.trim().to_ascii_lowercase().as_str() {
        "local" => wq_secrets.local_key,
        "remote" => wq_secrets.remote_key,
        _ => return Err(AppError::Config("不支持的密钥类型，仅支持 local 或 remote".into())),
    };
    if key_val.trim().is_empty() {
        return Ok(false);
    }
    Ok(copy_text_to_clipboard_hidden(&key_val))
}

pub fn webquota_copy_remote_url(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<bool, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
    let wq_cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .clone();
    let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
    state.webquota_remote.set_cloudflare_only(cf_only);
    let Some(full_url) = state.webquota.build_remote_base_url(
        &wq_cfg,
        &wq_secrets.remote_key,
        tunnel_url.as_deref(),
    ) else {
        return Ok(false);
    };
    Ok(copy_text_to_clipboard_hidden(&full_url))
}

pub fn webquota_rotate_key(
    state: State<'_, Arc<AppRuntimeState>>,
    kind: String,
) -> Result<crate::webquota::WebQuotaStatus, AppError> {
    {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        let _ = crate::config::ensure_webquota_secrets(&mut sec);
        state
            .webquota
            .rotate_key(&kind, &mut sec)
            .map_err(AppError::Config)?;
    }
    state.persist_secrets()?;
    let wq_cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .clone();
    let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
    state.webquota_remote.set_cloudflare_only(cf_only);
    Ok(state
        .webquota
        .build_status(&wq_cfg, tunnel_url.as_deref()))
}

pub fn webquota_set_remote(
    state: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
) -> Result<crate::webquota::WebQuotaStatus, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(state.inner())?;
    let wq_cfg = state.update_config(|cfg| {
        cfg.webquota.remote_enabled = enabled;
        cfg.webquota.clone()
    })?;
    let (tunnel_url, cf_only) = current_webquota_tunnel_context(state.inner());
    state
        .webquota
        .set_remote(enabled, Some(&wq_secrets.remote_key), cf_only);
    Ok(state
        .webquota
        .build_status(&wq_cfg, tunnel_url.as_deref()))
}

pub async fn webquota_test_prompt(
    state: Arc<AppRuntimeState>,
) -> Result<crate::webquota::WebQuotaTestPromptResult, AppError> {
    let wq_secrets = ensure_webquota_secrets_in_state(&state)?;
    state
        .webquota
        .test_prompt(&wq_secrets.local_key)
        .await
        .map_err(AppError::State)
}

pub async fn client_preview(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    target: crate::webquota::client_tx::ClientTargetId,
    action: crate::webquota::client_tx::ClientAction,
    route_ref: Option<String>,
) -> Result<crate::webquota::client_tx::PreviewPlan, crate::webquota::client_tx::FusionError>
{
    crate::webquota::client_tx::verify_client_command_window(&window)?;
    spawn_blocking_ipc(move || {
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target)?;
        let attach_cfg = if matches!(
            action,
            crate::webquota::client_tx::ClientAction::Attach
                | crate::webquota::client_tx::ClientAction::Update
        ) {
            let wq_secrets = ensure_webquota_secrets_in_state(&state).map_err(|e| {
                crate::webquota::client_tx::ferr(
                    crate::webquota::client_tx::FusionErrorCode::Unavailable,
                    &e.to_string(),
                    false,
                    "retry_later",
                )
            })?;
            let wq_cfg = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .webquota
                .clone();
            let relay_port = state.webquota.current_relay_port(&wq_cfg);
            Some(crate::webquota::client_tx::ClientAttachConfig {
                relay_base_v1: format!("http://127.0.0.1:{}/v1", relay_port),
                api_key: wq_secrets.local_key,
                models: state.webquota.cached_models(),
            })
        } else {
            None
        };
        let plan = state.webquota.client_tx().preview(
            &paths,
            action,
            attach_cfg.as_ref(),
            route_ref.as_deref(),
            None,
            None,
        )?;
        Ok(plan.preview)
    })
    .await
}

pub async fn client_commit(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    plan_id: String,
    request_id: String,
) -> Result<crate::webquota::client_tx::CommitResult, crate::webquota::client_tx::FusionError>
{
    crate::webquota::client_tx::verify_client_command_window(&window)?;
    spawn_blocking_ipc(move || {
        let details = state.webquota.client_tx().commit_with_receipt(
            &state.approval_gate,
            &plan_id,
            &request_id,
        )?;
        Ok(details.result)
    })
    .await
}

pub async fn client_request_approval(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    plan_id: String,
) -> Result<String, crate::webquota::client_tx::FusionError> {
    crate::webquota::client_tx::verify_client_command_window(&window)?;
    let (req, binding, request_id) = state
        .webquota
        .client_tx()
        .build_approval_binding(&plan_id)?;
    let sink = make_client_approval_sink(app, Arc::clone(&state));
    let decision = state
        .approval_gate
        .request_plan_approval(req, binding, Duration::from_secs(120), sink.as_ref())
        .await;
    match decision {
        crate::security::approval::ApprovalDecision::ApprovedOnce => Ok(request_id),
        crate::security::approval::ApprovalDecision::KillSwitched => {
            Err(crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Denied,
                "已触发紧急断开，客户端配置操作已取消",
                false,
                "release_kill_switch",
            ))
        }
        _ => Err(crate::webquota::client_tx::ferr(
            crate::webquota::client_tx::FusionErrorCode::Denied,
            "用户拒绝或未确认本次客户端配置操作",
            false,
            "retry_after_confirm",
        )),
    }
}

fn make_client_approval_sink(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Box<dyn Fn(&ApprovalRequest) + Send + Sync> {
    Box::new(move |req: &ApprovalRequest| {
        let is_head = state
            .approval_gate
            .next_pending_request()
            .map(|r| r.id == req.id)
            .unwrap_or(true);
        let payload = approval_payload_from_request(req);
        if is_head {
            let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
        }
        emit_ball_state(&app, &state, "待审批");
        if !is_head {
            return;
        }
        let st_ready = Arc::clone(&state);
        show_or_create_window_bg(
            app.clone(),
            "approve",
            false,
            Some(Box::new(move |app_ready| {
                let app_delayed = app_ready.clone();
                let st_delayed = Arc::clone(&st_ready);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if let Some(head) = st_delayed.approval_gate.next_pending_request() {
                        let _ = app_delayed.emit(
                            EVENT_APPROVAL_REQUEST,
                            approval_payload_from_request(&head),
                        );
                    }
                });
            })),
        );
    })
}

#[inline(never)]
fn verify_and_parse_client_target(
    window: &tauri::WebviewWindow,
    target: &str,
) -> Result<crate::webquota::client_tx::ClientTargetId, AppError> {
    crate::webquota::client_tx::verify_client_command_window(window)
        .map_err(|e| AppError::Security(e.message))?;
    crate::webquota::client_tx::ClientTargetId::parse(target)
        .map_err(|e| AppError::Config(e.message))
}

async fn commit_client_plan_with_approval(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    plan: crate::webquota::client_tx::PreparedClientPlan,
    title: String,
    desc: String,
) -> Result<crate::webquota::client_tx::ClientCommitDetails, AppError> {
    let coord = Arc::clone(state.webquota.client_tx());
    let sink = make_client_approval_sink(app, Arc::clone(&state));
    crate::webquota::connect::request_plan_approval_and_commit(
        coord,
        &state.approval_gate,
        plan,
        title,
        desc,
        sink.as_ref(),
    )
    .await
    .map_err(|e| AppError::Security(e.message))
}

pub async fn webquota_connect_antigravity(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    target: String,
) -> Result<crate::webquota::connect::WebQuotaConnectResult, AppError> {
    let target_id = verify_and_parse_client_target(&window, &target)?;
    let st_preview = Arc::clone(&state);
    let (paths, plan) = spawn_blocking_ipc(move || -> Result<_, AppError> {
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target_id)
            .map_err(|e| AppError::Config(e.message))?;
        let wq_secrets = ensure_webquota_secrets_in_state(&st_preview)?;
        let wq_cfg = st_preview
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let relay_port = st_preview.webquota.current_relay_port(&wq_cfg);
        let attach_cfg = crate::webquota::client_tx::ClientAttachConfig {
            relay_base_v1: format!("http://127.0.0.1:{}/v1", relay_port),
            api_key: wq_secrets.local_key,
            models: st_preview.webquota.cached_models(),
        };
        let plan = st_preview
            .webquota
            .client_tx()
            .preview(
                &paths,
                crate::webquota::client_tx::ClientAction::Attach,
                Some(&attach_cfg),
                None,
                None,
                None,
            )
            .map_err(|e| AppError::Io(e.message))?;
        Ok((paths, plan))
    })
    .await?;
    let details = commit_client_plan_with_approval(
        app,
        Arc::clone(&state),
        plan,
        format!("一键接入 {} 客户端配置", target_id.folder_name()),
        format!(
            "将向 {} 的模型配置写入网页额度本地中继端点，改前已加密保存回滚快照。",
            target_id.folder_name()
        ),
    )
    .await?;
    Ok(crate::webquota::connect::WebQuotaConnectResult {
        path: paths.connections_path.to_string_lossy().into_owned(),
        backup_path: details.backup_ref,
        models_written: details.models_written,
        needs_safe_storage_key_sync: details.needs_safe_storage_key_sync,
        key_binding_state: details.key_binding_state,
        short_id_collision_detected: details.short_id_collision_detected,
    })
}

pub async fn webquota_preview_revert_antigravity(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    target: String,
) -> Result<crate::webquota::connect::WebQuotaRevertPlan, AppError> {
    let target_id = verify_and_parse_client_target(&window, &target)?;
    spawn_blocking_ipc(move || {
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target_id)
            .map_err(|e| AppError::Config(e.message))?;
        let local_key = ensure_webquota_secrets_in_state(&state)
            .ok()
            .map(|s| s.local_key);
        crate::webquota::connect::preview_revert_antigravity_with_coord_and_key(
            state.webquota.client_tx(),
            &paths,
            local_key.as_deref(),
        )
        .map_err(|e| AppError::Io(e.message))
    })
    .await
}

pub async fn webquota_revert_antigravity(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    target: String,
    confirm_conflicts: Option<Vec<String>>,
    expected_snapshot_token: Option<String>,
) -> Result<crate::webquota::connect::WebQuotaRevertResult, AppError> {
    let target_id = verify_and_parse_client_target(&window, &target)?;
    let st_preview = Arc::clone(&state);
    let plan = spawn_blocking_ipc(move || -> Result<_, AppError> {
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target_id)
            .map_err(|e| AppError::Config(e.message))?;
        st_preview
            .webquota
            .client_tx()
            .preview(
                &paths,
                crate::webquota::client_tx::ClientAction::Withdraw,
                None,
                None,
                confirm_conflicts.as_deref(),
                expected_snapshot_token.as_deref(),
            )
            .map_err(|e| AppError::Io(e.message))
    })
    .await?;
    let details = commit_client_plan_with_approval(
        app,
        Arc::clone(&state),
        plan,
        format!("撤回 {} 网页额度接入配置", target_id.folder_name()),
        format!(
            "将从 {} 安全撤回网页额度受管配置并还原至干净基准 H1，用户自建配置将保留。",
            target_id.folder_name()
        ),
    )
    .await?;
    let applied = matches!(
        details.result.state,
        crate::webquota::client_tx::CommitOutcomeState::Applied
            | crate::webquota::client_tx::CommitOutcomeState::Exact
            | crate::webquota::client_tx::CommitOutcomeState::Merged
    );
    Ok(crate::webquota::connect::WebQuotaRevertResult {
        applied,
        removed: details.removed,
        kept_user_count: details.kept_user_count,
        preserved_conflicts: details.preserved_conflicts,
        legacy_backup_only: details.legacy_backup_only,
        unchanged: !applied,
    })
}

pub async fn webquota_restore_legacy_backup(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    target: String,
) -> Result<bool, AppError> {
    let target_id = verify_and_parse_client_target(&window, &target)?;
    let st_preview = Arc::clone(&state);
    let plan = spawn_blocking_ipc(move || -> Result<_, AppError> {
        let paths = crate::webquota::client_tx::ClientTargetPaths::resolve_default(target_id)
            .map_err(|e| AppError::Config(e.message))?;
        st_preview
            .webquota
            .client_tx()
            .preview_restore_legacy_backup(&paths)
            .map_err(|e| AppError::Io(e.message))
    })
    .await?;
    if plan.preview.plan_id.is_none() {
        return Ok(false);
    }
    let details = commit_client_plan_with_approval(
        app,
        Arc::clone(&state),
        plan,
        format!("整份恢复 {} 旧版配置备份", target_id.folder_name()),
        format!(
            "将使用历史备份文件覆盖 {} 当前的 model-connections.json，请确认后执行。",
            target_id.folder_name()
        ),
    )
    .await?;
    Ok(matches!(
        details.result.state,
        crate::webquota::client_tx::CommitOutcomeState::Applied
            | crate::webquota::client_tx::CommitOutcomeState::Exact
            | crate::webquota::client_tx::CommitOutcomeState::Merged
    ))
}

pub fn wq_plan(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    instance: crate::webquota::metrics::InstanceRef,
    action: crate::webquota::metrics::WqAction,
    account_refs: Vec<String>,
    component_ref: Option<String>,
    preset_ref: Option<String>,
) -> Result<crate::webquota::client_tx::PreviewPlan, crate::webquota::client_tx::FusionError>
{
    crate::webquota::metrics::verify_dashboard_command_window(&window)?;
    let wq_cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .clone();
    let mode = state.webquota.effective_mode(&wq_cfg);
    let epoch = state.webquota.route_table().current_epoch();
    state.webquota.wq_planner().plan(
        &instance,
        mode,
        epoch,
        action,
        account_refs,
        component_ref,
        preset_ref,
    )
}

pub async fn wq_request_approval(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    plan_id: String,
) -> Result<String, crate::webquota::client_tx::FusionError> {
    crate::webquota::metrics::verify_dashboard_command_window(&window)?;
    let (req, binding, request_id) = state
        .webquota
        .wq_planner()
        .build_approval_binding(&plan_id)?;
    let sink = make_client_approval_sink(app, Arc::clone(&state));
    let decision = state
        .approval_gate
        .request_plan_approval(req, binding, Duration::from_secs(120), sink.as_ref())
        .await;
    match decision {
        crate::security::approval::ApprovalDecision::ApprovedOnce => Ok(request_id),
        crate::security::approval::ApprovalDecision::KillSwitched => {
            Err(crate::webquota::client_tx::ferr(
                crate::webquota::client_tx::FusionErrorCode::Denied,
                "已触发紧急断开，网页额度操作已取消",
                false,
                "release_kill_switch",
            ))
        }
        _ => Err(crate::webquota::client_tx::ferr(
            crate::webquota::client_tx::FusionErrorCode::Denied,
            "用户拒绝或未确认本次网页额度操作",
            false,
            "retry_after_confirm",
        )),
    }
}

pub async fn wq_apply(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    plan_id: String,
    request_id: String,
) -> Result<crate::webquota::client_tx::CommitResult, crate::webquota::client_tx::FusionError>
{
    crate::webquota::metrics::verify_dashboard_command_window(&window)?;
    let current_epoch = state.webquota.route_table().current_epoch();
    let plan = state.webquota.wq_planner().consume_and_take(
        &state.approval_gate,
        &plan_id,
        &request_id,
        current_epoch,
    )?;

    let wq_secrets = ensure_webquota_secrets_in_state(&state).map_err(|e| {
        crate::webquota::client_tx::ferr(
            crate::webquota::client_tx::FusionErrorCode::Unavailable,
            &e.to_string(),
            false,
            "retry_later",
        )
    })?;

    match plan.action {
        crate::webquota::metrics::WqAction::Start
        | crate::webquota::metrics::WqAction::Connect => {
            let wq_cfg = state
                .update_config(|cfg| {
                    cfg.webquota.enabled = true;
                    cfg.webquota.clone()
                })
                .map_err(|e| {
                    crate::webquota::client_tx::ferr(
                        crate::webquota::client_tx::FusionErrorCode::Unavailable,
                        &e.to_string(),
                        false,
                        "retry_later",
                    )
                })?;
            let (tunnel_url, cf_only) = current_webquota_tunnel_context(&state);
            state.webquota_remote.set_cloudflare_only(cf_only);
            let _ = state
                .webquota
                .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
                .await;
        }
        crate::webquota::metrics::WqAction::Stop
        | crate::webquota::metrics::WqAction::Disconnect => {
            let wq_cfg = state
                .update_config(|cfg| {
                    cfg.webquota.enabled = false;
                    cfg.webquota.clone()
                })
                .map_err(|e| {
                    crate::webquota::client_tx::ferr(
                        crate::webquota::client_tx::FusionErrorCode::Unavailable,
                        &e.to_string(),
                        false,
                        "retry_later",
                    )
                })?;
            let (tunnel_url, cf_only) = current_webquota_tunnel_context(&state);
            state.webquota_remote.set_cloudflare_only(cf_only);
            let _ = state.webquota.disable(&wq_cfg, tunnel_url.as_deref()).await;
        }
        crate::webquota::metrics::WqAction::Enable
        | crate::webquota::metrics::WqAction::Disable => {
            let enable_acc = matches!(plan.action, crate::webquota::metrics::WqAction::Enable);
            let wq_cfg = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .webquota
                .clone();
            if state.webquota.effective_mode(&wq_cfg)
                == crate::webquota::route::WebQuotaMode::Attached
            {
                return Err(crate::webquota::client_tx::ferr(
                    crate::webquota::client_tx::FusionErrorCode::Denied,
                    "外部连接模式不支持启停外部账号",
                    false,
                    "check_mode",
                ));
            }
            let mut succeeded_accounts = Vec::new();
            for acc in &plan.account_refs {
                if state
                    .webquota
                    .toggle_gateway_account(acc, enable_acc, &wq_secrets.admin_token)
                    .await?
                {
                    succeeded_accounts.push(acc.clone());
                }
            }
            if !succeeded_accounts.is_empty() {
                state
                    .try_update_config_if(|cfg| {
                        let mut dirty = false;
                        if enable_acc {
                            let before = cfg.webquota.disabled_accounts.len();
                            cfg.webquota
                                .disabled_accounts
                                .retain(|d| !succeeded_accounts.iter().any(|a| a == d));
                            dirty = cfg.webquota.disabled_accounts.len() != before;
                        } else {
                            for acc in &succeeded_accounts {
                                if !cfg.webquota.disabled_accounts.iter().any(|d| d == acc) {
                                    cfg.webquota.disabled_accounts.push(acc.clone());
                                    dirty = true;
                                }
                            }
                        }
                        Ok((dirty, ()))
                    })
                    .map_err(|e| {
                        crate::webquota::client_tx::ferr(
                            crate::webquota::client_tx::FusionErrorCode::Unavailable,
                            &e.to_string(),
                            false,
                            "retry_later",
                        )
                    })?;
            }
            state
                .webquota
                .refresh_metadata_if_due(&wq_secrets.local_key, &wq_secrets.admin_token)
                .await;
        }
        crate::webquota::metrics::WqAction::Mount
        | crate::webquota::metrics::WqAction::Configure => {
            if let Some(ref preset) = plan.preset_ref {
                if preset == "reuse_external" || preset == "managed_only" {
                    let reuse = preset == "reuse_external";
                    state
                        .update_config(|cfg| {
                            cfg.webquota.reuse_existing = reuse;
                        })
                        .map_err(|e| {
                            crate::webquota::client_tx::ferr(
                                crate::webquota::client_tx::FusionErrorCode::Unavailable,
                                &e.to_string(),
                                false,
                                "retry_later",
                            )
                        })?;
                }
            }
        }
    }

    Ok(crate::webquota::metrics::WqPlanCoordinator::ok_result(
        state.webquota.route_table().current_epoch(),
    ))
}

pub fn wq_snapshot(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    instance: crate::webquota::metrics::InstanceRef,
) -> Result<crate::webquota::metrics::WebQuotaSnapshot, crate::webquota::client_tx::FusionError>
{
    crate::webquota::metrics::verify_dashboard_command_window(&window)?;
    let wq_cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .clone();
    state
        .webquota
        .build_wq_snapshot(&wq_cfg, &instance.instance_id)
}

pub async fn wq_check(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance: crate::webquota::metrics::InstanceRef,
) -> Result<Vec<crate::webquota::health::WebQuotaCheckItem>, crate::webquota::client_tx::FusionError>
{
    crate::webquota::metrics::verify_dashboard_command_window(&window)?;
    spawn_blocking_ipc(move || {
        let wq_cfg = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .clone();
        let kill_switched = state.approval_gate.is_kill_switched();
        let permission_epoch_valid = state.approval_gate.permission_epoch() > 0;
        let host_healthy = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()) > 0;
        state.webquota.run_wq_health_check(
            &wq_cfg,
            &instance.instance_id,
            host_healthy,
            kill_switched,
            permission_epoch_valid,
        )
    })
    .await
}

pub async fn webquota_refresh_real_quota(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<Vec<crate::webquota::real_quota::AccountRealQuota>, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let panel_visible = window.is_visible().unwrap_or(true);
    let wq_secrets = ensure_webquota_secrets_in_state(&state)?;
    let wq_cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .clone();
    state
        .webquota
        .refresh_real_quota_if_allowed(&wq_cfg, &wq_secrets.admin_token, panel_visible)
        .await
        .map_err(AppError::State)
}
