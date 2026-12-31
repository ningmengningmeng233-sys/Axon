//! 通用 AI 客户端多开管理器（P1-04~07 / P2-02~03）。
//!
//! 对外暴露线程安全的 [`MultiInstanceManager`] 与极速 CLI 分流入口 [`try_handle_cli_launch`]，
//! 完整实现 16 款客户端适配器、生命周期 CRUD、安全回收站、原生快捷方式、ZCode 独立体检与修复流，
//! 以及面向规则中心的只读实例规则解析接口和 `MainOrDash` 非敏感摘要投影。

pub mod adapters;
pub mod lifecycle;
pub mod shortcut;
pub mod store;
pub mod types;
pub mod zcode;

#[cfg(test)]
mod tests;

pub use types::*;

use self::adapters::{
    build_catalog, build_launch_plan, collect_adapter_preflight_issues, detect_binary,
    detect_install_mode, find_spec, has_vscode_portable_trap, planned_isolation_dirs,
    resolve_rules_target_for_record, validate_binary_for_adapter, validate_custom_args,
    validate_custom_env, verify_actual_landing, AdapterKind,
};
use self::lifecycle::{
    adapter_display_name, parse_cli_launch_args, probe_instance_runtime, spawn_detached_launch,
    zcode_process_names, ProcessProbe, SystemProcessProbe,
};
use self::shortcut::{
    create_shortcut, default_shortcut_path, inspect_shortcut, remove_shortcut_file,
};
use self::store::{
    binary_identity_matches, compute_binary_identity, ensure_safe_to_trash_root, load_store,
    normalize_path_for_compare, save_store, validate_instance_root, verify_owner_marker,
    write_owner_marker, InstanceLaunchLock,
};
use self::zcode::{audit_zcode, ZcodeRepairRegistry};
use crate::config::paths::AppDataPaths;
use crate::infra::time::now_unix_ms;
use crate::AppError;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 线程安全的多开管理器主门面（由 Tauri `AppRuntimeState` 或 `--launch-instance` 极速入口持有）。
pub struct MultiInstanceManager {
    data_dir: PathBuf,
    axon_exe_override: Option<PathBuf>,
    shortcut_dir_override: Option<PathBuf>,
    zcode_home_override: Option<PathBuf>,
    probe: Arc<dyn ProcessProbe>,
    repair_registry: Mutex<ZcodeRepairRegistry>,
    op_lock: Mutex<()>,
}

