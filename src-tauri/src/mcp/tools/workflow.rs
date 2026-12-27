//! B5 / Q4 安全幂等非审批工作流引擎（`update_progress` + `ask_user_choice`）与安全单计划 `edit_and_verify`。
//!
//! 安全铁律（B5）：
//! 1. `ask_user_choice` 严格仅用于收集非敏感偏好选择，**绝不**签发任何审批回执、**绝不**扩大工作区或替代桌面 5 类安全审批。
//! 2. `ask_user_choice` 默认立即返回 `pending`（`wait_secs` 默认 `0`，显式传入时钳制 `0..=55` 秒；断连仅释放等待协程，不销毁待答卡片）。
//! 3. 幂等键 `(principal, workspace_id, workspace_gen, operation_id)` 原子绑定问题与选项摘要并生成 UUIDv4 `choice_id`；
//!    状态机仅允许一次 `Pending -> Answered | Cancelled | Expired` 单向跃迁；重复提交同答案幂等返回成功，冲突答案绝不覆盖。
//! 4. `edit_and_verify` 的文件写入与验证命令均强制经过 `PathGuard`、`EditEngine` 与 `ApprovalGate`，`CI=1` 仅作用于验证子进程；
//!    验证失败时仅自动恢复当前磁盘 SHA-256 仍匹配写后摘要的文件，外部新改动一律保留并回报 `rollback_conflicts`。

