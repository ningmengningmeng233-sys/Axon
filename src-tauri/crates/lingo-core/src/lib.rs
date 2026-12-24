pub mod crypto_util;
pub mod ipc_error;
pub mod net_hygiene;
pub mod proxy;
pub mod quota_types;
pub mod redact;
pub mod zcode_discovery;

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum AppError {
    #[error("config error: {0}")]
    Config(String),
    #[error("security error: {0}")]
    Security(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("mcp error: {0}")]
    Mcp(String),
    #[error("{0}")]
    ApprovalParked(String),
    #[error("tunnel error: {0}")]
    Tunnel(String),
    #[error("platform error: {0}")]
    Platform(String),
    #[error("state error: {0}")]
    State(String),
}

impl From<std::io::Error> for AppError {
    #[inline(never)]
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    #[inline(never)]
    fn from(err: serde_json::Error) -> Self {
        Self::Config(err.to_string())
    }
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

pub fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<(), AppError> {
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
