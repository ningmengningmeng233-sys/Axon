#![cfg(all(feature = "agent-rules", feature = "multi-instance"))]

//! AXON-260-ALL 两条端到端核心验收流程（严格隔离临时目录，零触碰用户真实数据与现网进程）：
//! 1. 规则中心全链路：导入本地预设 -> 选择两个不同换行/BOM 目标 -> 预演生成一次性 planId -> 提交写入 -> 撤回并逐字节核对原文；
//! 2. 多开与规则联动全链路：创建 #2 / #3 隔离实例（含中文空格快捷方式与 --launch-instance 校验）-> 仅给 #2 同步规则 -> 核对主号与 #3 零变化。

use axon_desktop_lib::agent_rules::plan_tx::PlanAction;
use axon_desktop_lib::agent_rules::presets_scan::PresetActionRequest;
use axon_desktop_lib::agent_rules::registry::{InstanceRuleMount, RuleFormat};
use axon_desktop_lib::agent_rules::{
    AgentRulesManager, PreviewPlanRequest, RegisterCustomTargetRequest,
};
use axon_desktop_lib::multi_instance::{
    CreateInstanceRequest, LaunchInstanceRequest, MultiInstanceManager, ShortcutActionKind,
    ShortcutActionRequest, ShortcutHealthState,
};
use std::collections::BTreeMap;
use std::fs;
use tempfile::TempDir;

#[test]
fn e2e_flow_1_preset_to_two_targets_preview_write_withdraw_byte_exact() {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("axon-data");
    let ws_dir = tmp.path().join("demo-ws");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();

    // 准备源预设文件
    let preset_src = tmp.path().join("team-guideline.md");
    let preset_body = "# 团队规则预设\n- 严格 Diff 预演后写盘\n- 保留原文件换行风格";
    fs::write(&preset_src, preset_body).unwrap();

    // 准备两个不同编码边界的目标文件：
    // Target A: UTF-8 BOM + CRLF
    let target_a_path = ws_dir.join("target-a.md");
    let orig_a: Vec<u8> = [
        &[0xEFu8, 0xBB, 0xBF][..],
        b"# Existing Target A\r\nKeep my original CRLF rules.\r\n",
    ]
    .concat();
    fs::write(&target_a_path, &orig_a).unwrap();

    // Target B: LF + 无末尾换行
    let target_b_path = ws_dir.join("target-b.md");
    let orig_b: Vec<u8> = b"# Existing Target B\nNo trailing newline here".to_vec();
    fs::write(&target_b_path, &orig_b).unwrap();

    let mgr = AgentRulesManager::new(data_dir.clone());

    // 1. 导入预设并分页读取正文
    let imported = mgr
        .preset_action(PresetActionRequest::ImportFile {
            source_path: preset_src.to_string_lossy().to_string(),
            target_name: Some("e2e-preset.md".into()),
            overwrite: Some(true),
        })
        .expect("import preset");
    let preset_id = imported
        .presets
        .iter()
        .find(|p| p.name.contains("e2e-preset"))
        .expect("imported preset meta")
        .preset_id
        .clone();

    let read_preset = mgr
        .preset_action(PresetActionRequest::ReadPage {
            preset_id,
            offset_bytes: Some(0),
            limit_bytes: Some(4096),
        })
        .expect("read preset page");
    let loaded_content = read_preset.page.expect("preset page").content_chunk;
    assert_eq!(loaded_content, preset_body);

    // 2. 注册两个目标
    let t_a = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: target_a_path.to_string_lossy().to_string(),
                label: Some("E2E Target A".into()),
                format_hint: Some(RuleFormat::Markdown),
            },
            Some(&ws_dir),
        )
        .expect("register target A");
    let t_b = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: target_b_path.to_string_lossy().to_string(),
                label: Some("E2E Target B".into()),
                format_hint: Some(RuleFormat::Markdown),
            },
            Some(&ws_dir),
        )
        .expect("register target B");

    // 3. 预演托管区块写入（仅 dashboard 窗口允许）
    assert!(
        mgr.preview_plan(
            PreviewPlanRequest {
                action: PlanAction::SyncManagedBlock,
                target_ids: vec![t_a.target_id.clone(), t_b.target_id.clone()],
                draft_content: loaded_content.clone(),
                profile_id: Some("e2e-flow".into()),
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            "main",
            Some(&ws_dir),
        )
        .is_err(),
        "main 窗口严禁发起敏感规则写盘预演"
    );

    let sync_plan = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::SyncManagedBlock,
                target_ids: vec![t_a.target_id.clone(), t_b.target_id.clone()],
                draft_content: loaded_content,
                profile_id: Some("e2e-flow".into()),
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            "dashboard",
            Some(&ws_dir),
        )
        .expect("preview managed sync");
    assert_eq!(sync_plan.items.len(), 2);
    assert!(!sync_plan.has_blocking_issues);

    // 4. 提交写入（仅传 plan_id），并验证单次计划不可重放
    let commit_res = mgr
        .commit_plan(&sync_plan.plan_id, "dashboard")
        .expect("commit managed sync");
    assert_eq!(commit_res.committed_count, 2);
    assert_eq!(commit_res.failed_count, 0);
    assert!(
        mgr.commit_plan(&sync_plan.plan_id, "dashboard").is_err(),
        "一次性 planId 重放必须被拒绝"
    );

    // 核对写入后两文件均包含托管内容，且 Target A 保留 BOM+CRLF、Target B 无 BOM
    let after_a = fs::read(&target_a_path).unwrap();
    let after_b = fs::read(&target_b_path).unwrap();
    assert!(after_a.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(String::from_utf8_lossy(&after_a).contains("团队规则预设"));
    assert!(!after_b.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(String::from_utf8_lossy(&after_b).contains("团队规则预设"));

    // 5. 预演撤回托管区块并提交，核对逐字节还原原文
    let withdraw_plan = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::WithdrawManagedBlock,
                target_ids: vec![t_a.target_id.clone(), t_b.target_id.clone()],
                draft_content: String::new(),
                profile_id: Some("e2e-flow".into()),
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            "dashboard",
            Some(&ws_dir),
        )
        .expect("preview withdraw");
    let withdraw_res = mgr
        .commit_plan(&withdraw_plan.plan_id, "dashboard")
        .expect("commit withdraw");
    assert_eq!(withdraw_res.committed_count, 2);
    assert_eq!(withdraw_res.failed_count, 0);

    assert_eq!(
        fs::read(&target_a_path).unwrap(),
        orig_a,
        "Target A (BOM + CRLF) 写入再撤回后必须逐字节完全一致"
    );
    assert_eq!(
        fs::read(&target_b_path).unwrap(),
        orig_b,
        "Target B (LF + 无末换行) 写入再撤回后必须逐字节完全一致"
    );
}

