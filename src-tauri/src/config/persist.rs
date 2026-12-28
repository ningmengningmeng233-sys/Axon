//! 配置加载、原子写盘、背景图校验/持久化、历史配置迁移与旧版只读导入。

use super::model::{
    default_ball_menu_shortcuts, default_toggle_panel_shortcut, dreamskin_prism_profile, AppConfig,
    BallMenuShortcut, TunnelKind,
};
use super::paths::AppDataPaths;
use crate::crypto_util::sha256_bytes;
use crate::AppError;
use base64::Engine as _;
use axon_core::atomic_write_bytes;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_BG_IMAGE_BYTES: usize = 750_000;
pub const MAX_BG_DATA_URL_LEN: usize = 1_050_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundImagePayload {
    pub rev: String,
    pub data_url: String,
}

pub fn sanitize_bg_rev(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some(t.to_string())
    } else {
        None
    }
}

pub fn sniff_bg_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        Some("image/jpeg")
    } else if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

pub fn make_bg_rev(bytes: &[u8]) -> String {
    let digest = sha256_bytes(bytes);
    format!("bg_{}", crate::crypto_util::hex_encode(&digest[..8]))
}

pub fn decode_and_validate_bg_data_url(raw: &str) -> Result<(Vec<u8>, &'static str), AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_BG_DATA_URL_LEN {
        return Err(AppError::Config(
            "背景图体积超出限制（请压缩至 750KB 以内）".into(),
        ));
    }
    let Some(comma_idx) = trimmed.find(',') else {
        return Err(AppError::Config("背景图数据格式无效".into()));
    };
    let header = trimmed[..=comma_idx].to_ascii_lowercase();
    let expected_mime = match header.as_str() {
        "data:image/webp;base64," => "image/webp",
        "data:image/png;base64," => "image/png",
        "data:image/jpeg;base64," | "data:image/jpg;base64," => "image/jpeg",
        "data:image/gif;base64," => "image/gif",
        _ => {
            return Err(AppError::Config(
                "仅支持 WebP / PNG / JPG / GIF 格式图片".into(),
            ));
        }
    };
    let b64_part = trimmed[comma_idx + 1..].trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_part)
        .map_err(|_| AppError::Config("背景图 Base64 数据损坏".into()))?;
    if bytes.is_empty() || bytes.len() > MAX_BG_IMAGE_BYTES {
        return Err(AppError::Config(
            "背景图体积超出 750KB 上限，请换一张小一点的图片".into(),
        ));
    }
    let Some(actual_mime) = sniff_bg_image_mime(&bytes) else {
        return Err(AppError::Config(
            "文件内容不是有效的 WebP / PNG / JPG / GIF 图片".into(),
        ));
    };
    if actual_mime != expected_mime {
        return Err(AppError::Config(
            "图片扩展名与实际文件头不一致，已拒绝保存".into(),
        ));
    }
    Ok((bytes, actual_mime))
}

