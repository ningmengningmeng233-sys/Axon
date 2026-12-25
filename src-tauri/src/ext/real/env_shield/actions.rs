use super::config_gen::{ensure_no_active_tun_conflict, ChannelListenerSpec};
use super::dto::{EnvShieldSnapshotDto, SaveNodeChainReq};
use super::mihomo_bin;
use super::net_iface::{enumerate_host_network_interfaces, select_physical_outbound_iface};
use super::persist::persist_topology;
use super::slots::{
    load_or_create_shield_master_key, reset_cli_state_preserving_user_assets,
    restore_cli_backup_snapshot, SlotPlatform,
};
use super::subscription::{
    fetch_subscription_text, looks_like_remote_subscription_url, parse_subscription_nodes,
};
use super::watchdog::ChannelGuardState;
use super::EnvShieldManager;
use crate::AppError;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const EXIT_PROBE_URL_PRIMARY: &str = "https://www.cloudflare.com/cdn-cgi/trace";

impl EnvShieldManager {
    pub(super) async fn launch_and_verify_channels(
        &self,
        preferred_physical_iface: Option<&str>,
        enable_tun: bool,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
        download_proxy_url: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let (nodes, secrets, slots_snapshot) = {
            let st = self
                .state
                .read()
                .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
            let sec = self
                .node_secrets
                .read()
                .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;
            (st.nodes.clone(), sec.clone(), st.slots.clone())
        };

        let listeners: Vec<ChannelListenerSpec> = slots_snapshot
            .iter()
            .map(|s| ChannelListenerSpec {
                channel_id: s.slot_id.clone(),
                local_port: s.dedicated_port,
                bound_node_id: s.bound_node_id.clone(),
                force_reject: false,
            })
            .collect();

        if !listeners.iter().any(|l| l.bound_node_id.is_some()) {
            self.watchdog.stop().await;
            return Err(AppError::Config(
                "请先给至少一个账号槽位选择节点后再启动通道".into(),
            ));
        }

        let ifaces = enumerate_host_network_interfaces();
        let active_names: Vec<String> = ifaces
            .iter()
            .filter(|(_, up, _)| *up)
            .map(|(n, _, _)| n.clone())
            .collect();
        ensure_no_active_tun_conflict(enable_tun, &active_names)?;
        let physical_iface = select_physical_outbound_iface(&ifaces, preferred_physical_iface)?;

        let effective_data_dir = data_dir
            .map(Path::to_path_buf)
            .or_else(|| self.shield_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.shield_dir.clone());
        let mihomo_path = mihomo_bin::ensure_mihomo_binary_in(
            exe_dir,
            &effective_data_dir,
            download_proxy_url,
        )
        .await?;

        let runtime_dir = self.shield_dir.join("runtime");
        let ctrl_port = self
            .watchdog
            .start_supervised_mihomo(
                &mihomo_path,
                &runtime_dir,
                &physical_iface,
                enable_tun,
                nodes.clone(),
                secrets,
                listeners,
            )
            .await?;

        // Wait up to 2s for mihomo's loopback controller port to accept TCP connections
        for _ in 0..25 {
            if tokio::net::TcpStream::connect(("127.0.0.1", ctrl_port))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }

        // Concurrently run 4-second Fail-Closed exit verification across bound slots
        let verify_futs = slots_snapshot.iter().filter_map(|slot| {
            let bound_id = slot.bound_node_id.as_ref()?;
            let bound_node = nodes.iter().find(|n| &n.id == bound_id);
            let expected_country = bound_node.and_then(|n| n.expected_country.clone());
            let lock_exit_ip = bound_node.map(|n| n.is_residential).unwrap_or(false);
            let wd = Arc::clone(&self.watchdog);
            let slot_id = slot.slot_id.clone();
            let local_port = slot.dedicated_port;
            Some(async move {
                let _ = wd
                    .verify_before_open_with_lock(
                        &slot_id,
                        local_port,
                        lock_exit_ip,
                        None,
                        expected_country.as_deref(),
                        EXIT_PROBE_URL_PRIMARY,
                    )
                    .await;
            })
        });
        futures_util::future::join_all(verify_futs).await;

        let snap = self.snapshot(preferred_physical_iface);
        if snap.protected_channels > 0 {
            self.watchdog
                .start_drift_monitor(
                    Duration::from_secs(45),
                    EXIT_PROBE_URL_PRIMARY.to_string(),
                )
                .await;
        }
        Ok(snap)
    }

