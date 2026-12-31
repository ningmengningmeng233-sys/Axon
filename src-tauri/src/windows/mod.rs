mod ops;

#[allow(unused_imports)]
pub(crate) use crate::platform::registry::WindowRegistry;
#[cfg(feature = "agent-rules")]
pub(crate) use ops::hide_dashboard_preserving_draft;
#[allow(unused_imports)]
pub(crate) use ops::is_glass_surface_preset;
#[cfg(feature = "agent-rules")]
pub(crate) use ops::hide_and_schedule_dashboard_reclaim;
pub(crate) use ops::{
    apply_surface_appearance, apply_window_app_icon, ball_menu_home_height, embedded_app_icon,
    open_or_focus_main_panel, request_dashboard_close_or_hide,
    request_graceful_exit, show_or_create_window_bg, toggle_main_panel,
};
