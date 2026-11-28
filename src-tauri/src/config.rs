use crate::AppError;
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDataPaths {
    pub is_portable: bool,
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub token_stats_file: PathBuf,
    pub secrets_file: PathBuf,
    pub logs_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub checkpoints_dir: PathBuf,
    pub webview_dir: PathBuf,
}

impl AppDataPaths {
    pub fn resolve_from_exe_dir(exe_dir: &Path) -> Result<Self, AppError> {
        let is_portable = exe_dir.join("portable.flag").exists() || exe_dir.join("data").is_dir();
        let root = if is_portable {
            exe_dir.join("data")
        } else {
            dirs::data_local_dir()
                .ok_or_else(|| AppError::Config("cannot resolve local app data directory".into()))?
                .join("LingoBall-v2")
        };

        Ok(Self {
            is_portable,
            config_file: root.join("config.json"),
            token_stats_file: root.join("token_stats.json"),
            secrets_file: root.join("secrets.enc"),
            logs_dir: root.join("logs"),
            bin_dir: root.join("bin"),
            checkpoints_dir: root.join("checkpoints"),
            webview_dir: root.join("webview2"),
            root,
        })
    }

    pub fn resolve_current() -> Result<Self, AppError> {
        let exe = std::env::current_exe().map_err(|e| AppError::Config(e.to_string()))?;
        let exe_dir = exe
            .parent()
            .ok_or_else(|| AppError::Config("executable has no parent directory".into()))?;
        Self::resolve_from_exe_dir(exe_dir)
    }

    pub fn apply_webview2_env(&self) {
        if self.is_portable {
            let _ = fs::create_dir_all(&self.webview_dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &self.webview_dir);
        }
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        let mut args: Vec<String> = existing
            .split_whitespace()
            .map(ToString::to_string)
            .collect();
        let defaults = [
            "--renderer-process-limit=1",
            "--process-per-site",
            "--js-flags=--lite-mode",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--disable-default-apps",
            "--disable-component-update",
            "--disable-features=msEdgeAccountConsistency,msEdgeSmartScreen,Translate,OptimizationHints,CalculateNativeWinOcclusion",
        ];
        for flag in defaults {
            let key = flag.split('=').next().unwrap_or(flag);
            if !args.iter().any(|a| a == key || a.starts_with(&format!("{}=", key))) {
                args.push(flag.to_string());
            }
        }
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", args.join(" "));
    }