impl MultiInstanceManager {
    /// 使用共享数据根目录创建多开管理器（GUI 与 `--launch-instance` 共用同一 `data_dir`）。
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            axon_exe_override: None,
            shortcut_dir_override: None,
            zcode_home_override: None,
            probe: Arc::new(SystemProcessProbe),
            repair_registry: Mutex::new(ZcodeRepairRegistry::default()),
            op_lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_overrides(
        data_dir: PathBuf,
        axon_exe_override: Option<PathBuf>,
        shortcut_dir_override: Option<PathBuf>,
        zcode_home_override: Option<PathBuf>,
        probe: Arc<dyn ProcessProbe>,
    ) -> Self {
        Self {
            data_dir,
            axon_exe_override,
            shortcut_dir_override,
            zcode_home_override,
            probe,
            repair_registry: Mutex::new(ZcodeRepairRegistry::default()),
            op_lock: Mutex::new(()),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn current_axon_exe(&self) -> Result<PathBuf, AppError> {
        if let Some(ref p) = self.axon_exe_override {
            return Ok(p.clone());
        }
        std::env::current_exe()
            .map_err(|e| AppError::Platform(format!("无法获取当前智枢可执行路径: {}", e)))
    }

    fn is_zcode_running(&self) -> bool {
        self.probe.is_process_name_running(zcode_process_names())
    }

    /// 1) `multi_instance_catalog`：返回全部 16 款适配器及其本机探测与能力矩阵。
    pub fn catalog(&self) -> Vec<AdapterCatalogItem> {
        build_catalog()
    }

    /// 2) `multi_instance_list_summary`（`MainOrDash` 裁决 5）：
    /// 仅返回非敏感 5 字段 `{ instance_id, adapter_id, display_index, status, rules_capable }`。
    pub fn list_summary(&self) -> Result<Vec<InstanceSummaryItem>, AppError> {
        let store = load_store(&self.data_dir)?;
        let mut out = Vec::with_capacity(store.instances.len());
        for inst in &store.instances {
            let (status, _, _) = probe_instance_runtime(inst, self.probe.as_ref());
            let rules_capable = find_spec(&inst.adapter_id)
                .and_then(|s| s.rules_rel)
                .is_some();
            out.push(InstanceSummaryItem {
                instance_id: inst.instance_id.clone(),
                adapter_id: inst.adapter_id.clone(),
                display_index: inst.display_index,
                status,
                rules_capable,
            });
        }
        Ok(out)
    }

    /// 规则中心联动只读接口：根据 `instance_id` 后端重新解析该实例专属规则文件路径与归属。
    pub fn resolve_instance_rule_target(
        &self,
        instance_id: &str,
    ) -> Result<Option<InstanceRuleTarget>, AppError> {
        let store = load_store(&self.data_dir)?;
        let Some(inst) = store
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id.trim())
        else {
            return Ok(None);
        };
        let Some(spec) = find_spec(&inst.adapter_id) else {
            return Ok(None);
        };
        Ok(resolve_rules_target_for_record(spec, inst))
    }

    /// 规则中心联动只读接口：列出全部支持专属规则的已登记实例目标。
    pub fn list_instance_rule_targets(&self) -> Result<Vec<InstanceRuleTarget>, AppError> {
        let store = load_store(&self.data_dir)?;
        let mut targets = Vec::new();
        for inst in &store.instances {
            if let Some(spec) = find_spec(&inst.adapter_id) {
                if let Some(t) = resolve_rules_target_for_record(spec, inst) {
                    targets.push(t);
                }
            }
        }
        Ok(targets)
    }

    /// 3) `multi_instance_list`：返回全部已登记实例及其只读健康体检。
    pub fn list(&self) -> Result<Vec<InstanceViewItem>, AppError> {
        let store = load_store(&self.data_dir)?;
        let axon_exe = self.current_axon_exe().unwrap_or_else(|_| PathBuf::from("Axon.exe"));
        let known_ids: Vec<String> = store
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect();
        let mut items = Vec::with_capacity(store.instances.len());
        for inst in &store.instances {
            let spec = find_spec(&inst.adapter_id);
            let health = self.build_instance_health(inst, &store.instances, &known_ids, &axon_exe);
            items.push(InstanceViewItem {
                record: inst.clone(),
                adapter_tier: spec
                    .map(|s| s.tier)
                    .unwrap_or(AdapterTier::Tier4CustomTemplate),
                rules_capable: spec.and_then(|s| s.rules_rel).is_some(),
                health,
            });
        }
        Ok(items)
    }

    /// 4) `multi_instance_preflight`：严格只读预检（零写入），校验路径碰撞、白名单、VS Code 便携陷阱与 ZCode 主配置冲突。
    pub fn preflight(&self, req: PreflightRequest) -> Result<PreflightReport, AppError> {
        let spec = find_spec(&req.adapter_id)
            .ok_or_else(|| AppError::Config(format!("未知适配器: {}", req.adapter_id)))?;
        let store = load_store(&self.data_dir)?;
        let axon_exe = self.current_axon_exe().ok();

        let mut issues: Vec<HealthIssue> = Vec::new();
        let trimmed_name = req.name.trim();
        if trimmed_name.is_empty() || trimmed_name.chars().count() > 80 {
            issues.push(HealthIssue::new(
                "INVALID_INSTANCE_NAME",
                IssueSeverity::Error,
                "实例名称不能为空且长度不得超过 80 字符",
                None,
            ));
        }

        // 校验自定义参数与环境变量白名单/黑名单
        if let Err(e) = validate_custom_args(spec, &req.custom_args) {
            issues.push(HealthIssue::new(
                "CUSTOM_ARGS_REJECTED",
                IssueSeverity::Error,
                e.to_string(),
                None,
            ));
        }
        if let Err(e) = validate_custom_env(spec, &req.custom_env) {
            issues.push(HealthIssue::new(
                "CUSTOM_ENV_REJECTED",
                IssueSeverity::Error,
                e.to_string(),
                None,
            ));
        }

        // 解析目标程序路径
        let resolved_bin: Option<PathBuf> = req
            .binary_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| detect_binary(spec));

        let install_mode = detect_install_mode(spec, resolved_bin.as_deref());
        if let Some(ref bin) = resolved_bin {
            if let Err(e) = validate_binary_for_adapter(spec, bin) {
                issues.push(HealthIssue::new(
                    "BINARY_REJECTED",
                    IssueSeverity::Error,
                    e.to_string(),
                    Some(bin.to_string_lossy().into_owned()),
                ));
            } else if !bin.exists() {
                issues.push(HealthIssue::new(
                    "BINARY_NOT_FOUND",
                    IssueSeverity::Error,
                    format!("目标程序不存在: {}", bin.display()),
                    None,
                ));
            } else {
                issues.extend(collect_adapter_preflight_issues(spec, bin));
            }
        } else {
            issues.push(HealthIssue::new(
                "BINARY_MISSING",
                IssueSeverity::Error,
                format!("未检测到 {} 安装路径，请手动指定目标程序", spec.display_name),
                None,
            ));
        }

        // 严格校验隔离根目录碰撞与受保护路径
        let candidate_root = Path::new(req.root_dir.trim());
        let validated_root = validate_instance_root(
            candidate_root,
            &self.data_dir,
            axon_exe.as_deref(),
            resolved_bin.as_deref(),
            &store.instances,
            None,
        );
        let root_for_plan = match validated_root {
            Ok(norm) => norm,
            Err(e) => {
                issues.push(HealthIssue::new(
                    "ROOT_DIR_INVALID",
                    IssueSeverity::Error,
                    e.to_string(),
                    Some(req.root_dir.clone()),
                ));
                candidate_root.to_path_buf()
            }
        };

        let planned_dirs: Vec<String> = planned_isolation_dirs(spec, &root_for_plan)
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        // 构造临时预演记录计算计划参数和环境变量键
        let preview_record = InstanceRecord {
            instance_id: "00000000-0000-4000-8000-000000000000".to_string(),
            adapter_id: spec.id.to_string(),
            display_index: store.next_display_index,
            name: trimmed_name.to_string(),
            root_dir: root_for_plan.to_string_lossy().into_owned(),
            binary_path: resolved_bin
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            binary_identity: None,
            custom_args: req.custom_args.clone(),
            custom_env: req.custom_env.clone(),
            shortcut_path: None,
            last_pid: None,
            last_launched_at_ms: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };

        let (planned_args, planned_env_keys) =
            match build_launch_plan(spec, &preview_record, None) {
                Ok(plan) => (plan.args, plan.envs.keys().cloned().collect()),
                Err(_) => (Vec::new(), Vec::new()),
            };

        // ZCode 专项只读体检（零写入，不在此处修复！）
        let mut requires_zcode_repair = false;
        let zcode_audit = if spec.kind == AdapterKind::Zcode {
            let report = audit_zcode(
                self.zcode_home_override.as_deref(),
                &store.instances,
                Some(&preview_record),
                self.is_zcode_running(),
            );
            if report.redirect_conflict {
                requires_zcode_repair = true;
            }
            for zi in &report.issues {
                // 预检展示 ZCode 风险告警，允许用户先了解后再单独走修复流
                issues.push(zi.clone());
            }
            Some(report)
        } else {
            None
        };

        let has_blocking_error = issues.iter().any(|i| {
            i.severity == IssueSeverity::Error
                && i.code != "ZCODE_DATABASEDIR_REDIRECT_CONFLICT"
        });

        Ok(PreflightReport {
            ok: !has_blocking_error,
            adapter_id: spec.id.to_string(),
            install_mode,
            resolved_binary_path: resolved_bin.map(|p| p.to_string_lossy().into_owned()),
            planned_dirs,
            planned_args,
            planned_env_keys,
            issues,
            requires_zcode_repair,
            zcode_audit,
        })
    }

