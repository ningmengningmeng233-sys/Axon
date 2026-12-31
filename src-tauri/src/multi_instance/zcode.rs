//! ZCode 独立只读体检（六变量、异常 JSON、dataBaseDir 重定向与多实例冲突，零写入）
//! 及与创建解耦的独立修复预演、原子备份、最小变更、写后复查、失败自动回滚与还原流程。

use super::adapters::build_zcode_env_map;
use super::store::{
    is_same_or_nested, is_same_path, normalize_path_for_compare, sanitize_id_for_filename,
};
use super::types::{
    HealthIssue, InstanceRecord, IssueSeverity, ZcodeAuditReport, ZcodeBackupSummary,
    ZcodeEnvVarCheck, ZcodeRepairApplyResult, ZcodeRepairPreview, ZcodeRepairRestoreResult,
    REPAIR_PLAN_TTL_MS, ZCODE_BACKUPS_DIR_NAME,
};
use crate::crypto_util::sha256_hex;
use crate::infra::time::now_unix_ms;
use crate::AppError;
use axon_core::atomic_write_bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// ZCode 多开隔离必需的 6 个核心环境变量。
pub const ZCODE_REQUIRED_ENV_VARS: [&str; 6] = [
    "ZCODE_DESKTOP_USER_DATA_DIR",
    "ZCODE_DESKTOP_SESSION_DATA_DIR",
    "ZCODE_DATA_BASE_DIR",
    "ZCODE_DESKTOP_HOME_DIR",
    "ZCODE_DESKTOP_APPLICATION_NAME",
    "HOME",
];

/// 解析 ZCode 主号配置目录（`<home>/.zcode/v2`，支持测试覆盖家目录，绝不触碰真实主号）。
pub fn resolve_zcode_main_dir(home_override: Option<&Path>) -> Option<PathBuf> {
    let home = home_override
        .map(Path::to_path_buf)
        .or_else(dirs::home_dir)?;
    Some(home.join(".zcode").join("v2"))
}

/// 解析 ZCode 主号 `setting.json` 路径。
pub fn resolve_zcode_main_setting_path(home_override: Option<&Path>) -> Option<PathBuf> {
    resolve_zcode_main_dir(home_override).map(|d| d.join("setting.json"))
}

#[derive(Debug, Clone)]
pub(crate) struct StoredRepairPlan {
    pub repair_plan_id: String,
    pub setting_path: PathBuf,
    pub original_sha256: String,
    pub old_data_base_dir: Option<String>,
    pub expires_at_ms: u64,
    pub consumed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct ZcodeRepairRegistry {
    plans: HashMap<String, StoredRepairPlan>,
}

impl ZcodeRepairRegistry {
    pub fn insert(&mut self, plan: StoredRepairPlan) {
        let now = now_unix_ms();
        self.plans.retain(|_, p| !p.consumed && p.expires_at_ms > now);
        self.plans.insert(plan.repair_plan_id.clone(), plan);
    }

