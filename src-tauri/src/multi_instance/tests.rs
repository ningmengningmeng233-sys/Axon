//! 多开管理器全面单元测试（临时目录 + 模拟程序 + 确定性进程探针，绝不触碰真实主号与桌面）。

use super::adapters::{
    adapter_count, agy_lab_debug_port, build_launch_plan, build_zcode_env_map,
    collect_adapter_preflight_issues, find_spec, has_vscode_portable_trap,
    is_opencode_desktop_binary, is_windows_apps_msix_path, validate_binary_for_adapter,
    validate_custom_args, validate_custom_env,
};
use super::lifecycle::{parse_cli_launch_args, PidInspect, ProcessProbe};
use super::shortcut::{
    inspect_shortcut, parse_launch_instance_arg, parse_macos_command_script,
    render_macos_app_info_plist, render_macos_command_script, write_macos_app_bundle,
};
use super::store::{
    is_same_or_nested, load_store, validate_instance_root, verify_owner_marker, InstanceLaunchLock,
};
use super::zcode::{audit_zcode, ZCODE_REQUIRED_ENV_VARS};
use super::*;
use crate::crypto_util::sha256_hex;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct MockProcessProbe {
    zcode_running: AtomicBool,
    pid_states: Mutex<BTreeMap<u32, PidInspect>>,
    alive_pids: Mutex<BTreeSet<u32>>,
}

impl MockProcessProbe {
    fn new() -> Self {
        Self {
            zcode_running: AtomicBool::new(false),
            pid_states: Mutex::new(BTreeMap::new()),
            alive_pids: Mutex::new(BTreeSet::new()),
        }
    }

    fn set_zcode_running(&self, running: bool) {
        self.zcode_running.store(running, Ordering::SeqCst);
    }

    fn set_pid_state(&self, pid: u32, state: PidInspect) {
        self.pid_states.lock().unwrap().insert(pid, state);
        if matches!(
            state,
            PidInspect::AliveMatchingBinary
                | PidInspect::AliveDifferentBinary
                | PidInspect::Indeterminate
        ) {
            self.alive_pids.lock().unwrap().insert(pid);
        } else {
            self.alive_pids.lock().unwrap().remove(&pid);
        }
    }
}

impl ProcessProbe for MockProcessProbe {
    fn is_pid_alive(&self, pid: u32) -> bool {
        self.alive_pids.lock().unwrap().contains(&pid)
    }

    fn inspect_pid(&self, pid: u32, _expected_binary: &Path) -> PidInspect {
        self.pid_states
            .lock()
            .unwrap()
            .get(&pid)
            .copied()
            .unwrap_or(PidInspect::Exited)
    }

    fn is_process_name_running(&self, _process_names: &[&str]) -> bool {
        self.zcode_running.load(Ordering::SeqCst)
    }
}

fn create_fake_binary(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, content).unwrap();
    p
}

fn make_test_env() -> (TempDir, PathBuf, PathBuf, PathBuf, PathBuf, Arc<MockProcessProbe>, MultiInstanceManager) {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("axon-data");
    let bin_dir = tmp.path().join("axon-bin");
    let shortcut_dir = tmp.path().join("desktop 快捷方式");
    let zcode_home = tmp.path().join("zcode-home");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&shortcut_dir).unwrap();
    fs::create_dir_all(&zcode_home).unwrap();
    let fake_axon = create_fake_binary(&bin_dir, "Axon.exe", b"fake-axon-binary-v260");
    let probe = Arc::new(MockProcessProbe::new());
    let mgr = MultiInstanceManager::with_test_overrides(
        data_dir.clone(),
        Some(fake_axon.clone()),
        Some(shortcut_dir.clone()),
        Some(zcode_home.clone()),
        probe.clone(),
    );
    (tmp, data_dir, fake_axon, shortcut_dir, zcode_home, probe, mgr)
}

#[test]
fn catalog_covers_all_16_adapters_across_four_tiers() {
    let (_tmp, _data, _axon, _sc, _zh, _probe, mgr) = make_test_env();
    let catalog = mgr.catalog();
    assert_eq!(adapter_count(), 16);
    assert_eq!(catalog.len(), 16);

    let expected_ids = [
        "vscode",
        "cursor",
        "windsurf",
        "trae",
        "kiro",
        "qoder",
        "antigravity",
        "agy-lab",
        "zcode",
        "cherry-studio",
        "chatbox",
        "claude-code",
        "codex-cli",
        "gemini-cli",
        "opencode",
        "custom-app",
    ];
    for id in expected_ids {
        let item = catalog
            .iter()
            .find(|c| c.adapter_id == id)
            .unwrap_or_else(|| panic!("missing adapter {}", id));
        assert!(!item.display_name.is_empty());
        assert!(!item.isolation_layout.config_rel.is_empty());
        assert!(!item.known_limitations.is_empty());
        assert!(!item.risk_notes.is_empty());
    }

    let t1 = catalog
        .iter()
        .filter(|c| c.tier == AdapterTier::Tier1VscodeElectron)
        .count();
    let t2 = catalog
        .iter()
        .filter(|c| c.tier == AdapterTier::Tier2DedicatedEnv)
        .count();
    let t3 = catalog
        .iter()
        .filter(|c| c.tier == AdapterTier::Tier3CliTerminal)
        .count();
    let t4 = catalog
        .iter()
        .filter(|c| c.tier == AdapterTier::Tier4CustomTemplate)
        .count();
    assert_eq!((t1, t2, t3, t4), (8, 3, 4, 1));
}

