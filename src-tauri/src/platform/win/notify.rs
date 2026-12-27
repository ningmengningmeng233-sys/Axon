use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetSystemMetrics, LoadImageW, MessageBoxW, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, LR_SHARED, MB_ICONERROR, MB_OK, SM_CXSMICON, SM_CYSMICON, WINDOW_EX_STYLE,
    WS_OVERLAPPED,
};

pub fn show_fatal_error(title: &str, msg: &str) {
    let title_u16: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let msg_u16: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(msg_u16.as_ptr()),
            PCWSTR(title_u16.as_ptr()),
            MB_ICONERROR | MB_OK,
        );
    }
}

fn fill_utf16_buf(dst: &mut [u16], src: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max_units = dst.len() - 1;
    for (i, unit) in src.encode_utf16().take(max_units).enumerate() {
        dst[i] = unit;
    }
}

/// Coalesced notification payload ready for delivery to the OS tray balloon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoalescedNotification {
    pub title: String,
    pub body: String,
    pub merged_count: usize,
}

impl CoalescedNotification {
    pub(crate) fn formatted_body(&self) -> String {
        crate::i18n::format_merged_notification(&self.body, self.merged_count)
    }

    #[cfg(test)]
    pub(crate) fn formatted_body_for(&self, locale: crate::i18n::UiLocale) -> String {
        crate::i18n::format_merged_notification_for(locale, &self.body, self.merged_count)
    }
}

#[derive(Default)]
struct NotifyQueueState {
    pending: Option<CoalescedNotification>,
    closed: bool,
}

/// Single-thread coalescing notification queue:
/// - `enqueue` is O(1) and non-blocking; burst notifications collapse into a single slot.
/// - A single worker thread drains the slot, coalesces rapid follow-ups within `coalesce_window`,
///   and holds the active tray balloon for `display_duration` before tearing it down.
pub(crate) struct NotificationQueue {
    inner: Arc<(Mutex<NotifyQueueState>, Condvar)>,
}

impl NotificationQueue {
    #[cfg(test)]
    pub(crate) fn start_with_sink<F>(
        thread_name: &str,
        coalesce_window: Duration,
        display_duration: Duration,
        sink: F,
    ) -> Self
    where
        F: FnMut(NotifySinkEvent) + Send + 'static,
    {
        Self::start_with_factory(thread_name, coalesce_window, display_duration, move || sink)
    }

    pub(crate) fn start_with_factory<Make, F>(
        thread_name: &str,
        coalesce_window: Duration,
        display_duration: Duration,
        make_sink: Make,
    ) -> Self
    where
        Make: FnOnce() -> F + Send + 'static,
        F: FnMut(NotifySinkEvent) + 'static,
    {
        let inner = Arc::new((Mutex::new(NotifyQueueState::default()), Condvar::new()));
        let worker_inner = Arc::clone(&inner);
        let _ = std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let mut sink = make_sink();
                let (lock, cvar) = &*worker_inner;
                loop {
                    // Wait indefinitely while idle (0 wakeups).
                    let first = {
                        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                        while guard.pending.is_none() && !guard.closed {
                            guard = cvar.wait(guard).unwrap_or_else(|p| p.into_inner());
                        }
                        if guard.closed && guard.pending.is_none() {
                            break;
                        }
                        guard.pending.take()
                    };
                    let Some(mut current) = first else {
                        continue;
                    };

                    // Short debounce window to fold a simultaneous burst into the very first balloon.
                    if !coalesce_window.is_zero() {
                        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                        let (mut g, _) = cvar
                            .wait_timeout_while(guard, coalesce_window, |st| !st.closed)
                            .unwrap_or_else(|p| p.into_inner());
                        if let Some(extra) = g.pending.take() {
                            current = merge_pending(current, extra);
                        }
                        guard = g;
                        drop(guard);
                    }

                    sink(NotifySinkEvent::Show(current));

                    // Keep balloon alive for `display_duration`, updating in-place if new items arrive.
                    loop {
                        let next_item = {
                            let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                            let (mut g, _) = cvar
                                .wait_timeout_while(guard, display_duration, |st| {
                                    st.pending.is_none() && !st.closed
                                })
                                .unwrap_or_else(|p| p.into_inner());
                            if g.closed && g.pending.is_none() {
                                sink(NotifySinkEvent::Clear);
                                return;
                            }
                            g.pending.take()
                        };
                        let Some(mut update) = next_item else {
                            // Timed out cleanly with no new notifications -> tear down balloon.
                            sink(NotifySinkEvent::Clear);
                            break;
                        };
                        if !coalesce_window.is_zero() {
                            let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                            let (mut g, _) = cvar
                                .wait_timeout_while(guard, coalesce_window, |st| !st.closed)
                                .unwrap_or_else(|p| p.into_inner());
                            if let Some(extra) = g.pending.take() {
                                update = merge_pending(update, extra);
                            }
                        }
                        sink(NotifySinkEvent::Update(update));
                    }
                }
            });
        Self { inner }
    }

    pub(crate) fn enqueue(&self, title: String, body: String) {
        let (lock, cvar) = &*self.inner;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return;
        }
        let incoming = CoalescedNotification {
            title,
            body,
            merged_count: 1,
        };
        guard.pending = Some(match guard.pending.take() {
            Some(prev) => merge_pending(prev, incoming),
            None => incoming,
        });
        cvar.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn close(&self) {
        let (lock, cvar) = &*self.inner;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        cvar.notify_all();
    }
}

