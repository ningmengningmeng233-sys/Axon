//! 绿色便携版双轨自升级管理器（`UpdateManager`）、状态机与 IPC DTO。

pub mod edition;
pub mod manifest;
pub mod swap;

#[cfg(test)]
mod tests;

use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::remote_config::parse_semver_lenient;
use crate::AppError;
use edition::{current_edition_marker, BuildEdition, CURRENT_EDITION};
use manifest::{
    fetch_github_latest_release_from_urls, fetch_verified_manifest_from_urls_for_edition,
    resolve_github_releases_urls, resolve_manifest_public_key, resolve_manifest_urls,
    ManifestError, VerifiedUpdateTarget, ALLOW_LOOPBACK_HTTP_DEFAULT,
    DEFAULT_GITHUB_RELEASES_PAGE_URL, UPDATE_MANIFEST_FETCH_TIMEOUT,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;
use swap::{
    cleanup_stale_update_artifacts, commit_portable_swap_with, download_verify_and_stage_asset,
    restore_old_backup, spawn_post_exit_relaunch, startup_self_check_with, StartupCheckOutcome,
    SwapError, UpdatePendingMarker, DEFAULT_DOWNLOAD_TIMEOUT,
};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStateKind {
    #[default]
    Idle,
    Checking,
    Available,
    Downloading,
    Verifying,
    Ready,
    UpToDate,
    Error,
    RolledBack,
    RollbackFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatusDto {
    pub state: UpdateStateKind,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub progress_pct: Option<u8>,
    pub error: Option<String>,
    pub last_checked_unix: Option<u64>,
    #[serde(default)]
    pub can_auto_apply: bool,
    #[serde(default)]
    pub release_url: Option<String>,
}

impl UpdateStatusDto {
    pub fn idle(current_version: &str) -> Self {
        Self {
            state: UpdateStateKind::Idle,
            current_version: current_version.to_string(),
            latest_version: None,
            notes: None,
            download_url: None,
            sha256: None,
            progress_pct: None,
            error: None,
            last_checked_unix: None,
            can_auto_apply: false,
            release_url: None,
        }
    }
}

struct UpdateInner {
    status: UpdateStatusDto,
    verified_target: Option<VerifiedUpdateTarget>,
}

pub struct UpdateManager {
    target_exe: Option<PathBuf>,
    current_version: String,
    edition: BuildEdition,
    pubkey: [u8; 32],
    primary_url: String,
    fallback_url: String,
    github_api_primary_url: String,
    github_api_fallback_url: String,
    allow_loopback_http: bool,
    fetch_timeout: Duration,
    download_timeout: Duration,
    inner: RwLock<UpdateInner>,
    op_lock: AsyncMutex<()>,
}

impl UpdateManager {
    pub fn new_for_app(target_exe: Option<PathBuf>) -> Self {
        let _ = current_edition_marker();
        let allow_loopback = ALLOW_LOOPBACK_HTTP_DEFAULT;
        let (primary_url, fallback_url) = resolve_manifest_urls(allow_loopback);
        let (github_api_primary_url, github_api_fallback_url) =
            resolve_github_releases_urls(allow_loopback);
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        Self {
            target_exe,
            edition: CURRENT_EDITION,
            pubkey: resolve_manifest_public_key(),
            primary_url,
            fallback_url,
            github_api_primary_url,
            github_api_fallback_url,
            allow_loopback_http: allow_loopback,
            fetch_timeout: UPDATE_MANIFEST_FETCH_TIMEOUT,
            download_timeout: DEFAULT_DOWNLOAD_TIMEOUT,
            inner: RwLock::new(UpdateInner {
                status: UpdateStatusDto::idle(&current_version),
                verified_target: None,
            }),
            current_version,
            op_lock: AsyncMutex::new(()),
        }
    }

    pub fn new_in_memory() -> Self {
        Self::new_for_app(None)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_for_test(
        target_exe: Option<PathBuf>,
        current_version: &str,
        pubkey: [u8; 32],
        primary_url: String,
        fallback_url: String,
        allow_loopback_http: bool,
        fetch_timeout: Duration,
        download_timeout: Duration,
    ) -> Self {
        Self {
            target_exe,
            current_version: current_version.to_string(),
            edition: CURRENT_EDITION,
            pubkey,
            primary_url,
            fallback_url,
            github_api_primary_url: String::new(),
            github_api_fallback_url: String::new(),
            allow_loopback_http,
            fetch_timeout,
            download_timeout,
            inner: RwLock::new(UpdateInner {
                status: UpdateStatusDto::idle(current_version),
                verified_target: None,
            }),
            op_lock: AsyncMutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn with_edition(mut self, edition: BuildEdition) -> Self {
        self.edition = edition;
        self
    }

    #[cfg(test)]
    pub fn with_github_releases_urls(mut self, primary: String, fallback: String) -> Self {
        self.github_api_primary_url = primary;
        self.github_api_fallback_url = fallback;
        self
    }

    pub fn status(&self) -> UpdateStatusDto {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .status
            .clone()
    }

    fn update_status<F, E>(&self, mutate: F, on_emit: &mut E) -> UpdateStatusDto
    where
        F: FnOnce(&mut UpdateInner),
        E: FnMut(&UpdateStatusDto),
    {
        let next = {
            let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
            mutate(&mut guard);
            guard.status.clone()
        };
        on_emit(&next);
        next
    }

    /// 启动期执行待升级自检或消费回滚记录，全程绝不修改 `data/`。
    pub fn run_startup_self_check(&self, log_vault: Option<&LogVault>) -> StartupCheckOutcome {
        self.run_startup_self_check_with(log_vault, |_marker| Ok(()))
    }

    pub fn run_startup_self_check_with<F>(
        &self,
        log_vault: Option<&LogVault>,
        health_fn: F,
    ) -> StartupCheckOutcome
    where
        F: FnOnce(&UpdatePendingMarker) -> Result<(), String>,
    {
        let Some(ref exe) = self.target_exe else {
            return StartupCheckOutcome::Clean;
        };
        let outcome = startup_self_check_with(exe, &self.current_version, self.edition, health_fn);
        match &outcome {
            StartupCheckOutcome::Clean => {}
            StartupCheckOutcome::HealthyUpgraded {
                from_version,
                to_version,
            } => {
                if let Some(lv) = log_vault {
                    lv.emit_log(
                        "INFO",
                        "updater",
                        &format!(
                            "绿色版升级自检通过（v{} -> v{}），已清理旧版备份",
                            from_version, to_version
                        ),
                    );
                }
            }
            StartupCheckOutcome::RolledBack {
                from_version,
                failed_version,
                reason,
            } => {
                let msg = format!(
                    "升级至 v{} 未通过启动健康自检（{}），已自动回滚至稳定版 v{}",
                    failed_version, reason, from_version
                );
                if let Some(lv) = log_vault {
                    lv.emit_log("WARN", "updater", &msg);
                }
                let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
                guard.status.state = UpdateStateKind::RolledBack;
                guard.status.latest_version = Some(failed_version.clone());
                guard.status.error = Some(msg);
                guard.status.progress_pct = None;
            }
            StartupCheckOutcome::RollbackFailed {
                from_version,
                failed_version,
                reason,
                rollback_error,
            } => {
                let msg = format!(
                    "升级至 v{} 未通过启动健康自检（{}），且自动回滚至 v{} 失败（{}），无法恢复 .old 备份",
                    failed_version, reason, from_version, rollback_error
                );
                if let Some(lv) = log_vault {
                    lv.emit_log("ERROR", "updater", &msg);
                }
                let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
                guard.status.state = UpdateStateKind::RollbackFailed;
                guard.status.latest_version = Some(failed_version.clone());
                guard.status.error = Some(msg);
                guard.status.progress_pct = None;
            }
        }
        outcome
    }

    /// 检查更新：
    /// - `manual == false`（启动后台静默检查）：若刚发生回滚则保留 `rolled_back` 提示；若超时或网络不可达则 5s 静默降级为 `idle`，不弹窗报错；
    /// - `manual == true`（用户手动点击检查）：显式报告网络错误或签名篡改错误。
    pub async fn check_for_update<E>(
        &self,
        manual: bool,
        proxy_mode: &ProxyMode,
        log_vault: Option<&LogVault>,
        mut on_emit: E,
    ) -> Result<UpdateStatusDto, AppError>
    where
        E: FnMut(&UpdateStatusDto),
    {
        let _op = self.op_lock.lock().await;

        let cur_state = self.status();
        if matches!(
            cur_state.state,
            UpdateStateKind::Downloading | UpdateStateKind::Verifying | UpdateStateKind::Ready
        ) {
            return Ok(cur_state);
        }
        if !manual
            && matches!(
                cur_state.state,
                UpdateStateKind::RolledBack | UpdateStateKind::RollbackFailed
            )
        {
            return Ok(cur_state);
        }

        if manual {
            self.update_status(
                |inner| {
                    inner.status.state = UpdateStateKind::Checking;
                    inner.status.error = None;
                    inner.status.progress_pct = None;
                },
                &mut on_emit,
            );
        }

        let urls = [self.primary_url.as_str(), self.fallback_url.as_str()];
        let now_unix = crate::infra::time::now_unix_secs();
        let fetch_res = fetch_verified_manifest_from_urls_for_edition(
            &urls,
            proxy_mode,
            &self.pubkey,
            self.allow_loopback_http,
            self.fetch_timeout,
            self.edition,
        )
        .await;

        let cur_ver = parse_semver_lenient(&self.current_version)
            .unwrap_or_else(|_| semver::Version::new(2, 6, 0));

        match fetch_res {
            Ok(target) => {
                let is_newer = target.version > cur_ver;
                let next = self.update_status(
                    |inner| {
                        inner.status.last_checked_unix = Some(now_unix);
                        inner.status.latest_version = Some(target.version_str.clone());
                        inner.status.notes =
                            (!target.notes.is_empty()).then(|| target.notes.clone());
                        inner.status.download_url = Some(target.download_url.clone());
                        inner.status.sha256 = Some(target.sha256.clone());
                        inner.status.progress_pct = None;
                        inner.status.error = None;
                        inner.status.release_url = target
                            .release_url
                            .clone()
                            .or_else(|| Some(DEFAULT_GITHUB_RELEASES_PAGE_URL.to_string()));
                        if is_newer {
                            inner.status.state = UpdateStateKind::Available;
                            inner.status.can_auto_apply = true;
                            inner.verified_target = Some(target);
                        } else {
                            inner.status.state = UpdateStateKind::UpToDate;
                            inner.status.can_auto_apply = false;
                            inner.verified_target = None;
                        }
                    },
                    &mut on_emit,
                );
                Ok(next)
            }
            Err(err) => {
                // 裁决 1 安全红线：遇到签名失败、链接不安全、缺本版资产、错版或 schema 不符时，
                // 主动清理旧暂存与 `.update_pending.json`，绝不自动应用，且严禁降级到未签名 GitHub Releases！
                let fail_closed_block = matches!(
                    err,
                    ManifestError::Signature(_)
                        | ManifestError::InsecureUrl(_)
                        | ManifestError::EditionMismatch(_)
                        | ManifestError::UnsupportedPlatform(_)
                        | ManifestError::InvalidSchema(_)
                );
                if fail_closed_block {
                    if let Some(ref exe) = self.target_exe {
                        cleanup_stale_update_artifacts(exe);
                    }
                }
                if !fail_closed_block
                    && (!self.github_api_primary_url.trim().is_empty()
                        || !self.github_api_fallback_url.trim().is_empty())
                {
                    let gh_urls = [
                        self.github_api_primary_url.as_str(),
                        self.github_api_fallback_url.as_str(),
                    ];
                    if let Ok(rel) = fetch_github_latest_release_from_urls(
                        &gh_urls,
                        proxy_mode,
                        self.allow_loopback_http,
                        self.fetch_timeout,
                    )
                    .await
                    {
                        let is_newer = rel.version > cur_ver;
                        let next = self.update_status(
                            |inner| {
                                inner.status.last_checked_unix = Some(now_unix);
                                inner.status.latest_version = Some(rel.version_str.clone());
                                inner.status.notes =
                                    (!rel.notes.is_empty()).then(|| rel.notes.clone());
                                // 仅提醒模式：严禁下发 download_url/sha256 或写入 verified_target
                                inner.status.download_url = None;
                                inner.status.sha256 = None;
                                inner.status.can_auto_apply = false;
                                inner.status.release_url = Some(rel.html_url.clone());
                                inner.status.progress_pct = None;
                                inner.status.error = None;
                                inner.verified_target = None;
                                inner.status.state = if is_newer {
                                    UpdateStateKind::Available
                                } else {
                                    UpdateStateKind::UpToDate
                                };
                            },
                            &mut on_emit,
                        );
                        return Ok(next);
                    }
                }

                if matches!(
                    err,
                    ManifestError::Signature(_) | ManifestError::EditionMismatch(_)
                ) {
                    if let Some(lv) = log_vault {
                        lv.emit_log("WARN", "updater", &err.user_message());
                    }
                }
                if !manual {
                    // 后台自动检查：5 秒超时或签名/版别/网络失败时静默降级回 Idle，清空可执行目标与暂存
                    let next = self.update_status(
                        |inner| {
                            inner.verified_target = None;
                            inner.status.state = UpdateStateKind::Idle;
                            inner.status.can_auto_apply = false;
                            inner.status.download_url = None;
                            inner.status.sha256 = None;
                            inner.status.error = None;
                            inner.status.progress_pct = None;
                            inner.status.last_checked_unix = Some(now_unix);
                        },
                        &mut on_emit,
                    );
                    return Ok(next);
                }

                let msg = err.user_message();
                self.update_status(
                    |inner| {
                        inner.verified_target = None;
                        inner.status.state = UpdateStateKind::Error;
                        inner.status.can_auto_apply = false;
                        inner.status.download_url = None;
                        inner.status.sha256 = None;
                        inner.status.error = Some(msg.clone());
                        inner.status.progress_pct = None;
                        inner.status.last_checked_unix = Some(now_unix);
                    },
                    &mut on_emit,
                );
                match err {
                    ManifestError::Signature(_)
                    | ManifestError::InsecureUrl(_)
                    | ManifestError::EditionMismatch(_) => Err(AppError::Security(msg)),
                    ManifestError::UnsupportedPlatform(_) | ManifestError::InvalidSchema(_) => {
                        Err(AppError::Config(msg))
                    }
                    _ => Err(AppError::Io(msg)),
                }
            }
        }
    }

    pub async fn download_verify_and_swap<E>(
        &self,
        proxy_mode: &ProxyMode,
        log_vault: Option<&LogVault>,
        on_emit: E,
    ) -> Result<UpdateStatusDto, AppError>
    where
        E: FnMut(&UpdateStatusDto),
    {
        self.download_verify_and_swap_with(
            proxy_mode,
            log_vault,
            on_emit,
            |staged, target| std::fs::rename(staged, target),
        )
        .await
    }

    pub async fn download_verify_and_swap_with<E, P>(
        &self,
        proxy_mode: &ProxyMode,
        log_vault: Option<&LogVault>,
        mut on_emit: E,
        promote_fn: P,
    ) -> Result<UpdateStatusDto, AppError>
    where
        E: FnMut(&UpdateStatusDto),
        P: FnOnce(&Path, &Path) -> std::io::Result<()>,
    {
        let _op = self.op_lock.lock().await;
        let exe_path = self.target_exe.clone().ok_or_else(|| {
            AppError::State("当前运行环境不支持原地自升级（未定位到可执行文件路径）".into())
        })?;

        let cur_ver = parse_semver_lenient(&self.current_version)
            .unwrap_or_else(|_| semver::Version::new(2, 3, 0));

        // 若尚未缓存已验签的目标清单，先同步拉取并验签一次
        let cached_target = self
            .inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .verified_target
            .clone();

        let target = match cached_target {
            Some(t) if t.version > cur_ver && t.edition == self.edition => t,
            Some(t) if t.edition != self.edition => {
                cleanup_stale_update_artifacts(&exe_path);
                let msg = format!(
                    "缓存更新目标版别（{}）与当前安装版别（{}）不一致，已清理暂存并拒绝应用",
                    t.edition, self.edition
                );
                self.update_status(
                    |inner| {
                        inner.verified_target = None;
                        inner.status.state = UpdateStateKind::Error;
                        inner.status.can_auto_apply = false;
                        inner.status.download_url = None;
                        inner.status.sha256 = None;
                        inner.status.error = Some(msg.clone());
                        inner.status.progress_pct = None;
                    },
                    &mut on_emit,
                );
                return Err(AppError::Security(msg));
            }
            _ => {
                self.update_status(
                    |inner| {
                        inner.status.state = UpdateStateKind::Checking;
                        inner.status.error = None;
                    },
                    &mut on_emit,
                );
                let urls = [self.primary_url.as_str(), self.fallback_url.as_str()];
                let fetched = fetch_verified_manifest_from_urls_for_edition(
                    &urls,
                    proxy_mode,
                    &self.pubkey,
                    self.allow_loopback_http,
                    self.fetch_timeout,
                    self.edition,
                )
                .await
                .map_err(|err| {
                    cleanup_stale_update_artifacts(&exe_path);
                    let msg = err.user_message();
                    self.update_status(
                        |inner| {
                            inner.verified_target = None;
                            inner.status.state = UpdateStateKind::Error;
                            inner.status.can_auto_apply = false;
                            inner.status.download_url = None;
                            inner.status.sha256 = None;
                            inner.status.error = Some(msg.clone());
                            inner.status.progress_pct = None;
                        },
                        &mut on_emit,
                    );
                    match err {
                        ManifestError::Signature(_)
                        | ManifestError::InsecureUrl(_)
                        | ManifestError::EditionMismatch(_) => AppError::Security(msg),
                        ManifestError::UnsupportedPlatform(_) | ManifestError::InvalidSchema(_) => {
                            AppError::Config(msg)
                        }
                        _ => AppError::Io(msg),
                    }
                })?;

                if fetched.version <= cur_ver {
                    let next = self.update_status(
                        |inner| {
                            inner.verified_target = None;
                            inner.status.state = UpdateStateKind::UpToDate;
                            inner.status.latest_version = Some(fetched.version_str.clone());
                            inner.status.can_auto_apply = false;
                            inner.status.error = None;
                            inner.status.progress_pct = None;
                        },
                        &mut on_emit,
                    );
                    return Ok(next);
                }
                fetched
            }
        };

        self.update_status(
            |inner| {
                inner.verified_target = Some(target.clone());
                inner.status.state = UpdateStateKind::Downloading;
                inner.status.latest_version = Some(target.version_str.clone());
                inner.status.notes = (!target.notes.is_empty()).then(|| target.notes.clone());
                inner.status.download_url = Some(target.download_url.clone());
                inner.status.sha256 = Some(target.sha256.clone());
                inner.status.progress_pct = Some(0);
                inner.status.error = None;
            },
            &mut on_emit,
        );

        let staged_res = download_verify_and_stage_asset(
            &target.download_url,
            &target.sha256,
            target.size,
            target.asset_kind,
            self.edition,
            &exe_path,
            proxy_mode,
            self.allow_loopback_http,
            self.download_timeout,
            |pct| {
                let next_state = if pct >= 95 {
                    UpdateStateKind::Verifying
                } else {
                    UpdateStateKind::Downloading
                };
                self.update_status(
                    |inner| {
                        inner.status.state = next_state;
                        inner.status.progress_pct = Some(pct);
                    },
                    &mut on_emit,
                );
            },
        )
        .await;

        let staged_path = match staged_res {
            Ok(p) => p,
            Err(err) => {
                let msg = err.user_message();
                if let Some(lv) = log_vault {
                    lv.emit_log("WARN", "updater", &msg);
                }
                self.update_status(
                    |inner| {
                        if matches!(err, SwapError::EditionMismatch(_)) {
                            inner.verified_target = None;
                            inner.status.can_auto_apply = false;
                            inner.status.download_url = None;
                            inner.status.sha256 = None;
                        }
                        inner.status.state = UpdateStateKind::Error;
                        inner.status.error = Some(msg.clone());
                        inner.status.progress_pct = None;
                    },
                    &mut on_emit,
                );
                return Err(match err {
                    SwapError::Sha256Mismatch { .. }
                    | SwapError::EditionMismatch(_)
                    | SwapError::UnsafeArchive(_)
                    | SwapError::InsecureUrl(_) => AppError::Security(msg),
                    _ => AppError::Io(msg),
                });
            }
        };

        self.update_status(
            |inner| {
                inner.status.state = UpdateStateKind::Verifying;
                inner.status.progress_pct = Some(98);
            },
            &mut on_emit,
        );

        match commit_portable_swap_with(
            &exe_path,
            &staged_path,
            &self.current_version,
            &target.version_str,
            self.edition,
            promote_fn,
        ) {
            Ok(_marker) => {
                if let Some(lv) = log_vault {
                    lv.emit_log(
                        "INFO",
                        "updater",
                        &format!(
                            "已完成绿色版原子替换（{} v{} -> v{}），准备重启切换新版",
                            self.edition, self.current_version, target.version_str
                        ),
                    );
                }
                let ready = self.update_status(
                    |inner| {
                        inner.status.state = UpdateStateKind::Ready;
                        inner.status.progress_pct = Some(100);
                        inner.status.error = None;
                    },
                    &mut on_emit,
                );
                Ok(ready)
            }
            Err(err) => {
                let msg = err.user_message();
                if let Some(lv) = log_vault {
                    lv.emit_log("ERROR", "updater", &msg);
                }
                let next_state = match err {
                    SwapError::SwapRolledBack(_) => UpdateStateKind::RolledBack,
                    _ => UpdateStateKind::Error,
                };
                self.update_status(
                    |inner| {
                        if matches!(err, SwapError::EditionMismatch(_)) {
                            inner.verified_target = None;
                            inner.status.can_auto_apply = false;
                        }
                        inner.status.state = next_state;
                        inner.status.error = Some(msg.clone());
                        inner.status.progress_pct = None;
                    },
                    &mut on_emit,
                );
                match err {
                    SwapError::EditionMismatch(_) => Err(AppError::Security(msg)),
                    _ => Err(AppError::Io(msg)),
                }
            }
        }
    }

    pub fn spawn_relaunch_process(&self) -> Result<(), String> {
        let exe_path = self
            .target_exe
            .as_ref()
            .ok_or_else(|| "未定位到可执行文件路径".to_string())?;
        spawn_post_exit_relaunch(exe_path)
    }

    pub fn rollback_after_relaunch_failure(
        &self,
        err_msg: &str,
        log_vault: Option<&LogVault>,
    ) -> UpdateStatusDto {
        let target_ver = self
            .inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .status
            .latest_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string());

        let (next_state, msg) = if let Some(ref exe_path) = self.target_exe {
            match restore_old_backup(exe_path, &self.current_version, &target_ver, err_msg) {
                Ok(()) => (
                    UpdateStateKind::RolledBack,
                    format!(
                        "拉起新版程序失败（{}），已自动回滚并保留当前稳定版 v{}",
                        err_msg, self.current_version
                    ),
                ),
                Err(rb_err) => (
                    UpdateStateKind::RollbackFailed,
                    format!(
                        "拉起新版程序失败（{}），且自动回滚失败：{}",
                        err_msg, rb_err
                    ),
                ),
            }
        } else {
            (
                UpdateStateKind::Error,
                format!("拉起新版程序失败：{}", err_msg),
            )
        };

        if let Some(lv) = log_vault {
            lv.emit_log("ERROR", "updater", &msg);
        }
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        guard.status.state = next_state;
        guard.status.error = Some(msg);
        guard.status.progress_pct = None;
        guard.status.clone()
    }
}
