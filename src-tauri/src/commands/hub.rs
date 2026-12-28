use crate::config::TunnelKind;
use crate::events::emit_tunnel_lifecycle;
use crate::hub::proxy_gate::GateConsumer;
use crate::state::AppRuntimeState;
use crate::tray::start_tunnel_kind_async;
use crate::tunnel::{cloudflare::CloudflareProvider, TunnelState};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, State};

pub(crate) fn check_hub_service_action_gate(
    state: &AppRuntimeState,
    service_kind: &str,
    action: &str,
) -> Result<(), AppError> {
    if service_kind == "builtin_mcp"
        && matches!(
            action,
            "start_cloudflare" | "start_local" | "expose_serve" | "expose_funnel"
        )
    {
        state.ensure_cloud_connection_allowed()?;
    }
    Ok(())
}

pub(crate) async fn acquire_tunnel_gate(
    manager: &crate::hub::LanGatekeeperManager,
    profile: &crate::config::HubServiceProfile,
    port: u16,
    pin: Option<&str>,
) -> Result<Option<(crate::hub::GateInfo, bool)>, AppError> {
    if profile.kind == "local_http" {
        return manager.acquire_with_ownership(&profile.id, GateConsumer::Tunnel, port, pin).await.map(Some);
    }
    Ok(None)
}

pub(crate) async fn hub_one_click_connect_with_gate_and_connector<F>(
    prof: &crate::config::HubServiceProfile,
    custom_pin: Option<&str>,
    mcp_port: u16,
    prefer_public: bool,
    lan_gate: &crate::hub::LanGatekeeperManager,
    tailscale_connector: F,
) -> Result<crate::hub::HubOneClickConnectResult, AppError>
where
    F: FnOnce(&crate::config::HubServiceProfile, u16, u16, bool) -> crate::hub::HubOneClickConnectResult
        + Send
        + 'static,
{
    let effective_port = if prof.kind == "builtin_mcp" {
        mcp_port
    } else {
        prof.port
    };
    if prof.exposure == "none" {
        let local_url = (effective_port > 0).then(|| format!("http://127.0.0.1:{}", effective_port));
        return Ok(crate::hub::HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: format!(
                "「{}」仅限本机使用，不支持通过 Tailscale 对外暴露。",
                prof.name
            ),
            url: None,
            local_url,
            qr_svg: None,
            is_public: false,
        });
    }
    if effective_port == 0 {
        let prof_zero = prof.clone();
        return tokio::task::spawn_blocking(move || {
            crate::hub::one_click_connect_service_with_ports(&prof_zero, 0, 0, prefer_public)
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()));
    }

    // Check local_http port & auto-launch BEFORE starting lan_gate so the gate port never masks prof.port.
    if prof.kind == "local_http" {
        let prof_ready = prof.clone();
        let ready_res = tokio::task::spawn_blocking(move || {
            crate::hub::ensure_local_http_service_ready(&prof_ready, effective_port)
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        if let Err(early_res) = ready_res {
            return Ok(early_res);
        }
    }

    // Wrap unauthenticated local web apps (e.g. hark, cmdc-pak, Ollama) behind智枢 auth gatekeeper before exposing!
    let _operation = lan_gate.lock_tunnel(&prof.id).await;
    let gate = acquire_tunnel_gate(lan_gate, prof, effective_port, custom_pin).await?;
    let expose_port = gate.as_ref().map_or(effective_port, |(info, _)| info.gate_port);
    let prof_for_connect = prof.clone();
    let result = tokio::task::spawn_blocking(move || {
        tailscale_connector(&prof_for_connect, effective_port, expose_port, prefer_public)
    })
    .await.map_err(|e| AppError::Io(e.to_string()));
    if gate.as_ref().is_some_and(|(_, added)| *added) && !result.as_ref().is_ok_and(|res| res.ok) {
        lan_gate.release_gate(&prof.id, GateConsumer::Tunnel).await;
    }
    let mut res = result?;
    let gate_ticket = gate.map(|(info, _)| info.ticket);
    if let (Some(ticket), Some(u)) = (gate_ticket, res.url.as_mut()) {
        let sep = if u.contains('?') { "&" } else { "?" };
        *u = format!("{}{}ticket={}", u.trim_end_matches('/'), sep, ticket);
        res.qr_svg = crate::hub::generate_qr_svg(u).ok();
        res.message = format!("{}（已自动开启智枢访问口令保护）", res.message);
    }
    Ok(res)
}

pub async fn get_hub_snapshot(
    state: Arc<AppRuntimeState>,
    force: Option<bool>,
) -> Result<crate::hub::HubSnapshot, AppError> {
    if force.unwrap_or(false) {
        crate::hub::invalidate_hub_env_cache();
    }
    let mut profiles = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        cfg.hub_services.clone()
    };
    let remote_tools = state.remote_config.tools_snapshot();
    crate::hub::services::apply_remote_tools_metadata(&mut profiles, &remote_tools);
    let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let mcp_token = state.auth.mcp_token().to_string();
    // A candidate address may still fail its first health check.
    let active_mcp_public_url = match state.tunnel_manager.state() {
        TunnelState::Online { public_url, .. } => Some(public_url),
        _ => None,
    };
    let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
    let active_gates = state.lan_gate.list_gates().await;
    let snap = tokio::task::spawn_blocking(move || {
        crate::hub::inspect_hub_snapshot_with_gates(
            &profiles,
            mcp_port,
            &mcp_token,
            active_mcp_public_url,
            bin_dir.as_deref(),
            active_gates,
        )
    })
    .await
    .map_err(|e| AppError::Io(e.to_string()))?;
    Ok(snap)
}

