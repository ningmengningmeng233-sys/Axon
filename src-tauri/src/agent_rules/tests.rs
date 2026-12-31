//! 规则与提示词中心全量单元测试（覆盖 P0-04~07 / P1-01~03 / P2-01）。

use super::draft::{DraftCloseAckRequest, DraftStore, DraftSyncRequest, DRAFT_PERSIST_FILENAME};
use super::managed_block::{
    apply_managed_block_in_slice, detect_text_meta, inspect_managed_block,
    withdraw_managed_block_in_slice, EolStyle, ManagedApplyOutcome, ManagedBlockIssue,
    ManagedBlockStatus, RepairSpan, DEFAULT_PROFILE_ID, UTF8_BOM,
};
use super::mdc::{convert_plain_to_mdc, parse_mdc, MdcScope, MdcStatus};
use super::plan_tx::{
    list_backups_for_target, prune_backups_for_target, write_immutable_backup, PlanAction,
    RecoverAction, TestFault, TxItemState, TxStatus, MAX_BACKUPS_PER_TARGET, REQUIRED_PLAN_WINDOW,
};
use super::presets_scan::{
    scan_workspace_bounded, PresetActionRequest, WorkspaceScanRequest, MAX_SCAN_RESULTS,
};
use super::registry::{
    analyze_codex_project_budget, check_claude_relative_imports, deduplicate_physical_writes,
    make_physical_key, parse_gemini_settings_filenames, validate_rule_target_path,
    InstanceRuleMount, LoadStatus, PhysicalWriteCandidate, RuleFormat, TargetScope, CLIENT_SPECS,
    MAX_RULE_FILE_BYTES, WINDSURF_SOFT_BUDGET_BYTES,
};
use super::{AgentRulesManager, PreviewPlanRequest, RegisterCustomTargetRequest};
use crate::crypto_util::sha256_hex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

struct TempSandbox {
    root: PathBuf,
    data_dir: PathBuf,
    home_dir: PathBuf,
    workspace_dir: PathBuf,
}

impl TempSandbox {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "axon_rules_test_{}_{}",
            tag,
            uuid::Uuid::new_v4()
        ));
        let data_dir = root.join("axon_data");
        let home_dir = root.join("user_home");
        let workspace_dir = root.join("workspace");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home_dir).unwrap();
        fs::create_dir_all(&workspace_dir).unwrap();
        Self {
            root,
            data_dir,
            home_dir,
            workspace_dir,
        }
    }

    fn manager(&self) -> AgentRulesManager {
        AgentRulesManager::new(self.data_dir.clone()).with_home_dir_override(self.home_dir.clone())
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// =========================================================================
// 1. Managed block fidelity, anomaly blocking & manual repair (P0-05)
// =========================================================================

#[test]
fn managed_block_roundtrip_preserves_bom_mixed_eol_and_no_trailing_newline() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("bom_only", UTF8_BOM.to_vec()),
        ("lf_no_trailing", b"# Title\nkeep line".to_vec()),
        ("crlf_no_trailing", b"# Title\r\nkeep line".to_vec()),
        ("mixed_eol_with_trailing", b"line1\r\nline2\nline3\r\n".to_vec()),
        (
            "bom_mixed_no_trailing",
            [UTF8_BOM, b"first\r\nsecond\nlast_no_eol".as_slice()].concat(),
        ),
        (
            "bom_crlf_with_trailing",
            [UTF8_BOM, b"header\r\nbody\r\n".as_slice()].concat(),
        ),
    ];

    for (name, original) in cases {
        let applied = match apply_managed_block_in_slice(
            &original,
            0,
            DEFAULT_PROFILE_ID,
            "Rule A\nRule B",
            None,
        )
        .expect("apply managed block")
        {
            ManagedApplyOutcome::Ready(b) => b,
            ManagedApplyOutcome::Conflict(c) => {
                panic!("unexpected conflict on case {}: {:?}", name, c)
            }
        };

        let report = inspect_managed_block(&applied, DEFAULT_PROFILE_ID).unwrap();
        assert_eq!(report.status, ManagedBlockStatus::Valid, "case {}", name);

        // Update block in place, then withdraw and assert exact byte-for-byte identity with original.
        let updated = match apply_managed_block_in_slice(
            &applied,
            0,
            DEFAULT_PROFILE_ID,
            "Rule A updated\nRule C",
            None,
        )
        .unwrap()
        {
            ManagedApplyOutcome::Ready(b) => b,
            ManagedApplyOutcome::Conflict(c) => {
                panic!("unexpected update conflict on case {}: {:?}", name, c)
            }
        };

        let withdrawn = match withdraw_managed_block_in_slice(&updated, 0, DEFAULT_PROFILE_ID)
            .unwrap()
        {
            ManagedApplyOutcome::Ready(b) => b,
            ManagedApplyOutcome::Conflict(c) => {
                panic!("unexpected withdraw conflict on case {}: {:?}", name, c)
            }
        };

        assert_eq!(
            withdrawn, original,
            "withdraw did not restore original bytes identically for case {}",
            name
        );
    }

    let meta = detect_text_meta(&[UTF8_BOM, b"a\r\nb\nc".as_slice()].concat()).unwrap();
    assert!(meta.has_bom);
    assert_eq!(meta.eol_style, EolStyle::Mixed);
    assert!(!meta.has_trailing_newline);
}

