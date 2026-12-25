use super::drag::is_hardware_drag_active;
use super::sysinfo::monitor_work_area_for_point;
use crate::platform::{
    ball_size_dims, ball_size_tier_from_str, compute_ball_expand_geometry_for_tier,
    BallExpandGeometry,
};
use std::mem::size_of;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
};

#[derive(Clone, Copy, Default)]
struct BallExpandState {
    expanded: bool,
    shifted_left_by: i32,
}

static BALL_EXPAND_STATE: OnceLock<Mutex<BallExpandState>> = OnceLock::new();
static BALL_SIZE_TIER: AtomicU8 = AtomicU8::new(1); // 0=sm, 1=md, 2=lg

fn ball_expand_state_slot() -> &'static Mutex<BallExpandState> {
    BALL_EXPAND_STATE.get_or_init(|| Mutex::new(BallExpandState::default()))
}

pub(super) fn current_ball_size_tier() -> u8 {
    BALL_SIZE_TIER.load(Ordering::Relaxed)
}

pub(super) fn sync_expanded_shift_after_drag(
    final_x: i32,
    w: i32,
    h: i32,
    work: RECT,
    snap_margin: i32,
) {
    let mut st = ball_expand_state_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if st.expanded {
        let center_x = final_x + w / 2;
        let work_center_x = (work.left + work.right) / 2;
        let right_docked =
            center_x >= work_center_x || (work.right - (final_x + w)) <= snap_margin;
        st.shifted_left_by = if right_docked { (w - h).max(0) } else { 0 };
    }
}

pub fn compute_ball_expand_geometry(
    cur_rect: (i32, i32, i32, i32),
    work: (i32, i32, i32, i32),
    scale: f64,
    expanded: bool,
    currently_expanded: bool,
    prev_shifted_left: i32,
) -> BallExpandGeometry {
    compute_ball_expand_geometry_for_tier(
        cur_rect,
        work,
        scale,
        expanded,
        currently_expanded,
        prev_shifted_left,
        BALL_SIZE_TIER.load(Ordering::Relaxed),
    )
}

/// Expands or collapses the floating ball physically (PITFALLS #1: never apply full-window acrylic
/// to ball/edge-dock; physically resize & shift window bounds instead).
pub fn set_ball_expanded(window: &tauri::WebviewWindow, expanded: bool) {
    if is_hardware_drag_active() {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let work = monitor_work_area_for_point(POINT {
            x: (wr.left + wr.right) / 2,
            y: (wr.top + wr.bottom) / 2,
        });
        let geom = {
            let mut st = ball_expand_state_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let g = compute_ball_expand_geometry(
                (wr.left, wr.top, wr.right, wr.bottom),
                (work.left, work.top, work.right, work.bottom),
                scale,
                expanded,
                st.expanded,
                st.shifted_left_by,
            );
            st.expanded = g.next_expanded;
            st.shifted_left_by = g.next_shifted_left;
            g
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            geom.x,
            geom.y,
            geom.width,
            geom.height,
            SWP_NOACTIVATE,
        );
    }
}

pub fn set_ball_size_tier(window: &tauri::WebviewWindow, size: &str) {
    let tier = ball_size_tier_from_str(size);
    BALL_SIZE_TIER.store(tier, Ordering::SeqCst);
    if is_hardware_drag_active() {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    let eff_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let (base_c, base_e, base_h) = ball_size_dims(tier);
    let collapsed_w = (base_c * eff_scale).round() as i32;
    let expanded_w = (base_e * eff_scale).round() as i32;
    let h = (base_h * eff_scale).round() as i32;
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let cx = (wr.left + wr.right) / 2;
        let cy = (wr.top + wr.bottom) / 2;
        let work = monitor_work_area_for_point(POINT { x: cx, y: cy });
        let work_cx = (work.left + work.right) / 2;
        let right_docked = cx >= work_cx;
        let (target_x, target_y, target_w) = {
            let mut st = ball_expand_state_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tw = if st.expanded {
                expanded_w
            } else {
                collapsed_w
            };
            let tx = if right_docked {
                (wr.right - tw).clamp(work.left, (work.right - tw).max(work.left))
            } else {
                wr.left.clamp(work.left, (work.right - tw).max(work.left))
            };
            let ty = (cy - h / 2).clamp(work.top, (work.bottom - h).max(work.top));
            if st.expanded {
                st.shifted_left_by = if right_docked {
                    (expanded_w - collapsed_w).max(0)
                } else {
                    0
                };
            }
            (tx, ty, tw)
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            target_x,
            target_y,
            target_w,
            h,
            SWP_NOACTIVATE,
        );
    }
}