pub fn save_hub_services(
    state: State<'_, Arc<AppRuntimeState>>,
    services: Vec<crate::config::HubServiceProfile>,
) -> Result<Vec<crate::config::HubServiceProfile>, AppError> {
    let mut clean = Vec::new();
    for mut s in services.into_iter().take(12) {
        s.id = s.id.trim().to_string();
        s.name = s.name.trim().to_string();
        if s.id.is_empty() || s.name.is_empty() {
            continue;
        }
        if !matches!(s.kind.as_str(), "builtin_mcp" | "local_http" | "cli_tool") {
            s.kind = "local_http".to_string();
        }
        if !matches!(s.exposure.as_str(), "serve" | "funnel" | "none") {
            s.exposure = "serve".to_string();
        }
        s.guide_url = s
            .guide_url
            .as_deref()
            .and_then(crate::remote_config::sanitize_https_url);
        clean.push(s);
    }
    if !clean.iter().any(|s| s.kind == "builtin_mcp") {
        if let Some(muse) = crate::config::default_hub_services()
            .into_iter()
            .find(|s| s.kind == "builtin_mcp")
        {
            clean.insert(0, muse);
        }
    }
    state.update_config(|cfg| {
        crate::config::model::sync_hub_removed_builtin_ids(
            &cfg.hub_services,
            &clean,
            &mut cfg.hub_removed_builtin_ids,
        );
        cfg.hub_services = clean.clone();
    })?;
    crate::hub::invalidate_hub_env_cache();
    Ok(clean)
}

