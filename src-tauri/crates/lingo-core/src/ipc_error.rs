use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FusionErrorCode {
    Denied,
    Untrusted,
    ForeignOwner,
    Drift,
    Conflict,
    Busy,
    StaleEpoch,
    UnknownOutcome,
    RecoveryRequired,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FusionError {
    pub code: FusionErrorCode,
    pub message: String,
    pub retryable: bool,
    pub local_action: String,
}

impl FusionError {
    #[inline(never)]
    pub fn from_owned(
        code: FusionErrorCode,
        message: String,
        retryable: bool,
        local_action: String,
    ) -> Self {
        Self {
            code,
            message,
            retryable,
            local_action,
        }
    }

    pub fn new(
        code: FusionErrorCode,
        message: impl Into<String>,
        retryable: bool,
        local_action: impl Into<String>,
    ) -> Self {
        Self::from_owned(code, message.into(), retryable, local_action.into())
    }
}

impl fmt::Display for FusionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{:?}] {}", self.code, self.message)
    }
}

impl std::error::Error for FusionError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fusion_error_code_wire_parity_all_variants() {
        let cases = [
            (FusionErrorCode::Denied, "\"DENIED\""),
            (FusionErrorCode::Untrusted, "\"UNTRUSTED\""),
            (FusionErrorCode::ForeignOwner, "\"FOREIGN_OWNER\""),
            (FusionErrorCode::Drift, "\"DRIFT\""),
            (FusionErrorCode::Conflict, "\"CONFLICT\""),
            (FusionErrorCode::Busy, "\"BUSY\""),
            (FusionErrorCode::StaleEpoch, "\"STALE_EPOCH\""),
            (FusionErrorCode::UnknownOutcome, "\"UNKNOWN_OUTCOME\""),
            (FusionErrorCode::RecoveryRequired, "\"RECOVERY_REQUIRED\""),
            (FusionErrorCode::Unavailable, "\"UNAVAILABLE\""),
        ];
        for (variant, expected_json) in cases {
            let encoded = serde_json::to_string(&variant).expect("serialize FusionErrorCode");
            assert_eq!(encoded, expected_json);
            let decoded: FusionErrorCode =
                serde_json::from_str(&encoded).expect("deserialize FusionErrorCode");
            assert_eq!(decoded, variant);
        }
    }

    #[test]
    fn fusion_error_serde_roundtrip_camel_case_wire_parity() {
        let err = FusionError::new(
            FusionErrorCode::RecoveryRequired,
            "pending journal recovery",
            true,
            "review_conflict",
        );
        let val = serde_json::to_value(&err).expect("serialize FusionError");
        assert_eq!(
            val,
            serde_json::json!({
                "code": "RECOVERY_REQUIRED",
                "message": "pending journal recovery",
                "retryable": true,
                "localAction": "review_conflict"
            })
        );
        let roundtrip: FusionError = serde_json::from_value(val).expect("deserialize FusionError");
        assert_eq!(roundtrip, err);
        assert_eq!(err.to_string(), "[RecoveryRequired] pending journal recovery");
    }
}
