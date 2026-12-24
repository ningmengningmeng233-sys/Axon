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

pub(crate) fn sanitize_session_payload(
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
pub(crate) fn derive_session_account_fingerprint(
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
}
