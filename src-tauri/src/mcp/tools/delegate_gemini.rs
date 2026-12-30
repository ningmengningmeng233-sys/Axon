//! 异步 Gemini 任务派发、平滑防超时与 3 连败自动熔断引擎（借鉴 MIT `hejingzhouai/geminidock`）。
//!
//! 设计要点：
//! 1. 严格复用本机 WebQuota 中继 `127.0.0.1:<relay_port>/v1/chat/completions`（`no_proxy()` +
//!    `webquota_local_key` Bearer 鉴权，零外部直连、零凭据落盘/泄漏）。
//! 2. 在已授权工作区 `<workspace>/.gemini-task/<task_id>/` 下落盘 `brief.md`、`.alive` 与 `result.md`。
//! 3. `wait_seconds`（默认 120，范围 5..=145）内未完成时**不取消后台任务**，平滑返回 `running`
//!    与路径元数据，彻底规避 MCP 客户端 3 分钟硬超时。
//! 4. 质量门禁：非空 + 末行 `DONE` 标记 + 最多 1 次结构补全追问；连续 3 连败触发 `circuit_open`
//!    自动熔断，支持桌面端 `reset_delegate_circuit` 一键复位。

use crate::config::{atomic_write_bytes, compute_workspace_id};
use crate::log_vault::{redact_str, ActivityStatus};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{model::CallToolResult, schemars, ErrorData};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::watch;

use super::{now_unix_ms, truncate_utf8_bytes, AxonMcpService};

pub const DEFAULT_WAIT_SECONDS: u64 = 120;
pub const MIN_WAIT_SECONDS: u64 = 5;
pub const MAX_WAIT_SECONDS: u64 = 145;
pub const DELEGATE_FAILURE_CIRCUIT_THRESHOLD: u32 = 3;
const MAX_OVERVIEW_TASKS: usize = 20;
const MAX_RETAINED_TERMINAL_TASKS: usize = 64;
const DEFAULT_DELEGATE_MODEL: &str = "gemini-2.5-pro";
const MAX_PREVIEW_BYTES: usize = 600;
const MAX_RESULT_JSON_BYTES: usize = 24 * 1024;