    /// 5) `multi_instance_create`：创建隔离目录、归属标记、UUID 实例登记与可选快捷方式（绝不改 ZCode 主配置）。
    pub fn create(&self, req: CreateInstanceRequest) -> Result<InstanceViewItem, AppError> {
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| AppError::State("多开管理器内部锁异常".into()))?;

        let spec = find_spec(&req.adapter_id)
            .ok_or_else(|| AppError::Config(format!("未知适配器: {}", req.adapter_id)))?;
        let trimmed_name = req.name.trim();
        if trimmed_name.is_empty() || trimmed_name.chars().count() > 80 {
            return Err(AppError::Config("实例名称不能为空且长度不得超过 80 字符".into()));
        }

        validate_custom_args(spec, &req.custom_args)?;
        validate_custom_env(spec, &req.custom_env)?;

        let mut store = load_store(&self.data_dir)?;
        let axon_exe = self.current_axon_exe()?;

        let resolved_bin = req
            .binary_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| detect_binary(spec))
            .ok_or_else(|| {
                AppError::Config(format!("未找到 {} 程序路径，请手动指定", spec.display_name))
            })?;

        validate_binary_for_adapter(spec, &resolved_bin)?;
        if !resolved_bin.exists() {
            return Err(AppError::Config(format!(
                "目标程序不存在: {}",
                resolved_bin.display()
            )));
        }
        if has_vscode_portable_trap(spec.id, &resolved_bin) {
            return Err(AppError::Config(
                "检测到 VS Code 安装目录存在同级 data/ 便携目录，会覆盖 --user-data-dir 参数导致串号，已阻止创建"
                    .into(),
            ));
        }

        let norm_root = validate_instance_root(
            Path::new(req.root_dir.trim()),
            &self.data_dir,
            Some(&axon_exe),
            Some(&resolved_bin),
            &store.instances,
            None,
        )?;

        let binary_identity = compute_binary_identity(&resolved_bin)?;
        let now = now_unix_ms();
        let instance_id = uuid::Uuid::new_v4().to_string();
        let display_index = store.next_display_index;
        store.next_display_index = store.next_display_index.saturating_add(1);

        // 仅创建干净隔离目录结构与受管归属标记，严禁复制主号凭据/令牌/登录数据库
        for dir in planned_isolation_dirs(spec, &norm_root) {
            fs::create_dir_all(&dir)?;
        }
        write_owner_marker(&norm_root, &instance_id, spec.id, now)?;

        let shortcut_path = if req.create_shortcut {
            let sc_path = default_shortcut_path(
                spec.display_name,
                trimmed_name,
                display_index,
                self.shortcut_dir_override.as_deref(),
            )?;
            let desc = format!("{} - {} (#{})", spec.display_name, trimmed_name, display_index);
            create_shortcut(&sc_path, &axon_exe, &instance_id, &resolved_bin, &desc)?;
            Some(sc_path.to_string_lossy().into_owned())
        } else {
            None
        };

        let record = InstanceRecord {
            instance_id: instance_id.clone(),
            adapter_id: spec.id.to_string(),
            display_index,
            name: trimmed_name.to_string(),
            root_dir: norm_root.to_string_lossy().into_owned(),
            binary_path: binary_identity.path.clone(),
            binary_identity: Some(binary_identity),
            custom_args: req.custom_args,
            custom_env: req.custom_env,
            shortcut_path,
            last_pid: None,
            last_launched_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        store.instances.push(record.clone());
        save_store(&self.data_dir, &store)?;

        let known_ids: Vec<String> = store
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect();
        let health = self.build_instance_health(&record, &store.instances, &known_ids, &axon_exe);

        Ok(InstanceViewItem {
            record,
            adapter_tier: spec.tier,
            rules_capable: spec.rules_rel.is_some(),
            health,
        })
    }

    /// 6) `multi_instance_update`：重命名 / 重定位程序路径（重绑二进制指纹）/ 重定位根目录。
    pub fn update(&self, req: UpdateInstanceRequest) -> Result<InstanceViewItem, AppError> {
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| AppError::State("多开管理器内部锁异常".into()))?;

        let mut store = load_store(&self.data_dir)?;
        let axon_exe = self.current_axon_exe()?;
        let idx = store
            .instances
            .iter()
            .position(|i| i.instance_id == req.instance_id.trim())
            .ok_or_else(|| AppError::Config(format!("未找到实例: {}", req.instance_id)))?;

        let adapter_id = store.instances[idx].adapter_id.clone();
        let spec = find_spec(&adapter_id)
            .ok_or_else(|| AppError::Config(format!("未知适配器: {}", adapter_id)))?;
        let now = now_unix_ms();

        match req.action {
            UpdateInstanceAction::Rename => {
                let new_name = req
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("新名称不能为空".into()))?;
                if new_name.chars().count() > 80 {
                    return Err(AppError::Config("实例名称长度不得超过 80 字符".into()));
                }
                store.instances[idx].name = new_name.to_string();
                store.instances[idx].updated_at_ms = now;
            }
            UpdateInstanceAction::RelocateBinary => {
                let raw_bin = req
                    .binary_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("必须提供新的目标程序路径".into()))?;
                let new_bin = PathBuf::from(raw_bin);
                validate_binary_for_adapter(spec, &new_bin)?;
                if !new_bin.exists() {
                    return Err(AppError::Config(format!(
                        "新的目标程序不存在: {}",
                        new_bin.display()
                    )));
                }
                if has_vscode_portable_trap(spec.id, &new_bin) {
                    return Err(AppError::Config(
                        "目标 VS Code 目录存在 data/ 便携陷阱，拒绝重定位".into(),
                    ));
                }
                // 确保现有实例根目录不与新目标程序安装目录碰撞
                let existing_root = PathBuf::from(&store.instances[idx].root_dir);
                let _ = validate_instance_root(
                    &existing_root,
                    &self.data_dir,
                    Some(&axon_exe),
                    Some(&new_bin),
                    &store.instances,
                    Some(&req.instance_id),
                )?;
                let identity = compute_binary_identity(&new_bin)?;
                store.instances[idx].binary_path = identity.path.clone();
                store.instances[idx].binary_identity = Some(identity);
                store.instances[idx].updated_at_ms = now;
            }
            UpdateInstanceAction::RelocateRoot => {
                let raw_root = req
                    .root_dir
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("必须提供新的隔离根目录".into()))?;
                let current_bin = PathBuf::from(&store.instances[idx].binary_path);
                let norm_root = validate_instance_root(
                    Path::new(raw_root),
                    &self.data_dir,
                    Some(&axon_exe),
                    Some(&current_bin),
                    &store.instances,
                    Some(&req.instance_id),
                )?;
                for dir in planned_isolation_dirs(spec, &norm_root) {
                    fs::create_dir_all(&dir)?;
                }
                let inst_id = store.instances[idx].instance_id.clone();
                let created_at = store.instances[idx].created_at_ms;
                write_owner_marker(&norm_root, &inst_id, spec.id, created_at)?;
                store.instances[idx].root_dir = norm_root.to_string_lossy().into_owned();
                store.instances[idx].updated_at_ms = now;
            }
        }

        let updated = store.instances[idx].clone();
        save_store(&self.data_dir, &store)?;

        let known_ids: Vec<String> = store
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect();
        let health = self.build_instance_health(&updated, &store.instances, &known_ids, &axon_exe);

        Ok(InstanceViewItem {
            record: updated,
            adapter_tier: spec.tier,
            rules_capable: spec.rules_rel.is_some(),
            health,
        })
    }

    /// 7) `multi_instance_launch`：跨进程按 ID 锁 -> 重核身份/便携陷阱/ZCode 防串号 -> 分离启动。
    pub fn launch(&self, req: LaunchInstanceRequest) -> Result<LaunchInstanceResult, AppError> {
        let inst_id = req.instance_id.trim();
        if uuid::Uuid::parse_str(inst_id).is_err() {
            return Err(AppError::Config(format!("无效的实例 UUID: {}", inst_id)));
        }

        // 跨进程按实例 ID 抢锁，防止桌面快捷方式重复双击或 GUI 并发竞争启动
        let probe = Arc::clone(&self.probe);
        let _launch_lock =
            InstanceLaunchLock::acquire(&self.data_dir, inst_id, move |pid| probe.is_pid_alive(pid))?;

        let mut store = load_store(&self.data_dir)?;
        let idx = store
            .instances
            .iter()
            .position(|i| i.instance_id == inst_id)
            .ok_or_else(|| AppError::Config(format!("未找到实例 ID: {}", inst_id)))?;

        let record = store.instances[idx].clone();
        let spec = find_spec(&record.adapter_id)
            .ok_or_else(|| AppError::Config(format!("未知适配器: {}", record.adapter_id)))?;

        let bin_path = Path::new(&record.binary_path);
        validate_binary_for_adapter(spec, bin_path)?;
        if !bin_path.exists() {
            return Err(AppError::Config(format!(
                "目标程序不存在（可能已卸载或搬家），请先重新定位: {}",
                bin_path.display()
            )));
        }

        // 核验二进制身份指纹（升级或替换程序后必须先重新绑定）
        if let Some(ref recorded_id) = record.binary_identity {
            if !binary_identity_matches(recorded_id, bin_path) {
                return Err(AppError::Security(format!(
                    "检测到目标程序 {} 身份指纹已变化（可能已升级或被替换），请先执行“重新定位程序”以重新绑定后再启动",
                    bin_path.display()
                )));
            }
        }

        if has_vscode_portable_trap(spec.id, bin_path) {
            return Err(AppError::Config(
                "检测到 VS Code 存在同级 data/ 便携模式目录，已拦截启动以防串号".into(),
            ));
        }

        // ZCode 专项防串号拦截：主配置 JSON 损坏或 dataBaseDir 重定向冲突时坚决拦截启动！
        if spec.kind == AdapterKind::Zcode {
            let audit = audit_zcode(
                self.zcode_home_override.as_deref(),
                &store.instances,
                Some(&record),
                self.is_zcode_running(),
            );
            if !audit.setting_valid_json {
                return Err(AppError::Config(
                    "ZCode 主配置 setting.json 损坏或无法解析，已阻止启动以防串号".into(),
                ));
            }
            if audit.redirect_conflict {
                return Err(AppError::Config(
                    "检测到 ZCode 主配置 setting.json 的 dataBaseDir 存在重定向冲突，已阻止冲突启动；请先在 ZCode 修复向导中预演并清理".into(),
                ));
            }
        }

        let root_path = Path::new(&record.root_dir);
        for dir in planned_isolation_dirs(spec, root_path) {
            fs::create_dir_all(&dir)?;
        }

        let ws_path = req
            .workspace_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        if let Some(ref ws) = ws_path {
            let _ = normalize_path_for_compare(ws)?;
        }

        let plan = build_launch_plan(spec, &record, ws_path.as_deref())?;
        let (pid, detached, request_ms) = spawn_detached_launch(&plan)?;

        let now = now_unix_ms();
        store.instances[idx].last_pid = Some(pid);
        store.instances[idx].last_launched_at_ms = Some(now);
        store.instances[idx].updated_at_ms = now;
        save_store(&self.data_dir, &store)?;

        Ok(LaunchInstanceResult {
            instance_id: record.instance_id,
            adapter_id: record.adapter_id,
            pid,
            detached,
            request_ms,
            ownership_note:
                "已以脱离父进程方式拉起目标实例（退出智枢不终止目标）；PID 仅作存活参考，不单独等价于全部窗口归属"
                    .to_string(),
            used_args: plan.args,
            used_env_keys: plan.envs.keys().cloned().collect(),
            resolved_binary_path: plan.program.to_string_lossy().into_owned(),
        })
    }

    /// 8) `multi_instance_health_check`：严格只读体检（零写入）。
    pub fn health_check(
        &self,
        req: HealthCheckRequest,
    ) -> Result<Vec<InstanceHealthReport>, AppError> {
        let store = load_store(&self.data_dir)?;
        let axon_exe = self
            .current_axon_exe()
            .unwrap_or_else(|_| PathBuf::from("Axon.exe"));
        let known_ids: Vec<String> = store
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect();

        if let Some(ref target_id) = req.instance_id {
            let clean = target_id.trim();
            let inst = store
                .instances
                .iter()
                .find(|i| i.instance_id == clean)
                .ok_or_else(|| AppError::Config(format!("未找到实例: {}", clean)))?;
            return Ok(vec![self.build_instance_health(
                inst,
                &store.instances,
                &known_ids,
                &axon_exe,
            )]);
        }

        Ok(store
            .instances
            .iter()
            .map(|inst| self.build_instance_health(inst, &store.instances, &known_ids, &axon_exe))
            .collect())
    }

    /// 9) `multi_instance_shortcut_action`：创建 / 重建 / 只读检查 / 移除快捷方式。
    pub fn shortcut_action(
        &self,
        req: ShortcutActionRequest,
    ) -> Result<ShortcutActionResult, AppError> {
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| AppError::State("多开管理器内部锁异常".into()))?;

        let mut store = load_store(&self.data_dir)?;
        let axon_exe = self.current_axon_exe()?;
        let known_ids: Vec<String> = store
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect();
        let idx = store
            .instances
            .iter()
            .position(|i| i.instance_id == req.instance_id.trim())
            .ok_or_else(|| AppError::Config(format!("未找到实例: {}", req.instance_id)))?;

        let inst = store.instances[idx].clone();
        let display_name = adapter_display_name(&inst.adapter_id);

        match req.action {
            ShortcutActionKind::Inspect => {
                let status = inspect_shortcut(
                    inst.shortcut_path.as_deref().map(Path::new),
                    &axon_exe,
                    &inst.instance_id,
                    &known_ids,
                );
                Ok(ShortcutActionResult {
                    instance_id: inst.instance_id,
                    action: req.action,
                    status,
                    message: "已完成快捷方式只读检查".into(),
                })
            }
            ShortcutActionKind::Create | ShortcutActionKind::Rebuild => {
                let sc_path = match inst.shortcut_path.as_deref() {
                    Some(existing) if !existing.trim().is_empty() => PathBuf::from(existing),
                    _ => default_shortcut_path(
                        &display_name,
                        &inst.name,
                        inst.display_index,
                        self.shortcut_dir_override.as_deref(),
                    )?,
                };
                let desc = format!("{} - {} (#{})", display_name, inst.name, inst.display_index);
                create_shortcut(
                    &sc_path,
                    &axon_exe,
                    &inst.instance_id,
                    Path::new(&inst.binary_path),
                    &desc,
                )?;
                store.instances[idx].shortcut_path = Some(sc_path.to_string_lossy().into_owned());
                store.instances[idx].updated_at_ms = now_unix_ms();
                save_store(&self.data_dir, &store)?;

                let status = inspect_shortcut(
                    Some(&sc_path),
                    &axon_exe,
                    &inst.instance_id,
                    &known_ids,
                );
                Ok(ShortcutActionResult {
                    instance_id: inst.instance_id,
                    action: req.action,
                    status,
                    message: if req.action == ShortcutActionKind::Create {
                        "已创建桌面快捷方式".into()
                    } else {
                        "已重建快捷方式并指向当前智枢路径".into()
                    },
                })
            }
            ShortcutActionKind::Remove => {
                if let Some(ref sc) = inst.shortcut_path {
                    let _ = remove_shortcut_file(Path::new(sc))?;
                }
                store.instances[idx].shortcut_path = None;
                store.instances[idx].updated_at_ms = now_unix_ms();
                save_store(&self.data_dir, &store)?;
                let status = inspect_shortcut(None, &axon_exe, &inst.instance_id, &known_ids);
                Ok(ShortcutActionResult {
                    instance_id: inst.instance_id,
                    action: req.action,
                    status,
                    message: "已移除快捷方式（实例与数据目录均保留）".into(),
                })
            }
        }
    }

    /// 10) `multi_instance_remove`：解除关联（默认保留数据）或受控移入系统回收站。
    ///
    /// 安全铁律：仅当同时满足【归属标记 `.axon-instance-owner.json` 确认匹配】且【运行态明确为 `Stopped`】时，
    /// 才允许调用 `trash::delete`；未知运行态 (`Unknown`) 或运行中 (`Running`) 坚决拒绝移入回收站；
    /// 回收失败保留数据与记录，绝不降级为永久删除。
    pub fn remove(&self, req: RemoveInstanceRequest) -> Result<RemoveInstanceResult, AppError> {
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| AppError::State("多开管理器内部锁异常".into()))?;

        let mut store = load_store(&self.data_dir)?;
        let idx = store
            .instances
            .iter()
            .position(|i| i.instance_id == req.instance_id.trim())
            .ok_or_else(|| AppError::Config(format!("未找到实例: {}", req.instance_id)))?;
        let inst = store.instances[idx].clone();
        let root_path = Path::new(&inst.root_dir);

        let mut trashed_data_dir = false;
        if req.move_data_to_trash {
            // 1. 强校验运行态：仅明确 Stopped 允许回收，Running 与 Unknown 坚决拒绝！
            let (runtime_status, _, runtime_note) =
                probe_instance_runtime(&inst, self.probe.as_ref());
            match runtime_status {
                InstanceRuntimeStatus::Stopped => {}
                InstanceRuntimeStatus::Running => {
                    return Err(AppError::State(format!(
                        "拒绝移入回收站：实例当前仍在运行（{}），请先关闭实例",
                        runtime_note
                    )));
                }
                InstanceRuntimeStatus::Unknown => {
                    return Err(AppError::State(format!(
                        "拒绝移入回收站：实例运行状态未知（{}），未知运行态严禁回收数据目录",
                        runtime_note
                    )));
                }
            }

            // 2. 强校验受管归属标记 `.axon-instance-owner.json`
            let ownership = verify_owner_marker(root_path, &inst.instance_id, &inst.adapter_id);
            if ownership != OwnershipVerifyState::Verified {
                return Err(AppError::Security(format!(
                    "拒绝移入回收站：无法确认目录 {} 的受管归属（状态: {:?}），数据已保留",
                    root_path.display(),
                    ownership
                )));
            }

            // 3. 二次路径防线（绝不回收系统根/家目录根/符号链接/智枢数据根）
            let safe_root = ensure_safe_to_trash_root(root_path, &self.data_dir)?;

            // 4. 仅走系统回收站 `trash::delete`，失败直接报错并保留全部数据与登记
            trash::delete(&safe_root).map_err(|e| {
                AppError::Io(format!(
                    "移入系统回收站失败，数据目录与实例记录已保留: {}",
                    e
                ))
            })?;
            trashed_data_dir = true;
        }

        let mut removed_shortcut = false;
        if let Some(ref sc) = inst.shortcut_path {
            if let Ok(removed) = remove_shortcut_file(Path::new(sc)) {
                removed_shortcut = removed;
            }
        }

        store.instances.remove(idx);
        save_store(&self.data_dir, &store)?;

        let preserved_data_dir = !trashed_data_dir;
        let message = if trashed_data_dir {
            "已解除实例关联并将已确认归属的隔离数据目录安全移入系统回收站".to_string()
        } else {
            "已解除实例关联，隔离数据目录完整保留在磁盘中".to_string()
        };

        Ok(RemoveInstanceResult {
            instance_id: inst.instance_id,
            removed_record: true,
            removed_shortcut,
            trashed_data_dir,
            preserved_data_dir,
            message,
        })
    }

    /// 11) `multi_instance_zcode_repair_preview`：独立 ZCode 主配置修复预演（零写入）。
    pub fn zcode_repair_preview(
        &self,
        _req: ZcodeRepairPreviewRequest,
    ) -> Result<ZcodeRepairPreview, AppError> {
        let mut reg = self
            .repair_registry
            .lock()
            .map_err(|_| AppError::State("ZCode 修复计划表锁异常".into()))?;
        zcode::preview_repair(
            &mut reg,
            self.zcode_home_override.as_deref(),
            self.is_zcode_running(),
        )
    }

    /// 12) `multi_instance_zcode_repair_apply`：执行已预演的一次性修复计划（带备份与失败回滚）。
    pub fn zcode_repair_apply(
        &self,
        req: ZcodeRepairApplyRequest,
    ) -> Result<ZcodeRepairApplyResult, AppError> {
        let mut reg = self
            .repair_registry
            .lock()
            .map_err(|_| AppError::State("ZCode 修复计划表锁异常".into()))?;
        zcode::apply_repair(
            &mut reg,
            &req.repair_plan_id,
            &self.data_dir,
            self.is_zcode_running(),
            false,
        )
    }

    #[cfg(test)]
    pub(crate) fn zcode_repair_apply_with_injected_verify_failure(
        &self,
        repair_plan_id: &str,
    ) -> Result<ZcodeRepairApplyResult, AppError> {
        let mut reg = self
            .repair_registry
            .lock()
            .map_err(|_| AppError::State("ZCode 修复计划表锁异常".into()))?;
        zcode::apply_repair(
            &mut reg,
            repair_plan_id,
            &self.data_dir,
            self.is_zcode_running(),
            true,
        )
    }

    /// 13) `multi_instance_zcode_repair_restore`：从备份还原 ZCode 主配置并校验 JSON 与 SHA-256。
    pub fn zcode_repair_restore(
        &self,
        req: ZcodeRepairRestoreRequest,
    ) -> Result<ZcodeRepairRestoreResult, AppError> {
        zcode::restore_repair(&req.backup_id, &self.data_dir, self.is_zcode_running())
    }

    /// 只读列出可用 ZCode 主配置备份列表（供 `task-5` 填充 `ZcodeRepairPreviewDto.available_backups`）。
    pub fn list_zcode_backups(&self) -> Vec<ZcodeBackupSummary> {
        zcode::list_zcode_backups(&self.data_dir)
    }

    /// 独立执行一次 ZCode 主配置只读体检（零写入，供 `task-5` 填充 `zcode_main_issues`）。
    pub fn audit_zcode_main(&self) -> Result<ZcodeAuditReport, AppError> {
        let store = load_store(&self.data_dir)?;
        Ok(audit_zcode(
            self.zcode_home_override.as_deref(),
            &store.instances,
            None,
            self.is_zcode_running(),
        ))
    }

    /// 组装单个实例的只读健康体检报告（保证零写入）。
    fn build_instance_health(
        &self,
        inst: &InstanceRecord,
        all_instances: &[InstanceRecord],
        known_ids: &[String],
        axon_exe: &Path,
    ) -> InstanceHealthReport {
        let mut issues: Vec<HealthIssue> = Vec::new();
        let (runtime_status, pid_verified, pid_attribution_note) =
            probe_instance_runtime(inst, self.probe.as_ref());

        let root_path = Path::new(&inst.root_dir);
        let ownership_state = verify_owner_marker(root_path, &inst.instance_id, &inst.adapter_id);
        if ownership_state != OwnershipVerifyState::Verified {
            issues.push(HealthIssue::new(
                "OWNERSHIP_UNVERIFIED",
                IssueSeverity::Warning,
                format!("实例隔离目录归属校验未通过: {:?}", ownership_state),
                Some(inst.root_dir.clone()),
            ));
        }

        let bin_path = Path::new(&inst.binary_path);
        let binary_exists = bin_path.exists();
        if !binary_exists {
            issues.push(HealthIssue::new(
                "BINARY_MISSING",
                IssueSeverity::Error,
                "目标客户端程序不存在（可能已搬家或卸载），请重新定位",
                Some(inst.binary_path.clone()),
            ));
        }
        let binary_identity_changed = binary_exists
            && inst
                .binary_identity
                .as_ref()
                .is_some_and(|recorded| !binary_identity_matches(recorded, bin_path));
        if binary_identity_changed {
            issues.push(HealthIssue::new(
                "BINARY_IDENTITY_CHANGED",
                IssueSeverity::Warning,
                "目标程序指纹与登记时不一致（可能已更新或替换），启动前需重新定位绑定",
                Some(inst.binary_path.clone()),
            ));
        }

        let shortcut_status = inspect_shortcut(
            inst.shortcut_path.as_deref().map(Path::new),
            axon_exe,
            &inst.instance_id,
            known_ids,
        );
        issues.extend(shortcut_status.issues.clone());

        let vscode_portable_trap = binary_exists && has_vscode_portable_trap(&inst.adapter_id, bin_path);
        if vscode_portable_trap {
            issues.push(HealthIssue::new(
                "VSCODE_PORTABLE_DATA_TRAP",
                IssueSeverity::Error,
                "检测到 VS Code 同级 data/ 便携目录会覆盖 --user-data-dir 导致串号",
                Some(inst.binary_path.clone()),
            ));
        }

        let spec = find_spec(&inst.adapter_id);
        let landing_checks = spec
            .map(|s| verify_actual_landing(s, inst))
            .unwrap_or_default();

        let zcode_audit = if spec.is_some_and(|s| s.kind == AdapterKind::Zcode) {
            let audit = audit_zcode(
                self.zcode_home_override.as_deref(),
                all_instances,
                Some(inst),
                self.is_zcode_running(),
            );
            issues.extend(audit.issues.clone());
            Some(audit)
        } else {
            None
        };

        InstanceHealthReport {
            instance_id: inst.instance_id.clone(),
            adapter_id: inst.adapter_id.clone(),
            display_index: inst.display_index,
            runtime_status,
            pid_verified,
            pid_attribution_note,
            ownership_state,
            binary_exists,
            binary_identity_changed,
            shortcut_status,
            vscode_portable_trap,
            landing_checks,
            zcode_audit,
            issues,
        }
    }
}

