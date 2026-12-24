use crate::fs_ops::{
    codec::{read_text_lossless, write_text_atomic_lossless, LineEnding, TextEncodingKind},
    edit_engine::{EditEngine, EditHunk},
};
use crate::log_vault::ActivityStatus;
use crate::security::{
    approval::{
        ApprovalDecision, ApprovalFingerprint, ApprovalGate, ApprovalKind, VerifiedApprovalFacts,
    },
    approval_input::validate_path_input,
    cmd_guard::RiskLevel,
    path_guard::PathGuard,
    write_policy::{evaluate_target, WriteOpKind, WritePolicyTier},
};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use base64::Engine as _;
use rmcp::{model::CallToolResult, ErrorData};
use std::fs::{self, OpenOptions};
use std::io::Write;

use super::{
    collect_target_files_summary, hash_serialized_args, normalize_ai_reason, sec_err, short_name,
    EditFileArgs, LingoMcpService, WriteBinaryFileArgs, WriteFileArgs,
};

impl LingoMcpService {
    pub(super) async fn exec_write_file(
        &self,
        args: WriteFileArgs,
    ) -> Result<serde_json::Value, AppError> {
        validate_path_input(&args.path).map_err(sec_err)?;
        let ws = self.current_workspace().for_path(&args.path);
        self.check_mutation_allowed(&ws)?;
        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "write_file");
        let force_concurrent_ask = mut_scope.has_overlap()
            && !self.inner.approval_gate.is_workspace_full_auto(&ws.workspace_id);
        let target = ws
            .path_guard
            .resolve_checked(&args.path, WriteOpKind::CreateOrOverwrite)
            .map_err(sec_err)?;
        validate_path_input(&target.as_path().to_string_lossy()).map_err(sec_err)?;
        let wp = evaluate_target(&target, WriteOpKind::CreateOrOverwrite);
        if wp.tier == WritePolicyTier::HardBlocked {
            return Err(AppError::Security(wp.reason));
        }

        let rel = target.rel_to(ws.path_guard.canonical_root());
        let is_lingo_cfg = PathGuard::is_lingo_config(&rel);
        let is_git_sensitive = PathGuard::is_git_dir_or_subpath(&rel);
        let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
        let is_script =
            PathGuard::is_executable_script_or_hook(&rel) || is_git_sensitive || is_single_approval;
        let is_hard_script = is_lingo_cfg || is_git_sensitive || is_single_approval;
        let auto_write = self
            .inner
            .policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auto_approve_normal_writes
            && ws.path_guard.auto_writes;

        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "write_file".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let (files_preview, total_files) =
            collect_target_files_summary(ws.path_guard.canonical_root(), &[target.as_path()]);

        if is_script || is_lingo_cfg {
            let title = if is_lingo_cfg {
                format!("修改智枢规则/配置: {}", args.path)
            } else if is_single_approval {
                format!("修改受保护配置文件: {}", args.path)
            } else {
                format!("写入可执行脚本: {}", args.path)
            };
            let facts = VerifiedApprovalFacts {
                action_label: if is_lingo_cfg {
                    "修改智枢安全规则或屏蔽配置".to_string()
                } else if is_single_approval {
                    "修改受保护的开发或 AI 配置文件".to_string()
                } else {
                    "写入可执行脚本文件".to_string()
                },
                files_preview,
                total_files,
                risk_level: if is_hard_script {
                    RiskLevel::Red
                } else {
                    RiskLevel::Yellow
                },
                risk_reason: if is_lingo_cfg || is_git_sensitive {
                    "涉及智枢安全规矩或 Git 钩子文件，需要你亲自确认".to_string()
                } else if is_single_approval {
                    wp.reason.clone()
                } else {
                    "脚本文件后续可能被电脑直接执行，需要你确认".to_string()
                },
                raw_command: None,
                raw_diff: None,
            };
            self.request_approval_inner_with_scope(
                &ws,
                ApprovalKind::ScriptWrite,
                title,
                target.as_path().display().to_string(),
                None,
                !is_hard_script,
                Some(target.as_path().to_path_buf()),
                None,
                ai_reason,
                facts,
                Some(fp),
                Some(mut_scope.slot_id()),
            )
            .await?;
            self.reverify_workspace_after_approval(&ws)?;
        } else if !auto_write || force_concurrent_ask {
            let facts = VerifiedApprovalFacts {
                action_label: "写入或覆盖文件内容".to_string(),
                files_preview,
                total_files,
                risk_level: RiskLevel::Yellow,
                risk_reason: "会修改或新建文件夹里的文件内容".to_string(),
                raw_command: None,
                raw_diff: None,
            };
            self.request_approval_inner_with_scope(
                &ws,
                ApprovalKind::FileWrite,
                format!("写入文件: {}", args.path),
                target.as_path().display().to_string(),
                None,
                true,
                Some(target.as_path().to_path_buf()),
                None,
                ai_reason,
                facts,
                Some(fp),
                Some(mut_scope.slot_id()),
            )
            .await?;
            self.reverify_workspace_after_approval(&ws)?;
        }

