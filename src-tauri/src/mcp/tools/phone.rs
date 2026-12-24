use crate::log_vault::ActivityStatus;
use crate::security::{
    approval::{ApprovalFingerprint, ApprovalKind, VerifiedApprovalFacts},
    cmd_guard::RiskLevel,
};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{
    model::{CallToolResult, ContentBlock},
    ErrorData,
};

use super::{
    hash_serialized_args, normalize_ai_reason, LingoMcpService, PhoneControlArgs, PhoneScreenArgs,
    WindowScreenshotArgs,
};

impl LingoMcpService {
    pub(super) async fn handle_phone_adb_status(&self) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "phone_adb_status");
        let bin_dir = self
            .inner
            .data_bin_dir
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let status = tokio::task::spawn_blocking(move || {
            crate::hub::inspect_phone_adb(bin_dir.as_deref())
        })
        .await
        .unwrap_or_else(|_| crate::hub::PhoneAdbStatus {
            adb_installed: false,
            adb_path: None,
            scrcpy_installed: false,
            devices: Vec::new(),
            hint: "ADB 状态探测失败".to_string(),
        });
        let val = serde_json::to_value(&status).unwrap_or_default();
        self.finish_json("phone_adb_status", 0, val, false, 0)
    }

    pub(super) async fn handle_phone_screen(
        &self,
        args: PhoneScreenArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "phone_screen");
        let bin_dir = self
            .inner
            .data_bin_dir
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let serial = args.serial.clone();
        let include_shot = args.include_screenshot.unwrap_or(false);
        let res = tokio::task::spawn_blocking(move || {
            crate::hub::phone_inspect_screen(bin_dir.as_deref(), serial.as_deref(), include_shot)
        })
        .await;
        match res {
            Ok(Ok(screen)) => {
                let val = serde_json::to_value(&screen).unwrap_or_default();
                self.finish_json("phone_screen", 0, val, false, 0)
            }
            Ok(Err(e)) => self.tool_err_with_notes(e.to_string()),
            Err(e) => self.tool_err_with_notes(e.to_string()),
        }
    }

    pub(super) async fn handle_phone_control(
        &self,
        mut args: PhoneControlArgs,
    ) -> Result<CallToolResult, ErrorData> {
        args.action = args.action.trim().to_ascii_lowercase();
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "phone_control");
        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.tool_err_with_notes(e.to_string());
        }
        let fp = ApprovalFingerprint {
            workspace_id: ws.workspace_id.clone(),
            tool_name: "phone_control".to_string(),
            canonical_args_hash: hash_serialized_args(&args),
        };
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let auto_ok = {
            let pol = self
                .inner
                .policy
                .read()
                .unwrap_or_else(|p| p.into_inner());
            !phone_control_requires_approval(pol.auto_approve_normal_writes, &args.action)
        };
        if !auto_ok {
            let (facts, detail) = build_phone_control_approval_details(&args);
            let sensitive = matches!(args.action.as_str(), "input" | "open_app");
            if let Err(e) = self
                .request_approval_inner(
                    &ws,
                    if sensitive {
                        ApprovalKind::PhoneSensitive(args.action.clone())
                    } else {
                        ApprovalKind::Command(RiskLevel::Yellow)
                    },
                    format!("手机遥控请求：{}", args.action),
                    detail,
                    None,
                    !sensitive,
                    None,
                    None,
                    ai_reason,
                    facts,
                    Some(fp),
                )
                .await
            {
                if let AppError::ApprovalParked(msg) = e {
                    return Ok(self.append_owner_notes_block(CallToolResult::success(vec![
                        ContentBlock::text(msg),
                    ])));
                }
                return self.tool_err_with_notes(e.to_string());
            }
            if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                return self.tool_err_with_notes(e.to_string());
            }
        }
        let bin_dir = self
            .inner
            .data_bin_dir
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let act = args.action.clone();
        let serial = args.serial.clone();
        let (x, y, x2, y2) = (args.x, args.y, args.x2, args.y2);
        let text = args.text.clone();
        let key = args.key.clone();
        let pkg = args.package.clone();
        let res = tokio::task::spawn_blocking(move || {
            crate::hub::phone_execute_action(
                bin_dir.as_deref(),
                serial.as_deref(),
                &act,
                x,
                y,
                x2,
                y2,
                text.as_deref(),
                key.as_deref(),
                pkg.as_deref(),
            )
        })
        .await;
        match res {
            Ok(Ok(msg)) => {
                self.emit_progress(format!("手机操控：{}", args.action), "done", 2400);
                self.finish_json(
                    "phone_control",
                    0,
                    serde_json::json!({ "ok": true, "message": msg }),
                    true,
                    0,
                )
            }
            Ok(Err(e)) => self.tool_err_with_notes(e.to_string()),
            Err(e) => self.tool_err_with_notes(e.to_string()),
        }
    }

    pub(super) async fn handle_window_screenshot(
        &self,
        args: WindowScreenshotArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "window_screenshot");
        let args_tokens = estimate_tokens(&args.title);
        if self.inner.approval_gate.is_kill_switched() {
            return self.finish_err(
                &ws,
                "window_screenshot",
                args_tokens,
                "已开启断开保护，已拦截窗口截屏请求",
                Some(ActivityStatus::Denied),
            );
        }
        let locked = match crate::mcp::window_capture::find_and_lock_window(&args.title) {
            Ok(id) => id,
            Err(e) => {
                let st = if matches!(e, AppError::Security(_)) {
                    ActivityStatus::Denied
                } else {
                    ActivityStatus::Failed
                };
                return self.finish_err(&ws, "window_screenshot", args_tokens, e, Some(st));
            }
        };

        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let facts = VerifiedApprovalFacts {
            action_label: "截取单个可见窗口画面".to_string(),
            files_preview: vec![locked.process_name.clone()],
            total_files: 1,
            risk_level: RiskLevel::Red,
            risk_reason: "截屏画面将发送给云端 AI，请确认该窗口中不含密码或隐私内容".to_string(),
            raw_command: None,
            raw_diff: None,
        };
        if let Err(e) = self
            .request_approval_inner(
                &ws,
                ApprovalKind::WindowScreenshot,
                format!("窗口截屏请求: {}", locked.actual_title),
                format!(
                    "窗口标题: {} | 进程: {}",
                    locked.actual_title, locked.process_name
                ),
                None,
                false,
                None,
                None,
                ai_reason,
                facts,
                None,
            )
            .await
        {
            return self.finish_app_err(
                &ws,
                "window_screenshot",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        if self.inner.approval_gate.is_kill_switched() {
            return self.finish_err(
                &ws,
                "window_screenshot",
                args_tokens,
                "已开启断开保护，已取消窗口截屏",
                Some(ActivityStatus::Denied),
            );
        }

        let locked_title = locked.actual_title.clone();
        let res = tokio::task::spawn_blocking(move || {
            crate::mcp::window_capture::capture_window_locked(&locked)
        })
        .await;
        match res {
            Ok(Ok(img)) => {
                self.record_activity(
                    &ws,
                    "window_screenshot",
                    format!(
                        "captured window '{}' ({}x{}, {} bytes)",
                        locked_title, img.width, img.height, img.bytes_len
                    ),
                    ActivityStatus::Success,
                    None,
                    None,
                );
                self.emit_progress("窗口截屏完成", "read", 2400);
                Ok(self.append_owner_notes_block(CallToolResult::success(vec![
                    ContentBlock::image(img.base64_data, img.mime_type),
                ])))
            }
            Ok(Err(e)) => self.finish_err(
                &ws,
                "window_screenshot",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
            Err(e) => self.finish_err(
                &ws,
                "window_screenshot",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
        }
    }
}

pub(super) fn phone_control_requires_approval(
    auto_approve_normal_writes: bool,
    action: &str,
) -> bool {
    let normalized = action.trim();
    if normalized.eq_ignore_ascii_case("open_app") || normalized.eq_ignore_ascii_case("input") {
        return true;
    }
    !auto_approve_normal_writes
}

fn truncate_phone_text_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{}…(已截断)", prefix)
    } else {
        prefix
    }
}

