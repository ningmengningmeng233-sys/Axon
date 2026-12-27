//! 5h / 7d 配额窗口去重水位预警（借鉴 MIT `dsh-agy-bridge`）。
//!
//! 严格规则（Q8）：
//! - 仅在明确提供对应窗口剩余百分比（有限值且位于 `0.0..=100.0`）时评估；
//! - `None`、`NaN`、无穷大或越界未知值一律忽略，绝不当作 `0%` 误报；
//! - 跨过阈值触发一次预警后去重，直到剩余量回升至 `threshold + hysteresis`
//!   或窗口发生重置后才重新武装。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const DEFAULT_FIVE_HOUR_THRESHOLD_PCT: f64 = 35.0;
pub const DEFAULT_SEVEN_DAY_THRESHOLD_PCT: f64 = 20.0;
pub const DEFAULT_HYSTERESIS_PCT: f64 = 3.0;

/// 忽略上游接口对 `reset_at_ms` 的秒级时间戳抖动，超过 60 秒的前进视为窗口重置。
const WINDOW_RESET_JITTER_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaWindowKind {
    FiveHour,
    SevenDay,
}

impl QuotaWindowKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FiveHour => "5h",
            Self::SevenDay => "7d",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FiveHour => "5 小时窗口",
            Self::SevenDay => "7 天窗口",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuotaWatermarkConfig {
    pub five_hour_threshold_pct: f64,
    pub seven_day_threshold_pct: f64,
    pub hysteresis_pct: f64,
}

impl Default for QuotaWatermarkConfig {
    fn default() -> Self {
        Self {
            five_hour_threshold_pct: DEFAULT_FIVE_HOUR_THRESHOLD_PCT,
            seven_day_threshold_pct: DEFAULT_SEVEN_DAY_THRESHOLD_PCT,
            hysteresis_pct: DEFAULT_HYSTERESIS_PCT,
        }
    }
}

impl QuotaWatermarkConfig {
    pub fn normalized(&self) -> Self {
        let five_hour_threshold_pct = if self.five_hour_threshold_pct.is_finite() {
            self.five_hour_threshold_pct.clamp(0.0, 100.0)
        } else {
            DEFAULT_FIVE_HOUR_THRESHOLD_PCT
        };
        let seven_day_threshold_pct = if self.seven_day_threshold_pct.is_finite() {
            self.seven_day_threshold_pct.clamp(0.0, 100.0)
        } else {
            DEFAULT_SEVEN_DAY_THRESHOLD_PCT
        };
        let hysteresis_pct = if self.hysteresis_pct.is_finite() {
            self.hysteresis_pct.clamp(0.0, 50.0)
        } else {
            DEFAULT_HYSTERESIS_PCT
        };
        Self {
            five_hour_threshold_pct,
            seven_day_threshold_pct,
            hysteresis_pct,
        }
    }

    pub fn threshold_for(&self, window: QuotaWindowKind) -> f64 {
        let cfg = self.normalized();
        match window {
            QuotaWindowKind::FiveHour => cfg.five_hour_threshold_pct,
            QuotaWindowKind::SevenDay => cfg.seven_day_threshold_pct,
        }
    }

