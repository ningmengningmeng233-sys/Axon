//! Read-only discovery of locally installed ZCode desktop app (`~/.zcode/v2/`).
//! Ported from MIT-licensed Token-Monitor `src/shared/providers/zai/zcodeDiscovery.js`.
//! Decrypts ZCode's machine-local `enc:v1:` AES-256-GCM credential envelope strictly in memory;
//! credentials are never logged, persisted to disk, or sent to the frontend.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const ZCODE_CREDENTIAL_ENVELOPE: &str = "enc:v1:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZcodeConnectionKind {
    None,
    CodingQuota,
    StartBilling,
    ApiUnsupported,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ZcodeDiscovery {
    pub kind: ZcodeConnectionKind,
    /// `"zai"` (global `api.z.ai`) or `"bigmodel"` (CN `open.bigmodel.cn`).
    pub family: String,
    pub provider_id: String,
    pub entitled: bool,
    pub reason: Option<String>,
    /// Coding Plan API key (for `coding-quota`) or account JWT (for `start-billing`).
    pub credential_token: Option<String>,
    /// Separate account-level JWT used for `zcode.z.ai/api/v1/zcode-plan/billing/balance`.
    pub billing_jwt: Option<String>,
    /// `deviceMid` from `~/.zcode/v2/telemetry-state.json` (`X-Device-Mid` header).
    pub device_mid: Option<String>,
}

impl std::fmt::Debug for ZcodeDiscovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZcodeDiscovery")
            .field("kind", &self.kind)
            .field("family", &self.family)
            .field("provider_id", &self.provider_id)
            .field("entitled", &self.entitled)
            .field("reason", &self.reason)
            .field(
                "credential_token",
                &self.credential_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "billing_jwt",
                &self.billing_jwt.as_ref().map(|_| "[REDACTED]"),
            )
            .field("device_mid", &self.device_mid)
            .finish()
    }
}

impl ZcodeDiscovery {
    fn none() -> Self {
        Self {
            kind: ZcodeConnectionKind::None,
            family: String::new(),
            provider_id: String::new(),
            entitled: false,
            reason: None,
            credential_token: None,
            billing_jwt: None,
            device_mid: None,
        }
    }
}

pub fn zcode_data_base_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("ZCODE_DATA_BASE_DIR") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(v) = std::env::var("HOME") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    dirs::home_dir()
}

