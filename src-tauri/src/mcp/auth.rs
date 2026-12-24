use crate::config::{
    generate_mcp_token_192bit, OAuthClientRecord, SecretsBundle, SecretsStore,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::net::Ipv6Addr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

type UnauthorizedCb = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedAuthority {
    host: String,
    port: Option<u16>,
    is_https: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AllowedTunnelTarget {
    host: String,
    port: Option<u16>,
    is_https: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthResult {
    pub authorized: bool,
    pub read_only_scope: bool,
    pub client_id: Option<String>,
    pub client_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorsDecision {
    AllowLocal,
    AllowTunnelCors,
    RejectDnsRebinding(&'static str),
    Unauthorized,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedOAuthToken {
    pub access_token: String,
    pub client_id: String,
    pub read_only: bool,
    pub expires_in: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredOAuthClient {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub created_at_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OAuthError {
    #[error("OAuth pairing window is closed")]
    WindowClosed,
    #[error("invalid 6-digit pairing PIN")]
    InvalidPin,
    #[error("user rejected desktop pairing confirmation")]
    UserRejected,
    #[error("OAuth pairing window expired")]
    Expired,
    #[error("invalid OAuth client or redirect_uri")]
    InvalidClientOrRedirect,
    #[error("invalid or unsupported PKCE challenge")]
    InvalidPkce,
    #[error("invalid or expired authorization code")]
    InvalidAuthCode,
    #[error("invalid OAuth request: {0}")]
    InvalidRequest(String),
}

struct PairingWindow {
    pin: String,
    expires_at_unix: u64,
    wrong_attempts: u8,
}

struct PendingAuthTx {
    client_id: String,
    client_name: String,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    resource_path: Option<String>,
    expires_at_unix: u64,
}

struct IssuedAuthCode {
    client_id: String,
    client_name: String,
    redirect_uri: String,
    code_challenge: String,
    read_only: bool,
    resource_path: Option<String>,
    expires_at_unix: u64,
}

struct OAuthInner {
    window: Option<PairingWindow>,
    clients: Vec<OAuthClientRecord>,
    registered_clients: Vec<RegisteredOAuthClient>,
    pending_txs: HashMap<String, PendingAuthTx>,
    auth_codes: HashMap<String, IssuedAuthCode>,
    token_resources: HashMap<String, String>,
}

#[derive(Clone)]
pub struct OAuthPairingState {
    inner: Arc<Mutex<OAuthInner>>,
    secrets_store: Option<Arc<dyn SecretsStore>>,
    secrets_bundle: Option<Arc<Mutex<SecretsBundle>>>,
}

impl OAuthPairingState {
    pub fn new(
        initial_clients: Vec<OAuthClientRecord>,
        secrets_store: Option<Arc<dyn SecretsStore>>,
        secrets_bundle: Option<Arc<Mutex<SecretsBundle>>>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(OAuthInner {
                window: None,
                clients: initial_clients,
                registered_clients: Vec::new(),
                pending_txs: HashMap::new(),
                auth_codes: HashMap::new(),
                token_resources: HashMap::new(),
            })),
            secrets_store,
            secrets_bundle,
        }
    }

    pub fn register_client(
        &self,
        client_name: Option<&str>,
        redirect_uris: Vec<String>,
        grant_types: Option<Vec<String>>,
        response_types: Option<Vec<String>>,
        token_endpoint_auth_method: Option<&str>,
    ) -> Result<RegisteredOAuthClient, OAuthError> {
        if !self.is_window_open() {
            return Err(OAuthError::WindowClosed);
        }
        if redirect_uris.is_empty() || redirect_uris.len() > 8 {
            return Err(OAuthError::InvalidClientOrRedirect);
        }
        for uri in &redirect_uris {
            if !is_valid_oauth_redirect_uri(uri) {
                return Err(OAuthError::InvalidClientOrRedirect);
            }
        }
        if let Some(method) = token_endpoint_auth_method {
            if method.trim() != "none" {
                return Err(OAuthError::InvalidRequest(
                    "token_endpoint_auth_method must be 'none'".into(),
                ));
            }
        }
        if let Some(gts) = grant_types {
            if gts.is_empty()
                || !gts.iter().any(|g| g == "authorization_code")
                || gts.iter().any(|g| g != "authorization_code")
            {
                return Err(OAuthError::InvalidRequest(
                    "grant_types must only contain 'authorization_code'".into(),
                ));
            }
        }
        if let Some(rts) = response_types {
            if rts.is_empty() || rts.iter().any(|r| r != "code") {
                return Err(OAuthError::InvalidRequest(
                    "response_types must only contain 'code'".into(),
                ));
            }
        }
        let clean_name = client_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect::<String>())
            .unwrap_or_else(|| "oauth-client".to_string());
        let reg = RegisteredOAuthClient {
            client_id: uuid::Uuid::new_v4().to_string(),
            client_name: clean_name,
            redirect_uris,
            created_at_unix: now_unix_secs(),
        };
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.registered_clients.len() >= 32 {
            guard.registered_clients.remove(0);
        }
        guard.registered_clients.push(reg.clone());
        Ok(reg)
    }

    pub fn begin_authorize_tx(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        state: Option<String>,
    ) -> Result<(String, String), OAuthError> {
        self.begin_authorize_tx_with_resource(
            client_id,
            redirect_uri,
            code_challenge,
            code_challenge_method,
            state,
            None,
        )
    }

    pub fn begin_authorize_tx_with_resource(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        state: Option<String>,
        resource: Option<&str>,
    ) -> Result<(String, String), OAuthError> {
        if !self.is_window_open() {
            return Err(OAuthError::WindowClosed);
        }
        if code_challenge_method != "S256" || !is_valid_pkce_challenge(code_challenge) {
            return Err(OAuthError::InvalidPkce);
        }
        let resource_path = match resource.map(str::trim).filter(|s| !s.is_empty()) {
            Some(r) => Some(normalize_resource_path(r)?),
            None => None,
        };
        let now = now_unix_secs();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(client) = guard
            .registered_clients
            .iter()
            .find(|c| c.client_id == client_id)
            .cloned()
        else {
            return Err(OAuthError::InvalidClientOrRedirect);
        };
        if !client.redirect_uris.iter().any(|u| u == redirect_uri) {
            return Err(OAuthError::InvalidClientOrRedirect);
        }
        guard.pending_txs.retain(|_, tx| tx.expires_at_unix > now);
        if guard.pending_txs.len() >= 32 {
            guard.pending_txs.clear();
        }
        let tx_id = generate_mcp_token_192bit();
        guard.pending_txs.insert(
            tx_id.clone(),
            PendingAuthTx {
                client_id: client.client_id,
                client_name: client.client_name.clone(),
                redirect_uri: redirect_uri.to_string(),
                code_challenge: code_challenge.to_string(),
                state,
                resource_path,
                expires_at_unix: now.saturating_add(300),
            },
        );
        Ok((tx_id, client.client_name))
    }

    pub async fn issue_auth_code_for_tx<F, Fut>(
        &self,
        tx_id: &str,
        pin: &str,
        read_only: bool,
        confirm_desktop: F,
    ) -> Result<(String, String, Option<String>), OAuthError>
    where
        F: FnOnce(String, bool) -> Fut,
        Fut: Future<Output = bool>,
    {
        let (client_id, client_name, redirect_uri, code_challenge, state, resource_path) = {
            let now = now_unix_secs();
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.pending_txs.retain(|_, tx| tx.expires_at_unix > now);
            let Some(tx) = guard.pending_txs.get(tx_id) else {
                return Err(OAuthError::InvalidRequest(
                    "invalid or expired authorization transaction".into(),
                ));
            };
            let tx_tuple = (
                tx.client_id.clone(),
                tx.client_name.clone(),
                tx.redirect_uri.clone(),
                tx.code_challenge.clone(),
                tx.state.clone(),
                tx.resource_path.clone(),
            );
            let Some(ref mut win) = guard.window else {
                return Err(OAuthError::WindowClosed);
            };
            if now >= win.expires_at_unix {
                guard.window = None;
                return Err(OAuthError::Expired);
            }
            if !ct_str_eq(&win.pin, pin.trim()) {
                win.wrong_attempts = win.wrong_attempts.saturating_add(1);
                if win.wrong_attempts >= 3 {
                    guard.window = None;
                }
                return Err(OAuthError::InvalidPin);
            }
            tx_tuple
        };

        if !confirm_desktop(client_name.clone(), read_only).await {
            return Err(OAuthError::UserRejected);
        }

        let code = generate_mcp_token_192bit();
        let now = now_unix_secs();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.window.is_none() {
            return Err(OAuthError::WindowClosed);
        }
        if guard.pending_txs.remove(tx_id).is_none() {
            return Err(OAuthError::InvalidRequest(
                "authorization transaction already consumed".into(),
            ));
        }
        guard.window = None;
        guard.auth_codes.retain(|_, c| c.expires_at_unix > now);
        if guard.auth_codes.len() >= 32 {
            guard.auth_codes.clear();
        }
        guard.auth_codes.insert(
            code.clone(),
            IssuedAuthCode {
                client_id,
                client_name,
                redirect_uri: redirect_uri.clone(),
                code_challenge,
                read_only,
                resource_path,
                expires_at_unix: now.saturating_add(120),
            },
        );
        Ok((code, redirect_uri, state))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn issue_auth_code_direct<F, Fut>(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        pin: &str,
        read_only: bool,
        state: Option<String>,
        confirm_desktop: F,
    ) -> Result<(String, String, Option<String>), OAuthError>
    where
        F: FnOnce(String, bool) -> Fut,
        Fut: Future<Output = bool>,
    {
        self.issue_auth_code_direct_with_resource(
            client_id,
            redirect_uri,
            code_challenge,
            code_challenge_method,
            pin,
            read_only,
            state,
            None,
            confirm_desktop,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn issue_auth_code_direct_with_resource<F, Fut>(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        pin: &str,
        read_only: bool,
        state: Option<String>,
        resource: Option<&str>,
        confirm_desktop: F,
    ) -> Result<(String, String, Option<String>), OAuthError>
    where
        F: FnOnce(String, bool) -> Fut,
        Fut: Future<Output = bool>,
    {
        let (tx_id, _) = self.begin_authorize_tx_with_resource(
            client_id,
            redirect_uri,
            code_challenge,
            code_challenge_method,
            state,
            resource,
        )?;
        self.issue_auth_code_for_tx(&tx_id, pin, read_only, confirm_desktop)
            .await
    }

    pub fn exchange_auth_code(
        &self,
        code: &str,
        client_id: &str,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<IssuedOAuthToken, OAuthError> {
        self.exchange_auth_code_with_resource(code, client_id, redirect_uri, code_verifier, None)
    }

    pub fn exchange_auth_code_with_resource(
        &self,
        code: &str,
        client_id: &str,
        redirect_uri: &str,
        code_verifier: &str,
        resource: Option<&str>,
    ) -> Result<IssuedOAuthToken, OAuthError> {
        if !is_valid_pkce_verifier(code_verifier) {
            return Err(OAuthError::InvalidPkce);
        }
        let req_resource = match resource.map(str::trim).filter(|s| !s.is_empty()) {
            Some(r) => Some(normalize_resource_path(r)?),
            None => None,
        };
        let now = now_unix_secs();
        let entry = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.auth_codes.retain(|_, c| c.expires_at_unix > now);
            let Some(entry) = guard.auth_codes.remove(code.trim()) else {
                return Err(OAuthError::InvalidAuthCode);
            };
            entry
        };
        if now >= entry.expires_at_unix
            || entry.client_id != client_id.trim()
            || entry.redirect_uri != redirect_uri
        {
            return Err(OAuthError::InvalidAuthCode);
        }
        let computed = compute_pkce_s256(code_verifier);
        if !ct_str_eq(&computed, &entry.code_challenge) {
            return Err(OAuthError::InvalidPkce);
        }
        if let (Some(auth_res), Some(tok_res)) = (&entry.resource_path, &req_resource) {
            if !resource_paths_match(auth_res, tok_res) {
                return Err(OAuthError::InvalidRequest(
                    "OAuth RFC 8707 resource mismatch".into(),
                ));
            }
        }
        let bound_resource = req_resource.or(entry.resource_path);

        let access_token = generate_mcp_token_192bit();
        let token_hash = sha256_hex(access_token.as_bytes());
        let expires_in = 30 * 24 * 3600;
        let expires_at_unix = now.saturating_add(expires_in);
        let record = OAuthClientRecord {
            client_id: entry.client_id.clone(),
            name: entry.client_name,
            token_hash: token_hash.clone(),
            read_only: entry.read_only,
            expires_at_unix,
        };
        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(res_path) = bound_resource {
                guard.token_resources.insert(token_hash, res_path);
            }
            guard.clients.push(record);
            guard.clients.clone()
        };
        self.persist_clients(&snapshot);
        Ok(IssuedOAuthToken {
            access_token,
            client_id: entry.client_id,
            read_only: entry.read_only,
            expires_in,
        })
    }

    pub fn start_pairing_window(&self, ttl_secs: u64) -> String {
        let ttl = ttl_secs.clamp(30, 600);
        let pin_num: u32 = crate::crypto_util::random_u32_range(0, 1_000_000);
        let pin = format!("{:06}", pin_num);
        let expires_at_unix = now_unix_secs().saturating_add(ttl);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.window = Some(PairingWindow {
            pin: pin.clone(),
            expires_at_unix,
            wrong_attempts: 0,
        });
        pin
    }

    pub fn is_window_open(&self) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(ref win) = guard.window else {
            return false;
        };
        if now_unix_secs() >= win.expires_at_unix || win.wrong_attempts >= 3 {
            guard.window = None;
            return false;
        }
        true
    }

    pub async fn submit_authorize<F, Fut>(
        &self,
        pin: &str,
        client_name: &str,
        read_only: bool,
        confirm_desktop: F,
    ) -> Result<IssuedOAuthToken, OAuthError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = bool>,
    {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let Some(ref mut win) = guard.window else {
                return Err(OAuthError::WindowClosed);
            };
            if now_unix_secs() >= win.expires_at_unix {
                guard.window = None;
                return Err(OAuthError::Expired);
            }
            if !ct_str_eq(&win.pin, pin.trim()) {
                win.wrong_attempts = win.wrong_attempts.saturating_add(1);
                if win.wrong_attempts >= 3 {
                    guard.window = None;
                }
                return Err(OAuthError::InvalidPin);
            }
        }

        if !confirm_desktop().await {
            return Err(OAuthError::UserRejected);
        }

        let access_token = generate_mcp_token_192bit();
        let token_hash = sha256_hex(access_token.as_bytes());
        let client_id = uuid::Uuid::new_v4().to_string();
        let expires_in = 30 * 24 * 3600;
        let expires_at_unix = now_unix_secs().saturating_add(expires_in);

        let record = OAuthClientRecord {
            client_id: client_id.clone(),
            name: if client_name.trim().is_empty() {
                "oauth-client".to_string()
            } else {
                client_name.trim().to_string()
            },
            token_hash,
            read_only,
            expires_at_unix,
        };

        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            // Re-verify window wasn't closed concurrently
            if guard.window.is_none() {
                return Err(OAuthError::WindowClosed);
            }
            guard.window = None;
            guard.clients.push(record);
            guard.clients.clone()
        };

        self.persist_clients(&snapshot);

        Ok(IssuedOAuthToken {
            access_token,
            client_id,
            read_only,
            expires_in,
        })
    }

    pub fn revoke_client(&self, client_id: &str) -> bool {
        let (removed, snapshot) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let before = guard.clients.len();
            guard.clients.retain(|c| c.client_id != client_id);
            (guard.clients.len() < before, guard.clients.clone())
        };
        if removed {
            self.persist_clients(&snapshot);
        }
        removed
    }

    pub fn list_clients(&self) -> Vec<OAuthClientRecord> {
        let now = now_unix_secs();
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .clients
            .iter()
            .filter(|c| c.expires_at_unix > now)
            .cloned()
            .collect()
    }

    fn verify_oauth_token_with_resource(
        &self,
        candidate: &str,
    ) -> Option<(String, bool, Option<String>)> {
        let cand_hash = sha256_hex(candidate.as_bytes());
        let now = now_unix_secs();
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for rec in &guard.clients {
            if rec.expires_at_unix > now && ct_str_eq(&rec.token_hash, &cand_hash) {
                let bound_res = guard.token_resources.get(&rec.token_hash).cloned();
                return Some((rec.client_id.clone(), rec.read_only, bound_res));
            }
        }
        None
    }

    fn persist_clients(&self, clients: &[OAuthClientRecord]) {
        if let (Some(store), Some(bundle_lock)) = (&self.secrets_store, &self.secrets_bundle) {
            let mut bundle = bundle_lock.lock().unwrap_or_else(|p| p.into_inner());
            bundle.oauth_clients = clients.to_vec();
            if let Err(err) = store.save(&bundle) {
                eprintln!("LingoHub oauth clients persist failed: {}", err);
            }
        }
    }
}

#[derive(Clone)]
pub struct AuthContext {
    master_token: Arc<Mutex<String>>,
    gemini_token_hash: Arc<Mutex<Option<String>>>,
    oauth: OAuthPairingState,
    secrets_store: Option<Arc<dyn SecretsStore>>,
    secrets_bundle: Option<Arc<Mutex<SecretsBundle>>>,
    allowed_tunnel_host: Arc<Mutex<Option<AllowedTunnelTarget>>>,
    auth_failures: Arc<Mutex<HashMap<String, Vec<u64>>>>,
    unauthorized_cb: Arc<Mutex<Option<UnauthorizedCb>>>,
}

impl AuthContext {
    pub fn new(
        mcp_token: String,
        initial_clients: Vec<OAuthClientRecord>,
        secrets_store: Option<Arc<dyn SecretsStore>>,
        secrets_bundle: Option<Arc<Mutex<SecretsBundle>>>,
    ) -> Self {
        let initial_gemini_hash = secrets_bundle
            .as_ref()
            .and_then(|b| b.lock().ok().and_then(|g| g.gemini_token_hash.clone()));
        Self {
            master_token: Arc::new(Mutex::new(mcp_token)),
            gemini_token_hash: Arc::new(Mutex::new(initial_gemini_hash)),
            oauth: OAuthPairingState::new(
                initial_clients,
                secrets_store.clone(),
                secrets_bundle.clone(),
            ),
            secrets_store,
            secrets_bundle,
            allowed_tunnel_host: Arc::new(Mutex::new(None)),
            auth_failures: Arc::new(Mutex::new(HashMap::new())),
            unauthorized_cb: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_allowed_tunnel_host(&self, host_or_url: Option<&str>) {
        let parsed = host_or_url
            .and_then(|raw| parse_authority(raw, true))
            .filter(|auth| !is_loopback_host(&auth.host))
            .map(|auth| {
                let effective_port = match (auth.is_https, auth.port) {
                    (Some(true), Some(443)) => None,
                    (Some(false), Some(80)) => None,
                    (_, p) => p,
                };
                AllowedTunnelTarget {
                    host: auth.host,
                    port: effective_port,
                    is_https: auth.is_https.unwrap_or(true),
                }
            });
        *self
            .allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = parsed;
    }

    pub fn has_active_tunnel(&self) -> bool {
        self.allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    pub fn matches_active_tunnel_host(&self, host: Option<&str>) -> bool {
        let Some(raw_host) = host.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let Some(req_auth) = parse_authority(raw_host, false) else {
            return false;
        };
        let guard = self
            .allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .as_ref()
            .is_some_and(|expected| host_matches_tunnel(&req_auth, expected))
    }

    pub fn set_unauthorized_callback(&self, cb: Option<UnauthorizedCb>) {
        *self
            .unauthorized_cb
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = cb;
    }

    pub fn notify_unauthorized(&self, path: &str) {
        let cb = self
            .unauthorized_cb
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(f) = cb {
            f(path);
        }
    }

    pub fn is_auth_rate_limited(&self, client_key: &str) -> bool {
        let now = now_unix_secs();
        let mut map = self.auth_failures.lock().unwrap_or_else(|p| p.into_inner());
        let Some(times) = map.get_mut(client_key) else {
            return false;
        };
        times.retain(|t| now.saturating_sub(*t) < 60);
        times.len() >= 15
    }

    pub fn record_auth_failure(&self, client_key: &str) -> bool {
        let now = now_unix_secs();
        let mut map = self.auth_failures.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() > 256 {
            map.retain(|_, v| {
                v.retain(|t| now.saturating_sub(*t) < 60);
                !v.is_empty()
            });
        }
        let times = map.entry(client_key.to_string()).or_default();
        times.retain(|t| now.saturating_sub(*t) < 60);
        times.push(now);
        times.len() >= 15
    }

    pub fn new_for_test(token: &str) -> Self {
        Self::new(token.to_string(), Vec::new(), None, None)
    }

    pub fn mcp_token(&self) -> String {
        self.master_token
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn rotate_mcp_token(&self, new_token: String) {
        let mut guard = self.master_token.lock().unwrap_or_else(|p| p.into_inner());
        *guard = new_token;
    }

    pub fn set_gemini_token_hash(&self, hash: Option<String>) {
        let cleaned = hash
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        *self
            .gemini_token_hash
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = cleaned;
    }

    pub fn has_gemini_token(&self) -> bool {
        self.gemini_token_hash
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Issues an independent revocable Gemini path token stored strictly as SHA-256 hash.
    /// Existing 192-bit `mcp_token` is never rotated or modified.
    pub fn issue_gemini_token(&self) -> String {
        let raw_token = generate_mcp_token_192bit();
        let hash = sha256_hex(raw_token.as_bytes());
        *self
            .gemini_token_hash
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(hash.clone());
        if let Some(ref bundle_lock) = self.secrets_bundle {
            let mut bundle = bundle_lock.lock().unwrap_or_else(|p| p.into_inner());
            bundle.gemini_token_hash = Some(hash);
            if let Some(ref store) = self.secrets_store {
                if let Err(err) = store.save(&bundle) {
                    eprintln!("LingoHub gemini token issue persist failed: {}", err);
                }
            }
        }
        raw_token
    }

    pub fn revoke_gemini_token(&self) {
        *self
            .gemini_token_hash
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        if let Some(ref bundle_lock) = self.secrets_bundle {
            let mut bundle = bundle_lock.lock().unwrap_or_else(|p| p.into_inner());
            bundle.gemini_token_hash = None;
            if let Some(ref store) = self.secrets_store {
                if let Err(err) = store.save(&bundle) {
                    eprintln!("LingoHub gemini token revoke persist failed: {}", err);
                }
            }
        }
    }

    pub fn oauth(&self) -> &OAuthPairingState {
        &self.oauth
    }

    fn collect_candidates<'a>(
        path_token: Option<&'a str>,
        auth_header: Option<&'a str>,
    ) -> Vec<&'a str> {
        let mut candidates: Vec<&'a str> = Vec::new();
        if let Some(pt) = path_token.map(str::trim).filter(|s| !s.is_empty()) {
            candidates.push(pt);
        }
        if let Some(ah) = auth_header.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(rest) = ah
                .strip_prefix("Bearer ")
                .or_else(|| ah.strip_prefix("bearer "))
            {
                let t = rest.trim();
                if !t.is_empty() {
                    candidates.push(t);
                }
            } else {
                candidates.push(ah);
            }
        }
        candidates
    }

    pub fn verify_bearer_or_path(
        &self,
        path_token: Option<&str>,
        auth_header: Option<&str>,
    ) -> AuthResult {
        self.verify_bearer_or_path_for_resource(path_token, auth_header, None)
    }

    pub fn verify_bearer_or_path_for_resource(
        &self,
        path_token: Option<&str>,
        auth_header: Option<&str>,
        request_resource_path: Option<&str>,
    ) -> AuthResult {
        let candidates = Self::collect_candidates(path_token, auth_header);
        let master = self.mcp_token();
        let gemini_hash_opt = self
            .gemini_token_hash
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        for cand in candidates {
            if ct_str_eq(&master, cand) {
                return AuthResult {
                    authorized: true,
                    read_only_scope: false,
                    client_id: None,
                    client_tag: Some("default".to_string()),
                };
            }
            if let Some(ref gem_hash) = gemini_hash_opt {
                let cand_hash = sha256_hex(cand.as_bytes());
                if ct_str_eq(gem_hash, &cand_hash) {
                    if request_resource_path
                        .is_some_and(|rp| !resource_paths_match("/mcp", rp))
                    {
                        return AuthResult {
                            authorized: false,
                            read_only_scope: false,
                            client_id: Some("gemini".to_string()),
                            client_tag: Some("gemini".to_string()),
                        };
                    }
                    return AuthResult {
                        authorized: true,
                        read_only_scope: false,
                        client_id: Some("gemini".to_string()),
                        client_tag: Some("gemini".to_string()),
                    };
                }
            }
            if let Some((client_id, read_only, bound_res)) =
                self.oauth.verify_oauth_token_with_resource(cand)
            {
                if let (Some(bound), Some(req_rp)) = (&bound_res, request_resource_path) {
                    if !resource_paths_match(bound, req_rp) {
                        return AuthResult {
                            authorized: false,
                            read_only_scope: read_only,
                            client_id: Some(client_id),
                            client_tag: None,
                        };
                    }
                }
                return AuthResult {
                    authorized: true,
                    read_only_scope: read_only,
                    client_id: Some(client_id.clone()),
                    client_tag: Some(format!("oauth:{}", client_id)),
                };
            }
        }

        AuthResult {
            authorized: false,
            read_only_scope: false,
            client_id: None,
            client_tag: None,
        }
    }

    pub fn is_token_forbidden_for_resource(
        &self,
        path_token: Option<&str>,
        auth_header: Option<&str>,
        request_resource_path: &str,
    ) -> bool {
        let general = self.verify_bearer_or_path_for_resource(path_token, auth_header, None);
        if !general.authorized {
            return false;
        }
        let scoped = self.verify_bearer_or_path_for_resource(
            path_token,
            auth_header,
            Some(request_resource_path),
        );
        !scoped.authorized
    }

    pub fn check_host_and_cors(
        &self,
        host: Option<&str>,
        origin: Option<&str>,
        _has_tunnel_fwd: bool,
        authed: bool,
    ) -> CorsDecision {
        // Rule 1: Missing or malformed Host header is always rejected.
        let Some(raw_host) = host.map(str::trim).filter(|s| !s.is_empty()) else {
            return CorsDecision::RejectDnsRebinding("missing Host header");
        };
        let Some(req_auth) = parse_authority(raw_host, false) else {
            return CorsDecision::RejectDnsRebinding("invalid Host header");
        };

        // Rule 2: Only allow tunnel CORS when an active non-loopback tunnel is registered AND Host strictly matches it.
        let tunnel_opt = self
            .allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(expected) = tunnel_opt {
            if host_matches_tunnel(&req_auth, &expected) {
                if let Some(orig) = origin {
                    if !is_valid_tunnel_origin(orig) {
                        return CorsDecision::RejectDnsRebinding(
                            "invalid Origin header on tunnel request",
                        );
                    }
                }
                return if authed {
                    CorsDecision::AllowTunnelCors
                } else {
                    CorsDecision::Unauthorized
                };
            }
        }

        // Rule 3: Un-tunneled or non-matching Host must strictly pass loopback Host + loopback Origin.
        // Forwarded headers (X-Forwarded-For, X-Forwarded-Host, etc.) NEVER exempt local requests.
        if !is_loopback_host(raw_host) {
            return CorsDecision::RejectDnsRebinding("non-loopback Host header rejected");
        }
        if let Some(orig) = origin {
            if !is_loopback_origin(orig) {
                return CorsDecision::RejectDnsRebinding(
                    "cross-origin request blocked on local listener",
                );
            }
        }
        CorsDecision::AllowLocal
    }
}

fn parse_authority(raw: &str, allow_scheme_and_path: bool) -> Option<ParsedAuthority> {
    let s = raw.trim();
    if s.is_empty()
        || s.chars().any(|c| c.is_whitespace() || c.is_control())
        || s.contains('@')
        || s.contains('?')
        || s.contains('#')
        || s.contains('*')
        || s.contains('\\')
    {
        return None;
    }

    let (is_https, after_scheme) = if let Some(rest) = strip_prefix_ignore_ascii_case(s, "https://")
    {
        if !allow_scheme_and_path {
            return None;
        }
        (Some(true), rest)
    } else if let Some(rest) = strip_prefix_ignore_ascii_case(s, "http://") {
        if !allow_scheme_and_path {
            return None;
        }
        (Some(false), rest)
    } else if s.contains("://") {
        return None;
    } else {
        (None, s)
    };

    let authority = if allow_scheme_and_path {
        after_scheme.split('/').next().unwrap_or("")
    } else {
        if after_scheme.contains('/') {
            return None;
        }
        after_scheme
    };
    if authority.is_empty() {
        return None;
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (ipv6_str, rest) = after_open.split_once(']')?;
        if ipv6_str.is_empty() || ipv6_str.parse::<Ipv6Addr>().is_err() {
            return None;
        }
        let port = if rest.is_empty() {
            None
        } else if let Some(p_str) = rest.strip_prefix(':') {
            if p_str.is_empty() || !p_str.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let p = p_str.parse::<u16>().ok()?;
            if p == 0 {
                return None;
            }
            Some(p)
        } else {
            return None;
        };
        (format!("[{}]", ipv6_str.to_ascii_lowercase()), port)
    } else {
        if authority.contains(']') {
            return None;
        }
        if authority.parse::<Ipv6Addr>().is_ok() {
            (format!("[{}]", authority.to_ascii_lowercase()), None)
        } else if let Some((h, p_str)) = authority.split_once(':') {
            if h.is_empty()
                || p_str.is_empty()
                || p_str.contains(':')
                || !p_str.chars().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let p = p_str.parse::<u16>().ok()?;
            if p == 0 {
                return None;
            }
            (h.to_ascii_lowercase(), Some(p))
        } else {
            (authority.to_ascii_lowercase(), None)
        }
    };

    if host.is_empty() {
        return None;
    }
    Some(ParsedAuthority {
        host,
        port,
        is_https,
    })
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn host_matches_tunnel(req: &ParsedAuthority, expected: &AllowedTunnelTarget) -> bool {
    if req.host != expected.host {
        return false;
    }
    match expected.port {
        Some(exp_port) => req.port == Some(exp_port),
        None => {
            if expected.is_https {
                req.port.is_none() || req.port == Some(443)
            } else {
                req.port.is_none() || req.port == Some(80)
            }
        }
    }
}

fn is_valid_tunnel_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    if trimmed.eq_ignore_ascii_case("tauri://localhost") {
        return true;
    }
    let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "https://")
        .or_else(|| strip_prefix_ignore_ascii_case(trimmed, "http://"))
    else {
        return false;
    };
    if rest.contains('?') || rest.contains('#') || rest.contains('@') {
        return false;
    }
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.contains('/') {
        return false;
    }
    parse_authority(authority, false).is_some()
}

pub fn is_valid_oauth_redirect_uri(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 512
        || raw.trim() != raw
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
        || raw.contains('#')
        || raw.contains('*')
        || raw.contains('@')
    {
        return false;
    }
    let (is_https, rest) = if let Some(r) = strip_prefix_ignore_ascii_case(raw, "https://") {
        (true, r)
    } else if let Some(r) = strip_prefix_ignore_ascii_case(raw, "http://") {
        (false, r)
    } else {
        return false;
    };
    let authority = rest
        .split(['/', '?'])
        .next()
        .unwrap_or("");
    let Some(auth) = parse_authority(authority, false) else {
        return false;
    };
    if !is_https && !is_loopback_host(&auth.host) {
        return false;
    }
    true
}

pub fn is_valid_pkce_challenge(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn is_valid_pkce_verifier(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

pub fn compute_pkce_s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(crate::crypto_util::sha256_bytes(verifier.as_bytes()))
}

pub fn is_loopback_host(host: &str) -> bool {
    let Some(auth) = parse_authority(host, false) else {
        return false;
    };
    matches!(auth.host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

fn is_loopback_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    if lower == "tauri://localhost"
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
    {
        return true;
    }
    let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    else {
        return false;
    };
    if rest.contains('?') || rest.contains('#') {
        return false;
    }
    let authority = rest.trim_end_matches('/');
    if authority.contains('/') {
        return false;
    }
    is_loopback_host(authority)
}

fn ct_str_eq(a: &str, b: &str) -> bool {
    // Compare SHA-256 digests in constant time to prevent both content and length timing leaks.
    let ha = crate::crypto_util::sha256_bytes(a.as_bytes());
    let hb = crate::crypto_util::sha256_bytes(b.as_bytes());
    bool::from(ha.as_slice().ct_eq(hb.as_slice()))
}

fn sha256_hex(data: &[u8]) -> String {
    crate::crypto_util::sha256_hex(data)
}

pub fn normalize_resource_path(raw: &str) -> Result<String, OAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        || trimmed.contains('#')
    {
        return Err(OAuthError::InvalidRequest(
            "invalid RFC 8707 resource URI".into(),
        ));
    }
    let path_raw = if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "https://") {
        let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
        if parse_authority(auth, false).is_none() {
            return Err(OAuthError::InvalidRequest(
                "invalid RFC 8707 resource authority".into(),
            ));
        }
        format!("/{}", path)
    } else if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "http://") {
        let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
        let Some(parsed) = parse_authority(auth, false) else {
            return Err(OAuthError::InvalidRequest(
                "invalid RFC 8707 resource authority".into(),
            ));
        };
        if !is_loopback_host(&parsed.host) {
            return Err(OAuthError::InvalidRequest(
                "non-loopback http resource URI is disallowed".into(),
            ));
        }
        format!("/{}", path)
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        return Err(OAuthError::InvalidRequest(
            "RFC 8707 resource must be an absolute URI or path".into(),
        ));
    };

    Ok(canonical_route_prefix(&path_raw))
}

fn canonical_route_prefix(raw_path_or_uri: &str) -> String {
    let path_only = if let Some(rest) = strip_prefix_ignore_ascii_case(raw_path_or_uri.trim(), "https://")
        .or_else(|| strip_prefix_ignore_ascii_case(raw_path_or_uri.trim(), "http://"))
    {
        match rest.split_once('/') {
            Some((_, p)) => format!("/{}", p),
            None => "/".to_string(),
        }
    } else {
        raw_path_or_uri.trim().to_string()
    };
    let no_query = path_only.split('?').next().unwrap_or(&path_only);
    let trimmed = no_query.trim_end_matches('/');
    if trimmed == "/pinky-mcp" || trimmed.starts_with("/pinky-mcp/") {
        "/pinky-mcp".to_string()
    } else if trimmed == "/mcp" || trimmed.starts_with("/mcp/") {
        "/mcp".to_string()
    } else if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn resource_paths_match(bound_path: &str, request_path_or_uri: &str) -> bool {
    let b = canonical_route_prefix(bound_path);
    let r = canonical_route_prefix(request_path_or_uri);
    b == r
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_tagged_token_is_sha256_hashed_and_revocable_without_rotating_master() {
        let master = generate_mcp_token_192bit();
        let bundle = Arc::new(Mutex::new(SecretsBundle {
            mcp_token: master.clone(),
            ..Default::default()
        }));
        let ctx = AuthContext::new(master.clone(), Vec::new(), None, Some(Arc::clone(&bundle)));

        let gem_tok = ctx.issue_gemini_token();
        assert_ne!(gem_tok, master);
        assert!(ctx.has_gemini_token());
        let stored_hash = bundle.lock().unwrap().gemini_token_hash.clone().unwrap();
        assert_ne!(stored_hash, gem_tok);
        assert_eq!(stored_hash.len(), 64);

        let res_gem = ctx.verify_bearer_or_path(Some(&gem_tok), None);
        assert!(res_gem.authorized);
        assert_eq!(res_gem.client_tag.as_deref(), Some("gemini"));

        // Gemini token must be forbidden on /pinky-mcp
        assert!(ctx.is_token_forbidden_for_resource(Some(&gem_tok), None, "/pinky-mcp"));
        assert!(!ctx
            .verify_bearer_or_path_for_resource(Some(&gem_tok), None, Some("/pinky-mcp"))
            .authorized);

        // Revoking Gemini token keeps original 192-bit master token 100% intact
        ctx.revoke_gemini_token();
        assert!(!ctx.has_gemini_token());
        assert!(!ctx.verify_bearer_or_path(Some(&gem_tok), None).authorized);
        let res_master = ctx.verify_bearer_or_path(Some(&master), None);
        assert!(res_master.authorized);
        assert_eq!(res_master.client_tag.as_deref(), Some("default"));
    }

    #[tokio::test]
    async fn oauth_rfc8707_resource_binds_by_path_across_quick_tunnel_hosts_and_allows_legacy() {
        let ctx = AuthContext::new_for_test("master_tok_123456");
        let pin = ctx.oauth().start_pairing_window(300);
        let reg = ctx
            .oauth()
            .register_client(
                Some("gemini-web"),
                vec!["https://claude.ai/api/mcp/auth_callback".into()],
                None,
                None,
                None,
            )
            .unwrap();
        let verifier = "a".repeat(48);
        let challenge = compute_pkce_s256(&verifier);

        let (code, _, _) = ctx
            .oauth()
            .issue_auth_code_direct_with_resource(
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &challenge,
                "S256",
                &pin,
                false,
                None,
                Some("https://host-one.trycloudflare.com/mcp"),
                |_, _| async { true },
            )
            .await
            .unwrap();

        // Mismatched resource on token exchange must fail
        assert!(ctx
            .oauth()
            .exchange_auth_code_with_resource(
                &code,
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &verifier,
                Some("https://host-one.trycloudflare.com/pinky-mcp"),
            )
            .is_err());

        // Re-issue and exchange with matching /mcp path
        let pin2 = ctx.oauth().start_pairing_window(300);
        let (code2, _, _) = ctx
            .oauth()
            .issue_auth_code_direct_with_resource(
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &challenge,
                "S256",
                &pin2,
                false,
                None,
                Some("https://host-one.trycloudflare.com/mcp"),
                |_, _| async { true },
            )
            .await
            .unwrap();
        let issued = ctx
            .oauth()
            .exchange_auth_code_with_resource(
                &code2,
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &verifier,
                Some("https://host-two.trycloudflare.com/mcp"),
            )
            .unwrap();

        // Different Quick Tunnel host with /mcp path is accepted
        assert!(
            ctx.verify_bearer_or_path_for_resource(
                None,
                Some(&format!("Bearer {}", issued.access_token)),
                Some("https://host-three.trycloudflare.com/mcp")
            )
            .authorized
        );
        // Cross-path /pinky-mcp is rejected and flagged forbidden
        assert!(ctx.is_token_forbidden_for_resource(
            None,
            Some(&format!("Bearer {}", issued.access_token)),
            "/pinky-mcp"
        ));
        assert!(
            !ctx.verify_bearer_or_path_for_resource(
                None,
                Some(&format!("Bearer {}", issued.access_token)),
                Some("/pinky-mcp")
            )
            .authorized
        );

        // Legacy client without resource parameter remains compatible across routes
        let pin3 = ctx.oauth().start_pairing_window(300);
        let (code3, _, _) = ctx
            .oauth()
            .issue_auth_code_direct(
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &challenge,
                "S256",
                &pin3,
                false,
                None,
                |_, _| async { true },
            )
            .await
            .unwrap();
        let legacy_tok = ctx
            .oauth()
            .exchange_auth_code(
                &code3,
                &reg.client_id,
                "https://claude.ai/api/mcp/auth_callback",
                &verifier,
            )
            .unwrap();
        assert!(
            ctx.verify_bearer_or_path_for_resource(
                None,
                Some(&format!("Bearer {}", legacy_tok.access_token)),
                Some("/mcp")
            )
            .authorized
        );
    }
}
