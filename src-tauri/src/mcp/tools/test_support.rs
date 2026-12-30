use crate::fs_ops::{
    codec::read_text_lossless, edit_engine::DEFAULT_MAX_LINE_BYTES, jobs::JobManager,
};
use crate::log_vault::LogVault;
use crate::platform::default_driver;
use crate::security::{
    approval::{ApprovalGate, ApprovalRequest},
    approval_input::validate_path_input,
    checkpoint::CheckpointStore,
};
use crate::token_stats::{estimate_tokens, TokenDelta};
use crate::AppError;
#[cfg(test)]
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, ErrorData,
};
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
use super::{
    DeletePathArgs, EditFileArgs, FindFilesArgs, ListDirectoryArgs, ManageJobArgs, MovePathArgs,
    ReadDroppedFileArgs, ReadFilesArgs, RunCommandArgs, SearchTextArgs,
};
use super::{
    io_err, sec_err, ApprovalSinkFn, AxonMcpService, McpToolsPolicy, ReadFileTestResult,
    WriteBinaryFileArgs, WriteFileArgs,
};

impl AxonMcpService {
    pub fn new_for_test(ws_root: &Path) -> Self {
        let gate = ApprovalGate::new(5);
        let gate_for_sink = gate.clone();
        // Headless auto-deny sink by default so unapproved privileged ops fail fast in tests
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            gate_for_sink.resolve(&req.id, false, false);
        });
        let temp_base = std::env::temp_dir().join(format!(
            "axon_desktop_test_{}",
            uuid::Uuid::new_v4()
        ));
        let checkpoints = CheckpointStore::new(&temp_base.join("checkpoints"), 10 * 1024 * 1024)
            .expect("checkpoint store");
        let log_vault = LogVault::new(&temp_base.join("logs"), 200).expect("log vault");
        let jobs = JobManager::new(default_driver());
        Self::new(
            ws_root,
            false,
            McpToolsPolicy::default(),
            gate,
            sink,
            checkpoints,
            jobs,
            log_vault,
        )
        .expect("AxonMcpService::new_for_test")
    }

    pub fn with_test_approval_resolver<F>(self, resolver: F) -> Self
    where
        F: Fn(&ApprovalRequest) -> bool + Send + Sync + 'static,
    {
        let gate = self.inner.approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            let allow = resolver(req);
            gate.resolve(&req.id, allow, false);
        });
        *self
            .inner
            .approval_sink
            .write()
            .unwrap_or_else(|p| p.into_inner()) = sink;
        self
    }

    pub async fn call_read_file_for_test(
        &self,
        path: &str,
        if_none_match: Option<&str>,
    ) -> Result<ReadFileTestResult, AppError> {
        validate_path_input(path).map_err(sec_err)?;
        let ws = self.current_workspace().for_path(path);
        let args_tokens = estimate_tokens(path) + if_none_match.map(estimate_tokens).unwrap_or(0);
        let target = ws.path_guard.validate_read(path).map_err(sec_err)?;
        validate_path_input(&target.as_path().to_string_lossy()).map_err(sec_err)?;
        let decoded = read_text_lossless(&target, DEFAULT_MAX_LINE_BYTES).map_err(io_err)?;
        if let Some(expected) = if_none_match {
            if expected == decoded.etag {
                let saved = estimate_tokens(&decoded.text);
                let out_tokens = estimate_tokens(&decoded.etag) + estimate_tokens(path) + 8;
                self.inner.token_stats.record_tool_call(
                    "read_file",
                    TokenDelta {
                        read_context: out_tokens,
                        cmd_output: 0,
                        tool_args: args_tokens,
                        saved_tokens: saved,
                    },
                );
                return Ok(ReadFileTestResult {
                    path: path.to_string(),
                    etag: decoded.etag,
                    unchanged: true,
                    content: None,
                    encoding: decoded.encoding.as_str().to_string(),
                    line_ending: format!("{:?}", decoded.line_ending),
                });
            }
        }
        let out_tokens = estimate_tokens(&decoded.text);
        self.inner.token_stats.record_tool_call(
            "read_file",
            TokenDelta {
                read_context: out_tokens,
                cmd_output: 0,
                tool_args: args_tokens,
                saved_tokens: 0,
            },
        );
        Ok(ReadFileTestResult {
            path: path.to_string(),
            etag: decoded.etag,
            unchanged: false,
            content: Some(decoded.text),
            encoding: decoded.encoding.as_str().to_string(),
            line_ending: format!("{:?}", decoded.line_ending),
        })
    }

    pub async fn call_write_file_for_test(
        &self,
        path: &str,
        content: &str,
        expected_etag: Option<&str>,
    ) -> Result<serde_json::Value, AppError> {
        self.exec_write_file(WriteFileArgs {
            path: path.to_string(),
            content: content.to_string(),
            expected_etag: expected_etag.map(ToString::to_string),
            reason: None,
        })
        .await
    }

    pub async fn call_write_binary_for_test(
        &self,
        path: &str,
        base64_data: &str,
        append: bool,
        chunk_token: Option<&str>,
    ) -> Result<serde_json::Value, AppError> {
        self.exec_write_binary(WriteBinaryFileArgs {
            path: path.to_string(),
            base64_data: base64_data.to_string(),
            append: Some(append),
            chunk_token: chunk_token.map(ToString::to_string),
            reason: None,
        })
        .await
    }

    #[cfg(test)]
    fn parse_tool_result_for_test(res: CallToolResult) -> Result<serde_json::Value, AppError> {
        let text = res
            .content
            .first()
            .and_then(|c| c.as_text())
            .map(|t| t.text.clone())
            .unwrap_or_default();
        if res.is_error == Some(true) {
            return Err(AppError::Security(text));
        }
        if text.contains("用户还没有在桌面端点击确认") {
            return Err(AppError::ApprovalParked(text));
        }
        serde_json::from_str(&text).map_err(|e| AppError::Mcp(e.to_string()))
    }

    #[cfg(test)]
    pub async fn edit_file_for_test(
        &self,
        path: &str,
        old_string: &str,
        new_string: &str,
    ) -> Result<serde_json::Value, AppError> {
        let res = self
            .edit_file(Parameters(EditFileArgs {
                path: path.to_string(),
                old_string: Some(old_string.to_string()),
                new_string: Some(new_string.to_string()),
                replace_all: None,
                edits: None,
                expected_etag: None,
                dry_run: None,
                reason: None,
            }))
            .await
            .map_err(|e| AppError::Mcp(e.message.into_owned()))?;
        Self::parse_tool_result_for_test(res)
    }

    #[cfg(test)]
    pub(crate) async fn list_directory_for_test(
        &self,
        args: ListDirectoryArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.list_directory(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn find_files_for_test(
        &self,
        args: FindFilesArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.find_files(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn search_text_for_test(
        &self,
        args: SearchTextArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.search_text(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn read_files_for_test(
        &self,
        args: ReadFilesArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.read_files(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn manage_job_for_test(
        &self,
        args: ManageJobArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.manage_job(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn read_dropped_file_for_test(
        &self,
        args: ReadDroppedFileArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.read_dropped_file(Parameters(args)).await
    }

    #[cfg(test)]
    pub(crate) async fn run_command_for_test(
        &self,
        args: RunCommandArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.run_command(Parameters(args)).await
    }

    #[cfg(test)]
    pub async fn delete_path_for_test(&self, path: &str) -> Result<serde_json::Value, AppError> {
        let res = self
            .delete_path(Parameters(DeletePathArgs {
                path: path.to_string(),
                reason: None,
            }))
            .await
            .map_err(|e| AppError::Mcp(e.message.into_owned()))?;
        Self::parse_tool_result_for_test(res)
    }

    #[cfg(test)]
    pub async fn move_path_for_test(
        &self,
        from: &str,
        to: &str,
    ) -> Result<serde_json::Value, AppError> {
        let res = self
            .move_path(Parameters(MovePathArgs {
                from: from.to_string(),
                to: to.to_string(),
                reason: None,
            }))
            .await
            .map_err(|e| AppError::Mcp(e.message.into_owned()))?;
        Self::parse_tool_result_for_test(res)
    }
}

#[cfg(test)]
mod extra_tests {
    use super::super::phone::{
        build_phone_control_approval_details, phone_control_requires_approval,
    };
    use super::super::*;
    use crate::fs_ops::edit_engine::{EditEngine, EditHunk};
    use crate::platform::default_driver;
    use crate::security::cmd_guard::RiskLevel;

    #[test]
    fn parses_git_porcelain_summary_with_branch_and_cap() {
        let sample = "## main...origin/main\n M src/a.rs\n?? new.txt\n";
        let v = parse_git_porcelain_summary(sample);
        assert_eq!(v["branch"], "main...origin/main");
        assert_eq!(v["dirty_count"], 2);
        assert_eq!(v["changed_files"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn edit_engine_multi_hunk_applies_atomically_and_rolls_back_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("demo.rs");
        std::fs::write(&p, "fn a() { 1 }\nfn b() { 2 }\n").unwrap();
        let guard = PathGuard::new(dir.path()).unwrap();
        let cp = guard.validate_write("demo.rs").unwrap();

        // Failing 2nd hunk must NOT partially mutate disk
        let bad = EditEngine::preview_and_apply_hunks(
            &cp,
            &[
                EditHunk {
                    old_string: "fn a() { 1 }".into(),
                    new_string: "fn a() { 10 }".into(),
                    replace_all: false,
                },
                EditHunk {
                    old_string: "NOT_PRESENT".into(),
                    new_string: "x".into(),
                    replace_all: false,
                },
            ],
            None,
            false,
        );
        assert!(bad.is_err());
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "fn a() { 1 }\nfn b() { 2 }\n"
        );

        // Valid multi-hunk commits both cleanly in one shot
        let ok = EditEngine::preview_and_apply_hunks(
            &cp,
            &[
                EditHunk {
                    old_string: "fn a() { 1 }".into(),
                    new_string: "fn a() { 10 }".into(),
                    replace_all: false,
                },
                EditHunk {
                    old_string: "fn b() { 2 }".into(),
                    new_string: "fn b() { 20 }".into(),
                    replace_all: false,
                },
            ],
            None,
            false,
        )
        .unwrap();
        assert!(ok.applied);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "fn a() { 10 }\nfn b() { 20 }\n"
        );
        assert!(ok.diff.contains("-fn a() { 1 }"));
        assert!(ok.diff.contains("+fn b() { 20 }"));
    }

    #[test]
    fn canonical_args_hash_and_collect_files_summary_limit_to_5() {
        let a = serde_json::json!({"b": 2, "a": {"y": 1, "x": 0}});
        let b = serde_json::json!({"a": {"x": 0, "y": 1}, "b": 2});
        assert_eq!(canonical_args_hash(&a), canonical_args_hash(&b));

        let c = serde_json::json!({"a": {"x": 0, "y": 2}, "b": 2});
        assert_ne!(canonical_args_hash(&a), canonical_args_hash(&c));

        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("batch");
        std::fs::create_dir_all(&sub).unwrap();
        for i in 1..=8 {
            std::fs::write(sub.join(format!("f{}.txt", i)), "x").unwrap();
        }
        let (preview, total) = collect_target_files_summary(dir.path(), &[sub.as_path()]);
        assert_eq!(preview.len(), 5);
        assert_eq!(total, 8);
    }

    #[test]
    fn build_tool_router_marks_reason_required_for_controlled_tools() {
        let router = AxonMcpService::build_tool_router();
        for controlled in [
            "write_file",
            "edit_file",
            "write_binary_file",
            "delete_path",
            "move_path",
            "run_command",
            "phone_control",
            "window_screenshot",
        ] {
            let route = router.map.get(controlled).expect("controlled tool exists");
            let req = route
                .attr
                .input_schema
                .get("required")
                .and_then(|v| v.as_array())
                .expect("required array");
            assert!(
                req.iter().any(|v| v.as_str() == Some("reason")),
                "{} must require reason in schema",
                controlled
            );
            assert!(
                route
                    .attr
                    .input_schema
                    .get("properties")
                    .and_then(|p| p.get("reason"))
                    .is_some(),
                "{} must define reason property",
                controlled
            );
        }
        // Read-only tools must not require reason
        let read_route = router.map.get("read_file").unwrap();
        let read_req = read_route
            .attr
            .input_schema
            .get("required")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        assert!(!read_req.iter().any(|v| v.as_str() == Some("reason")));
    }

    #[tokio::test]
    async fn parked_retry_returns_non_error_without_denied_or_failed_activity_across_tools() {
        let ws = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("script.ps1"), "Write-Host 1\n").unwrap();
        std::fs::write(ws.path().join("to_del.txt"), "bye\n").unwrap();
        std::fs::write(ws.path().join("to_move.txt"), "mv\n").unwrap();

        let gate = ApprovalGate::new_for_test(
            std::time::Duration::from_millis(20),
            std::time::Duration::from_secs(600),
            std::time::Duration::from_secs(600),
        );
        // No-op sink leaves every approval request pending until park_after (20ms) triggers ParkedRetry.
        let sink: ApprovalSinkFn = Arc::new(|_req| {});
        let checkpoints =
            CheckpointStore::new(&data_dir.path().join("checkpoints"), 10 * 1024 * 1024).unwrap();
        let log_vault = LogVault::new(&data_dir.path().join("logs"), 200).unwrap();
        let jobs = JobManager::new(default_driver());

        let svc = AxonMcpService::new(
            ws.path(),
            false,
            McpToolsPolicy {
                auto_approve_normal_writes: false,
                ..McpToolsPolicy::default()
            },
            gate,
            sink,
            checkpoints,
            jobs,
            log_vault.clone(),
        )
        .unwrap();

        let assert_parked_ok = |res: CallToolResult, name: &str| {
            assert_ne!(
                res.is_error,
                Some(true),
                "{name} must not set is_error=true"
            );
            let v = serde_json::to_value(&res).unwrap();
            assert_ne!(v.get("isError").and_then(|x| x.as_bool()), Some(true));
            let txt = v["content"][0]["text"].as_str().unwrap_or("");
            assert!(
                txt.contains("用户还没有在桌面端点击确认"),
                "{name} missing retry prompt, got: {txt}"
            );
            assert!(
                !txt.to_ascii_lowercase().contains("mcp error:"),
                "{name} must not contain 'mcp error:' prefix, got: {txt}"
            );
        };

        let r_write = svc
            .write_file(Parameters(WriteFileArgs {
                path: "new.ps1".into(),
                content: "Write-Host 2".into(),
                expected_etag: None,
                reason: Some("写入脚本测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_write, "write_file");

        let r_edit = svc
            .edit_file(Parameters(EditFileArgs {
                path: "script.ps1".into(),
                old_string: Some("Write-Host 1".into()),
                new_string: Some("Write-Host 2".into()),
                edits: None,
                replace_all: None,
                expected_etag: None,
                dry_run: None,
                reason: Some("修改脚本测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_edit, "edit_file");

        let r_bin = svc
            .write_binary_file(Parameters(WriteBinaryFileArgs {
                path: "blob.bin".into(),
                base64_data: "AQID".into(),
                append: None,
                chunk_token: None,
                reason: Some("写入二进制测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_bin, "write_binary_file");

        let r_del = svc
            .delete_path(Parameters(DeletePathArgs {
                path: "to_del.txt".into(),
                reason: Some("删除测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_del, "delete_path");

        let r_move = svc
            .move_path(Parameters(MovePathArgs {
                from: "to_move.txt".into(),
                to: "moved.txt".into(),
                reason: Some("移动测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_move, "move_path");

        let r_cmd = svc
            .run_command(Parameters(RunCommandArgs {
                command: "git reset --hard".into(),
                cwd: None,
                background: None,
                reason: Some("危险命令测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_cmd, "run_command");

        let r_phone = svc
            .phone_control(Parameters(PhoneControlArgs {
                serial: None,
                action: "tap".into(),
                x: Some(10),
                y: Some(20),
                x2: None,
                y2: None,
                text: None,
                key: None,
                package: None,
                reason: Some("手机点击测试".into()),
            }))
            .await
            .unwrap();
        assert_parked_ok(r_phone, "phone_control");

        let acts = log_vault.list_activities(&svc.current_workspace().workspace_id);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a.status, ActivityStatus::Denied | ActivityStatus::Failed)),
            "ParkedRetry must not log Denied or Failed activities: {:?}",
            acts
        );
    }

    #[tokio::test]
    async fn phone_control_input_never_auto_approves_and_exposes_text_in_approval_card() {
        let ws = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();

        let approval_gate = ApprovalGate::new_for_test(
            std::time::Duration::from_secs(5),
            std::time::Duration::from_secs(600),
            std::time::Duration::from_secs(600),
        );
        let captured = Arc::new(std::sync::Mutex::new(Vec::<ApprovalRequest>::new()));
        let cap_clone = Arc::clone(&captured);
        let gate_clone = approval_gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            cap_clone.lock().unwrap().push(req.clone());
            gate_clone.resolve(&req.id, false, false);
        });
        let checkpoints =
            CheckpointStore::new(&data_dir.path().join("checkpoints"), 10 * 1024 * 1024).unwrap();
        let log_vault = LogVault::new(&data_dir.path().join("logs"), 200).unwrap();
        let jobs = JobManager::new(default_driver());

        let svc = AxonMcpService::new(
            ws.path(),
            false,
            McpToolsPolicy {
                auto_approve_normal_writes: true,
                ..McpToolsPolicy::default()
            },
            approval_gate,
            sink,
            checkpoints,
            jobs,
            log_vault,
        )
        .unwrap();

        assert!(phone_control_requires_approval(true, "input"));
        assert!(phone_control_requires_approval(true, "open_app"));
        assert!(phone_control_requires_approval(true, " input "));
        assert!(phone_control_requires_approval(true, " open_app\t"));
        assert!(phone_control_requires_approval(true, "\nINPUT\r "));
        assert!(!phone_control_requires_approval(true, "tap"));
        assert!(!phone_control_requires_approval(true, " tap "));

        let ws_padded = PhoneControlArgs {
            serial: None,
            action: " input ".into(),
            x: None,
            y: None,
            x2: None,
            y2: None,
            text: Some("preview_alpha_text".into()),
            key: None,
            package: None,
            reason: None,
        };
        let (ws_facts, ws_detail) = build_phone_control_approval_details(&ws_padded);
        assert!(ws_facts.risk_reason.contains("preview_alpha_text"));
        assert!(ws_detail.contains("action=input,"));
        assert!(ws_facts.action_label.contains("（input）"));

        svc.inner
            .approval_gate
            .trust_workspace(&svc.current_workspace().workspace_id);
        let payload = "hi$(id>/data/local/tmp/pwn);测试|sh";
        let res = svc
            .phone_control(Parameters(PhoneControlArgs {
                serial: None,
                action: "input".into(),
                x: None,
                y: None,
                x2: None,
                y2: None,
                text: Some(payload.into()),
                key: None,
                package: None,
                reason: Some("在手机输入框打字".into()),
            }))
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true), "rejected input must return tool_err");

        let res_padded_input = svc
            .phone_control(Parameters(PhoneControlArgs {
                serial: None,
                action: " input ".into(),
                x: None,
                y: None,
                x2: None,
                y2: None,
                text: Some(payload.into()),
                key: None,
                package: None,
                reason: Some("带空格 action 输入测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(
            res_padded_input.is_error,
            Some(true),
            "rejected padded ' input ' must return tool_err"
        );

        let res_padded_open = svc
            .phone_control(Parameters(PhoneControlArgs {
                serial: None,
                action: " open_app\t".into(),
                x: None,
                y: None,
                x2: None,
                y2: None,
                text: None,
                key: None,
                package: Some("com.example.demo".into()),
                reason: Some("带制表符 action 打开应用测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(
            res_padded_open.is_error,
            Some(true),
            "rejected padded ' open_app\\t' must return tool_err"
        );

        let reqs = captured.lock().unwrap();
        assert_eq!(
            reqs.len(),
            3,
            "input, padded ' input ', and padded ' open_app\\t' must all prompt even with auto_approve_normal_writes=true"
        );
        for req in reqs.iter() {
            assert!(matches!(&req.kind, ApprovalKind::PhoneSensitive(_)));
            assert!(!req.allow_session_grant);
            assert_eq!(req.verified_facts.risk_level, RiskLevel::Yellow);
        }
        for idx in [0usize, 1usize] {
            let req = &reqs[idx];
            let raw_cmd = req.verified_facts.raw_command.as_deref().unwrap_or("");
            assert!(
                raw_cmd.contains(payload),
                "raw_command must expose text payload: {}",
                raw_cmd
            );
            assert!(
                req.detail.contains(payload),
                "detail must expose text payload: {}",
                req.detail
            );
            assert!(
                req.verified_facts.risk_reason.contains(payload),
                "risk_reason must expose text payload: {}",
                req.verified_facts.risk_reason
            );
        }
        assert!(
            reqs[2]
                .verified_facts
                .risk_reason
                .contains("com.example.demo"),
            "padded open_app must expose package name: {}",
            reqs[2].verified_facts.risk_reason
        );
    }

    #[tokio::test]
    async fn post_approval_recheck_blocks_write_after_readonly_or_workspace_switch() {
        let ws1 = tempfile::tempdir().unwrap();
        let ws2 = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        std::fs::write(ws1.path().join("note.txt"), "before").unwrap();

        let gate = ApprovalGate::new_for_test(
            std::time::Duration::from_secs(5),
            std::time::Duration::from_secs(600),
            std::time::Duration::from_secs(600),
        );
        let checkpoints =
            CheckpointStore::new(&data_dir.path().join("checkpoints"), 10 * 1024 * 1024).unwrap();
        let log_vault = LogVault::new(&data_dir.path().join("logs"), 200).unwrap();
        let jobs = JobManager::new(default_driver());

        let svc = Arc::new(
            AxonMcpService::new(
                ws1.path(),
                false,
                McpToolsPolicy {
                    auto_approve_normal_writes: false,
                    ..McpToolsPolicy::default()
                },
                gate.clone(),
                Arc::new(|_| {}),
                checkpoints.clone(),
                jobs,
                log_vault,
            )
            .unwrap(),
        );

        // 1. Toggle workspace read-only WHILE approval is pending, then approve -> write MUST be blocked
        let svc_ro = Arc::clone(&svc);
        let gate_ro = gate.clone();
        let sink_ro: ApprovalSinkFn = Arc::new(move |req| {
            svc_ro.set_read_only(true);
            gate_ro.resolve(&req.id, true, false);
        });
        svc.set_approval_sink(sink_ro);
        let res_ro = svc
            .write_file(Parameters(WriteFileArgs {
                path: "note.txt".into(),
                content: "after-ro".into(),
                expected_etag: None,
                reason: Some("只读切换竞态测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(res_ro.is_error, Some(true));
        assert_eq!(
            std::fs::read_to_string(ws1.path().join("note.txt")).unwrap(),
            "before"
        );

        // 2. Switch workspace WHILE approval is pending, then approve -> write MUST be blocked
        svc.set_read_only(false);
        let ws2_guard = Arc::new(PathGuard::new(ws2.path()).unwrap());
        let ws2_id = compute_workspace_id(ws2_guard.canonical_root());
        let svc_sw = Arc::clone(&svc);
        let gate_sw = gate.clone();
        let sink_sw: ApprovalSinkFn = Arc::new(move |req| {
            svc_sw.swap_workspace(Arc::clone(&ws2_guard), ws2_id.clone(), false);
            gate_sw.resolve(&req.id, true, false);
        });
        svc.set_approval_sink(sink_sw);
        let res_sw = svc
            .write_file(Parameters(WriteFileArgs {
                path: "note.txt".into(),
                content: "after-switch".into(),
                expected_etag: None,
                reason: Some("切换文件夹竞态测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(res_sw.is_error, Some(true));
        assert_eq!(
            std::fs::read_to_string(ws1.path().join("note.txt")).unwrap(),
            "before"
        );
        assert!(!ws2.path().join("note.txt").exists());
    }

    #[tokio::test]
    async fn tool_results_append_isolated_owner_notes_for_matching_client_tag_only() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("a.txt"), "hello").unwrap();
        let svc = AxonMcpService::new_for_test(ws.path());
        assert_eq!(svc.list_tool_names().len(), 31);
        assert!(svc.list_tool_names().contains(&"window_screenshot"));
        assert!(svc.list_tool_names().contains(&"code_outline"));
        assert!(svc.list_tool_names().contains(&"ask_user_choice"));
        assert!(svc.list_tool_names().contains(&"gemini_dispatch"));
        assert!(svc.list_tool_names().contains(&"worktree_sandbox"));

        let notes = svc.owner_notes();
        notes.enqueue(Some("gemini"), "Gemini 注意看这里".into(), "steer", "owner");
        notes.enqueue(Some("muse"), "Muse 专属便签".into(), "note", "owner");

        let res_gem = REQUEST_CLIENT_TAG
            .scope(Some("gemini".to_string()), async {
                svc.read_file(Parameters(ReadFileArgs {
                    path: "a.txt".into(),
                    start_line: None,
                    end_line: None,
                    if_none_match: None,
                }))
                .await
                .unwrap()
            })
            .await;
        assert_eq!(res_gem.content.len(), 2);
        let extra = res_gem.content[1].as_text().unwrap().text.clone();
        let parsed: serde_json::Value = serde_json::from_str(&extra).unwrap();
        assert_eq!(parsed["_owner_messages"][0]["text"], "Gemini 注意看这里");

        // Muse's note must still be intact and NOT delivered to default/None caller
        let res_default = svc
            .read_file(Parameters(ReadFileArgs {
                path: "a.txt".into(),
                start_line: None,
                end_line: None,
                if_none_match: None,
            }))
            .await
            .unwrap();
        assert_eq!(res_default.content.len(), 1);
        assert_eq!(notes.pending_count(), 1);
    }

    #[tokio::test]
    async fn move_path_failure_discards_ghost_checkpoint() {
        let ws = tempfile::tempdir().unwrap();
        let data_dir = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("src.txt"), "hi").unwrap();
        std::fs::create_dir_all(ws.path().join("existing_dir")).unwrap();

        let gate = ApprovalGate::new_for_test(
            std::time::Duration::from_secs(5),
            std::time::Duration::from_secs(600),
            std::time::Duration::from_secs(600),
        );
        let gate_cb = gate.clone();
        let sink: ApprovalSinkFn = Arc::new(move |req| {
            gate_cb.resolve(&req.id, true, false);
        });
        let checkpoints =
            CheckpointStore::new(&data_dir.path().join("checkpoints"), 10 * 1024 * 1024).unwrap();
        let log_vault = LogVault::new(&data_dir.path().join("logs"), 200).unwrap();
        let jobs = JobManager::new(default_driver());

        let svc = AxonMcpService::new(
            ws.path(),
            false,
            McpToolsPolicy::default(),
            gate,
            sink,
            checkpoints.clone(),
            jobs,
            log_vault,
        )
        .unwrap();
        let ws_id = svc.current_workspace().workspace_id;

        // Moving a file over an existing directory fails on fs::rename and must discard checkpoint
        let res = svc
            .move_path(Parameters(MovePathArgs {
                from: "src.txt".into(),
                to: "existing_dir".into(),
                reason: Some("失败回滚测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(res.is_error, Some(true));
        assert!(checkpoints.list_recent_entries(&ws_id, 10).is_empty());
    }
}
