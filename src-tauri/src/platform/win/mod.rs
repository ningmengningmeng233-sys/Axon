mod ball_expand;
mod drag;
mod notify;
mod popup;
mod power;
mod sysinfo;
mod window_style;

use crate::platform::{ManagedChild, PlatformDriver};
use crate::AppError;
use std::process::Command;
use std::sync::Arc;

pub use ball_expand::{
    adjust_pos_for_collapsed_save, auto_dodge_caption_buttons, compute_ball_expand_geometry,
    compute_edge_dock_xy, position_edge_dock_window, set_ball_expanded, set_ball_size_tier,
    should_auto_avoid_ball,
};
pub(crate) use ball_expand::ball_cursor_distance_px;

pub use drag::{
    begin_ball_drag, default_ball_position, end_ball_drag, set_window_pos_physical,
    update_ball_drag,
};

pub use notify::{send_system_notification, show_fatal_error};

pub use popup::{
    apply_zoom_window_layout, capture_window_bounds, center_window_inside_work_area,
    clamp_window_inside_work_area, compute_popup_rect_near_ball, hide_popup_window,
    is_panel_foreground_and_healthy, is_panel_healthy_state, position_panel_near_ball,
    position_popup_near_ball, present_panel_window, present_panel_window_with_behavior,
};

pub use power::{register_display_change, set_keep_awake};

pub use sysinfo::{
    cursor_pos, ensure_webview2_or_prompt, foreground_window_info, is_webview2_version_usable,
    is_window_foreground, parse_webview2_major_version, signer_matches_vendor,
    verify_pe_authenticode,
};
pub(crate) use sysinfo::{terminate_job, KillOnCloseJob, WinEventWatcher};

pub use window_style::{
    apply_window_backdrop, apply_window_behavior, apply_window_taskbar_icon, clear_window_backdrop,
    compute_win10_acrylic_alpha, harden_webview_release, hide_window_native, resume_webview,
    select_backdrop_strategy, set_webview_low_memory, set_window_click_through,
    set_window_dark_mode, suspend_hidden_webview, trim_working_set, BackdropStrategy,
};

pub struct WindowsPlatformDriver;

impl WindowsPlatformDriver {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WindowsPlatformDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformDriver for WindowsPlatformDriver {
    fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError> {
        sysinfo::spawn_managed_command_impl(cmd)
    }

    fn is_fullscreen_active(&self, self_hwnd: Option<isize>) -> bool {
        sysinfo::is_fullscreen_active_impl(self_hwnd)
    }

    fn set_capture_stealth(
        &self,
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        window_style::set_capture_stealth_impl(window, enabled)
    }

    fn set_no_activate(
        &self,
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        window_style::set_no_activate_impl(window, enabled)
    }

    fn apply_window_vibrancy(&self, window: &tauri::WebviewWindow) -> Result<(), AppError> {
        window_style::apply_window_vibrancy_impl(window)
    }

    fn register_power_resume(
        &self,
        on_resume: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), AppError> {
        power::register_power_resume_impl(on_resume)
    }
}

#[cfg(test)]
mod tests {
    use super::notify::{NotificationQueue, NotifySinkEvent};
    use super::popup::{PopupDismissDecision, PopupDismissState};
    use super::sysinfo::{dpi_to_scale_factor, min_physical_panel_size};
    use super::*;
    use crate::platform::{
        compute_ball_expand_geometry_for_tier, compute_zoom_adjusted_rect, ZoomWindowKind,
    };
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{POINT, RECT};