#[test]
fn adapter_security_rejects_shell_injection_dangerous_env_and_custom_shell_binaries() {
    let vscode = find_spec("vscode").unwrap();
    let custom = find_spec("custom-app").unwrap();

    // 白名单允许的参数与安全代理变量通过
    assert!(validate_custom_args(vscode, &["--disable-gpu".into(), "--locale=zh-cn".into()]).is_ok());
    let mut safe_env = BTreeMap::new();
    safe_env.insert("HTTP_PROXY".into(), "http://127.0.0.1:7890".into());
    assert!(validate_custom_env(vscode, &safe_env).is_ok());

    // 拒绝非白名单参数、Shell 拼接与提权标志
    for bad_arg in [
        "--evil-flag",
        "--locale=zh && calc",
        "--disable-gpu;whoami",
        "$(id)",
        "--as-admin",
        "-EncodedCommand",
        "runas",
        "sudo",
    ] {
        assert!(
            validate_custom_args(vscode, &[bad_arg.into()]).is_err(),
            "vscode should reject arg: {}",
            bad_arg
        );
        assert!(
            validate_custom_args(custom, &[bad_arg.into()]).is_err(),
            "custom should reject arg: {}",
            bad_arg
        );
    }

    // 自定义模板拒绝裸 Shell 命令串，但允许合法 `--flag value`
    assert!(validate_custom_args(custom, &["--profile".into(), "work".into()]).is_ok());
    assert!(validate_custom_args(custom, &["echo hello".into()]).is_err());

    // 拒绝危险系统/注入环境变量
    for dangerous_key in [
        "PATH",
        "Path",
        "PATHEXT",
        "SystemRoot",
        "COMSPEC",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "NODE_OPTIONS",
        "ELECTRON_RUN_AS_NODE",
        "AXON_INTERNAL_TOKEN",
    ] {
        let mut env = BTreeMap::new();
        env.insert(dangerous_key.into(), "/tmp/bad".into());
        assert!(
            validate_custom_env(custom, &env).is_err(),
            "should block dangerous env {}",
            dangerous_key
        );
    }

    // Tier 4 拒绝指向系统 Shell / 脚本解释器 / 提权程序
    let tmp = TempDir::new().unwrap();
    for bad_bin in ["cmd.exe", "powershell.exe", "wscript.exe", "sh", "bash", "sudo", "runas.exe"] {
        let p = tmp.path().join(bad_bin);
        assert!(
            validate_binary_for_adapter(custom, &p).is_err(),
            "should reject custom shell binary {}",
            bad_bin
        );
    }
}

