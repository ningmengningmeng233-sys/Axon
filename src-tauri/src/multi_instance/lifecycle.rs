//! 跨平台进程状态探针、诚实归属核验、分离进程启动与 `--launch-instance <UUID>` 极速 CLI 入口。

use super::adapters::{find_spec, LaunchPlan};
use super::types::{InstanceRecord, InstanceRuntimeStatus, LAUNCH_INSTANCE_FLAG};
use crate::AppError;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// 针对单个 PID 的底层进程探测结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidInspect {
    /// PID 存活且可执行路径/镜像名与记录一致。
    AliveMatchingBinary,
    /// PID 存活但对应的是其他程序（说明原进程已退出、PID 被系统复用）。
    AliveDifferentBinary,
    /// PID 已不存在。
    Exited,
    /// 无法核实（例如权限不足或平台探针受限）——未知运行态，严禁放行回收站。
    Indeterminate,
}

/// 跨平台进程探针抽象（生产走操作系统原生查询，测试可注入确定性模拟探针）。
pub trait ProcessProbe: Send + Sync {
    fn is_pid_alive(&self, pid: u32) -> bool;
    fn inspect_pid(&self, pid: u32, expected_binary: &Path) -> PidInspect;
    fn is_process_name_running(&self, process_names: &[&str]) -> bool;
}

/// 默认操作系统原生进程探针。
#[derive(Debug, Default)]
pub struct SystemProcessProbe;

impl ProcessProbe for SystemProcessProbe {
    fn is_pid_alive(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        #[cfg(windows)]
        {
            win_proc::is_pid_alive(pid)
        }
        #[cfg(unix)]
        {
            unix_proc::is_pid_alive(pid)
        }
    }

    fn inspect_pid(&self, pid: u32, expected_binary: &Path) -> PidInspect {
        if pid == 0 {
            return PidInspect::Exited;
        }
        #[cfg(windows)]
        {
            win_proc::inspect_pid(pid, expected_binary)
        }
        #[cfg(unix)]
        {
            unix_proc::inspect_pid(pid, expected_binary)
        }
    }

    fn is_process_name_running(&self, process_names: &[&str]) -> bool {
        #[cfg(windows)]
        {
            win_proc::is_process_name_running(process_names)
        }
        #[cfg(unix)]
        {
            unix_proc::is_process_name_running(process_names)
        }
    }
}

/// 探测单个实例的运行态，并返回诚实的归属说明（绝不单凭 PID 宣称强归属）。
pub fn probe_instance_runtime(
    record: &InstanceRecord,
    probe: &dyn ProcessProbe,
) -> (InstanceRuntimeStatus, bool, String) {
    let expected_bin = Path::new(&record.binary_path);
    if let Some(pid) = record.last_pid {
        match probe.inspect_pid(pid, expected_bin) {
            PidInspect::AliveMatchingBinary => (
                InstanceRuntimeStatus::Running,
                true,
                format!(
                    "上次启动的进程 PID {} 仍在运行且镜像名匹配（注：PID 仅作存活参考，不能单独证明所有窗口归属）",
                    pid
                ),
            ),
            PidInspect::AliveDifferentBinary => (
                InstanceRuntimeStatus::Stopped,
                false,
                format!("原记录 PID {} 已被系统复用于其他进程，判定实例已退出", pid),
            ),
            PidInspect::Exited => (
                InstanceRuntimeStatus::Stopped,
                false,
                format!("上次启动的 PID {} 已退出", pid),
            ),
            PidInspect::Indeterminate => (
                InstanceRuntimeStatus::Unknown,
                false,
                format!(
                    "无法核实 PID {} 的镜像身份，运行状态为未知（受保护禁止回收数据目录）",
                    pid
                ),
            ),
        }
    } else {
        // 没有本次启动记录时，检查常见 Electron/Chromium 活跃锁文件；若发现活跃锁则诚实标为 Unknown
        let root = Path::new(&record.root_dir);
        let has_active_lock = has_known_active_lock_file(root);
        if has_active_lock {
            (
                InstanceRuntimeStatus::Unknown,
                false,
                "未记录本轮启动 PID，但隔离目录内检测到运行时锁文件，状态未知（禁止移入回收站）"
                    .to_string(),
            )
        } else {
            (
                InstanceRuntimeStatus::Stopped,
                false,
                "未检测到由智枢启动的活跃进程".to_string(),
            )
        }
    }
}

