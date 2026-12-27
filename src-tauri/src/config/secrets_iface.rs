//! 密钥模型、`SecretsStore` 抽象接口、Windows DPAPI 与系统 Keyring 持久化及轮换逻辑。

use super::paths::AppDataPaths;
use crate::crypto_util::random_bytes;
use crate::AppError;
use base64::Engine as _;
#[cfg(windows)]
use axon_core::atomic_write_bytes;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
#[cfg(windows)]
use std::fs;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthClientRecord {
    pub client_id: String,
    pub name: String,
    pub token_hash: String,
    pub read_only: bool,
    pub expires_at_unix: u64,
}

impl fmt::Debug for OAuthClientRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthClientRecord")
            .field("client_id", &self.client_id)
            .field("name", &self.name)
            .field("token_hash", &"[REDACTED]")
            .field("read_only", &self.read_only)
            .field("expires_at_unix", &self.expires_at_unix)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SecretsBundle {
    pub mcp_token: String,
    pub ngrok_authtoken: Option<String>,
    pub cloudflare_token: Option<String>,
    pub custom_token: Option<String>,
    pub oauth_clients: Vec<OAuthClientRecord>,
    #[serde(default)]
    pub gemini_token_hash: Option<String>,
    #[serde(default)]
    pub pinky_agent_token: Option<String>,
    #[serde(default)]
    pub webquota_local_key: Option<String>,
    #[serde(default)]
    pub webquota_remote_key: Option<String>,
    #[serde(default)]
    pub webquota_gateway_api_key: Option<String>,
    #[serde(default)]
    pub webquota_admin_token: Option<String>,
}

impl fmt::Debug for SecretsBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn redact_opt(v: &Option<String>) -> Option<&'static str> {
            v.as_ref().map(|_| "[REDACTED]")
        }
        f.debug_struct("SecretsBundle")
            .field("mcp_token", &"[REDACTED]")
            .field("ngrok_authtoken", &redact_opt(&self.ngrok_authtoken))
            .field("cloudflare_token", &redact_opt(&self.cloudflare_token))
            .field("custom_token", &redact_opt(&self.custom_token))
            .field("oauth_clients", &self.oauth_clients)
            .field("gemini_token_hash", &redact_opt(&self.gemini_token_hash))
            .field("pinky_agent_token", &redact_opt(&self.pinky_agent_token))
            .field("webquota_local_key", &redact_opt(&self.webquota_local_key))
            .field("webquota_remote_key", &redact_opt(&self.webquota_remote_key))
            .field(
                "webquota_gateway_api_key",
                &redact_opt(&self.webquota_gateway_api_key),
            )
            .field(
                "webquota_admin_token",
                &redact_opt(&self.webquota_admin_token),
            )
            .finish()
    }
}

pub fn ensure_webquota_secrets(bundle: &mut SecretsBundle) -> bool {
    fn gen_hex_256bit() -> String {
        let mut bytes = [0u8; 32];
        random_bytes(&mut bytes);
        crate::crypto_util::hex_encode(&bytes)
    }

    let mut changed = false;
    for slot in [
        &mut bundle.webquota_local_key,
        &mut bundle.webquota_remote_key,
        &mut bundle.webquota_gateway_api_key,
        &mut bundle.webquota_admin_token,
    ] {
        let missing = slot
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if missing {
            *slot = Some(gen_hex_256bit());
            changed = true;
        }
    }
    changed
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLimitCredential {
    pub secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default = "default_cred_source")]
    pub source: String,
}

fn default_cred_source() -> String {
    "manual".to_string()
}

impl fmt::Debug for StoredLimitCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredLimitCredential")
            .field("secret", &"[REDACTED]")
            .field("base_url", &self.base_url)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRelayRecord {
    pub id: String,
    pub name: String,
    #[serde(default = "default_relay_protocol")]
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    #[serde(default)]
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_score: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_ms: Option<u64>,
}

fn default_relay_protocol() -> String {
    "auto".to_string()
}

impl fmt::Debug for SavedRelayRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedRelayRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("api_key", &"[REDACTED]")
            .field("default_model", &self.default_model)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRelayInfo {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub key_masked: String,
    pub default_model: String,
    pub last_verdict: Option<String>,
    pub last_score: Option<u32>,
    pub last_model: Option<String>,
    pub last_checked_ms: Option<u64>,
}