#[test]
fn managed_block_blocks_missing_end_missing_begin_duplicate_nested_fence_drift_and_repairs() {
    let valid_sha = sha256_hex(b"hello");

    // Missing end
    let missing_end = format!(
        "head\n<!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{}\" -->\nhello\n",
        valid_sha
    );
    let r = inspect_managed_block(missing_end.as_bytes(), DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(r.status, ManagedBlockStatus::Corrupted);
    assert_eq!(r.issue, Some(ManagedBlockIssue::MissingEnd));

    // Missing begin
    let missing_begin = "head\n<!-- axon-rules:end id=\"default\" -->\n";
    let r = inspect_managed_block(missing_begin.as_bytes(), DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(r.status, ManagedBlockStatus::Corrupted);
    assert_eq!(r.issue, Some(ManagedBlockIssue::MissingBegin));

    // Nested block
    let nested = format!(
        "<!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{s}\" -->\n\
         <!-- axon-rules:begin id=\"inner\" ver=\"1\" sha256=\"{s}\" -->\n\
         <!-- axon-rules:end id=\"inner\" -->\n\
         <!-- axon-rules:end id=\"default\" -->\n",
        s = valid_sha
    );
    let r = inspect_managed_block(nested.as_bytes(), DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(r.status, ManagedBlockStatus::Corrupted);
    assert_eq!(r.issue, Some(ManagedBlockIssue::NestedBlock));

    // Duplicate ID
    let dup = format!(
        "<!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{s}\" -->\nhello\n<!-- axon-rules:end id=\"default\" -->\n\
         <!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{s}\" -->\nhello\n<!-- axon-rules:end id=\"default\" -->\n",
        s = valid_sha
    );
    let r = inspect_managed_block(dup.as_bytes(), DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(r.status, ManagedBlockStatus::Corrupted);
    assert_eq!(r.issue, Some(ManagedBlockIssue::DuplicateId));

    // Markdown fence ambiguity
    let fenced = format!(
        "```markdown\n<!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{}\" -->\n```\n",
        valid_sha
    );
    let r = inspect_managed_block(fenced.as_bytes(), DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(r.status, ManagedBlockStatus::Corrupted);
    assert_eq!(r.issue, Some(ManagedBlockIssue::FenceAmbiguity));

    // History drift (user manually modified block content)
    let drifted = format!(
        "top\n<!-- axon-rules:begin id=\"default\" ver=\"1\" sha256=\"{}\" -->\nhand edited!\n<!-- axon-rules:end id=\"default\" -->\n",
        valid_sha
    );
    let conflict = match apply_managed_block_in_slice(
        drifted.as_bytes(),
        0,
        DEFAULT_PROFILE_ID,
        "new draft",
        None,
    )
    .unwrap()
    {
        ManagedApplyOutcome::Conflict(c) => c,
        ManagedApplyOutcome::Ready(_) => panic!("expected drift conflict"),
    };
    assert_eq!(conflict.issue, ManagedBlockIssue::HistoryDrift);
    assert!(conflict.baseline.is_some());
    assert!(conflict.disk.contains("hand edited!"));
    assert_eq!(conflict.draft, "new draft");
    let span: RepairSpan = conflict.suggested_span.expect("suggested span present");

    // Manual repair with user-confirmed span succeeds and yields a valid block
    let repaired = match apply_managed_block_in_slice(
        drifted.as_bytes(),
        0,
        DEFAULT_PROFILE_ID,
        "new draft",
        Some(span),
    )
    .unwrap()
    {
        ManagedApplyOutcome::Ready(b) => b,
        ManagedApplyOutcome::Conflict(c) => panic!("repair should succeed: {:?}", c),
    };
    let post = inspect_managed_block(&repaired, DEFAULT_PROFILE_ID).unwrap();
    assert_eq!(post.status, ManagedBlockStatus::Valid);
    assert!(String::from_utf8(repaired).unwrap().starts_with("top\n"));
}

// =========================================================================
// 2. Registry, Path Security, Physical Deduplication & Conflicts (P0-04)
// =========================================================================

#[test]
fn registry_covers_15_plus_clients_and_isolates_workspace_from_instances() {
    assert!(CLIENT_SPECS.len() >= 14);
    let sb = TempSandbox::new("registry_scope");
    let mgr = sb.manager();
    let inst_root = sb.root.join("inst_zcode_2");
    fs::create_dir_all(inst_root.join(".zcode")).unwrap();

    mgr.set_instance_mounts(vec![InstanceRuleMount {
        instance_id: "inst-uuid-2".into(),
        adapter_id: "zcode".into(),
        display_index: 2,
        root_dir: inst_root.clone(),
        rules_file_path: None,
    }]);

    let state = mgr.get_state(Some(&sb.workspace_dir));
    // Every workspace target MUST NOT be tagged as instance-exclusive.
    for t in state
        .targets
        .iter()
        .filter(|t| t.scope == TargetScope::Workspace)
    {
        assert!(
            t.instance_id.is_none(),
            "shared workspace target {} must never be marked instance-exclusive",
            t.target_id
        );
    }
    let inst_t = state
        .targets
        .iter()
        .find(|t| t.target_id == "instance:inst-uuid-2")
        .expect("instance rule target registered");
    assert_eq!(inst_t.scope, TargetScope::Instance);
    assert_eq!(inst_t.instance_id.as_deref(), Some("inst-uuid-2"));

    let windsurf_t = state
        .targets
        .iter()
        .find(|t| t.client_id == "windsurf")
        .expect("windsurf target present");
    assert_eq!(windsurf_t.soft_budget_bytes, WINDSURF_SOFT_BUDGET_BYTES);

    let cursor_t = state
        .targets
        .iter()
        .find(|t| t.client_id == "cursor")
        .expect("cursor target present");
    assert_eq!(cursor_t.format, RuleFormat::Mdc);
}

#[test]
fn path_guard_blocks_ads_traversal_protected_paths_and_oversized_files() {
    let sb = TempSandbox::new("path_guard");

    // NTFS ADS colon stream
    let ads_path = sb.workspace_dir.join("AGENTS.md:hidden");
    assert!(validate_rule_target_path(&ads_path, &sb.data_dir, false, false).is_err());

    // Traversal `..`
    let trav = sb.workspace_dir.join("..").join("escape.md");
    assert!(validate_rule_target_path(&trav, &sb.data_dir, false, false).is_err());

    // Protected Axon data_dir
    let in_data = sb.data_dir.join("agent_rules_draft.md");
    assert!(validate_rule_target_path(&in_data, &sb.data_dir, false, false).is_err());

    // Protected .axon / .lingo directories
    let in_axon = sb.workspace_dir.join(".axon").join("rules.md");
    assert!(validate_rule_target_path(&in_axon, &sb.data_dir, false, false).is_err());
    let in_lingo = sb.workspace_dir.join(".lingo").join("rules.md");
    assert!(validate_rule_target_path(&in_lingo, &sb.data_dir, false, false).is_err());

    // Reserved Windows device name
    let reserved = sb.workspace_dir.join("CON.md");
    assert!(validate_rule_target_path(&reserved, &sb.data_dir, false, false).is_err());

    // Disallowed extension
    let exe_path = sb.workspace_dir.join("evil.exe");
    assert!(validate_rule_target_path(&exe_path, &sb.data_dir, false, false).is_err());

    // Oversized (> 512 KiB) draft rejected by preview_plan
    let mgr = sb.manager();
    let valid_file = sb.workspace_dir.join("custom.md");
    fs::write(&valid_file, "ok").unwrap();
    let custom = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: valid_file.to_string_lossy().into_owned(),
                label: Some("Custom".into()),
                format_hint: None,
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let oversized = "x".repeat(MAX_RULE_FILE_BYTES + 1);
    let err = mgr.preview_plan(
        PreviewPlanRequest {
            action: PlanAction::FullMirror,
            target_ids: vec![custom.target_id],
            draft_content: oversized,
            profile_id: None,
            repair_span: None,
            mdc_description: None,
            mdc_globs: None,
            mdc_always_apply: None,
        },
        REQUIRED_PLAN_WINDOW,
        Some(&sb.workspace_dir),
    );
    assert!(err.is_err());
}

#[test]
fn physical_deduplication_merges_three_aliases_and_aborts_on_content_conflict() {
    let sb = TempSandbox::new("phys_dedup");
    let real_file = sb.workspace_dir.join("AGENTS.md");
    fs::write(&real_file, "original").unwrap();

    // Alias 1: canonical path
    let norm1 = validate_rule_target_path(&real_file, &sb.data_dir, false, false).unwrap();

    // Alias 2: verbatim `\\?\` prefix (on Windows) or redundant slash form
    let verbatim_str = if cfg!(windows) {
        format!(r"\\?\{}", norm1.canonical_path.display())
    } else {
        format!("{}/./AGENTS.md", sb.workspace_dir.display())
    };
    let norm2 =
        validate_rule_target_path(Path::new(&verbatim_str), &sb.data_dir, false, false).unwrap();

    // Alias 3: Windows case variant or symlink pointing to the same file
    let alias3_path = if cfg!(windows) {
        PathBuf::from(norm1.canonical_path.to_string_lossy().to_ascii_uppercase())
    } else {
        let link = sb.workspace_dir.join("agents_alias.md");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_file, &link).unwrap();
        }
        link
    };
    let norm3 = validate_rule_target_path(&alias3_path, &sb.data_dir, false, false).unwrap();

    assert_eq!(norm1.physical_key, norm2.physical_key);
    assert_eq!(norm1.physical_key, norm3.physical_key);

    let same_bytes = b"unified content".to_vec();
    let same_sha = sha256_hex(&same_bytes);
    let deduped = deduplicate_physical_writes(vec![
        PhysicalWriteCandidate {
            target_id: "t1".into(),
            canonical_path: norm1.canonical_path.clone(),
            physical_key: norm1.physical_key.clone(),
            final_bytes: same_bytes.clone(),
            final_sha256: same_sha.clone(),
        },
        PhysicalWriteCandidate {
            target_id: "t2".into(),
            canonical_path: norm2.canonical_path.clone(),
            physical_key: norm2.physical_key.clone(),
            final_bytes: same_bytes.clone(),
            final_sha256: same_sha.clone(),
        },
        PhysicalWriteCandidate {
            target_id: "t3".into(),
            canonical_path: norm3.canonical_path.clone(),
            physical_key: norm3.physical_key.clone(),
            final_bytes: same_bytes,
            final_sha256: same_sha,
        },
    ])
    .unwrap();
    assert_eq!(deduped.len(), 1);
    assert_eq!(deduped[0].target_ids, vec!["t1", "t2", "t3"]);

    // Divergent content for the same physical file -> error (zero writes).
    let conflict = deduplicate_physical_writes(vec![
        PhysicalWriteCandidate {
            target_id: "t1".into(),
            canonical_path: norm1.canonical_path.clone(),
            physical_key: norm1.physical_key.clone(),
            final_bytes: b"content A".to_vec(),
            final_sha256: sha256_hex(b"content A"),
        },
        PhysicalWriteCandidate {
            target_id: "t2".into(),
            canonical_path: norm2.canonical_path,
            physical_key: norm2.physical_key,
            final_bytes: b"content B".to_vec(),
            final_sha256: sha256_hex(b"content B"),
        },
    ]);
    assert!(conflict.is_err());
    assert_eq!(fs::read(&real_file).unwrap(), b"original");
}

// =========================================================================
// 3. PlanStore, Backup Retention, Restore Snapshot & Batch Recovery (P0-06 / P1-02 / P1-03)
// =========================================================================

#[test]
fn plan_store_rejects_wrong_window_expiry_replay_external_edit_preempt_and_backup_failure() {
    let sb = TempSandbox::new("plan_guards");
    let mgr = sb.manager();
    let f1 = sb.workspace_dir.join("a.md");
    let f2 = sb.workspace_dir.join("new_file.md");
    fs::write(&f1, "initial-a").unwrap();

    let t1 = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: f1.to_string_lossy().into_owned(),
                label: Some("A".into()),
                format_hint: None,
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let t2 = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: f2.to_string_lossy().into_owned(),
                label: Some("New".into()),
                format_hint: None,
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();

    // Wrong window rejected on preview
    let wrong_win = mgr.preview_plan(
        PreviewPlanRequest {
            action: PlanAction::FullMirror,
            target_ids: vec![t1.target_id.clone()],
            draft_content: "next".into(),
            profile_id: None,
            repair_span: None,
            mdc_description: None,
            mdc_globs: None,
            mdc_always_apply: None,
        },
        "main",
        Some(&sb.workspace_dir),
    );
    assert!(wrong_win.is_err());

    // Expired plan rejected
    let p_exp = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t1.target_id.clone()],
                draft_content: "next".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    mgr.plan_store_for_test().force_expire_plan(&p_exp.plan_id);
    assert!(mgr.commit_plan(&p_exp.plan_id, REQUIRED_PLAN_WINDOW).is_err());
    assert_eq!(fs::read(&f1).unwrap(), b"initial-a");

    // External modification detected and rejected with zero write
    let p_ext = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t1.target_id.clone()],
                draft_content: "from-plan".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    fs::write(&f1, "external-change").unwrap();
    assert!(mgr.commit_plan(&p_ext.plan_id, REQUIRED_PLAN_WINDOW).is_err());
    assert_eq!(fs::read(&f1).unwrap(), b"external-change");

    // Preempted creation (target did not exist during preview, created before commit) rejected
    let p_pre = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t2.target_id.clone()],
                draft_content: "brand-new".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    fs::write(&f2, "preempted-by-other-app").unwrap();
    assert!(mgr.commit_plan(&p_pre.plan_id, REQUIRED_PLAN_WINDOW).is_err());
    assert_eq!(fs::read(&f2).unwrap(), b"preempted-by-other-app");

    // Backup failure -> target untouched
    let p_bak_fail = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t1.target_id.clone()],
                draft_content: "should-not-write".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    mgr.plan_store_for_test()
        .set_test_fault(Some(TestFault::FailBackupAtItem(0)));
    let res_bf = mgr
        .commit_plan(&p_bak_fail.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    mgr.plan_store_for_test().set_test_fault(None);
    assert_eq!(res_bf.status, TxStatus::PartialFailure);
    assert_eq!(res_bf.committed_count, 0);
    assert_eq!(fs::read(&f1).unwrap(), b"external-change");

    // Valid commit succeeds once, then replay is strictly rejected
    let p_ok = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t1.target_id.clone()],
                draft_content: "committed-v1".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let ok = mgr
        .commit_plan(&p_ok.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    assert!(ok.single_file_atomic);
    assert_eq!(fs::read(&f1).unwrap(), b"committed-v1");
    assert!(mgr.commit_plan(&p_ok.plan_id, REQUIRED_PLAN_WINDOW).is_err());

    // After verified commit, read_target reports LoadStatus::Written
    let read_back = mgr
        .read_target(&t1.target_id, Some(&sb.workspace_dir))
        .unwrap();
    assert_eq!(read_back.load_status, LoadStatus::Written);
}

