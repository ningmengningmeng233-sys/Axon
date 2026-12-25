mod ops;

#[allow(unused_imports)]
pub(crate) use crate::platform::registry::WindowRegistry;
#[allow(unused_imports)]
pub(crate) use ops::is_glass_surface_preset;
pub(crate) use ops::{
    apply_surface_appearance, apply_window_app_icon, ball_menu_home_height, embedded_app_icon,
    hide_and_schedule_dashboard_reclaim, open_or_focus_main_panel, request_graceful_exit,
    show_or_create_window_bg, toggle_main_panel,
};