pub fn mask_relay_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}••••{}", head, tail)
}

impl SavedRelayRecord {
    pub fn to_info(&self) -> SavedRelayInfo {
        SavedRelayInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            protocol: self.protocol.clone(),
            base_url: self.base_url.clone(),
            key_masked: mask_relay_key(&self.api_key),
            default_model: self.default_model.clone(),
            last_verdict: self.last_verdict.clone(),
            last_score: self.last_score,
            last_model: self.last_model.clone(),
            last_checked_ms: self.last_checked_ms,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct SecretsEnvelope {
    #[serde(flatten)]
    bundle: SecretsBundle,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    limit_credentials: HashMap<String, StoredLimitCredential>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_relays: Vec<SavedRelayRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretsLoadError {
    #[error("secrets store not found")]
    NotFound,
    #[error("secrets decryption failed; re-authentication required: {0}")]
    DecryptFailedReauthRequired(String),
    #[error("secrets io error: {0}")]
    Io(String),
}

pub trait SecretsStore: Send + Sync {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError>;
    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError>;

    fn backup_unreadable(&self) {}

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        Ok(HashMap::new())
    }

    fn save_limit_credentials(
        &self,
        _creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        Ok(Vec::new())
    }

    fn save_saved_relays(&self, _relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        Ok(())
    }
}

pub fn generate_mcp_token_192bit() -> String {
    let mut bytes = [0u8; 24];
    random_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn fresh_default_bundle() -> SecretsBundle {
    SecretsBundle {
        mcp_token: generate_mcp_token_192bit(),
        ..Default::default()
    }
}

pub fn default_secrets_store(paths: &AppDataPaths) -> Arc<dyn SecretsStore> {
    #[cfg(windows)]
    {
        Arc::new(WindowsDpapiSecretsStore {
            secrets_file: paths.secrets_file.clone(),
        })
    }
    #[cfg(not(windows))]
    {
        if cfg!(test)
            || (cfg!(debug_assertions)
                && std::env::var_os("AXON_TEST_FILE_KEYRING").is_some())
        {
            return Arc::new(KeyringStoreWithBackend {
                backend: TestFileKeyringBackend {
                    path: paths.secrets_file.clone(),
                },
            });
        }
        Arc::new(KeyringSecretsStore::new(
            "com.axon.desktop",
            "secrets_bundle",
        ))
    }
}

pub fn load_or_rotate_secrets(store: &dyn SecretsStore) -> Result<(SecretsBundle, bool), AppError> {
    match store.load() {
        Ok(bundle) => Ok((bundle, false)),
        Err(SecretsLoadError::NotFound) => {
            let bundle = fresh_default_bundle();
            store.save(&bundle)?;
            Ok((bundle, false))
        }
        Err(SecretsLoadError::DecryptFailedReauthRequired(_)) => {
            store.backup_unreadable();
            let bundle = fresh_default_bundle();
            store.save(&bundle)?;
            Ok((bundle, true))
        }
        Err(SecretsLoadError::Io(msg)) => Err(AppError::Io(msg)),
    }
}

static SECRETS_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn map_prev_for_strict_update(
    res: Result<SecretsEnvelope, SecretsLoadError>,
    unreadable_prefix: &str,
) -> Result<Option<SecretsEnvelope>, AppError> {
    match res {
        Ok(env) => Ok(Some(env)),
        Err(SecretsLoadError::NotFound) => Ok(None),
        Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => {
            Err(AppError::Config(format!("{}: {}", unreadable_prefix, msg)))
        }
        Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
    }
}

#[cfg(windows)]
struct WindowsDpapiSecretsStore {
    secrets_file: PathBuf,
}

#[cfg(windows)]
impl WindowsDpapiSecretsStore {
    fn load_envelope(&self) -> Result<SecretsEnvelope, SecretsLoadError> {
        if !self.secrets_file.exists() {
            return Err(SecretsLoadError::NotFound);
        }
        let ciphertext =
            fs::read(&self.secrets_file).map_err(|e| SecretsLoadError::Io(e.to_string()))?;
        if ciphertext.is_empty() {
            return Err(SecretsLoadError::DecryptFailedReauthRequired(
                "empty secrets blob".into(),
            ));
        }
        let plaintext = crate::crypto_util::dpapi_unprotect(&ciphertext).map_err(|err| {
            SecretsLoadError::DecryptFailedReauthRequired(format!("DPAPI unprotect failed: {}", err))
        })?;
        serde_json::from_slice::<SecretsEnvelope>(&plaintext).map_err(|_| {
            SecretsLoadError::DecryptFailedReauthRequired("invalid decrypted secrets payload".into())
        })
    }

    fn save_envelope(&self, env: &SecretsEnvelope) -> Result<(), AppError> {
        let plaintext = serde_json::to_vec(env)?;
        let ciphertext = crate::crypto_util::dpapi_protect(&plaintext)
            .map_err(|e| AppError::Config(format!("DPAPI protect failed: {}", e)))?;
        atomic_write_bytes(&self.secrets_file, &ciphertext)
    }
}

#[cfg(windows)]
impl SecretsStore for WindowsDpapiSecretsStore {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.load_envelope()?.bundle)
    }

    fn backup_unreadable(&self) {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if self.secrets_file.is_file() {
            let ts = crate::infra::time::now_unix_secs();
            let bak = self.secrets_file.with_extension(format!("enc.bak.{}", ts));
            let _ = fs::copy(&self.secrets_file, &bak);
        }
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = match self.load_envelope() {
            Ok(env) => Some(env),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => {
                None
            }
            Err(SecretsLoadError::Io(e)) => return Err(AppError::Io(e)),
        };
        self.save_envelope(&SecretsEnvelope {
            bundle: bundle.clone(),
            limit_credentials: prev
                .as_ref()
                .map(|e| e.limit_credentials.clone())
                .unwrap_or_default(),
            saved_relays: prev.map(|e| e.saved_relays).unwrap_or_default(),
        })
    }

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.limit_credentials),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => {
                Ok(HashMap::new())
            }
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_limit_credentials(
        &self,
        creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = map_prev_for_strict_update(
            self.load_envelope(),
            "refusing to overwrite unreadable secrets vault",
        )?;
        self.save_envelope(&SecretsEnvelope {
            bundle: prev
                .as_ref()
                .map(|e| e.bundle.clone())
                .unwrap_or_else(fresh_default_bundle),
            limit_credentials: creds.clone(),
            saved_relays: prev.map(|e| e.saved_relays).unwrap_or_default(),
        })
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.saved_relays),
            Err(SecretsLoadError::NotFound | SecretsLoadError::DecryptFailedReauthRequired(_)) => {
                Ok(Vec::new())
            }
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_saved_relays(&self, relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = map_prev_for_strict_update(
            self.load_envelope(),
            "refusing to overwrite unreadable secrets vault",
        )?;
        self.save_envelope(&SecretsEnvelope {
            bundle: prev
                .as_ref()
                .map(|e| e.bundle.clone())
                .unwrap_or_else(fresh_default_bundle),
            limit_credentials: prev.map(|e| e.limit_credentials).unwrap_or_default(),
            saved_relays: relays.to_vec(),
        })
    }
}