/// 提供本机中继 `(relay_port, webquota_local_key)` 的回调句柄（由 `AppRuntimeState` 或测试注入）。
pub type RelayEndpointProviderFn = Arc<dyn Fn() -> Option<(u16, String)> + Send + Sync>;

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct GeminiDispatchArgs {
    /// 要派发给本机 Gemini 中继执行的任务书 / 提示词正文
    pub prompt: String,
    /// 可选任务标题（用于在桌面任务队列中展示）
    #[serde(default)]
    pub title: Option<String>,
    /// 可选模型名称（留空则使用默认模型）
    #[serde(default)]
    pub model: Option<String>,
    /// 本次 MCP 调用最多同步等待秒数（默认 120，范围 5..=145；超时不杀任务，平滑返回 running）
    #[serde(default)]
    pub wait_seconds: Option<u64>,
    /// 可选已授权工作区 ID（留空则使用当前主工作区）
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct GeminiFollowupArgs {
    /// 要继续追问的已有任务 ID
    pub task_id: String,
    /// 追问内容
    pub prompt: String,
    /// 本次 MCP 调用最多同步等待秒数（默认 120，范围 5..=145；超时不杀任务，平滑返回 running）
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct GeminiStatusArgs {
    /// 可选任务 ID；传入时返回该任务详情与 result.md 预览，留空返回最近 20 条任务列表与熔断状态
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct GeminiCancelArgs {
    /// 要取消的任务 ID
    pub task_id: String,
}

/// 与前端 `DelegateTaskState` 严格一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateTaskState {
    Running,
    Done,
    Partial,
    Failed,
    Cancelled,
}

/// 与前端 `DelegateTaskSummaryDto` 严格同名同型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateTaskSummaryDto {
    pub task_id: String,
    pub title: String,
    pub model: String,
    pub status: DelegateTaskState,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub elapsed_ms: u64,
    pub result_path: String,
    pub result_preview: String,
    pub error: Option<String>,
}

/// 与前端 `DelegateOverviewDto` 严格同名同型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateOverviewDto {
    pub tasks: Vec<DelegateTaskSummaryDto>,
    pub running_count: usize,
    pub consecutive_failures: u32,
    pub circuit_open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatMessage {
    role: String,
    content: String,
}

struct DelegateTaskRecord {
    task_id: String,
    title: String,
    model: String,
    status: DelegateTaskState,
    created_at_ms: u64,
    updated_at_ms: u64,
    finished_at_ms: Option<u64>,
    task_dir: PathBuf,
    brief_path: PathBuf,
    result_path: PathBuf,
    result_text: String,
    result_preview: String,
    error: Option<String>,
    messages: Vec<ChatMessage>,
    generation: u64,
    round_done_tx: watch::Sender<bool>,
    cancel_tx: Option<watch::Sender<bool>>,
}

impl DelegateTaskRecord {
    fn to_summary(&self, now_ms: u64) -> DelegateTaskSummaryDto {
        let end_ms = self.finished_at_ms.unwrap_or(now_ms);
        let elapsed_ms = end_ms.saturating_sub(self.created_at_ms);
        DelegateTaskSummaryDto {
            task_id: self.task_id.clone(),
            title: self.title.clone(),
            model: self.model.clone(),
            status: self.status,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            elapsed_ms,
            result_path: self.result_path.display().to_string(),
            result_preview: self.result_preview.clone(),
            error: self.error.clone(),
        }
    }
}

#[derive(Default)]
struct DelegateState {
    tasks: HashMap<String, DelegateTaskRecord>,
    consecutive_failures: u32,
    circuit_open: bool,
}

pub struct DelegateManager {
    state: Mutex<DelegateState>,
    relay_provider: RwLock<Option<RelayEndpointProviderFn>>,
}

impl Default for DelegateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DelegateManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DelegateState::default()),
            relay_provider: RwLock::new(None),
        }
    }

    pub fn set_relay_provider(&self, provider: RelayEndpointProviderFn) {
        *self
            .relay_provider
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(provider);
    }

    fn resolve_relay_endpoint(&self) -> Result<(u16, String), AppError> {
        let provider = self
            .relay_provider
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(cb) = provider else {
            return Err(AppError::State(
                "尚未绑定本机 WebQuota 中继服务，请先在桌面端开启本机网页额度中继".into(),
            ));
        };
        let Some((port, key)) = cb() else {
            return Err(AppError::State(
                "本机 WebQuota 中继未就绪或缺少 webquota_local_key，请先启动网页额度中继".into(),
            ));
        };
        let trimmed_key = key.trim().to_string();
        if port == 0 || trimmed_key.is_empty() {
            return Err(AppError::State(
                "本机 WebQuota 中继端口或本地密钥无效，请检查中继配置".into(),
            ));
        }
        Ok((port, trimmed_key))
    }

    pub fn overview(&self) -> DelegateOverviewDto {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let now_ms = now_unix_ms();
        let mut all: Vec<DelegateTaskSummaryDto> =
            st.tasks.values().map(|r| r.to_summary(now_ms)).collect();
        let running_count = all
            .iter()
            .filter(|t| t.status == DelegateTaskState::Running)
            .count();
        all.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
        });
        all.truncate(MAX_OVERVIEW_TASKS);
        DelegateOverviewDto {
            tasks: all,
            running_count,
            consecutive_failures: st.consecutive_failures,
            circuit_open: st.circuit_open,
        }
    }

    pub fn get_task_detail(&self, task_id: &str) -> Option<(DelegateTaskSummaryDto, String, String)> {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let rec = st.tasks.get(task_id.trim())?;
        let now_ms = now_unix_ms();
        Some((
            rec.to_summary(now_ms),
            rec.brief_path.display().to_string(),
            rec.result_text.clone(),
        ))
    }

    pub fn reset_circuit(&self) -> DelegateOverviewDto {
        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            st.consecutive_failures = 0;
            st.circuit_open = false;
        }
        self.overview()
    }

    pub fn cancel_task(&self, task_id: &str) -> Result<DelegateOverviewDto, AppError> {
        let tid = task_id.trim();
        if tid.is_empty() {
            return Err(AppError::Config("task_id 不能为空".into()));
        }
        let alive_to_remove: Option<PathBuf>;
        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let Some(rec) = st.tasks.get_mut(tid) else {
                return Err(AppError::State(format!("未找到任务：{}", tid)));
            };
            if rec.status == DelegateTaskState::Running {
                if let Some(tx) = rec.cancel_tx.take() {
                    let _ = tx.send(true);
                }
                let now_ms = now_unix_ms();
                rec.status = DelegateTaskState::Cancelled;
                rec.updated_at_ms = now_ms;
                rec.finished_at_ms = Some(now_ms);
                rec.error = Some("任务已取消".into());
                let _ = rec.round_done_tx.send(true);
                alive_to_remove = Some(rec.task_dir.join(".alive"));
            } else {
                alive_to_remove = None;
            }
        }
        if let Some(alive) = alive_to_remove {
            let _ = fs::remove_file(alive);
        }
        Ok(self.overview())
    }

    pub async fn dispatch_with_wait(
        self: &Arc<Self>,
        workspace_root: &Path,
        prompt: String,
        title: Option<String>,
        model: Option<String>,
        wait_dur: Duration,
    ) -> Result<Value, AppError> {
        let clean_prompt = prompt.trim().to_string();
        if clean_prompt.is_empty() {
            return Err(AppError::Config("prompt 不能为空".into()));
        }
        let (relay_port, local_key) = self.resolve_relay_endpoint()?;

        {
            let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.circuit_open {
                return Err(AppError::State(format!(
                    "连续 {} 次派发失败已触发自动熔断（circuit_open），请排查本机中继后在桌面端点击重置熔断再试",
                    st.consecutive_failures
                )));
            }
        }

        let now_ms = now_unix_ms();
        let mut rand = [0u8; 4];
        crate::crypto_util::random_bytes(&mut rand);
        let task_id = format!("gem_{}_{}", now_ms, crate::crypto_util::hex_encode(&rand));
        let clean_title = title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, 120))
            .unwrap_or_else(|| derive_title_from_prompt(&clean_prompt));
        let clean_model = model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_utf8_bytes(s, 96))
            .unwrap_or_else(|| DEFAULT_DELEGATE_MODEL.to_string());

        let task_dir = workspace_root.join(".gemini-task").join(&task_id);
        fs::create_dir_all(&task_dir)
            .map_err(|e| AppError::Io(format!("创建任务目录 .gemini-task 失败: {}", e)))?;
        let brief_path = task_dir.join("brief.md");
        let result_path = task_dir.join("result.md");
        let alive_path = task_dir.join(".alive");
        atomic_write_bytes(&brief_path, clean_prompt.as_bytes())
            .map_err(|e| AppError::Io(format!("写入 brief.md 失败: {}", e)))?;
        atomic_write_bytes(&alive_path, format!("{}\n{}\n", task_id, now_ms).as_bytes())
            .map_err(|e| AppError::Io(format!("写入 .alive 失败: {}", e)))?;

        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: DELEGATE_SYSTEM_PROMPT.to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: clean_prompt,
            },
        ];

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (round_done_tx, round_done_rx) = watch::channel(false);
        let generation = 1u64;

        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_old_terminal_tasks(&mut st.tasks);
            st.tasks.insert(
                task_id.clone(),
                DelegateTaskRecord {
                    task_id: task_id.clone(),
                    title: clean_title,
                    model: clean_model.clone(),
                    status: DelegateTaskState::Running,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                    finished_at_ms: None,
                    task_dir: task_dir.clone(),
                    brief_path: brief_path.clone(),
                    result_path: result_path.clone(),
                    result_text: String::new(),
                    result_preview: String::new(),
                    error: None,
                    messages: messages.clone(),
                    generation,
                    round_done_tx,
                    cancel_tx: Some(cancel_tx),
                },
            );
        }

        self.spawn_round_worker(
            task_id.clone(),
            generation,
            relay_port,
            local_key,
            clean_model,
            messages,
            task_dir,
            result_path,
            cancel_rx,
        );

        Ok(self
            .wait_or_return_running(&task_id, round_done_rx, wait_dur)
            .await)
    }

    pub async fn followup_with_wait(
        self: &Arc<Self>,
        task_id: &str,
        prompt: String,
        wait_dur: Duration,
    ) -> Result<Value, AppError> {
        let tid = task_id.trim().to_string();
        if tid.is_empty() {
            return Err(AppError::Config("task_id 不能为空".into()));
        }
        let clean_prompt = prompt.trim().to_string();
        if clean_prompt.is_empty() {
            return Err(AppError::Config("追问内容 prompt 不能为空".into()));
        }
        let (relay_port, local_key) = self.resolve_relay_endpoint()?;

        let (model, messages, task_dir, brief_path, result_path, generation, round_done_rx, cancel_rx);
        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.circuit_open {
                return Err(AppError::State(format!(
                    "连续 {} 次派发失败已触发自动熔断（circuit_open），请先在桌面端重置熔断",
                    st.consecutive_failures
                )));
            }
            let Some(rec) = st.tasks.get_mut(&tid) else {
                return Err(AppError::State(format!("未找到要追问的任务：{}", tid)));
            };
            if rec.status == DelegateTaskState::Running {
                return Err(AppError::State(
                    "该任务仍在后台执行中，请等待本轮完成或先取消后再追问".into(),
                ));
            }
            let now_ms = now_unix_ms();
            rec.messages.push(ChatMessage {
                role: "user".to_string(),
                content: clean_prompt.clone(),
            });
            rec.generation = rec.generation.saturating_add(1);
            rec.status = DelegateTaskState::Running;
            rec.updated_at_ms = now_ms;
            rec.finished_at_ms = None;
            rec.error = None;
            let (tx, rx) = watch::channel(false);
            let (done_tx, done_rx) = watch::channel(false);
            rec.cancel_tx = Some(tx);
            rec.round_done_tx = done_tx;

            model = rec.model.clone();
            messages = rec.messages.clone();
            task_dir = rec.task_dir.clone();
            brief_path = rec.brief_path.clone();
            result_path = rec.result_path.clone();
            generation = rec.generation;
            round_done_rx = done_rx;
            cancel_rx = rx;
        }

        // 将追问追加到 brief.md 并重新写入 .alive
        let _ = fs::create_dir_all(&task_dir);
        let prev_brief = fs::read_to_string(&brief_path).unwrap_or_default();
        let updated_brief = if prev_brief.is_empty() {
            clean_prompt
        } else {
            format!("{}\n\n---\n### Followup #{}\n{}\n", prev_brief, generation, clean_prompt)
        };
        let _ = atomic_write_bytes(&brief_path, updated_brief.as_bytes());
        let _ = atomic_write_bytes(
            &task_dir.join(".alive"),
            format!("{}\n{}\n", tid, now_unix_ms()).as_bytes(),
        );

        self.spawn_round_worker(
            tid.clone(),
            generation,
            relay_port,
            local_key,
            model,
            messages,
            task_dir,
            result_path,
            cancel_rx,
        );

        Ok(self
            .wait_or_return_running(&tid, round_done_rx, wait_dur)
            .await)
    }

    fn spawn_round_worker(
        self: &Arc<Self>,
        task_id: String,
        generation: u64,
        relay_port: u16,
        local_key: String,
        model: String,
        mut messages: Vec<ChatMessage>,
        task_dir: PathBuf,
        result_path: PathBuf,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = run_relay_with_quality_gate(
                relay_port,
                &local_key,
                &model,
                &mut messages,
                &mut cancel_rx,
            )
            .await;

            // 后台协程结束时清理 .alive 标记
            let _ = fs::remove_file(task_dir.join(".alive"));

            match outcome {
                RoundWorkerOutcome::Cancelled => {
                    let mut st = mgr.state.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(rec) = st.tasks.get_mut(&task_id) {
                        if rec.generation == generation && rec.status == DelegateTaskState::Running {
                            let now_ms = now_unix_ms();
                            rec.status = DelegateTaskState::Cancelled;
                            rec.updated_at_ms = now_ms;
                            rec.finished_at_ms = Some(now_ms);
                            rec.error = Some("任务已取消".into());
                            rec.cancel_tx = None;
                            let _ = rec.round_done_tx.send(true);
                        }
                    }
                }
                RoundWorkerOutcome::Success {
                    status,
                    result_text,
                    note,
                } => {
                    let write_err = atomic_write_bytes(&result_path, result_text.as_bytes()).err();
                    let preview = build_result_preview(&result_text);
                    let mut st = mgr.state.lock().unwrap_or_else(|p| p.into_inner());
                    let should_reset_circuit = if let Some(rec) = st.tasks.get_mut(&task_id) {
                        if rec.generation == generation && rec.status == DelegateTaskState::Running {
                            let now_ms = now_unix_ms();
                            rec.messages = messages;
                            rec.result_text = result_text;
                            rec.result_preview = preview;
                            rec.status = status;
                            rec.updated_at_ms = now_ms;
                            rec.finished_at_ms = Some(now_ms);
                            rec.error = write_err
                                .map(|e| format!("结果写入 result.md 失败: {}", e))
                                .or(note);
                            rec.cancel_tx = None;
                            let _ = rec.round_done_tx.send(true);
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if should_reset_circuit {
                        // 成功/部分成功重置连续失败计数与熔断器
                        st.consecutive_failures = 0;
                        st.circuit_open = false;
                    }
                }
                RoundWorkerOutcome::Failed(err_msg) => {
                    let safe_err = redact_str(&err_msg);
                    let mut st = mgr.state.lock().unwrap_or_else(|p| p.into_inner());
                    let should_count = st
                        .tasks
                        .get(&task_id)
                        .is_some_and(|r| r.generation == generation && r.status == DelegateTaskState::Running);
                    if should_count {
                        st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                        if st.consecutive_failures >= DELEGATE_FAILURE_CIRCUIT_THRESHOLD {
                            st.circuit_open = true;
                        }
                        if let Some(rec) = st.tasks.get_mut(&task_id) {
                            let now_ms = now_unix_ms();
                            rec.status = DelegateTaskState::Failed;
                            rec.updated_at_ms = now_ms;
                            rec.finished_at_ms = Some(now_ms);
                            rec.error = Some(safe_err);
                            rec.cancel_tx = None;
                            let _ = rec.round_done_tx.send(true);
                        }
                    }
                }
            }
        });
    }

    async fn wait_or_return_running(
        &self,
        task_id: &str,
        mut round_done_rx: watch::Receiver<bool>,
        wait_dur: Duration,
    ) -> Value {
        let _ = tokio::time::timeout(wait_dur, round_done_rx.wait_for(|&done| done)).await;

        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let now_ms = now_unix_ms();
        let Some(rec) = st.tasks.get(task_id) else {
            return json!({
                "status": "failed",
                "task_id": task_id,
                "error": "任务记录已不存在",
            });
        };

        if rec.status == DelegateTaskState::Running {
            // 超时平滑返回 running，绝不取消后台任务
            return json!({
                "status": "running",
                "task_id": rec.task_id,
                "title": rec.title,
                "model": rec.model,
                "brief_path": rec.brief_path.display().to_string(),
                "result_path": rec.result_path.display().to_string(),
                "updated_at_ms": rec.updated_at_ms,
                "message": "任务仍在后台执行（已平滑转后台以防止客户端超时），请勿重复派发；请稍后调用 gemini_status 查询进度",
            });
        }

        let clipped_result = truncate_utf8_bytes(&rec.result_text, MAX_RESULT_JSON_BYTES);
        json!({
            "status": rec.status,
            "task_id": rec.task_id,
            "title": rec.title,
            "model": rec.model,
            "brief_path": rec.brief_path.display().to_string(),
            "result_path": rec.result_path.display().to_string(),
            "result_preview": rec.result_preview,
            "result": clipped_result,
            "updated_at_ms": rec.updated_at_ms,
            "elapsed_ms": rec.to_summary(now_ms).elapsed_ms,
            "error": rec.error,
            "consecutive_failures": st.consecutive_failures,
            "circuit_open": st.circuit_open,
        })
    }
}

