use crate::platform::{ManagedChild, PlatformDriver};
use crate::AppError;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, Message};
use objc2_app_kit::{
    NSWindow, NSWindowSharingType, NSWindowStyleMask, NSWorkspace, NSWorkspaceDidWakeNotification,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::Manager;
use tauri_nspanel::{
    CollectionBehavior, ManagerExt, StyleMask, WebviewPanelManager, WebviewWindowExt,
};

pub struct MacPlatformDriver;

impl MacPlatformDriver {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacPlatformDriver {
    fn default() -> Self {
        Self::new()
    }
}

static WAKE_CALLBACKS: OnceLock<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> = OnceLock::new();
static WAKE_OBSERVER_INIT: OnceLock<()> = OnceLock::new();
static CAFFEINATE: OnceLock<Mutex<Option<Child>>> = OnceLock::new();

pub fn set_keep_awake(enabled: bool) {
    let mut slot = CAFFEINATE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if enabled {
        if let Some(child) = slot.as_mut() {
            if matches!(child.try_wait(), Ok(None) | Err(_)) {
                return;
            }
        }
        *slot = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-s", "-w", &std::process::id().to_string()])
            .spawn()
            .ok();
    } else if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn show_fatal_error(title: &str, msg: &str) {
    eprintln!("{}: {}", title, msg);
    let _ = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display alert (item 1 of argv) message (item 2 of argv) as critical",
            "-e",
            "end run",
            "--",
            title,
            msg,
        ])
        .status();
}

pub fn send_system_notification(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    let _ = std::thread::Builder::new()
        .name("lingo-mac-notify".to_string())
        .spawn(move || {
            let _ = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    "on run argv",
                    "-e",
                    "display notification (item 2 of argv) with title (item 1 of argv)",
                    "-e",
                    "end run",
                    "--",
                    &title,
                    &body,
                ])
                .status();
        });
}

pub fn harden_webview_release(window: &tauri::WebviewWindow) {
    #[cfg(not(debug_assertions))]
    let _ = window.with_webview(|webview| {
        if let Some(view) = unsafe { webview.inner().cast::<NSObject>().as_ref() } {
            if view.respondsToSelector(sel!(setInspectable:)) {
                let _: () = unsafe { msg_send![view, setInspectable: objc2::runtime::Bool::NO] };
            }
        }
    });
    #[cfg(debug_assertions)]
    let _ = window;
}

fn wake_registry() -> &'static Mutex<Vec<Arc<dyn Fn() + Send + Sync>>> {
    WAKE_CALLBACKS.get_or_init(|| Mutex::new(Vec::new()))
}

struct WakeObserverIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = objc2::AnyThread]
    #[ivars = WakeObserverIvars]
    struct WakeObserver;

    unsafe impl NSObjectProtocol for WakeObserver {}

    impl WakeObserver {
        #[unsafe(method(onWake:))]
        fn on_wake(&self, _notif: &NSNotification) {
            let list = {
                let guard = wake_registry().lock().unwrap_or_else(|p| p.into_inner());
                guard.clone()
            };
            for cb in list {
                cb();
            }
        }
    }
);

impl WakeObserver {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(WakeObserverIvars);
        unsafe { msg_send![super(this), init] }
    }
}

tauri_nspanel::panel!(LingoBallPanel {
    config: {
        can_become_key_window: false,
        can_become_main_window: false,
        is_floating_panel: true,
        hides_on_deactivate: false,
    }
});

impl PlatformDriver for MacPlatformDriver {
    fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError> {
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
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        let ptr = window
            .ns_window()
            .map_err(|e| AppError::Platform(format!("ns_window failed: {}", e)))?;
        if ptr.is_null() {
            return Err(AppError::Platform("ns_window returned null pointer".into()));
        }
        let sharing = if enabled {
            NSWindowSharingType::None
        } else {
            NSWindowSharingType::ReadOnly
        };
        unsafe {
            let ns_win = &*(ptr as *const NSWindow);
            ns_win.setSharingType(sharing);
        }
        Ok(())
    }

    fn set_no_activate(
        &self,
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        if window
            .try_state::<WebviewPanelManager<tauri::Wry>>()
            .is_none()
        {
            window.manage(WebviewPanelManager::<tauri::Wry>::default());
        }

        if enabled {
            let panel = match window.get_webview_panel(window.label()) {
                Ok(existing) => existing,
                Err(_) => window
                    .to_panel::<LingoBallPanel>()
                    .map_err(|e| AppError::Platform(format!("to_panel failed: {:?}", e)))?,
            };
            panel
                .add_style_mask(StyleMask::empty().nonactivating_panel().into())
                .map_err(|e| AppError::Platform(format!("add_style_mask failed: {}", e)))?;
            panel.set_collection_behavior(
                CollectionBehavior::new()
                    .can_join_all_spaces()
                    .full_screen_auxiliary()
                    .into(),
            );
        } else if let Ok(panel) = window.get_webview_panel(window.label()) {
            let updated = panel.as_panel().styleMask() & !NSWindowStyleMask::NonactivatingPanel;
            panel
                .set_style_mask(updated)
                .map_err(|e| AppError::Platform(format!("set_style_mask failed: {}", e)))?;
        }
        Ok(())
    }

    fn apply_window_vibrancy(&self, window: &tauri::WebviewWindow) -> Result<(), AppError> {
        use tauri::window::{Effect, EffectsBuilder};
        let _ = window.set_effects(EffectsBuilder::new().effect(Effect::HudWindow).build());
        Ok(())
    }

    fn register_power_resume(&self, on_resume: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> {
        {
            let mut guard = wake_registry().lock().unwrap_or_else(|p| p.into_inner());
            guard.push(on_resume);
        }
        WAKE_OBSERVER_INIT.get_or_init(|| unsafe {
            let observer = WakeObserver::new();
            let ws = NSWorkspace::sharedWorkspace();
            let nc = ws.notificationCenter();
            let ns_obj: &NSObject = &observer;
            let observer_obj: &AnyObject = ns_obj;
            nc.addObserver_selector_name_object(
                observer_obj,
                sel!(onWake:),
                Some(NSWorkspaceDidWakeNotification),
                None,
            );
            std::mem::forget(observer);
        });
        Ok(())
    }
}
