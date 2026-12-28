//! Bilingual (`zh-CN` / `en`) string tables and lock-free runtime locale state
//! for the Rust backend (system tray, window titles, and native notifications).

use std::sync::atomic::{AtomicU8, Ordering};

/// Supported desktop UI locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiLocale {
    #[default]
    ZhCn,
    En,
}

impl UiLocale {
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }
}

const LOCALE_ZH_CN: u8 = 0;
const LOCALE_EN: u8 = 1;

static CURRENT_LOCALE: AtomicU8 = AtomicU8::new(LOCALE_ZH_CN);

/// Parses a raw locale string (`"en"`, `"en-US"`, `"en_GB"`, `"zh-CN"`, etc.)
/// into a strongly typed `UiLocale`, defaulting to `UiLocale::ZhCn`.
pub fn parse_locale(raw: &str) -> UiLocale {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("en")
        || trimmed
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case("en-") || p.eq_ignore_ascii_case("en_"))
    {
        UiLocale::En
    } else {
        UiLocale::ZhCn
    }
}

/// Returns the active process-wide UI locale (lock-free O(1)).
pub fn current_locale() -> UiLocale {
    match CURRENT_LOCALE.load(Ordering::Acquire) {
        LOCALE_EN => UiLocale::En,
        _ => UiLocale::ZhCn,
    }
}

/// Updates the active process-wide UI locale (lock-free O(1)).
pub fn set_current_locale(loc: UiLocale) {
    let encoded = match loc {
        UiLocale::ZhCn => LOCALE_ZH_CN,
        UiLocale::En => LOCALE_EN,
    };
    CURRENT_LOCALE.store(encoded, Ordering::Release);
}

/// All 7 system tray menu item labels for a given locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayLabels {
    pub toggle: &'static str,
    pub dashboard: &'static str,
    pub toggle_ball: &'static str,
    pub reset_ball_pos: &'static str,
    pub start_stop: &'static str,
    pub kill: &'static str,
    pub quit: &'static str,
}

impl TrayLabels {
    pub const fn entries(self) -> [(&'static str, &'static str); 7] {
        [
            ("toggle", self.toggle),
            ("dashboard", self.dashboard),
            ("toggle_ball", self.toggle_ball),
            ("reset_ball_pos", self.reset_ball_pos),
            ("start_stop", self.start_stop),
            ("kill", self.kill),
            ("quit", self.quit),
        ]
    }
}

pub const TRAY_LABELS_ZH_CN: TrayLabels = TrayLabels {
    toggle: "显示/隐藏面板",
    dashboard: "打开用量统计",
    toggle_ball: "显示 / 隐藏悬浮球",
    reset_ball_pos: "找回悬浮球位置",
    start_stop: "开始 / 停止连接",
    kill: "立刻断开",
    quit: "退出智枢",
};

pub const TRAY_LABELS_EN: TrayLabels = TrayLabels {
    toggle: "Show / Hide Panel",
    dashboard: "Open Usage Dashboard",
    toggle_ball: "Show / Hide Floating Orb",
    reset_ball_pos: "Reset Orb Position",
    start_stop: "Start / Stop Tunnel",
    kill: "Kill Switch (Disconnect Now)",
    quit: "Quit Axon",
};

pub const fn tray_labels(locale: UiLocale) -> TrayLabels {
    match locale {
        UiLocale::ZhCn => TRAY_LABELS_ZH_CN,
        UiLocale::En => TRAY_LABELS_EN,
    }
}

/// Formats a localized system tray tooltip for any live `TunnelState` transition.
pub fn tray_tooltip_for_tunnel(locale: UiLocale, state: &crate::tunnel::TunnelState) -> String {
    use crate::tunnel::TunnelState;
    match (locale, state) {
        (UiLocale::ZhCn, TunnelState::Online { latency_ms, .. }) => {
            format!("智枢 · Axon — 已连接（{}ms）", latency_ms)
        }
        (UiLocale::ZhCn, TunnelState::Starting | TunnelState::Probing { .. }) => {
            "智枢 · Axon — 连接中...".to_string()
        }
        (UiLocale::ZhCn, TunnelState::DegradedReconnecting { attempt, .. }) => {
            format!("智枢 · Axon — 断线重连中（第{}次）", attempt)
        }
        (UiLocale::ZhCn, TunnelState::Error { .. }) => "智枢 · Axon — 连接线路异常".to_string(),
        (UiLocale::ZhCn, TunnelState::Off) => "智枢 · Axon — 未连接".to_string(),
        (UiLocale::En, TunnelState::Online { latency_ms, .. }) => {
            format!("Axon — Connected ({}ms)", latency_ms)
        }
        (UiLocale::En, TunnelState::Starting | TunnelState::Probing { .. }) => {
            "Axon — Connecting...".to_string()
        }
        (UiLocale::En, TunnelState::DegradedReconnecting { attempt, .. }) => {
            format!("Axon — Reconnecting (attempt {})", attempt)
        }
        (UiLocale::En, TunnelState::Error { .. }) => "Axon — Connection Error".to_string(),
        (UiLocale::En, TunnelState::Off) => "Axon — Disconnected".to_string(),
    }
}