const DELEGATE_SYSTEM_PROMPT: &str = "\
你是智枢本地异步任务执行代理。请直接给出清晰、结构化、可直接落地的完整结论；\
当且仅当全部内容已完整输出完毕时，在回复的最后一行单独输出 `DONE`。";

const QUALITY_FOLLOWUP_PROMPT: &str = "\
你的上一轮输出缺少结尾 `DONE` 标记或结构不完整。请补全遗漏内容，并在最后一行单独输出 `DONE`。";

enum RoundWorkerOutcome {
    Success {
        status: DelegateTaskState,
        result_text: String,
        note: Option<String>,
    },
    Failed(String),
    Cancelled,
}

/// 检查输出末行是否为独立 `DONE` 标记（参考 MIT `geminidock/run_status.py::has_done`）。
pub fn has_done_marker(text: &str) -> bool {
    let Some(last_line) = text.lines().rev().find(|l| !l.trim().is_empty()) else {
        return false;
    };
    let cleaned = last_line.trim_matches(|c: char| matches!(c, '`' | '*' | '_' | ' ' | '\t' | '\r'));
    cleaned == "DONE"
}

fn build_result_preview(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    truncate_utf8_bytes(trimmed, MAX_PREVIEW_BYTES)
}

fn derive_title_from_prompt(prompt: &str) -> String {
    let first_line = prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("Gemini 异步任务");
    truncate_utf8_bytes(first_line, 64)
}

