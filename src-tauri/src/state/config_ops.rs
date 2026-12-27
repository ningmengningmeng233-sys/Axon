use super::{ActiveWorkspace, AppRuntimeState, CONFIG_PERSIST_LOCK};
use crate::config::{compute_workspace_id, AppConfig};
use crate::dto::WorkspaceRulesPayload;
use crate::security::path_guard::PathGuard;
use crate::security::workspace_store::{build_guard, sync_extra_workspaces_full_auto};
use crate::AppError;
use std::path::PathBuf;
use std::sync::Arc;

impl AppRuntimeState {
    pub(crate) fn change_extra(&self, path: PathBuf, add: bool) -> Result<(), AppError> {
        let _change = self.lock_workspace_change();
        let current_ws = self.active_workspace();
        let active_ws = current_ws.workspace_id.clone();
        let active_ro = current_ws.read_only;
        let current_root = current_ws.path_guard.canonical_root().to_path_buf();
        let active_full_auto_gate = self.approval_gate.is_workspace_full_auto(&active_ws);
        let (guard, policies) = self.try_update_config(|next| {
            if add {
                if !path.is_absolute() {
                    return Err(AppError::Security("请选择本机项目目录".into()));
                }
                let canonical = PathGuard::new(&path)?.canonical_root().to_owned();
                let extra_ws_id = compute_workspace_id(&canonical);
                next.extra_workspaces.push(canonical);
                let active_pol = next.policy_for_workspace(&active_ws);
                let active_full_auto = (active_pol.full_auto || active_full_auto_gate)
                    && !active_pol.read_only
                    && !active_ro;
                if active_full_auto {
                    if !active_pol.full_auto || !active_pol.trusted_auto_approve {
                        let mut p = active_pol;
                        p.full_auto = true;
                        p.trusted_auto_approve = true;
                        next.set_workspace_policy(&active_ws, p);
                    }
                    let mut extra_pol = next.policy_for_workspace(&extra_ws_id);
                    if !extra_pol.read_only {
                        extra_pol.full_auto = true;
                        extra_pol.trusted_auto_approve = true;
                        next.set_workspace_policy(&extra_ws_id, extra_pol);
                        let active_after = next.policy_for_workspace(&active_ws);
                        next.auto_approve_readonly_cmds = active_after.auto_approve_readonly_cmds;
                        next.auto_approve_normal_writes = active_after.auto_approve_normal_writes;
                    }
                }
            } else {
                let canonical_target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let raw_id = compute_workspace_id(&path);
                let canon_id = compute_workspace_id(&canonical_target);
                let Some((idx, path)) = next
                    .extra_workspaces
                    .iter()
                    .enumerate()
                    .find(|&(_, p)| {
                        p == &path
                            || p == &canonical_target
                            || compute_workspace_id(p) == raw_id
                            || compute_workspace_id(p) == canon_id
                    })
                else {
                    return Err(AppError::Security("目录未授权".into()));
                };
                if self.jobs.active_job_count(&compute_workspace_id(path)) > 0 {
                    return Err(AppError::Security(
                        "目录中仍有任务运行，请先停止任务或等待完成".into(),
                    ));
                }
                next.extra_workspaces.remove(idx);
            }
            let guard = build_guard(
                &current_root,
                next,
                self.paths.as_ref().map(|p| p.root.as_path()),
                false,
            )?;
            let policies = next.workspace_policies.clone();
            Ok((guard, policies))
        })?;
        self.swap_active_workspace(ActiveWorkspace {
            workspace_id: active_ws,
            path_guard: Arc::clone(&guard),
            read_only: active_ro,
        });
        self.mcp_service.hot_swap_path_guard(guard);
        self.approval_gate.deny_all_and_clear_passes();
        self.approval_gate.clear_session_whitelist();
        self.approval_gate.sync_workspace_policies(&policies);
        Ok(())
    }

