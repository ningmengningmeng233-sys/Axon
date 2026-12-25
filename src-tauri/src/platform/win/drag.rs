use super::ball_expand::sync_expanded_shift_after_drag;
use super::sysinfo::monitor_work_area_for_point;
use crate::AppError;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, GetWindowRect, SetWindowPos, HWND_TOPMOST, SM_SWAPBUTTON,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
};

#[derive(Clone, Copy)]
struct DragAnchor {
    win_x0: i32,
    win_y0: i32,
    cur_x0: Option<i32>,
    cur_y0: Option<i32>,
    win_w: i32,
    win_h: i32,
}

static DRAG_ANCHOR: OnceLock<Mutex<Option<DragAnchor>>> = OnceLock::new();
static HARDWARE_DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);

fn drag_anchor_slot() -> &'static Mutex<Option<DragAnchor>> {
    DRAG_ANCHOR.get_or_init(|| Mutex::new(None))
}

pub(super) fn is_hardware_drag_active() -> bool {
    HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst)
}

fn primary_mouse_button_down() -> bool {
    unsafe {
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON.0 as i32
        } else {
            VK_LBUTTON.0 as i32
        };
        (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
}

pub fn default_ball_position(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    let hwnd = window.hwnd().ok()?;
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = (wr.right - wr.left).max(72);
        let h = (wr.bottom - wr.top).max(72);
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return None;
        }
        // Offset cleanly from bottom-right corner so v2 never overlaps v1 ball
        let x = (mi.rcWork.right - w - 108).max(mi.rcWork.left + 8);
        let y = (mi.rcWork.bottom - h - 180).max(mi.rcWork.top + 8);
        Some((x, y))
    }
}

pub fn set_window_pos_physical(window: &tauri::WebviewWindow, x: i32, y: i32) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        let mut wr = RECT::default();
        let (w, h) = if GetWindowRect(hwnd, &mut wr).is_ok() {
            ((wr.right - wr.left).max(40), (wr.bottom - wr.top).max(40))
        } else {
            (72, 72)
        };
        let work = monitor_work_area_for_point(POINT {
            x: x + w / 2,
            y: y + h / 2,
        });
        let cx = x.clamp(work.left, (work.right - w).max(work.left));
        let cy = y.clamp(work.top, (work.bottom - h).max(work.top));
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            cx,
            cy,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn snap_and_apply_window_rect(hwnd: HWND) -> Option<(i32, i32)> {
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = (wr.right - wr.left).max(40);
        let h = (wr.bottom - wr.top).max(40);
        let work = monitor_work_area_for_point(POINT {
            x: wr.left + w / 2,
            y: wr.top + h / 2,
        });
        let snap_margin = 26;
        let rest_pad = 8;
        let mut final_x = wr.left.clamp(work.left, (work.right - w).max(work.left));
        let final_y = wr.top.clamp(work.top, (work.bottom - h).max(work.top));
        if (final_x - work.left) <= snap_margin {
            final_x = work.left + rest_pad;
        } else if (work.right - (final_x + w)) <= snap_margin {
            final_x = (work.right - w - rest_pad).max(work.left);
        }
        if final_x != wr.left || final_y != wr.top {
            // Silky DWM-VSync cubic ease-out magnetic glide (~115ms) instead of abrupt snap jump
            let start_x = wr.left;
            let start_y = wr.top;
            let glide_start = std::time::Instant::now();
            let glide_dur = Duration::from_millis(115);
            loop {
                let elapsed = glide_start.elapsed();
                let t = (elapsed.as_secs_f32() / glide_dur.as_secs_f32()).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                let gx = start_x + ((final_x - start_x) as f32 * ease).round() as i32;
                let gy = start_y + ((final_y - start_y) as f32 * ease).round() as i32;
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    gx,
                    gy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
                if t >= 1.0 {
                    break;
                }
                if DwmFlush().is_err() {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        }
        sync_expanded_shift_after_drag(final_x, w, h, work, snap_margin);
        Some((final_x, final_y))
    }
}

pub fn begin_ball_drag(
    window: &tauri::WebviewWindow,
    on_hardware_finish: Box<dyn FnOnce(bool, Option<(i32, i32)>) + Send>,
) -> Result<bool, AppError> {
    let hwnd = window
        .hwnd()
        .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;

    let (wr, cursor_opt) = unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return Err(AppError::Platform("failed to query ball rect".into()));
        }
        let mut pt = POINT::default();
        let cur = if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        };
        (wr, cur)
    };

    let anchor = DragAnchor {
        win_x0: wr.left,
        win_y0: wr.top,
        cur_x0: cursor_opt.map(|c| c.0),
        cur_y0: cursor_opt.map(|c| c.1),
        win_w: (wr.right - wr.left).max(40),
        win_h: (wr.bottom - wr.top).max(40),
    };
    *drag_anchor_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(anchor);

    // On a real interactive Windows desktop (cursor readable + physical button held),
    // run a DWM-VSync OS-level cursor tracker so WS_EX_NOACTIVATE can NEVER drop mouse capture
    // when the cursor moves rapidly outside the ball bounds.
    if let (Some((cx0, cy0)), true) = (cursor_opt, primary_mouse_button_down()) {
        if HARDWARE_DRAG_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let hwnd_raw = hwnd.0 as isize;
            let spawn_res = std::thread::Builder::new()
                .name("lingoball-hw-drag".to_string())
                .spawn(move || {
                    struct HardwareDragGuard;
                    impl Drop for HardwareDragGuard {
                        fn drop(&mut self) {
                            *drag_anchor_slot()
                                .lock()
                                .unwrap_or_else(|p| p.into_inner()) = None;
                            HARDWARE_DRAG_ACTIVE.store(false, Ordering::SeqCst);
                        }
                    }
                    let _guard = HardwareDragGuard;

                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    let mut dragged = false;
                    let mut last_x = anchor.win_x0;
                    let mut last_y = anchor.win_y0;
                    let started = std::time::Instant::now();

                    while primary_mouse_button_down() && started.elapsed() < Duration::from_secs(30)
                    {
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            let dx = pt.x - cx0;
                            let dy = pt.y - cy0;
                            if !dragged && (dx * dx + dy * dy) > 25 {
                                dragged = true;
                            }
                            if dragged {
                                let work = monitor_work_area_for_point(pt);
                                let nx = (anchor.win_x0 + dx)
                                    .clamp(work.left, (work.right - anchor.win_w).max(work.left));
                                let ny = (anchor.win_y0 + dy)
                                    .clamp(work.top, (work.bottom - anchor.win_h).max(work.top));
                                if nx != last_x || ny != last_y {
                                    last_x = nx;
                                    last_y = ny;
                                    unsafe {
                                        let _ = SetWindowPos(
                                            hwnd,
                                            None,
                                            nx,
                                            ny,
                                            0,
                                            0,
                                            SWP_NOSIZE
                                                | SWP_NOACTIVATE
                                                | SWP_NOZORDER
                                                | SWP_ASYNCWINDOWPOS,
                                        );
                                    }
                                }
                            }
                        }
                        if unsafe { DwmFlush() }.is_err() {
                            std::thread::sleep(Duration::from_millis(4));
                        }
                    }

                    let final_pos = if dragged {
                        snap_and_apply_window_rect(hwnd)
                    } else {
                        None
                    };
                    drop(_guard);
                    on_hardware_finish(dragged, final_pos);
                });
            if spawn_res.is_err() {
                *drag_anchor_slot()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = None;
                HARDWARE_DRAG_ACTIVE.store(false, Ordering::SeqCst);
                return Ok(false);
            }
            return Ok(true);
        }
    }

    Ok(false)
}