fn prune_old_terminal_tasks(tasks: &mut HashMap<String, DelegateTaskRecord>) {
    let terminal_count = tasks
        .values()
        .filter(|r| r.status != DelegateTaskState::Running)
        .count();
    if terminal_count < MAX_RETAINED_TERMINAL_TASKS {
        return;
    }
    let mut terminal_ids: Vec<(String, u64)> = tasks
        .iter()
        .filter(|(_, r)| r.status != DelegateTaskState::Running)
        .map(|(id, r)| (id.clone(), r.updated_at_ms))
        .collect();
    terminal_ids.sort_by_key(|(_, ts)| *ts);
    let drop_n = terminal_count.saturating_sub(MAX_RETAINED_TERMINAL_TASKS - 1);
    for (id, _) in terminal_ids.into_iter().take(drop_n) {
        tasks.remove(&id);
    }
}

fn build_local_relay_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("构造本机无代理 HTTP 客户端失败: {}", redact_str(&e.to_string())))
}

fn extract_chat_completion_text(val: &Value) -> Option<String> {
    let msg = val.get("choices")?.as_array()?.first()?.get("message")?;
    let content = msg.get("content")?;
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = content.as_array() {
        let mut out = String::new();
        for part in arr {
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(t);
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

async fn call_local_relay_once(
    client: &reqwest::Client,
    relay_port: u16,
    local_key: &str,
    model: &str,
    messages: &[ChatMessage],
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String, RelayCallErr> {
    if *cancel_rx.borrow() {
        return Err(RelayCallErr::Cancelled);
    }
    let url = format!("http://127.0.0.1:{}/v1/chat/completions", relay_port);
    let body_bytes = serde_json::to_vec(&json!({
        "model": model,
        "messages": messages,
        "stream": false,
    }))
    .map_err(|e| RelayCallErr::Error(format!("序列化中继请求体失败: {}", e)))?;

    let send_fut = async {
        let resp = client
            .post(&url)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", local_key))
            .body(body_bytes)
            .send()
            .await
            .map_err(|e| format!("调用本机中继失败: {}", redact_str(&e.to_string())))?;

        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("读取本机中继响应失败: {}", redact_str(&e.to_string())))?;

        if !status.is_success() {
            let preview = truncate_utf8_bytes(&redact_str(&String::from_utf8_lossy(&bytes)), 320);
            return Err(format!("本机中继返回 HTTP {}: {}", status.as_u16(), preview));
        }

        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("解析本机中继 JSON 失败: {}", e))?;
        let text = extract_chat_completion_text(&parsed)
            .ok_or_else(|| "本机中继响应缺少 choices[0].message.content".to_string())?;
        Ok(text)
    };

    tokio::select! {
        res = send_fut => res.map_err(RelayCallErr::Error),
        _ = wait_until_cancelled(cancel_rx) => Err(RelayCallErr::Cancelled),
    }
}

enum RelayCallErr {
    Cancelled,
    Error(String),
}

async fn wait_until_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    loop {
        if *cancel_rx.borrow() {
            return;
        }
        if cancel_rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

async fn run_relay_with_quality_gate(
    relay_port: u16,
    local_key: &str,
    model: &str,
    messages: &mut Vec<ChatMessage>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> RoundWorkerOutcome {
    let client = match build_local_relay_client() {
        Ok(c) => c,
        Err(e) => return RoundWorkerOutcome::Failed(e),
    };

    // 第 1 轮调用
    let first_reply = match call_local_relay_once(&client, relay_port, local_key, model, messages, cancel_rx).await {
        Ok(text) => text,
        Err(RelayCallErr::Cancelled) => return RoundWorkerOutcome::Cancelled,
        Err(RelayCallErr::Error(e)) => return RoundWorkerOutcome::Failed(e),
    };

    let first_non_empty = !first_reply.trim().is_empty();
    if first_non_empty && has_done_marker(&first_reply) {
        messages.push(ChatMessage {
            role: "assistant".to_string(),
            content: first_reply.clone(),
        });
        return RoundWorkerOutcome::Success {
            status: DelegateTaskState::Done,
            result_text: first_reply,
            note: None,
        };
    }

    // 质量门禁未直接达标：最多追加 1 次结构补全追问
    if first_non_empty {
        messages.push(ChatMessage {
            role: "assistant".to_string(),
            content: first_reply.clone(),
        });
    }
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: QUALITY_FOLLOWUP_PROMPT.to_string(),
    });

    match call_local_relay_once(&client, relay_port, local_key, model, messages, cancel_rx).await {
        Ok(second_reply) => {
            let second_non_empty = !second_reply.trim().is_empty();
            if second_non_empty {
                messages.push(ChatMessage {
                    role: "assistant".to_string(),
                    content: second_reply.clone(),
                });
            }
            let combined = match (first_non_empty, second_non_empty) {
                (true, true) => format!("{}\n\n{}", first_reply.trim_end(), second_reply.trim_start()),
                (true, false) => first_reply,
                (false, true) => second_reply,
                (false, false) => {
                    return RoundWorkerOutcome::Failed(
                        "质量门禁未通过：两轮调用均返回空内容".into(),
                    );
                }
            };
            if has_done_marker(&combined) {
                RoundWorkerOutcome::Success {
                    status: DelegateTaskState::Done,
                    result_text: combined,
                    note: None,
                }
            } else {
                RoundWorkerOutcome::Success {
                    status: DelegateTaskState::Partial,
                    result_text: combined,
                    note: Some("已执行 1 次结构补全追问，输出非空但仍缺少末尾 DONE 标记".into()),
                }
            }
        }
        Err(RelayCallErr::Cancelled) => RoundWorkerOutcome::Cancelled,
        Err(RelayCallErr::Error(e)) => {
            if first_non_empty {
                RoundWorkerOutcome::Success {
                    status: DelegateTaskState::Partial,
                    result_text: first_reply,
                    note: Some(format!("结构补全追问失败，已保留首轮输出: {}", e)),
                }
            } else {
                RoundWorkerOutcome::Failed(format!("首轮返回空内容且结构补全追问失败: {}", e))
            }
        }
    }
}

impl AxonMcpService {
    pub fn set_relay_endpoint_provider(&self, provider: RelayEndpointProviderFn) {
        self.inner.delegate.set_relay_provider(provider);
    }

    pub fn delegate_manager(&self) -> &Arc<DelegateManager> {
        &self.inner.delegate
    }

    pub(super) async fn handle_gemini_dispatch(
        &self,
        args: GeminiDispatchArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        let args_tokens = estimate_tokens(&args.prompt)
            + args.title.as_deref().map(estimate_tokens).unwrap_or(0)
            + args.model.as_deref().map(estimate_tokens).unwrap_or(0);
        self.notify_legal_tool_call(&ws, "gemini_dispatch");

        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_app_err(
                &ws,
                "gemini_dispatch",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }

        // 解析目标工作区根目录：若传 workspace_id 则必须在当前已授权根目录中命中
        let target_root = if let Some(req_ws_id) =
            args.workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            match ws
                .path_guard
                .roots()
                .find(|g| compute_workspace_id(g.canonical_root()) == req_ws_id)
            {
                Some(g) => {
                    if g.read_only {
                        return self.finish_err(
                            &ws,
                            "gemini_dispatch",
                            args_tokens,
                            "目标工作区处于只读模式，无法写入 .gemini-task 任务目录",
                            Some(ActivityStatus::Denied),
                        );
                    }
                    g.canonical_root().to_path_buf()
                }
                None => {
                    return self.finish_err(
                        &ws,
                        "gemini_dispatch",
                        args_tokens,
                        format!("未授权的 workspace_id '{}'，请先查看 workspace_info", req_ws_id),
                        Some(ActivityStatus::Denied),
                    );
                }
            }
        } else {
            ws.path_guard.canonical_root().to_path_buf()
        };

        let wait_secs = args
            .wait_seconds
            .unwrap_or(DEFAULT_WAIT_SECONDS)
            .clamp(MIN_WAIT_SECONDS, MAX_WAIT_SECONDS);

        match self
            .inner
            .delegate
            .dispatch_with_wait(
                &target_root,
                args.prompt,
                args.title,
                args.model,
                Duration::from_secs(wait_secs),
            )
            .await
        {
            Ok(val) => {
                let status_str = val
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let tid = val.get("task_id").and_then(Value::as_str).unwrap_or("");
                self.record_activity(
                    &ws,
                    "gemini_dispatch",
                    format!("dispatched {} -> {}", tid, status_str),
                    if status_str == "failed" {
                        ActivityStatus::Failed
                    } else {
                        ActivityStatus::Success
                    },
                    None,
                    None,
                );
                self.emit_progress(format!("Gemini 派发: {}", status_str), "read", 3000);
                self.finish_json("gemini_dispatch", args_tokens, val, false, 0)
            }
            Err(e) => self.finish_app_err(
                &ws,
                "gemini_dispatch",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
        }
    }

    pub(super) async fn handle_gemini_followup(
        &self,
        args: GeminiFollowupArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        let args_tokens = estimate_tokens(&args.task_id) + estimate_tokens(&args.prompt);
        self.notify_legal_tool_call(&ws, "gemini_followup");

        if let Err(e) = self.check_mutation_allowed(&ws) {
            return self.finish_app_err(
                &ws,
                "gemini_followup",
                args_tokens,
                e,
                Some(ActivityStatus::Denied),
            );
        }

        let wait_secs = args
            .wait_seconds
            .unwrap_or(DEFAULT_WAIT_SECONDS)
            .clamp(MIN_WAIT_SECONDS, MAX_WAIT_SECONDS);

        match self
            .inner
            .delegate
            .followup_with_wait(&args.task_id, args.prompt, Duration::from_secs(wait_secs))
            .await
        {
            Ok(val) => {
                let status_str = val
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                self.record_activity(
                    &ws,
                    "gemini_followup",
                    format!("followup {} -> {}", args.task_id, status_str),
                    if status_str == "failed" {
                        ActivityStatus::Failed
                    } else {
                        ActivityStatus::Success
                    },
                    None,
                    None,
                );
                self.finish_json("gemini_followup", args_tokens, val, false, 0)
            }
            Err(e) => self.finish_app_err(
                &ws,
                "gemini_followup",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
        }
    }

    pub(super) async fn handle_gemini_status(
        &self,
        args: GeminiStatusArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        let args_tokens = args.task_id.as_deref().map(estimate_tokens).unwrap_or(0);
        self.notify_legal_tool_call(&ws, "gemini_status");

        if let Some(tid) = args.task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let Some((summary, brief_path, result_text)) =
                self.inner.delegate.get_task_detail(tid)
            else {
                return self.finish_err(
                    &ws,
                    "gemini_status",
                    args_tokens,
                    format!("未找到任务：{}", tid),
                    Some(ActivityStatus::Failed),
                );
            };
            let val = json!({
                "task_id": summary.task_id,
                "title": summary.title,
                "model": summary.model,
                "status": summary.status,
                "created_at_ms": summary.created_at_ms,
                "updated_at_ms": summary.updated_at_ms,
                "elapsed_ms": summary.elapsed_ms,
                "brief_path": brief_path,
                "result_path": summary.result_path,
                "result_preview": summary.result_preview,
                "result": truncate_utf8_bytes(&result_text, MAX_RESULT_JSON_BYTES),
                "error": summary.error,
            });
            return self.finish_json("gemini_status", args_tokens, val, false, 0);
        }

        let overview = self.inner.delegate.overview();
        let val = serde_json::to_value(&overview).unwrap_or_default();
        self.finish_json("gemini_status", args_tokens, val, false, 0)
    }

    pub(super) async fn handle_gemini_cancel(
        &self,
        args: GeminiCancelArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        let args_tokens = estimate_tokens(&args.task_id);
        self.notify_legal_tool_call(&ws, "gemini_cancel");

        match self.inner.delegate.cancel_task(&args.task_id) {
            Ok(overview) => {
                self.record_activity(
                    &ws,
                    "gemini_cancel",
                    format!("cancelled delegate task {}", args.task_id),
                    ActivityStatus::Success,
                    None,
                    None,
                );
                let val = serde_json::to_value(&overview).unwrap_or_default();
                self.finish_json("gemini_cancel", args_tokens, val, false, 0)
            }
            Err(e) => self.finish_app_err(
                &ws,
                "gemini_cancel",
                args_tokens,
                e,
                Some(ActivityStatus::Failed),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    async fn spawn_mock_relay<F, Fut>(handler: F) -> u16
    where
        F: Fn(String, Value) -> Fut + Send + Sync + Clone + 'static,
        Fut: std::future::Future<Output = (axum::http::StatusCode, String)> + Send + 'static,
    {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let h = handler.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let val: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    h(auth, val).await
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        port
    }

    #[test]
    fn has_done_marker_recognizes_clean_and_markdown_wrapped_done_tail() {
        assert!(has_done_marker("hello world\nDONE\n"));
        assert!(has_done_marker("line1\n**DONE**  \r\n"));
        assert!(has_done_marker("ok\n`DONE`"));
        assert!(!has_done_marker("almost done"));
        assert!(!has_done_marker("DONE\nstill writing more"));
        assert!(!has_done_marker("   \n\t "));
    }

    #[tokio::test]
    async fn dispatch_timeout_smoothly_backgrounds_without_killing_and_completes_later() {
        let ws = tempfile::tempdir().unwrap();
        let port = spawn_mock_relay(|auth, _body| async move {
            assert_eq!(auth, "Bearer test_local_key_123");
            tokio::time::sleep(Duration::from_millis(180)).await;
            (
                axum::http::StatusCode::OK,
                json!({
                    "choices": [{
                        "message": { "content": "后台执行完成的结果。\nDONE" }
                    }]
                })
                .to_string(),
            )
        })
        .await;

        let mgr = Arc::new(DelegateManager::new());
        mgr.set_relay_provider(Arc::new(move || Some((port, "test_local_key_123".into()))));

        // 仅等 40ms -> 必须平滑返回 running，而不是取消任务！
        let res = mgr
            .dispatch_with_wait(
                ws.path(),
                "长耗时任务测试".into(),
                Some("测试标题".into()),
                Some("gemini-2.5-pro".into()),
                Duration::from_millis(40),
            )
            .await
            .unwrap();
        assert_eq!(res["status"], "running");
        let task_id = res["task_id"].as_str().unwrap().to_string();
        assert!(Path::new(res["brief_path"].as_str().unwrap()).is_file());

        // 稍后轮询直至后台任务自然完成并落盘 result.md
        let mut finished = false;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(30)).await;
            if let Some((summary, _, full_text)) = mgr.get_task_detail(&task_id) {
                if summary.status == DelegateTaskState::Done {
                    assert!(full_text.contains("后台执行完成的结果"));
                    assert!(Path::new(&summary.result_path).is_file());
                    finished = true;
                    break;
                }
            }
        }
        assert!(finished, "background task must complete after smooth running return");
    }

    #[tokio::test]
    async fn three_consecutive_failures_trip_circuit_breaker_and_reset_restores_dispatch() {
        let ws = tempfile::tempdir().unwrap();
        let should_fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let sf = Arc::clone(&should_fail);
        let port = spawn_mock_relay(move |_auth, _body| {
            let fail = sf.load(Ordering::SeqCst);
            async move {
                if fail {
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "upstream gateway failure".to_string(),
                    )
                } else {
                    (
                        axum::http::StatusCode::OK,
                        json!({
                            "choices": [{
                                "message": { "content": "恢复后的正常输出\nDONE" }
                            }]
                        })
                        .to_string(),
                    )
                }
            }
        })
        .await;

        let mgr = Arc::new(DelegateManager::new());
        mgr.set_relay_provider(Arc::new(move || Some((port, "k_circuit".into()))));

        for i in 1..=3 {
            let r = mgr
                .dispatch_with_wait(
                    ws.path(),
                    format!("失败测试 {}", i),
                    None,
                    None,
                    Duration::from_secs(2),
                )
                .await
                .unwrap();
            assert_eq!(r["status"], "failed");
        }

        let ov = mgr.overview();
        assert_eq!(ov.consecutive_failures, 3);
        assert!(ov.circuit_open);

        // 第 4 次派发必须被熔断拦截
        let blocked = mgr
            .dispatch_with_wait(ws.path(), "应被熔断".into(), None, None, Duration::from_secs(2))
            .await;
        assert!(blocked.is_err());

        // 重置熔断后可重新派发并成功
        let reset_ov = mgr.reset_circuit();
        assert_eq!(reset_ov.consecutive_failures, 0);
        assert!(!reset_ov.circuit_open);

        should_fail.store(false, Ordering::SeqCst);
        let ok = mgr
            .dispatch_with_wait(ws.path(), "恢复测试".into(), None, None, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(ok["status"], "done");
        assert!(ok["result"].as_str().unwrap().contains("恢复后的正常输出"));
    }

    #[tokio::test]
    async fn quality_gate_runs_at_most_one_completion_followup_and_supports_cancel() {
        let ws = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&calls);
        let port = spawn_mock_relay(move |_auth, _body| {
            let c = calls_clone.fetch_add(1, Ordering::SeqCst) + 1;
            async move {
                if c == 1 {
                    // 首轮缺 DONE 标记 -> 触发 1 次自动结构补全
                    (
                        axum::http::StatusCode::OK,
                        json!({
                            "choices": [{
                                "message": { "content": "第一段草稿内容" }
                            }]
                        })
                        .to_string(),
                    )
                } else {
                    (
                        axum::http::StatusCode::OK,
                        json!({
                            "choices": [{
                                "message": { "content": "补全结尾\nDONE" }
                            }]
                        })
                        .to_string(),
                    )
                }
            }
        })
        .await;

        let mgr = Arc::new(DelegateManager::new());
        mgr.set_relay_provider(Arc::new(move || Some((port, "k_qg".into()))));

        let r = mgr
            .dispatch_with_wait(ws.path(), "质量门禁测试".into(), None, None, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(r["status"], "done");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let body = r["result"].as_str().unwrap();
        assert!(body.contains("第一段草稿内容"));
        assert!(body.contains("补全结尾"));

        // 多轮追问：复用历史上下文
        let task_id = r["task_id"].as_str().unwrap().to_string();
        let f_res = mgr
            .followup_with_wait(&task_id, "继续补充细节".into(), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(f_res["status"], "done");
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // 取消运行中的慢任务并清理 .alive
        let slow_port = spawn_mock_relay(|_auth, _body| async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            (
                axum::http::StatusCode::OK,
                json!({ "choices": [{ "message": { "content": "late\nDONE" } }] }).to_string(),
            )
        })
        .await;
        mgr.set_relay_provider(Arc::new(move || Some((slow_port, "k_cancel".into()))));
        let running = mgr
            .dispatch_with_wait(ws.path(), "慢任务待取消".into(), None, None, Duration::from_millis(30))
            .await
            .unwrap();
        assert_eq!(running["status"], "running");
        let slow_tid = running["task_id"].as_str().unwrap().to_string();
        let alive_file = ws.path().join(".gemini-task").join(&slow_tid).join(".alive");
        assert!(alive_file.is_file());

        let after_cancel = mgr.cancel_task(&slow_tid).unwrap();
        assert_eq!(after_cancel.running_count, 0);
        assert!(!alive_file.exists());
        let (detail, _, _) = mgr.get_task_detail(&slow_tid).unwrap();
        assert_eq!(detail.status, DelegateTaskState::Cancelled);
    }
}