fn has_known_active_lock_file(root: &Path) -> bool {
    let candidates = [
        root.join("user-data").join("SingletonLock"),
        root.join("user-data").join("lockfile"),
        root.join("session-data").join("SingletonLock"),
    ];
    candidates.iter().any(|p| p.exists())
}

/// 以进程分离方式启动目标客户端，确保 Axon 退出后子进程继续正常运行，返回 `(pid, detached, request_ms)`。
pub(crate) fn spawn_detached_launch(plan: &LaunchPlan) -> Result<(u32, bool, u64), AppError> {
    let start = Instant::now();

    if !plan.program.exists() {
        return Err(AppError::Config(format!(
            "目标程序不存在，请先重新定位: {}",
            plan.program.display()
        )));
    }

    #[cfg(windows)]
    {
        let (pid, detached) = spawn_detached_windows(plan)?;
        let elapsed = start.elapsed().as_millis() as u64;
        return Ok((pid, detached, elapsed));
    }

    #[cfg(target_os = "macos")]
    {
        let (pid, detached) = spawn_detached_macos(plan)?;
        let elapsed = start.elapsed().as_millis() as u64;
        return Ok((pid, detached, elapsed));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let (pid, detached) = spawn_detached_unix(plan)?;
        let elapsed = start.elapsed().as_millis() as u64;
        return Ok((pid, detached, elapsed));
    }
}

#[cfg(windows)]
fn build_windows_command(plan: &LaunchPlan, creation_flags: u32) -> Command {
    let is_cmd_script = plan
        .program
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));

    let mut cmd = if plan.is_terminal_cli {
        if let Some(wt) = crate::infra::exec::find_in_path(&["wt.exe"]) {
            let mut c = Command::new(wt);
            c.arg("new-tab");
            if let Some(ref cwd) = plan.cwd {
                c.arg("-d").arg(cwd);
            }
            c.arg("--").arg(&plan.program);
            c.args(&plan.args);
            c
        } else if is_cmd_script {
            let mut c = Command::new("cmd.exe");
            c.arg("/d").arg("/k").arg(&plan.program);
            c.args(&plan.args);
            c
        } else {
            let mut c = Command::new(&plan.program);
            c.args(&plan.args);
            c
        }
    } else if is_cmd_script {
        let mut c = Command::new("cmd.exe");
        c.arg("/d").arg("/c").arg(&plan.program);
        c.args(&plan.args);
        c
    } else {
        let mut c = Command::new(&plan.program);
        c.args(&plan.args);
        c
    };

    for (k, v) in &plan.envs {
        cmd.env(k, v);
    }
    if let Some(ref cwd) = plan.cwd {
        cmd.current_dir(cwd);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(creation_flags);
    cmd
}

#[cfg(windows)]
fn spawn_detached_windows(plan: &LaunchPlan) -> Result<(u32, bool), AppError> {
    let base_flags = if plan.is_terminal_cli {
        CREATE_NEW_PROCESS_GROUP | CREATE_NEW_CONSOLE
    } else {
        CREATE_NEW_PROCESS_GROUP
    };

    // 优先附带 CREATE_BREAKAWAY_FROM_JOB 彻底脱离父进程作业对象；
    // 若当前宿主机 Job 不允许 breakaway（Access Denied），优雅回退至 CREATE_NEW_PROCESS_GROUP。
    let primary_flags = base_flags | CREATE_BREAKAWAY_FROM_JOB;
    match build_windows_command(plan, primary_flags).spawn() {
        Ok(child) => Ok((child.id(), true)),
        Err(err)
            if err.kind() == std::io::ErrorKind::PermissionDenied
                || err.raw_os_error() == Some(5) =>
        {
            let child = build_windows_command(plan, base_flags)
                .spawn()
                .map_err(|e| AppError::Platform(format!("启动目标程序失败: {}", e)))?;
            Ok((child.id(), true))
        }
        Err(err) => Err(AppError::Platform(format!("启动目标程序失败: {}", err))),
    }
}