#[cfg(not(windows))]
type KeyringSecretsStore = KeyringStoreWithBackend<OsKeyringBackend>;

#[cfg(not(windows))]
impl KeyringSecretsStore {
    fn new(service: &'static str, user: &'static str) -> Self {
        Self {
            backend: OsKeyringBackend { service, user },
        }
    }
}

#[cfg(not(windows))]
struct TestFileKeyringBackend {
    path: std::path::PathBuf,
}

#[cfg(not(windows))]
impl KeyringBackend for TestFileKeyringBackend {
    fn get_secret(&self) -> Result<String, SecretsLoadError> {
        match std::fs::read_to_string(&self.path) {
            Ok(raw) => Ok(raw),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(SecretsLoadError::NotFound),
            Err(e) => Err(SecretsLoadError::Io(e.to_string())),
        }
    }

    fn set_secret(&self, raw: &str) -> Result<(), AppError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::Io(e.to_string()))?;
        }
        axon_core::atomic_write_bytes(&self.path, raw.as_bytes())
            .map_err(|e| AppError::Io(e.to_string()))
    }
}

#[cfg(not(windows))]
struct OsKeyringBackend {
    service: &'static str,
    user: &'static str,
}

#[cfg(any(not(windows), test))]
pub(super) trait KeyringBackend: Send + Sync {
    fn get_secret(&self) -> Result<String, SecretsLoadError>;
    fn set_secret(&self, raw: &str) -> Result<(), AppError>;
}