    pub fn ensure_dirs(&self) -> Result<(), AppError> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.logs_dir)?;
        fs::create_dir_all(&self.bin_dir)?;
        fs::create_dir_all(&self.checkpoints_dir)?;
        fs::create_dir_all(&self.webview_dir)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelKind {
    #[default]
    Ngrok,
    Cloudflare,
    Tailscale,
    Custom,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    Auto,
    Direct,
    System,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StealthConfig {
    pub edge_peek: bool,
    pub hide_fullscreen: bool,
    pub capture_stealth: bool,
}

impl Default for StealthConfig {
    fn default() -> Self {
        Self {
            edge_peek: false,
            hide_fullscreen: true,
            capture_stealth: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBookmark {
    pub workspace_id: String,
    pub path: PathBuf,
    pub read_only: bool,
    pub last_used_unix: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSafetyPolicy {
    pub read_only: bool,
    pub auto_approve_readonly_cmds: bool,
    pub auto_approve_normal_writes: bool,
    #[serde(default)]
    pub trusted_auto_approve: bool,
}

impl Default for WorkspaceSafetyPolicy {
    fn default() -> Self {
        Self {
            read_only: false,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            trusted_auto_approve: false,
        }
    }
}

fn default_theme() -> String {
    "dark".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_workspace: Option<PathBuf>,
    pub recent_workspaces: Vec<WorkspaceBookmark>,
    pub tunnel_kind: TunnelKind,
    pub proxy_mode: ProxyMode,
    pub port: u16,
    pub auto_approve_readonly_cmds: bool,
    pub auto_approve_normal_writes: bool,
    pub kill_switch_shortcut: String,
    pub stealth: StealthConfig,
    pub skin: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub workspace_policies: HashMap<String, WorkspaceSafetyPolicy>,
    pub ngrok_domain: Option<String>,
    pub custom_tunnel_url: Option<String>,
    pub custom_tunnel_kind: Option<String>,
    pub custom_tunnel_bin: Option<PathBuf>,
    pub custom_tunnel_server: Option<String>,
    pub custom_tunnel_config: Option<PathBuf>,
    pub cf_named_tunnel: bool,
    pub auto_connect: bool,
    pub show_ball: bool,
    pub ball_position: Option<(i32, i32)>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_workspace: None,
            recent_workspaces: Vec::new(),
            tunnel_kind: TunnelKind::Cloudflare,
            proxy_mode: ProxyMode::Auto,
            port: 3927,
            auto_approve_readonly_cmds: true,
            auto_approve_normal_writes: true,
            kill_switch_shortcut: "Ctrl+Shift+Alt+X".to_string(),
            stealth: StealthConfig::default(),
            skin: "glass".to_string(),
            theme: default_theme(),
            workspace_policies: HashMap::new(),
            ngrok_domain: None,
            custom_tunnel_url: None,
            custom_tunnel_kind: None,
            custom_tunnel_bin: None,
            custom_tunnel_server: None,
            custom_tunnel_config: None,
            cf_named_tunnel: false,
            auto_connect: false,
            show_ball: true,
            ball_position: None,
        }
    }
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Result<Self, AppError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        let json = serde_json::to_vec_pretty(self)?;
        atomic_write_bytes(path, &json)
    }

    pub fn normalized_theme(&self) -> String {
        match self.theme.as_str() {
            "light" => "light".to_string(),
            "obsidian" => "obsidian".to_string(),
            _ => "dark".to_string(),
        }
    }

    pub fn policy_for_workspace(&self, workspace_id: &str) -> WorkspaceSafetyPolicy {
        if let Some(pol) = self.workspace_policies.get(workspace_id) {
            return *pol;
        }
        let read_only = self
            .recent_workspaces
            .iter()
            .find(|b| b.workspace_id == workspace_id)
            .map(|b| b.read_only)
            .unwrap_or(false);
        WorkspaceSafetyPolicy {
            read_only,
            auto_approve_readonly_cmds: self.auto_approve_readonly_cmds,
            auto_approve_normal_writes: self.auto_approve_normal_writes,
            trusted_auto_approve: false,
        }
    }

    pub fn set_workspace_policy(&mut self, workspace_id: &str, policy: WorkspaceSafetyPolicy) {
        self.workspace_policies
            .insert(workspace_id.to_string(), policy);
        self.auto_approve_readonly_cmds = policy.auto_approve_readonly_cmds;
        self.auto_approve_normal_writes = policy.auto_approve_normal_writes;
        for bm in &mut self.recent_workspaces {
            if bm.workspace_id == workspace_id {
                bm.read_only = policy.read_only;
            }
        }
    }

    pub fn record_workspace(&mut self, bookmark: WorkspaceBookmark) {
        self.recent_workspaces
            .retain(|b| b.workspace_id != bookmark.workspace_id && b.path != bookmark.path);
        self.recent_workspaces.insert(0, bookmark);
        self.recent_workspaces.truncate(5);
    }
}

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
            .finish()
    }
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
        let _ = paths;
        Arc::new(KeyringSecretsStore::new(
            "com.lingobridge.lingoball.v2",
            "secrets_bundle",
        ))
    }
}

pub fn load_or_rotate_secrets(store: &dyn SecretsStore) -> Result<(SecretsBundle, bool), AppError> {
    match store.load() {
        Ok(bundle) => Ok((bundle, false)),
        Err(SecretsLoadError::NotFound) => {
            let bundle = SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ..Default::default()
            };
            store.save(&bundle)?;
            Ok((bundle, false))
        }
        Err(SecretsLoadError::DecryptFailedReauthRequired(_)) => {
            let bundle = SecretsBundle {
                mcp_token: generate_mcp_token_192bit(),
                ngrok_authtoken: None,
                cloudflare_token: None,
                custom_token: None,
                oauth_clients: Vec::new(),
            };
            store.save(&bundle)?;
            Ok((bundle, true))
        }
        Err(SecretsLoadError::Io(msg)) => Err(AppError::Io(msg)),
    }
}

#[cfg(windows)]
struct WindowsDpapiSecretsStore {
    secrets_file: PathBuf,
}

#[cfg(windows)]
impl SecretsStore for WindowsDpapiSecretsStore {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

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

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(ciphertext.len())
                .map_err(|_| SecretsLoadError::DecryptFailedReauthRequired("blob too large".into()))?,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        let res = unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if let Err(err) = res {
            return Err(SecretsLoadError::DecryptFailedReauthRequired(format!(
                "DPAPI unprotect failed: {}",
                err
            )));
        }

        let plaintext = unsafe {
            let slice =
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
            slice
        };

        serde_json::from_slice::<SecretsBundle>(&plaintext).map_err(|_| {
            SecretsLoadError::DecryptFailedReauthRequired("invalid decrypted secrets payload".into())
        })
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Cryptography::{
            CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let plaintext = serde_json::to_vec(bundle)?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(plaintext.len())
                .map_err(|_| AppError::Config("secrets payload too large".into()))?,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &in_blob,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
        .map_err(|e| AppError::Config(format!("DPAPI protect failed: {}", e)))?;

        let ciphertext = unsafe {
            let slice =
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
            slice
        };

        atomic_write_bytes(&self.secrets_file, &ciphertext)
    }
}

#[cfg(not(windows))]
struct KeyringSecretsStore {
    service: &'static str,
    user: &'static str,
}