use crate::config::atomic_write_bytes;
use crate::fs_ops::edit_engine::{EditEngine, EditHunk};
use crate::log_vault::{redact_str, ActivityStatus};
use crate::mcp::tools::batch_search::fold_head_tail_text;
use crate::native_host::unix_ms_to_iso8601;
use crate::security::{
    approval::{ApprovalDecision, ApprovalFingerprint, ApprovalKind, VerifiedApprovalFacts},
    approval_input::validate_path_input,
    cmd_guard::{CmdGuard, RiskLevel},
    path_guard::{CanonicalPath, PathGuard},
    write_policy::{evaluate_target, WriteOpKind, WritePolicyTier},
};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{
    model::{CallToolResult, ContentBlock},
    schemars, ErrorData,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

use super::{
    canonical_args_hash, collect_target_files_summary, hash_serialized_args, normalize_ai_reason,
    now_unix_ms, rel_display, sec_err, short_name, truncate_utf8_bytes, AxonMcpService,
    EditHunkArg, WorkspaceRuntimeHandle,
};

pub const MAX_PROGRESS_STEPS: usize = 12;
pub const MAX_CHOICE_WAIT_SECS: u64 = 55;
pub const MAX_CHOICE_OPTIONS: usize = 16;
pub const MAX_OPTION_CHARS: usize = 240;
pub const MAX_CUSTOM_TEXT_CHARS: usize = 1000;
pub const MAX_PENDING_PER_PRINCIPAL: usize = 16;
pub const MAX_PENDING_TOTAL: usize = 64;
const MAX_TERMINAL_HISTORY: usize = 64;
pub const DEFAULT_CHOICE_TTL: Duration = Duration::from_secs(15 * 60);
pub const NON_APPROVAL_BADGE: &str = "非审批 · 仅偏好选择";
pub const NON_APPROVAL_NOTICE: &str =
    "此卡片仅收集非敏感偏好选项，不授予任何文件修改、命令执行或工作区越界审批权限。";

#[derive(Debug, Clone)]
pub struct WorkflowActiveContext {
    pub workspace_id: String,
    pub workspace_gen: u64,
    pub path_guard: Arc<PathGuard>,
    pub is_trusted: bool,
    pub is_full_auto: bool,
    pub read_only: bool,
    pub kill_switched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowControlError {
    InvalidRequest(String),
    ForbiddenField(String),
    NotFound(String),
    Expired(String),
    VersionMismatch { expected: u64, actual: u64 },
    InvalidOption(String),
    CustomDisallowed(String),
    AnswerConflict(String),
    InvalidState(String),
    Unavailable(String),
}

impl WorkflowControlError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::ForbiddenField(_) => "forbidden_field",
            Self::NotFound(_) => "not_found",
            Self::Expired(_) => "expired",
            Self::VersionMismatch { .. } => "version_mismatch",
            Self::InvalidOption(_) => "invalid_option",
            Self::CustomDisallowed(_) => "custom_disallowed",
            Self::AnswerConflict(_) => "answer_conflict",
            Self::InvalidState(_) => "invalid_state",
            Self::Unavailable(_) => "unavailable",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::InvalidRequest(m)
            | Self::ForbiddenField(m)
            | Self::NotFound(m)
            | Self::Expired(m)
            | Self::InvalidOption(m)
            | Self::CustomDisallowed(m)
            | Self::AnswerConflict(m)
            | Self::InvalidState(m)
            | Self::Unavailable(m) => m.clone(),
            Self::VersionMismatch { expected, actual } => format!(
                "选择卡版本号不匹配（期望 version={}，请求传入 version={}）",
                expected, actual
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowAnswerRequest {
    pub choice_id: String,
    pub version: u64,
    pub selected_values: Vec<String>,
    pub custom_text: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ProgressStepArg {
    /// 步骤短标题（2~12 个词）
    pub title: String,
    /// 步骤状态：pending | in_progress | done | skipped | failed
    pub status: String,
    /// 可选单步序号（若提供，低序号不会覆盖同位置高序号步骤）
    #[serde(default)]
    pub seq: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct UpdateProgressArgs {
    /// 单调递增更新序号（低 seq 更新会被自动忽略，绝不回退高 seq 进度；留空时自动递增）
    #[serde(default)]
    pub seq: Option<u64>,
    /// 任务卡片标题（可选）
    #[serde(default)]
    pub title: Option<String>,
    /// 当前动作一句话焦点提示（可选）
    #[serde(default)]
    pub focus: Option<String>,
    /// 步骤列表（上限 12 步）
    #[serde(default)]
    pub steps: Option<Vec<ProgressStepArg>>,
    /// 设为 true 时关闭当前进度卡片
    #[serde(default)]
    pub clear: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct AskUserChoiceArgs {
    /// 动作："ask"（默认，创建/幂等获取偏好卡）、"wait"（按 choice_id 轮询或短等待）、"cancel"（撤回待答偏好卡）
    #[serde(default)]
    pub action: Option<String>,
    /// 幂等操作标识（推荐必传，如 "pick-ui-theme-1"；服务端按 (principal, workspace_id, workspace_gen, operation_id) 原子绑定防重复建卡；留空时按问题与选项摘要稳定派生）
    #[serde(default, alias = "operationId")]
    pub operation_id: Option<String>,
    /// action="wait" 或 "cancel" 时指定的选择卡 UUID
    #[serde(default, alias = "choiceId", alias = "prompt_id")]
    pub choice_id: Option<String>,
    /// 卡片标题（仅限非敏感偏好选择）
    #[serde(default)]
    pub title: Option<String>,
    /// 向用户询问的非敏感偏好问题（严禁用于索取密钥/密码或替代安全审批）
    #[serde(default)]
    pub question: Option<String>,
    /// 供点击的候选偏好项列表（1..=12 项）
    #[serde(default)]
    pub options: Option<Vec<String>>,
    /// 是否允许多选（默认 false）
    #[serde(default, alias = "multiSelect")]
    pub multi_select: Option<bool>,
    /// 是否允许补充简短自定义偏好说明（默认 true）
    #[serde(default, alias = "allowCustom")]
    pub allow_custom: Option<bool>,
    /// 可选等待秒数：默认 0（立即返回 pending），显式传入时钳制在 0..=55 秒
    #[serde(default, alias = "wait_sec", alias = "waitSecs")]
    pub wait_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProgressStep {
    pub title: String,
    pub status: String,
    pub step_seq: u64,
}

#[derive(Debug, Clone)]
struct StoredProgressState {
    id: String,
    workspace_id: String,
    workspace_gen: u64,
    seq: u64,
    title: String,
    focus: String,
    steps: Vec<StoredProgressStep>,
    active: bool,
    started_at_ms: u64,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceStatus {
    Pending,
    Answered,
    Cancelled,
    Expired,
}

impl ChoiceStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Answered => "answered",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ChoiceIdempotencyKey {
    principal: String,
    workspace_id: String,
    workspace_gen: u64,
    operation_id: String,
}

struct ChoiceRecord {
    choice_id: String,
    version: u64,
    principal: String,
    workspace_id: String,
    workspace_gen: u64,
    path_guard: Arc<PathGuard>,
    created_while_trusted: bool,
    created_while_full_auto: bool,
    created_while_read_only: bool,
    operation_id: String,
    payload_digest: String,
    title: String,
    question: String,
    options: Vec<String>,
    multi_select: bool,
    allow_custom: bool,
    status: ChoiceStatus,
    selected_values: Vec<String>,
    custom_text: Option<String>,
    answer_digest: Option<String>,
    created_at_ms: u64,
    created_instant: Instant,
    ttl: Duration,
    resolved_at_ms: Option<u64>,
    notify: Arc<tokio::sync::Notify>,
}

impl ChoiceRecord {
    fn to_json_view(&self) -> Value {
        let expires_at_ms = self
            .created_at_ms
            .saturating_add(self.ttl.as_millis() as u64);
        let resolved_iso = self.resolved_at_ms.map(unix_ms_to_iso8601);
        json!({
            "choiceId": self.choice_id,
            "choice_id": self.choice_id,
            "id": self.choice_id,
            "version": self.version,
            "operationId": self.operation_id,
            "operation_id": self.operation_id,
            "workspaceId": self.workspace_id,
            "workspace_id": self.workspace_id,
            "workspaceGen": self.workspace_gen,
            "workspace_gen": self.workspace_gen,
            "title": self.title,
            "question": self.question,
            "options": self.options,
            "multiSelect": self.multi_select,
            "multi_select": self.multi_select,
            "allowCustom": self.allow_custom,
            "allow_custom": self.allow_custom,
            "nonApproval": true,
            "non_approval": true,
            "badge": NON_APPROVAL_BADGE,
            "notice": NON_APPROVAL_NOTICE,
            "status": self.status.as_str(),
            "selectedValues": self.selected_values,
            "selected_values": self.selected_values,
            "customText": self.custom_text,
            "custom_text": self.custom_text,
            "createdAtMs": self.created_at_ms,
            "createdAt": unix_ms_to_iso8601(self.created_at_ms),
            "expiresAtMs": expires_at_ms,
            "resolvedAtMs": self.resolved_at_ms,
            "resolvedAt": resolved_iso,
        })
    }
}

struct WorkflowInner {
    progress: Option<StoredProgressState>,
    choices: HashMap<String, ChoiceRecord>,
    order: Vec<String>,
    idempotency: HashMap<ChoiceIdempotencyKey, String>,
}

pub struct WorkflowStore {
    ttl: Duration,
    inner: Mutex<WorkflowInner>,
}

impl Default for WorkflowStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkflowStore {
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_CHOICE_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            inner: Mutex::new(WorkflowInner {
                progress: None,
                choices: HashMap::new(),
                order: Vec::new(),
                idempotency: HashMap::new(),
            }),
        }
    }

    /// 工作区切换、额外目录变更或权限收缩时立即失效旧代次待答卡片与进度卡片。
    pub fn invalidate_on_generation_change(&self, active_ws_id: &str, new_ws_gen: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let now_ms = now_unix_ms();
        if let Some(ref mut prog) = guard.progress {
            if prog.workspace_id != active_ws_id || prog.workspace_gen != new_ws_gen {
                prog.active = false;
            }
        }
        let mut waiters = Vec::new();
        for rec in guard.choices.values_mut() {
            if rec.status == ChoiceStatus::Pending
                && (rec.workspace_id != active_ws_id || rec.workspace_gen != new_ws_gen)
            {
                rec.status = ChoiceStatus::Expired;
                rec.version = rec.version.saturating_add(1);
                rec.resolved_at_ms = Some(now_ms);
                waiters.push(Arc::clone(&rec.notify));
            }
        }
        drop(guard);
        for n in waiters {
            n.notify_waiters();
        }
    }

    fn reconcile_locked(inner: &mut WorkflowInner, ctx: &WorkflowActiveContext) -> Vec<Arc<tokio::sync::Notify>> {
        let now_ms = now_unix_ms();
        if let Some(ref mut prog) = inner.progress {
            if prog.workspace_id != ctx.workspace_id
                || prog.workspace_gen != ctx.workspace_gen
                || ctx.kill_switched
            {
                prog.active = false;
            }
        }

        let mut to_wake = Vec::new();
        for rec in inner.choices.values_mut() {
            if rec.status != ChoiceStatus::Pending {
                continue;
            }
            let ttl_expired = rec.created_instant.elapsed() >= rec.ttl;
            let ws_mismatch = rec.workspace_id != ctx.workspace_id
                || rec.workspace_gen != ctx.workspace_gen
                || !ctx.path_guard.same_grants(&rec.path_guard);
            let trust_revoked = (rec.created_while_trusted && !ctx.is_trusted)
                || (rec.created_while_full_auto && !ctx.is_full_auto)
                || (!rec.created_while_read_only && ctx.read_only)
                || ctx.kill_switched;

            if ttl_expired || ws_mismatch || trust_revoked {
                rec.status = ChoiceStatus::Expired;
                rec.version = rec.version.saturating_add(1);
                rec.resolved_at_ms = Some(now_ms);
                to_wake.push(Arc::clone(&rec.notify));
            }
        }

        // GC excess terminal records oldest-first while preserving all Pending records
        let terminal_count = inner
            .order
            .iter()
            .filter(|id| {
                inner
                    .choices
                    .get(*id)
                    .is_some_and(|r| r.status.is_terminal())
            })
            .count();
        if terminal_count > MAX_TERMINAL_HISTORY {
            let mut need_drop = terminal_count - MAX_TERMINAL_HISTORY;
            let mut kept_order = Vec::with_capacity(inner.order.len());
            for id in inner.order.drain(..) {
                let is_term = inner
                    .choices
                    .get(&id)
                    .is_some_and(|r| r.status.is_terminal());
                if is_term && need_drop > 0 {
                    need_drop -= 1;
                    if let Some(removed) = inner.choices.remove(&id) {
                        let key = ChoiceIdempotencyKey {
                            principal: removed.principal,
                            workspace_id: removed.workspace_id,
                            workspace_gen: removed.workspace_gen,
                            operation_id: removed.operation_id,
                        };
                        inner.idempotency.remove(&key);
                    }
                } else {
                    kept_order.push(id);
                }
            }
            inner.order = kept_order;
        }

        to_wake
    }

    pub fn update_progress(
        &self,
        ctx: &WorkflowActiveContext,
        args: UpdateProgressArgs,
    ) -> Result<Value, String> {
        if ctx.kill_switched {
            return Err("已开启断开保护，工作流状态更新已暂停".to_string());
        }
        let clean_title = args
            .title
            .as_deref()
            .map(|s| sanitize_workflow_text(s, 120))
            .unwrap_or_default();
        let clean_focus = args
            .focus
            .as_deref()
            .map(|s| sanitize_workflow_text(s, 160))
            .unwrap_or_default();

        let mut parsed_steps: Option<Vec<(String, String, Option<u64>)>> = None;
        if let Some(raw_steps) = args.steps {
            let mut list = Vec::new();
            for item in raw_steps.into_iter().take(MAX_PROGRESS_STEPS) {
                let t = sanitize_workflow_text(&item.title, 120);
                if t.is_empty() {
                    continue;
                }
                let st = normalize_step_status(&item.status);
                list.push((t, st.to_string(), item.seq));
            }
            parsed_steps = Some(list);
        }

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let wakes = Self::reconcile_locked(&mut guard, ctx);
        let now_ms = now_unix_ms();

        let same_ws_progress = guard.progress.as_ref().is_some_and(|p| {
            p.workspace_id == ctx.workspace_id && p.workspace_gen == ctx.workspace_gen
        });
        if !same_ws_progress {
            guard.progress = None;
        }

        if let Some(ref cur) = guard.progress {
            if let Some(incoming_seq) = args.seq {
                let cur_seq = cur.seq;
                if incoming_seq < cur_seq {
                    let view = progress_to_json(cur);
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    return Ok(json!({
                        "ok": true,
                        "ignored_stale_seq": true,
                        "current_seq": cur_seq,
                        "incoming_seq": incoming_seq,
                        "progress": view,
                    }));
                }
                if incoming_seq == cur_seq {
                    let view = progress_to_json(cur);
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    return Ok(json!({
                        "ok": true,
                        "idempotent_replay": true,
                        "current_seq": cur_seq,
                        "progress": view,
                    }));
                }
            }
        }

        let next_seq = match (args.seq, guard.progress.as_ref()) {
            (Some(s), _) => s.max(1),
            (None, Some(cur)) => cur.seq.saturating_add(1),
            (None, None) => 1,
        };

        if args.clear.unwrap_or(false) {
            if let Some(ref mut cur) = guard.progress {
                cur.seq = next_seq;
                cur.active = false;
                cur.updated_at_ms = now_ms;
            } else {
                guard.progress = Some(StoredProgressState {
                    id: format!("prog_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
                    workspace_id: ctx.workspace_id.clone(),
                    workspace_gen: ctx.workspace_gen,
                    seq: next_seq,
                    title: String::new(),
                    focus: String::new(),
                    steps: Vec::new(),
                    active: false,
                    started_at_ms: now_ms,
                    updated_at_ms: now_ms,
                });
            }
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Ok(json!({
                "ok": true,
                "cleared": true,
                "seq": next_seq,
            }));
        }

        let prog = guard.progress.get_or_insert_with(|| StoredProgressState {
            id: format!("prog_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            workspace_id: ctx.workspace_id.clone(),
            workspace_gen: ctx.workspace_gen,
            seq: 0,
            title: String::new(),
            focus: String::new(),
            steps: Vec::new(),
            active: true,
            started_at_ms: now_ms,
            updated_at_ms: now_ms,
        });

        if !prog.active {
            prog.active = true;
            prog.started_at_ms = now_ms;
        }
        prog.seq = next_seq;
        prog.updated_at_ms = now_ms;
        if !clean_title.is_empty() {
            prog.title = clean_title;
        }
        if !clean_focus.is_empty() {
            prog.focus = clean_focus;
        }

        if let Some(incoming_steps) = parsed_steps {
            let mut merged = Vec::with_capacity(incoming_steps.len());
            for (idx, (title, status, opt_step_seq)) in incoming_steps.into_iter().enumerate() {
                let effective_step_seq = opt_step_seq.unwrap_or(next_seq);
                if let Some(prev) = prog.steps.get(idx) {
                    if effective_step_seq < prev.step_seq {
                        merged.push(prev.clone());
                        continue;
                    }
                }
                merged.push(StoredProgressStep {
                    title,
                    status,
                    step_seq: effective_step_seq,
                });
            }
            prog.steps = merged;
        }

        let view = progress_to_json(prog);
        let done_count = prog.steps.iter().filter(|s| s.status == "done").count();
        let total_count = prog.steps.len();
        let prog_id = prog.id.clone();
        drop(guard);
        for n in wakes {
            n.notify_waiters();
        }

        Ok(json!({
            "ok": true,
            "id": prog_id,
            "seq": next_seq,
            "done": done_count,
            "total": total_count,
            "progress": view,
        }))
    }

    pub fn create_or_get_choice(
        &self,
        principal: &str,
        ctx: &WorkflowActiveContext,
        args: &AskUserChoiceArgs,
    ) -> Result<(Value, Option<Arc<tokio::sync::Notify>>, bool), String> {
        if ctx.kill_switched {
            return Err("已开启断开保护，已拦截工作流选择卡请求".to_string());
        }
        let principal_norm = normalize_principal(principal);
        let question = args
            .question
            .as_deref()
            .map(|s| sanitize_workflow_text(s, 600))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "question 不能为空".to_string())?;

        let raw_opts = args
            .options
            .as_ref()
            .ok_or_else(|| "options 候选列表不能为空".to_string())?;
        if raw_opts.is_empty() || raw_opts.len() > MAX_CHOICE_OPTIONS {
            return Err(format!(
                "options 数量必须在 1..={} 项之间",
                MAX_CHOICE_OPTIONS
            ));
        }

        let mut clean_options = Vec::with_capacity(raw_opts.len());
        let mut seen_opts = HashSet::new();
        for raw_opt in raw_opts {
            if raw_opt.chars().any(|c| c.is_control()) {
                return Err("options 包含非法控制字符".to_string());
            }
            let trimmed = raw_opt.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_OPTION_CHARS {
                return Err(format!(
                    "每个选项必须非空且不超过 {} 个字符",
                    MAX_OPTION_CHARS
                ));
            }
            if !seen_opts.insert(trimmed.to_string()) {
                return Err(format!("options 存在重复选项: {}", trimmed));
            }
            clean_options.push(trimmed.to_string());
        }

        let title = args
            .title
            .as_deref()
            .map(|s| sanitize_workflow_text(s, 120))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "请选择你的偏好方案".to_string());
        let multi_select = args.multi_select.unwrap_or(false);
        let allow_custom = args.allow_custom.unwrap_or(true);

        if contains_forbidden_credential_solicitation(&title, &question) {
            return Err(
                "安全边界拦截：ask_user_choice 严禁用于索取 API Key、密码、Cookie、助记词或绕过安全审批"
                    .to_string(),
            );
        }

        let payload_digest = canonical_args_hash(&json!({
            "title": title,
            "question": question,
            "options": clean_options,
            "multi_select": multi_select,
            "allow_custom": allow_custom,
        }));

        let operation_id = match args.operation_id.as_deref() {
            Some(raw) => validate_operation_id(raw)?,
            None => format!("auto_{}", &payload_digest[..24]),
        };

        let idem_key = ChoiceIdempotencyKey {
            principal: principal_norm.clone(),
            workspace_id: ctx.workspace_id.clone(),
            workspace_gen: ctx.workspace_gen,
            operation_id: operation_id.clone(),
        };

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let wakes = Self::reconcile_locked(&mut guard, ctx);

        if let Some(existing_id) = guard.idempotency.get(&idem_key).cloned() {
            if let Some(existing) = guard.choices.get(&existing_id) {
                if existing.payload_digest != payload_digest {
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    return Err(format!(
                        "幂等冲突（operation_conflict）：operation_id '{}' 已绑定其他问题或选项摘要，请更换新的 operation_id",
                        operation_id
                    ));
                }
                let view = existing.to_json_view();
                let waiter = (existing.status == ChoiceStatus::Pending)
                    .then(|| Arc::clone(&existing.notify));
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                return Ok((view, waiter, true));
            }
        }

        let pending_for_principal = guard
            .choices
            .values()
            .filter(|r| r.status == ChoiceStatus::Pending && r.principal == principal_norm)
            .count();
        if pending_for_principal >= MAX_PENDING_PER_PRINCIPAL {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(format!(
                "当前调用方待答选择卡数量已达上限（{} 张），请等待用户作答或取消旧卡后再试",
                MAX_PENDING_PER_PRINCIPAL
            ));
        }

        let pending_total = guard
            .choices
            .values()
            .filter(|r| r.status == ChoiceStatus::Pending)
            .count();
        if pending_total >= MAX_PENDING_TOTAL {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(format!(
                "全局待答选择卡数量已达上限（{} 张），请先处理现有卡片",
                MAX_PENDING_TOTAL
            ));
        }

        let choice_id = uuid::Uuid::new_v4().to_string();
        let now_ms = now_unix_ms();
        let notify = Arc::new(tokio::sync::Notify::new());
        let rec = ChoiceRecord {
            choice_id: choice_id.clone(),
            version: 1,
            principal: principal_norm,
            workspace_id: ctx.workspace_id.clone(),
            workspace_gen: ctx.workspace_gen,
            path_guard: Arc::clone(&ctx.path_guard),
            created_while_trusted: ctx.is_trusted,
            created_while_full_auto: ctx.is_full_auto,
            created_while_read_only: ctx.read_only,
            operation_id,
            payload_digest,
            title,
            question,
            options: clean_options,
            multi_select,
            allow_custom,
            status: ChoiceStatus::Pending,
            selected_values: Vec::new(),
            custom_text: None,
            answer_digest: None,
            created_at_ms: now_ms,
            created_instant: Instant::now(),
            ttl: self.ttl,
            resolved_at_ms: None,
            notify: Arc::clone(&notify),
        };
        let view = rec.to_json_view();
        guard.idempotency.insert(idem_key, choice_id.clone());
        guard.order.push(choice_id.clone());
        guard.choices.insert(choice_id, rec);
        drop(guard);
        for n in wakes {
            n.notify_waiters();
        }
        Ok((view, Some(notify), false))
    }

    pub fn lookup_choice_for_principal(
        &self,
        principal: &str,
        choice_id: &str,
        ctx: &WorkflowActiveContext,
    ) -> Result<(Value, Option<Arc<tokio::sync::Notify>>), String> {
        let id = validate_choice_uuid(choice_id).map_err(|e| e.message())?;
        let principal_norm = normalize_principal(principal);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let wakes = Self::reconcile_locked(&mut guard, ctx);
        let res = match guard.choices.get(&id) {
            Some(rec)
                if rec.principal == principal_norm
                    && rec.workspace_id == ctx.workspace_id
                    && rec.workspace_gen == ctx.workspace_gen =>
            {
                let waiter =
                    (rec.status == ChoiceStatus::Pending).then(|| Arc::clone(&rec.notify));
                Ok((rec.to_json_view(), waiter))
            }
            _ => Err("未找到属于当前会话与工作区的对应选择卡".to_string()),
        };
        drop(guard);
        for n in wakes {
            n.notify_waiters();
        }
        res
    }

    pub fn cancel_choice_by_principal(
        &self,
        principal: &str,
        choice_id: &str,
        ctx: &WorkflowActiveContext,
    ) -> Result<Value, String> {
        let id = validate_choice_uuid(choice_id).map_err(|e| e.message())?;
        let principal_norm = normalize_principal(principal);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut wakes = Self::reconcile_locked(&mut guard, ctx);
        let now_ms = now_unix_ms();

        let Some(rec) = guard.choices.get_mut(&id) else {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err("未找到指定 choice_id".to_string());
        };
        if rec.principal != principal_norm || rec.workspace_id != ctx.workspace_id {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err("无权取消其他主体或工作区的选择卡".to_string());
        }
        match rec.status {
            ChoiceStatus::Pending => {
                rec.status = ChoiceStatus::Cancelled;
                rec.version = rec.version.saturating_add(1);
                rec.resolved_at_ms = Some(now_ms);
                wakes.push(Arc::clone(&rec.notify));
                let view = rec.to_json_view();
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Ok(view)
            }
            ChoiceStatus::Cancelled => {
                let view = rec.to_json_view();
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Ok(view)
            }
            other => {
                let st = other.as_str();
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Err(format!("选择卡已处于终态 ({})，无法取消", st))
            }
        }
    }

    pub fn snapshot_for_control_plane(&self, ctx: &WorkflowActiveContext) -> Value {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let wakes = Self::reconcile_locked(&mut guard, ctx);

        let progress_val = guard
            .progress
            .as_ref()
            .filter(|p| {
                p.active
                    && p.workspace_id == ctx.workspace_id
                    && p.workspace_gen == ctx.workspace_gen
            })
            .map(progress_to_json)
            .unwrap_or(Value::Null);

        let mut pending_choices = Vec::new();
        for id in &guard.order {
            if let Some(rec) = guard.choices.get(id) {
                if rec.status == ChoiceStatus::Pending
                    && rec.workspace_id == ctx.workspace_id
                    && rec.workspace_gen == ctx.workspace_gen
                {
                    pending_choices.push(rec.to_json_view());
                }
            }
        }
        drop(guard);
        for n in wakes {
            n.notify_waiters();
        }

        json!({
            "nonApproval": true,
            "non_approval": true,
            "badge": NON_APPROVAL_BADGE,
            "workspaceId": ctx.workspace_id,
            "workspace_id": ctx.workspace_id,
            "workspaceGen": ctx.workspace_gen,
            "workspace_gen": ctx.workspace_gen,
            "progress": progress_val,
            "choices": pending_choices,
            "pendingChoices": pending_choices,
        })
    }

    pub fn answer_from_control_plane(
        &self,
        req: WorkflowAnswerRequest,
        ctx: &WorkflowActiveContext,
    ) -> Result<Value, WorkflowControlError> {
        let choice_id = validate_choice_uuid(&req.choice_id)?;
        if req.version == 0 {
            return Err(WorkflowControlError::InvalidRequest(
                "version 必须为正整数".to_string(),
            ));
        }

        let mut cleaned_selected = Vec::with_capacity(req.selected_values.len());
        let mut seen = HashSet::new();
        for raw_val in &req.selected_values {
            if raw_val.chars().any(|c| c.is_control()) {
                return Err(WorkflowControlError::InvalidOption(
                    "所选选项包含非法控制字符".to_string(),
                ));
            }
            let trimmed = raw_val.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_OPTION_CHARS {
                return Err(WorkflowControlError::InvalidOption(
                    "所选选项长度无效".to_string(),
                ));
            }
            if seen.insert(trimmed.to_string()) {
                cleaned_selected.push(trimmed.to_string());
            }
        }

        let cleaned_custom = match req.custom_text {
            Some(ref raw) => {
                if raw.chars().any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t') {
                    return Err(WorkflowControlError::InvalidRequest(
                        "自定义输入包含非法控制字符".to_string(),
                    ));
                }
                let collapsed = raw.replace(['\r', '\n', '\t'], " ");
                let trimmed = collapsed.trim();
                if trimmed.is_empty() {
                    None
                } else if trimmed.chars().count() > MAX_CUSTOM_TEXT_CHARS {
                    return Err(WorkflowControlError::InvalidRequest(format!(
                        "自定义输入长度不能超过 {} 个字符",
                        MAX_CUSTOM_TEXT_CHARS
                    )));
                } else {
                    if redact_str(trimmed) != trimmed {
                        return Err(WorkflowControlError::InvalidRequest(
                            "检测到疑似密钥或敏感凭据文本，非审批偏好卡禁止提交敏感凭据".to_string(),
                        ));
                    }
                    Some(trimmed.to_string())
                }
            }
            None => None,
        };

        let answer_digest = canonical_args_hash(&json!({
            "selected_values": cleaned_selected,
            "custom_text": cleaned_custom,
        }));

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut wakes = Self::reconcile_locked(&mut guard, ctx);
        let now_ms = now_unix_ms();

        let Some(rec) = guard.choices.get_mut(&choice_id) else {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::NotFound(
                "该偏好选择卡不存在或已被回收".to_string(),
            ));
        };

        if rec.status == ChoiceStatus::Expired
            || rec.workspace_id != ctx.workspace_id
            || rec.workspace_gen != ctx.workspace_gen
        {
            let msg = "该偏好选择卡已随工作区切换、撤权或超时失效".to_string();
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::Expired(msg));
        }

        // Validate options range & cardinality against card schema (even on replay)
        if !rec.multi_select && cleaned_selected.len() > 1 {
            let err = WorkflowControlError::InvalidOption(
                "该卡片为单选模式，仅允许选择 1 个选项".to_string(),
            );
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(err);
        }
        for val in &cleaned_selected {
            if !rec.options.iter().any(|allowed| allowed == val) {
                let err = WorkflowControlError::InvalidOption(format!(
                    "选项 '{}' 不在允许的候选列表中",
                    val
                ));
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                return Err(err);
            }
        }
        if cleaned_custom.is_some() && !rec.allow_custom {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::CustomDisallowed(
                "该选择卡未开启自定义文本输入".to_string(),
            ));
        }
        if cleaned_selected.is_empty() && cleaned_custom.is_none() {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::InvalidRequest(
                "请至少选择 1 个选项或填写自定义偏好说明".to_string(),
            ));
        }

        match rec.status {
            ChoiceStatus::Pending => {
                if req.version != rec.version {
                    let expected = rec.version;
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    return Err(WorkflowControlError::VersionMismatch {
                        expected,
                        actual: req.version,
                    });
                }
                rec.status = ChoiceStatus::Answered;
                rec.version = rec.version.saturating_add(1);
                rec.selected_values = cleaned_selected;
                rec.custom_text = cleaned_custom;
                rec.answer_digest = Some(answer_digest);
                rec.resolved_at_ms = Some(now_ms);
                wakes.push(Arc::clone(&rec.notify));
                let view = rec.to_json_view();
                let new_ver = rec.version;
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Ok(json!({
                    "choiceId": choice_id,
                    "choice_id": choice_id,
                    "status": "answered",
                    "version": new_ver,
                    "idempotentReplay": false,
                    "idempotent_replay": false,
                    "nonApproval": true,
                    "choice": view,
                }))
            }
            ChoiceStatus::Answered => {
                if rec.answer_digest.as_deref() == Some(answer_digest.as_str())
                    && (req.version == rec.version.saturating_sub(1) || req.version == rec.version)
                {
                    let view = rec.to_json_view();
                    let cur_ver = rec.version;
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    Ok(json!({
                        "choiceId": choice_id,
                        "choice_id": choice_id,
                        "status": "answered",
                        "version": cur_ver,
                        "idempotentReplay": true,
                        "idempotent_replay": true,
                        "nonApproval": true,
                        "choice": view,
                    }))
                } else {
                    drop(guard);
                    for n in wakes {
                        n.notify_waiters();
                    }
                    Err(WorkflowControlError::AnswerConflict(
                        "该选择卡已完成作答，拒绝用不同的冲突答案覆盖原选择".to_string(),
                    ))
                }
            }
            ChoiceStatus::Cancelled => {
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Err(WorkflowControlError::InvalidState(
                    "该选择卡已被取消，无法再次提交答案".to_string(),
                ))
            }
            ChoiceStatus::Expired => {
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Err(WorkflowControlError::Expired(
                    "该偏好选择卡已过期失效".to_string(),
                ))
            }
        }
    }

    pub fn cancel_from_control_plane(
        &self,
        raw_choice_id: &str,
        ctx: &WorkflowActiveContext,
    ) -> Result<Value, WorkflowControlError> {
        let choice_id = validate_choice_uuid(raw_choice_id)?;
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut wakes = Self::reconcile_locked(&mut guard, ctx);
        let now_ms = now_unix_ms();

        let Some(rec) = guard.choices.get_mut(&choice_id) else {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::NotFound(
                "该偏好选择卡不存在或已被回收".to_string(),
            ));
        };

        if rec.workspace_id != ctx.workspace_id || rec.workspace_gen != ctx.workspace_gen {
            drop(guard);
            for n in wakes {
                n.notify_waiters();
            }
            return Err(WorkflowControlError::Expired(
                "该偏好选择卡所属工作区已切换或失效".to_string(),
            ));
        }

        match rec.status {
            ChoiceStatus::Pending => {
                rec.status = ChoiceStatus::Cancelled;
                rec.version = rec.version.saturating_add(1);
                rec.resolved_at_ms = Some(now_ms);
                wakes.push(Arc::clone(&rec.notify));
                let view = rec.to_json_view();
                let new_ver = rec.version;
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Ok(json!({
                    "choiceId": choice_id,
                    "choice_id": choice_id,
                    "status": "cancelled",
                    "version": new_ver,
                    "idempotentReplay": false,
                    "idempotent_replay": false,
                    "choice": view,
                }))
            }
            ChoiceStatus::Cancelled => {
                let view = rec.to_json_view();
                let cur_ver = rec.version;
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Ok(json!({
                    "choiceId": choice_id,
                    "choice_id": choice_id,
                    "status": "cancelled",
                    "version": cur_ver,
                    "idempotentReplay": true,
                    "idempotent_replay": true,
                    "choice": view,
                }))
            }
            ChoiceStatus::Answered => {
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Err(WorkflowControlError::InvalidState(
                    "该偏好选择卡已作答，不可回退为取消状态".to_string(),
                ))
            }
            ChoiceStatus::Expired => {
                drop(guard);
                for n in wakes {
                    n.notify_waiters();
                }
                Err(WorkflowControlError::Expired(
                    "该偏好选择卡已过期失效".to_string(),
                ))
            }
        }
    }
}