pub(super) fn build_phone_control_approval_details(
    args: &PhoneControlArgs,
) -> (VerifiedApprovalFacts, String) {
    let action_norm = args.action.trim();
    let text_summary = args.text.as_deref().map(|raw| {
        let redacted = crate::log_vault::redact_str(raw);
        truncate_phone_text_chars(&redacted, 160)
    });
    let text_disp = text_summary.as_deref().unwrap_or("-");
    let risk_reason = if action_norm.eq_ignore_ascii_case("open_app") {
        format!(
            "将在手机上打开应用：{}",
            args.package.as_deref().unwrap_or("指定应用")
        )
    } else if action_norm.eq_ignore_ascii_case("input") {
        format!("将在手机当前输入框输入文本：{}", text_disp)
    } else {
        "会在已连接的手机上执行点击、滑动或按键操作".to_string()
    };
    let raw_command = format!(
        "action={} key={:?} package={:?} text={:?}",
        action_norm, args.key, args.package, text_summary
    );
    let detail = format!(
        "云端 AI 请求操控已连接手机：action={}, key={:?}, pkg={:?}, text={:?}",
        action_norm, args.key, args.package, text_summary
    );
    let facts = VerifiedApprovalFacts {
        action_label: format!("控制已连接的手机（{}）", action_norm),
        files_preview: Vec::new(),
        total_files: 0,
        risk_level: RiskLevel::Yellow,
        risk_reason,
        raw_command: Some(raw_command),
        raw_diff: None,
    };
    (facts, detail)
}
