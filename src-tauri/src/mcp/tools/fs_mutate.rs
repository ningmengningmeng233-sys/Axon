use crate::log_vault::ActivityStatus;
use crate::security::{
    approval::{ApprovalFingerprint, ApprovalKind, VerifiedApprovalFacts},
    approval_input::validate_path_input,
    cmd_guard::RiskLevel,
    path_guard::PathGuard,
    write_policy::{
        evaluate_move_with_tree, evaluate_target_with_tree, WriteOpKind, WritePolicyTier,
    },
};
use crate::token_stats::estimate_tokens;
use rmcp::{model::CallToolResult, ErrorData};
use std::fs;

use super::{
    collect_target_files_summary, hash_serialized_args, normalize_ai_reason,
    prioritize_matched_preview, short_name, DeletePathArgs, LingoMcpService, MovePathArgs,
};

impl LingoMcpService {
    pub(super) async fn handle_delete_path(
        &self,
        args: DeletePathArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace().for_path(&args.path);
        self.notify_legal_tool_call(&ws, "delete_path");
        let args_tokens = estimate_tokens(&args.path);
        if let Err(e) = validate_path_input(&args.path) {
            return self.finish_err(
                &ws,
                "delete_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "delete_path".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_err(
                &ws,
                "delete_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let target = match ws.path_guard.resolve_checked(&args.path, WriteOpKind::Delete) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "delete_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                )
            }
        };
        if let Err(e) = validate_path_input(&target.as_path().to_string_lossy()) {
            return self.finish_err(
                &ws,
                "delete_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let tree_scan = evaluate_target_with_tree(&target, WriteOpKind::Delete);
        let wp = tree_scan.decision;
        let del_rel = target.rel_to(ws.path_guard.canonical_root());
        let is_git_or_lingo =
            PathGuard::is_lingo_config(&del_rel) || PathGuard::is_git_dir_or_subpath(&del_rel);
        let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
        let is_hard_protected = is_git_or_lingo || is_single_approval;
        let is_protected = is_hard_protected
            || PathGuard::is_executable_script_or_hook(&del_rel)
            || tree_scan.contains_executable_script;
        let (mut files_preview, total_files) =
            collect_target_files_summary(ws.path_guard.canonical_root(), &[target.as_path()]);
        if let Some(ref matched_rel) = tree_scan.matched_rel_path {
            prioritize_matched_preview(&mut files_preview, matched_rel);
        }
        let facts = VerifiedApprovalFacts {
            action_label: if target.as_path().is_dir() {
                "把文件夹移入系统回收站".to_string()
            } else {
                "把文件移入系统回收站".to_string()
            },
            files_preview,
            total_files,
            risk_level: if is_hard_protected {
                RiskLevel::Red
            } else {
                RiskLevel::Yellow
            },
            risk_reason: if is_git_or_lingo {
                "涉及智枢安全规矩或 Git 钩子文件，需要你亲自确认".to_string()
            } else if is_single_approval {
                wp.reason.clone()
            } else if is_protected {
                "涉及可执行脚本文件，移入回收站前请先确认".to_string()
            } else {
                "会将目标移入系统回收站（可在回收站或变更历史中恢复）".to_string()
            },
            raw_command: None,
            raw_diff: None,
        };
        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "delete_path");
        if let Err(e) = self
            .request_approval_inner_with_scope(
                &ws,
                if is_protected {
                    ApprovalKind::ScriptWrite
                } else {
                    ApprovalKind::Delete
                },
                format!("删除路径（移入回收站）: {}", args.path),
                target.as_path().display().to_string(),
                None,
                !is_hard_protected,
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
                "delete_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        if let Err(e) = self.reverify_workspace_after_approval(&ws) {
            return self.finish_app_err(
                &ws,
                "delete_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        match ws.path_guard.resolve_checked(&args.path, WriteOpKind::Delete) {
            Ok(rechecked)
                if rechecked.as_path() == target.as_path()
                    && validate_path_input(&rechecked.as_path().to_string_lossy()).is_ok()
                    && evaluate_target_with_tree(&rechecked, WriteOpKind::Delete)
                        .decision
                        .tier
                        <= wp.tier => {}
            Ok(_) => {
                return self.finish_err(
                    &ws,
                    "delete_path",
                    args_tokens,
                    "审批等待期间目标路径已发生变化，操作已取消",
                    Some(ActivityStatus::Denied),
                );
            }
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "delete_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let ckpt_id = match self
            .inner
            .checkpoints
            .delete_to_trash(&ws.workspace_id, target.canonical())
        {
            Ok(c) => c,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "delete_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        };
        self.record_activity(
            &ws,
            "delete_path",
            format!("trashed {}", args.path),
            ActivityStatus::Success,
            Some(ckpt_id.clone()),
            None,
        );
        self.emit_progress(
            format!("移入回收站 {}", short_name(&args.path)),
            "write",
            3000,
        );
        self.finish_json(
            "delete_path",
            args_tokens,
            serde_json::json!({
                "deleted": args.path,
                "checkpoint_id": ckpt_id,
            }),
            false,
            0,
        )
    }

    pub(super) async fn handle_move_path(
        &self,
        args: MovePathArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let primary = self.current_workspace();
        let args_tokens = estimate_tokens(&args.from) + estimate_tokens(&args.to);
        if let Err(e) = validate_path_input(&args.from).and_then(|_| validate_path_input(&args.to))
        {
            return self.finish_err(
                &primary,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let ws = primary.for_path(&args.from);
        if ws.workspace_id != primary.for_path(&args.to).workspace_id {
            return self.finish_err(
                &ws,
                "move_path",
                0,
                "不支持跨工作区移动，请分别执行复制和删除",
                None,
            );
        }
        self.notify_legal_tool_call(&ws, "move_path");
        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "move_path".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let src = match ws.path_guard.resolve_checked(&args.from, WriteOpKind::MoveSrc) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "move_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                )
            }
        };
        let dst = match ws.path_guard.resolve_checked(&args.to, WriteOpKind::MoveDst) {
            Ok(p) => p,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "move_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                )
            }
        };
        if let Err(e) = validate_path_input(&src.as_path().to_string_lossy())
            .and_then(|_| validate_path_input(&dst.as_path().to_string_lossy()))
        {
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let tree_scan = evaluate_move_with_tree(&src, &dst);
        let wp = tree_scan.decision;
        if wp.tier == WritePolicyTier::HardBlocked {
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                wp.reason,
                Some(ActivityStatus::Denied),
            );
        }
        let src_rel = src.rel_to(ws.path_guard.canonical_root());
        let dst_rel = dst.rel_to(ws.path_guard.canonical_root());
        let is_git_or_lingo = PathGuard::is_lingo_config(&src_rel)
            || PathGuard::is_lingo_config(&dst_rel)
            || PathGuard::is_git_dir_or_subpath(&src_rel)
            || PathGuard::is_git_dir_or_subpath(&dst_rel);
        let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
        let is_hard_move = is_git_or_lingo || is_single_approval;
        let is_script_or_lingo = is_hard_move
            || PathGuard::is_executable_script_or_hook(&src_rel)
            || PathGuard::is_executable_script_or_hook(&dst_rel)
            || tree_scan.contains_executable_script;
        let (mut files_preview, total_files) = collect_target_files_summary(
            ws.path_guard.canonical_root(),
            &[src.as_path(), dst.as_path()],
        );
        if let Some(ref matched_rel) = tree_scan.matched_rel_path {
            prioritize_matched_preview(&mut files_preview, matched_rel);
        }
        let facts = VerifiedApprovalFacts {
            action_label: "移动或重命名文件/文件夹".to_string(),
            files_preview,
            total_files,
            risk_level: if is_hard_move {
                RiskLevel::Red
            } else {
                RiskLevel::Yellow
            },
            risk_reason: if is_git_or_lingo {
                "涉及智枢安全规矩或 Git 钩子文件，需要你亲自确认".to_string()
            } else if is_single_approval {
                wp.reason.clone()
            } else if is_script_or_lingo {
                "源路径或目标位置涉及可执行脚本文件，请确认是否允许移动".to_string()
            } else {
                format!("将 {} 移动或改名为 {}", args.from, args.to)
            },
            raw_command: None,
            raw_diff: None,
        };
        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "move_path");
        if let Err(e) = self
            .request_approval_inner_with_scope(
                &ws,
                if is_script_or_lingo {
                    ApprovalKind::ScriptWrite
                } else {
                    ApprovalKind::Move
                },
                format!("移动路径: {} -> {}", args.from, args.to),
                format!(
                    "{} -> {}",
                    src.as_path().display(),
                    dst.as_path().display()
                ),
                None,
                !is_hard_move,
                Some(dst.as_path().to_path_buf()),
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
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        if let Err(e) = self.reverify_workspace_after_approval(&ws) {
            return self.finish_app_err(
                &ws,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        let (re_src, re_dst) = match (
            ws.path_guard.resolve_checked(&args.from, WriteOpKind::MoveSrc),
            ws.path_guard.resolve_checked(&args.to, WriteOpKind::MoveDst),
        ) {
            (Ok(rs), Ok(rd)) => (rs, rd),
            (Err(e), _) | (_, Err(e)) => {
                return self.finish_err(
                    &ws,
                    "move_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        };
        if re_src.as_path() != src.as_path()
            || re_dst.as_path() != dst.as_path()
            || validate_path_input(&re_src.as_path().to_string_lossy()).is_err()
            || validate_path_input(&re_dst.as_path().to_string_lossy()).is_err()
            || evaluate_move_with_tree(&re_src, &re_dst).decision.tier > wp.tier
        {
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                "审批等待期间源或目标路径已发生变化，操作已取消",
                Some(ActivityStatus::Denied),
            );
        }
        let ckpt_id = match self.inner.checkpoints.snapshot_tx_before_mutation(
            &ws.workspace_id,
            dst.canonical(),
            "move",
            Some(src.as_path()),
        ) {
            Ok(c) => c,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "move_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                )
            }
        };
        if let Some(parent) = dst.as_path().parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                let _ = self
                    .inner
                    .checkpoints
                    .discard_checkpoint(&ws.workspace_id, &ckpt_id);
                return self.finish_err(
                    &ws,
                    "move_path",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Failed),
                );
            }
        }
        if let Err(e) = fs::rename(src.as_path(), dst.as_path()) {
            let _ = self
                .inner
                .checkpoints
                .discard_checkpoint(&ws.workspace_id, &ckpt_id);
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            );
        }
        if let Err(e) = self.inner.checkpoints.record_post_move(
            &ws.workspace_id,
            &ckpt_id,
            src.as_path(),
            dst.canonical(),
        ) {
            return self.finish_err(
                &ws,
                "move_path",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            );
        }
        self.record_activity(
            &ws,
            "move_path",
            format!("moved {} -> {}", args.from, args.to),
            ActivityStatus::Success,
            Some(ckpt_id.clone()),
            None,
        );
        self.emit_progress(format!("移动 {}", short_name(&args.to)), "write", 3000);
        self.finish_json(
            "move_path",
            args_tokens,
            serde_json::json!({
                "from": args.from,
                "to": args.to,
                "checkpoint_id": ckpt_id,
            }),
            false,
            0,
        )
    }
}
