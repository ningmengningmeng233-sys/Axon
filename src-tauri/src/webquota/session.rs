use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_SESSION_COOKIES: usize = 200;
pub const MAX_COOKIE_VALUE_BYTES: usize = 4096;
pub const PRIMARY_SESSION_COOKIE_NAME: &str = "__Secure-1PSID";
pub const MISSING_SESSION_ERROR: &str =
    "浏览器里没有谷歌登录状态，请先登录 gemini.google.com";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default)]
    pub path: String,
}

impl fmt::Debug for SessionCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaSessionPayload {
    #[serde(default)]
    pub authuser: u32,
    #[serde(default)]
    pub label: String,
    #[serde(default, alias = "email")]
    pub account_id: Option<String>,
    #[serde(alias = "cookie")]
    pub cookies: Vec<SessionCookie>,
}

impl fmt::Debug for WebQuotaSessionPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebQuotaSessionPayload")
            .field("authuser", &self.authuser)
            .field("label", &self.label)
            .field("cookies", &self.cookies)
            .finish()
    }
}

pub fn is_google_cookie_domain(domain: &str) -> bool {
    let d = domain.trim().to_ascii_lowercase();
    d == "google.com" || d.ends_with(".google.com")
}

pub fn sanitize_session_payload(
    mut p: WebQuotaSessionPayload,
) -> Result<WebQuotaSessionPayload, String> {
    p.label = p.label.trim().to_string();
    let mut filtered: Vec<SessionCookie> = p
        .cookies
        .into_iter()
        .filter(|c| {
            !c.name.trim().is_empty()
                && c.value.len() <= MAX_COOKIE_VALUE_BYTES
                && is_google_cookie_domain(&c.domain)
        })
        .map(|mut c| {
            c.name = c.name.trim().to_string();
            c.domain = c.domain.trim().to_ascii_lowercase();
            if c.path.is_empty() {
                c.path = "/".to_string();
            }
            c
        })
        .collect();

    let Some(primary_idx) = filtered
        .iter()
        .position(|c| c.name == PRIMARY_SESSION_COOKIE_NAME && !c.value.is_empty())
    else {
        return Err(MISSING_SESSION_ERROR.to_string());
    };

    if filtered.len() > MAX_SESSION_COOKIES {
        if primary_idx >= MAX_SESSION_COOKIES {
            filtered.swap(0, primary_idx);
        }
        filtered.truncate(MAX_SESSION_COOKIES);
    }

    p.cookies = filtered;
    Ok(p)
}

/// Computes a privacy-safe deterministic 24-hex identity fingerprint from the stable normalized
/// account identifier (`label`/email or `authuser` fallback) instead of volatile session cookie
/// values that rotate on re-login. Still verifies primary Google session cookie presence.
pub fn derive_session_account_fingerprint(
    payload: &WebQuotaSessionPayload,
) -> Result<String, String> {
    let has_primary = payload
        .cookies
        .iter()
        .any(|c| c.name == PRIMARY_SESSION_COOKIE_NAME && !c.value.trim().is_empty());
    if !has_primary {
        return Err(MISSING_SESSION_ERROR.to_string());
    }
    let norm_account = payload
        .account_id
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let norm_label = payload.label.trim().to_ascii_lowercase();
    let stable_identity = if let Some(acc) = norm_account {
        format!("account:{}", acc)
    } else if !norm_label.is_empty() {
        format!("label:{}", norm_label)
    } else {
        format!("authuser:{}", payload.authuser)
    };
    let material = format!("lingohub.wq.account.fp.v2:{}", stable_identity);
    let digest = crate::crypto_util::sha256_hex(material.as_bytes());
    Ok(format!("wqfp_{}", &digest[..24]))
}

