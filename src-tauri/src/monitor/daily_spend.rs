use crate::config::atomic_write_bytes;
use crate::monitor::LimitProviderStatus;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DailySpendSnapshot {
    pub date: String,
    pub actual_cny: f64,
    pub actual_usd: f64,
    pub estimated_cny: f64,
    pub estimated_usd: f64,
    pub has_actual: bool,
    pub has_estimated: bool,
    pub has_data: bool,
    pub payg_channels_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DailySpendChannelRecord {
    pub label: String,
    pub currency: String, // "CNY" | "USD"
    pub baseline_amount: f64,
    pub last_observed_amount: f64,
    pub accumulated_spend: f64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub cred_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DailySpendDisk {
    pub version: u32,
    pub date: String,
    pub channels: HashMap<String, DailySpendChannelRecord>,
}

pub struct DailySpendTracker {
    path: Option<PathBuf>,
    disk: DailySpendDisk,
}

fn round4(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else {
        (v * 10_000.0).round() / 10_000.0
    }
}

impl DailySpendTracker {
    pub fn load_or_init(path: Option<PathBuf>, today_date: &str) -> Self {
        let mut disk = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_slice::<DailySpendDisk>(raw.as_bytes()).ok())
            .unwrap_or_else(|| DailySpendDisk {
                version: 1,
                date: today_date.to_string(),
                channels: HashMap::new(),
            });

        let mut rolled = false;
        if disk.version == 0 {
            disk.version = 1;
        }
        if disk.date != today_date {
            disk.date = today_date.to_string();
            disk.channels.clear();
            rolled = true;
        }

        let tracker = Self { path, disk };
        if rolled {
            tracker.persist();
        }
        tracker
    }

    pub fn rollover_if_needed(&mut self, today_date: &str) -> bool {
        if self.disk.date != today_date {
            self.disk.date = today_date.to_string();
            self.disk.channels.clear();
            self.persist();
            true
        } else {
            false
        }
    }

    pub fn ingest_limits_for_date(
        &mut self,
        limits: &[LimitProviderStatus],
        today_date: &str,
        now_ms: u64,
    ) {
        let mut changed = false;
        if self.disk.date != today_date {
            self.disk.date = today_date.to_string();
            self.disk.channels.clear();
            changed = true;
        }

        for lim in limits {
            if lim.status != "ok" || lim.billing_mode != "payg" {
                continue;
            }
            let (Some(bal), Some(raw_cur)) = (lim.native_balance, lim.native_currency.as_deref())
            else {
                continue;
            };
            if !bal.is_finite() || bal < 0.0 {
                continue;
            }
            let cur = if raw_cur.trim().eq_ignore_ascii_case("USD") {
                "USD".to_string()
            } else {
                "CNY".to_string()
            };
            let fp = lim
                .cred_fingerprint
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_string();

            match self.disk.channels.get_mut(&lim.id) {
                None => {
                    self.disk.channels.insert(
                        lim.id.clone(),
                        DailySpendChannelRecord {
                            label: lim.label.clone(),
                            currency: cur,
                            baseline_amount: bal,
                            last_observed_amount: bal,
                            accumulated_spend: 0.0,
                            updated_at_ms: now_ms,
                            cred_fingerprint: fp,
                        },
                    );
                    changed = true;
                }
                Some(rec) => {
                    if !fp.is_empty()
                        && !rec.cred_fingerprint.is_empty()
                        && rec.cred_fingerprint != fp
                    {
                        // Switched credential key/endpoint: reset baseline without counting balance delta as spend.
                        rec.cred_fingerprint = fp;
                        rec.currency = cur;
                        rec.baseline_amount = bal;
                        rec.last_observed_amount = bal;
                        rec.updated_at_ms = now_ms;
                        changed = true;
                    } else {
                        if rec.cred_fingerprint.is_empty() && !fp.is_empty() {
                            rec.cred_fingerprint = fp;
                            changed = true;
                        }
                        if rec.currency != cur {
                            rec.currency = cur;
                            rec.baseline_amount = bal;
                            rec.last_observed_amount = bal;
                            rec.accumulated_spend = 0.0;
                            rec.updated_at_ms = now_ms;
                            changed = true;
                        } else if bal < rec.last_observed_amount {
                            let delta = (rec.last_observed_amount - bal).max(0.0);
                            if delta > 0.0 {
                                rec.accumulated_spend += delta;
                            }
                            rec.last_observed_amount = bal;
                            rec.updated_at_ms = now_ms;
                            changed = true;
                        } else if bal > rec.last_observed_amount {
                            // Recharge / quota top-up: preserve accumulated spend, reset baseline to new balance.
                            rec.baseline_amount = bal;
                            rec.last_observed_amount = bal;
                            rec.updated_at_ms = now_ms;
                            changed = true;
                        }
                    }
                    if rec.label != lim.label {
                        rec.label = lim.label.clone();
                        changed = true;
                    }
                }
            }
        }

        if changed {
            self.persist();
        }
    }

    pub fn snapshot_for_date(
        &self,
        today_date: &str,
        estimated_usd: f64,
        usd_to_cny: f64,
    ) -> DailySpendSnapshot {
        let fx = if usd_to_cny.is_finite() && usd_to_cny > 0.1 {
            usd_to_cny
        } else {
            7.20
        };
        let mut actual_cny = 0.0_f64;
        let mut actual_usd = 0.0_f64;
        let mut payg_channels_count = 0usize;

        if self.disk.date == today_date {
            payg_channels_count = self.disk.channels.len();
            for rec in self.disk.channels.values() {
                let spend = if rec.accumulated_spend.is_finite() && rec.accumulated_spend > 0.0 {
                    rec.accumulated_spend
                } else {
                    0.0
                };
                if rec.currency.eq_ignore_ascii_case("USD") {
                    actual_usd += spend;
                    actual_cny += spend * fx;
                } else {
                    actual_cny += spend;
                    actual_usd += spend / fx;
                }
            }
        }

        let est_usd = if estimated_usd.is_finite() && estimated_usd > 0.0 {
            estimated_usd
        } else {
            0.0
        };
        let est_cny = est_usd * fx;

        let actual_cny_r = round4(actual_cny);
        let actual_usd_r = round4(actual_usd);
        let estimated_cny_r = round4(est_cny);
        let estimated_usd_r = round4(est_usd);

        let has_actual = actual_cny_r >= 0.005 || actual_usd_r >= 0.001;
        let has_estimated = estimated_usd_r > 0.0001;
        let has_data = has_actual || has_estimated;

        DailySpendSnapshot {
            date: today_date.to_string(),
            actual_cny: actual_cny_r,
            actual_usd: actual_usd_r,
            estimated_cny: estimated_cny_r,
            estimated_usd: estimated_usd_r,
            has_actual,
            has_estimated,
            has_data,
            payg_channels_count,
        }
    }

    pub fn disk(&self) -> &DailySpendDisk {
        &self.disk
    }

    fn persist(&self) {
        if let Some(ref p) = self.path {
            if let Ok(bytes) = serde_json::to_vec(&self.disk) {
                let _ = atomic_write_bytes(p, &bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_lim(
        id: &str,
        status: &str,
        billing_mode: &str,
        native_balance: Option<f64>,
        native_currency: Option<&str>,
    ) -> LimitProviderStatus {
        LimitProviderStatus {
            id: id.into(),
            label: id.into(),
            status: status.into(),
            plan_label: None,
            windows: Vec::new(),
            error_message: None,
            updated_at_ms: 1000,
            has_credential: true,
            credential_source: "local_auto".into(),
            unavailable_reason: None,
            billing_mode: billing_mode.into(),
            native_balance,
            native_currency: native_currency.map(|s| s.to_string()),
            console_url: None,
            cred_fingerprint: None,
        }
    }

    #[test]
    fn daily_spend_tracks_baseline_recharge_restart_subscription_and_rollover() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("daily_spend.json");
        let day1 = "2026-12-06";
        let day2 = "2026-12-07";

        let mut tr = DailySpendTracker::load_or_init(Some(file.clone()), day1);
        // First observation: DeepSeek ¥50.00 + ZCode subscription (must NEVER count as actual spend)
        tr.ingest_limits_for_date(
            &[
                mk_lim("deepseek", "ok", "payg", Some(50.0), Some("CNY")),
                mk_lim("zai", "ok", "subscription", Some(999.0), Some("CNY")),
            ],
            day1,
            1000,
        );
        let s0 = tr.snapshot_for_date(day1, 1.5, 7.2);
        assert_eq!(s0.actual_cny, 0.0);
        assert!(!s0.has_actual);
        assert!(s0.has_estimated);
        assert!(s0.has_data);
        assert_eq!(s0.payg_channels_count, 1);

        // Balance drops by ¥3.25
        tr.ingest_limits_for_date(
            &[mk_lim("deepseek", "ok", "payg", Some(46.75), Some("CNY"))],
            day1,
            2000,
        );
        let s1 = tr.snapshot_for_date(day1, 1.5, 7.2);
        assert!((s1.actual_cny - 3.25).abs() < 1e-6);
        assert!(s1.has_actual);

        // Exchange rate jitter does not invent ghost CNY spend for CNY channel or zero-spend USD channel
        tr.ingest_limits_for_date(
            &[mk_lim("openrouter", "ok", "payg", Some(10.0), Some("USD"))],
            day1,
            2500,
        );
        let s_fx = tr.snapshot_for_date(day1, 1.5, 7.45);
        assert!((s_fx.actual_cny - 3.25).abs() < 1e-6);

        // User recharges DeepSeek from ¥46.75 -> ¥146.75: must NOT become negative!
        tr.ingest_limits_for_date(
            &[mk_lim("deepseek", "ok", "payg", Some(146.75), Some("CNY"))],
            day1,
            3000,
        );
        let s2 = tr.snapshot_for_date(day1, 1.5, 7.2);
        assert!((s2.actual_cny - 3.25).abs() < 1e-6);

        // Further spend after recharge: ¥146.75 -> ¥144.00 (+¥2.75 => total ¥6.00)
        tr.ingest_limits_for_date(
            &[mk_lim("deepseek", "ok", "payg", Some(144.0), Some("CNY"))],
            day1,
            4000,
        );
        let s3 = tr.snapshot_for_date(day1, 1.5, 7.2);
        assert!((s3.actual_cny - 6.0).abs() < 1e-6);

        // Cached or error status must NOT alter accumulated spend
        tr.ingest_limits_for_date(
            &[mk_lim("deepseek", "cached", "payg", Some(10.0), Some("CNY"))],
            day1,
            4500,
        );
        assert!((tr.snapshot_for_date(day1, 1.5, 7.2).actual_cny - 6.0).abs() < 1e-6);

        // Same-day restart preserves accumulated spend
        let mut tr_reloaded = DailySpendTracker::load_or_init(Some(file.clone()), day1);
        assert!((tr_reloaded.snapshot_for_date(day1, 0.0, 7.2).actual_cny - 6.0).abs() < 1e-6);
        tr_reloaded.ingest_limits_for_date(
            &[mk_lim("deepseek", "ok", "payg", Some(143.0), Some("CNY"))],
            day1,
            5000,
        );
        assert!((tr_reloaded.snapshot_for_date(day1, 0.0, 7.2).actual_cny - 7.0).abs() < 1e-6);

        // Cross-day rollover resets accumulated spend and channels
        let tr_day2 = DailySpendTracker::load_or_init(Some(file), day2);
        let s_day2 = tr_day2.snapshot_for_date(day2, 0.0, 7.2);
        assert_eq!(s_day2.actual_cny, 0.0);
        assert!(!s_day2.has_data);
        assert_eq!(s_day2.payg_channels_count, 0);
    }

    #[test]
    fn switching_cred_fingerprint_resets_baseline_without_inventing_spend() {
        let day = "2026-12-08";
        let mut tr = DailySpendTracker::load_or_init(None, day);

        let mut k1 = mk_lim("deepseek", "ok", "payg", Some(50.0), Some("CNY"));
        k1.cred_fingerprint = Some("fp_key_a".into());
        tr.ingest_limits_for_date(&[k1], day, 1000);

        let mut k1_spent = mk_lim("deepseek", "ok", "payg", Some(48.0), Some("CNY"));
        k1_spent.cred_fingerprint = Some("fp_key_a".into());
        tr.ingest_limits_for_date(&[k1_spent], day, 2000);
        assert!((tr.snapshot_for_date(day, 0.0, 7.2).actual_cny - 2.0).abs() < 1e-6);

        // Switch to another key on the same channel with lower balance (¥10.00 < ¥48.00)
        let mut k2 = mk_lim("deepseek", "ok", "payg", Some(10.0), Some("CNY"));
        k2.cred_fingerprint = Some("fp_key_b".into());
        tr.ingest_limits_for_date(&[k2], day, 3000);
        assert!((tr.snapshot_for_date(day, 0.0, 7.2).actual_cny - 2.0).abs() < 1e-6);
        let rec = tr.disk().channels.get("deepseek").unwrap();
        assert_eq!(rec.baseline_amount, 10.0);
        assert_eq!(rec.last_observed_amount, 10.0);
        assert_eq!(rec.cred_fingerprint, "fp_key_b");

        // Subsequent spend on key B accumulates normally
        let mut k2_spent = mk_lim("deepseek", "ok", "payg", Some(8.5), Some("CNY"));
        k2_spent.cred_fingerprint = Some("fp_key_b".into());
        tr.ingest_limits_for_date(&[k2_spent], day, 4000);
        assert!((tr.snapshot_for_date(day, 0.0, 7.2).actual_cny - 3.5).abs() < 1e-6);
    }
}