    pub fn get_workspace_rules(&self) -> Result<WorkspaceRulesPayload, AppError> {
        let ws = self.active_workspace();
        let ws_id = ws.workspace_id.clone();
        let root = ws.path_guard.canonical_root().to_path_buf();
        let workspace_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| root.display().to_string());
        let axon_dir = root.join(".axon");
        let legacy_dir = root.join(".lingo");
        let axon_ignore = axon_dir.join("ignore");
        let legacy_ignore = legacy_dir.join("ignore");
        let ignore_path = if axon_ignore.is_file() || !legacy_ignore.is_file() {
            axon_ignore
        } else {
            legacy_ignore
        };
        let axon_rules = axon_dir.join("rules.md");
        let legacy_rules = legacy_dir.join("rules.md");
        let rules_path = if axon_rules.is_file() || !legacy_rules.is_file() {
            axon_rules.clone()
        } else {
            legacy_rules.clone()
        };
        let ignore_exists = ignore_path.is_file();
        let rules_exists = rules_path.is_file();
        let ignore_text = if ignore_exists {
            std::fs::read_to_string(&ignore_path).unwrap_or_default()
        } else {
            String::new()
        };
        let rules_text = if rules_exists {
            std::fs::read_to_string(&rules_path).unwrap_or_default()
        } else {
            String::new()
        };
        let active_rules_source = [
            (".axon/rules.md", axon_rules),
            (".lingo/rules.md", legacy_rules),
            ("AGENTS.md", root.join("AGENTS.md")),
            ("CLAUDE.md", root.join("CLAUDE.md")),
        ]
        .into_iter()
        .find(|(_, p)| p.is_file())
        .map(|(label, _)| label.to_string());