        let (encoding, line_ending) = if target.as_path().is_file() {
            read_text_lossless(target.canonical(), usize::MAX)
                .map(|d| (d.encoding, d.line_ending))
                .unwrap_or((TextEncodingKind::Utf8, LineEnding::Lf))
        } else {
            let line_ending = if args.content.contains("\r\n") {
                LineEnding::Crlf
            } else {
                LineEnding::Lf
            };
            (TextEncodingKind::Utf8, line_ending)
        };

        self.reverify_workspace_after_approval(&ws)?;
        let rechecked = ws
            .path_guard
            .resolve_checked(&args.path, WriteOpKind::CreateOrOverwrite)
            .map_err(sec_err)?;
        validate_path_input(&rechecked.as_path().to_string_lossy()).map_err(sec_err)?;
        if rechecked.as_path() != target.as_path()
            || evaluate_target(&rechecked, WriteOpKind::CreateOrOverwrite).tier != wp.tier
        {
            return Err(AppError::Security(
                "审批等待期间目标路径已发生变化，操作已取消".into(),
            ));
        }
        let ckpt_id = self
            .inner
            .checkpoints
            .snapshot_tx_before_mutation(&ws.workspace_id, target.canonical(), "write", None)?;
        let new_etag = match write_text_atomic_lossless(
            target.canonical(),
            &args.content,
            encoding,
            line_ending,
            args.expected_etag.as_deref(),
        ) {
            Ok(etag) => etag,
            Err(e) => {
                let _ = self
                    .inner
                    .checkpoints
                    .discard_checkpoint(&ws.workspace_id, &ckpt_id);
                return Err(AppError::Io(e.to_string()));
            }
        };
        let _ = self
            .inner
            .checkpoints
            .record_post_write(&ws.workspace_id, &ckpt_id, target.canonical())?;