pub async fn hub_service_action(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    service_id: String,
    action: String,
) -> Result<crate::hub::HubActionResult, AppError> {
    let sid = service_id.trim().to_string();
    let act = action.trim().to_string();
    let prof = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        cfg.hub_services.iter().find(|p| p.id == sid).cloned()
    }
    .ok_or_else(|| AppError::Config(format!("未找到服务配置：{}", sid)))?;

    let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let is_builtin_mcp = prof.kind == "builtin_mcp";
    let effective_port = if is_builtin_mcp {
        mcp_port
    } else {
        prof.port
    };

    match act.as_str() {
        "start_cloudflare" => {
            if prof.kind != "builtin_mcp" {
                return Err(AppError::Config("仅云电脑连接支持切换免费备用线路".into()));
            }
            check_hub_service_action_gate(&state, &prof.kind, &act)?;
            state.update_config(|cfg| {
                cfg.tunnel_kind = TunnelKind::Cloudflare;
                cfg.last_active_tunnel_kind = Some(TunnelKind::Cloudflare);
            })?;
            start_tunnel_kind_async(app, Arc::clone(&state), TunnelKind::Cloudflare);
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "正在打开免注册线路，约 5~10 秒就绪…".to_string(),
                url: None,
                detail: None,
            })
        }
        "start_local" => {
            if prof.kind == "builtin_mcp" {
                check_hub_service_action_gate(&state, &prof.kind, &act)?;
                let ts = tokio::task::spawn_blocking(crate::hub::inspect_tailscale_env)
                    .await
                    .map_err(|e| AppError::Io(e.to_string()))?;
                let chosen = state.update_config(|cfg| {
                    let k = if ts.installed && ts.logged_in {
                        TunnelKind::Tailscale
                    } else if matches!(cfg.tunnel_kind, TunnelKind::None | TunnelKind::Tailscale) {
                        TunnelKind::Cloudflare
                    } else {
                        cfg.tunnel_kind
                    };
                    cfg.tunnel_kind = k;
                    cfg.last_active_tunnel_kind = Some(k);
                    k
                })?;
                start_tunnel_kind_async(app, Arc::clone(&state), chosen);
                let label = match chosen {
                    TunnelKind::Tailscale => "Tailscale 稳定线路",
                    TunnelKind::Cloudflare => "免注册备用线路",
                    TunnelKind::Ngrok => "固定域名线路",
                    TunnelKind::Custom => "自定义线路",
                    TunnelKind::None => "本机直连",
                };
                return Ok(crate::hub::HubActionResult {
                    ok: true,
                    message: format!("正在用「{}」连接云电脑…", label),
                    url: None,
                    detail: None,
                });
            }
            tokio::task::spawn_blocking(move || crate::hub::start_local_service(&prof))
                .await
                .map_err(|e| AppError::Io(e.to_string()))?
        }
        "expose_serve" | "expose_funnel" => {
            if prof.exposure == "none" {
                return Err(AppError::Config(format!(
                    "「{}」仅限本机使用（exposure=none），不支持通过 Tailscale 对外暴露。",
                    prof.name
                )));
            }
            let mode = if act == "expose_funnel" {
                "funnel"
            } else {
                "serve"
            };
            let is_builtin_mcp = prof.kind == "builtin_mcp";
            if is_builtin_mcp {
                check_hub_service_action_gate(&state, &prof.kind, &act)?;
            }
            if is_builtin_mcp && mode == "funnel" {
                state.update_config(|cfg| {
                    cfg.tunnel_kind = TunnelKind::Tailscale;
                    cfg.last_active_tunnel_kind = Some(TunnelKind::Tailscale);
                })?;
            }
            let id = prof.id.clone();
            let _operation = state.lan_gate.lock_tunnel(&id).await;
            let pin = state.config.read().unwrap_or_else(|p| p.into_inner()).lan_gate_pin.clone();
            let gate = acquire_tunnel_gate(&state.lan_gate, &prof, effective_port, pin.as_deref()).await?;
            let expose_port = gate.as_ref().map_or(effective_port, |(info, _)| info.gate_port);
            let result = tokio::task::spawn_blocking(move || {
                crate::hub::expose_service_tailscale(&prof, expose_port, mode)
            })
            .await
            .map_err(|e| AppError::Io(e.to_string())).and_then(|res| res);
            if gate.is_some_and(|(_, added)| added) && !result.as_ref().is_ok_and(|res| res.ok) {
                state.lan_gate.release_gate(&id, GateConsumer::Tunnel).await;
            }
            let res = result?;
            if is_builtin_mcp && res.ok {
                state.auth.set_allowed_tunnel_host(res.url.as_deref());
                state.pinky_proxy.set_allowed_tunnel_host(res.url.as_deref());
                crate::ext::set_webquota_cloudflare_only(&state, false);
            }
            Ok(res)
        }
        "unexpose" => {
            let is_builtin_mcp = prof.kind == "builtin_mcp";
            if is_builtin_mcp {
                let app_cb = app.clone();
                let state_cb = Arc::clone(&state);
                let cb = Arc::new(move |ts: &TunnelState| {
                    emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
                });
                let _ = state.tunnel_manager.stop(Some(cb)).await;
            }
            let prof_id = prof.id.clone();
            let _operation = state.lan_gate.lock_tunnel(&prof_id).await;
            let gate_port = state.lan_gate.get_gate_port(&prof_id).await;
            let res = tokio::task::spawn_blocking(move || {
                crate::hub::unexpose_service_tailscale_with_gate(
                    &prof,
                    effective_port,
                    gate_port,
                )
            })
            .await
            .map_err(|e| AppError::Io(e.to_string()))??;
            if res.ok && !is_builtin_mcp {
                state.lan_gate.release_gate(&prof_id, GateConsumer::Tunnel).await;
            }
            if is_builtin_mcp && res.ok {
                state.auth.set_allowed_tunnel_host(None);
                state.pinky_proxy.set_allowed_tunnel_host(None);
                crate::ext::set_webquota_cloudflare_only(&state, false);
                state.update_config(|cfg| {
                    cfg.last_active_tunnel_kind = None;
                })?;
            }
            Ok(res)
        }
        other => {
            if !crate::ext::is_private_hub_action(other) {
                return Err(AppError::Config(format!("不支持的服务操作：{}", act)));
            }
            let action_owned = other.to_string();
            let ws_dir = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .active_workspace
                .clone();
            let handled = tokio::task::spawn_blocking(move || {
                crate::ext::try_run_private_hub_service_action(&action_owned, ws_dir.as_deref())
            })
            .await
            .map_err(|e| AppError::Io(e.to_string()))?;
            if let Some(res) = handled {
                return res;
            }
            Err(AppError::Config(format!("不支持的服务操作：{}", act)))
        }
    }
}

