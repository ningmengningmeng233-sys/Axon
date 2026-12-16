use crate::AppError;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus};
use std::sync::Arc;
#[cfg(not(windows))]
use std::sync::atomic::{AtomicU8, Ordering};
#[cfg(not(windows))]
use std::sync::{Mutex, OnceLock};

#[cfg(windows)]
pub mod win;

#[cfg(target_os = "macos")]
pub mod mac;

pub fn ui_zoom_factor(ui_zoom: u8) -> f64 {
    (ui_zoom as f64 / 100.0).clamp(0.75, 1.50)
}

pub fn apply_ui_zoom(window: &tauri::WebviewWindow, ui_zoom: u8) {
    let _ = window.set_zoom(ui_zoom_factor(ui_zoom));
}

pub fn ball_size_tier_from_str(size: &str) -> u8 {
    match size.trim().to_ascii_lowercase().as_str() {
        "sm" | "small" => 0,
        "lg" | "large" => 2,
        _ => 1,
    }
}

pub fn ball_size_dims(tier: u8) -> (f64, f64, f64) {
    match tier {
        0 => (50.0, 268.0, 50.0),
        2 => (72.0, 320.0, 72.0),
        _ => (58.0, 292.0, 58.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BallExpandGeometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub next_expanded: bool,
    pub next_shifted_left: i32,
}

pub fn compute_ball_expand_geometry_for_tier(
    cur_rect: (i32, i32, i32, i32),
    work: (i32, i32, i32, i32),
    scale: f64,
    expanded: bool,
    currently_expanded: bool,
    prev_shifted_left: i32,
    tier: u8,
) -> BallExpandGeometry {
    let eff_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let (base_c, base_e, base_h) = ball_size_dims(tier);
    let collapsed_w = (base_c * eff_scale).round() as i32;
    let expanded_w = (base_e * eff_scale).round() as i32;
    let h = (base_h * eff_scale).round() as i32;
    let delta = (expanded_w - collapsed_w).max(0);
    let target_w = if expanded { expanded_w } else { collapsed_w };
    let target_y = cur_rect.1.clamp(work.1, (work.3 - h).max(work.1));

    if expanded && !currently_expanded {
        let center_x = (cur_rect.0 + cur_rect.2) / 2;
        let work_center_x = (work.0 + work.2) / 2;
        let right_docked = center_x >= work_center_x || (cur_rect.0 + expanded_w) > work.2;
        let target_x = if right_docked {
            (cur_rect.0 - delta).clamp(work.0, (work.2 - expanded_w).max(work.0))
        } else {
            cur_rect.0.clamp(work.0, (work.2 - expanded_w).max(work.0))
        };
        let next_shifted = (cur_rect.0 - target_x).max(0);
        BallExpandGeometry {
            x: target_x,
            y: target_y,
            width: expanded_w,
            height: h,
            next_expanded: true,
            next_shifted_left: next_shifted,
        }
    } else if !expanded && currently_expanded {
        let target_x = (cur_rect.0 + prev_shifted_left)
            .clamp(work.0, (work.2 - collapsed_w).max(work.0));
        BallExpandGeometry {
            x: target_x,
            y: target_y,
            width: collapsed_w,
            height: h,
            next_expanded: false,
            next_shifted_left: 0,
        }
    } else {
        let target_x = cur_rect.0.clamp(work.0, (work.2 - target_w).max(work.0));
        BallExpandGeometry {
            x: target_x,
            y: target_y,
            width: target_w,
            height: h,
            next_expanded: expanded,
            next_shifted_left: if expanded { prev_shifted_left } else { 0 },
        }
    }
}

#[cfg(not(windows))]
#[derive(Clone, Copy, Default)]
struct MacBallExpandState {
    expanded: bool,
    shifted_left_by: i32,
}

#[cfg(not(windows))]
static MAC_BALL_EXPAND_STATE: OnceLock<Mutex<MacBallExpandState>> = OnceLock::new();
#[cfg(not(windows))]
static MAC_BALL_SIZE_TIER: AtomicU8 = AtomicU8::new(1);

#[cfg(not(windows))]
fn mac_ball_expand_slot() -> &'static Mutex<MacBallExpandState> {
    MAC_BALL_EXPAND_STATE.get_or_init(|| Mutex::new(MacBallExpandState::default()))
}

pub struct ManagedChild {
    pub(crate) child: Child,
    #[cfg(windows)]
    pub(crate) job: Option<win::KillOnCloseJob>,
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

pub fn apply_window_taskbar_icon(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    win::apply_window_taskbar_icon(window);
    #[cfg(not(windows))]
    let _ = window;
}

pub fn set_keep_awake(enabled: bool) {
    #[cfg(windows)]
    win::set_keep_awake(enabled);
    #[cfg(target_os = "macos")]
    mac::set_keep_awake(enabled);
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = enabled;
}

pub fn show_fatal_error(title: &str, msg: &str) {
    #[cfg(windows)]
    win::show_fatal_error(title, msg);
    #[cfg(target_os = "macos")]
    mac::show_fatal_error(title, msg);
    #[cfg(not(any(windows, target_os = "macos")))]
    eprintln!("{}: {}", title, msg);
}

pub fn send_system_notification(title: &str, body: &str) {
    #[cfg(windows)]
    win::send_system_notification(title, body);
    #[cfg(target_os = "macos")]
    mac::send_system_notification(title, body);
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (title, body);
}

pub fn ensure_webview2_ready_or_exit() {
    #[cfg(windows)]
    if !win::ensure_webview2_or_prompt() {
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn current_or_primary_monitor(window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
}

#[cfg(not(windows))]
fn clamp_to_work_area(
    position: tauri::PhysicalPosition<i32>,
    size: tauri::PhysicalSize<u32>,
    work: &tauri::PhysicalRect<i32, u32>,
) -> tauri::PhysicalPosition<i32> {
    tauri::PhysicalPosition::new(
        position.x.clamp(
            work.position.x,
            work.position.x + work.size.width.saturating_sub(size.width) as i32,
        ),
        position.y.clamp(
            work.position.y,
            work.position.y + work.size.height.saturating_sub(size.height) as i32,
        ),
    )
}

pub fn clamp_window_inside_work_area(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    win::clamp_window_inside_work_area(window);
    #[cfg(not(windows))]
    if let (Some(monitor), Ok(position), Ok(size)) = (
        current_or_primary_monitor(window),
        window.outer_position(),
        window.outer_size(),
    ) {
        let clamped = clamp_to_work_area(position, size, monitor.work_area());
        if clamped != position {
            let _ = window.set_position(clamped);
        }
    }
}

pub fn register_display_change(on_display: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> {
    #[cfg(windows)]
    {
        win::register_display_change(on_display)
    }
    #[cfg(not(windows))]
    {
        let _ = on_display;
        Ok(())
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
        let monitor = window
            .primary_monitor()
            .ok()
            .flatten()
            .or_else(|| window.current_monitor().ok().flatten())?;
        let work = monitor.work_area();
        let scale = monitor.scale_factor();
        let window_scale = window.scale_factor().unwrap_or(scale);
        let size = window.outer_size().ok()?.to_logical::<f64>(window_scale).to_physical(scale);
        let margin = (32.0 * scale) as i32;
        let position = tauri::PhysicalPosition::new(
            work.position.x + work.size.width as i32 - size.width as i32 - margin,
            work.position.y + margin,
        );
        let position = clamp_to_work_area(position, size, work);
        Some((position.x, position.y))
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

pub fn set_window_click_through(window: &tauri::WebviewWindow, enabled: bool) {
    #[cfg(windows)]
    {
        win::set_window_click_through(window, enabled);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, enabled);
    }
}

pub fn should_auto_avoid_ball(ball: &tauri::WebviewWindow, drag_started_outside: &mut bool) -> bool {
    #[cfg(windows)]
    {
        win::should_auto_avoid_ball(ball, drag_started_outside)
    }
    #[cfg(not(windows))]
    {
        let _ = (ball, drag_started_outside);
        false
    }
}

pub fn auto_dodge_caption_buttons(
    ball: &tauri::WebviewWindow,
    dodged_from: &mut Option<(i32, i32)>,
) {
    #[cfg(windows)]
    {
        win::auto_dodge_caption_buttons(ball, dodged_from);
    }
    #[cfg(not(windows))]
    {
        let _ = (ball, dodged_from);
    }
}

pub fn hide_popup_window(popup: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        win::hide_popup_window(popup);
    }
    #[cfg(not(windows))]
    {
        let _ = popup.hide();
    }
}

pub fn position_popup_near_ball(
    popup: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    width_logical: f64,
    height_logical: f64,
) {
    #[cfg(windows)]
    {
        win::position_popup_near_ball(popup, ball, width_logical, height_logical);
    }
    #[cfg(not(windows))]
    {
        let logical_size = tauri::LogicalSize::new(width_logical, height_logical);
        let _ = popup.set_size(logical_size);
        if let Some(ball) = ball {
            if let (Some(monitor), Ok(ball_pos), Ok(ball_size)) = (
                current_or_primary_monitor(ball),
                ball.outer_position(),
                ball.outer_size(),
            ) {
                let work = monitor.work_area();
                let scale = monitor.scale_factor();
                let size = logical_size.to_physical::<u32>(scale);
                let gap = (8.0 * scale) as i32;
                let ball_right = ball_pos.x + ball_size.width as i32;
                let space_left = ball_pos.x - work.position.x;
                let space_right = work.position.x + work.size.width as i32 - ball_right;
                let x = if space_left >= space_right {
                    ball_pos.x - size.width as i32 - gap
                } else {
                    ball_right + gap
                };
                let y = ball_pos.y + (ball_size.height as i32 - size.height as i32) / 2;
                let position = tauri::PhysicalPosition::new(x, y);
                let _ = popup.set_position(clamp_to_work_area(position, size, work));
            }
        } else {
            clamp_window_inside_work_area(popup);
        }
        let _ = popup.show();
        let _ = popup.set_focus();
    }
}

pub fn foreground_window_info() -> Option<(String, String)> {
    #[cfg(windows)]
    {
        win::foreground_window_info()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn set_ball_expanded(window: &tauri::WebviewWindow, expanded: bool) {
    #[cfg(windows)]
    {
        win::set_ball_expanded(window, expanded);
    }
    #[cfg(not(windows))]
    {
        let tier = MAC_BALL_SIZE_TIER.load(Ordering::Relaxed);
        if let (Some(monitor), Ok(pos), Ok(size)) = (
            current_or_primary_monitor(window),
            window.outer_position(),
            window.outer_size(),
        ) {
            let work = monitor.work_area();
            let scale = monitor.scale_factor();
            let cur_rect = (
                pos.x,
                pos.y,
                pos.x + size.width as i32,
                pos.y + size.height as i32,
            );
            let work_rect = (
                work.position.x,
                work.position.y,
                work.position.x + work.size.width as i32,
                work.position.y + work.size.height as i32,
            );
            let geom = {
                let mut st = mac_ball_expand_slot()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let g = compute_ball_expand_geometry_for_tier(
                    cur_rect,
                    work_rect,
                    scale,
                    expanded,
                    st.expanded,
                    st.shifted_left_by,
                    tier,
                );
                st.expanded = g.next_expanded;
                st.shifted_left_by = g.next_shifted_left;
                g
            };
            let _ = window.set_position(tauri::PhysicalPosition::new(geom.x, geom.y));
            let _ = window.set_size(tauri::PhysicalSize::new(
                geom.width.max(1) as u32,
                geom.height.max(1) as u32,
            ));
        } else {
            let (base_c, base_e, base_h) = ball_size_dims(tier);
            let width = if expanded { base_e } else { base_c };
            let _ = window.set_size(tauri::LogicalSize::new(width, base_h));
        }
    }
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        win::cursor_pos()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn set_ball_size_tier(window: &tauri::WebviewWindow, size: &str) {
    #[cfg(windows)]
    {
        win::set_ball_size_tier(window, size);
    }
    #[cfg(not(windows))]
    {
        let tier = ball_size_tier_from_str(size);
        MAC_BALL_SIZE_TIER.store(tier, Ordering::SeqCst);
        let (base_c, base_e, base_h) = ball_size_dims(tier);
        if let (Some(monitor), Ok(pos), Ok(cur_size)) = (
            current_or_primary_monitor(window),
            window.outer_position(),
            window.outer_size(),
        ) {
            let work = monitor.work_area();
            let scale = monitor.scale_factor();
            let eff_scale = if scale.is_finite() && scale > 0.1 { scale } else { 1.0 };
            let collapsed_w = (base_c * eff_scale).round() as i32;
            let expanded_w = (base_e * eff_scale).round() as i32;
            let h = (base_h * eff_scale).round() as i32;
            let work_left = work.position.x;
            let work_right = work.position.x + work.size.width as i32;
            let work_top = work.position.y;
            let work_bottom = work.position.y + work.size.height as i32;
            let cx = pos.x + cur_size.width as i32 / 2;
            let cy = pos.y + cur_size.height as i32 / 2;
            let right_docked = cx >= (work_left + work_right) / 2;
            let (target_x, target_y, target_w) = {
                let mut st = mac_ball_expand_slot()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let tw = if st.expanded { expanded_w } else { collapsed_w };
                let tx = if right_docked {
                    (pos.x + cur_size.width as i32 - tw).clamp(work_left, (work_right - tw).max(work_left))
                } else {
                    pos.x.clamp(work_left, (work_right - tw).max(work_left))
                };
                let ty = (cy - h / 2).clamp(work_top, (work_bottom - h).max(work_top));
                if st.expanded {
                    st.shifted_left_by = if right_docked {
                        (expanded_w - collapsed_w).max(0)
                    } else {
                        0
                    };
                }
                (tx, ty, tw)
            };
            let _ = window.set_position(tauri::PhysicalPosition::new(target_x, target_y));
            let _ = window.set_size(tauri::PhysicalSize::new(target_w.max(1) as u32, h.max(1) as u32));
        } else {
            let expanded = mac_ball_expand_slot()
                .lock()
                .map(|st| st.expanded)
                .unwrap_or(false);
            let width = if expanded { base_e } else { base_c };
            let _ = window.set_size(tauri::LogicalSize::new(width, base_h));
        }
    }
}

pub fn adjust_ball_pos_for_save(x: i32) -> i32 {
    #[cfg(windows)]
    {
        win::adjust_pos_for_collapsed_save(x)
    }
    #[cfg(not(windows))]
    {
        let st = mac_ball_expand_slot()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if st.expanded {
            x + st.shifted_left_by
        } else {
            x
        }
    }
}

pub fn is_window_foreground(window: &tauri::WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        win::is_window_foreground(window)
    }
    #[cfg(not(windows))]
    {
        window.is_focused().unwrap_or(false)
    }
}

pub fn set_webview_low_memory(window: &tauri::WebviewWindow, low: bool) {
    #[cfg(windows)]
    {
        win::set_webview_low_memory(window, low);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, low);
    }
}

pub fn suspend_hidden_webview(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        win::suspend_hidden_webview(window);
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

pub fn resume_webview(window: &tauri::WebviewWindow, low_memory: bool) {
    #[cfg(windows)]
    {
        win::resume_webview(window, low_memory);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, low_memory);
    }
}

pub fn harden_webview_release(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        win::harden_webview_release(window);
    }
    #[cfg(target_os = "macos")]
    mac::harden_webview_release(window);
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = window;
}

pub fn clear_window_backdrop(window: &tauri::WebviewWindow, dark: bool) {
    #[cfg(windows)]
    {
        win::clear_window_backdrop(window, dark);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, dark);
    }
}

pub fn apply_window_backdrop(
    window: &tauri::WebviewWindow,
    backdrop: crate::config::WindowsBackdrop,
    glass_opacity: u8,
    dark: bool,
) {
    #[cfg(windows)]
    {
        win::apply_window_backdrop(window, backdrop, glass_opacity, dark);
    }
    #[cfg(not(windows))]
    {
        let _ = (window, backdrop, glass_opacity, dark);
    }
}

pub fn apply_window_behavior(
    window: &tauri::WebviewWindow,
    behavior: crate::config::WindowBehavior,
) -> Result<(), AppError> {
    #[cfg(windows)]
    {
        win::apply_window_behavior(window, behavior)
    }
    #[cfg(not(windows))]
    {
        let topmost = matches!(behavior, crate::config::WindowBehavior::Topmost);
        window
            .set_always_on_top(topmost)
            .map_err(|e| AppError::Platform(e.to_string()))
    }
}

pub fn position_edge_dock_window(window: &tauri::WebviewWindow, side: &str) {
    #[cfg(windows)]
    {
        win::position_edge_dock_window(window, side);
    }
    #[cfg(not(windows))]
    if let (Some(monitor), Ok(size)) = (current_or_primary_monitor(window), window.outer_size()) {
        let work = monitor.work_area();
        let offset_x = if side == "right" {
            work.size.width.saturating_sub(size.width) as i32
        } else {
            0
        };
        let offset_y = (work.size.height.saturating_sub(size.height) / 2) as i32;
        let _ = window.set_position(tauri::PhysicalPosition::new(
            work.position.x + offset_x,
            work.position.y + offset_y,
        ));
    }
}

pub fn present_panel_window_with_behavior(
    panel: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    behavior: crate::config::WindowBehavior,
    saved_bounds: Option<[i32; 4]>,
) {
    #[cfg(windows)]
    {
        win::present_panel_window_with_behavior(panel, ball, behavior, saved_bounds);
    }
    #[cfg(not(windows))]
    {
        let mut restored_saved = false;
        if let Some([x, y, w, h]) = saved_bounds {
            if w >= 240 && h >= 140 {
                let _ = panel.set_size(tauri::PhysicalSize::new(w as u32, h as u32));
                let _ = panel.set_position(tauri::PhysicalPosition::new(x, y));
                clamp_window_inside_work_area(panel);
                restored_saved = true;
            }
        }
        if !restored_saved {
            if let Some(b) = ball {
                if b.is_visible().unwrap_or(false) {
                    if let (Some(monitor), Ok(ball_pos), Ok(ball_size), Ok(panel_size)) = (
                        current_or_primary_monitor(b),
                        b.outer_position(),
                        b.outer_size(),
                        panel.outer_size(),
                    ) {
                        let work = monitor.work_area();
                        let scale = monitor.scale_factor();
                        let gap = (12.0 * scale).round() as i32;
                        let margin = (8.0 * scale).round() as i32;
                        let pw = panel_size.width as i32;
                        let ph = panel_size.height as i32;
                        let work_left = work.position.x;
                        let work_right = work.position.x + work.size.width as i32;
                        let work_top = work.position.y;
                        let work_bottom = work.position.y + work.size.height as i32;
                        let x = if ball_pos.x - gap - pw >= work_left {
                            ball_pos.x - gap - pw
                        } else if ball_pos.x + ball_size.width as i32 + gap + pw <= work_right {
                            ball_pos.x + ball_size.width as i32 + gap
                        } else {
                            (work_right - pw - gap).max(work_left)
                        };
                        let y = (ball_pos.y + ball_size.height as i32 - ph)
                            .clamp(work_top + margin, (work_bottom - ph - margin).max(work_top + margin));
                        let _ = panel.set_position(tauri::PhysicalPosition::new(x, y));
                    }
                }
            }
        }
        let _ = panel.unminimize();
        let _ = apply_window_behavior(panel, behavior);
        let _ = panel.show();
        if !matches!(behavior, crate::config::WindowBehavior::Desktop) {
            let _ = panel.set_focus();
        }
    }
}

pub fn capture_window_bounds(window: &tauri::WebviewWindow) -> Option<[i32; 4]> {
    #[cfg(windows)]
    {
        win::capture_window_bounds(window)
    }
    #[cfg(not(windows))]
    {
        if window.is_minimized().unwrap_or(false) {
            return None;
        }
        let pos = window.outer_position().ok()?;
        let size = window.outer_size().ok()?;
        if size.width < 240 || size.height < 140 {
            return None;
        }
        Some([pos.x, pos.y, size.width as i32, size.height as i32])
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

pub fn signer_matches_vendor(subject: &str, expected_vendor: &str) -> bool {
    let subj = subject.trim().to_ascii_lowercase();
    let vendor = expected_vendor.trim().to_ascii_lowercase();
    if subj.is_empty() || vendor.len() < 3 {
        return false;
    }
    let Some(rest) = subj.strip_prefix(&vendor) else {
        return false;
    };
    matches!(
        rest,
        "" | ", inc."
            | ", inc"
            | " inc."
            | " inc"
            | ", llc"
            | " llc"
            | ", ltd."
            | ", ltd"
            | " ltd."
            | " ltd"
            | " corporation"
            | " corp."
            | " corp"
    )
}

fn normalize_codesign_authority_name(raw_name: &str) -> &str {
    let trimmed = raw_name.trim();
    if let Some(after_prefix) = trimmed.strip_prefix("Developer ID Application:") {
        let inner = after_prefix.trim();
        if let Some((org, team_part)) = inner.rsplit_once(" (") {
            if let Some(team_id) = team_part.strip_suffix(')') {
                if team_id.len() == 10
                    && team_id
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                {
                    return org.trim();
                }
            }
        }
        return inner;
    }
    trimmed
}

pub fn codesign_output_matches_vendor(codesign_output: &str, expected_vendor: &str) -> bool {
    codesign_output.lines().any(|line| {
        let trimmed = line.trim();
        let Some(authority) = trimmed.strip_prefix("Authority=") else {
            return false;
        };
        let normalized = normalize_codesign_authority_name(authority);
        signer_matches_vendor(normalized, expected_vendor)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signer_matches_vendor_strictly_rejects_imposters_and_modifiers() {
        assert!(signer_matches_vendor("Cloudflare, Inc.", "Cloudflare"));
        assert!(signer_matches_vendor("Cloudflare", "Cloudflare"));
        assert!(signer_matches_vendor("Cloudflare Inc.", "Cloudflare"));
        assert!(signer_matches_vendor("Google LLC", "Google"));
        assert!(signer_matches_vendor("Google", "Google"));
        assert!(signer_matches_vendor("Google, Inc.", "Google"));

        for imposter in [
            "evil-cloudflare",
            "Fake-Cloudflare LLC",
            "Cloudflare Imposter Ltd",
            "Google-Evil Tools",
            "NotCloudflareFake",
            "Cloudflare (Imposter)",
            "",
        ] {
            assert!(
                !signer_matches_vendor(imposter, "Cloudflare"),
                "must reject imposter '{}'",
                imposter
            );
            assert!(
                !signer_matches_vendor(imposter, "Google"),
                "must reject imposter '{}'",
                imposter
            );
        }
        assert!(!signer_matches_vendor("Cloudflare, Inc.", ""));
        assert!(!signer_matches_vendor("Ab Inc.", "Ab"));
    }

    #[test]
    fn codesign_output_matches_vendor_parses_authority_lines_strictly() {
        let valid_cf = "Executable=/tmp/cloudflared\nIdentifier=cloudflared\nAuthority=Developer ID Application: Cloudflare Inc. (68WVV388M8)\nAuthority=Developer ID Certification Authority\nAuthority=Apple Root CA\n";
        assert!(codesign_output_matches_vendor(valid_cf, "Cloudflare"));
        assert!(!codesign_output_matches_vendor(valid_cf, "Google"));

        let valid_google = "Executable=/tmp/adb\nAuthority=Developer ID Application: Google LLC (EQHXZ8M8AV)\nAuthority=Apple Root CA\n";
        assert!(codesign_output_matches_vendor(valid_google, "Google"));

        let direct_cf = "Authority=Cloudflare, Inc.\n";
        assert!(codesign_output_matches_vendor(direct_cf, "Cloudflare"));

        let spoofed_path = "Executable=/Users/evil/Cloudflare/malware\nAuthority=Unknown Signer\n";
        assert!(!codesign_output_matches_vendor(spoofed_path, "Cloudflare"));

        let spoofed_authority = "Authority=Developer ID Application: Fake-Cloudflare LLC (1234567890)\n";
        assert!(!codesign_output_matches_vendor(spoofed_authority, "Cloudflare"));

        let spoofed_imposter = "Authority=Cloudflare Imposter Ltd\n";
        assert!(!codesign_output_matches_vendor(spoofed_imposter, "Cloudflare"));

        let spoofed_google = "Authority=Google-Evil Tools\n";
        assert!(!codesign_output_matches_vendor(spoofed_google, "Google"));
    }

    #[test]
    fn ui_zoom_factor_clamps_to_themes_range() {
        assert!((ui_zoom_factor(0) - 0.75).abs() < 1e-9);
        assert!((ui_zoom_factor(75) - 0.75).abs() < 1e-9);
        assert!((ui_zoom_factor(100) - 1.0).abs() < 1e-9);
        assert!((ui_zoom_factor(125) - 1.25).abs() < 1e-9);
        assert!((ui_zoom_factor(150) - 1.50).abs() < 1e-9);
        assert!((ui_zoom_factor(250) - 1.50).abs() < 1e-9);
    }

    #[test]
    fn cross_platform_ball_expand_right_dock_shifts_left_inside_work_area() {
        let work = (100, 50, 1540, 950);
        let g = compute_ball_expand_geometry_for_tier((1470, 800, 1528, 858), work, 1.0, true, false, 0, 1);
        assert_eq!(g.width, 292);
        assert!(g.x < 1470);
        assert!(g.x + g.width <= work.2);
        assert_eq!(g.next_shifted_left, 1470 - g.x);
        let c = compute_ball_expand_geometry_for_tier((g.x, g.y, g.x + g.width, g.y + g.height), work, 1.0, false, true, g.next_shifted_left, 1);
        assert_eq!(c.width, 58);
        assert_eq!(c.x, 1470);
    }
}
