use axon_desktop_lib::platform::default_driver;
use std::process::{Command, Stdio};

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {}", pid), "/NH"])
            .output();
        match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
}

#[test]
fn managed_child_kills_entire_grandchild_process_tree_on_drop() {
    let driver = default_driver();
    let pid_dir = tempfile::tempdir().unwrap();
    let pid_path = pid_dir.path().join("grandchild.pid");
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-Command", &format!(
            "$p = Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -PassThru -WindowStyle Hidden; Set-Content -Path '{}' -Value $p.Id; Start-Sleep 30",
            pid_path.display()
        )]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", &format!("sleep 30 & echo $! > '{}'; wait", pid_path.display())]);
        c
    };
    cmd.stdout(Stdio::null()).stderr(Stdio::null());

    let child = driver.spawn_managed_command(&mut cmd).unwrap();
    let mut grandchild_pid: Option<u32> = None;
    for _ in 0..80 {
        if let Ok(txt) = std::fs::read_to_string(&pid_path) {
            if let Ok(pid) = txt.trim().parse::<u32>() {
                grandchild_pid = Some(pid);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let gpid = grandchild_pid.expect("grandchild pid must be recorded");
    drop(child);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let alive = is_pid_alive(gpid);
    assert!(!alive, "grandchild pid {} must be dead after ManagedChild drop", gpid);
}