/// Sanitizes incoming browser cookies and enforces the one-account-one-slot anti-mixup guard
/// before allowing existing WebQuota credentials to be overwritten.
pub fn verify_and_sanitize_slot_session_sync(
    payload: WebQuotaSessionPayload,
    slot: &mut crate::env_shield::slots::AccountSlot,
    explicit_fingerprint: Option<&str>,
    incoming_tier: crate::env_shield::slots::ShieldTierGroup,
) -> Result<WebQuotaSessionPayload, String> {
    let clean = sanitize_session_payload(payload)?;
    let fp = match explicit_fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => explicit.to_string(),
        None => derive_session_account_fingerprint(&clean)?,
    };
    crate::env_shield::slots::verify_webquota_slot_sync_guard(slot, &fp, incoming_tier).map_err(
        |alert| match alert {
            crate::env_shield::slots::SlotSyncAlert::IdentityOrTierDrift { expected, observed } => {
                format!(
                    "防掉档/身份变更保护已冻结覆盖：槽位「{}」原绑定身份/档位为 {}，本次同步实测为 {}，已保留旧有效凭证并触发告警",
                    slot.label, expected, observed
                )
            }
            crate::env_shield::slots::SlotSyncAlert::NodeMissingOrBlocked => format!(
                "槽位「{}」专属出口节点缺失或处于阻断保护态，已暂停同步凭证",
                slot.label
            ),
        },
    )?;
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_cookie(name: &str, value: &str, domain: &str) -> SessionCookie {
        SessionCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: "/".to_string(),
        }
    }

    #[test]
    fn sync_rejects_payload_without_primary_session_cookie() {
        let payload = WebQuotaSessionPayload {
            authuser: 0,
            label: "default".to_string(),
            account_id: None,
            cookies: vec![mk_cookie("SID", "abc", ".google.com")],
        };
        let err = sanitize_session_payload(payload).unwrap_err();
        assert_eq!(
            err,
            "浏览器里没有谷歌登录状态，请先登录 gemini.google.com"
        );
    }

    #[test]
    fn sync_filters_non_google_domains() {
        let payload = WebQuotaSessionPayload {
            authuser: 1,
            label: "work".to_string(),
            account_id: None,
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid-val", ".GOOGLE.COM"),
                mk_cookie("SAPISID", "sapi-val", "google.com"),
                mk_cookie("OSID", "osid-val", "gemini.google.com"),
                mk_cookie("evil", "x", "evilgoogle.com"),
                mk_cookie("evil2", "y", "google.com.attacker.tld"),
                mk_cookie("oversized", &"a".repeat(4097), ".google.com"),
            ],
        };
        let clean = sanitize_session_payload(payload).expect("should keep valid google cookies");
        assert_eq!(clean.cookies.len(), 3);
        let names: Vec<&str> = clean.cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["__Secure-1PSID", "SAPISID", "OSID"]);
    }

    #[test]
    fn session_caps_entries_at_200_preserving_primary_cookie() {
        let mut cookies: Vec<SessionCookie> = (0..220)
            .map(|i| mk_cookie(&format!("C{i}"), "v", ".google.com"))
            .collect();
        cookies.push(mk_cookie("__Secure-1PSID", "psid-ok", ".google.com"));
        let payload = WebQuotaSessionPayload {
            authuser: 0,
            label: "many".to_string(),
            account_id: None,
            cookies,
        };
        let clean = sanitize_session_payload(payload).expect("should cap cleanly");
        assert_eq!(clean.cookies.len(), 200);
        assert!(clean
            .cookies
            .iter()
            .any(|c| c.name == "__Secure-1PSID" && c.value == "psid-ok"));
    }

    #[test]
    fn session_accepts_cookie_field_alias() {
        let raw = r#"{"authuser":2,"label":"p","cookie":[{"name":"__Secure-1PSID","value":"v","domain":".google.com","path":"/"}]}"#;
        let parsed: WebQuotaSessionPayload = serde_json::from_str(raw).unwrap();
        let clean = sanitize_session_payload(parsed).unwrap();
        assert_eq!(clean.authuser, 2);
        assert_eq!(clean.cookies.len(), 1);
    }

    #[test]
    fn session_debug_never_prints_values() {
        let secret_val = "TOP_SECRET_1PSID_VALUE_XYZ_987";
        let payload = WebQuotaSessionPayload {
            authuser: 0,
            label: "acc0".to_string(),
            account_id: None,
            cookies: vec![mk_cookie("__Secure-1PSID", secret_val, ".google.com")],
        };
        let dbg_cookie = format!("{:?}", payload.cookies[0]);
        let dbg_payload = format!("{:?}", payload);
        assert!(!dbg_cookie.contains(secret_val));
        assert!(!dbg_payload.contains(secret_val));
        assert!(dbg_cookie.contains("__Secure-1PSID"));
        assert!(dbg_cookie.contains(".google.com"));
    }

    #[test]
    fn slot_session_sync_freezes_on_account_mixup_or_ultra_to_free_drop() {
        use crate::env_shield::slots::{AccountSlot, ShieldTierGroup, SlotPlatform, SlotSyncAlert};

        let mut slot = AccountSlot {
            slot_id: "gemini_slot_1".to_string(),
            platform: SlotPlatform::GeminiWeb,
            label: "Gemini Ultra#1".to_string(),
            bound_node_id: Some("us_res".to_string()),
            dedicated_port: 17901,
            expected_account_fingerprint: None,
            last_known_tier: ShieldTierGroup::Unknown,
            active_alert: None,
        };

        let acc_a = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("alice@gmail.com".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_account_a", ".google.com"),
                mk_cookie("SAPISID", "sapisid_account_a", ".google.com"),
            ],
        };
        let clean_a = verify_and_sanitize_slot_session_sync(
            acc_a.clone(),
            &mut slot,
            None,
            ShieldTierGroup::Ultra,
        )
        .expect("initial Ultra bind must succeed");
        assert_eq!(clean_a.cookies.len(), 2);
        assert_eq!(slot.last_known_tier, ShieldTierGroup::Ultra);
        assert!(slot.active_alert.is_none());
        let bound_fp = slot.expected_account_fingerprint.clone().unwrap();
        assert!(!bound_fp.contains("sapisid_account_a"));

        // R2-1: Same ordinal label ("账号 1") but swapped real Google account_id -> MUST freeze!
        let acc_b = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("bob@gmail.com".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_account_b", ".google.com"),
                mk_cookie("SAPISID", "sapisid_account_b", ".google.com"),
            ],
        };
        let err_mixup =
            verify_and_sanitize_slot_session_sync(acc_b, &mut slot, None, ShieldTierGroup::Ultra)
                .expect_err("different account_id under same ordinal label must be blocked");
        assert!(err_mixup.contains("已冻结覆盖"));
        assert!(matches!(
            slot.active_alert,
            Some(SlotSyncAlert::IdentityOrTierDrift { .. })
        ));
        assert_eq!(
            slot.expected_account_fingerprint.as_deref(),
            Some(bound_fp.as_str())
        );

        // Same account A suddenly downgraded from Ultra to Free -> blocked & alert raised!
        slot.active_alert = None;
        let err_drop =
            verify_and_sanitize_slot_session_sync(acc_a.clone(), &mut slot, None, ShieldTierGroup::Free)
                .expect_err("Ultra -> Free tier drop must freeze overwrite");
        assert!(err_drop.contains("已冻结覆盖"));
        assert_eq!(slot.last_known_tier, ShieldTierGroup::Ultra);
        assert!(matches!(
            slot.active_alert,
            Some(SlotSyncAlert::IdentityOrTierDrift { .. })
        ));

        // Same account A with rotated cookies & case-changed account_id -> MUST succeed!
        slot.active_alert = None;
        let acc_a_rotated = WebQuotaSessionPayload {
            authuser: 0,
            label: "账号 1".to_string(),
            account_id: Some("  ALICE@GMAIL.COM ".to_string()),
            cookies: vec![
                mk_cookie("__Secure-1PSID", "psid_rotated_new_val", ".google.com"),
                mk_cookie("APISID", "apisid_rotated_new_val", ".google.com"),
            ],
        };
        assert!(verify_and_sanitize_slot_session_sync(
            acc_a_rotated,
            &mut slot,
            None,
            ShieldTierGroup::Ultra,
        )
        .is_ok());
    }
}