#[test]
fn vscode_portable_data_trap_detected_and_blocked() {
    let (tmp, _data, _axon, _sc, _zh, _probe, mgr) = make_test_env();
    let vscode_dir = tmp.path().join("vscode-app");
    let vscode_exe = create_fake_binary(&vscode_dir, "Code.exe", b"fake-code");
    let portable_data = vscode_dir.join("data");
    fs::create_dir_all(&portable_data).unwrap();

    assert!(has_vscode_portable_trap("vscode", &vscode_exe));
    assert!(!has_vscode_portable_trap("cursor", &vscode_exe));

    let root_dir = tmp.path().join("inst-vscode-2");
    let pre = mgr
        .preflight(PreflightRequest {
            adapter_id: "vscode".into(),
            name: "VSCode #2".into(),
            root_dir: root_dir.to_string_lossy().into_owned(),
            binary_path: Some(vscode_exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
        })
        .unwrap();
    assert!(!pre.ok);
    assert_eq!(pre.install_mode, InstallMode::Portable);
    assert!(pre
        .issues
        .iter()
        .any(|i| i.code == "VSCODE_PORTABLE_DATA_TRAP"));

    let create_err = mgr.create(CreateInstanceRequest {
        adapter_id: "vscode".into(),
        name: "VSCode #2".into(),
        root_dir: root_dir.to_string_lossy().into_owned(),
        binary_path: Some(vscode_exe.to_string_lossy().into_owned()),
        custom_args: vec![],
        custom_env: BTreeMap::new(),
        create_shortcut: false,
    });
    assert!(create_err.is_err());

    // 移除便携 data/ 后可正常预检与创建
    fs::remove_dir_all(&portable_data).unwrap();
    assert!(!has_vscode_portable_trap("vscode", &vscode_exe));
    let created = mgr
        .create(CreateInstanceRequest {
            adapter_id: "vscode".into(),
            name: "VSCode #2".into(),
            root_dir: root_dir.to_string_lossy().into_owned(),
            binary_path: Some(vscode_exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();
    assert_eq!(created.record.adapter_id, "vscode");
    assert!(!created.health.vscode_portable_trap);
}

#[test]
fn agy_lab_assigns_distinct_debug_ports_and_data_dir() {
    let (tmp, _data, _axon, _sc, _zh, _probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("agy-lab-app");
    let exe = create_fake_binary(&app_dir, "AGY Lab.exe", b"fake-agy-lab");

    let inst2 = mgr
        .create(CreateInstanceRequest {
            adapter_id: "agy-lab".into(),
            name: "AGY #2".into(),
            root_dir: tmp.path().join("agy-root-2").to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();
    let inst3 = mgr
        .create(CreateInstanceRequest {
            adapter_id: "agy-lab".into(),
            name: "AGY #3".into(),
            root_dir: tmp.path().join("agy-root-3").to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();

    let spec = find_spec("agy-lab").unwrap();
    let plan2 = build_launch_plan(spec, &inst2.record, None).unwrap();
    let plan3 = build_launch_plan(spec, &inst3.record, None).unwrap();
    let p2 = agy_lab_debug_port(inst2.record.display_index);
    let p3 = agy_lab_debug_port(inst3.record.display_index);
    assert_ne!(p2, p3);
    assert!(plan2
        .args
        .contains(&format!("--remote-debugging-port={}", p2)));
    assert!(plan3
        .args
        .contains(&format!("--remote-debugging-port={}", p3)));
    assert_ne!(
        plan2.envs.get("AGY_LAB_DATA_DIR"),
        plan3.envs.get("AGY_LAB_DATA_DIR")
    );
}

#[test]
fn root_dir_collision_nesting_and_protected_roots_blocked() {
    let (tmp, data_dir, axon_exe, _sc, _zh, _probe, mgr) = make_test_env();
    let target_dir = tmp.path().join("cursor-app");
    let target_exe = create_fake_binary(&target_dir, "Cursor.exe", b"fake-cursor");
    let root_a = tmp.path().join("instances").join("cursor-a");

    let created = mgr
        .create(CreateInstanceRequest {
            adapter_id: "cursor".into(),
            name: "Cursor A".into(),
            root_dir: root_a.to_string_lossy().into_owned(),
            binary_path: Some(target_exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();

    let existing = vec![created.record];

    // 1. 完全重合目录拒绝
    assert!(validate_instance_root(
        &root_a,
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    // 2. 子目录嵌套拒绝
    assert!(validate_instance_root(
        &root_a.join("nested"),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    // 3. 父目录包裹拒绝
    assert!(validate_instance_root(
        &tmp.path().join("instances"),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    // 4. 目标程序安装目录及子目录拒绝
    assert!(validate_instance_root(
        &target_dir,
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());
    assert!(validate_instance_root(
        &target_dir.join("sub"),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    // 5. Axon 自身安装目录与数据根目录拒绝
    assert!(validate_instance_root(
        &data_dir,
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());
    assert!(validate_instance_root(
        axon_exe.parent().unwrap(),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    // 6. 系统根目录与用户家目录根拒绝
    #[cfg(windows)]
    assert!(validate_instance_root(
        Path::new(r"C:\"),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());
    #[cfg(not(windows))]
    assert!(validate_instance_root(
        Path::new("/"),
        &data_dir,
        Some(&axon_exe),
        Some(&target_exe),
        &existing,
        None,
    )
    .is_err());

    if let Some(home) = dirs::home_dir() {
        assert!(validate_instance_root(
            &home,
            &data_dir,
            Some(&axon_exe),
            Some(&target_exe),
            &existing,
            None,
        )
        .is_err());
    }

    assert!(is_same_or_nested(&root_a, &root_a.join("child")));
}

#[test]
fn lifecycle_crud_relocate_binary_rebind_and_detach_preserve_data() {
    let (tmp, _data, _axon, _sc, _zh, _probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("claude-bin");
    let exe = create_fake_binary(&app_dir, "claude.exe", b"claude-v1");
    let root1 = tmp.path().join("inst-claude-1");
    let root2 = tmp.path().join("inst-claude-2");

    let created = mgr
        .create(CreateInstanceRequest {
            adapter_id: "claude-code".into(),
            name: "Claude 工作号".into(),
            root_dir: root1.to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();

    let id = created.record.instance_id.clone();
    assert_eq!(
        verify_owner_marker(&root1, &id, "claude-code"),
        OwnershipVerifyState::Verified
    );

    // 验证规则中心联动解析
    let rule_target = mgr.resolve_instance_rule_target(&id).unwrap().unwrap();
    assert_eq!(rule_target.instance_id, id);
    assert!(rule_target.rules_file_path.ends_with("CLAUDE.md"));

    // 重命名
    let renamed = mgr
        .update(UpdateInstanceRequest {
            instance_id: id.clone(),
            action: UpdateInstanceAction::Rename,
            name: Some("Claude 个人号".into()),
            binary_path: None,
            root_dir: None,
        })
        .unwrap();
    assert_eq!(renamed.record.name, "Claude 个人号");

    // 模拟二进制升级变化 -> 健康检查检出指纹变化 -> 启动被拦截 -> 重定位重绑指纹后恢复
    fs::write(&exe, b"claude-v2-upgraded-binary-payload").unwrap();
    let health = mgr
        .health_check(HealthCheckRequest {
            instance_id: Some(id.clone()),
        })
        .unwrap();
    assert!(health[0].binary_identity_changed);
    let launch_blocked = mgr.launch(LaunchInstanceRequest {
        instance_id: id.clone(),
        workspace_dir: None,
    });
    assert!(launch_blocked.is_err());

    let rebound = mgr
        .update(UpdateInstanceRequest {
            instance_id: id.clone(),
            action: UpdateInstanceAction::RelocateBinary,
            name: None,
            binary_path: Some(exe.to_string_lossy().into_owned()),
            root_dir: None,
        })
        .unwrap();
    assert!(!rebound.health.binary_identity_changed);

    // 重定位根目录 -> 写入新归属标记
    let moved = mgr
        .update(UpdateInstanceRequest {
            instance_id: id.clone(),
            action: UpdateInstanceAction::RelocateRoot,
            name: None,
            binary_path: None,
            root_dir: Some(root2.to_string_lossy().into_owned()),
        })
        .unwrap();
    assert_eq!(
        verify_owner_marker(&root2, &id, "claude-code"),
        OwnershipVerifyState::Verified
    );
    assert_eq!(
        moved.record.root_dir,
        super::store::normalize_path_for_compare(&root2)
            .unwrap()
            .to_string_lossy()
    );

    // 在数据目录中放一份测试数据，验证默认解除关联完整保留数据
    let marker_user_file = root2.join(".claude").join("keep-me.txt");
    fs::write(&marker_user_file, b"important-history").unwrap();

    let removed = mgr
        .remove(RemoveInstanceRequest {
            instance_id: id.clone(),
            move_data_to_trash: false,
        })
        .unwrap();
    assert!(removed.removed_record);
    assert!(!removed.trashed_data_dir);
    assert!(removed.preserved_data_dir);
    assert!(marker_user_file.is_file());
    assert!(mgr.list().unwrap().is_empty());
}

#[test]
fn remove_to_trash_refuses_unknown_runtime_running_and_unverified_owner() {
    let (tmp, data_dir, _axon, _sc, _zh, probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("codex-bin");
    let exe = create_fake_binary(&app_dir, "codex.exe", b"codex-bin");
    let root = tmp.path().join("inst-codex-safe");

    let created = mgr
        .create(CreateInstanceRequest {
            adapter_id: "codex-cli".into(),
            name: "Codex #2".into(),
            root_dir: root.to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();
    let id = created.record.instance_id.clone();

    // 1. 写入上次 PID，并让探针返回 Indeterminate -> 运行态 Unknown -> 严禁移入回收站！
    {
        let mut store = load_store(&data_dir).unwrap();
        store.instances[0].last_pid = Some(42424);
        super::store::save_store(&data_dir, &store).unwrap();
    }
    probe.set_pid_state(42424, PidInspect::Indeterminate);

    let err_unknown = mgr.remove(RemoveInstanceRequest {
        instance_id: id.clone(),
        move_data_to_trash: true,
    });
    assert!(err_unknown.is_err());
    assert!(root.is_dir());
    assert_eq!(mgr.list().unwrap().len(), 1);

    // 2. 运行态 Running -> 严禁移入回收站！
    probe.set_pid_state(42424, PidInspect::AliveMatchingBinary);
    let err_running = mgr.remove(RemoveInstanceRequest {
        instance_id: id.clone(),
        move_data_to_trash: true,
    });
    assert!(err_running.is_err());
    assert!(root.is_dir());

    // 3. 即使已停用，但如果归属标记缺失或被篡改 -> 严禁移入回收站！
    probe.set_pid_state(42424, PidInspect::Exited);
    let marker = root.join(OWNER_MARKER_FILE);
    fs::write(&marker, br#"{"schema_version":1,"instance_id":"other","adapter_id":"codex-cli","created_at_ms":1}"#).unwrap();
    let err_mismatch = mgr.remove(RemoveInstanceRequest {
        instance_id: id.clone(),
        move_data_to_trash: true,
    });
    assert!(err_mismatch.is_err());
    assert!(root.is_dir());

    // 4. 无 PID 但目录存在外部 SingletonLock -> 诚实标为 Unknown -> 同样拒回收！
    {
        let mut store = load_store(&data_dir).unwrap();
        store.instances[0].last_pid = None;
        super::store::save_store(&data_dir, &store).unwrap();
    }
    super::store::write_owner_marker(&root, &id, "codex-cli", created.record.created_at_ms).unwrap();
    fs::create_dir_all(root.join("user-data")).unwrap();
    fs::write(root.join("user-data").join("SingletonLock"), b"lock").unwrap();
    let health_lock = mgr
        .health_check(HealthCheckRequest {
            instance_id: Some(id.clone()),
        })
        .unwrap();
    assert_eq!(health_lock[0].runtime_status, InstanceRuntimeStatus::Unknown);
    assert!(mgr
        .remove(RemoveInstanceRequest {
            instance_id: id.clone(),
            move_data_to_trash: true,
        })
        .is_err());
    assert!(root.is_dir());
}

#[test]
fn zcode_six_vars_corrupt_json_redirect_conflict_and_zero_write_audit() {
    let (tmp, _data, _axon, _sc, zcode_home, _probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("zcode-app");
    let exe = create_fake_binary(&app_dir, "ZCode.exe", b"fake-zcode");

    let root2 = tmp.path().join("zcode-inst-2");
    let root3 = tmp.path().join("zcode-inst-3");

    let inst2 = mgr
        .create(CreateInstanceRequest {
            adapter_id: "zcode".into(),
            name: "ZCode #2".into(),
            root_dir: root2.to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();
    let inst3 = mgr
        .create(CreateInstanceRequest {
            adapter_id: "zcode".into(),
            name: "ZCode #3".into(),
            root_dir: root3.to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();

    // 核验 6 环境变量完整且互不冲突
    let env2 = build_zcode_env_map(&root2, inst2.record.display_index);
    let env3 = build_zcode_env_map(&root3, inst3.record.display_index);
    for key in ZCODE_REQUIRED_ENV_VARS {
        assert!(env2.contains_key(key), "missing ZCode env {}", key);
        assert!(env3.contains_key(key), "missing ZCode env {}", key);
        assert_ne!(env2.get(key), env3.get(key));
    }

    // 1. 缺失 setting.json -> 体检无冲突、零写入
    let setting_dir = zcode_home.join(".zcode").join("v2");
    let setting_path = setting_dir.join("setting.json");
    let audit_missing = audit_zcode(
        Some(&zcode_home),
        &[inst2.record.clone(), inst3.record.clone()],
        Some(&inst2.record),
        false,
    );
    assert!(!audit_missing.setting_exists);
    assert!(audit_missing.setting_valid_json);
    assert!(!audit_missing.redirect_conflict);
    assert!(!setting_dir.exists(), "只读体检严禁创建目录或文件");

    // 2. 损坏 JSON -> 精确告警、启动被拦截、零写入
    fs::create_dir_all(&setting_dir).unwrap();
    let corrupt_bytes = b"{ \"dataBaseDir\": \"broken\" ";
    fs::write(&setting_path, corrupt_bytes).unwrap();
    let corrupt_sha_before = sha256_hex(&fs::read(&setting_path).unwrap());

    let health_corrupt = mgr
        .health_check(HealthCheckRequest {
            instance_id: Some(inst2.record.instance_id.clone()),
        })
        .unwrap();
    let za_corrupt = health_corrupt[0].zcode_audit.as_ref().unwrap();
    assert!(!za_corrupt.setting_valid_json);
    assert!(za_corrupt.parse_error.is_some());
    assert_eq!(
        sha256_hex(&fs::read(&setting_path).unwrap()),
        corrupt_sha_before,
        "体检必须零写入"
    );
    assert!(mgr
        .launch(LaunchInstanceRequest {
            instance_id: inst2.record.instance_id.clone(),
            workspace_dir: None,
        })
        .is_err());

    // 3. dataBaseDir 重定向指向 #3 -> 检出冲突实例并阻止启动，且体检零写入
    let conflict_json = serde_json::json!({
        "providerFamilyDomain": "zai",
        "theme": "dark",
        "dataBaseDir": root3.join("data-base").to_string_lossy().to_string(),
    });
    let conflict_bytes = serde_json::to_vec_pretty(&conflict_json).unwrap();
    fs::write(&setting_path, &conflict_bytes).unwrap();
    let sha_before = sha256_hex(&fs::read(&setting_path).unwrap());

    let health_conflict = mgr.health_check(HealthCheckRequest::default()).unwrap();
    assert_eq!(health_conflict.len(), 2);
    let za = health_conflict[0].zcode_audit.as_ref().unwrap();
    assert!(za.setting_valid_json);
    assert!(za.redirect_conflict);
    assert!(!za.conflicting_instances.is_empty());
    assert_eq!(
        sha256_hex(&fs::read(&setting_path).unwrap()),
        sha_before,
        "冲突体检必须零写入"
    );

    // 冲突状态下阻止启动
    let launch_err = mgr.launch(LaunchInstanceRequest {
        instance_id: inst2.record.instance_id.clone(),
        workspace_dir: None,
    });
    assert!(launch_err.is_err());
}

#[test]
fn zcode_independent_repair_preview_apply_conflict_rollback_and_restore() {
    let (tmp, _data, _axon, _sc, zcode_home, probe, mgr) = make_test_env();
    let setting_dir = zcode_home.join(".zcode").join("v2");
    fs::create_dir_all(&setting_dir).unwrap();
    let setting_path = setting_dir.join("setting.json");

    let redirected_dir = tmp.path().join("external-zcode-base");
    let original_json = serde_json::json!({
        "providerFamilyDomain": "bigmodel",
        "keepExtraFlag": true,
        "dataBaseDir": redirected_dir.to_string_lossy().to_string(),
    });
    let original_bytes = serde_json::to_vec_pretty(&original_json).unwrap();
    fs::write(&setting_path, &original_bytes).unwrap();
    let original_sha = sha256_hex(&original_bytes);

    // 验证创建 ZCode 实例完全不改主配置（彻底解耦！）
    let zcode_exe = create_fake_binary(&tmp.path().join("zcode-bin"), "ZCode.exe", b"zcode");
    let _ = mgr
        .create(CreateInstanceRequest {
            adapter_id: "zcode".into(),
            name: "ZCode #2".into(),
            root_dir: tmp.path().join("zcode-2").to_string_lossy().into_owned(),
            binary_path: Some(zcode_exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .unwrap();
    assert_eq!(sha256_hex(&fs::read(&setting_path).unwrap()), original_sha);

    // 1. ZCode 运行中：预演标记 can_apply=false 且 apply 被拒（取消/阻塞零写入）
    probe.set_zcode_running(true);
    let preview_running = mgr
        .zcode_repair_preview(ZcodeRepairPreviewRequest::default())
        .unwrap();
    assert!(preview_running.zcode_running);
    assert!(!preview_running.can_apply);
    assert!(mgr
        .zcode_repair_apply(ZcodeRepairApplyRequest {
            repair_plan_id: preview_running.repair_plan_id.clone(),
        })
        .is_err());
    assert_eq!(sha256_hex(&fs::read(&setting_path).unwrap()), original_sha);

    // 2. ZCode 退出后重新预演，但在 apply 前外部修改文件 -> SHA-256 冲突拒绝写入
    probe.set_zcode_running(false);
    let preview_drift = mgr
        .zcode_repair_preview(ZcodeRepairPreviewRequest::default())
        .unwrap();
    assert!(preview_drift.can_apply);
    let drifted = serde_json::json!({
        "providerFamilyDomain": "bigmodel",
        "keepExtraFlag": false,
        "dataBaseDir": redirected_dir.to_string_lossy().to_string(),
    });
    fs::write(&setting_path, serde_json::to_vec_pretty(&drifted).unwrap()).unwrap();
    assert!(mgr
        .zcode_repair_apply(ZcodeRepairApplyRequest {
            repair_plan_id: preview_drift.repair_plan_id,
        })
        .is_err());

    // 恢复原始字节测试写后复查失败自动回滚
    fs::write(&setting_path, &original_bytes).unwrap();
    let preview_rb = mgr
        .zcode_repair_preview(ZcodeRepairPreviewRequest::default())
        .unwrap();
    let rb_res = mgr
        .zcode_repair_apply_with_injected_verify_failure(&preview_rb.repair_plan_id)
        .unwrap();
    assert!(!rb_res.applied);
    assert!(rb_res.rolled_back);
    assert_eq!(rb_res.after_sha256, original_sha);
    assert_eq!(sha256_hex(&fs::read(&setting_path).unwrap()), original_sha);

    // 3. 正常执行独立修复：移除 dataBaseDir，保留其他键，生成备份，拒绝重放计划
    let preview_ok = mgr
        .zcode_repair_preview(ZcodeRepairPreviewRequest::default())
        .unwrap();
    let applied = mgr
        .zcode_repair_apply(ZcodeRepairApplyRequest {
            repair_plan_id: preview_ok.repair_plan_id.clone(),
        })
        .unwrap();
    assert!(applied.applied);
    assert!(!applied.rolled_back);
    assert_eq!(applied.before_sha256, original_sha);
    assert_ne!(applied.after_sha256, original_sha);
    assert!(Path::new(&applied.backup_path).is_file());

    let after_val: serde_json::Value =
        serde_json::from_slice(&fs::read(&setting_path).unwrap()).unwrap();
    assert!(after_val.get("dataBaseDir").is_none());
    assert_eq!(
        after_val.get("providerFamilyDomain").and_then(|v| v.as_str()),
        Some("bigmodel")
    );
    assert_eq!(
        after_val.get("keepExtraFlag").and_then(|v| v.as_bool()),
        Some(true)
    );

    // 计划一次性，拒绝重放
    assert!(mgr
        .zcode_repair_apply(ZcodeRepairApplyRequest {
            repair_plan_id: preview_ok.repair_plan_id,
        })
        .is_err());

    // 4. 还原备份：先检验 ZCode 运行中拒绝还原，退出后还原并逐字节校验 SHA-256
    probe.set_zcode_running(true);
    assert!(mgr
        .zcode_repair_restore(ZcodeRepairRestoreRequest {
            backup_id: applied.backup_id.clone(),
        })
        .is_err());

    probe.set_zcode_running(false);
    let restored = mgr
        .zcode_repair_restore(ZcodeRepairRestoreRequest {
            backup_id: applied.backup_id,
        })
        .unwrap();
    assert!(restored.restored);
    assert_eq!(restored.restored_sha256, original_sha);
    assert_eq!(sha256_hex(&fs::read(&setting_path).unwrap()), original_sha);
}

#[cfg(windows)]
#[test]
fn windows_native_lnk_chinese_spaces_relocate_stale_id_and_rebuild() {
    let (tmp, data_dir, fake_axon, shortcut_dir, zcode_home, probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("中文 程序 目录");
    let target_exe = create_fake_binary(&app_dir, "ZCode 目标.exe", b"fake-zcode-icon-src");
    let root = tmp.path().join("隔离 目录 中文 空格");

    let created = mgr
        .create(CreateInstanceRequest {
            adapter_id: "zcode".into(),
            name: "中文 测试 号".into(),
            root_dir: root.to_string_lossy().into_owned(),
            binary_path: Some(target_exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env: BTreeMap::new(),
            create_shortcut: true,
        })
        .unwrap();

    let id = created.record.instance_id.clone();
    let sc_path = PathBuf::from(created.record.shortcut_path.clone().unwrap());
    assert!(sc_path.is_file());
    assert_eq!(created.health.shortcut_status.state, ShortcutHealthState::Healthy);
    let expected_args = format!("--launch-instance {}", id);
    assert_eq!(
        created.health.shortcut_status.arguments.as_deref(),
        Some(expected_args.as_str())
    );
    assert!(created
        .health
        .shortcut_status
        .icon_path
        .as_deref()
        .is_some_and(|p| p.contains("ZCode 目标.exe")));

    // 模拟 Axon 搬家到带中文空格的新位置 -> 精确检出 BrokenTarget -> 一键 Rebuild 恢复 Healthy
    let relocated_axon_dir = tmp.path().join("智枢 新位置 目录");
    let relocated_axon = create_fake_binary(&relocated_axon_dir, "Axon.exe", b"axon-moved");
    let mgr_moved = MultiInstanceManager::with_test_overrides(
        data_dir.clone(),
        Some(relocated_axon.clone()),
        Some(shortcut_dir.clone()),
        Some(zcode_home.clone()),
        probe.clone(),
    );

    let inspected = mgr_moved
        .shortcut_action(ShortcutActionRequest {
            instance_id: id.clone(),
            action: ShortcutActionKind::Inspect,
        })
        .unwrap();
    assert_eq!(inspected.status.state, ShortcutHealthState::BrokenTarget);

    let rebuilt = mgr_moved
        .shortcut_action(ShortcutActionRequest {
            instance_id: id.clone(),
            action: ShortcutActionKind::Rebuild,
        })
        .unwrap();
    assert_eq!(rebuilt.status.state, ShortcutHealthState::Healthy);

    // 模拟旧/失效 UUID 检测：检查指向另一个 UUID 的快捷方式
    let stale_uuid = uuid::Uuid::new_v4().to_string();
    let stale_status = inspect_shortcut(
        Some(&sc_path),
        &relocated_axon,
        &stale_uuid,
        &[stale_uuid.clone()],
    );
    assert_eq!(stale_status.state, ShortcutHealthState::StaleInstanceId);
    let _ = fake_axon;
}

#[test]
fn macos_command_script_and_app_bundle_pure_generators() {
    let tmp = TempDir::new().unwrap();
    let axon_bin = Path::new("/Applications/Axon Hub.app/Contents/MacOS/Axon");
    let uid = uuid::Uuid::new_v4().to_string();

    let script = render_macos_command_script(axon_bin, &uid);
    assert!(script.contains("--launch-instance"));
    let (parsed_target, parsed_args) = parse_macos_command_script(&script).unwrap();
    assert_eq!(parsed_target, axon_bin.to_string_lossy());
    assert_eq!(parse_launch_instance_arg(&parsed_args).as_deref(), Some(uid.as_str()));

    // 严格拒绝带额外参数或非法 UUID 的参数串
    assert!(parse_launch_instance_arg(&format!("--launch-instance {} --extra", uid)).is_none());
    assert!(parse_launch_instance_arg("--launch-instance not-a-uuid").is_none());

    // 测试最小化 .app 启动束生成与 XML 转义
    let plist = render_macos_app_info_plist("Cursor & <Test>", "ai.axon.test", "axon-launcher");
    assert!(plist.contains("Cursor &amp; &lt;Test&gt;"));
    assert!(plist.contains("<key>LSUIElement</key>"));

    let bundle_dir = tmp.path().join("Cursor #2.app");
    write_macos_app_bundle(&bundle_dir, axon_bin, &uid, "Cursor #2").unwrap();
    assert!(bundle_dir.join("Contents").join("Info.plist").is_file());
    assert!(bundle_dir
        .join("Contents")
        .join("MacOS")
        .join("axon-launcher")
        .is_file());
}

#[test]
fn cli_launch_routing_lock_contention_and_schema_version_check() {
    let (_tmp, data_dir, _axon, _sc, _zh, _probe, mgr) = make_test_env();

    // 1. 普通 GUI 启动返回 None
    assert_eq!(
        parse_cli_launch_args(&["Axon.exe".into()]).unwrap(),
        None
    );
    assert_eq!(
        handle_cli_launch_with_manager(&mgr, &["Axon.exe".into()]),
        None
    );

    // 2. 缺失 UUID / 非法 UUID / 多余参数 / 重复标志均返回非 0 退出码 (2)
    for bad_args in [
        vec!["Axon.exe".into(), "--launch-instance".into()],
        vec!["Axon.exe".into(), "--launch-instance".into(), "invalid-id".into()],
        vec!["Axon.exe".into(), "--launch-instance=".into()],
        vec![
            "Axon.exe".into(),
            "--launch-instance".into(),
            uuid::Uuid::new_v4().to_string(),
            "--extra".into(),
        ],
    ] {
        assert_eq!(
            handle_cli_launch_with_manager(&mgr, &bad_args),
            Some(2),
            "bad args should return exit code 2: {:?}",
            bad_args
        );
    }

    // 3. 合法 UUID 但实例不存在 -> 返回非 0 退出码 (1)
    let unknown_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        handle_cli_launch_with_manager(
            &mgr,
            &["Axon.exe".into(), "--launch-instance".into(), unknown_id.clone()]
        ),
        Some(1)
    );

    // 4. 跨进程按 ID 锁：同实例并发抢锁被拦截，释放后可再次获取
    let lock1 = InstanceLaunchLock::acquire(&data_dir, &unknown_id, |_| true).unwrap();
    assert!(lock1.lock_path().is_file());
    assert!(InstanceLaunchLock::acquire(&data_dir, &unknown_id, |_| true).is_err());
    drop(lock1);
    let lock2 = InstanceLaunchLock::acquire(&data_dir, &unknown_id, |_| true).unwrap();
    drop(lock2);

    // 5. schema_version 不兼容时明确报错，不静默覆写
    let bad_store_path = data_dir.join(INSTANCES_STORE_FILE);
    fs::write(
        &bad_store_path,
        br#"{"schema_version":999,"next_display_index":2,"instances":[]}"#,
    )
    .unwrap();
    assert!(load_store(&data_dir).is_err());
}

#[test]
fn main_or_dash_summary_strictly_redacts_sensitive_fields() {
    let (tmp, _data, _axon, _sc, _zh, _probe, mgr) = make_test_env();
    let app_dir = tmp.path().join("codex-secret-app");
    let exe = create_fake_binary(&app_dir, "codex.exe", b"codex");
    let root = tmp.path().join("secret-account-path");
    let mut custom_env = BTreeMap::new();
    custom_env.insert("HTTP_PROXY".into(), "http://127.0.0.1:9999".into());

    let _ = mgr
        .create(CreateInstanceRequest {
            adapter_id: "codex-cli".into(),
            name: "机密个人大号-不应出现在摘要".into(),
            root_dir: root.to_string_lossy().into_owned(),
            binary_path: Some(exe.to_string_lossy().into_owned()),
            custom_args: vec![],
            custom_env,
            create_shortcut: false,
        })
        .unwrap();

    let summary = mgr.list_summary().unwrap();
    assert_eq!(summary.len(), 1);
    let val = serde_json::to_value(&summary[0]).unwrap();
    let obj = val.as_object().unwrap();
    let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = [
        "instance_id",
        "adapter_id",
        "display_index",
        "status",
        "rules_capable",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected);

    let json_text = serde_json::to_string(&summary).unwrap();
    assert!(!json_text.contains("机密个人大号"));
    assert!(!json_text.contains("secret-account-path"));
    assert!(!json_text.contains("HTTP_PROXY"));
    assert!(!json_text.contains("9999"));
}

#[test]
fn adapter_guards_block_lnk_shortcuts_detect_msix_and_support_opencode_dual_mode() {
    let tmp = TempDir::new().unwrap();

    // 1. 全档位（含 ZCode / VS Code / Claude Code）统一拒绝 .lnk / .url 快捷方式
    for adapter_id in ["zcode", "vscode", "claude-code", "custom-app"] {
        let spec = find_spec(adapter_id).unwrap();
        let lnk = tmp.path().join(format!("{}.lnk", adapter_id));
        let url = tmp.path().join(format!("{}.url", adapter_id));
        assert!(
            validate_binary_for_adapter(spec, &lnk).is_err(),
            "{} must reject .lnk shortcut",
            adapter_id
        );
        assert!(
            validate_binary_for_adapter(spec, &url).is_err(),
            "{} must reject .url shortcut",
            adapter_id
        );
    }

    // 2. Claude Code 拒绑 WindowsApps / ClaudeST MSIX 封装
    let claude = find_spec("claude-code").unwrap();
    let claude_msix = tmp
        .path()
        .join("WindowsApps")
        .join("ClaudeST_4.29.0.7")
        .join("claude.exe");
    assert!(is_windows_apps_msix_path(&claude_msix));
    assert!(validate_binary_for_adapter(claude, &claude_msix).is_err());

    // 3. Codex WindowsApps MSIX 路径输出受限预检告警（不拆容器）
    let codex = find_spec("codex-cli").unwrap();
    let codex_msix = tmp
        .path()
        .join("WindowsApps")
        .join("OpenAI.Codex_26.1218.6710.0")
        .join("app")
        .join("resources")
        .join("codex.exe");
    let codex_issues = collect_adapter_preflight_issues(codex, &codex_msix);
    assert!(codex_issues.iter().any(|i| i.code == "CODEX_MSIX_RESTRICTED"));

    // 4. OpenCode CLI 与 Desktop (Electron resources/app.asar) 双形态区分
    let opencode = find_spec("opencode").unwrap();
    let cli_dir = tmp.path().join("opencode-cli");
    let cli_exe = create_fake_binary(&cli_dir, "opencode.exe", b"opencode-cli");
    assert!(!is_opencode_desktop_binary(&cli_exe));

    let desk_dir = tmp.path().join("opencode-desktop");
    let desk_exe = create_fake_binary(&desk_dir, "OpenCode.exe", b"opencode-desktop");
    fs::create_dir_all(desk_dir.join("resources")).unwrap();
    fs::write(desk_dir.join("resources").join("app.asar"), b"asar").unwrap();
    assert!(is_opencode_desktop_binary(&desk_exe));

    let root = tmp.path().join("inst-opencode");
    let mk_rec = |bin: &Path| InstanceRecord {
        instance_id: "inst-oc-1".into(),
        adapter_id: "opencode".into(),
        display_index: 2,
        name: "OpenCode #2".into(),
        root_dir: root.to_string_lossy().into_owned(),
        binary_path: bin.to_string_lossy().into_owned(),
        binary_identity: None,
        custom_args: vec![],
        custom_env: BTreeMap::new(),
        shortcut_path: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        last_launched_at_ms: None,
        last_pid: None,
    };

    let cli_plan = build_launch_plan(opencode, &mk_rec(&cli_exe), None).unwrap();
    assert!(cli_plan.is_terminal_cli);
    assert!(cli_plan.envs.contains_key("XDG_CONFIG_HOME"));
    assert!(cli_plan.envs.contains_key("XDG_DATA_HOME"));
    assert!(!cli_plan.args.iter().any(|a| a.starts_with("--user-data-dir=")));

    let desk_plan = build_launch_plan(opencode, &mk_rec(&desk_exe), None).unwrap();
    assert!(!desk_plan.is_terminal_cli);
    assert!(desk_plan.envs.contains_key("XDG_CONFIG_HOME"));
    assert!(desk_plan.args.iter().any(|a| a.starts_with("--user-data-dir=")));

    // 5. Cursor 实例专属规则挂点对齐 .cursor/rules/axon-rules.mdc
    let cursor = find_spec("cursor").unwrap();
    assert_eq!(cursor.rules_rel, Some(".cursor/rules/axon-rules.mdc"));
}