    pub fn reset_level_for(&self, window: QuotaWindowKind) -> f64 {
        let cfg = self.normalized();
        (cfg.threshold_for(window) + cfg.hysteresis_pct).min(100.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindowAlert {
    pub account_key: String,
    pub window: QuotaWindowKind,
    pub remaining_pct: f64,
    pub threshold_pct: f64,
    pub rearm_pct: f64,
    pub reset_at_ms: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct QuotaWindowSample {
    pub five_hour_remaining_pct: Option<f64>,
    pub five_hour_reset_at_ms: Option<u64>,
    pub seven_day_remaining_pct: Option<f64>,
    pub seven_day_reset_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct WindowAlertState {
    alerted: bool,
    last_reset_at_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct QuotaWatermarkTracker {
    config: QuotaWatermarkConfig,
    states: HashMap<(String, QuotaWindowKind), WindowAlertState>,
}

impl Default for QuotaWatermarkTracker {
    fn default() -> Self {
        Self::new(QuotaWatermarkConfig::default())
    }
}

impl QuotaWatermarkTracker {
    pub fn new(config: QuotaWatermarkConfig) -> Self {
        Self {
            config: config.normalized(),
            states: HashMap::new(),
        }
    }

    pub fn with_defaults() -> Self {
        Self::default()
    }

    pub fn config(&self) -> &QuotaWatermarkConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: QuotaWatermarkConfig) {
        self.config = config.normalized();
    }

    pub fn is_alerted(&self, account_key: &str, window: QuotaWindowKind) -> bool {
        let key = account_key.trim();
        if key.is_empty() {
            return false;
        }
        self.states
            .get(&(key.to_string(), window))
            .is_some_and(|s| s.alerted)
    }

    pub fn evaluate_window_reset(&mut self, account_key: &str, window: QuotaWindowKind) {
        let key = account_key.trim();
        if key.is_empty() {
            return;
        }
        if let Some(st) = self.states.get_mut(&(key.to_string(), window)) {
            st.alerted = false;
            st.last_reset_at_ms = None;
        }
    }

    pub fn clear_account(&mut self, account_key: &str) {
        let key = account_key.trim();
        if key.is_empty() {
            return;
        }
        self.states.retain(|(k, _), _| k != key);
    }

    pub fn clear_all(&mut self) {
        self.states.clear();
    }

    /// 评估单个窗口的剩余百分比；未知/`None`/`NaN`/越界值返回 `None` 且不改写既有状态。
    pub fn evaluate_window(
        &mut self,
        account_key: &str,
        window: QuotaWindowKind,
        remaining_pct: Option<f64>,
        reset_at_ms: Option<u64>,
    ) -> Option<QuotaWindowAlert> {
        let key = account_key.trim();
        if key.is_empty() {
            return None;
        }
        let pct = match remaining_pct {
            Some(v) if v.is_finite() && (0.0..=100.0).contains(&v) => {
                if v == 0.0 {
                    0.0
                } else {
                    v
                }
            }
            _ => return None,
        };

        let threshold_pct = self.config.threshold_for(window);
        let rearm_pct = self.config.reset_level_for(window);
        let state = self
            .states
            .entry((key.to_string(), window))
            .or_default();

        let window_rolled = matches!(
            (state.last_reset_at_ms, reset_at_ms),
            (Some(prev), Some(curr)) if curr > prev.saturating_add(WINDOW_RESET_JITTER_MS)
        );
        if window_rolled {
            state.alerted = false;
            state.last_reset_at_ms = reset_at_ms;
        } else if state.last_reset_at_ms.is_none() && reset_at_ms.is_some() {
            state.last_reset_at_ms = reset_at_ms;
        }

        if state.alerted {
            if pct >= rearm_pct {
                state.alerted = false;
            }
            return None;
        }

        if pct < threshold_pct {
            state.alerted = true;
            let message = format!(
                "{} {}剩余 {:.1}%，低于预警线 {:.0}%（回升至 {:.0}% 或窗口重置后重新预警）",
                key,
                window.label(),
                pct,
                threshold_pct,
                rearm_pct
            );
            return Some(QuotaWindowAlert {
                account_key: key.to_string(),
                window,
                remaining_pct: pct,
                threshold_pct,
                rearm_pct,
                reset_at_ms,
                message,
            });
        }

        None
    }

    /// 一次性评估同一账号的 `5h` 与 `7d` 窗口样本。
    pub fn evaluate_sample(
        &mut self,
        account_key: &str,
        sample: QuotaWindowSample,
    ) -> Vec<QuotaWindowAlert> {
        let mut alerts = Vec::new();
        if let Some(alert) = self.evaluate_window(
            account_key,
            QuotaWindowKind::FiveHour,
            sample.five_hour_remaining_pct,
            sample.five_hour_reset_at_ms,
        ) {
            alerts.push(alert);
        }
        if let Some(alert) = self.evaluate_window(
            account_key,
            QuotaWindowKind::SevenDay,
            sample.seven_day_remaining_pct,
            sample.seven_day_reset_at_ms,
        ) {
            alerts.push(alert);
        }
        alerts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_hour_triggers_below_threshold_dedups_and_rearms_with_hysteresis() {
        let mut tracker = QuotaWatermarkTracker::with_defaults();

        assert!(tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(35.0), None)
            .is_none());

        let alert = tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(34.9), None)
            .expect("34.9% should trigger 5h alert");
        assert_eq!(alert.window, QuotaWindowKind::FiveHour);
        assert_eq!(alert.threshold_pct, 35.0);
        assert_eq!(alert.rearm_pct, 38.0);
        assert!(tracker.is_alerted("acct-a", QuotaWindowKind::FiveHour));

        assert!(tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(34.0), None)
            .is_none());
        assert!(tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(37.9), None)
            .is_none());
        assert!(tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(34.0), None)
            .is_none());

        assert!(tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(39.0), None)
            .is_none());
        assert!(!tracker.is_alerted("acct-a", QuotaWindowKind::FiveHour));

        let second = tracker
            .evaluate_window("acct-a", QuotaWindowKind::FiveHour, Some(34.0), None)
            .expect("dropping below 35% after recovery should re-trigger");
        assert_eq!(second.remaining_pct, 34.0);
    }

    #[test]
    fn seven_day_triggers_below_20_dedups_and_rearms_at_23() {
        let mut tracker = QuotaWatermarkTracker::with_defaults();

        assert!(tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(20.0), None)
            .is_none());