#[test]
fn batch_tx_item2_failure_stops_item3_and_recovery_never_rolls_back_externally_modified_item1() {
    let sb = TempSandbox::new("batch_tx");
    let mgr = sb.manager();
    let f1 = sb.workspace_dir.join("one.md");
    let f2 = sb.workspace_dir.join("two.md");
    let f3 = sb.workspace_dir.join("three.md");
    fs::write(&f1, "orig-1").unwrap();
    fs::write(&f2, "orig-2").unwrap();
    fs::write(&f3, "orig-3").unwrap();

    let mut tids = Vec::new();
    for (p, lbl) in [(&f1, "1"), (&f2, "2"), (&f3, "3")] {
        let t = mgr
            .register_custom_target(
                RegisterCustomTargetRequest {
                    path: p.to_string_lossy().into_owned(),
                    label: Some(lbl.into()),
                    format_hint: None,
                },
                Some(&sb.workspace_dir),
            )
            .unwrap();
        tids.push(t.target_id);
    }

    let plan = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: tids.clone(),
                draft_content: "batch-v2".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();

    mgr.plan_store_for_test()
        .set_test_fault(Some(TestFault::FailWriteAtItem(1)));
    let commit = mgr
        .commit_plan(&plan.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    mgr.plan_store_for_test().set_test_fault(None);

    assert!(commit.partial_success);
    assert_eq!(commit.committed_count, 1);
    assert_eq!(commit.failed_count, 1);
    assert_eq!(commit.pending_count, 1);
    assert_eq!(commit.items[0].state, TxItemState::Committed);
    assert_eq!(commit.items[1].state, TxItemState::Failed);
    assert_eq!(commit.items[2].state, TxItemState::Pending);

    // Item 1 written, item 2 untouched, item 3 NEVER written!
    assert_eq!(fs::read(&f1).unwrap(), b"batch-v2");
    assert_eq!(fs::read(&f2).unwrap(), b"orig-2");
    assert_eq!(fs::read(&f3).unwrap(), b"orig-3");

    // External user modifies item 1 before recovery -> RollbackSafe MUST NOT overwrite item 1!
    fs::write(&f1, "user-external-edit-on-item-1").unwrap();
    let rec = mgr
        .recover_transaction(&commit.tx_id, RecoverAction::RollbackSafe)
        .unwrap();
    assert_eq!(rec.rolled_back_count, 0);
    assert_eq!(rec.skipped_external_modified_count, 1);
    assert_eq!(
        rec.items[0].state,
        TxItemState::RollbackSkippedExternalModified
    );
    assert_eq!(fs::read(&f1).unwrap(), b"user-external-edit-on-item-1");

    // Now test clean RollbackSafe when item 1 was NOT externally modified.
    let plan2 = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: tids,
                draft_content: "batch-v3".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    mgr.plan_store_for_test()
        .set_test_fault(Some(TestFault::FailWriteAtItem(1)));
    let commit2 = mgr
        .commit_plan(&plan2.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    mgr.plan_store_for_test().set_test_fault(None);
    assert_eq!(fs::read(&f1).unwrap(), b"batch-v3");

    let rec2 = mgr
        .recover_transaction(&commit2.tx_id, RecoverAction::RollbackSafe)
        .unwrap();
    assert_eq!(rec2.rolled_back_count, 1);
    assert_eq!(fs::read(&f1).unwrap(), b"user-external-edit-on-item-1");
}

#[test]
fn backups_same_second_unique_retention_30_protects_open_tx_and_restore_creates_pre_snapshot() {
    let sb = TempSandbox::new("backup_retention");
    let mgr = sb.manager();
    let file = sb.workspace_dir.join("hist.md");
    fs::write(&file, "v0").unwrap();
    let t = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: file.to_string_lossy().into_owned(),
                label: Some("Hist".into()),
                format_hint: None,
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();

    // Create an open partial-failure transaction referencing the earliest backup snapshot.
    let p_open = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t.target_id.clone()],
                draft_content: "open-tx".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    mgr.plan_store_for_test()
        .set_test_fault(Some(TestFault::FailWriteAtItem(0)));
    let open_res = mgr
        .commit_plan(&p_open.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    mgr.plan_store_for_test().set_test_fault(None);
    let protected_bid = open_res.items[0]
        .backup_id
        .clone()
        .expect("backup recorded before write failure");

    // Rapidly create 35 snapshots within the same second -> all unique by monotonic seq.
    let pkey = make_physical_key(Path::new(&t.path));
    let mut ids = std::collections::HashSet::new();
    for i in 1..=35 {
        let entry = write_immutable_backup(&sb.data_dir, &pkey, format!("snap-{}", i).as_bytes())
            .unwrap();
        assert!(ids.insert(entry.backup_id), "duplicate same-second backup id");
    }
    let _ = prune_backups_for_target(&sb.data_dir, &pkey).unwrap();
    let listed = list_backups_for_target(&sb.data_dir, &pkey);
    // 30 newest + 1 protected open-tx snapshot = 31 retained.
    assert_eq!(listed.len(), MAX_BACKUPS_PER_TARGET + 1);
    assert!(
        listed
            .iter()
            .any(|b| b.backup_id == protected_bid && b.protected_by_open_tx),
        "open transaction snapshot must be protected from pruning"
    );

    // Preview & commit restore: must save a pre-restore snapshot of current disk before restoring.
    fs::write(&file, "current-before-restore").unwrap();
    let pre_restore_sha = sha256_hex(b"current-before-restore");
    let restore_plan = mgr
        .preview_restore(
            &t.target_id,
            &protected_bid,
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let _ = mgr
        .commit_plan(&restore_plan.plan_id, REQUIRED_PLAN_WINDOW)
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"v0");

    // Dismiss open tx so subsequent prune works normally, and verify pre-restore snapshot exists.
    let _ = mgr
        .recover_transaction(&open_res.tx_id, RecoverAction::Dismiss)
        .unwrap();
    let after_list = mgr
        .list_backups(&t.target_id, Some(&sb.workspace_dir))
        .unwrap();
    assert!(after_list.len() <= MAX_BACKUPS_PER_TARGET);
    assert!(
        after_list.iter().any(|b| b.sha256 == pre_restore_sha),
        "restore must save a snapshot of current disk content before restoring"
    );
}

// =========================================================================
// 4. MDC Lossless Frontmatter & Ambiguity Blocking (P2-01 / Decision 7)
// =========================================================================

#[test]
fn mdc_preserves_frontmatter_bytes_comments_unknown_keys_and_blocks_ambiguous_yaml() {
    let raw_mdc = [
        UTF8_BOM,
        b"---\r\n# keep comment\r\ncustomKey: keep-me\r\ndescription: \"Rust rules\"\r\nglobs:\r\n  - \"**/*.rs\"\r\nalwaysApply: false\r\n---\r\nBody line\r\n".as_slice(),
    ]
    .concat();
    let parsed = parse_mdc(&raw_mdc).unwrap();
    assert_eq!(parsed.status, MdcStatus::Valid);
    assert_eq!(parsed.scope, MdcScope::AutoAttached);
    assert_eq!(parsed.description.as_deref(), Some("Rust rules"));
    assert_eq!(parsed.globs, vec!["**/*.rs"]);
    assert_eq!(parsed.always_apply, Some(false));
    assert_eq!(parsed.unknown_keys, vec!["customKey"]);

    // Applying a managed block preserves the Frontmatter header byte-for-byte.
    let fm_slice = &raw_mdc[..parsed.body_start_byte];
    let updated = match apply_managed_block_in_slice(
        &raw_mdc,
        parsed.body_start_byte,
        DEFAULT_PROFILE_ID,
        "Synced rule",
        None,
    )
    .unwrap()
    {
        ManagedApplyOutcome::Ready(b) => b,
        ManagedApplyOutcome::Conflict(c) => panic!("unexpected conflict: {:?}", c),
    };
    assert!(
        updated.starts_with(fm_slice),
        "MDC frontmatter bytes/comments/order/BOM/CRLF must be preserved verbatim"
    );

    // Duplicate key -> Unanalyzable
    let dup_mdc = b"---\nalwaysApply: true\nalwaysApply: false\n---\nbody\n";
    assert_eq!(parse_mdc(dup_mdc).unwrap().status, MdcStatus::Unanalyzable);

    // Complex multiline block scalar -> Unanalyzable
    let multi_mdc = b"---\ndescription: |\n  line1\n  line2\nalwaysApply: false\n---\nbody\n";
    assert_eq!(parse_mdc(multi_mdc).unwrap().status, MdcStatus::Unanalyzable);

    // Undetermined scope (no alwaysApply and no globs) -> Unanalyzable
    let undetermined = b"---\ndescription: ambiguous\n---\nbody\n";
    assert_eq!(
        parse_mdc(undetermined).unwrap().status,
        MdcStatus::Unanalyzable
    );

    // Explicit conversion never forces alwaysApply: true by default.
    let converted = convert_plain_to_mdc(b"Plain body\n", Some("Demo"), &[], false).unwrap();
    let conv_str = String::from_utf8(converted).unwrap();
    assert!(conv_str.contains("alwaysApply: false"));
    assert!(!conv_str.contains("alwaysApply: true"));

    // End-to-end: preview_plan on unanalyzable .mdc marks blocking issue and commit_plan refuses write.
    let sb = TempSandbox::new("mdc_block_e2e");
    let mgr = sb.manager();
    let bad_mdc = sb.workspace_dir.join("broken.mdc");
    fs::write(&bad_mdc, dup_mdc).unwrap();
    let t = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: bad_mdc.to_string_lossy().into_owned(),
                label: Some("Broken MDC".into()),
                format_hint: Some(RuleFormat::Mdc),
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let plan = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::SyncManagedBlock,
                target_ids: vec![t.target_id],
                draft_content: "try write".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    assert!(plan.has_blocking_issues);
    assert!(mgr.commit_plan(&plan.plan_id, REQUIRED_PLAN_WINDOW).is_err());
    assert_eq!(fs::read(&bad_mdc).unwrap(), dup_mdc);
}

// =========================================================================
// 5. Codex Override, Gemini context.fileName & Claude @import (P2-01)
// =========================================================================

#[test]
fn codex_override_gemini_settings_and_claude_relative_import_checks() {
    let sb = TempSandbox::new("loaders");

    // Codex override + merged project budget
    let sub = sb.workspace_dir.join("pkg");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sb.workspace_dir.join("AGENTS.md"), "root-rule").unwrap();
    fs::write(sub.join("AGENTS.md"), "sub-base").unwrap();
    fs::write(sub.join("AGENTS.override.md"), "sub-override-longer").unwrap();

    let budget = analyze_codex_project_budget(&sb.workspace_dir, &sub.join("AGENTS.md"));
    assert!(budget.target_shadowed_by_override);
    assert_eq!(budget.active_files.len(), 2);
    assert_eq!(
        budget.total_bytes,
        "root-rule".len() + "sub-override-longer".len()
    );

    // Gemini CLI: context.fileName string & array; legacy contextFileName gated by compat flag
    let single_val = serde_json::json!({ "context": { "fileName": "MY_AGENT.md" } });
    let c1 = parse_gemini_settings_filenames(&single_val, false);
    assert_eq!(c1.file_names, vec!["MY_AGENT.md"]);
    assert!(!c1.used_legacy_compat);

    let array_val = serde_json::json!({ "context": { "fileName": ["A.md", "B.md"] } });
    let c2 = parse_gemini_settings_filenames(&array_val, false);
    assert_eq!(c2.file_names, vec!["A.md", "B.md"]);

    let legacy_only = serde_json::json!({ "contextFileName": "OLD_GEMINI.md" });
    let c3_strict = parse_gemini_settings_filenames(&legacy_only, false);
    assert_eq!(c3_strict.file_names, vec!["GEMINI.md"]);
    let c3_compat = parse_gemini_settings_filenames(&legacy_only, true);
    assert_eq!(c3_compat.file_names, vec!["OLD_GEMINI.md"]);
    assert!(c3_compat.used_legacy_compat);

    // Claude @relative/path existence check (no expansion, blocks escape outside authorized root)
    let docs_dir = sb.workspace_dir.join("docs");
    fs::create_dir_all(&docs_dir).unwrap();
    fs::write(docs_dir.join("style.md"), "SECRET_NEVER_EXPANDED").unwrap();
    let claude_doc = sb.workspace_dir.join("CLAUDE.md");
    let claude_text = "See @docs/style.md and @docs/missing.md and @../../etc/passwd\n";
    fs::write(&claude_doc, claude_text).unwrap();

    let imports = check_claude_relative_imports(
        &claude_doc,
        claude_text,
        &sb.workspace_dir,
        &sb.data_dir,
    );
    assert_eq!(imports.len(), 3);
    assert!(imports[0].exists);
    assert_eq!(imports[0].status, "exists_verified_no_expansion");
    assert!(!imports[1].exists);
    assert_eq!(imports[1].status, "missing");
    assert!(!imports[2].exists);
    assert_eq!(imports[2].status, "blocked_outside_authorized_root");
}

// =========================================================================
// 6. Local Presets & Bounded Cancellable Workspace Scan (P1-01)
// =========================================================================

#[test]
fn presets_pagination_and_workspace_scan_limits_depth_skip_timeout_cancel() {
    let sb = TempSandbox::new("presets_scan");
    let mgr = sb.manager();

    // Default prompts dir starts empty (never ships private prompts).
    let list0 = mgr.preset_action(PresetActionRequest::List).unwrap();
    assert!(list0.presets.is_empty());

    // Save a UTF-8 Chinese preset and read paginated chunks safely.
    let body = "智枢规则预设正文：第一段。\n第二段内容。".repeat(20);
    let saved = mgr
        .preset_action(PresetActionRequest::SaveAs {
            file_name: "demo.md".into(),
            content: body.clone(),
            dir_path: None,
            overwrite: Some(true),
        })
        .unwrap();
    let pid = saved.item.expect("saved item").preset_id;

    let mut reassembled = String::new();
    let mut offset = 0usize;
    loop {
        let resp = mgr
            .preset_action(PresetActionRequest::ReadPage {
                preset_id: pid.clone(),
                offset_bytes: Some(offset),
                limit_bytes: Some(31), // intentionally odd to test UTF-8 char boundary clamping
            })
            .unwrap();
        let page = resp.page.expect("page payload");
        reassembled.push_str(&page.content_chunk);
        offset = page.next_offset;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(reassembled, body);

    // Workspace scan: depth limit, skipped dirs, 200-item cap, timeout, and AtomicBool cancel.
    let scan_root = sb.workspace_dir.join("scan_tree");
    fs::create_dir_all(scan_root.join("node_modules")).unwrap();
    fs::create_dir_all(scan_root.join(".git")).unwrap();
    fs::create_dir_all(scan_root.join("target")).unwrap();
    fs::create_dir_all(scan_root.join("dist")).unwrap();
    fs::create_dir_all(scan_root.join(".venv")).unwrap();
    for skip in ["node_modules", ".git", "target", "dist", ".venv"] {
        fs::write(scan_root.join(skip).join("AGENTS.md"), "must-skip").unwrap();
    }
    // Depth 0 and depth 4 (exceeds default depth 3)
    fs::write(scan_root.join("AGENTS.md"), "root").unwrap();
    let deep = scan_root.join("a").join("b").join("c").join("d");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("AGENTS.md"), "too-deep").unwrap();

    let res = mgr
        .scan_workspace(WorkspaceScanRequest {
            roots: vec![scan_root.to_string_lossy().into_owned()],
            max_depth: None, // default 3
            scan_id: "scan-1".into(),
        })
        .unwrap();
    assert_eq!(res.items.len(), 1);
    assert!(!res.items[0].write_authorized);
    assert!(res.items[0].path.ends_with("AGENTS.md"));

    // Cancellation via AtomicBool
    let pre_cancelled = AtomicBool::new(true);
    let cancel_res = scan_workspace_bounded(
        &WorkspaceScanRequest {
            roots: vec![scan_root.to_string_lossy().into_owned()],
            max_depth: Some(5),
            scan_id: "scan-cancel".into(),
        },
        &sb.data_dir,
        &pre_cancelled,
        5_000,
    )
    .unwrap();
    assert!(cancel_res.cancelled);

    // Timeout via 0ms deadline
    let not_cancelled = AtomicBool::new(false);
    let timeout_res = scan_workspace_bounded(
        &WorkspaceScanRequest {
            roots: vec![scan_root.to_string_lossy().into_owned()],
            max_depth: Some(5),
            scan_id: "scan-timeout".into(),
        },
        &sb.data_dir,
        &not_cancelled,
        0,
    )
    .unwrap();
    assert!(timeout_res.timed_out);

    // 200-item truncation
    let many_dir = scan_root.join(".agents").join("rules");
    fs::create_dir_all(&many_dir).unwrap();
    for i in 0..210 {
        fs::write(many_dir.join(format!("r_{:03}.md", i)), "rule").unwrap();
    }
    let cap_res = scan_workspace_bounded(
        &WorkspaceScanRequest {
            roots: vec![scan_root.to_string_lossy().into_owned()],
            max_depth: Some(5),
            scan_id: "scan-cap".into(),
        },
        &sb.data_dir,
        &not_cancelled,
        5_000,
    )
    .unwrap();
    assert!(cap_res.truncated_by_limit);
    assert_eq!(cap_res.items.len(), MAX_SCAN_RESULTS);
    assert!(cap_res.items.iter().all(|it| !it.write_authorized));

    // Add external preset dir, confirm external file cannot be deleted, then remove dir & delete managed preset.
    let ext_dir = sb.root.join("ext_presets");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(ext_dir.join("external.md"), "ext-body").unwrap();
    let after_add = mgr
        .preset_action(PresetActionRequest::AddDir {
            dir_path: ext_dir.to_string_lossy().into_owned(),
        })
        .unwrap();
    let ext_preset = after_add
        .presets
        .iter()
        .find(|p| p.name == "external.md")
        .expect("external preset listed");
    assert!(mgr
        .preset_action(PresetActionRequest::Delete {
            preset_id: ext_preset.preset_id.clone(),
        })
        .is_err());
    let _ = mgr
        .preset_action(PresetActionRequest::RemoveDir {
            dir_path: ext_dir.to_string_lossy().into_owned(),
        })
        .unwrap();
    let del_managed = mgr
        .preset_action(PresetActionRequest::Delete { preset_id: pid })
        .unwrap();
    assert!(del_managed.presets.is_empty());
}

// =========================================================================
// 7. Draft Monotonic Versioning, Persistence Toggle & Nav Token (P0-07 / Decisions 5 & 6)
// =========================================================================

#[test]
fn draft_monotonic_versions_persistence_toggle_reclaim_guard_and_nav_hint() {
    let sb = TempSandbox::new("drafts");
    let mgr = sb.manager();

    // Default: in-memory only, NO plaintext file on disk.
    let s1 = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 2,
            content: "version-2-content".into(),
            dirty: true,
            ime_composing: false,
            persist_enabled: None,
        })
        .unwrap();
    assert!(s1.accepted);
    assert!(mgr.has_protected_draft());
    assert!(!sb.data_dir.join(DRAFT_PERSIST_FILENAME).exists());

    // Stale version 1 MUST NOT overwrite version 2 or clear dirty flag.
    let stale = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 1,
            content: "old-content".into(),
            dirty: false,
            ime_composing: false,
            persist_enabled: None,
        })
        .unwrap();
    assert!(!stale.accepted);
    assert!(stale.stale_rejected);
    assert_eq!(stale.current_version, 2);
    assert!(stale.dirty);

    // Close ack with stale ack_version rejected.
    let bad_ack = mgr.draft_close_ack(DraftCloseAckRequest {
        close_req_id: "req-1".into(),
        session_id: "sess-1".into(),
        ack_version: 1,
        allow_hide: true,
        reason: None,
    });
    assert!(!bad_ack.can_hide);

    // IME composing active -> close ack denied even with current version.
    let _ = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 3,
            content: "version-3-ime".into(),
            dirty: true,
            ime_composing: true,
            persist_enabled: Some(true),
        })
        .unwrap();
    assert!(sb.data_dir.join(DRAFT_PERSIST_FILENAME).is_file());
    let ime_ack = mgr.draft_close_ack(DraftCloseAckRequest {
        close_req_id: "req-2".into(),
        session_id: "sess-1".into(),
        ack_version: 3,
        allow_hide: true,
        reason: None,
    });
    assert!(!ime_ack.can_hide);

    // Restart recovery reads persisted draft when persist_enabled == true.
    let reloaded = DraftStore::new(sb.data_dir.clone());
    assert!(reloaded.is_persist_enabled());
    assert!(reloaded.has_protected_draft());
    assert_eq!(reloaded.list_records()[0].content, "version-3-ime");

    // Disabling persistence immediately deletes the plaintext draft file on disk.
    let _ = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-1".into(),
            target_key: "global:codex".into(),
            version: 4,
            content: "version-4-mem-only".into(),
            dirty: true,
            ime_composing: false,
            persist_enabled: Some(false),
        })
        .unwrap();
    assert!(!sb.data_dir.join(DRAFT_PERSIST_FILENAME).exists());

    // Stale clear rejected; up-to-date clear releases 15s reclaim protection.
    let stale_clr = mgr.draft_clear("sess-1", 3).unwrap();
    assert!(stale_clr.stale_rejected);
    assert!(mgr.has_protected_draft());

    let ok_clr = mgr.draft_clear("sess-1", 4).unwrap();
    assert!(ok_clr.cleared);
    assert!(!mgr.has_protected_draft());

    // One-time dashboard rules navigation token deduplicates and self-destructs on consume.
    let _ = mgr.set_dashboard_rules_nav(Some("inst-1".into()), None);
    let _ = mgr.set_dashboard_rules_nav(Some("inst-2".into()), Some("instance:inst-2".into()));
    let got = mgr.consume_dashboard_rules_nav().expect("nav hint present");
    assert_eq!(got.instance_id.as_deref(), Some("inst-2"));
    assert_eq!(got.target_id.as_deref(), Some("instance:inst-2"));
    assert!(mgr.consume_dashboard_rules_nav().is_none());

    // Reopen invalidates any previously issued planId.
    let f = sb.workspace_dir.join("reopen.md");
    fs::write(&f, "orig").unwrap();
    let t = mgr
        .register_custom_target(
            RegisterCustomTargetRequest {
                path: f.to_string_lossy().into_owned(),
                label: None,
                format_hint: None,
            },
            Some(&sb.workspace_dir),
        )
        .unwrap();
    let p = mgr
        .preview_plan(
            PreviewPlanRequest {
                action: PlanAction::FullMirror,
                target_ids: vec![t.target_id],
                draft_content: "updated".into(),
                profile_id: None,
                repair_span: None,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            REQUIRED_PLAN_WINDOW,
            Some(&sb.workspace_dir),
        )
        .unwrap();
    mgr.invalidate_plans_on_reopen();
    assert!(mgr.commit_plan(&p.plan_id, REQUIRED_PLAN_WINDOW).is_err());
}