#[cfg(target_os = "macos")]
fn spawn_detached_macos(plan: &LaunchPlan) -> Result<(u32, bool), AppError> {
    let is_app_bundle = plan
        .program
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        && plan.program.is_dir();

    let mut cmd = if is_app_bundle {
        let mut c = Command::new("/usr/bin/open");
        c.arg("-n").arg("-a").arg(&plan.program);
        if !plan.args.is_empty() {
            c.arg("--args").args(&plan.args);
        }
        c
    } else {
        let mut c = Command::new(&plan.program);
        c.args(&plan.args);
        c
    };

    for (k, v) in &plan.envs {
        cmd.env(k, v);
    }
    if let Some(ref cwd) = plan.cwd {
        cmd.current_dir(cwd);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    let child = cmd
        .spawn()
        .map_err(|e| AppError::Platform(format!("macOS 启动目标程序失败: {}", e)))?;
    Ok((child.id(), true))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_detached_unix(plan: &LaunchPlan) -> Result<(u32, bool), AppError> {
    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args);
    for (k, v) in &plan.envs {
        cmd.env(k, v);
    }
    if let Some(ref cwd) = plan.cwd {
        cmd.current_dir(cwd);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    let child = cmd
        .spawn()
        .map_err(|e| AppError::Platform(format!("Unix 启动目标程序失败: {}", e)))?;
    Ok((child.id(), true))
}

/// 解析命令行参数中的 `--launch-instance <UUID>` 意图。
/// - `Ok(None)`：普通启动（不含该标志），继续走 GUI。
/// - `Ok(Some(uuid))`：命中极速启动分支且参数合法。
/// - `Err(msg)`：命中 `--launch-instance` 但参数缺失、格式非法或夹带多余参数（须返回非 0 退出码）。
pub fn parse_cli_launch_args(args: &[String]) -> Result<Option<String>, String> {
    let tail = if args.len() > 1 { &args[1..] } else { &[] };
    let mut found_idx: Option<usize> = None;
    let mut inline_val: Option<&str> = None;

    for (idx, arg) in tail.iter().enumerate() {
        if arg == LAUNCH_INSTANCE_FLAG {
            if found_idx.is_some() {
                return Err("重复传入 --launch-instance 参数".into());
            }
            found_idx = Some(idx);
        } else if let Some(rest) = arg.strip_prefix(&format!("{}=", LAUNCH_INSTANCE_FLAG)) {
            if found_idx.is_some() {
                return Err("重复传入 --launch-instance 参数".into());
            }
            found_idx = Some(idx);
            inline_val = Some(rest);
        }
    }

    let Some(idx) = found_idx else {
        return Ok(None);
    };

    let raw_uuid = if let Some(v) = inline_val {
        if tail.len() != 1 {
            return Err("--launch-instance 模式下不允许附带其他额外参数".into());
        }
        v.trim()
    } else {
        if tail.len() != 2 || idx != 0 {
            return Err("用法错误：仅接受 `Axon --launch-instance <UUID>`".into());
        }
        tail[1].trim()
    };

    if raw_uuid.is_empty() {
        return Err("缺少实例 UUID 参数（期望 `--launch-instance <UUID>`）".into());
    }

    let parsed = uuid::Uuid::parse_str(raw_uuid)
        .map_err(|_| format!("无效的实例 UUID 格式: {:?}", raw_uuid))?;
    Ok(Some(parsed.to_string()))
}

/// 辅助函数：根据适配器 ID 返回是否允许通过 PID 名探测 ZCode 进程。
pub(crate) fn zcode_process_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["zcode.exe"]
    } else {
        &["zcode", "ZCode"]
    }
}

/// 核验适配器是否存在并返回其可读名称。
pub(crate) fn adapter_display_name(adapter_id: &str) -> String {
    find_spec(adapter_id)
        .map(|s| s.display_name.to_string())
        .unwrap_or_else(|| adapter_id.to_string())
}

#[cfg(windows)]
mod win_proc {
    use super::super::store::{is_same_path, normalize_path_for_compare};
    use super::PidInspect;
    use std::mem::size_of;
    use std::path::Path;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    const WIN32_STILL_ACTIVE: u32 = 259;

