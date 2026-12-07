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
    use lingoball_v2_lib::platform::win::compute_ball_expand_geometry_for_tier;

    let work = (0, 0, 1920, 1040);

    // Tier 1 (md, default): collapsed=58, expanded=292, delta=234; right-docked x = 1920 - 58 - 8 = 1854
    let g1 = compute_ball_expand_geometry_for_tier((1854, 800, 1912, 858), work, 1.0, true, false, 0, 1);
    assert_eq!(g1.x, 1620); // 1920 - 292 - 8
    assert_eq!(g1.width, 292);
    assert_eq!(g1.height, 58);
    assert!(g1.next_expanded);
    assert_eq!(g1.next_shifted_left, 234);

    // Repeat expand=true must be idempotent (must NOT shift left again)
    let g_repeat = compute_ball_expand_geometry_for_tier(
        (g1.x, g1.y, g1.x + g1.width, g1.y + g1.height),
        work,
        1.0,
        true,
        g1.next_expanded,
        g1.next_shifted_left,
        1,
    );
    assert_eq!(g_repeat.x, 1620);
    assert_eq!(g_repeat.next_shifted_left, 234);

    // Collapse restores exact original right-docked x
    let g_collapse = compute_ball_expand_geometry_for_tier(
        (g1.x, g1.y, g1.x + g1.width, g1.y + g1.height),
        work,
        1.0,
        false,
        g1.next_expanded,
        g1.next_shifted_left,
        1,
    );
    assert_eq!(g_collapse.x, 1854);
    assert_eq!(g_collapse.width, 58);
    assert!(!g_collapse.next_expanded);
    assert_eq!(g_collapse.next_shifted_left, 0);

    // Tier 0 (sm): collapsed=50, expanded=268, delta=218
    let g_sm = compute_ball_expand_geometry_for_tier((1862, 800, 1912, 850), work, 1.0, true, false, 0, 0);
    assert_eq!(g_sm.width, 268);
    assert_eq!(g_sm.height, 50);
    assert_eq!(g_sm.x, 1644);
    assert_eq!(g_sm.next_shifted_left, 218);

    // Tier 2 (lg): collapsed=72, expanded=320, delta=248
    let g_lg = compute_ball_expand_geometry_for_tier((1840, 800, 1912, 872), work, 1.0, true, false, 0, 2);
    assert_eq!(g_lg.width, 320);
    assert_eq!(g_lg.height, 72);
    assert_eq!(g_lg.x, 1592);
    assert_eq!(g_lg.next_shifted_left, 248);

    // 150% DPI (md tier=1): collapsed=87, expanded=438, delta=351
    let g_dpi = compute_ball_expand_geometry_for_tier((1825, 700, 1912, 787), work, 1.5, true, false, 0, 1);
    assert_eq!(g_dpi.width, 438);
    assert_eq!(g_dpi.height, 87);
    assert_eq!(g_dpi.x, 1474);
    assert_eq!(g_dpi.next_shifted_left, 351);

    let g_dpi_collapse = compute_ball_expand_geometry_for_tier(
        (g_dpi.x, g_dpi.y, g_dpi.x + g_dpi.width, g_dpi.y + g_dpi.height),
        work,
        1.5,
        false,
        g_dpi.next_expanded,
        g_dpi.next_shifted_left,
        1,
    );
    assert_eq!(g_dpi_collapse.x, 1825);
    assert_eq!(g_dpi_collapse.width, 87);

    // Left-docked ball does not shift left
    let g_left = compute_ball_expand_geometry_for_tier((8, 800, 66, 858), work, 1.0, true, false, 0, 1);
    assert_eq!(g_left.x, 8);
    assert_eq!(g_left.next_shifted_left, 0);
}
