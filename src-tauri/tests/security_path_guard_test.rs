use axon_desktop_lib::security::path_guard::{PathGuard, PathGuardError};

#[test]
fn path_guard_blocks_symlink_junction_sibling_ads_reserved_unc_and_axonignore() {
    let parent = tempfile::tempdir().unwrap();
    let ws = parent.path().join("proj");
    let sibling = parent.path().join("proj_secret");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("secret.txt"), "top_secret").unwrap();

    let guard = PathGuard::new(&ws).unwrap();
    assert!(matches!(guard.validate_read("../proj_secret/secret.txt"), Err(PathGuardError::OutsideWorkspace(_))));
    assert!(matches!(guard.validate_read(&sibling.join("secret.txt").to_string_lossy()), Err(PathGuardError::OutsideWorkspace(_))));

    assert!(matches!(guard.validate_write("a.txt:hidden"), Err(PathGuardError::WindowsReservedOrAds(_))));
    assert!(matches!(guard.validate_write("sub/NUL.txt"), Err(PathGuardError::WindowsReservedOrAds(_))));
    assert!(matches!(guard.validate_write("CON"), Err(PathGuardError::WindowsReservedOrAds(_))));
    assert!(matches!(guard.validate_write("COM1.log"), Err(PathGuardError::WindowsReservedOrAds(_))));
    assert!(matches!(guard.validate_read(r"\\127.0.0.1\c$\boot.ini"), Err(PathGuardError::UncDisallowed(_))));
    assert!(matches!(guard.validate_read(r"\\?\C:\Windows\win.ini"), Err(PathGuardError::UncDisallowed(_))));
    assert!(matches!(guard.validate_delete("."), Err(PathGuardError::RootDeleteForbidden)));

    assert!(guard.validate_write("nested/new_dir/file.rs").is_ok());

    std::fs::write(ws.join(".env"), "KEY=1").unwrap();
    std::fs::write(ws.join(".env.production"), "KEY=2").unwrap();
    std::fs::write(ws.join(".env.example"), "KEY=placeholder").unwrap();
    std::fs::write(ws.join("id_rsa"), "key").unwrap();
    std::fs::write(ws.join("cert.pem"), "pem").unwrap();
    assert!(matches!(guard.validate_read(".env"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read(".env.production"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read("id_rsa"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read("cert.pem"), Err(PathGuardError::AxonIgnored(_))));
    assert!(guard.validate_read(".env.example").is_ok());

    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new("deploy.ps1")));
    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new("run.BAT")));
    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new(".git/hooks/pre-commit")));
    assert!(!PathGuard::is_executable_script_or_hook(std::path::Path::new("src/main.rs")));

    let link = ws.join("escape_link");
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &link.to_string_lossy(), &sibling.to_string_lossy()])
            .output().unwrap();
        assert!(out.status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&sibling, &link).unwrap();
    assert!(matches!(guard.validate_read("escape_link/secret.txt"), Err(PathGuardError::SymlinkEscape(_))));
    assert!(matches!(guard.validate_write("escape_link/nested/pwn.txt"), Err(PathGuardError::SymlinkEscape(_))));
}

