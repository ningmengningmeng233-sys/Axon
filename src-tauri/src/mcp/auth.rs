use crate::config::{
    generate_mcp_token_192bit, OAuthClientRecord, SecretsBundle, SecretsStore,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

type UnauthorizedCb = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthResult {
    pub authorized: bool,
    pub read_only_scope: bool,
    pub client_id: Option<String>,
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
}

struct PairingWindow {
    pin: String,
    expires_at_unix: u64,
    wrong_attempts: u8,
}

struct OAuthInner {
    window: Option<PairingWindow>,
    clients: Vec<OAuthClientRecord>,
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
            })),
            secrets_store,
            secrets_bundle,
        }
    }

    pub fn start_pairing_window(&self, ttl_secs: u64) -> String {
        let ttl = ttl_secs.clamp(30, 600);
        let pin_num: u32 = rand::rngs::OsRng.gen_range(0..1_000_000);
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

    fn verify_oauth_token(&self, candidate: &str) -> Option<(String, bool)> {
        let cand_hash = sha256_hex(candidate.as_bytes());
        let now = now_unix_secs();
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for rec in &guard.clients {
            if rec.expires_at_unix > now && ct_str_eq(&rec.token_hash, &cand_hash) {
                return Some((rec.client_id.clone(), rec.read_only));
            }
        }
        None
    }

    fn persist_clients(&self, clients: &[OAuthClientRecord]) {
        if let (Some(store), Some(bundle_lock)) = (&self.secrets_store, &self.secrets_bundle) {
            let mut bundle = bundle_lock.lock().unwrap_or_else(|p| p.into_inner());
            bundle.oauth_clients = clients.to_vec();
            let _ = store.save(&bundle);
        }
    }
}

#[derive(Clone)]
pub struct AuthContext {
    master_token: Arc<Mutex<String>>,
    oauth: OAuthPairingState,
    allowed_tunnel_host: Arc<Mutex<Option<String>>>,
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
        Self {
            master_token: Arc::new(Mutex::new(mcp_token)),
            oauth: OAuthPairingState::new(initial_clients, secrets_store, secrets_bundle),
            allowed_tunnel_host: Arc::new(Mutex::new(None)),
            auth_failures: Arc::new(Mutex::new(HashMap::new())),
            unauthorized_cb: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_allowed_tunnel_host(&self, host_or_url: Option<&str>) {
        let parsed = host_or_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| {
                let without_scheme = raw
                    .strip_prefix("https://")
                    .or_else(|| raw.strip_prefix("http://"))
                    .unwrap_or(raw);
                let host_port = without_scheme.split('/').next().unwrap_or("").trim();
                let bare = host_port
                    .split(':')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                (!bare.is_empty()).then_some(bare)
            });
        *self
            .allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = parsed;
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

    pub fn oauth(&self) -> &OAuthPairingState {
        &self.oauth
    }

    pub fn verify_bearer_or_path(
        &self,
        path_token: Option<&str>,
        auth_header: Option<&str>,
    ) -> AuthResult {
        let mut candidates: Vec<&str> = Vec::new();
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

        let master = self.mcp_token();
        for cand in candidates {
            if ct_str_eq(&master, cand) {
                return AuthResult {
                    authorized: true,
                    read_only_scope: false,
                    client_id: None,
                };
            }
            if let Some((client_id, read_only)) = self.oauth.verify_oauth_token(cand) {
                return AuthResult {
                    authorized: true,
                    read_only_scope: read_only,
                    client_id: Some(client_id),
                };
            }
        }

        AuthResult {
            authorized: false,
            read_only_scope: false,
            client_id: None,
        }
    }

    pub fn check_host_and_cors(
        &self,
        host: Option<&str>,
        origin: Option<&str>,
        has_tunnel_fwd: bool,
        authed: bool,
    ) -> CorsDecision {
        if !has_tunnel_fwd {
            if let Some(h) = host {
                if !is_loopback_host(h) {
                    return CorsDecision::RejectDnsRebinding("non-loopback Host header rejected");
                }
            }
            if let Some(orig) = origin {
                if !is_loopback_origin(orig) {
                    return CorsDecision::RejectDnsRebinding("cross-origin request blocked on local listener");
                }
            }
            return CorsDecision::AllowLocal;
        }

        if let Some(expected_host) = self
            .allowed_tunnel_host
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref()
        {
            if let Some(h) = host {
                let req_bare = h
                    .trim()
                    .split(':')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if !req_bare.is_empty() && req_bare != expected_host && !is_loopback_host(h) {
                    return CorsDecision::RejectDnsRebinding("tunnel Host header mismatch");
                }
            }
        }

        if authed {
            CorsDecision::AllowTunnelCors
        } else {
            CorsDecision::Unauthorized
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() || h.contains('@') || h.chars().any(char::is_whitespace) {
        return false;
    }
    if h == "::1" || h == "[::1]" {
        return true;
    }
    if let Some(port_str) = h.strip_prefix("[::1]:") {
        return !port_str.is_empty() && port_str.parse::<u16>().is_ok();
    }
    if h.starts_with('[') {
        return false;
    }
    match h.split_once(':') {
        Some((bare, port_str)) => {
            matches!(bare, "127.0.0.1" | "localhost")
                && !port_str.is_empty()
                && port_str.parse::<u16>().is_ok()
        }
        None => matches!(h.as_str(), "127.0.0.1" | "localhost"),
    }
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
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    bool::from(ha.as_slice().ct_eq(hb.as_slice()))
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