/// Appends an optional available-update hint onto the localized system tray tooltip.
pub fn tray_tooltip_with_update(
    locale: UiLocale,
    state: &crate::tunnel::TunnelState,
    latest_version: Option<&str>,
) -> String {
    let base = tray_tooltip_for_tunnel(locale, state);
    let Some(ver) = latest_version.map(str::trim).filter(|s| !s.is_empty()) else {
        return base;
    };
    let clean = ver.trim_start_matches(['v', 'V']);
    match locale {
        UiLocale::ZhCn => format!("{} · 发现新版本 v{}", base, clean),
        UiLocale::En => format!("{} · Update v{} available", base, clean),
    }
}

/// All 6 desktop window labels managed by the Tauri app.
pub const WINDOW_LABELS: [&str; 6] = [
    "main",
    "dashboard",
    "approve",
    "ball",
    "ball-menu",
    "edge-dock",
];

/// Returns the localized title for one of the 6 desktop windows.
pub fn window_title(locale: UiLocale, label: &str) -> Option<&'static str> {
    match (locale, label) {
        (UiLocale::ZhCn, "main") => Some("智枢"),
        (UiLocale::ZhCn, "dashboard") => Some("智枢 · 使用仪表板"),
        (UiLocale::ZhCn, "approve") => Some("智枢 · 安全审批"),
        (UiLocale::ZhCn, "ball") => Some("智枢 · 悬浮球"),
        (UiLocale::ZhCn, "ball-menu") => Some("智枢 · 快捷菜单"),
        (UiLocale::ZhCn, "edge-dock") => Some("智枢 · 侧边停靠"),
        (UiLocale::En, "main") => Some("Axon"),
        (UiLocale::En, "dashboard") => Some("Axon — Usage Dashboard"),
        (UiLocale::En, "approve") => Some("Axon — Security Approval"),
        (UiLocale::En, "ball") => Some("Axon — Floating Orb"),
        (UiLocale::En, "ball-menu") => Some("Axon — Quick Menu"),
        (UiLocale::En, "edge-dock") => Some("Axon — Edge Dock"),
        _ => None,
    }
}

/// Formats a notification body with a localized merged-count suffix for an explicit locale.
pub fn format_merged_notification_for(
    locale: UiLocale,
    body: &str,
    merged_count: usize,
) -> String {
    if merged_count > 1 {
        match locale {
            UiLocale::ZhCn => format!("{}（已合并 {} 条通知）", body, merged_count),
            UiLocale::En => format!("{} ({} notifications merged)", body, merged_count),
        }
    } else {
        body.to_string()
    }
}

