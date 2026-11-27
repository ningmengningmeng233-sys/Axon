use lingoball_v2_lib::{fs_ops::{edit_engine::*, jobs::*, search::*}, platform::default_driver, security::path_guard::PathGuard};

#[tokio::test]
async fn fuzzy_edit_9_tier_ripgrep_lingoignore_and_job_auto_background() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::new(dir.path()).unwrap();
    std::fs::write(dir.path().join(".env"), "SECRET_NEEDLE=1").unwrap();
    std::fs::write(dir.path().join("app.rs"), "fn demo() {\n    let   x = 1;\n    println!(\"{}\", x);\n}\n").unwrap();

    let s = SearchEngine::search_text(&guard, "SECRET_NEEDLE", None, false, 0, true).unwrap();
    assert_eq!(s.match_count, 0);

    let s2 = SearchEngine::search_text(&guard, "demo", None, false, 1, false).unwrap();
    assert!(s2.match_count >= 1);
    assert!(s2.matches_text.contains("app.rs"));

    let p = guard.validate_write("app.rs").unwrap();
    let dry = EditEngine::preview_and_apply(
        &p,
        "fn demo() {\n  let x = 1;\n  println!(\"{}\", x);\n}",
        "fn demo() {\n  let x = 2;\n  println!(\"{}\", x);\n}",
        None,
        true,
    ).unwrap();
    assert!(!dry.applied);
    assert!(dry.diff.contains("-    let   x = 1;"));
    assert!(std::fs::read_to_string(p.as_path()).unwrap().contains("x = 1"));

    let real = EditEngine::preview_and_apply(
        &p,
        "fn demo() {\n  let x = 1;\n  println!(\"{}\", x);\n}",
        "fn demo() {\n  let x = 2;\n  println!(\"{}\", x);\n}",
        None,
        false,
    ).unwrap();
    assert!(real.applied);
    assert!(std::fs::read_to_string(p.as_path()).unwrap().contains("x = 2"));

    let jm = JobManager::new(default_driver());
    let cmd = if cfg!(windows) { "Write-Output 'tick1'; Start-Sleep -Seconds 5" } else { "echo tick1; sleep 5" };
    let root_p = guard.validate_read(".").unwrap();
    let out = jm.run_command("ws1", &root_p, cmd, None, false, 300).await.unwrap();
    let job_id = match out {
        RunOutcome::MovedToBackground { job_id, .. } => job_id,
        other => panic!("expected MovedToBackground, got {:?}", std::mem::discriminant(&other)),
    };
    let slice = jm.read_output("ws1", &job_id, 0).unwrap();
    assert!(slice.running || slice.next_offset > 0);
    assert!(jm.kill_job("ws1", &job_id).unwrap());
}