    fn resolve_cli_home_for_slot(
        &self,
        slot_id: &str,
        platform: SlotPlatform,
    ) -> Result<PathBuf, AppError> {
        let sub = match platform {
            SlotPlatform::Claude => "claude",
            SlotPlatform::Codex => "codex",
            SlotPlatform::GeminiCli => "gemini",
            SlotPlatform::GeminiWeb => {
                return Err(AppError::Config(
                    "Gemini 网页额度槽位无本地 CLI 登录态，已拒绝执行 CLI 重置/恢复以防误伤 ~/.gemini 配置"
                        .into(),
                ));
            }
        };
        // R2-2: Always target the slot's isolated capsule CLI directory (matches launch_capsule_terminal),
        // NEVER touch the user's global ~/.claude, ~/.codex, or ~/.gemini directory.
        Ok(self.shield_dir.join("cli_homes").join(slot_id).join(sub))
    }

    /// Full serialized async entrypoint for `env_shield_save_node_or_chain`.
    pub async fn apply_action(
        &self,
        req: SaveNodeChainReq,
        preferred_physical_iface: Option<&str>,
        enable_tun: bool,
        exe_dir: Option<&Path>,
        data_dir: Option<&Path>,
        download_proxy_url: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let _action_guard = self.action_lock.lock().await;
        let action = req
            .action
            .as_deref()
            .unwrap_or("bind_chain")
            .trim()
            .to_string();

        match action.as_str() {
            "add_static_node" => self.save_node_or_chain(req, preferred_physical_iface),

            "stop_channels" => {
                self.watchdog.stop().await;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.enabled = false;
                    persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "delete_node" => {
                let target_id = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请先选择要删除的节点".into()))?
                    .to_string();
                let has_any_bound = self.delete_node_state(&target_id)?;
                let mihomo_running = self.watchdog.has_active_process().await
                    || self
                        .watchdog
                        .all_channel_states()
                        .values()
                        .any(|s| !matches!(s, ChannelGuardState::Stopped));
                if mihomo_running {
                    if !has_any_bound {
                        self.watchdog.stop().await;
                    } else if self.watchdog.has_active_process().await {
                        return self
                            .launch_and_verify_channels(
                                preferred_physical_iface,
                                enable_tun,
                                exe_dir,
                                data_dir,
                                download_proxy_url,
                            )
                            .await;
                    } else {
                        self.watchdog.stop().await;
                    }
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "unfreeze_slot" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要解除冻结的账号槽位".into()))?;
                self.unfreeze_slot_state(sid)?;
                Ok(self.snapshot(preferred_physical_iface))
            }

            "reset_cli_preserve_assets" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要安全重置登录态的账号槽位".into()))?;
                let platform = {
                    let st = self
                        .state
                        .read()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.slots
                        .iter()
                        .find(|s| s.slot_id == sid)
                        .map(|s| s.platform)
                        .ok_or_else(|| AppError::Config(format!("未找到账号槽位：{}", sid)))?
                };
                let cli_dir = self.resolve_cli_home_for_slot(sid, platform)?;
                if !cli_dir.is_dir() {
                    return Err(AppError::Config(
                        "该槽位的专属终端隔离目录尚未登录初始化，无需重置（不会改动电脑全局登录配置）"
                            .into(),
                    ));
                }
                let master_key =
                    load_or_create_shield_master_key(&self.shield_dir).map_err(AppError::Io)?;
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup_path = self
                    .shield_dir
                    .join("backups")
                    .join(format!("cli_reset_{}_{}.lhsnap", sid, ts));
                reset_cli_state_preserving_user_assets(&cli_dir, &backup_path, &master_key)
                    .map_err(AppError::Io)?;
                {
                    let mut st = self
                        .state
                        .write()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) {
                        slot.active_alert = None;
                        slot.expected_account_fingerprint = None;
                    }
                    persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "restore_cli_backup" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请指定要恢复登录备份的账号槽位".into()))?;
                let platform = {
                    let st = self
                        .state
                        .read()
                        .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
                    st.slots
                        .iter()
                        .find(|s| s.slot_id == sid)
                        .map(|s| s.platform)
                        .ok_or_else(|| AppError::Config(format!("未找到账号槽位：{}", sid)))?
                };
                let cli_dir = self.resolve_cli_home_for_slot(sid, platform)?;
                let backups_dir = self.shield_dir.join("backups");
                let prefix = format!("cli_reset_{}_", sid);
                let mut candidates: Vec<PathBuf> = std::fs::read_dir(&backups_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".lhsnap"))
                    })
                    .collect();
                candidates.sort();
                let Some(latest_backup) = candidates.pop() else {
                    return Err(AppError::Config(
                        "未找到该槽位的可恢复加密备份快照".into(),
                    ));
                };
                let master_key =
                    load_or_create_shield_master_key(&self.shield_dir).map_err(AppError::Io)?;
                restore_cli_backup_snapshot(&cli_dir, &latest_backup, &master_key)
                    .map_err(AppError::Io)?;
                Ok(self.snapshot(preferred_physical_iface))
            }

