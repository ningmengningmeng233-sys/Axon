use super::ball_expand::current_ball_size_tier;
use super::sysinfo::{
    min_physical_panel_size, monitor_scale_factor_for_point, monitor_work_area_for_point,
    WinEventWatcher, EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT,
};
use crate::platform::{
    ball_size_dims, compute_zoom_adjusted_rect, normalize_bounds_with_zoom_track,
    set_zoom_track_for, zoom_track_for, ZoomWindowKind,
};
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
    SetForegroundWindow, SetWindowPos, ShowWindow, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE,
    SW_SHOW, SW_SHOWNOACTIVATE,
};

static POPUP_DISMISS_GEN: AtomicU64 = AtomicU64::new(0);

/// Pure state machine for popup dismiss decisions (focus loss, Escape, outside click).
#[derive(Debug, Default)]
pub(crate) struct PopupDismissState {
    popup_hwnd: isize,
    had_focus: bool,
    initial_foreground: isize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupDismissDecision {
    KeepOpen,
    Dismiss,
}

impl PopupDismissState {
    pub(crate) fn new(popup_hwnd: isize, initial_foreground: isize) -> Self {
        Self {
            popup_hwnd,
            had_focus: initial_foreground == popup_hwnd,
            initial_foreground,
        }
    }

    pub(crate) fn evaluate(
        &mut self,
        visible: bool,
        current_foreground: isize,
        esc_pressed: bool,
        mouse_clicked_outside: bool,
    ) -> PopupDismissDecision {
        if !visible || esc_pressed || mouse_clicked_outside {
            return PopupDismissDecision::Dismiss;
        }
        if current_foreground == self.popup_hwnd {
            self.had_focus = true;
            return PopupDismissDecision::KeepOpen;
        }
        if self.had_focus {
            return PopupDismissDecision::Dismiss;
        }
        if current_foreground != 0 && current_foreground != self.initial_foreground {
            return PopupDismissDecision::Dismiss;
        }
        PopupDismissDecision::KeepOpen
    }
}

pub fn hide_popup_window(popup: &tauri::WebviewWindow) {
    POPUP_DISMISS_GEN.fetch_add(1, Ordering::SeqCst);
    if let Ok(hwnd) = popup.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    let _ = popup.hide();
}

pub fn compute_popup_rect_near_ball(
    ball_rect: Option<RECT>,
    anchor: POINT,
    work: RECT,
    scale: f64,
    width_logical: f64,
    height_logical: f64,
    ball_tier: u8,
) -> (i32, i32, i32, i32) {
    let eff_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let pw = (width_logical * eff_scale).round() as i32;
    let ph = (height_logical * eff_scale).round() as i32;
    let gap = (8.0 * eff_scale).round() as i32;
    let (base_c, _, _) = ball_size_dims(ball_tier);
    let (has_ball, br) = match ball_rect {
        Some(r) => (true, r),
        None => (false, RECT::default()),
    };
    let ball_right = if has_ball {
        br.left + (base_c * eff_scale).round() as i32
    } else {
        anchor.x
    };
    let mut x = if anchor.x > (work.left + work.right) / 2 {
        (if has_ball { br.left } else { anchor.x }) - pw - gap
    } else {
        ball_right + gap
    };
    let mut y = if has_ball { br.top } else { anchor.y };
    let margin = (8.0 * eff_scale).round() as i32;
    if x + pw > work.right - margin {
        x = work.right - pw - margin;
    }
    if x < work.left + margin {
        x = work.left + margin;
    }
    if y + ph > work.bottom - margin {
        y = work.bottom - ph - margin;
    }
    if y < work.top + margin {
        y = work.top + margin;
    }
    (x, y, pw, ph)
}

pub fn position_popup_near_ball(
    popup: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    width_logical: f64,
    height_logical: f64,
) {
    let Ok(phwnd) = popup.hwnd() else { return };
    let scale = ball
        .and_then(|b| {
            b.current_monitor()
                .ok()
                .flatten()
                .map(|m| m.scale_factor())
                .or_else(|| b.scale_factor().ok())
        })
        .unwrap_or_else(|| popup.scale_factor().unwrap_or(1.0));
    let (x, y, pw, ph) = unsafe {
        let mut br = RECT::default();
        let has_ball = ball
            .and_then(|b| b.hwnd().ok())
            .map(|h| GetWindowRect(h, &mut br).is_ok())
            .unwrap_or(false);
        let anchor = if has_ball {
            POINT {
                x: (br.left + br.right) / 2,
                y: (br.top + br.bottom) / 2,
            }
        } else {
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            cur
        };
        let work = monitor_work_area_for_point(anchor);
        compute_popup_rect_near_ball(
            has_ball.then_some(br),
            anchor,
            work,
            scale,
            width_logical,
            height_logical,
            current_ball_size_tier(),
        )
    };
    let _ = popup.show();
    let _ = popup.set_always_on_top(true);
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            phwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let _ = SetWindowPos(
            phwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(phwnd, SW_SHOWNOACTIVATE);
    }

    // Event-driven focus-loss / capture-start dismiss + low-overhead fallback ONLY while visible.
    // Zero wakeups once popup is hidden.
    let gen = POPUP_DISMISS_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let popup_watch = popup.clone();
    let _ = std::thread::Builder::new()
        .name("lingo-popup-dismiss".to_string())
        .spawn(move || {
            let Ok(phwnd) = popup_watch.hwnd() else { return };
            // Wait for opening right-click release + window visible settlement
            for _ in 0..25 {
                if POPUP_DISMISS_GEN.load(Ordering::SeqCst) != gen {
                    return;
                }
                let down = unsafe {
                    (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0
                        || (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
                };
                let vis = unsafe { IsWindowVisible(phwnd).as_bool() };
                if !down && vis {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(80));
            if POPUP_DISMISS_GEN.load(Ordering::SeqCst) != gen {
                return;
            }
            unsafe {
                let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_RBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_ESCAPE.0 as i32);
            }

            let initial_fg = unsafe { GetForegroundWindow().0 as isize };
            let mut dismiss_state = PopupDismissState::new(phwnd.0 as isize, initial_fg);
            let wake_signal = Arc::new((Mutex::new(false), Condvar::new()));
            let wake_cb = Arc::clone(&wake_signal);
            let _hook_guard = WinEventWatcher::start(
                "lingo-popup-event",
                vec![
                    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                    (EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_CAPTURESTART),
                ],
                WINEVENT_OUTOFCONTEXT,
                move |_ev, _hwnd, _id_obj, _id_child| {
                    let (lock, cv) = &*wake_cb;
                    if let Ok(mut flag) = lock.lock() {
                        *flag = true;
                        cv.notify_one();
                    }
                },
            )
            .ok();

            let (lock, cv) = &*wake_signal;
            // Relaxed 80ms fallback only while popup is on screen (vs old 15ms tight loop),
            // while foreground / capture changes wake up immediately via WinEvent hook.
            let poll_fallback = Duration::from_millis(80);
            while POPUP_DISMISS_GEN.load(Ordering::SeqCst) == gen {
                {
                    let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                    let (mut g, _) = cv
                        .wait_timeout_while(guard, poll_fallback, |woken| !*woken)
                        .unwrap_or_else(|p| p.into_inner());
                    *g = false;
                }
                if POPUP_DISMISS_GEN.load(Ordering::SeqCst) != gen {
                    break;
                }
                let visible = unsafe { IsWindowVisible(phwnd).as_bool() };
                let fg = unsafe { GetForegroundWindow().0 as isize };
                let esc = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8001) != 0 };
                let btn = unsafe {
                    ((GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8001) != 0)
                        || ((GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8001) != 0)
                };
                let outside_click = if btn {
                    let mut pt = POINT::default();
                    let mut rc = RECT::default();
                    unsafe {
                        GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(phwnd, &mut rc).is_ok()
                            && (pt.x < rc.left
                                || pt.x > rc.right
                                || pt.y < rc.top
                                || pt.y > rc.bottom)
                    }
                } else {
                    false
                };

                if dismiss_state.evaluate(visible, fg, esc, outside_click)
                    == PopupDismissDecision::Dismiss
                {
                    if visible {
                        hide_popup_window(&popup_watch);
                    }
                    break;
                }
            }
        });
}

pub fn is_panel_healthy_state(visible: bool, iconic: bool, width: i32, height: i32) -> bool {
    visible && !iconic && width >= 200 && height >= 120
}

/// Captures a window's current physical `[x, y, w, h]` if visible, not minimized, and not maximized.
pub fn capture_window_bounds(window: &tauri::WebviewWindow) -> Option<[i32; 4]> {
    let hwnd = window.hwnd().ok()?;
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool()
        {
            return None;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let scale = window.scale_factor().unwrap_or(1.0);
        let min_w = (240.0 * scale).round() as i32;
        let min_h = (140.0 * scale).round() as i32;
        if w < min_w || h < min_h {
            return None;
        }
        let raw = [wr.left, wr.top, w, h];
        if ZoomWindowKind::from_label(window.label()) == ZoomWindowKind::Main {
            let track = zoom_track_for("main");
            return Some(normalize_bounds_with_zoom_track(raw, scale, track));
        }
        Some(raw)
    }
}

pub fn apply_zoom_window_layout(window: &tauri::WebviewWindow, ui_zoom: u8, force_apply: bool) {
    let kind = ZoomWindowKind::from_label(window.label());
    if kind.base_dims().is_none() {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return;
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        let track = zoom_track_for(window.label());
        if zoomed {
            let mut next = track;
            next.last_ui_zoom = ui_zoom.clamp(75, 150);
            set_zoom_track_for(window.label(), next);
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let scale = window
            .current_monitor()
            .ok()
            .flatten()
            .map(|m| m.scale_factor())
            .unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
        let cur_rect = (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        let work_rect = (work.left, work.top, work.right, work.bottom);
        let adj = compute_zoom_adjusted_rect(
            kind,
            cur_rect,
            work_rect,
            scale,
            ui_zoom,
            false,
            force_apply,
            track,
        );
        set_zoom_track_for(window.label(), adj.next_track);
        if adj.changed {
            let _ = SetWindowPos(
                hwnd,
                None,
                adj.rect.0,
                adj.rect.1,
                adj.rect.2,
                adj.rect.3,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn center_window_inside_work_area(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let cur_w = (rc.right - rc.left).max(1);
        let cur_h = (rc.bottom - rc.top).max(1);
        let w = cur_w.min(work_w);
        let h = cur_h.min(work_h);
        let x = work.left + (work_w - w) / 2;
        let y = work.top + (work_h - h) / 2;
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        if w == cur_w && h == cur_h {
            flags |= SWP_NOSIZE;
        }
        let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
    }
}

pub fn clamp_window_inside_work_area(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else { return };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || IsZoomed(hwnd).as_bool()
        {
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let cur_w = (rc.right - rc.left).max(1);
        let cur_h = (rc.bottom - rc.top).max(1);
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let nw = cur_w.min(work_w);
        let nh = cur_h.min(work_h);
        let max_x = (work.right - nw).max(work.left);
        let max_y = (work.bottom - nh).max(work.top);
        let nx = rc.left.clamp(work.left, max_x);
        let ny = rc.top.clamp(work.top, max_y);
        if nx != rc.left || ny != rc.top || nw != cur_w || nh != cur_h {
            let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
            if nw == cur_w && nh == cur_h {
                flags |= SWP_NOSIZE;
            }
            let _ = SetWindowPos(hwnd, None, nx, ny, nw, nh, flags);
        }
    }
}

pub fn is_panel_foreground_and_healthy(panel: &tauri::WebviewWindow) -> bool {
    let Ok(hwnd) = panel.hwnd() else {
        return false;
    };
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let iconic = IsIconic(hwnd).as_bool();
        let mut pr = RECT::default();
        if GetWindowRect(hwnd, &mut pr).is_err() {
            return false;
        }
        is_panel_healthy_state(visible, iconic, pr.right - pr.left, pr.bottom - pr.top)
    }
}

pub fn position_panel_near_ball(ball: &tauri::WebviewWindow, panel: &tauri::WebviewWindow) {
    let (Ok(ball_hwnd), Ok(panel_hwnd)) = (ball.hwnd(), panel.hwnd()) else {
        return;
    };
    unsafe {
        let mut br = RECT::default();
        let mut pr = RECT::default();
        if GetWindowRect(ball_hwnd, &mut br).is_err() || GetWindowRect(panel_hwnd, &mut pr).is_err()
        {
            return;
        }
        let scale = panel.scale_factor().unwrap_or(1.0);
        let min_w = (240.0 * scale).round() as i32;
        let min_h = (140.0 * scale).round() as i32;
        let def_w = (360.0 * scale).round() as i32;
        let def_h = (616.0 * scale).round() as i32;
        let cur_w = pr.right - pr.left;
        let cur_h = pr.bottom - pr.top;
        let needs_heal = cur_w < min_w || cur_h < min_h;
        let raw_pw = if needs_heal { def_w } else { cur_w };
        let raw_ph = if needs_heal { def_h } else { cur_h };
        let center = POINT {
            x: (br.left + br.right) / 2,
            y: (br.top + br.bottom) / 2,
        };
        let work = monitor_work_area_for_point(center);
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let pw = raw_pw.clamp(min_w.min(work_w), work_w);
        let ph = raw_ph.clamp(min_h.min(work_h), work_h);
        let gap = 12;

        let x = if br.left - gap - pw >= work.left {
            br.left - gap - pw
        } else if br.right + gap + pw <= work.right {
            br.right + gap
        } else {
            (work.right - pw - 16).max(work.left)
        };
        let margin_y = ((work_h - ph) / 2).clamp(0, 8);
        let y = (br.bottom - ph).clamp(
            work.top + margin_y,
            (work.bottom - ph - margin_y).max(work.top + margin_y),
        );

        let flags = if pw != cur_w || ph != cur_h {
            SWP_NOZORDER
        } else {
            SWP_NOSIZE | SWP_NOZORDER
        };
        let _ = SetWindowPos(panel_hwnd, None, x, y, pw, ph, flags);
    }
}

pub fn present_panel_window(panel: &tauri::WebviewWindow, ball: Option<&tauri::WebviewWindow>) {
    present_panel_window_with_behavior(panel, ball, crate::config::WindowBehavior::Normal, None, 100);
}

pub fn present_panel_window_with_behavior(
    panel: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    behavior: crate::config::WindowBehavior,
    saved_bounds: Option<[i32; 4]>,
    ui_zoom: u8,
) {
    let Ok(hwnd) = panel.hwnd() else {
        return;
    };
    let zoom_clamped = ui_zoom.clamp(75, 150);
    let mut restored_saved = false;
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        if zoomed {
            restored_saved = true;
        } else {
            let fallback_scale = panel.scale_factor().unwrap_or(1.0);

            if let Some([sx, sy, sw, sh]) = saved_bounds {
                let target_pt = POINT {
                    x: sx + sw / 2,
                    y: sy + sh / 2,
                };
                let target_scale = monitor_scale_factor_for_point(target_pt, fallback_scale);
                let (min_w, min_h) = min_physical_panel_size(target_scale);
                if sw >= min_w && sh >= min_h {
                    let work = monitor_work_area_for_point(target_pt);
                    let work_w = (work.right - work.left).max(1);
                    let work_h = (work.bottom - work.top).max(1);
                    let track = zoom_track_for("main");
                    let log_w = ((sw as f64) / target_scale).round() as i32;
                    let log_h = ((sh as f64) / target_scale).round() as i32;
                    let matches_pre = (track.pre_zoom_w.is_some() || track.pre_zoom_h.is_some())
                        && track
                            .pre_zoom_w
                            .map(|pw| (log_w - pw).abs() <= 2)
                            .unwrap_or(true)
                        && track
                            .pre_zoom_h
                            .map(|ph| (log_h - ph).abs() <= 2)
                            .unwrap_or(true);
                    let force_zoom = track.last_ui_zoom != zoom_clamped || matches_pre;

                    let (cx, cy, cw, ch) = if force_zoom {
                        let adj = compute_zoom_adjusted_rect(
                            ZoomWindowKind::Main,
                            (sx, sy, sw, sh),
                            (work.left, work.top, work.right, work.bottom),
                            target_scale,
                            zoom_clamped,
                            false,
                            true,
                            track,
                        );
                        set_zoom_track_for("main", adj.next_track);
                        adj.rect
                    } else {
                        let max_w = work_w.max(min_w.min(work_w));
                        let max_h = work_h.max(min_h.min(work_h));
                        let cw = sw.clamp(min_w.min(work_w), max_w);
                        let ch = sh.clamp(min_h.min(work_h), max_h);
                        let cx = sx.clamp(work.left, (work.right - cw).max(work.left));
                        let cy = sy.clamp(work.top, (work.bottom - ch).max(work.top));
                        (cx, cy, cw, ch)
                    };
                    let _ = SetWindowPos(hwnd, None, cx, cy, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
                    restored_saved = true;
                }
            }

            if !restored_saved {
                apply_zoom_window_layout(panel, zoom_clamped, true);
                let mut pr = RECT::default();
                if GetWindowRect(hwnd, &mut pr).is_ok() {
                    let cur_w = pr.right - pr.left;
                    let cur_h = pr.bottom - pr.top;
                    let cur_pt = POINT {
                        x: (pr.left + pr.right) / 2,
                        y: (pr.top + pr.bottom) / 2,
                    };
                    let scale = monitor_scale_factor_for_point(cur_pt, fallback_scale);
                    let (min_w, min_h) = min_physical_panel_size(scale);
                    let work = monitor_work_area_for_point(cur_pt);
                    let work_w = (work.right - work.left).max(1);
                    let work_h = (work.bottom - work.top).max(1);
                    if cur_w < min_w || cur_h < min_h || cur_w > work_w || cur_h > work_h {
                        let (def_w_log, def_h_log) =
                            crate::platform::comfortable_logical_size_for_zoom(
                                360,
                                616,
                                zoom_clamped,
                            );
                        let target_w = ((def_w_log as f64) * scale).round() as i32;
                        let target_h = ((def_h_log as f64) * scale).round() as i32;
                        let cw = target_w.clamp(min_w.min(work_w), work_w);
                        let ch = target_h.clamp(min_h.min(work_h), work_h);
                        let cx = pr.left.clamp(work.left, (work.right - cw).max(work.left));
                        let cy = pr.top.clamp(work.top, (work.bottom - ch).max(work.top));
                        let _ =
                            SetWindowPos(hwnd, None, cx, cy, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }
        }
    }
    if !restored_saved {
        if let Some(b) = ball {
            if b.is_visible().unwrap_or(false) {
                position_panel_near_ball(b, panel);
            }
        }
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        match behavior {
            crate::config::WindowBehavior::Topmost => {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(hwnd);
            }
            crate::config::WindowBehavior::Desktop => {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
                );
            }
            crate::config::WindowBehavior::Normal => {
                // Pulse Z-order so a WS_EX_NOACTIVATE floating ball click ALWAYS brings the panel
                // cleanly above Chrome / WeChat / IDEs without leaving it permanently always-on-top.
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}