/// Formats a notification body with a localized merged-count suffix using `current_locale()`.
pub fn format_merged_notification(body: &str, merged_count: usize) -> String {
    format_merged_notification_for(current_locale(), body, merged_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains_cjk(s: &str) -> bool {
        s.chars().any(|c| {
            matches!(
                c as u32,
                0x3000..=0x303F
                    | 0x3400..=0x4DBF
                    | 0x4E00..=0x9FFF
                    | 0xF900..=0xFAFF
                    | 0xFF00..=0xFFEF
            )
        })
    }

    struct LocaleRestoreGuard(UiLocale);

    impl Drop for LocaleRestoreGuard {
        fn drop(&mut self) {
            set_current_locale(self.0);
        }
    }

    #[test]
    fn parse_locale_handles_variants_and_defaults() {
        assert_eq!(parse_locale("en"), UiLocale::En);
        assert_eq!(parse_locale("EN"), UiLocale::En);
        assert_eq!(parse_locale("  en-US  "), UiLocale::En);
        assert_eq!(parse_locale("en_GB"), UiLocale::En);
        assert_eq!(parse_locale("zh-CN"), UiLocale::ZhCn);
        assert_eq!(parse_locale("zh"), UiLocale::ZhCn);
        assert_eq!(parse_locale(""), UiLocale::ZhCn);
        assert_eq!(parse_locale("ja-JP"), UiLocale::ZhCn);
        assert_eq!(UiLocale::ZhCn.as_code(), "zh-CN");
        assert_eq!(UiLocale::En.as_code(), "en");
    }

    #[test]
    fn lock_free_locale_switching_round_trips_and_restores() {
        let prev = current_locale();
        let _guard = LocaleRestoreGuard(prev);

        set_current_locale(UiLocale::En);
        assert_eq!(current_locale(), UiLocale::En);
        assert_eq!(
            format_merged_notification("Task done", 3),
            "Task done (3 notifications merged)"
        );

        set_current_locale(UiLocale::ZhCn);
        assert_eq!(current_locale(), UiLocale::ZhCn);
        assert_eq!(
            format_merged_notification("任务完成", 3),
            "任务完成（已合并 3 条通知）"
        );
    }

    #[test]
    fn tray_labels_and_tooltips_are_valid_in_both_locales() {
        let zh = tray_labels(UiLocale::ZhCn);
        let en = tray_labels(UiLocale::En);

        for ((zh_id, zh_text), (en_id, en_text)) in zh.entries().iter().zip(en.entries().iter()) {
            assert_eq!(zh_id, en_id);
            assert!(!zh_text.trim().is_empty(), "zh tray label {} empty", zh_id);
            assert!(!en_text.trim().is_empty(), "en tray label {} empty", en_id);
            assert!(
                !contains_cjk(en_text),
                "en tray label {} must not contain CJK: {}",
                en_id,
                en_text
            );
        }
    }

    #[test]
    fn all_six_window_titles_valid_in_both_locales() {
        assert_eq!(WINDOW_LABELS.len(), 6);
        for label in WINDOW_LABELS {
            let zh = window_title(UiLocale::ZhCn, label)
                .unwrap_or_else(|| panic!("missing zh title for {}", label));
            let en = window_title(UiLocale::En, label)
                .unwrap_or_else(|| panic!("missing en title for {}", label));
            assert!(!zh.trim().is_empty(), "zh title empty for {}", label);
            assert!(!en.trim().is_empty(), "en title empty for {}", label);
            assert!(
                !contains_cjk(en),
                "en title for {} must not contain CJK: {}",
                label,
                en
            );
        }
        assert_eq!(window_title(UiLocale::ZhCn, "unknown"), None);
        assert_eq!(window_title(UiLocale::En, "unknown"), None);
    }

    #[test]
    fn merged_notification_formats_bilingual_and_single_body() {
        assert_eq!(
            format_merged_notification_for(UiLocale::ZhCn, "Body", 0),
            "Body"
        );
        assert_eq!(
            format_merged_notification_for(UiLocale::ZhCn, "Body", 1),
            "Body"
        );
        assert_eq!(
            format_merged_notification_for(UiLocale::En, "Body", 1),
            "Body"
        );

        let zh = format_merged_notification_for(UiLocale::ZhCn, "通知正文", 5);
        assert_eq!(zh, "通知正文（已合并 5 条通知）");

        let en = format_merged_notification_for(UiLocale::En, "Approval pending", 5);
        assert_eq!(en, "Approval pending (5 notifications merged)");
        assert!(!contains_cjk(&en));
    }

    #[test]
    fn tray_tooltip_for_tunnel_covers_all_states_without_cjk_in_en() {
        use crate::tunnel::TunnelState;

        let states = [
            TunnelState::Off,
            TunnelState::Starting,
            TunnelState::Probing {
                public_url: "https://example.trycloudflare.com".into(),
            },
            TunnelState::Online {
                public_url: "https://example.trycloudflare.com".into(),
                latency_ms: 42,
            },
            TunnelState::DegradedReconnecting {
                attempt: 3,
                reason: "timeout".into(),
            },
            TunnelState::Error {
                message: "failed".into(),
                suggestion: "retry".into(),
            },
        ];

        for st in &states {
            let zh = tray_tooltip_for_tunnel(UiLocale::ZhCn, st);
            let en = tray_tooltip_for_tunnel(UiLocale::En, st);
            assert!(!zh.trim().is_empty());
            assert!(!en.trim().is_empty());
            assert!(
                !contains_cjk(&en),
                "en tunnel tooltip must not contain CJK: {}",
                en
            );
        }
        assert!(tray_tooltip_for_tunnel(
            UiLocale::En,
            &TunnelState::Online {
                public_url: "https://example.com".into(),
                latency_ms: 42,
            }
        )
        .contains("42ms"));
        assert!(tray_tooltip_for_tunnel(
            UiLocale::En,
            &TunnelState::DegradedReconnecting {
                attempt: 3,
                reason: "timeout".into(),
            }
        )
        .contains("3"));
    }
}