pub fn adjust_pos_for_collapsed_save(x: i32) -> i32 {
    let st = ball_expand_state_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if st.expanded {
        x + st.shifted_left_by
    } else {
        x
    }
}

pub fn compute_edge_dock_xy(work: RECT, w: i32, h: i32, side: &str) -> (i32, i32) {
    let x = if side.eq_ignore_ascii_case("left") {
        work.left
    } else {
        (work.right - w).max(work.left)
    };
    let y = work.top + ((work.bottom - work.top - h).max(0) / 2);
    (x, y)
}

/// Positions the optional Edge Dock window flush against the left or right edge of its
/// current monitor, preserving its current physical size.
pub fn position_edge_dock_window(window: &tauri::WebviewWindow, side: &str) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window
        .current_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
    unsafe {
        let mut wr = RECT::default();
        let (w, h) = if GetWindowRect(hwnd, &mut wr).is_ok() {
            let cur_w = wr.right - wr.left;
            let cur_h = wr.bottom - wr.top;
            if cur_w >= 20 && cur_h >= 80 {
                (cur_w, cur_h)
            } else {
                (
                    (32.0 * scale).round() as i32,
                    (224.0 * scale).round() as i32,
                )
            }
        } else {
            (
                (32.0 * scale).round() as i32,
                (224.0 * scale).round() as i32,
            )
        };
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let (x, y) = compute_edge_dock_xy(mi.rcWork, w, h, side);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE,
        );
    }
}

/// Returns the Chebyshev distance in physical pixels from the current cursor to the ball rect
/// (`0` if inside), or `None` if the ball window is hidden or unavailable.
pub(crate) fn ball_cursor_distance_px(ball: &tauri::WebviewWindow) -> Option<i32> {
    let hwnd = ball.hwnd().ok()?;
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        let mut pt = POINT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() || GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let dx = if pt.x < rc.left {
            rc.left - pt.x
        } else if pt.x > rc.right {
            pt.x - rc.right
        } else {
            0
        };
        let dy = if pt.y < rc.top {
            rc.top - pt.y
        } else if pt.y > rc.bottom {
            pt.y - rc.bottom
        } else {
            0
        };
        Some(dx.max(dy))
    }
}

/// Zero-effort smart auto-dodge check for the floating orb:
/// - Holding `Alt` near/over the orb -> click-through so you can click buttons underneath.
/// - Dragging mouse from outside the orb across it (selecting text / scrolling) -> click-through.
pub fn should_auto_avoid_ball(
    ball: &tauri::WebviewWindow,
    drag_started_outside: &mut bool,
) -> bool {
    let Ok(hwnd) = ball.hwnd() else { return false };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            *drag_started_outside = false;
            return false;
        }
        let mut rc = RECT::default();
        let mut pt = POINT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() || GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let inside_ball =
            pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
        let near_ball = |pad: i32| {
            pt.x >= rc.left - pad
                && pt.x <= rc.right + pad
                && pt.y >= rc.top - pad
                && pt.y <= rc.bottom + pad
        };

        let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
        if ldown {
            if !*drag_started_outside && !inside_ball {
                *drag_started_outside = true;
            }
        } else {
            *drag_started_outside = false;
        }

        let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
        if alt_down && near_ball(48) {
            return true;
        }
        if *drag_started_outside && ldown && near_ball(24) {
            return true;
        }
        false
    }
}