fn node_platform_name() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn current_username() -> String {
    #[cfg(windows)]
    {
        if let Ok(u) = std::env::var("USERNAME") {
            let t = u.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(u) = std::env::var("USER") {
            let t = u.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    "unknown".to_string()
}

pub fn default_credential_secret_for(platform: &str, home_dir: &str, username: &str) -> String {
    if let Ok(explicit) = std::env::var("ZCODE_CREDENTIAL_SECRET") {
        let t = explicit.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    format!("zcode-credential-fallback:{}:{}:{}", platform, home_dir, username)
}

fn default_credential_secret_from_base(
    base_dir: Option<&Path>,
    platform: &str,
    username: &str,
) -> Option<String> {
    let home = base_dir?.to_string_lossy().into_owned();
    Some(default_credential_secret_for(platform, &home, username))
}

fn default_credential_secret() -> Option<String> {
    let base = zcode_data_base_dir()?;
    let user = current_username();
    default_credential_secret_from_base(Some(&base), node_platform_name(), &user)
}

/// Decrypts ZCode's `enc:v1:<b64url(iv)>.<b64url(tag)>.<b64url(cipher)>` envelope.
pub fn decrypt_zcode_credential(envelope: &str, secret: &str) -> Option<String> {
    let rest = envelope.strip_prefix(ZCODE_CREDENTIAL_ENVELOPE)?;
    let mut parts = rest.split('.');
    let iv_b64 = parts.next()?;
    let tag_b64 = parts.next()?;
    let cipher_b64 = parts.next()?;
    if parts.next().is_some() || iv_b64.is_empty() || tag_b64.is_empty() || cipher_b64.is_empty() {
        return None;
    }

    let iv = URL_SAFE_NO_PAD.decode(iv_b64).ok()?;
    let tag = URL_SAFE_NO_PAD.decode(tag_b64).ok()?;
    let mut cipher_and_tag = URL_SAFE_NO_PAD.decode(cipher_b64).ok()?;
    if iv.len() != 12 || tag.len() != 16 {
        return None;
    }
    cipher_and_tag.extend_from_slice(&tag);

    let key_bytes = crate::crypto_util::sha256_bytes(secret.as_bytes());
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes).ok()?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(&iv).ok()?;

    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut cipher_and_tag)
        .ok()?;
    let text = String::from_utf8(plain.to_vec()).ok()?;
    (!text.is_empty()).then_some(text)
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_slice(raw.as_bytes()).ok()
}

fn selected_provider_id(settings: &Value, family: &str) -> String {
    if let Some(kind) = settings
        .pointer(&format!("/providerFamilyConnectionSelections/{}/kind", family))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match (kind, family) {
            ("start-plan", "zai") => return "builtin:zai-start-plan".to_string(),
            ("start-plan", "bigmodel") => return "builtin:bigmodel-start-plan".to_string(),
            ("individual-coding-plan" | "team-coding-plan" | "coding-plan", "zai") => {
                return "builtin:zai-coding-plan".to_string();
            }
            ("individual-coding-plan" | "team-coding-plan" | "coding-plan", "bigmodel") => {
                return "builtin:bigmodel-coding-plan".to_string();
            }
            _ => {}
        }
    }
    if let Some(pid) = settings
        .pointer(&format!(
            "/providerFamilyConnectionSelections/{}/providerId",
            family
        ))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return pid.to_string();
    }
    if let Some(selected) = settings
        .pointer(&format!("/modelProviderFamilySelectedKeys/{}", family))
        .and_then(|v| v.as_str())
        .map(str::trim)
    {
        if let Some(rest) = selected
            .strip_prefix("coding-plan:")
            .or_else(|| selected.strip_prefix("preset:"))
        {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn percent_encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn stored_profile_identity(store: &Value, secret: &str, family: &str) -> Option<String> {
    let enc = store
        .get(format!("oauth:{}:user_info", family))
        .and_then(|v| v.as_str())?;
    let plain = decrypt_zcode_credential(enc, secret)?;
    let profile: Value = serde_json::from_slice(plain.as_bytes()).ok()?;
    let normalized = profile.get("id").and_then(|v| v.as_str()).is_some()
        && profile.get("username").and_then(|v| v.as_str()).is_some()
        && profile.get("displayName").and_then(|v| v.as_str()).is_some();
    let field = if normalized {
        profile.get("id").and_then(|v| v.as_str())
    } else if family == "zai" {
        profile.get("user_id").and_then(|v| v.as_str())
    } else {
        None
    };
    field
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn mirror_api_key(provider: &Value) -> Option<String> {
    provider
        .pointer("/options/apiKey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_device_mid(zcode_dir: &Path) -> Option<String> {
    let state = read_json_file(&zcode_dir.join("telemetry-state.json"))?;
    state
        .get("deviceMid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn discover_zcode_connection() -> ZcodeDiscovery {
    let Some(base) = zcode_data_base_dir() else {
        return ZcodeDiscovery::none();
    };
    let zcode_dir = base.join(".zcode").join("v2");
    let Some(secret) = default_credential_secret() else {
        return ZcodeDiscovery::none();
    };
    discover_zcode_connection_in_dir(&zcode_dir, &secret)
}

pub fn discover_zcode_connection_in_dir(zcode_dir: &Path, secret: &str) -> ZcodeDiscovery {
    let Some(settings) = read_json_file(&zcode_dir.join("setting.json")) else {
        return ZcodeDiscovery::none();
    };
    let Some(registry) = read_json_file(&zcode_dir.join("config.json")) else {
        return ZcodeDiscovery::none();
    };

    let family = match settings
        .get("providerFamilyDomain")
        .and_then(|v| v.as_str())
        .map(str::trim)
    {
        Some("zai") => "zai".to_string(),
        Some("bigmodel") => "bigmodel".to_string(),
        _ => return ZcodeDiscovery::none(),
    };

    let provider_id = selected_provider_id(&settings, &family);
    if provider_id.is_empty() {
        return ZcodeDiscovery::none();
    }
    let Some(provider) = registry
        .get("provider")
        .and_then(|m| m.get(&provider_id))
    else {
        return ZcodeDiscovery::none();
    };

    if provider.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
        let reason = provider
            .get("systemDisabledReason")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if reason.is_empty() || reason == "oauth_provider_inactive" {
            return ZcodeDiscovery::none();
        }
    }

    let is_start = matches!(
        provider_id.as_str(),
        "builtin:zai-start-plan" | "builtin:bigmodel-start-plan"
    );
    let is_coding = matches!(
        provider_id.as_str(),
        "builtin:zai-coding-plan" | "builtin:bigmodel-coding-plan"
    );

    if !is_start && !is_coding {
        return ZcodeDiscovery {
            kind: ZcodeConnectionKind::ApiUnsupported,
            family,
            provider_id,
            entitled: false,
            reason: Some("api_balance_not_supported".into()),
            credential_token: None,
            billing_jwt: None,
            device_mid: None,
        };
    }

    let selection_kind = settings
        .pointer(&format!(
            "/providerFamilyConnectionSelections/{}/kind",
            family
        ))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");

    let store = read_json_file(&zcode_dir.join("credentials.json"));
    let device_mid = read_device_mid(zcode_dir);

    let live_jwt = store
        .as_ref()
        .and_then(|st| st.get("zcodejwttoken"))
        .and_then(|v| v.as_str())
        .and_then(|enc| decrypt_zcode_credential(enc, secret));

    let profile_identity = store
        .as_ref()
        .and_then(|st| stored_profile_identity(st, secret, &family));

    let start_pid = if family == "zai" {
        "builtin:zai-start-plan"
    } else {
        "builtin:bigmodel-start-plan"
    };
    let start_mirror = registry
        .get("provider")
        .and_then(|m| m.get(start_pid))
        .and_then(mirror_api_key);

    let billing_jwt = if live_jwt.is_some() {
        live_jwt.clone()
    } else if profile_identity.is_none() {
        start_mirror.clone()
    } else {
        None
    };

    if is_start {
        if live_jwt.is_none() && profile_identity.is_some() {
            return ZcodeDiscovery {
                kind: ZcodeConnectionKind::StartBilling,
                family,
                provider_id,
                entitled: false,
                reason: Some("billing_jwt_unavailable".into()),
                credential_token: None,
                billing_jwt: None,
                device_mid,
            };
        }
        let cred = live_jwt.or_else(|| mirror_api_key(provider));
        let entitled = cred.is_some();
        return ZcodeDiscovery {
            kind: ZcodeConnectionKind::StartBilling,
            family,
            provider_id,
            entitled,
            reason: if entitled {
                None
            } else {
                Some("coding_plan_not_authenticated".into())
            },
            credential_token: cred,
            billing_jwt: None,
            device_mid,
        };
    }

    // Coding plan quota lane
    let mut quota_token: Option<String> = None;
    let mut identity_without_key = false;
    if !selection_kind.is_empty() {
        if let (Some(st), Some(ident)) = (store.as_ref(), profile_identity.as_ref()) {
            let key_name = format!(
                "account-provider:coding-plan:account:{}-{}:account:{}:api-key",
                family,
                selection_kind,
                percent_encode_uri_component(ident)
            );
            match st.get(&key_name) {
                None => identity_without_key = true,
                Some(v) => {
                    quota_token = v
                        .as_str()
                        .and_then(|enc| decrypt_zcode_credential(enc, secret));
                }
            }
        }
    }

    let mirror_key = mirror_api_key(provider);
    if identity_without_key && mirror_key.is_none() {
        return ZcodeDiscovery {
            kind: ZcodeConnectionKind::CodingQuota,
            family,
            provider_id,
            entitled: false,
            reason: Some("coding_plan_key_missing".into()),
            credential_token: None,
            billing_jwt,
            device_mid,
        };
    }

    let cred = quota_token.or(mirror_key);
    let entitled = cred.is_some();
    ZcodeDiscovery {
        kind: ZcodeConnectionKind::CodingQuota,
        family,
        provider_id,
        entitled,
        reason: if entitled {
            None
        } else {
            Some("coding_plan_not_authenticated".into())
        },
        credential_token: cred,
        billing_jwt,
        device_mid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::aead::Tag;

    fn encrypt_test_envelope(plain: &str, secret: &str) -> String {
        let key_bytes = crate::crypto_util::sha256_bytes(secret.as_bytes());
        let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes).unwrap();
        let key = LessSafeKey::new(unbound);
        let iv = [7u8; 12];
        let nonce = Nonce::assume_unique_for_key(iv);
        let mut buf = plain.as_bytes().to_vec();
        let tag: Tag = key
            .seal_in_place_separate_tag(nonce, Aad::empty(), &mut buf)
            .unwrap();
        format!(
            "enc:v1:{}.{}.{}",
            URL_SAFE_NO_PAD.encode(iv),
            URL_SAFE_NO_PAD.encode(tag.as_ref()),
            URL_SAFE_NO_PAD.encode(&buf)
        )
    }

    #[test]
    fn decrypts_zcode_aes_256_gcm_envelope_and_discovers_coding_plan() {
        let secret = "zcode-credential-fallback:win32:C:\\Users\\Demo:Demo";
        let env_api_key = encrypt_test_envelope("zai_live_key_12345", secret);
        let env_jwt = encrypt_test_envelope("eyJhbGciOi.test.jwt", secret);
        let env_profile = encrypt_test_envelope(r#"{"user_id":"uid_99"}"#, secret);

        assert_eq!(
            decrypt_zcode_credential(&env_api_key, secret).as_deref(),
            Some("zai_live_key_12345")
        );
        assert!(decrypt_zcode_credential(&env_api_key, "wrong-secret").is_none());

        let tmp = std::env::temp_dir().join(format!(
            "lingoball_zcode_test_{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            tmp.join("setting.json"),
            r#"{"providerFamilyDomain":"zai","providerFamilyConnectionSelections":{"zai":{"kind":"individual-coding-plan"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("config.json"),
            r#"{"provider":{"builtin:zai-coding-plan":{"enabled":true,"options":{}}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("telemetry-state.json"),
            r#"{"deviceMid":"dev-mid-42"}"#,
        )
        .unwrap();
        let cred_json = serde_json::json!({
            "zcodejwttoken": env_jwt,
            "oauth:zai:user_info": env_profile,
            "account-provider:coding-plan:account:zai-individual-coding-plan:account:uid_99:api-key": env_api_key,
        });
        fs::write(
            tmp.join("credentials.json"),
            serde_json::to_string(&cred_json).unwrap(),
        )
        .unwrap();

        let disc = discover_zcode_connection_in_dir(&tmp, secret);
        let _ = fs::remove_dir_all(&tmp);

        assert_eq!(disc.kind, ZcodeConnectionKind::CodingQuota);
        assert_eq!(disc.family, "zai");
        assert!(disc.entitled);
        assert_eq!(disc.credential_token.as_deref(), Some("zai_live_key_12345"));
        assert_eq!(disc.billing_jwt.as_deref(), Some("eyJhbGciOi.test.jwt"));
        assert_eq!(disc.device_mid.as_deref(), Some("dev-mid-42"));
    }

    #[test]
    fn discovers_bigmodel_coding_plan_with_oauth_identity_falling_back_to_mirror_api_key() {
        let secret = "zcode-credential-fallback:win32:C:\\Users\\Demo:Demo";
        let env_jwt = encrypt_test_envelope("eyJhbGciOi.test.jwt", secret);
        let env_profile = encrypt_test_envelope(
            r#"{"id":"e2e-synthetic-user-01","username":"tester","displayName":"Tester"}"#,
            secret,
        );

        let tmp = std::env::temp_dir().join(format!(
            "lingoball_zcode_coding_plan_test_{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            tmp.join("setting.json"),
            r#"{
                "providerFamilyDomain": "bigmodel",
                "providerFamilyConnectionSelections": {
                    "bigmodel": { "kind": "coding-plan", "providerId": "builtin:bigmodel-coding-plan" }
                },
                "modelProviderFamilySelectedKeys": {
                    "bigmodel": "coding-plan:builtin:bigmodel-coding-plan"
                }
            }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("config.json"),
            r#"{"provider":{"builtin:bigmodel-coding-plan":{"enabled":true,"options":{"apiKey":"sk-mirror-test-key"}}}}"#,
        )
        .unwrap();
        let cred_json = serde_json::json!({
            "zcodejwttoken": env_jwt,
            "oauth:bigmodel:user_info": env_profile,
        });
        fs::write(
            tmp.join("credentials.json"),
            serde_json::to_string(&cred_json).unwrap(),
        )
        .unwrap();

        let disc = discover_zcode_connection_in_dir(&tmp, secret);
        assert_eq!(disc.kind, ZcodeConnectionKind::CodingQuota);
        assert_eq!(disc.family, "bigmodel");
        assert_eq!(disc.provider_id, "builtin:bigmodel-coding-plan");
        assert!(disc.entitled);
        assert_eq!(disc.reason, None);
        assert_eq!(disc.credential_token.as_deref(), Some("sk-mirror-test-key"));

        // Without mirror_api_key either, it must report coding_plan_key_missing
        fs::write(
            tmp.join("config.json"),
            r#"{"provider":{"builtin:bigmodel-coding-plan":{"enabled":true,"options":{}}}}"#,
        )
        .unwrap();
        let missing = discover_zcode_connection_in_dir(&tmp, secret);
        let _ = fs::remove_dir_all(&tmp);
        assert!(!missing.entitled);
        assert_eq!(missing.reason.as_deref(), Some("coding_plan_key_missing"));
    }

    #[test]
    fn selected_provider_id_falls_back_when_kind_unrecognized() {
        let s_with_pid = serde_json::json!({
            "providerFamilyConnectionSelections": {
                "bigmodel": { "kind": "custom-other", "providerId": "builtin:bigmodel-coding-plan" }
            }
        });
        assert_eq!(
            selected_provider_id(&s_with_pid, "bigmodel"),
            "builtin:bigmodel-coding-plan"
        );

        let s_with_selected_key = serde_json::json!({
            "providerFamilyConnectionSelections": {
                "zai": { "kind": "custom-other" }
            },
            "modelProviderFamilySelectedKeys": {
                "zai": "coding-plan:builtin:zai-coding-plan"
            }
        });
        assert_eq!(
            selected_provider_id(&s_with_selected_key, "zai"),
            "builtin:zai-coding-plan"
        );
    }

    #[test]
    fn default_credential_secret_uses_zcode_data_base_dir_not_raw_home() {
        let custom_base = PathBuf::from("/custom/zcode_sandbox_dir");
        let sec = default_credential_secret_from_base(Some(custom_base.as_path()), "win32", "tester");
        assert_eq!(
            sec.as_deref(),
            Some("zcode-credential-fallback:win32:/custom/zcode_sandbox_dir:tester")
        );
        assert!(default_credential_secret_from_base(None, "win32", "tester").is_none());
    }
}