        let alert = tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(19.9), None)
            .expect("19.9% should trigger 7d alert");
        assert_eq!(alert.window, QuotaWindowKind::SevenDay);
        assert_eq!(alert.threshold_pct, 20.0);
        assert_eq!(alert.rearm_pct, 23.0);

        assert!(tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(18.0), None)
            .is_none());
        assert!(tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(22.9), None)
            .is_none());

        assert!(tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(23.0), None)
            .is_none());
        assert!(!tracker.is_alerted("acct-b", QuotaWindowKind::SevenDay));

        assert!(tracker
            .evaluate_window("acct-b", QuotaWindowKind::SevenDay, Some(19.5), None)
            .is_some());
    }

    #[test]
    fn unknown_none_nan_infinite_and_out_of_range_values_never_false_alert() {
        let mut tracker = QuotaWatermarkTracker::with_defaults();

        for invalid in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
            Some(-0.1),
            Some(100.1),
        ] {
            assert!(tracker
                .evaluate_window("acct-u", QuotaWindowKind::FiveHour, invalid, None)
                .is_none());
            assert!(tracker
                .evaluate_window("acct-u", QuotaWindowKind::SevenDay, invalid, None)
                .is_none());
            assert!(!tracker.is_alerted("acct-u", QuotaWindowKind::FiveHour));
            assert!(!tracker.is_alerted("acct-u", QuotaWindowKind::SevenDay));
        }

        // Ensure invalid readings do not erase an existing alerted state either.
        assert!(tracker
            .evaluate_window("acct-u", QuotaWindowKind::FiveHour, Some(30.0), None)
            .is_some());
        assert!(tracker
            .evaluate_window("acct-u", QuotaWindowKind::FiveHour, Some(f64::NAN), None)
            .is_none());
        assert!(tracker
            .evaluate_window("acct-u", QuotaWindowKind::FiveHour, None, None)
            .is_none());
        assert!(tracker.is_alerted("acct-u", QuotaWindowKind::FiveHour));
    }

    #[test]
    fn window_reset_rearms_alert_and_ignores_small_clock_jitter() {
        let mut tracker = QuotaWatermarkTracker::with_defaults();
        let t0 = 1_700_000_000_000_u64;

        assert!(tracker
            .evaluate_window("acct-r", QuotaWindowKind::FiveHour, Some(30.0), Some(t0))
            .is_some());
        // Small forward jitter (+5s) must NOT rearm.
        assert!(tracker
            .evaluate_window(
                "acct-r",
                QuotaWindowKind::FiveHour,
                Some(30.0),
                Some(t0 + 5_000),
            )
            .is_none());
        // Real window rollover (+5h) must rearm and trigger again even if still low.
        assert!(tracker
            .evaluate_window(
                "acct-r",
                QuotaWindowKind::FiveHour,
                Some(30.0),
                Some(t0 + 5 * 3_600 * 1_000),
            )
            .is_some());
        // Explicit reset call also rearms.
        tracker.evaluate_window_reset("acct-r", QuotaWindowKind::FiveHour);
        assert!(tracker
            .evaluate_window("acct-r", QuotaWindowKind::FiveHour, Some(30.0), None)
            .is_some());
    }

    #[test]
    fn alerts_are_isolated_per_account_and_window_and_sample_skips_missing() {
        let mut tracker = QuotaWatermarkTracker::with_defaults();
        let alerts = tracker.evaluate_sample(
            "acct-1",
            QuotaWindowSample {
                five_hour_remaining_pct: Some(25.0),
                five_hour_reset_at_ms: None,
                seven_day_remaining_pct: None,
                seven_day_reset_at_ms: None,
            },
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].window, QuotaWindowKind::FiveHour);
        assert!(!tracker.is_alerted("acct-1", QuotaWindowKind::SevenDay));
        assert!(!tracker.is_alerted("acct-2", QuotaWindowKind::FiveHour));

        let other = tracker.evaluate_sample(
            "acct-2",
            QuotaWindowSample {
                five_hour_remaining_pct: Some(25.0),
                five_hour_reset_at_ms: None,
                seven_day_remaining_pct: Some(15.0),
                seven_day_reset_at_ms: None,
            },
        );
        assert_eq!(other.len(), 2);
    }

    #[test]
    fn config_normalization_sanitizes_invalid_values() {
        let cfg = QuotaWatermarkConfig {
            five_hour_threshold_pct: f64::NAN,
            seven_day_threshold_pct: -5.0,
            hysteresis_pct: f64::INFINITY,
        }
        .normalized();
        assert_eq!(cfg.five_hour_threshold_pct, DEFAULT_FIVE_HOUR_THRESHOLD_PCT);
        assert_eq!(cfg.seven_day_threshold_pct, 0.0);
        assert_eq!(cfg.hysteresis_pct, DEFAULT_HYSTERESIS_PCT);
    }
}