    #[test]
    fn ball_expand_geometry_scales_cleanly_across_three_size_tiers() {
        let work = (0, 0, 1920, 1040);
        let sm_c = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1850, 950),
            work,
            1.0,
            false,
            false,
            0,
            0,
        );
        let sm_e = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1850, 950),
            work,
            1.0,
            true,
            false,
            0,
            0,
        );
        assert_eq!((sm_c.width, sm_c.height), (50, 50));
        assert_eq!((sm_e.width, sm_e.height), (268, 50));

        let md_c = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1858, 958),
            work,
            1.0,
            false,
            false,
            0,
            1,
        );
        let md_e = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1858, 958),
            work,
            1.0,
            true,
            false,
            0,
            1,
        );
        assert_eq!((md_c.width, md_c.height), (58, 58));
        assert_eq!((md_e.width, md_e.height), (292, 58));

        let lg_c = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1872, 972),
            work,
            1.0,
            false,
            false,
            0,
            2,
        );
        let lg_e = compute_ball_expand_geometry_for_tier(
            (1800, 900, 1872, 972),
            work,
            1.0,
            true,
            false,
            0,
            2,
        );
        assert_eq!((lg_c.width, lg_c.height), (72, 72));
        assert_eq!((lg_e.width, lg_e.height), (320, 72));
    }

    #[test]
    fn webview2_version_parser_handles_valid_empty_and_err() {
        assert_eq!(parse_webview2_major_version("131.0.2903.112"), Some(131));
        assert_eq!(parse_webview2_major_version("  120.0.1.2 "), Some(120));
        assert_eq!(parse_webview2_major_version(""), None);
        assert_eq!(parse_webview2_major_version("0.0.0.0"), None);
        assert_eq!(parse_webview2_major_version("invalid"), None);
        assert_eq!(parse_webview2_major_version("131.invalid"), None);
        assert_eq!(parse_webview2_major_version("131."), None);
        assert_eq!(parse_webview2_major_version("131..0.1"), None);

        assert!(is_webview2_version_usable(Ok("131.0.2903.112".to_string())));
        assert!(!is_webview2_version_usable(Ok(String::new())));
        assert!(!is_webview2_version_usable(Ok("0.0.0.0".to_string())));
        assert!(!is_webview2_version_usable(Ok("131.invalid".to_string())));
        assert!(!is_webview2_version_usable(Err("not found".to_string())));
    }

    #[test]
    fn authenticode_rejects_unsigned_dummy_pe_and_matches_vendor_strictly() {
        assert!(signer_matches_vendor("Cloudflare, Inc.", "Cloudflare"));
        assert!(signer_matches_vendor("Google LLC", "Google"));
        assert!(signer_matches_vendor("Cloudflare", "Cloudflare"));
        assert!(signer_matches_vendor("Google", "Google"));
        assert!(!signer_matches_vendor("NotCloudflareFake", "Cloudflare"));
        assert!(!signer_matches_vendor("evil-cloudflare", "Cloudflare"));
        assert!(!signer_matches_vendor("Fake-Cloudflare LLC", "Cloudflare"));
        assert!(!signer_matches_vendor("Cloudflare Imposter Ltd", "Cloudflare"));
        assert!(!signer_matches_vendor("Google-Evil Tools", "Google"));
        assert!(!signer_matches_vendor("", "Cloudflare"));
        assert!(!signer_matches_vendor("Cloudflare, Inc.", ""));

        let dir = tempfile::tempdir().unwrap();
        let fake_exe = dir.path().join("unsigned_dummy.exe");
        std::fs::write(&fake_exe, b"MZ\x90\x00unsigned_dummy_payload").unwrap();
        let res = verify_pe_authenticode(&fake_exe, "Cloudflare");
        assert!(res.is_err(), "unsigned dummy PE must be rejected: {:?}", res);
    }

    #[test]
    fn single_path_dwm_strategy_and_win10_alpha_clamping() {
        assert_eq!(
            select_backdrop_strategy(22631),
            BackdropStrategy::DwmSystemBackdrop
        );
        assert_eq!(
            select_backdrop_strategy(22000),
            BackdropStrategy::DwmSystemBackdrop
        );
        assert_eq!(
            select_backdrop_strategy(19045),
            BackdropStrategy::SwcaAcrylic
        );

        for op in [0u8, 10, 50, 95, 100, 255] {
            let a = compute_win10_acrylic_alpha(op);
            assert!(
                (0x18..=0x40).contains(&a),
                "alpha out of 0x18..=0x40 for opacity {}: {:#x}",
                op,
                a
            );
        }
        assert_eq!(compute_win10_acrylic_alpha(0), 0x18);
        assert_eq!(compute_win10_acrylic_alpha(100), 0x40);
    }

    #[test]
    fn panel_health_check_allows_visible_non_iconic_when_tray_stole_focus() {
        assert!(is_panel_healthy_state(true, false, 420, 640));
        assert!(!is_panel_healthy_state(false, false, 420, 640));
        assert!(!is_panel_healthy_state(true, true, 420, 640));
        assert!(!is_panel_healthy_state(true, false, 150, 640));
        assert!(!is_panel_healthy_state(true, false, 420, 100));
    }

    #[test]
    fn edge_dock_follows_current_monitor_work_area_on_secondary_display() {
        let secondary = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let (lx, ly) = compute_edge_dock_xy(secondary, 32, 224, "left");
        assert_eq!(lx, -1920);
        assert_eq!(ly, (1040 - 224) / 2);

        let (rx, ry) = compute_edge_dock_xy(secondary, 32, 224, "right");
        assert_eq!(rx, -32);
        assert_eq!(ry, (1040 - 224) / 2);
    }

    #[test]
    fn popup_coords_use_ball_monitor_scale_factor() {
        let work = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1040,
        };
        let ball_rect = RECT {
            left: 3600,
            top: 200,
            right: 3687,
            bottom: 287,
        };
        let (x, y, pw, ph) = compute_popup_rect_near_ball(
            Some(ball_rect),
            POINT { x: 3643, y: 243 },
            work,
            1.5,
            256.0,
            320.0,
            1,
        );
        assert_eq!(pw, 384);
        assert_eq!(ph, 480);
        assert_eq!(x, 3600 - 384 - 12);
        assert_eq!(y, 200);
    }

    #[test]
    fn target_monitor_dpi_scale_and_physical_min_bounds() {
        assert_eq!(dpi_to_scale_factor(96, 1.0), 1.0);
        assert_eq!(dpi_to_scale_factor(144, 1.0), 1.5);
        assert_eq!(dpi_to_scale_factor(192, 1.0), 2.0);
        assert_eq!(dpi_to_scale_factor(0, 1.25), 1.25);

        let (min_w_150, min_h_150) = min_physical_panel_size(1.5);
        assert_eq!((min_w_150, min_h_150), (360, 210));
        assert!(300 < min_w_150 || 200 < min_h_150);

        let target_scale = dpi_to_scale_factor(144, 1.0);
        let adj = compute_zoom_adjusted_rect(
            ZoomWindowKind::Main,
            (1920, 40, 630, 960),
            (1920, 0, 3840, 1040),
            target_scale,
            100,
            false,
            true,
            Default::default(),
        );
        assert_eq!(adj.rect, (1920, 40, 630, 960));
        assert_eq!(adj.next_track.last_ui_zoom, 100);
    }

    #[test]
    fn notification_queue_coalesces_burst_on_single_thread_and_clears_after_ttl() {
        let events: Arc<Mutex<Vec<NotifySinkEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_sink = Arc::clone(&events);
        let q = NotificationQueue::start_with_sink(
            "test-notify-queue",
            Duration::from_millis(40),
            Duration::from_millis(90),
            move |ev| {
                events_sink.lock().unwrap().push(ev);
            },
        );

        let started = Instant::now();
        for i in 0..15 {
            q.enqueue(format!("Title {}", i), format!("Body {}", i));
        }
        // Enqueue must be non-blocking
        assert!(started.elapsed() < Duration::from_millis(30));

        // Wait for coalesced Show + TTL Clear
        std::thread::sleep(Duration::from_millis(260));
        q.close();

        let captured = events.lock().unwrap().clone();
        let show_events: Vec<_> = captured
            .iter()
            .filter_map(|e| match e {
                NotifySinkEvent::Show(n) | NotifySinkEvent::Update(n) => Some(n),
                NotifySinkEvent::Clear => None,
            })
            .collect();
        assert!(
            show_events.len() <= 2,
            "15 burst notifications must coalesce into <= 2 balloon renders, got: {:?}",
            show_events
        );
        let total_merged: usize = show_events.iter().map(|n| n.merged_count).sum();
        assert_eq!(total_merged, 15, "all 15 notifications must be accounted for");
        let last = show_events.last().unwrap();
        assert_eq!(last.title, "Title 14");
        assert_eq!(last.body, "Body 14");
        if last.merged_count > 1 {
            assert!(last.formatted_body().contains("已合并"));
        }
        assert!(
            matches!(captured.last(), Some(NotifySinkEvent::Clear)),
            "balloon must clear after display TTL, got: {:?}",
            captured
        );
    }

    #[test]
    fn popup_dismiss_state_handles_focus_loss_esc_and_outside_click() {
        // Popup opens without stealing focus (initial foreground = 100, popup = 200)
        let mut st = PopupDismissState::new(200, 100);
        assert_eq!(st.evaluate(true, 100, false, false), PopupDismissDecision::KeepOpen);
        // Clicking inside popup gives it focus -> keep open
        assert_eq!(st.evaluate(true, 200, false, false), PopupDismissDecision::KeepOpen);
        // Losing focus to another window -> immediate dismiss
        assert_eq!(st.evaluate(true, 300, false, false), PopupDismissDecision::Dismiss);

        // Foreground switches directly from 100 -> 300 without popup ever gaining focus -> dismiss
        let mut st2 = PopupDismissState::new(200, 100);
        assert_eq!(st2.evaluate(true, 300, false, false), PopupDismissDecision::Dismiss);

        // Escape or outside click dismisses even when foreground unchanged
        let mut st3 = PopupDismissState::new(200, 100);
        assert_eq!(st3.evaluate(true, 100, true, false), PopupDismissDecision::Dismiss);
        assert_eq!(st3.evaluate(true, 100, false, true), PopupDismissDecision::Dismiss);
        assert_eq!(st3.evaluate(false, 100, false, false), PopupDismissDecision::Dismiss);
    }

    #[test]
    fn win_event_watcher_starts_and_stops_cleanly_under_one_second() {
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut watcher = WinEventWatcher::start_foreground_watcher(notify)
            .expect("SetWinEventHook foreground watcher must start on Windows");
        let started = Instant::now();
        watcher.stop();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "WinEventWatcher stop took too long: {:?}",
            started.elapsed()
        );
    }
}