    pub fn get_mut(&mut self, plan_id: &str) -> Option<&mut StoredRepairPlan> {
        self.plans.get_mut(plan_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ZcodeBackupMeta {
    backup_id: String,
    setting_path: String,
    original_sha256: String,
    old_data_base_dir: Option<String>,
    created_at_ms: u64,
}

/// 严格只读体检 ZCode 主号配置与全部/指定 ZCode 隔离实例（保证零磁盘写入）。
pub fn audit_zcode(
    home_override: Option<&Path>,
    all_instances: &[InstanceRecord],
    target_instance: Option<&InstanceRecord>,
    zcode_running: bool,
) -> ZcodeAuditReport {
    let main_dir = resolve_zcode_main_dir(home_override);
    let setting_path = resolve_zcode_main_setting_path(home_override)
        .unwrap_or_else(|| PathBuf::from(".zcode/v2/setting.json"));
    let setting_path_str = setting_path.to_string_lossy().into_owned();

    let mut issues: Vec<HealthIssue> = Vec::new();
    let mut env_checks: Vec<ZcodeEnvVarCheck> = Vec::new();

    // 1. 核查目标实例（或所有已登记 ZCode 实例）的 6 环境变量规划与隔离完整性
    let zcode_instances: Vec<&InstanceRecord> = all_instances
        .iter()
        .filter(|i| i.adapter_id.eq_ignore_ascii_case("zcode"))
        .collect();

    let inspect_target = target_instance.or_else(|| zcode_instances.first().copied());
    if let Some(inst) = inspect_target {
        let root = Path::new(&inst.root_dir);
        let env_map = build_zcode_env_map(root, inst.display_index);
        let norm_root = normalize_path_for_compare(root).ok();
        let norm_main_home = home_override
            .map(Path::to_path_buf)
            .or_else(dirs::home_dir)
            .and_then(|p| normalize_path_for_compare(&p).ok());

        for key in ZCODE_REQUIRED_ENV_VARS {
            let val = env_map.get(key).cloned().unwrap_or_default();
            let mut valid = !val.trim().is_empty();
            let mut note: Option<String> = None;

            if key != "ZCODE_DESKTOP_APPLICATION_NAME" && valid {
                if let Ok(norm_val) = normalize_path_for_compare(Path::new(&val)) {
                    if let Some(ref nr) = norm_root {
                        if !is_same_or_nested(&norm_val, nr) {
                            valid = false;
                            note = Some("变量路径未落在实例隔离根目录内".into());
                        }
                    }
                    if let Some(ref mh) = norm_main_home {
                        if is_same_path(&norm_val, mh) {
                            valid = false;
                            note = Some("变量路径指向主号家目录，存在串号风险".into());
                        }
                    }
                    for other in &zcode_instances {
                        if other.instance_id == inst.instance_id {
                            continue;
                        }
                        if let Ok(other_root) =
                            normalize_path_for_compare(Path::new(&other.root_dir))
                        {
                            if is_same_or_nested(&norm_val, &other_root) {
                                valid = false;
                                note = Some(format!(
                                    "与 ZCode 实例 #{} 目录冲突",
                                    other.display_index
                                ));
                            }
                        }
                    }
                } else {
                    valid = false;
                    note = Some("环境变量目标路径非法".into());
                }
            }
            if !valid {
                issues.push(HealthIssue::new(
                    "ZCODE_ENV_ISOLATION_INVALID",
                    IssueSeverity::Error,
                    format!("ZCode 隔离环境变量 {} 校验未通过", key),
                    note.clone(),
                ));
            }
            env_checks.push(ZcodeEnvVarCheck {
                key: key.to_string(),
                expected_value: val,
                valid,
                note,
            });
        }
    } else {
        for key in ZCODE_REQUIRED_ENV_VARS {
            env_checks.push(ZcodeEnvVarCheck {
                key: key.to_string(),
                expected_value: String::new(),
                valid: true,
                note: Some("尚未创建 ZCode 隔离实例".into()),
            });
        }
    }

    // 2. 只读检查主号 setting.json 是否存在、JSON 合法性与 dataBaseDir 重定向冲突
    let setting_exists = setting_path.exists();
    if !setting_exists {
        return ZcodeAuditReport {
            setting_path: setting_path_str,
            setting_exists: false,
            setting_valid_json: true,
            parse_error: None,
            configured_data_base_dir: None,
            redirect_conflict: false,
            conflicting_instances: Vec::new(),
            env_checks,
            zcode_running,
            issues,
        };
    }

    // 拒绝跟随符号链接主配置
    if fs::symlink_metadata(&setting_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        issues.push(HealthIssue::new(
            "ZCODE_SETTING_SYMLINK",
            IssueSeverity::Error,
            "ZCode 主配置 setting.json 为符号链接，无法确认归属",
            Some(setting_path_str.clone()),
        ));
        return ZcodeAuditReport {
            setting_path: setting_path_str,
            setting_exists: true,
            setting_valid_json: false,
            parse_error: Some("setting.json 是符号链接".into()),
            configured_data_base_dir: None,
            redirect_conflict: true,
            conflicting_instances: Vec::new(),
            env_checks,
            zcode_running,
            issues,
        };
    }

    let bytes = match fs::read(&setting_path) {
        Ok(b) => b,
        Err(e) => {
            let err_msg = format!("读取 setting.json 失败: {}", e);
            issues.push(HealthIssue::new(
                "ZCODE_SETTING_READ_FAILED",
                IssueSeverity::Error,
                err_msg.clone(),
                Some(setting_path_str.clone()),
            ));
            return ZcodeAuditReport {
                setting_path: setting_path_str,
                setting_exists: true,
                setting_valid_json: false,
                parse_error: Some(err_msg),
                configured_data_base_dir: None,
                redirect_conflict: false,
                conflicting_instances: Vec::new(),
                env_checks,
                zcode_running,
                issues,
            };
        }
    };

    let clean_bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let parsed: Value = match serde_json::from_slice(clean_bytes) {
        Ok(v) => v,
        Err(e) => {
            let err_msg = format!("ZCode 主配置 setting.json 解析失败（损坏 JSON）: {}", e);
            issues.push(HealthIssue::new(
                "ZCODE_SETTING_JSON_CORRUPT",
                IssueSeverity::Error,
                err_msg.clone(),
                Some(setting_path_str.clone()),
            ));
            return ZcodeAuditReport {
                setting_path: setting_path_str,
                setting_exists: true,
                setting_valid_json: false,
                parse_error: Some(err_msg),
                configured_data_base_dir: None,
                redirect_conflict: false,
                conflicting_instances: Vec::new(),
                env_checks,
                zcode_running,
                issues,
            };
        }
    };

    let Some(obj) = parsed.as_object() else {
        let err_msg = "ZCode 主配置 setting.json 根节点不是 JSON 对象".to_string();
        issues.push(HealthIssue::new(
            "ZCODE_SETTING_NOT_OBJECT",
            IssueSeverity::Error,
            err_msg.clone(),
            Some(setting_path_str.clone()),
        ));
        return ZcodeAuditReport {
            setting_path: setting_path_str,
            setting_exists: true,
            setting_valid_json: false,
            parse_error: Some(err_msg),
            configured_data_base_dir: None,
            redirect_conflict: false,
            conflicting_instances: Vec::new(),
            env_checks,
            zcode_running,
            issues,
        };
    };

    let configured_data_base_dir = obj
        .get("dataBaseDir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut redirect_conflict = false;
    let mut conflicting_instances: Vec<String> = Vec::new();

    if let Some(ref raw_dir) = configured_data_base_dir {
        let norm_cfg = normalize_path_for_compare(Path::new(raw_dir)).ok();
        let norm_default_home = home_override
            .map(Path::to_path_buf)
            .or_else(dirs::home_dir)
            .and_then(|h| normalize_path_for_compare(&h).ok());
        let norm_default_v2 = main_dir
            .as_deref()
            .and_then(|d| normalize_path_for_compare(d).ok());

        let points_to_default = match norm_cfg.as_deref() {
            Some(c) => {
                norm_default_home
                    .as_deref()
                    .is_some_and(|h| is_same_path(c, h))
                    || norm_default_v2
                        .as_deref()
                        .is_some_and(|v2| is_same_path(c, v2))
            }
            None => false,
        };

        // 检查是否指向任意已登记的 ZCode 实例（#2、#3 及更多实例）
        if let Some(ref c) = norm_cfg {
            for inst in &zcode_instances {
                let inst_root = Path::new(&inst.root_dir);
                let inst_db = inst_root.join("data-base");
                let hit_root = normalize_path_for_compare(inst_root)
                    .ok()
                    .is_some_and(|r| is_same_or_nested(c, &r));
                let hit_db = normalize_path_for_compare(&inst_db)
                    .ok()
                    .is_some_and(|d| is_same_or_nested(c, &d));
                if hit_root || hit_db {
                    conflicting_instances.push(format!(
                        "#{} ({})",
                        inst.display_index, inst.instance_id
                    ));
                }
            }
        }

        // 只要存在非默认 dataBaseDir 重定向（或明确命中隔离实例），即存在跨号串号风险
        if !points_to_default || !conflicting_instances.is_empty() {
            redirect_conflict = true;
            let detail = if conflicting_instances.is_empty() {
                format!("主配置 dataBaseDir 已重定向至: {}", raw_dir)
            } else {
                format!(
                    "主配置 dataBaseDir={} 与隔离实例 {} 重叠",
                    raw_dir,
                    conflicting_instances.join(", ")
                )
            };
            issues.push(HealthIssue::new(
                "ZCODE_DATABASEDIR_REDIRECT_CONFLICT",
                IssueSeverity::Error,
                "检测到 ZCode 主配置 setting.json 存在 dataBaseDir 重定向冲突，多开可能串号；已阻止冲突启动，请通过独立修复流程预演并清理",
                Some(detail),
            ));
        }
    }

    ZcodeAuditReport {
        setting_path: setting_path_str,
        setting_exists: true,
        setting_valid_json: true,
        parse_error: None,
        configured_data_base_dir,
        redirect_conflict,
        conflicting_instances,
        env_checks,
        zcode_running,
        issues,
    }
}

/// 独立修复预演（Dry-Run，零写入），登记一次性 `repair_plan_id`。
pub(crate) fn preview_repair(
    registry: &mut ZcodeRepairRegistry,
    home_override: Option<&Path>,
    zcode_running: bool,
) -> Result<ZcodeRepairPreview, AppError> {
    let main_dir = resolve_zcode_main_dir(home_override)
        .ok_or_else(|| AppError::Config("无法解析 ZCode 主配置目录".into()))?;
    let setting_path = main_dir.join("setting.json");
    let setting_path_str = setting_path.to_string_lossy().into_owned();
    let new_effective_dir = main_dir.to_string_lossy().into_owned();

    let mut blocking_reasons: Vec<String> = Vec::new();
    if zcode_running {
        blocking_reasons.push("检测到 ZCode 进程正在运行，请先完全退出 ZCode 后再执行修复".into());
    }

    if !setting_path.exists() {
        return Err(AppError::Config(format!(
            "未找到 ZCode 主配置文件: {}",
            setting_path.display()
        )));
    }
    if fs::symlink_metadata(&setting_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(AppError::Security(
            "ZCode 主配置 setting.json 为符号链接，无法确认归属，已拒绝修复".into(),
        ));
    }

    let bytes = fs::read(&setting_path)?;
    let original_sha256 = sha256_hex(&bytes);
    let clean_bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);

    let parsed: Value = serde_json::from_slice(clean_bytes).map_err(|e| {
        AppError::Config(format!(
            "ZCode 主配置 setting.json 已损坏（JSON 解析失败: {}），拒绝自动改写",
            e
        ))
    })?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| AppError::Config("ZCode setting.json 根节点不是 JSON 对象".into()))?;

    let old_data_base_dir = obj
        .get("dataBaseDir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if old_data_base_dir.is_none() {
        blocking_reasons.push("主配置 setting.json 中不存在需要清理的 dataBaseDir 重定向".into());
    }

    let can_apply = blocking_reasons.is_empty();
    let now = now_unix_ms();
    let expires_at_ms = now.saturating_add(REPAIR_PLAN_TTL_MS);
    let repair_plan_id = uuid::Uuid::new_v4().to_string();

    let diff_summary = match &old_data_base_dir {
        Some(old) => format!(
            "- \"dataBaseDir\": \"{}\"\n+ (移除 dataBaseDir 键，保留其余 {} 个配置项，主号回落至默认 {})",
            old,
            obj.len().saturating_sub(1),
            new_effective_dir
        ),
        None => "无变更".to_string(),
    };

    let history_impact = match &old_data_base_dir {
        Some(old) => format!(
            "修复仅移除主配置 setting.json 中的 dataBaseDir 字段（不删除旧目录 {} 中的任何历史对话与凭据数据）。修复前会自动备份原 setting.json，可随时一键还原。",
            old
        ),
        None => "无需要变更的配置项。".to_string(),
    };

    registry.insert(StoredRepairPlan {
        repair_plan_id: repair_plan_id.clone(),
        setting_path,
        original_sha256: original_sha256.clone(),
        old_data_base_dir: old_data_base_dir.clone(),
        expires_at_ms,
        consumed: false,
    });

    Ok(ZcodeRepairPreview {
        repair_plan_id,
        expires_at_ms,
        setting_path: setting_path_str,
        original_sha256,
        old_data_base_dir,
        new_effective_dir,
        history_impact,
        zcode_running,
        can_apply,
        blocking_reasons,
        diff_summary,
    })
}

/// 执行已预演的 ZCode 独立修复计划：
/// 核对进程退出 -> 重读文件与归属/SHA-256 校验 -> 原子备份 -> 最小变更移除 `dataBaseDir` -> 读回 JSON 复查 -> 失败自动回滚备份！
pub(crate) fn apply_repair(
    registry: &mut ZcodeRepairRegistry,
    repair_plan_id: &str,
    data_dir: &Path,
    zcode_running: bool,
    inject_verify_failure_for_test: bool,
) -> Result<ZcodeRepairApplyResult, AppError> {
    let now = now_unix_ms();
    let plan = {
        let Some(stored) = registry.get_mut(repair_plan_id.trim()) else {
            return Err(AppError::State(
                "修复计划不存在或已失效，请重新运行修复预演".into(),
            ));
        };
        if stored.consumed {
            return Err(AppError::State("该修复计划已被消费，禁止重放".into()));
        }
        if now > stored.expires_at_ms {
            stored.consumed = true;
            return Err(AppError::State("该修复计划已过期，请重新运行修复预演".into()));
        }
        if zcode_running {
            return Err(AppError::State(
                "检测到 ZCode 进程仍在运行，已中止修复；请完全退出 ZCode 后重试".into(),
            ));
        }
        if stored.old_data_base_dir.is_none() {
            return Err(AppError::State("当前修复计划没有可移除的 dataBaseDir".into()));
        }
        stored.clone()
    };

    // 1. 重读原文件并核验归属与 SHA-256（拒绝符号链接或已被外部修改的文件）
    if !plan.setting_path.is_file() {
        return Err(AppError::Config("ZCode 主配置 setting.json 已不存在".into()));
    }
    if fs::symlink_metadata(&plan.setting_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(AppError::Security(
            "ZCode setting.json 为符号链接，无法确认归属，拒绝写入".into(),
        ));
    }

    let current_bytes = fs::read(&plan.setting_path)?;
    let current_sha = sha256_hex(&current_bytes);
    if current_sha != plan.original_sha256 {
        return Err(AppError::State(
            "setting.json 在预演后已被外部修改（SHA-256 不一致），已中止写入；请重新预演".into(),
        ));
    }

    let has_bom = current_bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let clean_bytes = current_bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(&current_bytes);
    let mut parsed: Value = serde_json::from_slice(clean_bytes).map_err(|e| {
        AppError::Config(format!("重读 setting.json 解析失败，已中止修复: {}", e))
    })?;
    let obj = parsed
        .as_object_mut()
        .ok_or_else(|| AppError::Config("setting.json 根节点不是 JSON 对象".into()))?;
    if obj.remove("dataBaseDir").is_none() {
        return Err(AppError::State("setting.json 中已不存在 dataBaseDir".into()));
    }

    // 2. 原子写入备份（备份失败绝不改原文件）
    let backups_dir = data_dir.join(ZCODE_BACKUPS_DIR_NAME);
    fs::create_dir_all(&backups_dir)?;
    let short_uid = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let backup_id = format!("zcode-{}-{}", now, short_uid);
    let backup_file = backups_dir.join(format!("{}.json", backup_id));
    let meta_file = backups_dir.join(format!("{}.meta.json", backup_id));

    atomic_write_bytes(&backup_file, &current_bytes)?;
    let meta = ZcodeBackupMeta {
        backup_id: backup_id.clone(),
        setting_path: plan.setting_path.to_string_lossy().into_owned(),
        original_sha256: current_sha.clone(),
        old_data_base_dir: plan.old_data_base_dir.clone(),
        created_at_ms: now,
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta)?;
    atomic_write_bytes(&meta_file, &meta_bytes)?;

    // 3. 最小变更并原子写回 setting.json
    let mut new_bytes = Vec::new();
    if has_bom {
        new_bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    let rendered = serde_json::to_vec_pretty(&parsed)?;
    new_bytes.extend_from_slice(&rendered);
    if current_bytes.ends_with(b"\n") {
        new_bytes.push(b'\n');
    }

    if let Err(write_err) = atomic_write_bytes(&plan.setting_path, &new_bytes) {
        let _ = atomic_write_bytes(&plan.setting_path, &current_bytes);
        return Err(AppError::Io(format!(
            "写入修复后的 setting.json 失败并已尝试回滚: {}",
            write_err
        )));
    }

    // 4. 写后读回 JSON 复查；任一步失败立即自动回滚备份
    let verify_ok = if inject_verify_failure_for_test {
        Err(AppError::State("模拟写后复查失败，触发自动回滚".into()))
    } else {
        verify_written_setting(&plan.setting_path)
    };

    if let Err(verify_err) = verify_ok {
        atomic_write_bytes(&plan.setting_path, &current_bytes)?;
        let after_rollback_bytes = fs::read(&plan.setting_path)?;
        let after_rollback_sha = sha256_hex(&after_rollback_bytes);
        if let Some(stored) = registry.get_mut(&plan.repair_plan_id) {
            stored.consumed = true;
        }
        return Ok(ZcodeRepairApplyResult {
            applied: false,
            backup_id,
            backup_path: backup_file.to_string_lossy().into_owned(),
            setting_path: plan.setting_path.to_string_lossy().into_owned(),
            before_sha256: current_sha,
            after_sha256: after_rollback_sha,
            rolled_back: true,
            message: format!("写后复查未通过（{}），已自动回滚至原配置备份", verify_err),
        });
    }

    let after_bytes = fs::read(&plan.setting_path)?;
    let after_sha = sha256_hex(&after_bytes);
    if let Some(stored) = registry.get_mut(&plan.repair_plan_id) {
        stored.consumed = true;
    }

    Ok(ZcodeRepairApplyResult {
        applied: true,
        backup_id,
        backup_path: backup_file.to_string_lossy().into_owned(),
        setting_path: plan.setting_path.to_string_lossy().into_owned(),
        before_sha256: current_sha,
        after_sha256: after_sha,
        rolled_back: false,
        message: "已移除 ZCode 主配置中的冲突 dataBaseDir 并通过写后复查，原配置已备份".into(),
    })
}

fn verify_written_setting(setting_path: &Path) -> Result<(), AppError> {
    let bytes = fs::read(setting_path)?;
    let clean = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let parsed: Value = serde_json::from_slice(clean)
        .map_err(|e| AppError::Config(format!("写后 JSON 校验失败: {}", e)))?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| AppError::Config("写后根节点非 JSON 对象".into()))?;
    if obj.contains_key("dataBaseDir") {
        return Err(AppError::State("写后复查仍检测到 dataBaseDir".into()));
    }
    Ok(())
}

/// 根据 `backup_id` 完整还原 ZCode 主配置备份并校验 JSON 与 SHA-256。
pub fn restore_repair(
    backup_id: &str,
    data_dir: &Path,
    zcode_running: bool,
) -> Result<ZcodeRepairRestoreResult, AppError> {
    if zcode_running {
        return Err(AppError::State(
            "检测到 ZCode 进程正在运行，请先完全退出 ZCode 后再执行还原".into(),
        ));
    }
    let clean_id = sanitize_id_for_filename(backup_id)?;
    let backups_dir = data_dir.join(ZCODE_BACKUPS_DIR_NAME);
    let backup_file = backups_dir.join(format!("{}.json", clean_id));
    let meta_file = backups_dir.join(format!("{}.meta.json", clean_id));

    if !backup_file.is_file() || !meta_file.is_file() {
        return Err(AppError::Config(format!("未找到指定的 ZCode 备份: {}", clean_id)));
    }

    let meta_bytes = fs::read(&meta_file)?;
    let meta: ZcodeBackupMeta = serde_json::from_slice(&meta_bytes)
        .map_err(|e| AppError::Config(format!("备份元数据损坏: {}", e)))?;
    let backup_bytes = fs::read(&backup_file)?;
    let backup_sha = sha256_hex(&backup_bytes);
    if backup_sha != meta.original_sha256 {
        return Err(AppError::Security(
            "备份文件 SHA-256 与元数据不匹配，拒绝还原".into(),
        ));
    }

    // 校验备份本身为合法 JSON
    let clean_backup = backup_bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(&backup_bytes);
    let _: Value = serde_json::from_slice(clean_backup)
        .map_err(|e| AppError::Config(format!("备份文件 JSON 校验失败，拒绝还原: {}", e)))?;

    let setting_path = PathBuf::from(&meta.setting_path);
    if setting_path.exists()
        && fs::symlink_metadata(&setting_path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
    {
        return Err(AppError::Security(
            "目标 setting.json 为符号链接，拒绝还原写入".into(),
        ));
    }

    atomic_write_bytes(&setting_path, &backup_bytes)?;
    let verify_bytes = fs::read(&setting_path)?;
    let restored_sha = sha256_hex(&verify_bytes);
    if restored_sha != meta.original_sha256 {
        return Err(AppError::Io("还原后读回 SHA-256 校验不一致".into()));
    }

    Ok(ZcodeRepairRestoreResult {
        restored: true,
        backup_id: clean_id,
        setting_path: meta.setting_path,
        restored_sha256: restored_sha,
        message: "已成功从备份还原 ZCode 主配置 setting.json 并通过校验".into(),
    })
}

/// 只读列出 `<data_dir>/zcode_backups/` 下可用的 ZCode 主配置备份列表（按时间倒序）。
pub fn list_zcode_backups(data_dir: &Path) -> Vec<ZcodeBackupSummary> {
    let backups_dir = data_dir.join(ZCODE_BACKUPS_DIR_NAME);
    let Ok(entries) = fs::read_dir(&backups_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".meta.json") {
            continue;
        }
        let Ok(bytes) = fs::read(&p) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<ZcodeBackupMeta>(&bytes) else {
            continue;
        };
        let backup_file = backups_dir.join(format!("{}.json", meta.backup_id));
        if !backup_file.is_file() {
            continue;
        }
        items.push(ZcodeBackupSummary {
            backup_id: meta.backup_id,
            created_at_ms: meta.created_at_ms,
            path: backup_file.to_string_lossy().into_owned(),
        });
    }
    items.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    items
}
