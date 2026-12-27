use crate::security::approval::{
    ApprovalDecision, ApprovalGate, ApprovalKind, ApprovalRequest, PlanApprovalBinding,
    VerifiedApprovalFacts,
};
use crate::security::cmd_guard::RiskLevel;
use crate::webquota::client_tx::{
    ferr, ClientAction, ClientTargetPaths, ClientTxCoordinator, FusionError, FusionErrorCode,
    PreparedClientPlan,
};
#[cfg(test)]
use crate::webquota::client_tx::{
    derive_managed_connection_id, ClientAttachConfig, ClientTargetId, CommitOutcomeState,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaConnectResult {
    pub path: String,
    pub backup_path: String,
    pub models_written: Vec<String>,
    #[serde(default)]
    pub needs_safe_storage_key_sync: bool,
    #[serde(default)]
    pub key_binding_state: String,
    #[serde(default)]
    pub short_id_collision_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertConflict {
    pub id: String,
    pub model: String,
    pub reason: String,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertPlan {
    pub can_revert: bool,
    pub legacy_backup_only: bool,
    pub to_remove: Vec<String>,
    pub to_keep_user_count: usize,
    pub conflicts: Vec<WebQuotaRevertConflict>,
    pub unknown_fields_preserved: bool,
    pub snapshot_token: String,
    #[serde(default)]
    pub needs_safe_storage_key_sync: bool,
    #[serde(default)]
    pub key_binding_state: String,
    #[serde(default)]
    pub short_id_collision_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaRevertResult {
    pub applied: bool,
    pub removed: Vec<String>,
    pub kept_user_count: usize,
    pub preserved_conflicts: Vec<String>,
    pub legacy_backup_only: bool,
    pub unchanged: bool,
}

pub fn manifest_path_for(config_path: &Path) -> PathBuf {
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model-connections.json");
    match config_path.parent() {
        Some(parent) => parent.join(format!("{}.axon-meta.json", file_name)),
        None => PathBuf::from(format!("{}.axon-meta.json", file_name)),
    }
}

fn app_support_base_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let trimmed = appdata.to_string_lossy().trim().to_string();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        return dirs::config_dir();
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            return Some(home.join("Library").join("Application Support"));
        }
        return dirs::config_dir();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        dirs::config_dir()
    }
}

pub fn resolve_antigravity_config_path_with_base(
    target: &str,
    base_dir: &Path,
) -> Result<PathBuf, String> {
    let folder = match target.trim().to_ascii_lowercase().as_str() {
        "lab" => "AGY Lab",
        "original" => "Antigravity",
        _ => return Err("不支持的接入目标，仅支持 lab 或 original".to_string()),
    };
    Ok(base_dir.join(folder).join("model-connections.json"))
}

pub fn resolve_antigravity_config_path(target: &str) -> Result<PathBuf, String> {
    let base = app_support_base_dir().ok_or_else(|| "无法定位应用配置目录".to_string())?;
    resolve_antigravity_config_path_with_base(target, &base)
}

pub fn revert_plan_from_prepared(plan: &PreparedClientPlan) -> WebQuotaRevertPlan {
    let conflicts: Vec<WebQuotaRevertConflict> = plan
        .revert_conflicts
        .iter()
        .map(|c| WebQuotaRevertConflict {
            id: c.id.clone(),
            model: c.model.clone(),
            reason: c.reason.clone(),
            action: c.action.clone(),
        })
        .collect();
    let can_revert = !plan.revert_to_remove.is_empty()
        || !conflicts.is_empty()
        || (plan.preview.plan_id.is_some() && !plan.legacy_backup_only);
    WebQuotaRevertPlan {
        can_revert,
        legacy_backup_only: plan.legacy_backup_only,
        to_remove: plan.revert_to_remove.clone(),
        to_keep_user_count: plan.revert_kept_user_count,
        conflicts,
        unknown_fields_preserved: !plan.legacy_backup_only,
        snapshot_token: plan.snapshot_token.clone(),
        needs_safe_storage_key_sync: plan.needs_safe_storage_key_sync,
        key_binding_state: plan.key_binding_state.clone(),
        short_id_collision_detected: plan.short_id_collision_detected,
    }
}

pub async fn request_plan_approval_and_commit(
    coord: Arc<ClientTxCoordinator>,
    gate: &ApprovalGate,
    plan: PreparedClientPlan,
    title: String,
    detail: String,
    sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
) -> Result<crate::webquota::client_tx::ClientCommitDetails, FusionError> {
    if plan.preview.plan_id.is_none() {
        return tokio::task::spawn_blocking(move || coord.finish_noop_plan(plan))
            .await
            .map_err(|e| {
                ferr(
                    FusionErrorCode::Unavailable,
                    &format!("后台客户端配置收尾任务异常终止: {}", e),
                    true,
                    "retry_later",
                )
            })?;
    }

    let request_id = format!("client-tx-{}", uuid::Uuid::new_v4().simple());
    let masked_diff = plan
        .preview
        .changes
        .iter()
        .map(|c| format!("[{}] {}: {}", c.target_alias, c.relative_label, c.masked_diff))
        .collect::<Vec<_>>()
        .join("\n");
    let files_preview = vec![plan.target_paths.connections_path.to_string_lossy().into_owned()];

    let req = ApprovalRequest {
        id: request_id.clone(),
        workspace_id: format!("client:{}", plan.target.as_str()),
        kind: ApprovalKind::FileWrite,
        title,
        detail: detail.clone(),
        diff_preview: Some(masked_diff.clone()),
        allow_session_grant: false,
        allow_similar_prefix: None,
        editable_command: None,
        ai_reason: None,
        verified_facts: VerifiedApprovalFacts {
            action_label: "客户端受管配置单次审批".to_string(),
            files_preview,
            total_files: plan.preview.change_count.max(1),
            risk_level: RiskLevel::Red,
            risk_reason: detail,
            raw_command: None,
            raw_diff: Some(masked_diff),
        },
        fingerprint: None,
    };

    let binding = PlanApprovalBinding {
        plan_id: plan.plan_id.clone(),
        plan_digest: plan.plan_digest,
        instance_id: plan.instance_id.clone(),
        epoch: plan.epoch,
        expires_at_unix_ms: plan.expires_at_unix_ms,
    };

    let decision = gate
        .request_plan_approval(req, binding, Duration::from_secs(120), sink)
        .await;

    match decision {
        ApprovalDecision::ApprovedOnce => {
            let gate_cloned = gate.clone();
            let plan_id = plan.plan_id.clone();
            let conn_path = plan.target_paths.connections_path.clone();
            let slots_path = plan.target_paths.slots_path.clone();
            let expected_conn_sha = plan.preview_connections_sha256.clone();
            let expected_slots_sha = plan.preview_slots_sha256.clone();
            tokio::task::spawn_blocking(move || {
                coord.verify_post_approval_snapshot(
                    &conn_path,
                    &slots_path,
                    expected_conn_sha.as_deref(),
                    expected_slots_sha.as_deref(),
                )?;
                coord.commit_with_receipt(&gate_cloned, &plan_id, &request_id)
            })
            .await
            .map_err(|e| {
                ferr(
                    FusionErrorCode::Unavailable,
                    &format!("后台客户端配置提交任务异常终止: {}", e),
                    true,
                    "retry_later",
                )
            })?
        }
        ApprovalDecision::KillSwitched => Err(ferr(
            FusionErrorCode::Denied,
            "已触发紧急断开，客户端配置操作已取消",
            false,
            "release_kill_switch",
        )),
        _ => Err(ferr(
            FusionErrorCode::Denied,
            "用户拒绝或未确认客户端配置修改",
            false,
            "retry_after_confirm",
        )),
    }
}

pub fn preview_revert_antigravity_with_coord(
    coord: &ClientTxCoordinator,
    paths: &ClientTargetPaths,
) -> Result<WebQuotaRevertPlan, FusionError> {
    preview_revert_antigravity_with_coord_and_key(coord, paths, None)
}

pub fn preview_revert_antigravity_with_coord_and_key(
    coord: &ClientTxCoordinator,
    paths: &ClientTargetPaths,
    current_local_key: Option<&str>,
) -> Result<WebQuotaRevertPlan, FusionError> {
    let plan = coord.preview(paths, ClientAction::Withdraw, None, None, None, None)?;
    let mut rev = revert_plan_from_prepared(&plan);
    if let Ok(st) = coord.inspect_target_status(paths, current_local_key) {
        rev.needs_safe_storage_key_sync = st.needs_safe_storage_key_sync;
        rev.key_binding_state = st.key_binding_state;
        rev.short_id_collision_detected =
            rev.short_id_collision_detected || st.short_id_collision_detected;
    }
    Ok(rev)
}

/// Isolated state root helper when legacy `*_at` functions are called without an explicit coordinator.
#[cfg(test)]
fn isolated_compat_state_root(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let grand = parent.parent().unwrap_or(parent);
    grand.join(".axon-tx-state")
}

#[cfg(test)]
fn compat_target_paths(config_path: &Path) -> ClientTargetPaths {
    let is_original = config_path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Antigravity"));
    let target = if is_original {
        ClientTargetId::Original
    } else {
        ClientTargetId::Lab
    };
    ClientTargetPaths::from_connections_path(target, config_path)
}

#[cfg(test)]
fn run_with_auto_approved_test_gate<F, T>(
    coord: &ClientTxCoordinator,
    plan: PreparedClientPlan,
    action: F,
) -> Result<T, String>
where
    F: FnOnce(crate::webquota::client_tx::ClientCommitDetails) -> T,
{
    let gate = ApprovalGate::new_default();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let details = rt
        .block_on(async {
            if plan.preview.plan_id.is_none() {
                return coord.finish_noop_plan(plan);
            }
            let req_id = format!("compat-{}", uuid::Uuid::new_v4().simple());
            let gate_bg = gate.clone();
            let rid_bg = req_id.clone();
            let h = tokio::spawn(async move {
                for _ in 0..50 {
                    if gate_bg.pending_count() > 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                gate_bg.resolve(&rid_bg, true, false);
            });
            let req = ApprovalRequest {
                id: req_id.clone(),
                workspace_id: "compat".to_string(),
                kind: ApprovalKind::FileWrite,
                allow_session_grant: false,
                verified_facts: VerifiedApprovalFacts {
                    action_label: "客户端受管配置兼容操作".to_string(),
                    risk_level: RiskLevel::Red,
                    ..Default::default()
                },
                ..Default::default()
            };
            let binding = PlanApprovalBinding {
                plan_id: plan.plan_id.clone(),
                plan_digest: plan.plan_digest,
                instance_id: plan.instance_id.clone(),
                epoch: plan.epoch,
                expires_at_unix_ms: plan.expires_at_unix_ms,
            };
            let dec = gate
                .request_plan_approval(req, binding, Duration::from_secs(5), &|_| {})
                .await;
            let _ = h.await;
            match dec {
                ApprovalDecision::ApprovedOnce => {
                    coord.commit_with_receipt(&gate, &plan.plan_id, &req_id)
                }
                _ => Err(ferr(
                    FusionErrorCode::Denied,
                    "审批未通过",
                    false,
                    "retry_after_confirm",
                )),
            }
        })
        .map_err(|e| e.message)?;
    Ok(action(details))
}

#[cfg(test)]
pub fn connect_antigravity_at_with_state(
    state_root: &Path,
    config_path: &Path,
    relay_base_v1: &str,
    api_key: &str,
    models: &[String],
) -> Result<WebQuotaConnectResult, String> {
    let coord = ClientTxCoordinator::new(state_root, "compat-host");
    let paths = compat_target_paths(config_path);
    let cfg = ClientAttachConfig {
        relay_base_v1: relay_base_v1.to_string(),
        api_key: api_key.to_string(),
        models: models.to_vec(),
    };
    let plan = coord
        .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
        .map_err(|e| e.message)?;
    run_with_auto_approved_test_gate(&coord, plan, |details| WebQuotaConnectResult {
        path: config_path.to_string_lossy().into_owned(),
        backup_path: details.backup_ref,
        models_written: details.models_written,
        needs_safe_storage_key_sync: details.needs_safe_storage_key_sync,
        key_binding_state: details.key_binding_state,
        short_id_collision_detected: details.short_id_collision_detected,
    })
}

#[cfg(test)]
pub fn connect_antigravity_at(
    config_path: &Path,
    relay_base_v1: &str,
    api_key: &str,
    models: &[String],
) -> Result<WebQuotaConnectResult, String> {
    let state_root = isolated_compat_state_root(config_path);
    connect_antigravity_at_with_state(&state_root, config_path, relay_base_v1, api_key, models)
}

#[cfg(test)]
pub fn preview_revert_antigravity_at_with_state(
    state_root: &Path,
    config_path: &Path,
) -> Result<WebQuotaRevertPlan, String> {
    let coord = ClientTxCoordinator::new(state_root, "compat-host");
    let paths = compat_target_paths(config_path);
    preview_revert_antigravity_with_coord(&coord, &paths).map_err(|e| e.message)
}

#[cfg(test)]
pub fn preview_revert_antigravity_at(config_path: &Path) -> Result<WebQuotaRevertPlan, String> {
    let state_root = isolated_compat_state_root(config_path);
    preview_revert_antigravity_at_with_state(&state_root, config_path)
}

#[cfg(test)]
pub fn revert_antigravity_with_options_at_with_state(
    state_root: &Path,
    config_path: &Path,
    confirm_conflicts: Option<&[String]>,
    expected_snapshot_token: Option<&str>,
) -> Result<WebQuotaRevertResult, String> {
    let coord = ClientTxCoordinator::new(state_root, "compat-host");
    let paths = compat_target_paths(config_path);
    let plan = coord
        .preview(
            &paths,
            ClientAction::Withdraw,
            None,
            None,
            confirm_conflicts,
            expected_snapshot_token,
        )
        .map_err(|e| e.message)?;
    run_with_auto_approved_test_gate(&coord, plan, |details| {
        let applied = matches!(
            details.result.state,
            CommitOutcomeState::Applied | CommitOutcomeState::Exact | CommitOutcomeState::Merged
        );
        WebQuotaRevertResult {
            applied,
            removed: details.removed,
            kept_user_count: details.kept_user_count,
            preserved_conflicts: details.preserved_conflicts,
            legacy_backup_only: details.legacy_backup_only,
            unchanged: !applied,
        }
    })
}

#[cfg(test)]
pub fn revert_antigravity_with_options_at(
    config_path: &Path,
    confirm_conflicts: Option<&[String]>,
    expected_snapshot_token: Option<&str>,
) -> Result<WebQuotaRevertResult, String> {
    let state_root = isolated_compat_state_root(config_path);
    revert_antigravity_with_options_at_with_state(
        &state_root,
        config_path,
        confirm_conflicts,
        expected_snapshot_token,
    )
}

#[cfg(test)]
pub fn restore_legacy_backup_at_with_state(
    state_root: &Path,
    config_path: &Path,
) -> Result<bool, String> {
    let coord = ClientTxCoordinator::new(state_root, "compat-host");
    let paths = compat_target_paths(config_path);
    let plan = coord
        .preview_restore_legacy_backup(&paths)
        .map_err(|e| e.message)?;
    if plan.preview.plan_id.is_none() {
        return Ok(false);
    }
    run_with_auto_approved_test_gate(&coord, plan, |details| {
        matches!(
            details.result.state,
            CommitOutcomeState::Applied | CommitOutcomeState::Exact | CommitOutcomeState::Merged
        )
    })
}

#[cfg(test)]
pub fn restore_legacy_backup_at(config_path: &Path) -> Result<bool, String> {
    let state_root = isolated_compat_state_root(config_path);
    restore_legacy_backup_at_with_state(&state_root, config_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::fs;

    #[test]
    fn connect_writes_models_and_persists_state_outside_client_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let cfg_path = client_dir.join("model-connections.json");
        let original = json!([
            {
                "id": "existing-custom-1",
                "baseUrl": "https://api.example.com/v1",
                "model": "claude-sonnet",
                "apiKey": "sk-existing",
                "contextTokens": 200000
            }
        ]);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

        let models = vec![
            "gemini-4-neon".to_string(),
            "gemini-image".to_string(),
            "gemini-4-hydrogen".to_string(),
        ];
        let res = connect_antigravity_at_with_state(
            &state_dir,
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-xyz",
            &models,
        )
        .unwrap();

        assert_eq!(
            res.models_written,
            vec!["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()]
        );
        // State stored in private <state>/fusion/v1/{owners,tx,locks}, NOT in client_dir!
        assert!(Path::new(&res.backup_path).is_dir());
        assert!(state_dir.join("fusion").join("v1").join("owners").is_dir());
        assert!(!manifest_path_for(&cfg_path).exists());

        let updated: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        let expected_neon_id = derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-neon");
        let expected_hydro_id =
            derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-hydrogen");
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0]["id"], "existing-custom-1");
        assert_eq!(updated[0]["apiKey"], "sk-existing");
        assert_eq!(updated[1]["id"], expected_neon_id);
        assert_eq!(updated[2]["id"], expected_hydro_id);
        assert_eq!(updated[1]["baseUrl"], "http://127.0.0.1:18084/v1");
        // AGY Lab never writes plaintext apiKey and defaults new rows to 512K!
        assert!(updated[1].get("apiKey").is_none());
        assert_eq!(updated[1]["contextTokens"], 512_000);
        assert_eq!(updated[1]["providerContextTokens"], 1_000_000);
        assert_eq!(updated[1]["supportsImages"], true);
        assert!(res.needs_safe_storage_key_sync);
        assert_eq!(res.key_binding_state, "pending_bind");
        assert!(!res.short_id_collision_detected);

        // Idempotent re-connect replaces previous managed rows without duplicating
        let res2 = connect_antigravity_at_with_state(
            &state_dir,
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-new",
            &["gemini-4-neon".to_string()],
        )
        .unwrap();
        assert_eq!(res2.models_written, vec!["gemini-4-neon".to_string()]);
        let updated2: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(updated2.len(), 2);
        assert_eq!(updated2[0]["id"], "existing-custom-1");
        assert_eq!(updated2[1]["id"], expected_neon_id);
        assert!(updated2[1].get("apiKey").is_none());

        // Original Antigravity preserves its direct apiKey & 1M contract with strict physical isolation
        let orig_dir = tmp.path().join("Antigravity");
        fs::create_dir_all(&orig_dir).unwrap();
        let orig_cfg = orig_dir.join("model-connections.json");
        fs::write(&orig_cfg, b"[]").unwrap();
        let lab_bytes_before = fs::read(&cfg_path).unwrap();
        let orig_res = connect_antigravity_at_with_state(
            &state_dir,
            &orig_cfg,
            "http://127.0.0.1:18084/v1",
            "local-key-orig",
            &["gemini-4-neon".to_string()],
        )
        .unwrap();
        assert!(!orig_res.needs_safe_storage_key_sync);
        assert_eq!(orig_res.key_binding_state, "verified");
        let orig_arr: Vec<Value> = serde_json::from_slice(&fs::read(&orig_cfg).unwrap()).unwrap();
        assert_eq!(orig_arr[0]["apiKey"], "local-key-orig");
        assert_eq!(orig_arr[0]["contextTokens"], 1_000_000);
        assert_eq!(fs::read(&cfg_path).unwrap(), lab_bytes_before);
    }

    #[test]
    fn connect_missing_file_errors_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let missing = client_dir.join("model-connections.json");
        let err = connect_antigravity_at(
            &missing,
            "http://127.0.0.1:18084/v1",
            "k",
            &["gemini-4-neon".to_string()],
        )
        .unwrap_err();
        assert_eq!(err, "没有找到该软件的模型配置");
    }

    #[test]
    fn diff_revert_preserves_post_connect_models_unknown_fields_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let cfg_path = client_dir.join("model-connections.json");
        let initial = json!([
            {
                "id": "user-model-A",
                "baseUrl": "https://api.example.com/v1",
                "model": "claude-sonnet",
                "displayName": "Original A",
                "customExtra": { "tier": "pro", "flags": [1, 2] },
                "apiKey": "sk-user-a"
            }
        ]);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&initial).unwrap()).unwrap();

        connect_antigravity_at_with_state(
            &state_dir,
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()],
        )
        .unwrap();

        // After connect: user edits A's displayName and adds model B with unknown fields
        let mut current: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        current[0]["displayName"] = json!("Renamed A By User");
        current.push(json!({
            "id": "user-model-B",
            "baseUrl": "https://custom.local/v1",
            "model": "gpt-5",
            "unknownTag": "keep-me",
            "apiKey": "sk-user-b"
        }));
        fs::write(&cfg_path, serde_json::to_vec_pretty(&current).unwrap()).unwrap();

        let plan = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(plan.can_revert);
        assert!(!plan.legacy_backup_only);
        assert!(plan.unknown_fields_preserved);
        let expected_neon_id = derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-neon");
        let expected_hydro_id =
            derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-hydrogen");
        assert_eq!(
            plan.to_remove,
            vec![expected_neon_id, expected_hydro_id]
        );
        assert_eq!(plan.to_keep_user_count, 2);
        assert!(plan.conflicts.is_empty());

        let res1 = revert_antigravity_with_options_at_with_state(
            &state_dir,
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap();
        assert!(res1.applied);
        assert!(!res1.unchanged);
        assert!(!res1.legacy_backup_only);
        assert_eq!(res1.removed.len(), 2);
        assert_eq!(res1.kept_user_count, 2);

        let after1: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after1.len(), 2);
        assert_eq!(after1[0]["id"], "user-model-A");
        assert_eq!(after1[0]["displayName"], "Renamed A By User");
        assert_eq!(after1[0]["customExtra"]["tier"], "pro");
        assert_eq!(after1[1]["id"], "user-model-B");
        assert_eq!(after1[1]["unknownTag"], "keep-me");

        // Second revert must be idempotent and never touch user data
        let plan2 = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(!plan2.can_revert);
        assert!(!plan2.legacy_backup_only);
        assert!(plan2.to_remove.is_empty());
        assert_eq!(plan2.to_keep_user_count, 2);

        let res2 = revert_antigravity_with_options_at_with_state(
            &state_dir,
            &cfg_path,
            None,
            Some(&plan2.snapshot_token),
        )
        .unwrap();
        assert!(!res2.applied);
        assert!(res2.unchanged);
        assert!(!res2.legacy_backup_only);
        assert!(res2.removed.is_empty());
        assert_eq!(res2.kept_user_count, 2);

        let after2: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after2, after1);
    }

    #[test]
    fn diff_revert_preserves_modified_managed_entry_until_conflict_confirmed() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let cfg_path = client_dir.join("model-connections.json");
        fs::write(&cfg_path, b"[{\"id\":\"user-a\",\"model\":\"claude\"}]").unwrap();

        connect_antigravity_at_with_state(
            &state_dir,
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string(), "gemini-4-hydrogen".to_string()],
        )
        .unwrap();

        // User modifies gemini-4-neon manually, leaves gemini-4-hydrogen untouched
        let mut current: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        current[1]["displayName"] = json!("My Edited Neon");
        current[1]["contextTokens"] = json!(512000);
        fs::write(&cfg_path, serde_json::to_vec_pretty(&current).unwrap()).unwrap();

        let expected_neon_id = derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-neon");
        let expected_hydro_id =
            derive_managed_connection_id(ClientTargetId::Lab, "gemini-4-hydrogen");
        let plan = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(plan.can_revert);
        assert_eq!(plan.to_remove, vec![expected_hydro_id.clone()]);
        assert_eq!(plan.to_keep_user_count, 1);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].id, expected_neon_id);
        assert!(!plan.conflicts[0].reason.contains("local-key-1"));

        // Revert without confirming conflict -> removes only hydrogen, preserves neon
        let res1 = revert_antigravity_with_options_at_with_state(
            &state_dir,
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap();
        assert!(res1.applied);
        assert_eq!(res1.removed, vec![expected_hydro_id]);
        assert_eq!(res1.preserved_conflicts, vec![expected_neon_id.clone()]);

        let after1: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after1.len(), 2);
        assert_eq!(after1[0]["id"], "user-a");
        assert_eq!(after1[1]["id"], expected_neon_id);
        assert_eq!(after1[1]["displayName"], "My Edited Neon");

        // Now preview again and explicitly confirm the conflict ID
        let plan2 = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(plan2.can_revert);
        assert!(plan2.to_remove.is_empty());
        assert_eq!(plan2.conflicts.len(), 1);

        let confirm = vec![expected_neon_id.clone()];
        let res2 = revert_antigravity_with_options_at_with_state(
            &state_dir,
            &cfg_path,
            Some(&confirm),
            Some(&plan2.snapshot_token),
        )
        .unwrap();
        assert!(res2.applied);
        assert_eq!(res2.removed, vec![expected_neon_id]);
        assert!(res2.preserved_conflicts.is_empty());

        let after2: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after2.len(), 1);
        assert_eq!(after2[0]["id"], "user-a");
    }

    #[test]
    fn diff_revert_rejects_stale_snapshot_token() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let cfg_path = client_dir.join("model-connections.json");
        fs::write(&cfg_path, b"[{\"id\":\"user-a\"}]").unwrap();

        connect_antigravity_at_with_state(
            &state_dir,
            &cfg_path,
            "http://127.0.0.1:18084/v1",
            "local-key-1",
            &["gemini-4-neon".to_string()],
        )
        .unwrap();

        let plan = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        let pre_edit_bytes = fs::read(&cfg_path).unwrap();

        // Concurrent external edit invalidates expected_snapshot_token
        let mut modified: Vec<Value> = serde_json::from_slice(&pre_edit_bytes).unwrap();
        modified.push(json!({"id": "concurrent-user-c"}));
        fs::write(&cfg_path, serde_json::to_vec_pretty(&modified).unwrap()).unwrap();

        let err_token = revert_antigravity_with_options_at_with_state(
            &state_dir,
            &cfg_path,
            None,
            Some(&plan.snapshot_token),
        )
        .unwrap_err();
        assert!(err_token.contains("发生变化"));
        let still_there: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(still_there.len(), 3);
    }

    #[test]
    fn legacy_backup_only_never_auto_overwrites_and_requires_explicit_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let cfg_path = client_dir.join("model-connections.json");
        let bak_old = client_dir.join("model-connections.json.bak-axon-1000000000001");
        let bak_new = client_dir.join("model-connections.json.bak-axon-1000000000002");

        fs::write(&cfg_path, b"[{\"id\":\"user-added-later\"}]").unwrap();
        fs::write(&bak_old, b"[{\"id\":\"older-backup\"}]").unwrap();
        fs::write(&bak_new, b"[{\"id\":\"latest-backup\"}]").unwrap();

        let plan = preview_revert_antigravity_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(!plan.can_revert);
        assert!(plan.legacy_backup_only);
        assert!(!plan.unknown_fields_preserved);

        // Safe revert must refuse to overwrite when legacy_backup_only == true
        let res =
            revert_antigravity_with_options_at_with_state(&state_dir, &cfg_path, None, None)
                .unwrap();
        assert!(!res.applied);
        assert!(res.legacy_backup_only);
        assert!(res.unchanged);
        let unchanged: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(unchanged[0]["id"], "user-added-later");

        // Explicit legacy restore overwrites with latest .bak-axon-* (or legacy .bak-lingohub-*) backup
        let restored = restore_legacy_backup_at_with_state(&state_dir, &cfg_path).unwrap();
        assert!(restored);
        let content: Vec<Value> = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["id"], "latest-backup");
    }

    #[test]
    fn connect_paths_resolve_per_platform() {
        let win_base = Path::new("D:\\MockAppData\\Roaming");
        let win_lab = resolve_antigravity_config_path_with_base("lab", win_base).unwrap();
        let win_orig = resolve_antigravity_config_path_with_base("original", win_base).unwrap();
        assert!(win_lab.ends_with(Path::new("AGY Lab").join("model-connections.json")));
        assert!(win_orig.ends_with(Path::new("Antigravity").join("model-connections.json")));

        let mac_base = Path::new("/Users/example/Library/Application Support");
        let mac_lab = resolve_antigravity_config_path_with_base("lab", mac_base).unwrap();
        let mac_orig = resolve_antigravity_config_path_with_base("original", mac_base).unwrap();
        assert_eq!(
            mac_lab,
            mac_base.join("AGY Lab").join("model-connections.json")
        );
        assert_eq!(
            mac_orig,
            mac_base.join("Antigravity").join("model-connections.json")
        );

        let linux_base = Path::new("/home/example/.config");
        let linux_lab = resolve_antigravity_config_path_with_base("lab", linux_base).unwrap();
        assert_eq!(
            linux_lab,
            linux_base.join("AGY Lab").join("model-connections.json")
        );

        assert!(resolve_antigravity_config_path_with_base("unknown", mac_base).is_err());

        let host_lab = resolve_antigravity_config_path("lab").unwrap();
        let host_orig = resolve_antigravity_config_path("original").unwrap();
        assert!(host_lab.ends_with(Path::new("AGY Lab").join("model-connections.json")));
        assert!(host_orig.ends_with(Path::new("Antigravity").join("model-connections.json")));
    }

    #[tokio::test]
    async fn request_plan_approval_and_commit_aborts_on_concurrent_drift_during_approval_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let lab_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&lab_dir).unwrap();
        let conn_path = lab_dir.join("model-connections.json");
        let slots_path = lab_dir.join("native-model-slots.json");
        fs::write(&conn_path, b"[]\n").unwrap();
        fs::write(&slots_path, b"{\"officialSlots\":{}}\n").unwrap();

        let coord = Arc::new(ClientTxCoordinator::new(&state_dir, "inst-async-drift"));
        let gate = ApprovalGate::new_default();
        let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);
        let cfg = ClientAttachConfig {
            relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
            api_key: "lk-async".to_string(),
            models: vec!["gemini-4-neon".to_string()],
        };

        let plan = coord
            .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
            .unwrap();
        let gate_cb = gate.clone();
        let slots_for_cb = slots_path.clone();
        let err = request_plan_approval_and_commit(
            Arc::clone(&coord),
            &gate,
            plan,
            "测试审批后复读防漂移".to_string(),
            "审批期间外部并发修改槽位文件".to_string(),
            &move |req| {
                // External concurrent edit occurs WHILE waiting for user approval!
                fs::write(&slots_for_cb, b"{\"officialSlots\":{\"ext\":801}}\n").unwrap();
                gate_cb.resolve(&req.id, true, false);
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, FusionErrorCode::Drift);
        assert_eq!(fs::read(&conn_path).unwrap(), b"[]\n");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn lab_config_path_macos() {
        let mac_lab = resolve_antigravity_config_path("lab").unwrap();
        let s = mac_lab.to_string_lossy();
        assert!(
            s.ends_with("Library/Application Support/AGY Lab/model-connections.json"),
            "unexpected macOS lab path: {}",
            s
        );
        let mac_orig = resolve_antigravity_config_path("original").unwrap();
        let so = mac_orig.to_string_lossy();
        assert!(
            so.ends_with("Library/Application Support/Antigravity/model-connections.json"),
            "unexpected macOS original path: {}",
            so
        );
    }
}