#[test]
fn instance_rule_mount_respects_explicit_md_vs_mdc_format_and_clean_session_handshake() {
    let sb = TempSandbox::new("fmt_handshake");
    let mgr = sb.manager();

    // 1. 显式传入 .md 规则文件给 cursor 适配器时不得误套用 RuleFormat::Mdc
    let md_path = sb.root.join("inst-cursor-md").join("custom.md");
    let mdc_path = sb.root.join("inst-cursor-mdc").join(".cursor").join("rules").join("axon-rules.mdc");
    let targets = super::registry::discover_targets(
        &sb.data_dir,
        Some(&sb.home_dir),
        Some(&sb.workspace_dir),
        &[
            InstanceRuleMount {
                instance_id: "inst-c-md".into(),
                adapter_id: "cursor".into(),
                display_index: 2,
                root_dir: sb.root.join("inst-cursor-md"),
                rules_file_path: Some(md_path),
            },
            InstanceRuleMount {
                instance_id: "inst-c-mdc".into(),
                adapter_id: "cursor".into(),
                display_index: 3,
                root_dir: sb.root.join("inst-cursor-mdc"),
                rules_file_path: Some(mdc_path),
            },
        ],
    );
    let t_md = targets.iter().find(|t| t.instance_id.as_deref() == Some("inst-c-md")).unwrap();
    let t_mdc = targets.iter().find(|t| t.instance_id.as_deref() == Some("inst-c-mdc")).unwrap();
    assert_eq!(t_md.format, RuleFormat::Markdown);
    assert_eq!(t_mdc.format, RuleFormat::Mdc);

    // 2. 进入可编辑态先登记 dirty=false 会话不阻塞正常 15s 回收；首次 IME 组字立刻置保护
    let clean_reg = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-handshake".into(),
            target_key: "global:claude".into(),
            version: 0,
            content: "initial".into(),
            dirty: false,
            ime_composing: false,
            persist_enabled: None,
        })
        .unwrap();
    assert!(clean_reg.accepted);
    assert!(!mgr.has_protected_draft());

    let ime_start = mgr
        .draft_sync(DraftSyncRequest {
            session_id: "sess-handshake".into(),
            target_key: "global:claude".into(),
            version: 0,
            content: "initial".into(),
            dirty: false,
            ime_composing: true,
            persist_enabled: None,
        })
        .unwrap();
    assert!(ime_start.accepted);
    assert!(mgr.has_protected_draft());
    let close_ime = mgr.draft_close_ack(DraftCloseAckRequest {
        close_req_id: "req-ime-0ms".into(),
        session_id: "sess-handshake".into(),
        ack_version: 0,
        allow_hide: true,
        reason: None,
    });
    assert!(!close_ime.can_hide);
}