        self.record_activity(
            &ws,
            "write_file",
            format!("wrote {}", args.path),
            ActivityStatus::Success,
            Some(ckpt_id.clone()),
            None,
        );
        self.emit_progress(format!("写入 {}", short_name(&args.path)), "write", 3000);
        Ok(serde_json::json!({
            "path": args.path,
            "etag": new_etag,
            "checkpoint_id": ckpt_id,
        }))
    }

    pub(super) async fn exec_write_binary(
        &self,
        args: WriteBinaryFileArgs,
    ) -> Result<serde_json::Value, AppError> {
        validate_path_input(&args.path).map_err(sec_err)?;
        let ws = self.current_workspace().for_path(&args.path);
        self.check_mutation_allowed(&ws)?;
        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "write_binary_file");
        let append = args.append.unwrap_or(false);
        let op = WriteOpKind::BinaryWrite { append };
        let target = ws
            .path_guard
            .resolve_checked(&args.path, op)
            .map_err(sec_err)?;
        validate_path_input(&target.as_path().to_string_lossy()).map_err(sec_err)?;
        let wp = evaluate_target(&target, op);
        if wp.tier == WritePolicyTier::HardBlocked {
            return Err(AppError::Security(wp.reason));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(args.base64_data.trim())
            .map_err(|e| AppError::Mcp(format!("invalid base64 payload: {}", e)))?;

        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "write_binary_file".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let (files_preview, total_files) =
            collect_target_files_summary(ws.path_guard.canonical_root(), &[target.as_path()]);

        let rel_bin = target.rel_to(ws.path_guard.canonical_root());
        let is_git_or_lingo_bin =
            PathGuard::is_lingo_config(&rel_bin) || PathGuard::is_git_dir_or_subpath(&rel_bin);
        let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
        let protected = is_single_approval
            || ApprovalGate::protected_binary_path(target.as_path())
            || is_git_or_lingo_bin;
        let valid_chunk = !protected
            && append
            && args.chunk_token.as_deref().is_some_and(|token| {
                self.inner.approval_gate.verify_and_consume_binary_chunk(
                    &ws.workspace_id,
                    target.as_path(),
                    token,
                )
            });
        let next_chunk_token = if valid_chunk {
            self.inner
                .approval_gate
                .try_issue_binary_chunk_token(&ws.workspace_id, target.as_path())
        } else {
            let facts = VerifiedApprovalFacts {
                action_label: format!(
                    "{}二进制文件（{} 字节）",
                    if append { "追加" } else { "写入" },
                    bytes.len()
                ),
                files_preview,
                total_files,
                risk_level: if is_git_or_lingo_bin || is_single_approval {
                    RiskLevel::Red
                } else {
                    RiskLevel::Yellow
                },
                risk_reason: if is_single_approval {
                    wp.reason.clone()
                } else {
                    "二进制文件内容无法直接用文本对比预览，请确认是否允许写入".to_string()
                },
                raw_command: None,
                raw_diff: None,
            };
            let kind = if protected {
                ApprovalKind::ScriptWrite
            } else {
                ApprovalKind::BinaryWrite { chunk_token: None }
            };
            let decision = self
                .request_approval_inner_with_scope(
                    &ws,
                    kind,
                    format!("{}: {}", facts.action_label, args.path),
                    format!("{} ({} bytes, append={append})", args.path, bytes.len()),
                    None,
                    !protected,
                    Some(target.as_path().to_path_buf()),
                    None,
                    ai_reason,
                    facts,
                    Some(fp),
                    Some(mut_scope.slot_id()),
                )
                .await?;
            self.reverify_workspace_after_approval(&ws)?;
            if protected {
                None
            } else if let ApprovalDecision::ApprovedSession { chunk_token } = decision {
                chunk_token
            } else {
                self.inner
                    .approval_gate
                    .try_issue_binary_chunk_token(&ws.workspace_id, target.as_path())
            }
        };

        self.reverify_workspace_after_approval(&ws)?;
        let rechecked = ws
            .path_guard
            .resolve_checked(&args.path, op)
            .map_err(sec_err)?;
        validate_path_input(&rechecked.as_path().to_string_lossy()).map_err(sec_err)?;
        if rechecked.as_path() != target.as_path()
            || evaluate_target(&rechecked, op).tier != wp.tier
        {
            return Err(AppError::Security(
                "审批等待期间目标路径已发生变化，操作已取消".into(),
            ));
        }
        let ckpt_id = self
            .inner
            .checkpoints
            .snapshot_tx_before_mutation(
                &ws.workspace_id,
                target.canonical(),
                "write_binary",
                None,
            )?;
        let write_io = (|| -> Result<(), AppError> {
            if let Some(parent) = target.as_path().parent() {
                fs::create_dir_all(parent)?;
            }
            if append {
                let mut f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(target.as_path())?;
                f.write_all(&bytes)?;
                f.sync_all()?;
            } else {
                fs::write(target.as_path(), &bytes)?;
            }
            Ok(())
        })();
        if let Err(e) = write_io {
            let _ = self
                .inner
                .checkpoints
                .discard_checkpoint(&ws.workspace_id, &ckpt_id);
            return Err(e);
        }
        let _ = self
            .inner
            .checkpoints
            .record_post_write(&ws.workspace_id, &ckpt_id, target.canonical())?;

        self.record_activity(
            &ws,
            "write_binary_file",
            format!("wrote {} bytes to {} (append={})", bytes.len(), args.path, append),
            ActivityStatus::Success,
            Some(ckpt_id.clone()),
            None,
        );
        self.emit_progress(
            format!("写入二进制 {}", short_name(&args.path)),
            "write",
            3000,
        );
        Ok(serde_json::json!({
            "path": args.path,
            "bytes_written": bytes.len(),
            "append": append,
            "checkpoint_id": ckpt_id,
            "chunk_token": next_chunk_token,
        }))
    }

    pub(super) async fn handle_write_file(
        &self,
        args: WriteFileArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace().for_path(&args.path);
        self.notify_legal_tool_call(&ws, "write_file");
        let args_tokens = estimate_tokens(&args.path)
            + estimate_tokens(&args.content)
            + args
                .expected_etag
                .as_deref()
                .map(estimate_tokens)
                .unwrap_or(0);
        match self.exec_write_file(args).await {
            Ok(val) => self.finish_json("write_file", args_tokens, val, false, 0),
            Err(e) => {
                let st = if matches!(e, AppError::Security(_)) {
                    ActivityStatus::Denied
                } else {
                    ActivityStatus::Failed
                };
                self.finish_app_err(&ws, "write_file", args_tokens, e, Some(st))
            }
        }
    }

    pub(super) async fn handle_edit_file(
        &self,
        args: EditFileArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace().for_path(&args.path);
        self.notify_legal_tool_call(&ws, "edit_file");
        if let Err(e) = validate_path_input(&args.path) {
            return self.finish_err(
                &ws,
                "edit_file",
                estimate_tokens(&args.path),
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "edit_file".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let hunks = match resolve_edit_hunks(&args) {
            Ok(h) => h,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    estimate_tokens(&args.path),
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        };
        let hunks_tokens: u64 = hunks
            .iter()
            .map(|h| estimate_tokens(&h.old_string) + estimate_tokens(&h.new_string))
            .sum();
        let args_tokens = estimate_tokens(&args.path)
            + hunks_tokens
            + args
                .expected_etag
                .as_deref()
                .map(estimate_tokens)
                .unwrap_or(0);
        let dry_run = args.dry_run.unwrap_or(false);
        if !dry_run {
            if let Err(e) = self.check_mutation_allowed(&ws) {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let target = match ws.path_guard.resolve_checked(&args.path, WriteOpKind::Edit) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                )
            }
        };
        if let Err(e) = validate_path_input(&target.as_path().to_string_lossy()) {
            return self.finish_err(
                &ws,
                "edit_file",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let wp = evaluate_target(&target, WriteOpKind::Edit);
        if wp.tier == WritePolicyTier::HardBlocked {
            return self.finish_err(
                &ws,
                "edit_file",
                args_tokens,
                wp.reason,
                Some(ActivityStatus::Denied),
            );
        }

        if dry_run {
            return match EditEngine::preview_and_apply_hunks(
                target.canonical(),
                &hunks,
                args.expected_etag.as_deref(),
                true,
            ) {
                Ok(out) => {
                    self.record_activity(
                        &ws,
                        "edit_file",
                        format!(
                            "dry-run edit {} ({} hunks, {})",
                            args.path,
                            hunks.len(),
                            out.matcher_used
                        ),
                        ActivityStatus::Success,
                        None,
                        Some(out.diff.clone()),
                    );
                    self.finish_json(
                        "edit_file",
                        args_tokens,
                        serde_json::json!({
                            "path": args.path,
                            "dry_run": true,
                            "edits_count": hunks.len(),
                            "matched_strategy": out.matcher_used,
                            "unified_diff": out.diff,
                            "new_etag": out.new_etag,
                        }),
                        false,
                        0,
                    )
                }
                Err(e) => self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                ),
            };
        }

        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "edit_file");
        let force_concurrent_ask = mut_scope.has_overlap()
            && !self.inner.approval_gate.is_workspace_full_auto(&ws.workspace_id);

        // Preview diff first so approval dialog can render red/green diff lines
        let preview = match EditEngine::preview_and_apply_hunks(
            target.canonical(),
            &hunks,
            args.expected_etag.as_deref(),
            true,
        ) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        };

        let rel = target.rel_to(ws.path_guard.canonical_root());
        let is_lingo_cfg = PathGuard::is_lingo_config(&rel);
        let is_git_sensitive = PathGuard::is_git_dir_or_subpath(&rel);
        let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
        let is_script =
            PathGuard::is_executable_script_or_hook(&rel) || is_git_sensitive || is_single_approval;
        let is_hard_script = is_lingo_cfg || is_git_sensitive || is_single_approval;
        let auto_write = self
            .inner
            .policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auto_approve_normal_writes
            && ws.path_guard.auto_writes;

        let (files_preview, total_files) =
            collect_target_files_summary(ws.path_guard.canonical_root(), &[target.as_path()]);

        if is_script || is_lingo_cfg {
            let title = if is_lingo_cfg {
                format!("修改智枢规则/配置: {}", args.path)
            } else if is_single_approval {
                format!("修改受保护配置文件: {}", args.path)
            } else {
                format!("修改可执行脚本: {}", args.path)
            };
            let facts = VerifiedApprovalFacts {
                action_label: if is_lingo_cfg {
                    "修改智枢安全规则或屏蔽配置".to_string()
                } else if is_single_approval {
                    "修改受保护的开发或 AI 配置文件".to_string()
                } else {
                    "修改可执行脚本文件".to_string()
                },
                files_preview,
                total_files,
                risk_level: if is_hard_script {
                    RiskLevel::Red
                } else {
                    RiskLevel::Yellow
                },
                risk_reason: if is_lingo_cfg || is_git_sensitive {
                    "涉及智枢安全规矩或 Git 钩子文件，需要你亲自确认".to_string()
                } else if is_single_approval {
                    wp.reason.clone()
                } else {
                    "脚本文件后续可能被电脑直接执行，需要你确认".to_string()
                },
                raw_command: None,
                raw_diff: Some(preview.diff.clone()),
            };
            if let Err(e) = self
                .request_approval_inner_with_scope(
                    &ws,
                    ApprovalKind::ScriptWrite,
                    title,
                    target.as_path().display().to_string(),
                    Some(preview.diff.clone()),
                    !is_hard_script,
                    Some(target.as_path().to_path_buf()),
                    None,
                    ai_reason,
                    facts,
                    Some(fp),
                    Some(mut_scope.slot_id()),
                )
                .await
            {
                return self.finish_app_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                return self.finish_app_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        } else if !auto_write || force_concurrent_ask {
            let facts = VerifiedApprovalFacts {
                action_label: "修改文件内容".to_string(),
                files_preview,
                total_files,
                risk_level: RiskLevel::Yellow,
                risk_reason: "会修改文件夹里的文件内容".to_string(),
                raw_command: None,
                raw_diff: Some(preview.diff.clone()),
            };
            if let Err(e) = self
                .request_approval_inner_with_scope(
                    &ws,
                    ApprovalKind::FileWrite,
                    format!("修改文件: {}", args.path),
                    target.as_path().display().to_string(),
                    Some(preview.diff.clone()),
                    true,
                    Some(target.as_path().to_path_buf()),
                    None,
                    ai_reason,
                    facts,
                    Some(fp),
                    Some(mut_scope.slot_id()),
                )
                .await
            {
                return self.finish_app_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                return self.finish_app_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }

        if let Err(e) = self.reverify_workspace_after_approval(&ws) {
            return self.finish_app_err(
                &ws,
                "edit_file",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        match ws.path_guard.resolve_checked(&args.path, WriteOpKind::Edit) {
            Ok(rechecked)
                if rechecked.as_path() == target.as_path()
                    && validate_path_input(&rechecked.as_path().to_string_lossy()).is_ok()
                    && evaluate_target(&rechecked, WriteOpKind::Edit).tier == wp.tier => {}
            Ok(_) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    "审批等待期间目标路径已发生变化，操作已取消",
                    Some(ActivityStatus::Denied),
                );
            }
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let ckpt_id = match self
            .inner
            .checkpoints
            .snapshot_tx_before_mutation(&ws.workspace_id, target.canonical(), "edit", None)
        {
            Ok(c) => c,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        };

        match EditEngine::preview_and_apply_hunks(
            target.canonical(),
            &hunks,
            Some(preview.new_etag.as_str()),
            false,
        ) {
            Ok(out) => {
                if let Err(e) = self.inner.checkpoints.record_post_write(
                    &ws.workspace_id,
                    &ckpt_id,
                    target.canonical(),
                ) {
                    return self.finish_err(
                        &ws,
                        "edit_file",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
                self.record_activity(
                    &ws,
                    "edit_file",
                    format!(
                        "edited {} ({} hunks, {})",
                        args.path,
                        hunks.len(),
                        out.matcher_used
                    ),
                    ActivityStatus::Success,
                    Some(ckpt_id.clone()),
                    Some(out.diff.clone()),
                );
                self.emit_progress(format!("修改 {}", short_name(&args.path)), "write", 3000);
                self.finish_json(
                    "edit_file",
                    args_tokens,
                    serde_json::json!({
                        "path": args.path,
                        "matched_strategy": out.matcher_used,
                        "unified_diff": out.diff,
                        "etag": out.new_etag,
                        "checkpoint_id": ckpt_id,
                    }),
                    false,
                    0,
                )
            }
            Err(e) => {
                let _ = self
                    .inner
                    .checkpoints
                    .discard_checkpoint(&ws.workspace_id, &ckpt_id);
                self.finish_err(
                    &ws,
                    "edit_file",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        }
    }

    pub(super) async fn handle_write_binary_file(
        &self,
        args: WriteBinaryFileArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace().for_path(&args.path);
        self.notify_legal_tool_call(&ws, "write_binary_file");
        let args_tokens = estimate_tokens(&args.path)
            + estimate_tokens(&args.base64_data)
            + args
                .chunk_token
                .as_deref()
                .map(estimate_tokens)
                .unwrap_or(0);
        match self.exec_write_binary(args).await {
            Ok(val) => self.finish_json("write_binary_file", args_tokens, val, false, 0),
            Err(e) => {
                let st = if matches!(e, AppError::Security(_)) {
                    ActivityStatus::Denied
                } else {
                    ActivityStatus::Failed
                };
                self.finish_app_err(&ws, "write_binary_file", args_tokens, e, Some(st))
            }
        }
    }
}

fn resolve_edit_hunks(args: &EditFileArgs) -> Result<Vec<EditHunk>, AppError> {
    if let Some(ref edits) = args.edits {
        if !edits.is_empty() {
            return Ok(edits
                .iter()
                .map(|e| EditHunk {
                    old_string: e.old_string.clone(),
                    new_string: e.new_string.clone(),
                    replace_all: e.replace_all.unwrap_or(false),
                })
                .collect());
        }
    }
    let old = args
        .old_string
        .as_deref()
        .ok_or_else(|| {
            AppError::Mcp("either edits array or old_string+new_string is required".into())
        })?;
    let new = args
        .new_string
        .as_deref()
        .ok_or_else(|| AppError::Mcp("new_string is required when using single-edit mode".into()))?;
    Ok(vec![EditHunk {
        old_string: old.to_string(),
        new_string: new.to_string(),
        replace_all: args.replace_all.unwrap_or(false),
    }])
}