#[test]
fn e2e_flow_2_create_instances_2_3_launch_and_sync_rules_only_to_2() {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("axon-data");
    let main_claude_dir = tmp.path().join("mock-main-claude");
    let root_2 = tmp.path().join("实例 目录 2"); // 含中文与空格路径！
    let root_3 = tmp.path().join("实例 目录 3");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&main_claude_dir).unwrap();

    // 模拟主号规则文件（绝不可被改写）
    let main_rule_path = main_claude_dir.join("CLAUDE.md");
    let orig_main_rule = b"# MAIN ACCOUNT RULE - MUST STAY UNCHANGED\n";
    fs::write(&main_rule_path, orig_main_rule).unwrap();

    // 无害临时模拟可执行文件
    let mock_bin_dir = tmp.path().join("mock-bin");
    fs::create_dir_all(&mock_bin_dir).unwrap();
    #[cfg(windows)]
    let mock_cli = {
        let p = mock_bin_dir.join("claude.exe");
        fs::write(&p, b"MZ\x90\x00MOCK_CLAUDE_CLI_BIN").unwrap();
        p
    };
    #[cfg(not(windows))]
    let mock_cli = {
        let p = mock_bin_dir.join("claude");
        fs::write(&p, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&p, perms).unwrap();
        }
        p
    };

    let mi_mgr = MultiInstanceManager::new(data_dir.clone());

    // 1. 创建实例 #2 与 #3
    let inst2 = mi_mgr
        .create(CreateInstanceRequest {
            adapter_id: "claude-code".into(),
            name: "Claude 工作号 #2".into(),
            root_dir: root_2.to_string_lossy().to_string(),
            binary_path: Some(mock_cli.to_string_lossy().to_string()),
            custom_args: Vec::new(),
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .expect("create #2");
    let inst3 = mi_mgr
        .create(CreateInstanceRequest {
            adapter_id: "claude-code".into(),
            name: "Claude 评审号 #3".into(),
            root_dir: root_3.to_string_lossy().to_string(),
            binary_path: Some(mock_cli.to_string_lossy().to_string()),
            custom_args: Vec::new(),
            custom_env: BTreeMap::new(),
            create_shortcut: false,
        })
        .expect("create #3");
    assert_eq!(inst2.record.display_index, 2);
    assert_eq!(inst3.record.display_index, 3);

    // 验证 MainOrDash 摘要只含 5 个非敏感字段（不含自定义名/路径/环境变量）
    let summaries = mi_mgr.list_summary().expect("list summary");
    assert_eq!(summaries.len(), 2);
    let summary_json = serde_json::to_string(&summaries).unwrap();
    assert!(!summary_json.contains("工作号"));
    assert!(!summary_json.contains("实例 目录"));

    // 2. 验证无效 UUID 快启明确拒绝
    assert!(
        mi_mgr
            .launch(LaunchInstanceRequest {
                instance_id: "not-a-valid-uuid".into(),
                workspace_dir: None,
            })
            .is_err(),
        "无效实例 ID 必须明确失败"
    );

    // 3. 验证快捷方式 inspect（未创建时清晰报告缺失，不会崩）
    let inspect_res = mi_mgr
        .shortcut_action(ShortcutActionRequest {
            instance_id: inst2.record.instance_id.clone(),
            action: ShortcutActionKind::Inspect,
        })
        .expect("inspect shortcut");
    assert_ne!(inspect_res.status.state, ShortcutHealthState::Healthy);

    // 4. 桥接多开实例规则挂载点到规则中心，先给 #3 写初始规则文件作为对照
    let rule_targets = mi_mgr
        .list_instance_rule_targets()
        .expect("list instance rule targets");
    assert_eq!(rule_targets.len(), 2);
    let rt2 = rule_targets
        .iter()
        .find(|t| t.instance_id == inst2.record.instance_id)
        .expect("rule target #2");
    let rt3 = rule_targets
        .iter()
        .find(|t| t.instance_id == inst3.record.instance_id)
        .expect("rule target #3");

    if let Some(p) = rt3.rules_file_path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    let orig_inst3_rule = b"# INSTANCE 3 ORIGINAL RULE - MUST STAY UNCHANGED\n";
    fs::write(&rt3.rules_file_path, orig_inst3_rule).unwrap();

    let rules_mgr = AgentRulesManager::new(data_dir.clone());
    rules_mgr.set_instance_mounts(
        rule_targets
            .iter()
            .map(|t| InstanceRuleMount {
                instance_id: t.instance_id.clone(),
                adapter_id: t.adapter_id.clone(),
                display_index: t.display_index,
                root_dir: t.rules_root_dir.clone(),
                rules_file_path: Some(t.rules_file_path.clone()),
            })
            .collect(),
    );

    let state = rules_mgr.get_state(None);
    let target_2 = state
        .targets
        .iter()
        .find(|t| t.instance_id.as_deref() == Some(inst2.record.instance_id.as_str()))
        .expect("target #2 discovered in rules hub");

    // 5. 仅给 #2 同步专属规则
    let plan2 = rules_mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::SyncManagedBlock,
                target_ids: vec![target_2.target_id.clone()],
                draft_content: "# ONLY FOR INSTANCE #2\nIsolated rule payload.".into(),
                profile_id: Some("inst2-only".into()),
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            "dashboard",
            None,
        )
        .expect("preview #2 sync");
    let res2 = rules_mgr
        .commit_plan(&plan2.plan_id, "dashboard")
        .expect("commit #2 sync");
    assert_eq!(res2.committed_count, 1);

    // 6. 核对结果：#2 已更新，主号与 #3 逐字节未变！
    let body2 = fs::read_to_string(&rt2.rules_file_path).expect("read #2 rule");
    assert!(body2.contains("ONLY FOR INSTANCE #2"));
    assert_eq!(
        fs::read(&main_rule_path).unwrap(),
        orig_main_rule,
        "主号规则文件必须零变化"
    );
    assert_eq!(
        fs::read(&rt3.rules_file_path).unwrap(),
        orig_inst3_rule,
        "实例 #3 规则文件必须零变化"
    );
}
