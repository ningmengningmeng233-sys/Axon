use crate::platform::{ManagedChild, PlatformDriver};
use crate::security::path_guard::CanonicalPath;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellInfo {
    pub program: String,
    pub args_prefix: Vec<String>,
    pub display_name: String,
}

pub fn detect_preferred_shell() -> ShellInfo {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let has_pwsh = Command::new("pwsh")
            .args(["-NoLogo", "-NoProfile", "-Command", "$PSVersionTable.PSVersion.Major"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if has_pwsh {
            return ShellInfo {
                program: "pwsh".into(),
                args_prefix: vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                ],
                display_name: "PowerShell 7 (pwsh)".into(),
            };
        }
        ShellInfo {
            program: "powershell.exe".into(),
            args_prefix: vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-Command".into(),
            ],
            display_name: "Windows PowerShell 5.1".into(),
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(sh) = std::env::var("SHELL") {
            if std::path::Path::new(&sh).exists() {
                return ShellInfo {
                    program: sh.clone(),
                    args_prefix: vec!["-lc".into()],
                    display_name: sh,
                };
            }
        }
        if std::path::Path::new("/bin/zsh").exists() {
            ShellInfo {
                program: "/bin/zsh".into(),
                args_prefix: vec!["-lc".into()],
                display_name: "zsh".into(),
            }
        } else {
            ShellInfo {
                program: "/bin/sh".into(),
                args_prefix: vec!["-c".into()],
                display_name: "sh".into(),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunOutcome {
    Completed {
        exit_code: i32,
        output: String,
        duration_ms: u64,
    },
    MovedToBackground {
        job_id: String,
        partial_output: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSummary {
    pub job_id: String,
    pub workspace_id: String,
    pub command: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub output_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOutputSlice {
    pub chunk: String,
    pub next_offset: usize,
    pub running: bool,
    pub exit_code: Option<i32>,
}

struct JobRecord {
    job_id: String,
    workspace_id: String,
    command: String,
    child: Arc<Mutex<Option<ManagedChild>>>,
    output: Arc<Mutex<Vec<u8>>>,
    exit_code: Arc<Mutex<Option<i32>>>,
    done: Arc<tokio::sync::Notify>,
    created_at: Instant,
}

#[derive(Clone)]
pub struct JobManager {
    driver: Arc<dyn PlatformDriver>,
    jobs: Arc<Mutex<HashMap<String, Arc<JobRecord>>>>,
}

const MAX_OUTPUT_BUFFER_BYTES: usize = 512 * 1024;

impl JobManager {
    pub fn new(driver: Arc<dyn PlatformDriver>) -> Self {
        Self {
            driver,
            jobs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn run_command(
        &self,
        workspace_id: &str,
        cwd: &CanonicalPath,
        command: &str,
        timeout_secs: Option<u64>,
        background: bool,
        foreground_cutoff_ms: u64,
    ) -> Result<RunOutcome, AppError> {
        let shell = detect_preferred_shell();
        let mut cmd = Command::new(&shell.program);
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
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut managed = self.driver.spawn_managed_command(&mut cmd)?;
        let stdout = managed.take_stdout();
        let stderr = managed.take_stderr();

        let job_id = format!("job_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let output_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let exit_code_slot = Arc::new(Mutex::new(None::<i32>));
        let done_notify = Arc::new(tokio::sync::Notify::new());
        let child_slot = Arc::new(Mutex::new(Some(managed)));

        if let Some(out) = stdout {
            spawn_pipe_reader(out, Arc::clone(&output_buf));
        }
        if let Some(err) = stderr {
            spawn_pipe_reader(err, Arc::clone(&output_buf));
        }

        let record = Arc::new(JobRecord {
            job_id: job_id.clone(),
            workspace_id: workspace_id.to_string(),
            command: command.to_string(),
            child: Arc::clone(&child_slot),
            output: Arc::clone(&output_buf),
            exit_code: Arc::clone(&exit_code_slot),
            done: Arc::clone(&done_notify),
            created_at: Instant::now(),
        });

        {
            let mut guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            trim_jobs_to_fit(&mut guard);
            guard.insert(job_id.clone(), Arc::clone(&record));
        }

        // Background poller to detect completion & enforce hard timeout
        let poller_child = Arc::clone(&child_slot);
        let poller_exit = Arc::clone(&exit_code_slot);
        let poller_done = Arc::clone(&done_notify);
        let hard_timeout = timeout_secs.map(Duration::from_secs);
        let started_at = Instant::now();

        tokio::spawn(async move {
            loop {
                {
                    let mut guard = poller_child.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(ref mut ch) = *guard {
                        match ch.try_wait() {
                            Ok(Some(status)) => {
                                let code = status.code().unwrap_or(-1);
                                *poller_exit.lock().unwrap_or_else(|p| p.into_inner()) = Some(code);
                                *guard = None;
                                poller_done.notify_waiters();
                                break;
                            }
                            Ok(None) => {
                                if let Some(limit) = hard_timeout {
                                    if started_at.elapsed() >= limit {
                                        let _ = ch.kill_tree();
                                        *poller_exit.lock().unwrap_or_else(|p| p.into_inner()) =
                                            Some(-124);
                                        *guard = None;
                                        poller_done.notify_waiters();
                                        break;
                                    }
                                }
                            }
                            Err(_) => {
                                *poller_exit.lock().unwrap_or_else(|p| p.into_inner()) = Some(-1);
                                *guard = None;
                                poller_done.notify_waiters();
                                break;
                            }
                        }
                    } else {
                        poller_done.notify_waiters();
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });

        if background {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let partial = String::from_utf8_lossy(
                &output_buf.lock().unwrap_or_else(|p| p.into_inner()),
            )
            .into_owned();
            return Ok(RunOutcome::MovedToBackground {
                job_id,
                partial_output: partial,
            });
        }

        let cutoff = Duration::from_millis(foreground_cutoff_ms.max(50));
        let wait_fut = async {
            loop {
                if exit_code_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .is_some()
                {
                    return;
                }
                done_notify.notified().await;
            }
        };

        if tokio::time::timeout(cutoff, wait_fut).await.is_ok() {
            // Brief flush grace so pipe reader threads finish copying tail bytes
            tokio::time::sleep(Duration::from_millis(25)).await;
            let code = exit_code_slot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .unwrap_or(-1);
            let output = String::from_utf8_lossy(
                &output_buf.lock().unwrap_or_else(|p| p.into_inner()),
            )
            .into_owned();
            Ok(RunOutcome::Completed {
                exit_code: code,
                output,
                duration_ms: started_at.elapsed().as_millis() as u64,
            })
        } else {
            let partial = String::from_utf8_lossy(
                &output_buf.lock().unwrap_or_else(|p| p.into_inner()),
            )
            .into_owned();
            Ok(RunOutcome::MovedToBackground {
                job_id,
                partial_output: partial,
            })
        }
    }

    pub fn list_jobs(&self, workspace_id: &str) -> Vec<JobSummary> {
        let guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .values()
            .filter(|j| j.workspace_id == workspace_id)
            .map(|j| {
                let exit = *j.exit_code.lock().unwrap_or_else(|p| p.into_inner());
                let output_len = j.output.lock().unwrap_or_else(|p| p.into_inner()).len();
                JobSummary {
                    job_id: j.job_id.clone(),
                    workspace_id: j.workspace_id.clone(),
                    command: j.command.clone(),
                    running: exit.is_none(),
                    exit_code: exit,
                    output_len,
                }
            })
            .collect()
    }

    pub fn active_job_count(&self, workspace_id: &str) -> usize {
        self.list_jobs(workspace_id)
            .into_iter()
            .filter(|j| j.running)
            .count()
    }

    pub fn read_output(
        &self,
        workspace_id: &str,
        job_id: &str,
        offset: usize,
    ) -> Result<JobOutputSlice, AppError> {
        self.read_output_bounded(workspace_id, job_id, offset, 262_144)
    }

    pub fn read_output_bounded(
        &self,
        workspace_id: &str,
        job_id: &str,
        offset: usize,
        max_bytes: usize,
    ) -> Result<JobOutputSlice, AppError> {
        let rec = {
            let guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .get(job_id)
                .filter(|j| j.workspace_id == workspace_id)
                .cloned()
        }
        .ok_or_else(|| AppError::State(format!("job {} not found in workspace", job_id)))?;

        let buf = rec.output.lock().unwrap_or_else(|p| p.into_inner());
        let start = offset.min(buf.len());
        let cap = max_bytes.clamp(256, 262_144);
        let end = start.saturating_add(cap).min(buf.len());
        let chunk = String::from_utf8_lossy(&buf[start..end]).into_owned();
        let next_offset = end;
        let exit_code = *rec.exit_code.lock().unwrap_or_else(|p| p.into_inner());

        Ok(JobOutputSlice {
            chunk,
            next_offset,
            running: exit_code.is_none(),
            exit_code,
        })
    }

    pub fn kill_job(&self, workspace_id: &str, job_id: &str) -> Result<bool, AppError> {
        let rec = {
            let guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .get(job_id)
                .filter(|j| j.workspace_id == workspace_id)
                .cloned()
        }
        .ok_or_else(|| AppError::State(format!("job {} not found in workspace", job_id)))?;

        let mut ch_guard = rec.child.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(mut ch) = ch_guard.take() {
            ch.kill_tree()?;
            *rec.exit_code.lock().unwrap_or_else(|p| p.into_inner()) = Some(-9);
            rec.done.notify_waiters();
            return Ok(true);
        }
        Ok(false)
    }

    pub fn kill_workspace_jobs(&self, workspace_id: &str) -> usize {
        let records: Vec<Arc<JobRecord>> = {
            let guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .values()
                .filter(|j| j.workspace_id == workspace_id)
                .cloned()
                .collect()
        };
        let mut killed = 0usize;
        for rec in records {
            let mut ch_guard = rec.child.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(mut ch) = ch_guard.take() {
                let _ = ch.kill_tree();
                *rec.exit_code.lock().unwrap_or_else(|p| p.into_inner()) = Some(-9);
                rec.done.notify_waiters();
                killed += 1;
            }
        }
        killed
    }

    pub fn kill_all_jobs(&self) -> usize {
        let records: Vec<Arc<JobRecord>> = {
            let guard = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            guard.values().cloned().collect()
        };
        let mut killed = 0usize;
        for rec in records {
            let mut ch_guard = rec.child.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(mut ch) = ch_guard.take() {
                let _ = ch.kill_tree();
                *rec.exit_code.lock().unwrap_or_else(|p| p.into_inner()) = Some(-9);
                rec.done.notify_waiters();
                killed += 1;
            }
        }
        killed
    }
}

fn trim_jobs_to_fit(guard: &mut HashMap<String, Arc<JobRecord>>) {
    if guard.len() < 20 {
        return;
    }
    let need_evict = guard.len() - 19;
    let mut finished: Vec<(String, Instant)> = guard
        .iter()
        .filter_map(|(k, rec)| {
            let done = rec
                .exit_code
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some();
            done.then_some((k.clone(), rec.created_at))
        })
        .collect();
    finished.sort_by_key(|(_, ts)| *ts);
    for (old_id, _) in finished.into_iter().take(need_evict) {
        guard.remove(&old_id);
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(mut reader: R, buf: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut tmp = [0u8; 4096];
        while let Ok(n) = reader.read(&mut tmp) {
            if n == 0 {
                break;
            }
            let mut guard = buf.lock().unwrap_or_else(|p| p.into_inner());
            guard.extend_from_slice(&tmp[..n]);
            if guard.len() > MAX_OUTPUT_BUFFER_BYTES {
                let excess = guard.len() - MAX_OUTPUT_BUFFER_BYTES;
                guard.drain(..excess);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_dummy_record(id: &str, exit: Option<i32>, age_ms: u64) -> Arc<JobRecord> {
        Arc::new(JobRecord {
            job_id: id.to_string(),
            workspace_id: "ws-jobs".to_string(),
            command: "echo ok".to_string(),
            child: Arc::new(Mutex::new(None)),
            output: Arc::new(Mutex::new(Vec::new())),
            exit_code: Arc::new(Mutex::new(exit)),
            done: Arc::new(tokio::sync::Notify::new()),
            created_at: Instant::now() - Duration::from_millis(age_ms),
        })
    }

    #[test]
    fn trim_jobs_to_fit_enforces_exact_20_cap_without_off_by_one() {
        let mut map = HashMap::new();
        for i in 0..20 {
            let id = format!("job_done_{}", i);
            map.insert(id.clone(), mk_dummy_record(&id, Some(0), (30 - i) as u64));
        }
        assert_eq!(map.len(), 20);

        // Before inserting the 21st job, trim_jobs_to_fit must evict oldest finished down to 19
        trim_jobs_to_fit(&mut map);
        assert_eq!(map.len(), 19);
        assert!(!map.contains_key("job_done_0"), "oldest finished job must be evicted");
        assert!(map.contains_key("job_done_19"));

        // Mixed: 18 finished + 2 running = 20 -> must still evict oldest finished down to 19
        map.insert("job_run_a".into(), mk_dummy_record("job_run_a", None, 100));
        assert_eq!(map.len(), 20);
        trim_jobs_to_fit(&mut map);
        assert_eq!(map.len(), 19);
        assert!(map.contains_key("job_run_a"), "running job must never be evicted");
        assert!(!map.contains_key("job_done_1"), "oldest remaining finished job must be evicted");
    }
}