pub async fn hub_helper_action(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    action: String,
) -> Result<crate::hub::HubActionResult, AppError> {
    let act = action.trim().to_string();
    use tauri_plugin_opener::OpenerExt;
    match act.as_str() {
        "tailscale_open_download" => {
            let _ = app
                .opener()
                .open_url("https://tailscale.com/download/windows", None::<&str>);
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "已打开 Tailscale 官方下载页，装完登录回来点「重新体检」即可。".to_string(),
                url: None,
                detail: None,
            })
        }
        "tailscale_admin_dns" => {
            let _ = app
                .opener()
                .open_url("https://login.tailscale.com/admin/dns", None::<&str>);
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "已打开 Tailscale DNS 页，请打开 MagicDNS 与 HTTPS Certificates。".to_string(),
                url: None,
                detail: None,
            })
        }
        "tailscale_admin_acls" => {
            let _ = app
                .opener()
                .open_url("https://login.tailscale.com/admin/acls", None::<&str>);
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "已打开 Tailscale 权限后台，可在此为本机开启 Funnel 公网权限。".to_string(),
                url: None,
                detail: None,
            })
        }
        "adb_open_download" => {
            let _ = app.opener().open_url(
                "https://developer.android.com/tools/releases/platform-tools",
                None::<&str>,
            );
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "已打开 Google 官方 Android Platform-Tools 页面。".to_string(),
                url: None,
                detail: None,
            })
        }
        "scrcpy_open_download" => {
            let _ = app.opener().open_url(
                "https://github.com/Genymobile/scrcpy/releases/latest",
                None::<&str>,
            );
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "已打开开源手机投屏工具 scrcpy 官方发布页。".to_string(),
                url: None,
                detail: None,
            })
        }
        "tailscale_winget" | "tailscale_launch_gui" => {
            tokio::task::spawn_blocking(move || crate::hub::launch_tailscale_gui_or_install(&act))
                .await
                .map_err(|e| AppError::Io(e.to_string()))?
        }
        "adb_download" => {
            let bin_dir = state
                .paths
                .as_ref()
                .map(|p| p.bin_dir.clone())
                .ok_or_else(|| AppError::Config("未找到数据目录".into()))?;
            let proxy_mode = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .proxy_mode
                .clone();
            crate::hub::download_official_adb(&bin_dir, &proxy_mode).await
        }
        "cloudflared_download" => {
            let bin_dir = state
                .paths
                .as_ref()
                .map(|p| p.bin_dir.clone())
                .ok_or_else(|| AppError::Config("未找到数据目录".into()))?;
            let proxy_mode = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .proxy_mode
                .clone();
            let provider = CloudflareProvider::new(
                bin_dir,
                None,
                None,
                proxy_mode,
                Arc::clone(&state.driver),
            );
            let path = provider.ensure_binary().await?;
            Ok(crate::hub::HubActionResult {
                ok: true,
                message: "免注册备用线路组件已按需装好！".to_string(),
                url: None,
                detail: Some(path.display().to_string()),
            })
        }
        _ => Err(AppError::Config(format!("未知辅助动作：{}", act))),
    }
}