#[cfg(not(windows))]
impl KeyringBackend for OsKeyringBackend {
    fn get_secret(&self) -> Result<String, SecretsLoadError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| SecretsLoadError::Io(e.to_string()))?;
        match entry.get_password() {
            Ok(raw) => Ok(raw),
            Err(keyring::Error::NoEntry) => Err(SecretsLoadError::NotFound),
            Err(e) => Err(SecretsLoadError::Io(e.to_string())),
        }
    }

    fn set_secret(&self, raw: &str) -> Result<(), AppError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| AppError::Config(format!("keyring entry error: {}", e)))?;
        entry
            .set_password(raw)
            .map_err(|e| AppError::Config(format!("keyring save error: {}", e)))
    }
}

#[cfg(any(not(windows), test))]
pub(super) struct KeyringStoreWithBackend<B: KeyringBackend> {
    pub(super) backend: B,
}

#[cfg(any(not(windows), test))]
impl<B: KeyringBackend> KeyringStoreWithBackend<B> {
    fn load_envelope(&self) -> Result<SecretsEnvelope, SecretsLoadError> {
        let raw = self.backend.get_secret()?;
        serde_json::from_slice::<SecretsEnvelope>(raw.as_bytes()).map_err(|_| {
            SecretsLoadError::DecryptFailedReauthRequired("corrupted keyring payload".into())
        })
    }

    fn save_envelope(&self, env: &SecretsEnvelope) -> Result<(), AppError> {
        let raw = serde_json::to_string(env)?;
        self.backend.set_secret(&raw)
    }
}

#[cfg(any(not(windows), test))]
impl<B: KeyringBackend> SecretsStore for KeyringStoreWithBackend<B> {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.load_envelope()?.bundle)
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = map_prev_for_strict_update(
            self.load_envelope(),
            "refusing to overwrite unreadable keyring secrets",
        )?;
        self.save_envelope(&SecretsEnvelope {
            bundle: bundle.clone(),
            limit_credentials: prev
                .as_ref()
                .map(|e| e.limit_credentials.clone())
                .unwrap_or_default(),
            saved_relays: prev.map(|e| e.saved_relays).unwrap_or_default(),
        })
    }

    fn load_limit_credentials(&self) -> Result<HashMap<String, StoredLimitCredential>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.limit_credentials),
            Err(SecretsLoadError::NotFound) => Ok(HashMap::new()),
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => Err(AppError::Config(msg)),
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_limit_credentials(
        &self,
        creds: &HashMap<String, StoredLimitCredential>,
    ) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = map_prev_for_strict_update(
            self.load_envelope(),
            "refusing to overwrite unreadable keyring secrets",
        )?;
        self.save_envelope(&SecretsEnvelope {
            bundle: prev
                .as_ref()
                .map(|e| e.bundle.clone())
                .unwrap_or_else(fresh_default_bundle),
            limit_credentials: creds.clone(),
            saved_relays: prev.map(|e| e.saved_relays).unwrap_or_default(),
        })
    }

    fn load_saved_relays(&self) -> Result<Vec<SavedRelayRecord>, AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match self.load_envelope() {
            Ok(env) => Ok(env.saved_relays),
            Err(SecretsLoadError::NotFound) => Ok(Vec::new()),
            Err(SecretsLoadError::DecryptFailedReauthRequired(msg)) => Err(AppError::Config(msg)),
            Err(SecretsLoadError::Io(e)) => Err(AppError::Io(e)),
        }
    }

    fn save_saved_relays(&self, relays: &[SavedRelayRecord]) -> Result<(), AppError> {
        let _io_guard = SECRETS_IO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = map_prev_for_strict_update(
            self.load_envelope(),
            "refusing to overwrite unreadable keyring secrets",
        )?;
        self.save_envelope(&SecretsEnvelope {
            bundle: prev
                .as_ref()
                .map(|e| e.bundle.clone())
                .unwrap_or_else(fresh_default_bundle),
            limit_credentials: prev.map(|e| e.limit_credentials).unwrap_or_default(),
            saved_relays: relays.to_vec(),
        })
    }
}