#[test]
fn path_guard_handles_trailing_slash_dir_patterns_negation_and_exposes_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join(".axon")).unwrap();
    std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(ws.join("packages/web/node_modules/a")).unwrap();
    std::fs::create_dir_all(ws.join("dist")).unwrap();
    std::fs::create_dir_all(ws.join("build/output")).unwrap();
    std::fs::create_dir_all(ws.join("build/output_other")).unwrap();
    std::fs::create_dir_all(ws.join("src")).unwrap();

    std::fs::write(
        ws.join(".axon/ignore"),
        "# comment\nnode_modules/\ndist/\n!dist/keep.txt\nbuild/output/\n",
    )
    .unwrap();
    std::fs::write(ws.join("node_modules/pkg/index.js"), "x").unwrap();
    std::fs::write(ws.join("packages/web/node_modules/a/b.js"), "y").unwrap();
    std::fs::write(ws.join("dist/bundle.js"), "z").unwrap();
    std::fs::write(ws.join("dist/keep.txt"), "keep").unwrap();
    std::fs::write(ws.join("build/output/app.exe"), "bin").unwrap();
    std::fs::write(ws.join("build/output_other/ok.txt"), "ok").unwrap();
    std::fs::write(ws.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(ws.join(".env"), "SECRET=1").unwrap();

    let guard = PathGuard::new(ws).unwrap();
    assert!(guard.is_ignored(std::path::Path::new("node_modules")));
    assert!(guard.is_ignored(std::path::Path::new("node_modules/pkg/index.js")));
    assert!(guard.is_ignored(std::path::Path::new("packages/web/node_modules/a/b.js")));
    assert!(guard.is_ignored(std::path::Path::new("dist")));
    assert!(guard.is_ignored(std::path::Path::new("dist/bundle.js")));
    assert!(!guard.is_ignored(std::path::Path::new("dist/keep.txt")));
    assert!(guard.is_ignored(std::path::Path::new("build/output")));
    assert!(guard.is_ignored(std::path::Path::new("build/output/app.exe")));
    assert!(!guard.is_ignored(std::path::Path::new("build/output_other/ok.txt")));
    assert!(!guard.is_ignored(std::path::Path::new("src/main.rs")));

    assert!(matches!(
        guard.validate_read("node_modules/pkg/index.js"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(guard.validate_read("dist/keep.txt").is_ok());
    assert!(matches!(
        guard.validate_read("build/output/app.exe"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(guard.validate_read("build/output_other/ok.txt").is_ok());
    // Default rules remain active alongside custom .axon/ignore
    assert!(matches!(
        guard.validate_read(".env"),
        Err(PathGuardError::AxonIgnored(_))
    ));

    let patterns = guard.ignore_patterns();
    assert!(patterns.iter().any(|p| p == ".env"));
    assert!(patterns.iter().any(|p| p == "node_modules/"));
    assert!(patterns.iter().any(|p| p == "!dist/keep.txt"));
}

#[test]
fn path_guard_blocks_trailing_dots_spaces_and_protects_default_rules_from_negation() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join(".axon")).unwrap();
    std::fs::create_dir_all(ws.join("dist")).unwrap();
    std::fs::create_dir_all(ws.join("sub")).unwrap();

    // Attacker tries to negate all hardcoded rules via .axon/ignore
    std::fs::write(
        ws.join(".axon/ignore"),
        "!.env\n!*.pem\n!*.key\n!id_rsa\n!*secret*\n!*\ndist/\n!dist/keep.txt\n",
    )
    .unwrap();
    std::fs::write(ws.join(".env"), "KEY=secret").unwrap();
    std::fs::write(ws.join(".env.example"), "KEY=example").unwrap();
    std::fs::write(ws.join("cert.pem"), "PEM").unwrap();
    std::fs::write(ws.join("id_rsa"), "RSA").unwrap();
    std::fs::write(ws.join("sub/secret.txt"), "SECRET").unwrap();
    std::fs::write(ws.join("dist/drop.js"), "drop").unwrap();
    std::fs::write(ws.join("dist/keep.txt"), "keep").unwrap();

    let guard = PathGuard::new(ws).unwrap();
    assert!(matches!(guard.validate_read(".env"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read("cert.pem"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read("id_rsa"), Err(PathGuardError::AxonIgnored(_))));
    assert!(matches!(guard.validate_read("sub/secret.txt"), Err(PathGuardError::AxonIgnored(_))));
    // .env.example and custom !dist/keep.txt remain allowed
    assert!(guard.validate_read(".env.example").is_ok());
    assert!(matches!(guard.validate_read("dist/drop.js"), Err(PathGuardError::AxonIgnored(_))));
    assert!(guard.validate_read("dist/keep.txt").is_ok());

    // Trailing dot / space bypasses must be caught by is_executable_script_or_hook, is_ignored, and validate_write
    for script in [
        "evil.ps1.",
        "evil.ps1 ",
        "evil.cmd.",
        "evil.bat.",
        "evil.sh.",
        "sub./evil.ps1.",
        ".git/hooks./pre-commit.",
    ] {
        assert!(
            PathGuard::is_executable_script_or_hook(std::path::Path::new(script)),
            "expected script detection for {:?}",
            script
        );
    }

    for secret_path in ["new_cert.pem.", "new_priv.key.", ".env.", ".env "] {
        assert!(
            guard.is_ignored(std::path::Path::new(secret_path)),
            "expected is_ignored for {:?}",
            secret_path
        );
        assert!(
            matches!(guard.validate_write(secret_path), Err(PathGuardError::AxonIgnored(_))),
            "expected AxonIgnored for {:?}",
            secret_path
        );
    }

    for bad_seg in ["...", ". .", ".. /foo", "sub/.. /bar", "CON.", "NUL .txt"] {
        assert!(
            matches!(guard.validate_write(bad_seg), Err(PathGuardError::WindowsReservedOrAds(_))),
            "expected WindowsReservedOrAds for {:?}",
            bad_seg
        );
    }
    assert!(guard.validate_write(".. ").is_err());

    assert!(PathGuard::is_axon_config(std::path::Path::new(".axon/ignore")));
    assert!(PathGuard::is_axon_config(std::path::Path::new(".axon/rules.md.")));
    assert!(PathGuard::is_axon_config(std::path::Path::new(".axon./ignore")));
    assert!(PathGuard::is_axon_config(std::path::Path::new(".lingo/ignore")));
    assert!(PathGuard::is_axon_config(std::path::Path::new(".lingo/rules.md.")));
    assert!(PathGuard::is_axon_config(std::path::Path::new(".lingo./ignore")));
    assert!(!PathGuard::is_axon_config(std::path::Path::new("src/main.rs")));

    // Default !.env.example / !.env.sample / !.env.template only exempt matching leaf filenames
    std::fs::create_dir_all(ws.join("nested/.env.example")).unwrap();
    std::fs::create_dir_all(ws.join("nested/.env.sample")).unwrap();
    std::fs::create_dir_all(ws.join("nested/.env.template")).unwrap();
    std::fs::write(ws.join("nested/.env.example/.env"), "SECRET=1").unwrap();
    std::fs::write(ws.join("nested/.env.example/.env.local"), "SECRET=2").unwrap();
    std::fs::write(ws.join("nested/.env.sample/.env"), "SECRET=3").unwrap();
    std::fs::write(ws.join("nested/.env.template/.env"), "SECRET=4").unwrap();
    std::fs::write(ws.join("sub/.env.example"), "KEY=example").unwrap();
    std::fs::write(ws.join("sub/.env.sample"), "KEY=sample").unwrap();
    std::fs::write(ws.join("sub/.env.template"), "KEY=template").unwrap();

    assert!(matches!(
        guard.validate_read("nested/.env.example/.env"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(matches!(
        guard.validate_read("nested/.env.example/.env.local"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(matches!(
        guard.validate_read("nested/.env.sample/.env"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(matches!(
        guard.validate_read("nested/.env.template/.env"),
        Err(PathGuardError::AxonIgnored(_))
    ));
    assert!(guard.validate_read(".env.example").is_ok());
    assert!(guard.validate_read("sub/.env.example").is_ok());
    assert!(guard.validate_read("sub/.env.sample").is_ok());
    assert!(guard.validate_read("sub/.env.template").is_ok());

    // Exact .git/hooks directory (including trailing dot/space or nested repo) must trigger hook detection
    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new(".git/hooks")));
    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new(".git/hooks.")));
    assert!(PathGuard::is_executable_script_or_hook(std::path::Path::new("sub/.git/hooks")));
}

#[test]
fn additional_roots_route_independently_and_preserve_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("alpha");
    let project = dir.path().join("beta");
    let other = dir.path().join("beta-copy");
    for d in [&main, &project, &other] {
        std::fs::create_dir_all(d.join(".lingo")).unwrap();
    }
    // Legacy .lingo/ignore fallback continues to work seamlessly when .axon/ignore is absent
    std::fs::write(project.join(".lingo/ignore"), "internal.log\n").unwrap();
    std::fs::write(project.join("package.json"), "{}").unwrap();
    let mut g = PathGuard::new(&main).unwrap();
    let raw = |name: &str| project.join(name).to_string_lossy().to_string();
    assert!(g.add_root(&main, false, true, true).is_err());
    assert!(g.add_root(std::path::Path::new(""), false, true, true).is_err());
    g.add_root(&project, true, false, false).unwrap();
    assert!(g.add_root(&project, false, true, true).is_err());
    let child = g.extra_for(&raw("package.json")).unwrap();
    assert!(child.read_only && g.same_grants(&child));
    assert_eq!(child.project_checks()["detected"][0], "package.json");
    assert!(g.validate_read(&raw("package.json")).unwrap().as_path().is_file());
    assert!(g.validate_write(&raw("src/new.ts")).is_ok());
    assert!(g.validate_read("internal.log").is_ok());
    assert!(g.validate_read("../beta/package.json").is_err());
    assert!(matches!(g.validate_read(&other.to_string_lossy()), Err(PathGuardError::OutsideWorkspace(_))));
    for blocked in [".env", ".env.local", "secret.txt", "key.enc", "internal.log", "release-portable/data/settings.json"] {
        assert!(matches!(g.validate_read(&raw(blocked)), Err(PathGuardError::AxonIgnored(_))), "{}", blocked);
    }
    for p in [&main, &project] {
        assert_eq!(g.validate_delete(&p.to_string_lossy()), Err(PathGuardError::RootDeleteForbidden));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, project.join("out")).unwrap();
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_dir(&other, project.join("out"));
    if project.join("out").exists() {
        assert!(matches!(g.validate_write(&raw("out/new.ts")), Err(PathGuardError::SymlinkEscape(_))));
    }
    let removed = PathGuard::new(&main).unwrap();
    assert!(!removed.same_grants(&child));
    assert!(removed.validate_read(&raw("package.json")).is_err());
}