pub async fn hub_adb_connect(
    state: Arc<AppRuntimeState>,
    addr: String,
    pair_code: Option<String>,
) -> Result<crate::hub::HubActionResult, AppError> {
    let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
    tokio::task::spawn_blocking(move || {
        crate::hub::adb_connect_wireless(bin_dir.as_deref(), &addr, pair_code.as_deref())
    })
    .await
    .map_err(|e| AppError::Io(e.to_string()))?
}

pub async fn hub_adb_usb_to_wireless(
    state: Arc<AppRuntimeState>,
) -> Result<crate::hub::HubActionResult, AppError> {
    let bin_dir = state.paths.as_ref().map(|p| p.bin_dir.clone());
    tokio::task::spawn_blocking(move || crate::hub::usb_to_wireless_adb(bin_dir.as_deref()))
        .await
        .map_err(|e| AppError::Io(e.to_string()))?
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanGateQrResult {
    pub info: crate::hub::GateInfo,
    pub primary_url: String,
    pub qr_svg: Option<String>,
}

pub async fn hub_start_lan_gate(
    state: Arc<AppRuntimeState>,
    service_id: String,
) -> Result<LanGateQrResult, AppError> {
    let sid = service_id.trim().to_string();
    let (prof, custom_pin, mcp_port) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        let found = cfg
            .hub_services
            .iter()
            .find(|p| p.id == sid)
            .cloned()
            .ok_or_else(|| AppError::Config(format!("未找到软件配置：{}", sid)))?;
        (
            found,
            cfg.lan_gate_pin.clone(),
            *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()),
        )
    };
    let target_port = if prof.kind == "builtin_mcp" {
        mcp_port
    } else {
        prof.port
    };
    if target_port == 0 {
        return Err(AppError::Config("该软件未配置端口，无法生成手机扫码访问地址".into()));
    }
    if prof.kind == "local_http" && !crate::hub::is_local_port_open(target_port) {
        let p_clone = prof.clone();
        let _ = tokio::task::spawn_blocking(move || crate::hub::start_local_service(&p_clone)).await;
    }
    let info = state
        .lan_gate
        .acquire_gate(&prof.id, GateConsumer::Lan, target_port, custom_pin.as_deref())
        .await?;
    let primary_url = info
        .lan_urls
        .first()
        .cloned()
        .unwrap_or_else(|| format!("{}/?ticket={}", info.local_gate_url, info.ticket));
    let qr_svg = crate::hub::generate_qr_svg(&primary_url).ok();
    Ok(LanGateQrResult {
        info,
        primary_url,
        qr_svg,
    })
}