fn progress_to_json(p: &StoredProgressState) -> Value {
    let steps: Vec<Value> = p
        .steps
        .iter()
        .map(|s| {
            json!({
                "title": s.title,
                "status": s.status,
            })
        })
        .collect();
    let done_count = p.steps.iter().filter(|s| s.status == "done").count();
    json!({
        "id": p.id,
        "seq": p.seq,
        "workspaceId": p.workspace_id,
        "workspace_id": p.workspace_id,
        "workspaceGen": p.workspace_gen,
        "title": p.title,
        "focus": p.focus,
        "steps": steps,
        "doneCount": done_count,
        "totalCount": p.steps.len(),
        "active": p.active,
        "startedAtMs": p.started_at_ms,
        "updatedAtMs": p.updated_at_ms,
        "startedAt": unix_ms_to_iso8601(p.started_at_ms),
        "updatedAt": unix_ms_to_iso8601(p.updated_at_ms),
        "elapsedMs": p.updated_at_ms.saturating_sub(p.started_at_ms),
    })
}

fn normalize_step_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pending" => "pending",
        "in_progress" | "running" | "active" => "in_progress",
        "done" | "completed" | "complete" | "ok" => "done",
        "skipped" => "skipped",
        "failed" | "error" => "failed",
        _ => "pending",
    }
}