#[cfg(not(windows))]
impl KeyringSecretsStore {
    fn new(service: &'static str, user: &'static str) -> Self {
        Self { service, user }
    }
}

#[cfg(not(windows))]
impl SecretsStore for KeyringSecretsStore {
    fn load(&self) -> Result<SecretsBundle, SecretsLoadError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| SecretsLoadError::Io(e.to_string()))?;
        match entry.get_password() {
            Ok(raw) => serde_json::from_str::<SecretsBundle>(&raw).map_err(|_| {
                SecretsLoadError::DecryptFailedReauthRequired("corrupted keyring payload".into())
            }),
            Err(keyring::Error::NoEntry) => Err(SecretsLoadError::NotFound),
            Err(e) => Err(SecretsLoadError::DecryptFailedReauthRequired(e.to_string())),
        }
    }

    fn save(&self, bundle: &SecretsBundle) -> Result<(), AppError> {
        let entry = keyring::Entry::new(self.service, self.user)
            .map_err(|e| AppError::Config(format!("keyring entry error: {}", e)))?;
        let raw = serde_json::to_string(bundle)?;
        entry
            .set_password(&raw)
            .map_err(|e| AppError::Config(format!("keyring save error: {}", e)))
    }
}

pub fn generate_mcp_token_192bit() -> String {
    let mut bytes = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn compute_workspace_id(canonical_root: &Path) -> String {
    let raw = canonical_root.to_string_lossy();
    let normalized = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    };
    let mut hasher = Sha256::new();
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyImportPreview {
    pub workspace: Option<PathBuf>,
    pub tunnel_kind: Option<TunnelKind>,
    pub ngrok_domain: Option<String>,
    pub skin: Option<String>,
    pub has_ngrok_token: bool,
    pub has_cf_token: bool,
}

#[derive(Clone)]
pub struct LegacyImportPayload {
    pub preview: LegacyImportPreview,
    pub ngrok_authtoken: Option<String>,
    pub cloudflare_token: Option<String>,
}

pub fn read_legacy_config_for_apply(legacy_path: &Path) -> Result<LegacyImportPayload, AppError> {
    let file = OpenOptions::new().read(true).open(legacy_path)?;
    let val: serde_json::Value = serde_json::from_reader(file)
        .map_err(|_| AppError::Config("failed to parse legacy config JSON".into()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| AppError::Config("legacy config root is not a JSON object".into()))?;

    let pick_nonempty = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|k| {
            obj.get(*k)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
    };

    let workspace =
        pick_nonempty(&["Root", "root", "workspace", "workDir", "Workspace"]).map(PathBuf::from);

    let tunnel_kind =
        pick_nonempty(&["Tunnel", "tunnel", "tunnelType", "tunnel_kind"]).and_then(|raw| {
            match raw.to_ascii_lowercase().as_str() {
                "ngrok" => Some(TunnelKind::Ngrok),
                "cloudflare" | "cf" | "cloudflared" => Some(TunnelKind::Cloudflare),
                "custom" | "frpc" | "bore" => Some(TunnelKind::Custom),
                "none" | "local" => Some(TunnelKind::None),
                _ => None,
            }
        });

    let ngrok_domain = pick_nonempty(&["NgrokDomain", "ngrokDomain", "ngrok_domain"]);
    let skin = pick_nonempty(&["BallSkin", "ballSkin", "skin"]).map(|s| {
        if s.eq_ignore_ascii_case("classic") {
            "bridge".to_string()
        } else {
            s.to_ascii_lowercase()
        }
    });

    let ngrok_authtoken = pick_nonempty(&[
        "NgrokAuthtoken",
        "ngrokAuthtoken",
        "ngrok_authtoken",
        "NgrokToken",
        "ngrokToken",
    ]);
    let cloudflare_token = pick_nonempty(&[
        "CloudflareToken",
        "cloudflareToken",
        "cfToken",
        "cf_token",
        "cloudflare_token",
    ]);

    let preview = LegacyImportPreview {
        workspace,
        tunnel_kind,
        ngrok_domain,
        skin,
        has_ngrok_token: ngrok_authtoken.is_some(),
        has_cf_token: cloudflare_token.is_some(),
    };

    Ok(LegacyImportPayload {
        preview,
        ngrok_authtoken,
        cloudflare_token,
    })
}

pub fn import_legacy_config_readonly(legacy_path: &Path) -> Result<LegacyImportPreview, AppError> {
    Ok(read_legacy_config_for_apply(legacy_path)?.preview)
}

pub(crate) fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<(), AppError> {
    let parent = dest
        .parent()
        .ok_or_else(|| AppError::Io("destination path has no parent".into()))?;
    fs::create_dir_all(parent)?;

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data.tmp");
    let tmp_path = parent.join(format!(".{}.tmp.{}", file_name, uuid::Uuid::new_v4()));

    let write_res = (|| -> Result<(), AppError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, dest)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}
