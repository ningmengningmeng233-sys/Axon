use lingoball_v2_lib::platform::default_driver;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[test]
fn managed_child_captures_stdout_stderr_and_kill_tree_is_idempotent() {
    let driver = default_driver();
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", "echo hello_stdout & echo hello_stderr 1>&2"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "echo hello_stdout; echo hello_stderr >&2"]);
        c
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = driver.spawn_managed_command(&mut cmd).unwrap();
    assert!(child.id() > 0);

    let mut out_buf = String::new();
    let mut err_buf = String::new();
    child
        .take_stdout()
        .expect("stdout must be present")
        .read_to_string(&mut out_buf)
        .unwrap();
    child
        .take_stderr()
        .expect("stderr must be present")
        .read_to_string(&mut err_buf)
        .unwrap();
    assert!(out_buf.contains("hello_stdout"));
    assert!(err_buf.contains("hello_stderr"));

    // Wait briefly for natural exit and test try_wait + idempotent kill_tree
    let mut exited = false;
    for _ in 0..30 {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            exited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(exited, "echo command should exit promptly");

    child.kill_tree().unwrap();
    child.kill_tree().unwrap();
}

#[test]
fn managed_child_kill_tree_terminates_running_process_idempotently() {
    let driver = default_driver();
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-Command", "Start-Sleep 30"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 30"]);
        c
    };
    cmd.stdout(Stdio::null()).stderr(Stdio::null());

    let mut child = driver.spawn_managed_command(&mut cmd).unwrap();
    assert!(child.try_wait().unwrap().is_none());

    child.kill_tree().unwrap();
    child.kill_tree().unwrap();
    assert!(child.try_wait().unwrap().is_some());
}

#[test]
fn fullscreen_check_and_power_resume_registration_are_safe() {
    let driver = default_driver();
    let _is_fs: bool = driver.is_fullscreen_active(None);
    let _is_fs_self: bool = driver.is_fullscreen_active(Some(0));

    let flag = Arc::new(AtomicBool::new(false));
    let flag_cb = Arc::clone(&flag);
    driver
        .register_power_resume(Arc::new(move || {
            flag_cb.store(true, Ordering::SeqCst);
        }))
        .unwrap();
}

#[cfg(windows)]
#[test]
fn ball_expand_geometry_shifts_left_on_right_dock_restores_and_is_idempotent() {
    use lingoball_v2_lib::platform::win::compute_ball_expand_geometry;

    let work = (0, 0, 1920, 1040);

    // 100% DPI right-docked: x = 1920 - 72 - 8 = 1840
    let g1 = compute_ball_expand_geometry((1840, 800, 1912, 872), work, 1.0, true, false, 0);
    assert_eq!(g1.x, 1676); // 1920 - 236 - 8
    assert_eq!(g1.width, 236);
    assert_eq!(g1.height, 72);
    assert!(g1.next_expanded);
    assert_eq!(g1.next_shifted_left, 164);

    // Repeat expand=true must be idempotent (must NOT shift left again)
    let g_repeat = compute_ball_expand_geometry(
        (g1.x, g1.y, g1.x + g1.width, g1.y + g1.height),
        work,
        1.0,
        true,
        g1.next_expanded,
        g1.next_shifted_left,
    );
    assert_eq!(g_repeat.x, 1676);
    assert_eq!(g_repeat.next_shifted_left, 164);

    // Collapse restores exact original right-docked x
    let g_collapse = compute_ball_expand_geometry(
        (g1.x, g1.y, g1.x + g1.width, g1.y + g1.height),
        work,
        1.0,
        false,
        g1.next_expanded,
        g1.next_shifted_left,
    );
    assert_eq!(g_collapse.x, 1840);
    assert_eq!(g_collapse.width, 72);
    assert!(!g_collapse.next_expanded);
    assert_eq!(g_collapse.next_shifted_left, 0);

    // 150% DPI right-docked: collapsed=108, expanded=354, delta=246
    let g_dpi = compute_ball_expand_geometry((1804, 700, 1912, 808), work, 1.5, true, false, 0);
    assert_eq!(g_dpi.width, 354);
    assert_eq!(g_dpi.height, 108);
    assert_eq!(g_dpi.x, 1558);
    assert_eq!(g_dpi.next_shifted_left, 246);

    let g_dpi_collapse = compute_ball_expand_geometry(
        (g_dpi.x, g_dpi.y, g_dpi.x + g_dpi.width, g_dpi.y + g_dpi.height),
        work,
        1.5,
        false,
        g_dpi.next_expanded,
        g_dpi.next_shifted_left,
    );
    assert_eq!(g_dpi_collapse.x, 1804);
    assert_eq!(g_dpi_collapse.width, 108);

    // Left-docked ball does not shift left
    let g_left = compute_ball_expand_geometry((8, 800, 80, 872), work, 1.0, true, false, 0);
    assert_eq!(g_left.x, 8);
    assert_eq!(g_left.next_shifted_left, 0);
}