fn merge_pending(prev: CoalescedNotification, next: CoalescedNotification) -> CoalescedNotification {
    CoalescedNotification {
        title: next.title,
        body: next.body,
        merged_count: prev.merged_count.saturating_add(next.merged_count),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotifySinkEvent {
    Show(CoalescedNotification),
    Update(CoalescedNotification),
    Clear,
}

struct WinBalloonSession {
    hwnd: windows::Win32::Foundation::HWND,
    nid: NOTIFYICONDATAW,
    added: bool,
}

impl WinBalloonSession {
    unsafe fn create() -> Option<Self> {
        let hmod = GetModuleHandleW(None).ok()?;
        let hinst = HINSTANCE(hmod.0);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("AxonNotify"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()?;
        let res_id = PCWSTR(32512usize as *const u16);
        let small_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let small_h = GetSystemMetrics(SM_CYSMICON).max(16);
        let hicon = LoadImageW(
            Some(hinst),
            res_id,
            IMAGE_ICON,
            small_w,
            small_h,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .ok()
        .filter(|h| !h.is_invalid())
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 0x4C48_544E,
            uFlags: if hicon.0.is_null() {
                NIF_INFO
            } else {
                NIF_INFO | NIF_ICON
            },
            hIcon: hicon,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        Some(Self {
            hwnd,
            nid,
            added: false,
        })
    }

    unsafe fn apply(&mut self, item: &CoalescedNotification) {
        let body = item.formatted_body();
        fill_utf16_buf(&mut self.nid.szInfoTitle, &item.title);
        fill_utf16_buf(&mut self.nid.szInfo, &body);
        if !self.added {
            if Shell_NotifyIconW(NIM_ADD, &self.nid).as_bool() {
                self.added = true;
                let _ = Shell_NotifyIconW(NIM_MODIFY, &self.nid);
            }
        } else {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &self.nid);
        }
    }

    unsafe fn destroy(mut self) {
        if self.added {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.nid);
            self.added = false;
        }
        let _ = DestroyWindow(self.hwnd);
    }
}

static NOTIFY_QUEUE: OnceLock<NotificationQueue> = OnceLock::new();

fn notify_queue() -> &'static NotificationQueue {
    NOTIFY_QUEUE.get_or_init(|| {
        NotificationQueue::start_with_factory(
            "axon-win-notify-queue",
            Duration::from_millis(120),
            Duration::from_secs(6),
            || {
                let mut active_session: Option<WinBalloonSession> = None;
                move |evt| unsafe {
                    match evt {
                        NotifySinkEvent::Show(item) | NotifySinkEvent::Update(item) => {
                            if active_session.is_none() {
                                active_session = WinBalloonSession::create();
                            }
                            if let Some(ref mut sess) = active_session {
                                sess.apply(&item);
                            }
                        }
                        NotifySinkEvent::Clear => {
                            if let Some(sess) = active_session.take() {
                                sess.destroy();
                            }
                        }
                    }
                }
            },
        )
    })
}

pub fn send_system_notification(title: &str, body: &str) {
    notify_queue().enqueue(title.to_string(), body.to_string());
}

#[cfg(test)]
mod tests {
    use super::CoalescedNotification;
    use crate::i18n::UiLocale;

    #[test]
    fn coalesced_notification_formats_merged_suffix_bilingually() {
        let single = CoalescedNotification {
            title: "Axon".to_string(),
            body: "Ready".to_string(),
            merged_count: 1,
        };
        assert_eq!(single.formatted_body_for(UiLocale::ZhCn), "Ready");
        assert_eq!(single.formatted_body_for(UiLocale::En), "Ready");

        let merged = CoalescedNotification {
            title: "Axon".to_string(),
            body: "Pending action".to_string(),
            merged_count: 4,
        };
        assert_eq!(
            merged.formatted_body_for(UiLocale::ZhCn),
            "Pending action（已合并 4 条通知）"
        );
        assert_eq!(
            merged.formatted_body_for(UiLocale::En),
            "Pending action (4 notifications merged)"
        );
    }
}