            "import_subscription" => {
                let raw_input = req
                    .subscription_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请先粘贴订阅链接或代理节点链接".into()))?
                    .to_string();

                let (raw_body, url_to_seal) = if looks_like_remote_subscription_url(&raw_input) {
                    let body = fetch_subscription_text(&raw_input, download_proxy_url).await?;
                    (body, Some(raw_input))
                } else {
                    (raw_input, None)
                };

                let existing_names: HashSet<String> = self
                    .state
                    .read()
                    .map(|g| g.nodes.iter().map(|n| n.name.clone()).collect())
                    .unwrap_or_default();
                let parsed = parse_subscription_nodes(&raw_body, &existing_names);
                self.import_parsed_nodes(
                    parsed,
                    url_to_seal.as_deref(),
                    preferred_physical_iface,
                )
            }

            "bind_slot_node" => {
                let sid = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请选择要绑定节点的账号槽位".into()))?
                    .to_string();
                let node_id = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                self.bind_slot_node_state(&sid, node_id)?;
                let was_running = self.watchdog.has_active_process().await
                    || self
                        .watchdog
                        .all_channel_states()
                        .values()
                        .any(|s| !matches!(s, ChannelGuardState::Stopped));
                if was_running {
                    let has_bound = self
                        .state
                        .read()
                        .map(|st| st.slots.iter().any(|s| s.bound_node_id.is_some()))
                        .unwrap_or(false);
                    if !has_bound {
                        self.watchdog.stop().await;
                        return Ok(self.snapshot(preferred_physical_iface));
                    }
                    return self
                        .launch_and_verify_channels(
                            preferred_physical_iface,
                            enable_tun,
                            exe_dir,
                            data_dir,
                            download_proxy_url,
                        )
                        .await;
                }
                Ok(self.snapshot(preferred_physical_iface))
            }

            "bind_chain" => {
                let snap = self.save_node_or_chain(req, preferred_physical_iface)?;
                // Only hot-restart mihomo if channels are already running; NEVER overwrite slot bindings!
                if self.watchdog.has_active_process().await {
                    return self
                        .launch_and_verify_channels(
                            preferred_physical_iface,
                            enable_tun,
                            exe_dir,
                            data_dir,
                            download_proxy_url,
                        )
                        .await;
                }
                Ok(snap)
            }

            "start_channels" => {
                self.prepare_start_channels_state(&req)?;
                self.launch_and_verify_channels(
                    preferred_physical_iface,
                    enable_tun,
                    exe_dir,
                    data_dir,
                    download_proxy_url,
                )
                .await
            }

            other => Err(AppError::Config(format!(
                "不支持的环境防护操作类型：{}",
                other
            ))),
        }
    }
}