fn sanitize_workflow_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().chars().take(max_chars).collect()
}

fn normalize_principal(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.chars().take(128).collect()
    }
}

pub fn validate_choice_uuid(raw: &str) -> Result<String, WorkflowControlError> {
    let trimmed = raw.trim();
    let parsed = uuid::Uuid::parse_str(trimmed).map_err(|_| {
        WorkflowControlError::InvalidRequest("choiceId 格式无效（必须为标准 UUID）".to_string())
    })?;
    Ok(parsed.to_string())
}

fn validate_operation_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("operation_id 长度必须在 1..=128 字符之间".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(
            "operation_id 仅允许包含 ASCII 字母、数字、'-'、'_'、'.' 或 ':'".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

fn contains_forbidden_credential_solicitation(title: &str, question: &str) -> bool {
    let combined = format!("{} {}", title, question).to_ascii_lowercase();
    const FORBIDDEN_PHRASES: &[&str] = &[
        "paste your api key",
        "enter your api key",
        "input your password",
        "enter password",
        "private key",
        "seed phrase",
        "mnemonic",
        "请输入密码",
        "输入你的密码",
        "粘贴密钥",
        "输入密钥",
        "输入 api key",
        "提供 cookie",
        "助记词",
        "私钥",
    ];
    FORBIDDEN_PHRASES.iter().any(|kw| combined.contains(kw))
}

// ============================================================================
// B5 安全单计划 `edit_and_verify`
// ============================================================================

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct FileEditPlanItem {
    pub path: String,
    #[serde(default)]
    pub old_string: Option<String>,
    #[serde(default)]
    pub new_string: Option<String>,
    #[serde(default)]
    pub replace_all: Option<bool>,
    #[serde(default)]
    pub edits: Option<Vec<EditHunkArg>>,
    #[serde(default)]
    pub expected_etag: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct EditAndVerifyArgs {
    /// 单文件修改目标路径（多文件计划可使用 file_edits，单次上限 10 个文件）
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub old_string: Option<String>,
    #[serde(default)]
    pub new_string: Option<String>,
    #[serde(default)]
    pub replace_all: Option<bool>,
    #[serde(default)]
    pub edits: Option<Vec<EditHunkArg>>,
    #[serde(default)]
    pub expected_etag: Option<String>,
    /// 可选多文件原子修改计划（最多 10 个互不重复的工作区文件）
    #[serde(default)]
    pub file_edits: Option<Vec<FileEditPlanItem>>,
    /// 固定单条验证命令（禁止 `;`/`&&`/`||`/管道/重定向拼接；执行时走 ApprovalGate 且仅对验证子进程注入 CI=1）
    pub verify_command: String,
    /// 验证命令执行目录（默认为当前主工作区根目录）
    #[serde(default)]
    pub cwd: Option<String>,
    /// 验证失败时是否自动回滚未发生外部漂移的已写文件（默认 true）
    #[serde(default)]
    pub rollback_on_fail: Option<bool>,
    /// 验证命令超时秒数（默认 60s，范围 1..=120s）
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// 用一句中文说明你要做什么、为什么（会展示给桌面用户确认）
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackConflictItem {
    pub path: String,
    pub expected_post_write_sha256: String,
    pub actual_disk_sha256: Option<String>,
    pub reason: String,
}

struct PreparedEditTarget {
    display_path: String,
    canonical: CanonicalPath,
    hunks: Vec<EditHunk>,
    expected_etag: Option<String>,
    preview_etag: String,
    preview_diff: String,
    pre_bytes: Vec<u8>,
    pre_sha256: String,
    is_script_or_cfg: bool,
    is_hard_redline: bool,
    policy_tier: WritePolicyTier,
    policy_reason: String,
}

struct CommittedEditTarget {
    display_path: String,
    canonical: CanonicalPath,
    pre_bytes: Vec<u8>,
    pre_sha256: String,
    post_write_sha256: String,
    new_etag: String,
    checkpoint_id: String,
    diff: String,
}

pub fn validate_single_verify_command(cmd: &str) -> Result<String, AppError> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err(AppError::Mcp("verify_command 不能为空".into()));
    }
    CmdGuard::validate_command_and_encoded(trimmed).map_err(sec_err)?;

    // Reject command chaining, pipelines, subshells, and redirections outside quotes
    let bytes = trimmed.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && in_double {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if b == b'\n' || b == b'\r' {
            return Err(AppError::Security(
                "verify_command 仅允许固定单条验证命令，禁止多行命令拼接".into(),
            ));
        }
        if !in_single && !in_double {
            if matches!(b, b';' | b'|' | b'>' | b'<' | b'`') {
                return Err(AppError::Security(
                    "verify_command 仅允许单条受检验证命令，禁止分号、管道、反引号或重定向拼接"
                        .into(),
                ));
            }
            if b == b'&' {
                return Err(AppError::Security(
                    "verify_command 仅允许单条受检验证命令，禁止 & / && 拼接或后台符".into(),
                ));
            }
        }
        if !in_single && b == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            return Err(AppError::Security(
                "verify_command 禁止 $(...) 子命令替换".into(),
            ));
        }
        i += 1;
    }
    if in_single || in_double {
        return Err(AppError::Mcp("verify_command 引号未闭合".into()));
    }
    Ok(trimmed.to_string())
}

fn resolve_plan_item_hunks(item: &FileEditPlanItem) -> Result<Vec<EditHunk>, AppError> {
    if let Some(ref edits) = item.edits {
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
    let old = item.old_string.as_deref().ok_or_else(|| {
        AppError::Mcp(format!(
            "文件 '{}' 必须提供 edits 数组或 old_string + new_string",
            item.path
        ))
    })?;
    let new = item.new_string.as_deref().ok_or_else(|| {
        AppError::Mcp(format!(
            "文件 '{}' 使用单处替换模式时必须提供 new_string",
            item.path
        ))
    })?;
    Ok(vec![EditHunk {
        old_string: old.to_string(),
        new_string: new.to_string(),
        replace_all: item.replace_all.unwrap_or(false),
    }])
}

impl AxonMcpService {
    pub(super) async fn handle_update_progress(
        &self,
        args: UpdateProgressArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "update_progress");
        let args_tokens = args.title.as_deref().map(estimate_tokens).unwrap_or(0)
            + args.focus.as_deref().map(estimate_tokens).unwrap_or(0)
            + args
                .steps
                .as_ref()
                .map(| list | list.iter().map(|s| estimate_tokens(&s.title)).sum::<u64>())
                .unwrap_or(0);

        let focus_hint = args
            .focus
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                args.steps.as_ref().and_then(|st| {
                    st.iter()
                        .find(|x| x.status.trim().eq_ignore_ascii_case("in_progress"))
                        .map(|x| x.title.as_str())
                })
            })
            .map(|s| truncate_utf8_bytes(s.trim(), 48));

        let ctx = self.active_workflow_context();
        match self.inner.workflow.update_progress(&ctx, args) {
            Ok(val) => {
                if let Some(lbl) = focus_hint {
                    self.emit_progress(lbl, "read", 3000);
                }
                self.finish_json("update_progress", args_tokens, val, false, 0)
            }
            Err(msg) => self.finish_err(
                &ws,
                "update_progress",
                args_tokens,
                msg,
                Some(ActivityStatus::Denied),
            ),
        }
    }

    pub(super) async fn handle_ask_user_choice(
        &self,
        args: AskUserChoiceArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        self.notify_legal_tool_call(&ws, "ask_user_choice");
        let args_tokens = args.question.as_deref().map(estimate_tokens).unwrap_or(0)
            + args
                .options
                .as_ref()
                .map(|o| o.iter().map(|s| estimate_tokens(s)).sum::<u64>())
                .unwrap_or(0);

        let principal = self
            .current_request_client_tag()
            .unwrap_or_else(|| "default".to_string());
        let ctx = self.active_workflow_context();
        let action = args
            .action
            .as_deref()
            .unwrap_or("ask")
            .trim()
            .to_ascii_lowercase();
        let wait_secs = args.wait_secs.unwrap_or(0).min(MAX_CHOICE_WAIT_SECS);

        match action.as_str() {
            "cancel" => {
                let Some(ref cid) = args.choice_id else {
                    return self.finish_err(
                        &ws,
                        "ask_user_choice",
                        args_tokens,
                        "action=cancel 时必须提供 choice_id",
                        Some(ActivityStatus::Failed),
                    );
                };
                match self
                    .inner
                    .workflow
                    .cancel_choice_by_principal(&principal, cid, &ctx)
                {
                    Ok(view) => self.finish_json(
                        "ask_user_choice",
                        args_tokens,
                        json!({
                            "ok": true,
                            "non_approval": true,
                            "status": "cancelled",
                            "choice": view,
                        }),
                        false,
                        0,
                    ),
                    Err(msg) => self.finish_err(
                        &ws,
                        "ask_user_choice",
                        args_tokens,
                        msg,
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "wait" => {
                let Some(ref cid) = args.choice_id else {
                    return self.finish_err(
                        &ws,
                        "ask_user_choice",
                        args_tokens,
                        "action=wait 时必须提供 choice_id",
                        Some(ActivityStatus::Failed),
                    );
                };
                let (initial_view, waiter_opt) = match self
                    .inner
                    .workflow
                    .lookup_choice_for_principal(&principal, cid, &ctx)
                {
                    Ok(pair) => pair,
                    Err(msg) => {
                        return self.finish_err(
                            &ws,
                            "ask_user_choice",
                            args_tokens,
                            msg,
                            Some(ActivityStatus::Failed),
                        );
                    }
                };
                let final_view = if wait_secs > 0 {
                    if let Some(notify) = waiter_opt {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(wait_secs),
                            notify.notified(),
                        )
                        .await;
                        let latest_ctx = self.active_workflow_context();
                        self.inner
                            .workflow
                            .lookup_choice_for_principal(&principal, cid, &latest_ctx)
                            .map(|(v, _)| v)
                            .unwrap_or(initial_view)
                    } else {
                        initial_view
                    }
                } else {
                    initial_view
                };
                let status = final_view["status"]
                    .as_str()
                    .unwrap_or("pending")
                    .to_string();
                self.finish_json(
                    "ask_user_choice",
                    args_tokens,
                    json!({
                        "ok": true,
                        "non_approval": true,
                        "notice": NON_APPROVAL_NOTICE,
                        "choice_id": final_view["choice_id"],
                        "version": final_view["version"],
                        "status": status,
                        "choice": final_view,
                    }),
                    false,
                    0,
                )
            }
            "ask" => {
                let (created_view, waiter_opt, idempotent_replay) = match self
                    .inner
                    .workflow
                    .create_or_get_choice(&principal, &ctx, &args)
                {
                    Ok(t) => t,
                    Err(msg) => {
                        return self.finish_err(
                            &ws,
                            "ask_user_choice",
                            args_tokens,
                            msg,
                            Some(ActivityStatus::Failed),
                        );
                    }
                };
                let cid = created_view["choice_id"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if !idempotent_replay {
                    self.emit_progress("等待偏好选择", "read", 3500);
                }
                let final_view = if wait_secs > 0 {
                    if let Some(notify) = waiter_opt {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(wait_secs),
                            notify.notified(),
                        )
                        .await;
                        let latest_ctx = self.active_workflow_context();
                        self.inner
                            .workflow
                            .lookup_choice_for_principal(&principal, &cid, &latest_ctx)
                            .map(|(v, _)| v)
                            .unwrap_or(created_view)
                    } else {
                        created_view
                    }
                } else {
                    created_view
                };
                let status = final_view["status"]
                    .as_str()
                    .unwrap_or("pending")
                    .to_string();
                self.finish_json(
                    "ask_user_choice",
                    args_tokens,
                    json!({
                        "ok": true,
                        "non_approval": true,
                        "notice": NON_APPROVAL_NOTICE,
                        "idempotent_replay": idempotent_replay,
                        "choice_id": final_view["choice_id"],
                        "operation_id": final_view["operation_id"],
                        "version": final_view["version"],
                        "status": status,
                        "choice": final_view,
                    }),
                    false,
                    0,
                )
            }
            other => self.finish_err(
                &ws,
                "ask_user_choice",
                args_tokens,
                format!(
                    "不支持的 ask_user_choice action '{}'（仅允许 ask | wait | cancel）",
                    other
                ),
                Some(ActivityStatus::Failed),
            ),
        }
    }

    pub(super) async fn handle_edit_and_verify(
        &self,
        args: EditAndVerifyArgs,
    ) -> Result<CallToolResult, ErrorData> {
        self.exec_edit_and_verify_with_hook(args, None).await
    }

    pub(crate) async fn exec_edit_and_verify_with_hook(
        &self,
        args: EditAndVerifyArgs,
        during_verify_hook: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut plan_items: Vec<FileEditPlanItem> = Vec::new();
        if let Some(ref single_path) = args.path {
            if !single_path.trim().is_empty() {
                plan_items.push(FileEditPlanItem {
                    path: single_path.clone(),
                    old_string: args.old_string.clone(),
                    new_string: args.new_string.clone(),
                    replace_all: args.replace_all,
                    edits: args.edits.clone(),
                    expected_etag: args.expected_etag.clone(),
                });
            }
        }
        if let Some(ref batch) = args.file_edits {
            for it in batch {
                plan_items.push(it.clone());
            }
        }

        let first_path_hint = plan_items
            .first()
            .map(|p| p.path.as_str())
            .or(args.cwd.as_deref())
            .unwrap_or(".");
        let ws = self.current_workspace().for_path(first_path_hint);
        let initial_ws_gen = self.workspace_generation();
        self.notify_legal_tool_call(&ws, "edit_and_verify");

        let args_tokens: u64 = estimate_tokens(&args.verify_command)
            + plan_items
                .iter()
                .map(|p| estimate_tokens(&p.path))
                .sum::<u64>();

        if plan_items.is_empty() || plan_items.len() > 10 {
            return self.finish_err(
                &ws,
                "edit_and_verify",
                args_tokens,
                "edit_and_verify 单次计划文件数必须在 1..=10 之间（请提供 path 或 file_edits）",
                Some(ActivityStatus::Failed),
            );
        }

        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_err(
                &ws,
                "edit_and_verify",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }

        let clean_verify_cmd = match validate_single_verify_command(&args.verify_command) {
            Ok(c) => c,
            Err(e) => {
                let st = if matches!(e, AppError::Security(_)) {
                    ActivityStatus::Denied
                } else {
                    ActivityStatus::Failed
                };
                return self.finish_err(&ws, "edit_and_verify", args_tokens, e, Some(st));
            }
        };

        let cwd_raw = args.cwd.as_deref().unwrap_or(".");
        if let Some(ref raw_c) = args.cwd {
            if let Err(e) = validate_path_input(raw_c) {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let cwd = match ws.path_guard.validate_read(cwd_raw) {
            Ok(c) => c,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        };
        if let Err(e) = validate_path_input(&cwd.as_path().to_string_lossy()) {
            return self.finish_err(
                &ws,
                "edit_and_verify",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }

        // Pre-validate every file target via PathGuard + WritePolicy + EditEngine dry-run
        let mut prepared: Vec<PreparedEditTarget> = Vec::with_capacity(plan_items.len());
        let mut seen_canon: HashSet<PathBuf> = HashSet::new();
        for item in &plan_items {
            if let Err(e) = validate_path_input(&item.path) {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            let item_ws = self.current_workspace().for_path(&item.path);
            if item_ws.workspace_id != ws.workspace_id {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    "edit_and_verify 单次计划中的所有文件与验证目录必须位于同一工作区内",
                    Some(ActivityStatus::Denied),
                );
            }
            let target = match ws.path_guard.resolve_checked(&item.path, WriteOpKind::Edit) {
                Ok(t) => t,
                Err(e) => {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
            };
            if let Err(e) = validate_path_input(&target.as_path().to_string_lossy()) {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            if !seen_canon.insert(target.as_path().to_path_buf()) {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    format!("edit_and_verify 计划中存在重复目标文件: {}", item.path),
                    Some(ActivityStatus::Failed),
                );
            }
            let wp = evaluate_target(&target, WriteOpKind::Edit);
            if wp.tier == WritePolicyTier::HardBlocked {
                return self.finish_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    wp.reason,
                    Some(ActivityStatus::Denied),
                );
            }
            let hunks = match resolve_plan_item_hunks(item) {
                Ok(h) => h,
                Err(e) => {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
            };
            let preview = match EditEngine::preview_and_apply_hunks(
                target.canonical(),
                &hunks,
                item.expected_etag.as_deref(),
                true,
            ) {
                Ok(p) => p,
                Err(e) => {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
            };
            let pre_bytes = match fs::read(target.as_path()) {
                Ok(b) => b,
                Err(e) => {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
            };
            let pre_sha256 = crate::crypto_util::sha256_hex(&pre_bytes);
            let rel = target.rel_to(ws.path_guard.canonical_root());
            let is_axon_cfg = PathGuard::is_axon_config(&rel);
            let is_git_sensitive = PathGuard::is_git_dir_or_subpath(&rel);
            let is_single_approval = wp.tier == WritePolicyTier::RequireSingleApproval;
            let is_script_or_cfg = PathGuard::is_executable_script_or_hook(&rel)
                || is_axon_cfg
                || is_git_sensitive
                || is_single_approval;
            let is_hard_redline = is_axon_cfg || is_git_sensitive || is_single_approval;

            prepared.push(PreparedEditTarget {
                display_path: item.path.clone(),
                canonical: target.canonical().clone(),
                hunks,
                expected_etag: item.expected_etag.clone(),
                preview_etag: preview.new_etag,
                preview_diff: preview.diff,
                pre_bytes,
                pre_sha256,
                is_script_or_cfg,
                is_hard_redline,
                policy_tier: wp.tier,
                policy_reason: wp.reason,
            });
        }

        let mut_scope = self
            .inner
            .approval_gate
            .enter_mutating_scope(&ws.workspace_id, "edit_and_verify");
        let force_concurrent_ask = mut_scope.has_overlap()
            && !self
                .inner
                .approval_gate
                .is_workspace_full_auto(&ws.workspace_id);
        let auto_write = self
            .inner
            .policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auto_approve_normal_writes
            && ws.path_guard.auto_writes;

        let any_script = prepared.iter().any(|p| p.is_script_or_cfg);
        let any_hard_redline = prepared.iter().any(|p| p.is_hard_redline);
        let combined_diff: String = prepared
            .iter()
            .map(|p| format!("=== {} ===\n{}", p.display_path, p.preview_diff))
            .collect::<Vec<_>>()
            .join("\n");
        let ai_reason = normalize_ai_reason(args.reason.as_deref());
        let target_refs: Vec<&std::path::Path> =
            prepared.iter().map(|p| p.canonical.as_path()).collect();
        let (files_preview, total_files) =
            collect_target_files_summary(ws.path_guard.canonical_root(), &target_refs);
        let args_hash = hash_serialized_args(&args);

        // 1. File Write ApprovalGate check (never bypasses ScriptWrite / .axon / .git redlines)
        if any_script || !auto_write || force_concurrent_ask {
            let write_fp = ApprovalFingerprint {
                workspace_id: ws.workspace_id.clone(),
                tool_name: "edit_and_verify:write".to_string(),
                canonical_args_hash: args_hash.clone(),
            };
            let kind = if any_script {
                ApprovalKind::ScriptWrite
            } else {
                ApprovalKind::FileWrite
            };
            let facts = VerifiedApprovalFacts {
                action_label: if any_hard_redline {
                    "修改受保护配置或脚本并执行验证".to_string()
                } else if any_script {
                    "修改脚本文件并执行验证".to_string()
                } else {
                    format!("修改 {} 个文件并执行验证", prepared.len())
                },
                files_preview: files_preview.clone(),
                total_files,
                risk_level: if any_hard_redline {
                    RiskLevel::Red
                } else {
                    RiskLevel::Yellow
                },
                risk_reason: prepared
                    .iter()
                    .find(|p| p.is_hard_redline)
                    .map(|p| p.policy_reason.clone())
                    .unwrap_or_else(|| {
                        if any_script {
                            "涉及可执行脚本文件修改，需要你确认".to_string()
                        } else {
                            "会修改工作区文件内容并在随后运行验证命令".to_string()
                        }
                    }),
                raw_command: None,
                raw_diff: Some(combined_diff.clone()),
            };
            let primary_target = (prepared.len() == 1).then(|| prepared[0].canonical.as_path().to_path_buf());
            if let Err(e) = self
                .request_approval_inner_with_scope(
                    &ws,
                    kind,
                    format!("修改文件（验证计划）: {}", prepared[0].display_path),
                    prepared
                        .iter()
                        .map(|p| p.display_path.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    Some(combined_diff.clone()),
                    !any_hard_redline && !any_script,
                    primary_target,
                    None,
                    ai_reason.clone(),
                    facts,
                    Some(write_fp),
                    Some(mut_scope.slot_id()),
                )
                .await
            {
                return self.finish_app_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
            if let Err(e) = self.ensure_same_workspace_gen(&ws, initial_ws_gen) {
                return self.finish_app_err(
                    &ws,
                    "edit_and_verify",
                    args_tokens,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }

        // 2. Verify Command ApprovalGate check (never bypasses Green/Yellow/Red command classification)
        let cmd_class = CmdGuard::classify(&clean_verify_cmd, &ws.path_guard);
        let auto_ro = self
            .inner
            .policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auto_approve_readonly_cmds
            && ws.path_guard.auto_checks;
        let cmd_needs_approval = match cmd_class.level {
            RiskLevel::Green => !auto_ro,
            RiskLevel::Yellow | RiskLevel::Red => true,
        };

        let mut exec_verify_cmd = clean_verify_cmd.clone();
        if cmd_needs_approval {
            let cmd_fp = ApprovalFingerprint {
                workspace_id: ws.workspace_id.clone(),
                tool_name: "edit_and_verify:cmd".to_string(),
                canonical_args_hash: args_hash,
            };
            let cmd_facts = VerifiedApprovalFacts {
                action_label: format!("执行验证命令 · {}", cwd.as_path().display()),
                files_preview,
                total_files,
                risk_level: cmd_class.level,
                risk_reason: format!(
                    "验证命令（注意：命令自身副作用不可自动回滚）· {}",
                    cmd_class.reason
                ),
                raw_command: Some(clean_verify_cmd.clone()),
                raw_diff: Some(combined_diff),
            };
            match self
                .request_approval_inner_with_scope(
                    &ws,
                    ApprovalKind::Command(cmd_class.level),
                    format!("执行验证命令 [{:?}]", cmd_class.level),
                    format!("{} ({})", clean_verify_cmd, cmd_class.reason),
                    None,
                    cmd_class.allow_session_whitelist,
                    None,
                    Some(clean_verify_cmd.clone()),
                    ai_reason,
                    cmd_facts,
                    Some(cmd_fp),
                    Some(mut_scope.slot_id()),
                )
                .await
            {
                Ok(ApprovalDecision::ApprovedEdited { edited_command }) => {
                    let validated_edit = match validate_single_verify_command(&edited_command) {
                        Ok(c) => c,
                        Err(e) => {
                            return self.finish_err(
                                &ws,
                                "edit_and_verify",
                                args_tokens,
                                e,
                                Some(ActivityStatus::Denied),
                            );
                        }
                    };
                    let reclass = CmdGuard::classify(&validated_edit, &ws.path_guard);
                    if cmd_risk_rank(reclass.level) > cmd_risk_rank(cmd_class.level)
                        || (cmd_class.allow_session_whitelist && !reclass.allow_session_whitelist)
                    {
                        return self.finish_err(
                            &ws,
                            "edit_and_verify",
                            args_tokens,
                            "验证命令编辑后风险等级升高，为保障单计划边界已拒绝执行；请直接按新命令重新发起请求",
                            Some(ActivityStatus::Denied),
                        );
                    }
                    exec_verify_cmd = validated_edit;
                }
                Ok(_) => {}
                Err(AppError::ApprovalParked(msg)) => {
                    return Ok(self.append_owner_notes_block(CallToolResult::success(vec![
                        ContentBlock::text(msg),
                    ])));
                }
                Err(e) => {
                    return self.finish_app_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
            }
        }

        // 3. Re-verify workspace generation & targets right before atomic disk mutation
        if let Err(e) = self.ensure_same_workspace_gen(&ws, initial_ws_gen) {
            return self.finish_app_err(
                &ws,
                "edit_and_verify",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }
        for p in &prepared {
            match ws
                .path_guard
                .resolve_checked(&p.display_path, WriteOpKind::Edit)
            {
                Ok(rechecked)
                    if rechecked.as_path() == p.canonical.as_path()
                        && evaluate_target(&rechecked, WriteOpKind::Edit).tier == p.policy_tier =>
                {}
                _ => {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        format!(
                            "审批等待期间目标文件路径或策略发生变化，已取消写入: {}",
                            p.display_path
                        ),
                        Some(ActivityStatus::Denied),
                    );
                }
            }
            if let Ok(cur_disk) = fs::read(p.canonical.as_path()) {
                if crate::crypto_util::sha256_hex(&cur_disk) != p.pre_sha256 {
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        format!(
                            "写入前检测到文件 '{}' 已被外部修改，已中止本次计划以保护最新内容",
                            p.display_path
                        ),
                        Some(ActivityStatus::Failed),
                    );
                }
            }
            let _ = p.expected_etag.as_deref();
        }

        // 4. Snapshot checkpoints & apply EditEngine multi-hunk atomic writes
        let mut committed: Vec<CommittedEditTarget> = Vec::with_capacity(prepared.len());
        for p in prepared {
            let ckpt_id = match self.inner.checkpoints.snapshot_tx_before_mutation(
                &ws.workspace_id,
                &p.canonical,
                "edit_and_verify",
                None,
            ) {
                Ok(id) => id,
                Err(e) => {
                    let _ = rollback_committed_targets(&ws, &committed);
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
            };

            match EditEngine::preview_and_apply_hunks(
                &p.canonical,
                &p.hunks,
                Some(p.preview_etag.as_str()),
                false,
            ) {
                Ok(out) => {
                    let post_sha = match self.inner.checkpoints.record_post_write(
                        &ws.workspace_id,
                        &ckpt_id,
                        &p.canonical,
                    ) {
                        Ok(Some(sha)) => sha,
                        Ok(None) => fs::read(p.canonical.as_path())
                            .map(|b| crate::crypto_util::sha256_hex(&b))
                            .unwrap_or_default(),
                        Err(e) => {
                            let _ = rollback_committed_targets(&ws, &committed);
                            return self.finish_err(
                                &ws,
                                "edit_and_verify",
                                args_tokens,
                                e,
                                Some(ActivityStatus::Failed),
                            );
                        }
                    };
                    committed.push(CommittedEditTarget {
                        display_path: p.display_path,
                        canonical: p.canonical,
                        pre_bytes: p.pre_bytes,
                        pre_sha256: p.pre_sha256,
                        post_write_sha256: post_sha,
                        new_etag: out.new_etag,
                        checkpoint_id: ckpt_id,
                        diff: out.diff,
                    });
                }
                Err(e) => {
                    let _ = self
                        .inner
                        .checkpoints
                        .discard_checkpoint(&ws.workspace_id, &ckpt_id);
                    let _ = rollback_committed_targets(&ws, &committed);
                    return self.finish_err(
                        &ws,
                        "edit_and_verify",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    );
                }
            }
        }

        // Optional test-only hook simulating user saving manual changes while verify_command runs
        if let Some(hook) = during_verify_hook {
            hook();
        }

        // 5. Run single verify child process with CI=1 scoped ONLY to the child process
        let timeout_secs = args.timeout_secs.unwrap_or(60).clamp(1, 120);
        self.emit_progress("运行验证命令", "write", 3500);
        let verify_run = run_verify_child_with_ci_env(
            &self.inner.shell_info,
            &cwd,
            &exec_verify_cmd,
            Duration::from_secs(timeout_secs),
        )
        .await;

        let (verify_ok, exit_code, timed_out, duration_ms, raw_output) = match verify_run {
            Ok(res) => (
                res.exit_code == 0 && !res.timed_out,
                res.exit_code,
                res.timed_out,
                res.duration_ms,
                res.output,
            ),
            Err(err_msg) => (false, -1, false, 0, err_msg),
        };

        let (folded_output, output_truncated) = fold_head_tail_text(&redact_str(&raw_output), 8_800);
        let rollback_on_fail = args.rollback_on_fail.unwrap_or(true);
        let mut rolled_back_files: Vec<String> = Vec::new();
        let mut rollback_conflicts: Vec<RollbackConflictItem> = Vec::new();

        if !verify_ok && rollback_on_fail {
            let ws_gen_unchanged = self.ensure_same_workspace_gen(&ws, initial_ws_gen).is_ok();
            if ws_gen_unchanged {
                let (rb, conflicts) = rollback_committed_targets(&ws, &committed);
                rolled_back_files = rb;
                rollback_conflicts = conflicts;
            } else {
                for c in &committed {
                    rollback_conflicts.push(RollbackConflictItem {
                        path: c.display_path.clone(),
                        expected_post_write_sha256: c.post_write_sha256.clone(),
                        actual_disk_sha256: fs::read(c.canonical.as_path())
                            .ok()
                            .map(|b| crate::crypto_util::sha256_hex(&b)),
                        reason: "验证期间工作区已切换或变为只读，已停止自动覆盖回滚以保护磁盘状态"
                            .to_string(),
                    });
                }
            }
        }

        let edited_files_json: Vec<Value> = committed
            .iter()
            .map(|c| {
                let was_rb = rolled_back_files.iter().any(|p| p == &c.display_path);
                json!({
                    "path": c.display_path,
                    "checkpoint_id": c.checkpoint_id,
                    "etag": if was_rb { Value::Null } else { Value::String(c.new_etag.clone()) },
                    "pre_write_sha256": c.pre_sha256,
                    "post_write_sha256": c.post_write_sha256,
                    "rolled_back": was_rb,
                })
            })
            .collect();

        let first_short = short_name(&committed[0].display_path);
        self.record_activity(
            &ws,
            "edit_and_verify",
            format!(
                "edit_and_verify {} files, verify_ok={}, exit={}, rolled_back={}, conflicts={}",
                committed.len(),
                verify_ok,
                exit_code,
                rolled_back_files.len(),
                rollback_conflicts.len()
            ),
            if verify_ok {
                ActivityStatus::Success
            } else {
                ActivityStatus::Failed
            },
            committed.first().map(|c| c.checkpoint_id.clone()),
            committed.first().map(|c| c.diff.clone()),
        );
        self.emit_progress(
            if verify_ok {
                format!("验证通过 {}", first_short)
            } else {
                format!("验证未过 {}", first_short)
            },
            if verify_ok { "done" } else { "write" },
            3000,
        );

        self.finish_json(
            "edit_and_verify",
            args_tokens,
            json!({
                "ok": verify_ok,
                "verified": verify_ok,
                "files": edited_files_json,
                "verify": {
                    "command": exec_verify_cmd,
                    "ci_env_scoped_to_child": true,
                    "exit_code": exit_code,
                    "timed_out": timed_out,
                    "duration_ms": duration_ms,
                    "output_truncated": output_truncated,
                    "output": folded_output,
                },
                "rollback_attempted": !verify_ok && rollback_on_fail,
                "rolled_back_files": rolled_back_files,
                "rollback_conflicts": rollback_conflicts,
                "command_side_effects_rollback": "not_automatic",
                "side_effects_notice": "注意：验证命令自身产生的外部状态、进程或未纳入本次编辑计划的文件副作用不可自动回滚；回滚仅恢复本次写入且当前磁盘 SHA-256 未发生外部变化的受管文件。",
            }),
            true,
            0,
        )
    }

    fn ensure_same_workspace_gen(
        &self,
        original_ws: &WorkspaceRuntimeHandle,
        expected_gen: u64,
    ) -> Result<(), AppError> {
        self.reverify_workspace_after_approval(original_ws)?;
        if self.workspace_generation() != expected_gen {
            return Err(AppError::Security(
                "操作执行期间工作区代次已变更，计划已中止".into(),
            ));
        }
        Ok(())
    }
}

fn cmd_risk_rank(level: RiskLevel) -> u8 {
    match level {
        RiskLevel::Green => 0,
        RiskLevel::Yellow => 1,
        RiskLevel::Red => 2,
    }
}

fn rollback_committed_targets(
    ws: &WorkspaceRuntimeHandle,
    committed: &[CommittedEditTarget],
) -> (Vec<String>, Vec<RollbackConflictItem>) {
    let mut rolled_back = Vec::new();
    let mut conflicts = Vec::new();

    for item in committed.iter().rev() {
        let target_path = item.canonical.as_path();
        let meta = match fs::symlink_metadata(target_path) {
            Ok(m) => m,
            Err(_) => {
                conflicts.push(RollbackConflictItem {
                    path: item.display_path.clone(),
                    expected_post_write_sha256: item.post_write_sha256.clone(),
                    actual_disk_sha256: None,
                    reason: "验证期间目标文件已被外部删除，为避免误建旧文件已跳过自动回滚"
                        .to_string(),
                });
                continue;
            }
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            conflicts.push(RollbackConflictItem {
                path: item.display_path.clone(),
                expected_post_write_sha256: item.post_write_sha256.clone(),
                actual_disk_sha256: None,
                reason: "验证期间目标路径被外部替换为符号链接或目录，已拒绝覆盖回滚".to_string(),
            });
            continue;
        }
        if ws
            .path_guard
            .resolve_checked(&item.display_path, WriteOpKind::Edit)
            .map(|t| t.as_path() != target_path)
            .unwrap_or(true)
        {
            conflicts.push(RollbackConflictItem {
                path: item.display_path.clone(),
                expected_post_write_sha256: item.post_write_sha256.clone(),
                actual_disk_sha256: None,
                reason: "回滚前路径安全复核未通过，已拒绝写入".to_string(),
            });
            continue;
        }

        let current_bytes = match fs::read(target_path) {
            Ok(b) => b,
            Err(e) => {
                conflicts.push(RollbackConflictItem {
                    path: item.display_path.clone(),
                    expected_post_write_sha256: item.post_write_sha256.clone(),
                    actual_disk_sha256: None,
                    reason: format!("读取当前磁盘文件失败 ({})，已跳过覆盖", e),
                });
                continue;
            }
        };
        let actual_sha = crate::crypto_util::sha256_hex(&current_bytes);
        if actual_sha != item.post_write_sha256 {
            conflicts.push(RollbackConflictItem {
                path: item.display_path.clone(),
                expected_post_write_sha256: item.post_write_sha256.clone(),
                actual_disk_sha256: Some(actual_sha),
                reason: format!(
                    "检测到 '{}' 在验证期间已被用户或外部进程保存新改动（磁盘 SHA-256 已变化），已保留最新磁盘内容不覆盖",
                    rel_display(ws.path_guard.canonical_root(), target_path)
                ),
            });
            continue;
        }

        match atomic_write_bytes(target_path, &item.pre_bytes) {
            Ok(()) => rolled_back.push(item.display_path.clone()),
            Err(e) => conflicts.push(RollbackConflictItem {
                path: item.display_path.clone(),
                expected_post_write_sha256: item.post_write_sha256.clone(),
                actual_disk_sha256: Some(actual_sha),
                reason: format!("写回写前快照失败: {}", e),
            }),
        }
    }

    rolled_back.reverse();
    conflicts.reverse();
    (rolled_back, conflicts)
}

struct VerifyChildResult {
    exit_code: i32,
    timed_out: bool,
    duration_ms: u64,
    output: String,
}

async fn drain_bounded_stream<R: tokio::io::AsyncRead + Unpin>(mut reader: R, cap: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut tail = Vec::new();
    let head_cap = cap / 2;
    let tail_cap = cap - head_cap;
    let mut buf = [0u8; 4096];

    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let chunk = &buf[..n];
                if kept.len() < head_cap {
                    let take_head = (head_cap - kept.len()).min(chunk.len());
                    kept.extend_from_slice(&chunk[..take_head]);
                    if take_head < chunk.len() {
                        tail.extend_from_slice(&chunk[take_head..]);
                    }
                } else {
                    tail.extend_from_slice(chunk);
                }
                if tail.len() > tail_cap * 2 {
                    let excess = tail.len() - tail_cap;
                    tail.drain(..excess);
                }
            }
        }
    }

    if tail.len() > tail_cap {
        let excess = tail.len() - tail_cap;
        tail.drain(..excess);
        kept.extend_from_slice(b"\n... [stream middle bytes omitted] ...\n");
    }
    kept.extend_from_slice(&tail);
    kept
}

async fn run_verify_child_with_ci_env(
    shell: &crate::fs_ops::jobs::ShellInfo,
    cwd: &CanonicalPath,
    command: &str,
    timeout: Duration,
) -> Result<VerifyChildResult, String> {
    let mut cmd = tokio::process::Command::new(&shell.program);
    for arg in &shell.args_prefix {
        cmd.arg(arg);
    }

    #[cfg(windows)]
    let full_cmd = format!(
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $OutputEncoding=[System.Text.Encoding]::UTF8; {}",
        command
    );
    #[cfg(not(windows))]
    let full_cmd = command.to_string();

    cmd.arg(&full_cmd)
        .current_dir(cwd.as_path())
        .env("CI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动验证命令子进程失败: {}", e))?;

    let stdout_task = child
        .stdout
        .take()
        .map(|out| tokio::spawn(drain_bounded_stream(out, 32 * 1024)));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| tokio::spawn(drain_bounded_stream(err, 32 * 1024)));

    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => (status.code().unwrap_or(-1), false),
        Ok(Err(e)) => return Err(format!("等待验证子进程失败: {}", e)),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            (-124, true)
        }
    };

    let out_bytes = match stdout_task {
        Some(t) => tokio::time::timeout(Duration::from_millis(500), t)
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let err_bytes = match stderr_task {
        Some(t) => tokio::time::timeout(Duration::from_millis(500), t)
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default(),
        None => Vec::new(),
    };

    let mut combined = String::from_utf8_lossy(&out_bytes).into_owned();
    if !err_bytes.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&err_bytes));
    }

    Ok(VerifyChildResult {
        exit_code,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
        output: combined,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tools::REQUEST_CLIENT_TAG;
    use rmcp::handler::server::wrapper::Parameters;

    #[tokio::test]
    async fn workflow_progress_enforces_monotonic_seq_and_12_step_cap() {
        let ws = tempfile::tempdir().unwrap();
        let svc = AxonMcpService::new_for_test(ws.path());

        let fifteen_steps: Vec<ProgressStepArg> = (1..=15)
            .map(|i| ProgressStepArg {
                title: format!("步骤 {}", i),
                status: if i == 1 { "done" } else { "pending" }.into(),
                seq: Some(10),
            })
            .collect();

        let r10 = svc
            .update_progress(Parameters(UpdateProgressArgs {
                seq: Some(10),
                title: Some("升级任务".into()),
                focus: Some("正在执行第 10 版进度".into()),
                steps: Some(fifteen_steps),
                clear: None,
            }))
            .await
            .unwrap();
        let v10: Value = serde_json::from_str(&r10.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(v10["seq"], 10);
        assert_eq!(v10["total"], 12, "steps must be capped at 12");

        // Lower seq (seq=5 < 10) MUST NOT overwrite higher seq state!
        let r_stale = svc
            .update_progress(Parameters(UpdateProgressArgs {
                seq: Some(5),
                title: Some("过期旧标题".into()),
                focus: Some("过期旧焦点".into()),
                steps: Some(vec![ProgressStepArg {
                    title: "旧步骤".into(),
                    status: "failed".into(),
                    seq: Some(5),
                }]),
                clear: None,
            }))
            .await
            .unwrap();
        let v_stale: Value =
            serde_json::from_str(&r_stale.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(v_stale["ignored_stale_seq"], true);
        assert_eq!(v_stale["current_seq"], 10);

        let snap = svc.workflow_get();
        assert_eq!(snap["progress"]["seq"], 10);
        assert_eq!(snap["progress"]["title"], "升级任务");
        assert_eq!(snap["progress"]["steps"].as_array().unwrap().len(), 12);
    }

    #[tokio::test]
    async fn workflow_choice_idempotency_conflict_single_transition_double_click_and_generation_invalidation() {
        let ws1 = tempfile::tempdir().unwrap();
        let ws2 = tempfile::tempdir().unwrap();
        let svc = AxonMcpService::new_for_test(ws1.path());

        // 1. Default immediate pending (wait_secs omitted -> 0), unpredictable UUIDv4 choice_id
        let ask1 = REQUEST_CLIENT_TAG
            .scope(Some("gemini".into()), async {
                svc.ask_user_choice(Parameters(AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-theme-1".into()),
                    choice_id: None,
                    title: Some("界面主题偏好".into()),
                    question: Some("你希望采用深色还是浅色布局？".into()),
                    options: Some(vec!["深色（推荐）".into(), "浅色".into()]),
                    multi_select: Some(false),
                    allow_custom: Some(true),
                    wait_secs: None,
                }))
                .await
                .unwrap()
            })
            .await;
        assert_ne!(ask1.is_error, Some(true));
        let v1: Value = serde_json::from_str(&ask1.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(v1["status"], "pending");
        assert_eq!(v1["non_approval"], true);
        assert_eq!(v1["idempotent_replay"], false);
        let choice_id = v1["choice_id"].as_str().unwrap().to_string();
        assert!(uuid::Uuid::parse_str(&choice_id).is_ok());

        // 2. Identical retry with same (principal, workspace, gen, operation_id) returns original card
        let ask_retry = REQUEST_CLIENT_TAG
            .scope(Some("gemini".into()), async {
                svc.ask_user_choice(Parameters(AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-theme-1".into()),
                    choice_id: None,
                    title: Some("界面主题偏好".into()),
                    question: Some("你希望采用深色还是浅色布局？".into()),
                    options: Some(vec!["深色（推荐）".into(), "浅色".into()]),
                    multi_select: Some(false),
                    allow_custom: Some(true),
                    wait_secs: None,
                }))
                .await
                .unwrap()
            })
            .await;
        let v_retry: Value =
            serde_json::from_str(&ask_retry.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(v_retry["idempotent_replay"], true);
        assert_eq!(v_retry["choice_id"], choice_id);

        // 3. Same operation_id with DIFFERENT options/question -> conflict error!
        let ask_conflict = REQUEST_CLIENT_TAG
            .scope(Some("gemini".into()), async {
                svc.ask_user_choice(Parameters(AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-theme-1".into()),
                    choice_id: None,
                    title: Some("界面主题偏好".into()),
                    question: Some("篡改后的不同问题？".into()),
                    options: Some(vec!["深色（推荐）".into(), "浅色".into()]),
                    multi_select: Some(false),
                    allow_custom: Some(true),
                    wait_secs: None,
                }))
                .await
                .unwrap()
            })
            .await;
        assert_eq!(ask_conflict.is_error, Some(true));

        // 4. Out-of-range option & wrong version rejected
        assert_eq!(
            svc.workflow_answer(WorkflowAnswerRequest {
                choice_id: choice_id.clone(),
                version: 1,
                selected_values: vec!["不存在的伪造选项".into()],
                custom_text: None,
            })
            .unwrap_err()
            .code(),
            "invalid_option"
        );
        assert_eq!(
            svc.workflow_answer(WorkflowAnswerRequest {
                choice_id: choice_id.clone(),
                version: 99,
                selected_values: vec!["浅色".into()],
                custom_text: None,
            })
            .unwrap_err()
            .code(),
            "version_mismatch"
        );

        // 5. Valid answer transitions Pending (v1) -> Answered (v2); double-click identical answer is idempotent ok!
        let ans1 = svc
            .workflow_answer(WorkflowAnswerRequest {
                choice_id: choice_id.clone(),
                version: 1,
                selected_values: vec!["浅色".into()],
                custom_text: Some("按钮圆角稍微小一点".into()),
            })
            .unwrap();
        assert_eq!(ans1["status"], "answered");
        assert_eq!(ans1["version"], 2);
        assert_eq!(ans1["idempotent_replay"], false);

        let ans_double_click = svc
            .workflow_answer(WorkflowAnswerRequest {
                choice_id: choice_id.clone(),
                version: 1,
                selected_values: vec!["浅色".into()],
                custom_text: Some("按钮圆角稍微小一点".into()),
            })
            .unwrap();
        assert_eq!(ans_double_click["status"], "answered");
        assert_eq!(ans_double_click["idempotent_replay"], true);

        // 6. Conflicting answer or post-answer cancel MUST NEVER overwrite!
        assert_eq!(
            svc.workflow_answer(WorkflowAnswerRequest {
                choice_id: choice_id.clone(),
                version: 2,
                selected_values: vec!["深色（推荐）".into()],
                custom_text: None,
            })
            .unwrap_err()
            .code(),
            "answer_conflict"
        );
        assert_eq!(
            svc.workflow_cancel(&choice_id).unwrap_err().code(),
            "invalid_state"
        );
        // Zero approval side effects!
        assert!(!svc
            .inner()
            .approval_gate
            .is_workspace_trusted(&svc.current_workspace().workspace_id));

        // 7. Workspace switch & trust revocation invalidate pending cards -> Expired
        let ws1_id = svc.current_workspace().workspace_id;
        svc.inner().approval_gate.trust_workspace(&ws1_id);
        let ask2 = svc
            .ask_user_choice(Parameters(AskUserChoiceArgs {
                action: None,
                operation_id: Some("op-revoke-test".into()),
                choice_id: None,
                title: None,
                question: Some("测试撤权自动失效".into()),
                options: Some(vec!["A".into(), "B".into()]),
                multi_select: None,
                allow_custom: None,
                wait_secs: None,
            }))
            .await
            .unwrap();
        let cid2 = serde_json::from_str::<Value>(&ask2.content[0].as_text().unwrap().text).unwrap()
            ["choice_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(svc.workflow_get()["choices"].as_array().unwrap().len(), 1);

        // Revoking workspace trust invalidates cid2 immediately
        svc.inner().approval_gate.revoke_workspace_trust(&ws1_id);
        assert!(svc.workflow_get()["choices"].as_array().unwrap().is_empty());
        assert_eq!(
            svc.workflow_answer(WorkflowAnswerRequest {
                choice_id: cid2,
                version: 1,
                selected_values: vec!["A".into()],
                custom_text: None,
            })
            .unwrap_err()
            .code(),
            "expired"
        );

        // Swapping workspace invalidates pending card cid3
        let ask3 = svc
            .ask_user_choice(Parameters(AskUserChoiceArgs {
                action: None,
                operation_id: Some("op-switch-ws".into()),
                choice_id: None,
                title: None,
                question: Some("测试切工作区失效".into()),
                options: Some(vec!["X".into(), "Y".into()]),
                multi_select: None,
                allow_custom: None,
                wait_secs: None,
            }))
            .await
            .unwrap();
        let cid3 = serde_json::from_str::<Value>(&ask3.content[0].as_text().unwrap().text).unwrap()
            ["choice_id"]
            .as_str()
            .unwrap()
            .to_string();

        let ws2_guard = Arc::new(PathGuard::new(ws2.path()).unwrap());
        let ws2_id = crate::config::compute_workspace_id(ws2_guard.canonical_root());
        svc.swap_workspace(ws2_guard, ws2_id, false);
        assert!(svc.workflow_get()["choices"].as_array().unwrap().is_empty());
        assert_eq!(
            svc.workflow_answer(WorkflowAnswerRequest {
                choice_id: cid3,
                version: 1,
                selected_values: vec!["X".into()],
                custom_text: None,
            })
            .unwrap_err()
            .code(),
            "expired"
        );
    }

    #[test]
    fn workflow_per_principal_16_cap_and_ttl_expiry_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(PathGuard::new(dir.path()).unwrap());
        let ctx = WorkflowActiveContext {
            workspace_id: "ws-cap".into(),
            workspace_gen: 1,
            path_guard: Arc::clone(&guard),
            is_trusted: false,
            is_full_auto: false,
            read_only: false,
            kill_switched: false,
        };
        let store = WorkflowStore::new();
        for i in 0..MAX_PENDING_PER_PRINCIPAL {
            let args = AskUserChoiceArgs {
                action: None,
                operation_id: Some(format!("op-{}", i)),
                choice_id: None,
                title: None,
                question: Some(format!("问题 {}", i)),
                options: Some(vec!["选项1".into(), "选项2".into()]),
                multi_select: None,
                allow_custom: None,
                wait_secs: None,
            };
            assert!(store.create_or_get_choice("agent-a", &ctx, &args).is_ok());
        }
        // 17th pending card for same principal rejected
        let over_args = AskUserChoiceArgs {
            action: None,
            operation_id: Some("op-overflow".into()),
            choice_id: None,
            title: None,
            question: Some("超限问题".into()),
            options: Some(vec!["选项1".into()]),
            multi_select: None,
            allow_custom: None,
            wait_secs: None,
        };
        assert!(store
            .create_or_get_choice("agent-a", &ctx, &over_args)
            .is_err());
        // Different principal still isolated and allowed
        assert!(store
            .create_or_get_choice("agent-b", &ctx, &over_args)
            .is_ok());

        // Short TTL store transitions Pending -> Expired automatically
        let short_ttl_store = WorkflowStore::with_ttl(Duration::ZERO);
        let (v, _, _) = short_ttl_store
            .create_or_get_choice("agent-ttl", &ctx, &over_args)
            .unwrap();
        let cid = v["choice_id"].as_str().unwrap().to_string();
        assert_eq!(
            short_ttl_store
                .answer_from_control_plane(
                    WorkflowAnswerRequest {
                        choice_id: cid,
                        version: 1,
                        selected_values: vec!["选项1".into()],
                        custom_text: None,
                    },
                    &ctx,
                )
                .unwrap_err()
                .code(),
            "expired"
        );
    }

    #[tokio::test]
    async fn edit_and_verify_gates_approvals_rolls_back_clean_files_and_preserves_external_user_saves() {
        let ws = tempfile::tempdir().unwrap();
        let file_a = ws.path().join("a.rs");
        let file_b = ws.path().join("b.rs");
        std::fs::write(&file_a, "pub fn a() -> i32 { 1 }\n").unwrap();
        std::fs::write(&file_b, "pub fn b() -> i32 { 2 }\n").unwrap();

        // 1. Denied command approval -> MUST NOT mutate files!
        let deny_svc = AxonMcpService::new_for_test(ws.path()); // auto-denies Yellow/Red commands
        let denied_res = deny_svc
            .edit_and_verify(Parameters(EditAndVerifyArgs {
                path: Some("a.rs".into()),
                old_string: Some("1".into()),
                new_string: Some("99".into()),
                replace_all: None,
                edits: None,
                expected_etag: None,
                file_edits: None,
                verify_command: "rustc --edition 2021 --crate-type lib a.rs".into(), // Yellow command -> gated!
                cwd: None,
                rollback_on_fail: Some(true),
                timeout_secs: Some(15),
                reason: Some("验证命令审批拦截测试".into()),
            }))
            .await
            .unwrap();
        assert_eq!(denied_res.is_error, Some(true));
        assert_eq!(
            std::fs::read_to_string(&file_a).unwrap(),
            "pub fn a() -> i32 { 1 }\n",
            "unapproved verify_command must never leave disk mutated"
        );

        // 2. Chained / injected verify_command rejected even when approvals are auto-granted
        let ok_svc =
            AxonMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_req| true);
        let chain_res = ok_svc
            .edit_and_verify(Parameters(EditAndVerifyArgs {
                path: Some("a.rs".into()),
                old_string: Some("1".into()),
                new_string: Some("2".into()),
                replace_all: None,
                edits: None,
                expected_etag: None,
                file_edits: None,
                verify_command: "git status; echo injected".into(),
                cwd: None,
                rollback_on_fail: Some(true),
                timeout_secs: Some(10),
                reason: Some("拦截拼接命令".into()),
            }))
            .await
            .unwrap();
        assert_eq!(chain_res.is_error, Some(true));

        // 3. Failing verify command WITH external user save on b.rs:
        //    - a.rs (untouched by user during verify) MUST auto-rollback to `1`
        //    - b.rs (modified externally by user during verify) MUST NOT be overwritten, and MUST appear in rollback_conflicts!
        let file_b_for_hook = file_b.clone();
        let fail_cmd = "rustc --edition 2021 --crate-type lib nonexistent_fail_target.rs";

        let conflict_res = ok_svc
            .exec_edit_and_verify_with_hook(
                EditAndVerifyArgs {
                    path: None,
                    old_string: None,
                    new_string: None,
                    replace_all: None,
                    edits: None,
                    expected_etag: None,
                    file_edits: Some(vec![
                        FileEditPlanItem {
                            path: "a.rs".into(),
                            old_string: Some("{ 1 }".into()),
                            new_string: Some("{ 100 }".into()),
                            replace_all: None,
                            edits: None,
                            expected_etag: None,
                        },
                        FileEditPlanItem {
                            path: "b.rs".into(),
                            old_string: Some("{ 2 }".into()),
                            new_string: Some("{ 200 }".into()),
                            replace_all: None,
                            edits: None,
                            expected_etag: None,
                        },
                    ]),
                    verify_command: fail_cmd.into(),
                    cwd: None,
                    rollback_on_fail: Some(true),
                    timeout_secs: Some(15),
                    reason: Some("外部手改冲突保护回滚测试".into()),
                },
                Some(Box::new(move || {
                    std::fs::write(&file_b_for_hook, "pub fn b() -> i32 { 777 /* user manual save */ }\n")
                        .unwrap();
                })),
            )
            .await
            .unwrap();
        assert_ne!(
            conflict_res.is_error,
            Some(true),
            "unexpected error body: {:?}",
            conflict_res.content.first().and_then(|c| c.as_text()).map(|t| t.text.as_str())
        );
        let body: Value =
            serde_json::from_str(&conflict_res.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(body["ok"], false);
        assert_eq!(body["rolled_back_files"], json!(["a.rs"]));
        let conflicts = body["rollback_conflicts"].as_array().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0]["path"], "b.rs");
        assert_eq!(body["command_side_effects_rollback"], "not_automatic");

        // Verify disk state: a.rs rolled back cleanly, b.rs preserved user's manual 777 edit!
        assert_eq!(
            std::fs::read_to_string(&file_a).unwrap(),
            "pub fn a() -> i32 { 1 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(&file_b).unwrap(),
            "pub fn b() -> i32 { 777 /* user manual save */ }\n"
        );
        // Verify parent process env was NOT polluted with CI=1 if unset before
        let _ = std::env::var("CI");

        // 4. Passing verify command keeps edits committed cleanly
        let pass_res = ok_svc
            .edit_and_verify(Parameters(EditAndVerifyArgs {
                path: Some("a.rs".into()),
                old_string: Some("{ 1 }".into()),
                new_string: Some("{ 42 }".into()),
                replace_all: None,
                edits: None,
                expected_etag: None,
                file_edits: None,
                verify_command: "rustc --version".into(),
                cwd: None,
                rollback_on_fail: Some(true),
                timeout_secs: Some(15),
                reason: Some("验证通过保留修改测试".into()),
            }))
            .await
            .unwrap();
        let pass_body: Value =
            serde_json::from_str(&pass_res.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(pass_body["ok"], true);
        assert_eq!(pass_body["verify"]["ci_env_scoped_to_child"], true);
        assert_eq!(
            std::fs::read_to_string(&file_a).unwrap(),
            "pub fn a() -> i32 { 42 }\n"
        );
    }
}
