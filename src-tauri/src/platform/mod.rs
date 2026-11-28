use crate::AppError;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus};
use std::sync::Arc;

#[cfg(windows)]
pub mod win;

#[cfg(target_os = "macos")]
pub mod mac;

pub struct ManagedChild {
    pub(crate) child: Child,
    #[cfg(windows)]
    pub(crate) job: Option<win32job::Job>,
    #[cfg(unix)]
    pub(crate) pgid: Option<i32>,
    pub(crate) killed: bool,
}

impl ManagedChild {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, AppError> {
        self.child
            .try_wait()
            .map_err(|e| AppError::Platform(format!("try_wait failed: {}", e)))
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    pub fn kill_tree(&mut self) -> Result<(), AppError> {
        if self.killed {
            return Ok(());
        }
        self.killed = true;

        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                win::terminate_job(&job)?;
                drop(job);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            return Ok(());
        }

        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid.take() {
                if pgid > 0 {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            return Ok(());
        }

        #[allow(unreachable_code)]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
            Ok(())
        }
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        let _ = self.kill_tree();
    }
}

pub trait PlatformDriver: Send + Sync {
    fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError>;
    fn is_fullscreen_active(&self, self_hwnd: Option<isize>) -> bool;
    fn set_capture_stealth(&self, window: &tauri::WebviewWindow, enabled: bool) -> Result<(), AppError>;
    fn set_no_activate(&self, window: &tauri::WebviewWindow, enabled: bool) -> Result<(), AppError>;
    fn apply_window_vibrancy(&self, window: &tauri::WebviewWindow) -> Result<(), AppError>;
    fn register_power_resume(&self, on_resume: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError>;
}

pub fn default_driver() -> Arc<dyn PlatformDriver> {
    #[cfg(windows)]
    {
        Arc::new(win::WindowsPlatformDriver::new())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(mac::MacPlatformDriver::new())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Arc::new(LinuxFallbackDriver)
    }
}

pub fn trim_working_set() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("lingoball-trim-ws".to_string())
            .spawn(win::trim_working_set);
    }
}

pub fn begin_ball_drag(
    window: &tauri::WebviewWindow,
    on_hardware_finish: Box<dyn FnOnce(bool, Option<(i32, i32)>) + Send>,
) -> Result<bool, AppError> {
    #[cfg(windows)]
    {
        win::begin_ball_drag(window, on_hardware_finish)
    }
    #[cfg(not(windows))]
    {
        let _ = on_hardware_finish;
        window
            .start_dragging()
            .map_err(|e| AppError::Platform(e.to_string()))?;
        Ok(false)
    }
}

pub fn update_ball_drag(window: &tauri::WebviewWindow, dx: i32, dy: i32) -> Result<(), AppError> {
    #[cfg(windows)]
    {
        win::update_ball_drag(window, dx, dy)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, dx, dy);
        Ok(())
    }
}

pub fn end_ball_drag(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        win::end_ball_drag(window)
    }
    #[cfg(not(windows))]
    {
        window.outer_position().ok().map(|p| (p.x, p.y))
    }
}

pub fn default_ball_position(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        win::default_ball_position(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

pub fn set_window_pos_physical(window: &tauri::WebviewWindow, x: i32, y: i32) {
    #[cfg(windows)]
    {
        win::set_window_pos_physical(window, x, y);
    }
    #[cfg(not(windows))]
    {
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

pub fn position_panel_near_ball(ball: &tauri::WebviewWindow, panel: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        win::position_panel_near_ball(ball, panel);
    }
    #[cfg(not(windows))]
    {
        let _ = (ball, panel);
    }
}

pub fn is_panel_foreground_and_healthy(panel: &tauri::WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        win::is_panel_foreground_and_healthy(panel)
    }
    #[cfg(not(windows))]
    {
        panel.is_visible().unwrap_or(false) && !panel.is_minimized().unwrap_or(false)
    }
}

pub fn present_panel_window(panel: &tauri::WebviewWindow, ball: Option<&tauri::WebviewWindow>) {
    #[cfg(windows)]
    {
        win::present_panel_window(panel, ball);
    }
    #[cfg(not(windows))]
    {
        let _ = ball;
        let _ = panel.unminimize();
        let _ = panel.show();
        let _ = panel.set_focus();
    }
}

pub fn set_ball_expanded(window: &tauri::WebviewWindow, expanded: bool) {
    #[cfg(windows)]
    {
        win::set_ball_expanded(window, expanded);
    }
    #[cfg(not(windows))]
    {
        let width = if expanded { 236.0 } else { 72.0 };
        let _ = window.set_size(tauri::LogicalSize::new(width, 72.0));
    }
}

pub fn adjust_ball_pos_for_save(x: i32) -> i32 {
    #[cfg(windows)]
    {
        win::adjust_pos_for_collapsed_save(x)
    }
    #[cfg(not(windows))]
    {
        x
    }
}

pub fn set_window_dark_mode(window: &tauri::WebviewWindow, dark: bool) {
    #[cfg(windows)]
    {
        win::set_window_dark_mode(window, dark);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, dark);
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
struct LinuxFallbackDriver;

#[cfg(all(not(windows), not(target_os = "macos")))]
impl PlatformDriver for LinuxFallbackDriver {
    fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError> {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        let child = cmd
            .spawn()
            .map_err(|e| AppError::Platform(format!("spawn failed: {}", e)))?;
        let pgid = child.id() as i32;
        Ok(ManagedChild {
            child,
            pgid: Some(pgid),
            killed: false,
        })
    }

    fn is_fullscreen_active(&self, _self_hwnd: Option<isize>) -> bool {
        false
    }

    fn set_capture_stealth(
        &self,
        _window: &tauri::WebviewWindow,
        _enabled: bool,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn set_no_activate(
        &self,
        _window: &tauri::WebviewWindow,
        _enabled: bool,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn apply_window_vibrancy(&self, _window: &tauri::WebviewWindow) -> Result<(), AppError> {
        Ok(())
    }

    fn register_power_resume(
        &self,
        _on_resume: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}
