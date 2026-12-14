pub mod discovery;
pub mod gateway_bin;
pub mod normalize;
pub mod session;
pub mod supervisor;
pub mod usage;

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WebQuotaSecrets {
    pub local_key: String,
    pub remote_key: String,
    pub gateway_api_key: String,
    pub admin_token: String,
}

impl fmt::Debug for WebQuotaSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn mask(v: &str) -> &'static str {
            if v.is_empty() {
                "<empty>"
            } else {
                "[REDACTED]"
            }
        }
        f.debug_struct("WebQuotaSecrets")
            .field("local_key", &mask(&self.local_key))
            .field("remote_key", &mask(&self.remote_key))
            .field("gateway_api_key", &mask(&self.gateway_api_key))
            .field("admin_token", &mask(&self.admin_token))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StackPlan {
    ReuseExternalRelay { relay_base: String },
    OwnGateway { gateway_port: u16, relay_port: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GatewayStatus {
    Stopped,
    Starting,
    Running { pid: u32, port: u16 },
    Backoff { retry_in_secs: u64, last_error: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaAccountStatus {
    pub label: String,
    pub authuser: u32,
    pub health: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaStatus {
    pub enabled: bool,
    pub stage: String,
    pub gateway: GatewayStatus,
    pub relay_port: u16,
    pub local_base_url: String,
    pub remote_enabled: bool,
    pub remote_url: Option<String>,
    pub accounts: Vec<WebQuotaAccountStatus>,
    pub models: Vec<String>,
    pub today_tokens: u64,
    pub last_error: Option<String>,
    pub proxy_ok: bool,
    pub extension_last_sync_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webquota_secrets_debug_redacts_all_keys() {
        let s = WebQuotaSecrets {
            local_key: "local-secret-111".into(),
            remote_key: "remote-secret-222".into(),
            gateway_api_key: "gw-secret-333".into(),
            admin_token: "admin-secret-444".into(),
        };
        let dbg = format!("{:?}", s);
        assert!(!dbg.contains("local-secret-111"));
        assert!(!dbg.contains("remote-secret-222"));
        assert!(!dbg.contains("gw-secret-333"));
        assert!(!dbg.contains("admin-secret-444"));
        assert!(dbg.contains("[REDACTED]"));
    }
}