/// Automatically nudges the floating orb out of the active window's top-right
/// minimize/maximize/close (`- [] X`) caption button area, and gently glides it back
/// once the foreground window moves away or switches.
pub fn auto_dodge_caption_buttons(
    ball: &tauri::WebviewWindow,
    dodged_from: &mut Option<(i32, i32)>,
) {
    let Ok(bhwnd) = ball.hwnd() else { return };
    let scale = ball.scale_factor().unwrap_or(1.0);
    unsafe {
        if !IsWindowVisible(bhwnd).as_bool() {
            return;
        }
        let mut br = RECT::default();
        if GetWindowRect(bhwnd, &mut br).is_err() {
            return;
        }
        let bw = (br.right - br.left).max(1);
        let bh = (br.bottom - br.top).max(1);

        // Never fight the user while they are holding/dragging the orb
        let mut cur = POINT::default();
        let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
        if ldown
            && GetCursorPos(&mut cur).is_ok()
            && cur.x >= br.left - 12
            && cur.x <= br.right + 12
            && cur.y >= br.top - 12
            && cur.y <= br.bottom + 12
        {
            *dodged_from = None;
            return;
        }

        let fg = GetForegroundWindow();
        let mut fg_danger: Option<(RECT, i32)> = None;
        if !fg.0.is_null() && IsWindowVisible(fg).as_bool() && !IsIconic(fg).as_bool() {
            let mut fg_pid: u32 = 0;
            let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            if fg_pid != 0 && fg_pid != GetCurrentProcessId() {
                let mut cls = [0u16; 64];
                let clen = GetClassNameW(fg, &mut cls);
                let cname = if clen > 0 {
                    String::from_utf16_lossy(&cls[..clen as usize])
                } else {
                    String::new()
                };
                if !matches!(
                    cname.as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                ) {
                    let mut fr = RECT::default();
                    let ok_dwm = DwmGetWindowAttribute(
                        fg,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        (&mut fr as *mut RECT).cast(),
                        size_of::<RECT>() as u32,
                    )
                    .is_ok();
                    if ok_dwm || GetWindowRect(fg, &mut fr).is_ok() {
                        if fr.right - fr.left >= (240.0 * scale) as i32
                            && fr.bottom - fr.top >= (100.0 * scale) as i32
                        {
                            let danger = RECT {
                                left: fr.right - (176.0 * scale).round() as i32,
                                top: fr.top - 4,
                                right: fr.right + 4,
                                bottom: fr.top + (48.0 * scale).round() as i32,
                            };
                            fg_danger = Some((danger, fr.top));
                        }
                    }
                }
            }
        }

        let overlaps = |a: RECT, b: RECT| {
            a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
        };

        if let Some((danger, fg_top)) = fg_danger {
            if overlaps(br, danger) {
                if dodged_from.is_none() {
                    *dodged_from = Some((br.left, br.top));
                }
                let work = monitor_work_area_for_point(POINT {
                    x: (br.left + br.right) / 2,
                    y: (br.top + br.bottom) / 2,
                });
                let min_y = work.top + 4;
                let max_y = (work.bottom - bh - 8).max(min_y);
                let safe_y = (fg_top + (56.0 * scale).round() as i32).clamp(min_y, max_y);
                let _ = SetWindowPos(
                    bhwnd,
                    Some(HWND_TOPMOST),
                    br.left,
                    safe_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
                return;
            }
        }

        if let Some((hx, hy)) = *dodged_from {
            let home_rc = RECT {
                left: hx,
                top: hy,
                right: hx + bw,
                bottom: hy + bh,
            };
            let still_blocked = fg_danger.map(|(d, _)| overlaps(home_rc, d)).unwrap_or(false);
            if !still_blocked {
                *dodged_from = None;
                let _ = SetWindowPos(
                    bhwnd,
                    Some(HWND_TOPMOST),
                    hx,
                    hy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}