    pub(super) fn is_pid_alive(pid: u32) -> bool {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut code: u32 = 0;
            let alive = GetExitCodeProcess(h, &mut code).is_ok() && code == WIN32_STILL_ACTIVE;
            let _ = CloseHandle(h);
            alive
        }
    }

    pub(super) fn inspect_pid(pid: u32, expected_binary: &Path) -> PidInspect {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                // 若通过快照确认 PID 根本不存在，则判定 Exited；若存在但无权打开则判定 Indeterminate
                return if pid_exists_in_snapshot(pid) {
                    PidInspect::Indeterminate
                } else {
                    PidInspect::Exited
                };
            };

            let mut exit_code: u32 = 0;
            if GetExitCodeProcess(h, &mut exit_code).is_ok() && exit_code != WIN32_STILL_ACTIVE {
                let _ = CloseHandle(h);
                return PidInspect::Exited;
            }

            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let image_opt = if QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR::from_raw(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                Some(String::from_utf16_lossy(&buf[..len as usize]))
            } else {
                None
            };
            let _ = CloseHandle(h);

            let Some(image_path_str) = image_opt else {
                return PidInspect::Indeterminate;
            };
            let image_path = Path::new(&image_path_str);
            let exact_match = normalize_path_for_compare(image_path)
                .ok()
                .zip(normalize_path_for_compare(expected_binary).ok())
                .is_some_and(|(a, b)| is_same_path(&a, &b));
            if exact_match {
                return PidInspect::AliveMatchingBinary;
            }
            // 兼容通过 .cmd / wt.exe 间接地拉起同名可执行文件
            let img_name = image_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let exp_stem = expected_binary
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !exp_stem.is_empty() && img_name.starts_with(&exp_stem) {
                PidInspect::AliveMatchingBinary
            } else {
                PidInspect::AliveDifferentBinary
            }
        }
    }

    fn pid_exists_in_snapshot(target_pid: u32) -> bool {
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return false;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut found = false;
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    if entry.th32ProcessID == target_pid {
                        found = true;
                        break;
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            found
        }
    }

    pub(super) fn is_process_name_running(process_names: &[&str]) -> bool {
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return false;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut running = false;
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    if process_names
                        .iter()
                        .any(|target| exe_name.eq_ignore_ascii_case(target))
                    {
                        running = true;
                        break;
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            running
        }
    }
}

#[cfg(unix)]
mod unix_proc {
    use super::PidInspect;
    use std::path::Path;

    pub(super) fn is_pid_alive(pid: u32) -> bool {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        )
    }

    pub(super) fn inspect_pid(pid: u32, expected_binary: &Path) -> PidInspect {
        if !is_pid_alive(pid) {
            return PidInspect::Exited;
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(exe_path) = std::fs::read_link(format!("/proc/{}/exe", pid)) {
                let img = exe_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                let exp = expected_binary
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                if !exp.is_empty() && img.eq_ignore_ascii_case(exp) {
                    return PidInspect::AliveMatchingBinary;
                }
                return PidInspect::AliveDifferentBinary;
            }
        }
        let _ = expected_binary;
        // macOS 或无法读取 /proc/exe 时，虽知 PID 存活但无法确认镜像匹配，保守标注 Indeterminate
        PidInspect::Indeterminate
    }

    pub(super) fn is_process_name_running(process_names: &[&str]) -> bool {
        #[cfg(target_os = "linux")]
        {
            if let Ok(entries) = std::fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let s = name.to_string_lossy();
                    if !s.chars().all(|c| c.is_ascii_digit()) {
                        continue;
                    }
                    if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
                        let c = comm.trim();
                        if process_names.iter().any(|t| c.eq_ignore_ascii_case(t)) {
                            return true;
                        }
                    }
                }
            }
            return false;
        }
        #[cfg(not(target_os = "linux"))]
        {
            for name in process_names {
                if let Ok(out) = std::process::Command::new("/usr/bin/pgrep")
                    .arg("-ix")
                    .arg(name)
                    .output()
                {
                    if out.status.success() && !out.stdout.is_empty() {
                        return true;
                    }
                }
            }
            false
        }
    }
}
