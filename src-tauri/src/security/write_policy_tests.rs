use super::write_policy::*;
use crate::security::path_guard::{PathGuard, PathGuardError};
use std::fs;
use std::path::Path;

#[test]
fn write_policy_01a_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();
    let t = guard
        .resolve_checked(".vscode/settings.json", WriteOpKind::CreateOrOverwrite)
        .unwrap();
    let dec = evaluate_target(&t, WriteOpKind::CreateOrOverwrite);
    assert_eq!(dec.tier, WritePolicyTier::RequireSingleApproval);
    assert!(!dec.allow_session_grant);

    let lnk = guard
        .resolve_checked("evil.lnk", WriteOpKind::CreateOrOverwrite)
        .unwrap();
    let dec_lnk = evaluate_target(&lnk, WriteOpKind::CreateOrOverwrite);
    assert_eq!(dec_lnk.tier, WritePolicyTier::HardBlocked);

    let del_lnk = guard.resolve_checked("evil.lnk", WriteOpKind::Delete).unwrap();
    assert_eq!(
        evaluate_target(&del_lnk, WriteOpKind::Delete).tier,
        WritePolicyTier::Normal
    );

    let ext = RestrictedTarget::resolve_client_config(
        &dir.path().join("model-connections.json"),
        "antigravity_lab",
    )
    .unwrap();
    assert_eq!(ext.allowlisted_kind(), "antigravity_lab");
    assert!(RestrictedTarget::resolve_client_config(
        Path::new("relative/model-connections.json"),
        "bad"
    )
    .is_err());

    fs::write(dir.path().join("orig.txt"), "hi").unwrap();
    fs::hard_link(dir.path().join("orig.txt"), dir.path().join("hard.txt")).unwrap();
    assert!(matches!(
        guard.resolve_checked("hard.txt", WriteOpKind::CreateOrOverwrite),
        Err(PathGuardError::HardLinkDisallowed(_))
    ));
}