pub async fn hub_stop_lan_gate(
    state: Arc<AppRuntimeState>,
    service_id: String,
) -> Result<(), AppError> {
    state.lan_gate.release_gate(service_id.trim(), GateConsumer::Lan).await;
    Ok(())
}

pub async fn hub_probe_url(
    state: Arc<AppRuntimeState>,
    url: String,
) -> Result<crate::hub::HubProbeResult, AppError> {
    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    Ok(crate::hub::probe_hub_url(&url, &proxy_mode).await)
}

pub fn generate_qr_svg_cmd(content: String) -> Result<String, AppError> {
    crate::hub::generate_qr_svg(&content)
}

pub async fn hub_one_click_connect(
    state: Arc<AppRuntimeState>,
    service_id: String,
    prefer_public: Option<bool>,
) -> Result<crate::hub::HubOneClickConnectResult, AppError> {
    let sid = service_id.trim().to_string();
    let pub_flag = prefer_public.unwrap_or(false);
    let (prof, custom_pin, mcp_port) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        let found = cfg
            .hub_services
            .iter()
            .find(|p| p.id == sid)
            .cloned()
            .ok_or_else(|| AppError::Config(format!("未找到软件配置：{}", sid)))?;
        (
            found,
            cfg.lan_gate_pin.clone(),
            *state.mcp_port.read().unwrap_or_else(|p| p.into_inner()),
        )
    };
    let is_builtin_mcp = prof.kind == "builtin_mcp";
    if is_builtin_mcp {
        state.ensure_cloud_connection_allowed()?;
    }
    let res = hub_one_click_connect_with_gate_and_connector(
        &prof,
        custom_pin.as_deref(),
        mcp_port,
        pub_flag,
        &state.lan_gate,
        crate::hub::connect_service_tailscale_stage,
    )
    .await?;
    if is_builtin_mcp && res.ok {
        state.auth.set_allowed_tunnel_host(res.url.as_deref());
        state.pinky_proxy.set_allowed_tunnel_host(res.url.as_deref());
        crate::ext::set_webquota_cloudflare_only(&state, false);
    }
    Ok(res)
}

pub async fn get_pinky_status(
    state: Arc<AppRuntimeState>,
) -> Result<crate::hub::PinkyStatus, AppError> {
    let has_token = state
        .secrets
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .pinky_agent_token
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty());
    let bridge_enabled = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .pinky_bridge_enabled;
    let public_url = state
        .tunnel_manager
        .state()
        .public_url()
        .map(str::to_string);
    let mcp_token = state.mcp_token();
    let status = tokio::task::spawn_blocking(move || {
        crate::hub::pinky::inspect_pinky_status(
            has_token,
            bridge_enabled,
            public_url.as_deref(),
            &mcp_token,
        )
    })
    .await
    .map_err(|e| AppError::Io(e.to_string()))?;
    *state
        .last_pinky_status
        .write()
        .unwrap_or_else(|p| p.into_inner()) = Some(status.clone());
    Ok(status)
}

pub async fn set_pinky_bridge_enabled(
    state: Arc<AppRuntimeState>,
    enabled: bool,
) -> Result<crate::hub::PinkyStatus, AppError> {
    state.update_config(|cfg| {
        cfg.pinky_bridge_enabled = enabled;
    })?;
    state.pinky_proxy.set_enabled(enabled);
    get_pinky_status(state).await
}

pub async fn save_pinky_agent_token(
    state: Arc<AppRuntimeState>,
    token: String,
) -> Result<crate::hub::PinkyStatus, AppError> {
    let cleaned = {
        let t = token.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    };
    {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        sec.pinky_agent_token = cleaned.clone();
    }
    state.pinky_proxy.set_agent_token(cleaned);
    state.persist_secrets()?;
    get_pinky_status(state).await
}

pub async fn launch_pinky_app() -> Result<crate::hub::HubActionResult, AppError> {
    tokio::task::spawn_blocking(crate::hub::pinky::launch_pinky_app)
        .await
        .map_err(|e| AppError::Io(e.to_string()))?
}