/// 供 `src-tauri/src/main.rs` 在 WebView2 与 Tauri 单实例插件初始化前极速分流 `--launch-instance <UUID>`。
/// - 返回 `None`：普通 GUI 启动；
/// - 返回 `Some(0)`：已成功静默拉起隔离实例，调用方立即 `std::process::exit(0)`；
/// - 返回 `Some(non_zero)`：参数错误或启动失败（已向 `stderr` 输出清晰原因），调用方立即 `std::process::exit(code)`。
pub fn try_handle_cli_launch(args: &[String]) -> Option<i32> {
    let instance_id = match parse_cli_launch_args(args) {
        Ok(None) => return None,
        Ok(Some(id)) => id,
        Err(msg) => {
            eprintln!("[Axon --launch-instance] {}", msg);
            return Some(2);
        }
    };

    let paths = match AppDataPaths::resolve_current() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[Axon --launch-instance] 无法解析数据目录: {}", e);
            return Some(1);
        }
    };

    let manager = MultiInstanceManager::new(paths.root);
    match manager.launch(LaunchInstanceRequest {
        instance_id,
        workspace_dir: None,
    }) {
        Ok(_) => Some(0),
        Err(e) => {
            eprintln!("[Axon --launch-instance] 启动实例失败: {}", e);
            Some(1)
        }
    }
}

/// 内部可测试的 CLI 分流执行函数（允许注入临时数据目录的 `MultiInstanceManager`）。
#[cfg(test)]
pub(crate) fn handle_cli_launch_with_manager(
    manager: &MultiInstanceManager,
    args: &[String],
) -> Option<i32> {
    let instance_id = match parse_cli_launch_args(args) {
        Ok(None) => return None,
        Ok(Some(id)) => id,
        Err(msg) => {
            eprintln!("[Axon --launch-instance] {}", msg);
            return Some(2);
        }
    };
    match manager.launch(LaunchInstanceRequest {
        instance_id,
        workspace_dir: None,
    }) {
        Ok(_) => Some(0),
        Err(e) => {
            eprintln!("[Axon --launch-instance] 启动实例失败: {}", e);
            Some(1)
        }
    }
}
