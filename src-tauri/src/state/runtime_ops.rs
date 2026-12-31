use super::AppRuntimeState;
use crate::config::TunnelKind;
use crate::dto::{AppStateSnapshot, BallStatePayload, McpClientConnectedEvent, OAuthClientSummary};
use crate::mcp::server::start_mcp_http_server_with_runtimes;
use crate::tunnel::{
    cloudflare::CloudflareProvider,
    custom::{CustomProvider, CustomTunnelOptions, LocalNoneProvider},
    ngrok_native::{NgrokConfigOptions, NgrokNativeProvider},
    tailscale::TailscaleFunnelProvider,
    TunnelProvider, TunnelState,
};
use crate::AppError;
use std::sync::atomic::Ordering;
use std::sync::Arc;

impl AppRuntimeState {
    pub fn record_legal_mcp_connection(
        &self,
        ws_id: &str,
        folder_name: &str,
        tool: &str,
    ) -> McpClientConnectedEvent {
        let is_first = match self.try_update_config_if(|cfg| {
            let mut pol = cfg.policy_for_workspace(ws_id);
            let first = !pol.first_connected_announced;
            if first {
                pol.first_connected_announced = true;
                cfg.set_workspace_policy(ws_id, pol);
            }
            Ok((first, first))
        }) {
            Ok(first) => first,
            Err(err) => {
                self.log_vault.emit_log(
                    "WARN",
                    "config",
                    &format!("记录首次 MCP 连接状态保存失败: {}", err),
                );
                false
            }
        };
        let ev = McpClientConnectedEvent {
            workspace_id: ws_id.to_string(),
            workspace_name: folder_name.to_string(),
            tool: tool.to_string(),
            first_time: is_first,
            connected_at_ms: crate::infra::time::now_unix_ms(),
        };
        *self
            .last_mcp_connected
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(ev.clone());
        ev
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let active_ws = self.active_workspace();
        let ws_id = active_ws.workspace_id.clone();
        let ro = active_ws.read_only;
        let theme = cfg.normalized_theme();
        let ws_policy = cfg.policy_for_workspace(&ws_id);
        let port = *self.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let tunnel_state = self.tunnel_manager.state();
        let token = self.auth.mcp_token();
        let mcp_local_url = format!("http://127.0.0.1:{}/mcp/{}", port, token);
        let mcp_endpoint_url = tunnel_state
            .public_url()
            .map(|u| format!("{}/mcp/{}", u.trim_end_matches('/'), token))
            .unwrap_or_else(|| mcp_local_url.clone());

        let masked = if token.len() > 8 {
            format!("{}...{}", &token[..4], &token[token.len() - 4..])
        } else {
            "[REDACTED]".to_string()
        };

        let oauth_clients = self
            .auth
            .oauth()
            .list_clients()
            .into_iter()
            .map(|c| OAuthClientSummary {
                client_id: c.client_id,
                name: c.name,
                read_only: c.read_only,
                expires_at_unix: c.expires_at_unix,
            })
            .collect();

        let sec = self.secrets.lock().unwrap_or_else(|p| p.into_inner());
        let kill_switched = self.approval_gate.is_kill_switched();
        let last_mcp_connected = if kill_switched {
            None
        } else {
            self.last_mcp_connected
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .filter(|c| c.workspace_id == ws_id)
        };
        let cloud_connected = last_mcp_connected.is_some();
        let last_cloud_workspace_name = last_mcp_connected
            .as_ref()
            .map(|c| c.workspace_name.clone());
        let nc_port = self.native_control_port.load(Ordering::SeqCst);
        let has_gemini_tok = self.auth.has_gemini_token();
        let gemini_bridge = Some(crate::native_host::get_gemini_bridge_status(
            has_gemini_tok,
            has_gemini_tok.then(|| "sha256:••••".to_string()),
            tunnel_state
                .public_url()
                .filter(|_| has_gemini_tok)
                .map(|u| format!("{}/mcp/<gemini-token>", u.trim_end_matches('/'))),
            (nc_port > 0).then_some(nc_port),
        ));
        let has_pinky_tok = sec
            .pinky_agent_token
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty());
        let pinky_enabled = cfg.pinky_bridge_enabled;
        let pinky_remote_url = if pinky_enabled && has_pinky_tok {
            tunnel_state
                .public_url()
                .map(|u| format!("{}/pinky-mcp/{}", u.trim_end_matches('/'), token))
        } else {
            None
        };
        let cached_pinky = self
            .last_pinky_status
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let pinky = Some(crate::hub::pinky::PinkyStatus {
            installed: cached_pinky.as_ref().is_some_and(|s| s.installed),
            exe_path: cached_pinky.as_ref().and_then(|s| s.exe_path.clone()),
            running_http: cached_pinky.as_ref().is_some_and(|s| s.running_http),
            http_port: cached_pinky
                .as_ref()
                .map(|s| s.http_port)
                .unwrap_or(crate::hub::PINKY_DEFAULT_HTTP_PORT),
            has_token: has_pinky_tok,
            bridge_enabled: pinky_enabled,
            remote_mcp_url: pinky_remote_url,
        });
        let owner_notes_count = self.owner_notes.pending_count();
        let onboarding_profile = cfg.onboarding_profile.clone();
        let update_policy = cfg.update_policy;
        let ui_locale = cfg.ui_locale.clone();
        AppStateSnapshot {
            config: cfg,
            theme,
            auto_approve_readonly_cmds: ws_policy.auto_approve_readonly_cmds,
            auto_approve_normal_writes: ws_policy.auto_approve_normal_writes,
            active_workspace_id: ws_id.clone(),
            active_workspace_readonly: ro,
            workspace_trusted: self.approval_gate.is_workspace_trusted(&ws_id),
            workspace_full_auto: self.approval_gate.is_workspace_full_auto(&ws_id),
            mcp_local_url,
            mcp_endpoint_url,
            mcp_token_masked: masked,
            tunnel_state,
            active_tunnel_kind: self.tunnel_manager.active_kind(),
            kill_switched,
            active_jobs_count: self.jobs.active_job_count(&ws_id),
            pending_approvals_count: self.approval_gate.pending_count(),
            oauth_window_open: self.auth.oauth().is_window_open(),
            oauth_clients,
            recent_activities: self
                .log_vault
                .list_activities(&ws_id)
                .into_iter()
                .rev()
                .take(50)
                .collect(),
            is_portable: self.paths.as_ref().is_some_and(|p| p.is_portable),
            needs_reauth_notice: self.needs_reauth_notice,
            has_ngrok_token: sec
                .ngrok_authtoken
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_cf_token: sec
                .cloudflare_token
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_custom_token: sec
                .custom_token
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty()),
            running_in_temp: crate::diagnostics::detect_running_in_temp(),
            exe_dir: crate::diagnostics::current_exe_dir_string(),
            last_mcp_connected,
            cloud_connected,
            last_cloud_workspace_name,
            gemini_bridge,
            pinky,
            owner_notes_count,
            onboarding_profile,
            update_policy,
            ui_locale,
            build_edition: crate::updater::edition::CURRENT_EDITION.as_str().to_string(),
            feat_agent_rules: cfg!(feature = "agent-rules"),
            feat_multi_instance: cfg!(feature = "multi-instance"),
        }
    }

    pub fn ball_payload(&self, label: String) -> BallStatePayload {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let ws_id = self.active_workspace_id();
        let st = self.tunnel_manager.state();
        let latency_ms = match &st {
            TunnelState::Online { latency_ms, .. } => Some(*latency_ms),
            _ => None,
        };
        let rate_tok_per_min = self
            .token_stats
            .snapshot()
            .rate_tok_per_min
            .round()
            .max(0.0) as u64;
        BallStatePayload {
            tunnel_kind: cfg.tunnel_kind,
            tunnel_phase: st.phase_name().to_string(),
            has_working_job: self.jobs.active_job_count(&ws_id) > 0,
            has_pending_approval: self.approval_gate.pending_count() > 0,
            kill_switched: self.approval_gate.is_kill_switched(),
            label,
            skin: cfg.skin,
            edge_peek: cfg.stealth.edge_peek,
            latency_ms,
            rate_tok_per_min,
            workspace_trusted: self.approval_gate.is_workspace_trusted(&ws_id),
            workspace_full_auto: self.approval_gate.is_workspace_full_auto(&ws_id),
        }
    }

    pub fn enqueue_owner_note(
        &self,
        client_tag: Option<&str>,
        message: String,
        mode: Option<&str>,
    ) -> Result<crate::mcp::owner_notes::OwnerNoteItem, AppError> {
        if message.trim().is_empty() {
            return Err(AppError::Config("留言内容不能为空".into()));
        }
        let clean_tag = client_tag.map(str::trim).filter(|s| !s.is_empty());
        let mode_str = mode.unwrap_or("note");
        Ok(self.owner_notes.enqueue(clean_tag, message, mode_str, "owner"))
    }

    pub fn resolve_local_relay_endpoint(&self) -> Option<(u16, String)> {
        let local_key = self
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .webquota_local_key
            .clone()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner());
        #[cfg(feature = "private-ext")]
        let port = self.ext.webquota.current_relay_port(&cfg.webquota);
        #[cfg(not(feature = "private-ext"))]
        let port = if cfg.webquota.relay_port > 0 {
            cfg.webquota.relay_port
        } else {
            18084
        };
        if port == 0 {
            return None;
        }
        Some((port, local_key))
    }

    pub fn wire_delegate_relay_provider(&self) {
        let config = Arc::clone(&self.config);
        let secrets = Arc::clone(&self.secrets);
        #[cfg(feature = "private-ext")]
        let webquota = Arc::clone(&self.ext.webquota);
        self.mcp_service
            .set_relay_endpoint_provider(Arc::new(move || {
                let local_key = secrets
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .webquota_local_key
                    .clone()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())?;
                let cfg = config.read().unwrap_or_else(|p| p.into_inner());
                #[cfg(feature = "private-ext")]
                let port = webquota.current_relay_port(&cfg.webquota);
                #[cfg(not(feature = "private-ext"))]
                let port = if cfg.webquota.relay_port > 0 {
                    cfg.webquota.relay_port
                } else {
                    18084
                };
                if port == 0 {
                    return None;
                }
                Some((port, local_key))
            }));
    }

    pub async fn start_local_mcp_server(&self) -> Result<u16, AppError> {
        self.wire_delegate_relay_provider();
        let preferred = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .port;
        let http_extension = self
            .ext
            .build_mcp_http_extension(Arc::clone(&self.auth), Arc::clone(&self.mcp_service));
        let handle = start_mcp_http_server_with_runtimes(
            preferred,
            Arc::clone(&self.mcp_service),
            Arc::clone(&self.auth),
            15,
            Arc::clone(&self.pinky_proxy),
            http_extension,
        )
        .await?;
        let bound_port = handle.bound_addr.port();
        *self.mcp_port.write().unwrap_or_else(|p| p.into_inner()) = bound_port;
        *self.mcp_server.lock().await = Some(handle);
        self.log_vault.emit_log(
            "INFO",
            "mcp_server",
            &format!("MCP Streamable HTTP server bound on 127.0.0.1:{}", bound_port),
        );
        if preferred != 0 && bound_port != preferred {
            self.log_vault.emit_log(
                "WARN",
                "mcp_server",
                &format!(
                    "首选 MCP 端口 127.0.0.1:{} 已被占用，已顺延至 127.0.0.1:{}（如使用 Tailscale 443，请先释放原端口占用进程）",
                    preferred, bound_port
                ),
            );
        }
        Ok(bound_port)
    }

    pub(crate) fn build_tunnel_provider(&self, kind: TunnelKind) -> Box<dyn TunnelProvider> {
        let cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let sec = self
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let bin_dir = self
            .paths
            .as_ref()
            .map(|p| p.bin_dir.clone())
            .unwrap_or_else(|| std::env::temp_dir().join("axon-desktop-bin"));

        match kind {
            TunnelKind::Ngrok => Box::new(NgrokNativeProvider::new(
                sec.ngrok_authtoken.unwrap_or_default(),
                cfg.ngrok_domain,
                cfg.proxy_mode,
                NgrokConfigOptions::default(),
            )),
            TunnelKind::Cloudflare => Box::new(
                CloudflareProvider::new(
                    bin_dir,
                    if cfg.cf_named_tunnel {
                        sec.cloudflare_token
                    } else {
                        None
                    },
                    cfg.custom_tunnel_url,
                    cfg.proxy_mode,
                    Arc::clone(&self.driver),
                )
                .with_protocol(cfg.cloudflare_protocol)
                .with_log_vault(Arc::new(self.log_vault.clone())),
            ),
            TunnelKind::Tailscale => Box::new(TailscaleFunnelProvider::new()),
            TunnelKind::Custom => {
                let inferred_kind = cfg
                    .custom_tunnel_kind
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        if cfg.custom_tunnel_config.is_some() {
                            "frpc".into()
                        } else {
                            "url".into()
                        }
                    });
                Box::new(CustomProvider::new(
                    CustomTunnelOptions {
                        kind: inferred_kind,
                        public_url: cfg.custom_tunnel_url,
                        bin_path: cfg.custom_tunnel_bin,
                        server_addr: cfg.custom_tunnel_server,
                        config_path: cfg.custom_tunnel_config,
                        token: sec.custom_token,
                        bin_dir,
                    },
                    Arc::clone(&self.driver),
                ))
            }
            TunnelKind::None => Box::new(LocalNoneProvider),
        }
    }

    /// 合并三路实时输出速率（字/分）：
    /// - 智枢 MCP 自身调用速率（60 秒滚动窗口）
    /// - 网页额度中继速率（60 秒滚动窗口，仅 private-ext 启用）
    /// - 本机 AI 客户端日志看门狗实时脉冲速率（25 秒衰减）
    /// 采用 `(mcp + webquota).max(watchdog)` 防止本机客户端同时被网关与日志双计。
    pub fn combined_live_rate_tok_per_min(&self) -> u64 {
        let mcp_rate = self.token_stats.live_rate_tok_per_min();
        let wq_rate = self.ext.webquota_live_rate_tok_per_min();
        let wd_rate = self.task_watchdog.live_rate_tok_per_min();
        mcp_rate.saturating_add(wq_rate).max(wd_rate)
    }

    pub fn token_stats_snapshot_with_live_rate(&self) -> crate::token_stats::TokenStatsSnapshot {
        let mut snap = self.token_stats.snapshot();
        let mcp_rate = snap.rate_tok_per_min.round().max(0.0) as u64;
        let wq_rate = self.ext.webquota_live_rate_tok_per_min();
        let wd_rate = self.task_watchdog.live_rate_tok_per_min();
        snap.rate_tok_per_min = mcp_rate.saturating_add(wq_rate).max(wd_rate) as f64;
        snap
    }
}
