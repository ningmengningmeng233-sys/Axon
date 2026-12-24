use serde::{Deserialize, Serialize};

/// Unified serializable tier group enum aligned 1:1 with frontend IPC
/// `'ultra' | 'pro' | 'free' | 'unknown'` across real-quota and env-shield slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TierGroup {
    Ultra,
    Pro,
    Free,
    #[default]
    Unknown,
}

impl TierGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ultra => "ultra",
            Self::Pro => "pro",
            Self::Free => "free",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_paid_tier(&self) -> bool {
        matches!(self, Self::Ultra | Self::Pro)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRealQuota {
    #[serde(alias = "accountId")]
    pub account_id: i64,
    #[serde(alias = "tierGroup")]
    pub tier_group: TierGroup,
    #[serde(alias = "remain5hPct")]
    pub remain_5h_pct: Option<u8>,
    #[serde(alias = "remain5hText")]
    pub remain_5h_text: String,
    #[serde(alias = "remain7dPct")]
    pub remain_7d_pct: Option<u8>,
    #[serde(alias = "remain7dText")]
    pub remain_7d_text: String,
    pub credits: Option<u32>,
    #[serde(alias = "isStale")]
    pub is_stale: bool,
    #[serde(alias = "observedAtMs")]
    pub observed_at_ms: u64,
    #[serde(alias = "errorCode")]
    pub error_code: Option<String>,
}

/// Tagged sync alert serialized as `{ "kind": "IdentityOrTierDrift", "expected": "...", "observed": "..." }`
/// or `{ "kind": "NodeMissingOrBlocked" }` to match frontend `SlotSyncAlertDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SlotSyncAlert {
    IdentityOrTierDrift { expected: String, observed: String },
    NodeMissingOrBlocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotAlertSummaryDto {
    pub label: String,
    pub alert: SlotSyncAlert,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_group_serde_roundtrip_wire_parity() {
        assert_eq!(TierGroup::default(), TierGroup::Unknown);
        let cases = [
            (TierGroup::Ultra, "\"ultra\"", "ultra", true),
            (TierGroup::Pro, "\"pro\"", "pro", true),
            (TierGroup::Free, "\"free\"", "free", false),
            (TierGroup::Unknown, "\"unknown\"", "unknown", false),
        ];
        for (variant, expected_json, expected_str, expected_paid) in cases {
            assert_eq!(variant.as_str(), expected_str);
            assert_eq!(variant.is_paid_tier(), expected_paid);
            let encoded = serde_json::to_string(&variant).expect("serialize TierGroup");
            assert_eq!(encoded, expected_json);
            let decoded: TierGroup =
                serde_json::from_str(&encoded).expect("deserialize TierGroup");
            assert_eq!(decoded, variant);
        }
    }

    #[test]
    fn account_real_quota_roundtrip_and_camel_aliases() {
        let sample = AccountRealQuota {
            account_id: 42,
            tier_group: TierGroup::Ultra,
            remain_5h_pct: Some(85),
            remain_5h_text: "85%".to_string(),
            remain_7d_pct: Some(92),
            remain_7d_text: "92%".to_string(),
            credits: Some(1200),
            is_stale: false,
            observed_at_ms: 1_700_000_000_000,
            error_code: None,
        };
        let json_str = serde_json::to_string(&sample).expect("serialize AccountRealQuota");
        let roundtrip: AccountRealQuota =
            serde_json::from_str(&json_str).expect("deserialize AccountRealQuota");
        assert_eq!(roundtrip, sample);

        let camel_json = serde_json::json!({
            "accountId": 7,
            "tierGroup": "pro",
            "remain5hPct": 50,
            "remain5hText": "50%",
            "remain7dPct": null,
            "remain7dText": "-",
            "credits": null,
            "isStale": true,
            "observedAtMs": 123456,
            "errorCode": "rate_limited"
        });
        let from_camel: AccountRealQuota =
            serde_json::from_value(camel_json).expect("deserialize camelCase alias");
        assert_eq!(from_camel.account_id, 7);
        assert_eq!(from_camel.tier_group, TierGroup::Pro);
        assert!(from_camel.is_stale);
        assert_eq!(from_camel.error_code.as_deref(), Some("rate_limited"));
    }

    #[test]
    fn slot_sync_alert_and_summary_wire_parity() {
        let drift = SlotAlertSummaryDto {
            label: "slot-1".to_string(),
            alert: SlotSyncAlert::IdentityOrTierDrift {
                expected: "ultra".to_string(),
                observed: "free".to_string(),
            },
        };
        let drift_val = serde_json::to_value(&drift).expect("serialize drift");
        assert_eq!(
            drift_val,
            serde_json::json!({
                "label": "slot-1",
                "alert": {
                    "kind": "IdentityOrTierDrift",
                    "expected": "ultra",
                    "observed": "free"
                }
            })
        );
        let decoded_drift: SlotAlertSummaryDto =
            serde_json::from_value(drift_val).expect("deserialize drift");
        assert_eq!(decoded_drift, drift);

        let missing = SlotSyncAlert::NodeMissingOrBlocked;
        let missing_val = serde_json::to_value(&missing).expect("serialize missing");
        assert_eq!(
            missing_val,
            serde_json::json!({ "kind": "NodeMissingOrBlocked" })
        );
        let decoded_missing: SlotSyncAlert =
            serde_json::from_value(missing_val).expect("deserialize missing");
        assert_eq!(decoded_missing, missing);
    }
}
