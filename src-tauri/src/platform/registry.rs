use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct WindowRegistry {
    main_creating: AtomicBool,
    approve_creating: AtomicBool,
    dashboard_creating: AtomicBool,
    dashboard_close_gen: AtomicU64,
    edge_dock_creating: AtomicBool,
    ball_menu_creating: AtomicBool,
    ball_menu_shown_at_ms: AtomicU64,
    panel_bounds_last_saved_ms: AtomicU64,
    shutdown_started: AtomicBool,
    shutdown_done: AtomicBool,
}

impl WindowRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn creating_flag(&self, label: &str) -> &AtomicBool {
        match label {
            "approve" => &self.approve_creating,
            "dashboard" => &self.dashboard_creating,
            "edge-dock" => &self.edge_dock_creating,
            "ball-menu" => &self.ball_menu_creating,
            _ => &self.main_creating,
        }
    }

    pub fn try_begin_creating(&self, label: &str) -> bool {
        self.creating_flag(label)
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn finish_creating(&self, label: &str) {
        self.creating_flag(label).store(false, Ordering::SeqCst);
    }

    pub fn bump_dashboard_close_gen(&self) -> u64 {
        self.dashboard_close_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn dashboard_close_gen(&self) -> u64 {
        self.dashboard_close_gen.load(Ordering::SeqCst)
    }

    pub fn record_ball_menu_shown(&self, now_ms: u64) {
        self.ball_menu_shown_at_ms.store(now_ms, Ordering::SeqCst);
    }

    pub fn ball_menu_shown_at_ms(&self) -> u64 {
        self.ball_menu_shown_at_ms.load(Ordering::SeqCst)
    }

    pub fn try_mark_panel_bounds_saved(&self, now_ms: u64, min_interval_ms: u64) -> bool {
        let prev = self.panel_bounds_last_saved_ms.load(Ordering::Relaxed);
        now_ms.saturating_sub(prev) >= min_interval_ms
            && self
                .panel_bounds_last_saved_ms
                .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
    }

    pub fn try_begin_shutdown(&self) -> bool {
        self.shutdown_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn mark_shutdown_done(&self) {
        self.shutdown_done.store(true, Ordering::SeqCst);
    }

    pub fn is_shutdown_done(&self) -> bool {
        self.shutdown_done.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::WindowRegistry;

    #[test]
    fn window_registry_isolates_instances_and_guards_lifecycle() {
        let a = WindowRegistry::new();
        let b = WindowRegistry::new();

        assert!(a.try_begin_creating("main"));
        assert!(!a.try_begin_creating("main"));
        assert!(b.try_begin_creating("main"));
        a.finish_creating("main");
        assert!(a.try_begin_creating("main"));

        assert_eq!(a.bump_dashboard_close_gen(), 1);
        assert_eq!(a.bump_dashboard_close_gen(), 2);
        assert_eq!(b.dashboard_close_gen(), 0);

        a.record_ball_menu_shown(12_345);
        assert_eq!(a.ball_menu_shown_at_ms(), 12_345);
        assert_eq!(b.ball_menu_shown_at_ms(), 0);

        assert!(a.try_mark_panel_bounds_saved(1_000, 500));
        assert!(!a.try_mark_panel_bounds_saved(1_200, 500));
        assert!(a.try_mark_panel_bounds_saved(1_500, 500));

        assert!(!a.is_shutdown_done());
        assert!(a.try_begin_shutdown());
        assert!(!a.try_begin_shutdown());
        a.mark_shutdown_done();
        assert!(a.is_shutdown_done());
        assert!(!b.is_shutdown_done());
    }
}
