//! 数据目录路径解析、便携版检测、WebView2 环境变量注入与工作区 ID 计算。

use crate::crypto_util::sha256_bytes;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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

pub(crate) fn resolve_non_portable_data_root(local_base: &Path) -> PathBuf {
    let has_real_data = |dir: &Path| {
        dir.join("config.json").is_file() || dir.join("secrets.enc").is_file()
    };
    let axon_root = local_base.join("Axon");
    if has_real_data(&axon_root) {
        return axon_root;
    }
    let lingohub_root = local_base.join("LingoHub");
    if has_real_data(&lingohub_root) {
        return lingohub_root;
    }
    let legacy_root = local_base.join("LingoBall-v2");
    if legacy_root.is_dir() {
        return legacy_root;
    }
    axon_root
}

impl AppDataPaths {
    pub fn resolve_from_exe_dir(exe_dir: &Path) -> Result<Self, AppError> {
        let is_portable = exe_dir.join("portable.flag").exists() || exe_dir.join("data").is_dir();
        let root = if is_portable {
            exe_dir.join("data")
        } else {
            let local_base = dirs::data_local_dir()
                .ok_or_else(|| AppError::Config("cannot resolve local app data directory".into()))?;
            resolve_non_portable_data_root(&local_base)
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
            "--disk-cache-size=16777216",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--disable-default-apps",
            "--disable-component-update",
            "--disable-features=msEdgeAccountConsistency,msEdgeSmartScreen,Translate,OptimizationHints",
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

    pub fn monitor_cache_file(&self) -> PathBuf {
        self.root.join("monitor_cache.json")
    }

    pub fn remote_config_file(&self) -> PathBuf {
        self.root.join("remote_config.json")
    }

    pub fn background_image_file(&self) -> PathBuf {
        self.root.join("bg.webp")
    }

    pub fn daily_spend_file(&self) -> PathBuf {
        self.root.join("daily_spend.json")
    }

    pub fn webquota_dir(&self) -> PathBuf {
        self.root.join("webquota")
    }

    pub fn webquota_usage_file(&self) -> PathBuf {
        self.root.join("webquota_usage.json")
    }

    pub fn env_shield_dir(&self) -> PathBuf {
        self.root.join("env_shield")
    }

    pub fn fusion_dir(&self) -> PathBuf {
        self.root.join("fusion").join("v1")
    }

    pub fn fusion_instances_dir(&self) -> PathBuf {
        self.fusion_dir().join("instances")
    }

    pub fn fusion_instance_dir(&self, instance_id: &str) -> PathBuf {
        let clean: String = instance_id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(64)
            .collect();
        let safe = if clean.is_empty() {
            "default".to_string()
        } else {
            clean
        };
        self.fusion_instances_dir().join(safe)
    }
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
    let digest = sha256_bytes(normalized.as_bytes());
    crate::crypto_util::hex_encode(&digest[..8])
}