pub fn read_background_image_payload(
    paths: &AppDataPaths,
    expected_rev: Option<&str>,
) -> Result<Option<BackgroundImagePayload>, AppError> {
    let bg_path = paths.background_image_file();
    if !bg_path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(&bg_path)?;
    if bytes.is_empty() || bytes.len() > MAX_BG_IMAGE_BYTES {
        return Ok(None);
    }
    let Some(mime) = sniff_bg_image_mime(&bytes) else {
        return Ok(None);
    };
    let rev = expected_rev
        .and_then(sanitize_bg_rev)
        .unwrap_or_else(|| make_bg_rev(&bytes));
    let data_url = format!(
        "data:{};base64,{}",
        mime,
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    Ok(Some(BackgroundImagePayload { rev, data_url }))
}

pub fn migrate_legacy_background_image(cfg: &mut AppConfig, paths: &AppDataPaths) -> bool {
    let mut dirty = false;
    if let Some(raw_legacy) = cfg.appearance.legacy_background_image.take() {
        dirty = true;
        if let Ok((bytes, _mime)) = decode_and_validate_bg_data_url(&raw_legacy) {
            let bg_path = paths.background_image_file();
            if atomic_write_bytes(&bg_path, &bytes).is_ok() {
                cfg.appearance.background_image_rev = Some(make_bg_rev(&bytes));
            }
        }
    }
    if cfg.appearance.background_image_rev.is_some() && !paths.background_image_file().is_file() {
        cfg.appearance.background_image_rev = None;
        dirty = true;
    }
    dirty
}

/// Migrate deprecated shortcut targets (e.g. `capture_screenshot` -> `toggle_tunnel`) cleanly without duplicates.
pub fn migrate_ball_menu_shortcuts(items: &mut Vec<BallMenuShortcut>) -> bool {
    let mut changed = false;
    let has_bridge = items
        .iter()
        .any(|it| it.kind == "builtin" && it.target == "toggle_tunnel");
    let mut replaced_bridge = has_bridge;
    let mut out = Vec::with_capacity(items.len());
    for mut it in items.drain(..) {
        if it.kind == "builtin" && it.target == "capture_screenshot" {
            changed = true;
            if !replaced_bridge {
                it.id = "bridge".to_string();
                it.label = "开始/停止连接".to_string();
                it.target = "toggle_tunnel".to_string();
                replaced_bridge = true;
                out.push(it);
            }
            continue;
        }
        out.push(it);
    }
    if out.is_empty() {
        out = default_ball_menu_shortcuts();
        changed = true;
    }
    *items = out;
    changed
}

const DREAMSKIN_PRISM_ID: &str = "dreamskin-prism";

fn needs_dreamskin_prism_migration(cfg: &AppConfig) -> bool {
    !cfg.hub_services.iter().any(|s| s.id == DREAMSKIN_PRISM_ID)
        && !cfg
            .hub_removed_builtin_ids
            .iter()
            .any(|id| id == DREAMSKIN_PRISM_ID)
}

/// 当本机检测到梦境换肤 Prism、配置中缺失且未记录主动移除墓碑时，自动补入默认条目。
pub(crate) fn migrate_builtin_hub_services(cfg: &mut AppConfig, dreamskin_detected: bool) -> bool {
    if !dreamskin_detected || !needs_dreamskin_prism_migration(cfg) {
        return false;
    }
    cfg.hub_services.push(dreamskin_prism_profile());
    true
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Result<Self, AppError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        match serde_json::from_slice::<Self>(raw.as_bytes()) {
            Ok(mut cfg) => {
                let mut migrated = migrate_ball_menu_shortcuts(&mut cfg.ball_menu_shortcuts);
                if cfg.toggle_panel_shortcut.eq_ignore_ascii_case("Alt+Space") {
                    cfg.toggle_panel_shortcut = default_toggle_panel_shortcut();
                    migrated = true;
                }
                if !cfg.monitor.cred_scan_default_migrated {
                    cfg.monitor.cred_scan_default_migrated = true;
                    migrated = true;
                }
                if needs_dreamskin_prism_migration(&cfg) {
                    let detected =
                        crate::hub::services::detect_service_executable(DREAMSKIN_PRISM_ID)
                            .is_some();
                    if migrate_builtin_hub_services(&mut cfg, detected) {
                        migrated = true;
                    }
                }
                if migrated {
                    if let Err(err) = cfg.save(path) {
                        eprintln!(
                            "Axon config migration save failed ({}): {}",
                            path.display(),
                            err
                        );
                    }
                }
                Ok(cfg)
            }
            Err(err) => {
                let ts = crate::infra::time::now_unix_ms();
                let backup = path.with_extension(format!("json.corrupt.{}.bak", ts));
                let _ = fs::rename(path, &backup);
                eprintln!(
                    "Axon config.json corrupt ({}); backed up to {} and recovered defaults",
                    err,
                    backup.display()
                );
                Ok(Self::default())
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        let json = serde_json::to_vec(self)?;
        atomic_write_bytes(path, &json)
    }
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
    let bytes = fs::read(legacy_path)?;
    let val: serde_json::Value = serde_json::from_slice(&bytes)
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
                "tailscale" | "ts" => Some(TunnelKind::Tailscale),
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