        Ok(WorkspaceRulesPayload {
            workspace_id: ws_id,
            workspace_name,
            root_path: root.display().to_string(),
            ignore_text,
            rules_text,
            ignore_exists,
            rules_exists,
            active_rules_source,
        })
    }

    pub fn save_workspace_rules(
        &self,
        ignore_text: &str,
        rules_text: &str,
    ) -> Result<WorkspaceRulesPayload, AppError> {
        let _change = self.lock_workspace_change();
        let current_ws = self.active_workspace();
        let root = current_ws.path_guard.canonical_root().to_path_buf();
        let axon_dir = root.join(".axon");
        std::fs::create_dir_all(&axon_dir)?;
        crate::config::atomic_write_bytes(&axon_dir.join("ignore"), ignore_text.as_bytes())?;
        let new_guard = build_guard(
            &root,
            &self.config.read().unwrap_or_else(|p| p.into_inner()),
            self.paths.as_ref().map(|p| p.root.as_path()),
            false,
        )?;
        self.swap_active_workspace(ActiveWorkspace {
            workspace_id: current_ws.workspace_id.clone(),
            path_guard: Arc::clone(&new_guard),
            read_only: current_ws.read_only,
        });
        self.mcp_service.hot_swap_path_guard(new_guard);

        crate::config::atomic_write_bytes(&axon_dir.join("rules.md"), rules_text.as_bytes())?;
        self.log_vault
            .emit_log("INFO", "rules", "Updated .axon/ignore and .axon/rules.md");
        self.get_workspace_rules()
    }

    pub fn apply_workspace_full_auto(
        &self,
        workspace_id: Option<&str>,
        enabled: bool,
    ) -> Result<(String, bool), String> {
        let _change = self.lock_workspace_change();
        let current_ws = self.active_workspace();
        let active_ws = current_ws.workspace_id.clone();
        let explicit_ws = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let sync_all_extra = explicit_ws.is_none();
        let ws_id = explicit_ws.unwrap_or_else(|| active_ws.clone());
        let is_active_ro = ws_id == active_ws && current_ws.read_only;
        let extra_ws_ids = self
            .try_update_config(|cfg| {
                let mut pol = cfg.policy_for_workspace(&ws_id);
                if enabled && (pol.read_only || is_active_ro) {
                    return Err(AppError::State(
                        "当前工作区为只读模式，无法开启全自动审批".to_string(),
                    ));
                }
                pol.full_auto = enabled;
                if enabled {
                    pol.trusted_auto_approve = true;
                }
                let extra_ws_ids = if sync_all_extra {
                    sync_extra_workspaces_full_auto(cfg, &active_ws, &ws_id, enabled).0
                } else {
                    Vec::new()
                };
                cfg.set_workspace_policy(&ws_id, pol);
                Ok(extra_ws_ids)
            })
            .map_err(|e| e.to_string())?;
        self.approval_gate.set_workspace_full_auto(&ws_id, enabled);
        for extra_id in extra_ws_ids {
            self.approval_gate.set_workspace_full_auto(&extra_id, enabled);
        }
        let now_full_auto = self.approval_gate.is_workspace_full_auto(&ws_id);
        Ok((ws_id, now_full_auto))
    }

    pub fn try_update_config_if<R>(
        &self,
        mutate: impl FnOnce(&mut AppConfig) -> Result<(bool, R), AppError>,
    ) -> Result<R, AppError> {
        let _persist = CONFIG_PERSIST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let gen_before = self.config_writer.current_dirty_gen();
        let mut next_cfg = self.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let orig_panel_bounds = next_cfg.panel_bounds;
        let (changed, res) = mutate(&mut next_cfg)?;
        if changed {
            if let Some(ref paths) = self.paths {
                next_cfg.save(&paths.config_file)?;
            }
            {
                let mut live = self.config.write().unwrap_or_else(|p| p.into_inner());
                // 若同步写盘期间发生并发延迟窗口坐标更新且本次同步修改未触碰 panel_bounds，
                // 保留内存最新坐标，且 gen_before 低于新 dirty_gen，后台防抖会随后补落盘。
                if next_cfg.panel_bounds == orig_panel_bounds
                    && live.panel_bounds != orig_panel_bounds
                {
                    next_cfg.panel_bounds = live.panel_bounds;
                }
                *live = next_cfg;
            }
            self.config_writer.mark_persisted_up_to(gen_before);
        }
        Ok(res)
    }

    pub fn try_update_config<R>(
        &self,
        mutate: impl FnOnce(&mut AppConfig) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        self.try_update_config_if(|cfg| mutate(cfg).map(|res| (true, res)))
    }

    pub fn update_config<R>(&self, mutate: impl FnOnce(&mut AppConfig) -> R) -> Result<R, AppError> {
        self.try_update_config(|cfg| Ok(mutate(cfg)))
    }

    /// 延迟落盘档：极短持有 `config` 写锁更新内存（零磁盘 IO、不抢 `CONFIG_PERSIST_LOCK`），
    /// 交由后台 `ConfigWriter` 按 400ms 尾缘防抖合并落盘。
    pub(crate) fn update_config_deferred<F>(&self, f: F)
    where
        F: FnOnce(&mut AppConfig),
    {
        {
            let mut cfg = self.config.write().unwrap_or_else(|p| p.into_inner());
            f(&mut cfg);
        }
        self.config_writer.schedule_save();
    }

    /// 阻塞刷新所有未落盘的延迟配置（优雅退出前与测试调用）。
    pub(crate) fn flush_deferred_config(&self) -> Result<(), AppError> {
        self.config_writer.flush()
    }

    pub fn set_active_workspace_readonly(
        &self,
        read_only: bool,
    ) -> Result<(String, bool, usize), AppError> {
        let ws_id = {
            let _change = self.lock_workspace_change();
            let current = self.active_workspace();
            let ws_id = current.workspace_id.clone();
            self.update_config(|cfg| {
                let mut pol = cfg.policy_for_workspace(&ws_id);
                pol.read_only = read_only;
                if read_only {
                    pol.full_auto = false;
                }
                cfg.set_workspace_policy(&ws_id, pol);
                if let Some(bm) = cfg
                    .recent_workspaces
                    .iter_mut()
                    .find(|b| b.workspace_id == ws_id)
                {
                    bm.read_only = read_only;
                }
            })?;
            self.swap_active_workspace(ActiveWorkspace {
                workspace_id: ws_id.clone(),
                path_guard: Arc::clone(&current.path_guard),
                read_only,
            });
            self.mcp_service.set_read_only(read_only);
            ws_id
        };
        let denied = if read_only {
            self.approval_gate.deny_all_and_clear_passes()
        } else {
            0
        };
        let latest_policies = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .workspace_policies
            .clone();
        self.approval_gate.sync_workspace_policies(&latest_policies);
        Ok((ws_id, read_only, denied))
    }

    pub(crate) fn persist_secrets(&self) -> Result<(), AppError> {
        if let Some(ref store) = self.secrets_store {
            let bundle = self
                .secrets
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            store.save(&bundle)?;
        }
        Ok(())
    }

    pub(crate) fn persist_limit_credentials(&self) -> Result<(), AppError> {
        if let Some(ref store) = self.secrets_store {
            let creds = self
                .limit_credentials
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            store.save_limit_credentials(&creds)?;
        }
        Ok(())
    }
}