pub fn update_ball_drag(window: &tauri::WebviewWindow, dx: i32, dy: i32) -> Result<(), AppError> {
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return Ok(());
    }
    let anchor = match *drag_anchor_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
    {
        Some(a) => a,
        None => {
            let hwnd = window
                .hwnd()
                .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
            let wr = unsafe {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_err() {
                    return Ok(());
                }
                r
            };
            let a = DragAnchor {
                win_x0: wr.left,
                win_y0: wr.top,
                cur_x0: None,
                cur_y0: None,
                win_w: (wr.right - wr.left).max(40),
                win_h: (wr.bottom - wr.top).max(40),
            };
            *drag_anchor_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some(a);
            a
        }
    };
    let hwnd = window
        .hwnd()
        .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
    unsafe {
        let (eff_dx, eff_dy, ref_pt) =
            if let (Some(cx0), Some(cy0)) = (anchor.cur_x0, anchor.cur_y0) {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    (pt.x - cx0, pt.y - cy0, pt)
                } else {
                    (
                        dx,
                        dy,
                        POINT {
                            x: anchor.win_x0 + dx + anchor.win_w / 2,
                            y: anchor.win_y0 + dy + anchor.win_h / 2,
                        },
                    )
                }
            } else {
                (
                    dx,
                    dy,
                    POINT {
                        x: anchor.win_x0 + dx + anchor.win_w / 2,
                        y: anchor.win_y0 + dy + anchor.win_h / 2,
                    },
                )
            };
        let work = monitor_work_area_for_point(ref_pt);
        let nx = (anchor.win_x0 + eff_dx)
            .clamp(work.left, (work.right - anchor.win_w).max(work.left));
        let ny = (anchor.win_y0 + eff_dy)
            .clamp(work.top, (work.bottom - anchor.win_h).max(work.top));
        let _ = SetWindowPos(
            hwnd,
            None,
            nx,
            ny,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    Ok(())
}

pub fn end_ball_drag(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return None;
    }
    *drag_anchor_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = None;
    let hwnd = window.hwnd().ok()?;
    snap_and_apply_window_rect(hwnd)
}
