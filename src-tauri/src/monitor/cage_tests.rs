use crate::monitor::cage::{
    cage_candidate_for_window, cage_candidate_with, cage_status_once_for_window,
    cage_status_once_with, execute_cage_probe_with_backend, join_cage_executable,
    map_status_reply_to_cage_view, parse_rfc3339_utc_ms, run_restricted_cli_process,
    validate_capabilities_reply, validate_install_location_syntax, validate_path_chain_no_reparse,
    verify_cage_label_and_url, CageEnvironmentState, CageExecutionBackend, CageNetworkState,
    CageProbeReason, CageQueryCoordinator, CageView, CliCallOutput, MAX_REPORTED_OPEN_TTL_MS,
    MAX_TOTAL_CLI_OUTPUT_BYTES,
};
use crate::monitor::cage_trust::{
    classify_trust_error, open_locked_regular_file, read_file_identity_no_reparse,
    verify_cage_executable_trust, verify_cert_subject_oids, FileIdentity, TrustFailureReason,
};
use crate::webquota::client_tx::FusionErrorCode;
use serde_json::json;
use std::cell::RefCell;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOCATION_FAILURE, CERT_E_REVOKED,
    CERT_E_UNTRUSTEDROOT, CRYPT_E_NO_REVOCATION_CHECK, CRYPT_E_REVOCATION_OFFLINE,
    TRUST_E_BAD_DIGEST, TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
    TRUST_E_SUBJECT_NOT_TRUSTED,
};
use windows::Win32::Security::Cryptography::{
    CertCreateSelfSignCertificate, CertFreeCertificateContext, CertStrToNameW,
    CERT_CREATE_SELFSIGN_NO_KEY_INFO, CERT_TRUST_IS_OFFLINE_REVOCATION,
    CERT_TRUST_IS_PARTIAL_CHAIN, CERT_TRUST_IS_REVOKED, CERT_TRUST_IS_UNTRUSTED_ROOT,
    CERT_TRUST_REVOCATION_STATUS_UNKNOWN, CERT_X500_NAME_STR, CRYPT_INTEGER_BLOB,
    X509_ASN_ENCODING,
};

fn make_self_signed_cert_with_subject(x500: &str) -> *const windows::Win32::Security::Cryptography::CERT_CONTEXT {
    let wide: Vec<u16> = x500.encode_utf16().chain(std::iter::once(0)).collect();
    let mut cb_encoded: u32 = 0;
    unsafe {
        CertStrToNameW(
            X509_ASN_ENCODING,
            PCWSTR(wide.as_ptr()),
            CERT_X500_NAME_STR,
            None,
            None,
            &mut cb_encoded,
            None,
        )
        .expect("CertStrToNameW size");
        let mut encoded = vec![0u8; cb_encoded as usize];
        CertStrToNameW(
            X509_ASN_ENCODING,
            PCWSTR(wide.as_ptr()),
            CERT_X500_NAME_STR,
            None,
            Some(encoded.as_mut_ptr()),
            &mut cb_encoded,
            None,
        )
        .expect("CertStrToNameW data");

        let subject_blob = CRYPT_INTEGER_BLOB {
            cbData: cb_encoded,
            pbData: encoded.as_mut_ptr(),
        };
        let ctx = CertCreateSelfSignCertificate(
            None,
            &subject_blob,
            CERT_CREATE_SELFSIGN_NO_KEY_INFO,
            None,
            None,
            None,
            None,
            None,
        );
        assert!(!ctx.is_null(), "CertCreateSelfSignCertificate failed");
        ctx
    }
}

struct MockCageBackend {
    verify_result: RefCell<Option<Result<FileIdentity, CageProbeReason>>>,
    identities: RefCell<Vec<Result<FileIdentity, CageProbeReason>>>,
    cli_outputs: RefCell<Vec<Result<CliCallOutput, CageProbeReason>>>,
    recorded_args: RefCell<Vec<Vec<String>>>,
    verify_delay: Duration,
}

impl MockCageBackend {
    fn new(id: FileIdentity) -> Self {
        Self {
            verify_result: RefCell::new(Some(Ok(id))),
            identities: RefCell::new(vec![Ok(id), Ok(id)]),
            cli_outputs: RefCell::new(Vec::new()),
            recorded_args: RefCell::new(Vec::new()),
            verify_delay: Duration::ZERO,
        }
    }

    fn with_cli_outputs(mut self, outputs: Vec<Result<CliCallOutput, CageProbeReason>>) -> Self {
        self.cli_outputs = RefCell::new(outputs);
        self
    }
}

impl CageExecutionBackend for MockCageBackend {
    fn verify_trust(
        &self,
        _exe_path: &Path,
        _expected_identity: Option<&FileIdentity>,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<FileIdentity, CageProbeReason> {
        if !self.verify_delay.is_zero() {
            let end = Instant::now() + self.verify_delay;
            while Instant::now() < end {
                if cancel_flag.load(Ordering::Acquire) {
                    return Err(CageProbeReason::Cancelled);
                }
                if Instant::now() >= deadline {
                    return Err(CageProbeReason::Timeout);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if Instant::now() >= deadline {
            return Err(CageProbeReason::Timeout);
        }
        self.verify_result
            .borrow_mut()
            .take()
            .unwrap_or(Err(CageProbeReason::TrustFailed(
                TrustFailureReason::OtherUntrusted,
            )))
    }

    fn check_identity(&self, _exe_path: &Path) -> Result<FileIdentity, CageProbeReason> {
        let mut list = self.identities.borrow_mut();
        if list.is_empty() {
            Err(CageProbeReason::IdentityChanged)
        } else {
            list.remove(0)
        }
    }

    fn run_cli(
        &self,
        _exe_path: &Path,
        args: &[&str],
        remaining_bytes: usize,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<CliCallOutput, CageProbeReason> {
        if cancel_flag.load(Ordering::Acquire) {
            return Err(CageProbeReason::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(CageProbeReason::Timeout);
        }
        self.recorded_args
            .borrow_mut()
            .push(args.iter().map(|s| (*s).to_string()).collect());
        let mut list = self.cli_outputs.borrow_mut();
        let out = if list.is_empty() {
            Err(CageProbeReason::SpawnFailed)
        } else {
            list.remove(0)
        }?;
        if out.stdout.len().saturating_add(out.stderr.len()) > remaining_bytes {
            return Err(CageProbeReason::OutputLimitExceeded);
        }
        Ok(out)
    }
}

fn sample_id(index: u32) -> FileIdentity {
    FileIdentity {
        volume_serial: 0x1122_3344,
        file_index_high: 0,
        file_index_low: index,
        file_size_high: 0,
        file_size_low: 84_341_464,
        last_write_high: 1,
        last_write_low: 2,
    }
}

fn valid_capabilities_json() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "protocol": 1,
        "version": "0.2.6",
        "status": "completed",
        "data": {
            "commands": ["capabilities", "call"],
            "operations": [
                { "name": "environment.start", "mutates": true },
                { "name": "status", "mutates": false }
            ]
        }
    }))
    .unwrap()
}

// =========================================================================
// 1. Authenticode & X.509 OID Subject Tests
// =========================================================================

#[test]
fn test_trust_subject_oids_valid_cn_li_shi_hao() {
    let ctx = make_self_signed_cert_with_subject(
        "CN=\"LI SHI HAO\", O=\"LI SHI HAO\", L=Shanghai, C=CN",
    );
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Ok(()));
}

#[test]
fn test_trust_subject_oids_rejects_approximate_display_name_cn_only() {
    let ctx = make_self_signed_cert_with_subject("CN=\"LI SHI HAO\", C=CN");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Err(TrustFailureReason::SubjectMismatch));
}

#[test]
fn test_trust_subject_oids_rejects_missing_country_oid() {
    let ctx = make_self_signed_cert_with_subject("CN=\"LI SHI HAO\", O=\"LI SHI HAO\"");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Err(TrustFailureReason::SubjectMismatch));
}

#[test]
fn test_trust_subject_oids_rejects_wrong_country_oid() {
    let ctx = make_self_signed_cert_with_subject("CN=\"LI SHI HAO\", O=\"LI SHI HAO\", C=US");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Err(TrustFailureReason::SubjectMismatch));
}

#[test]
fn test_trust_subject_oids_rejects_case_or_suffix_tampered_org() {
    for x500 in [
        "O=\"li shi hao\", C=CN",
        "O=\"LI SHI HAO Inc\", C=CN",
        "O=\"LI SHI HAO \", C=CN",
    ] {
        let ctx = make_self_signed_cert_with_subject(x500);
        let res = unsafe { verify_cert_subject_oids(ctx) };
        unsafe {
            let _ = CertFreeCertificateContext(Some(ctx));
        }
        assert_eq!(res, Err(TrustFailureReason::SubjectMismatch), "x500={x500}");
    }
}

#[test]
fn test_trust_subject_oids_rejects_duplicate_conflicting_org() {
    let ctx = make_self_signed_cert_with_subject("O=\"LI SHI HAO\", O=\"OtherOrg\", C=CN");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Err(TrustFailureReason::SubjectMismatch));
}

#[test]
fn test_trust_subject_oids_rejects_null_cert_pointer() {
    let res = unsafe { verify_cert_subject_oids(std::ptr::null()) };
    assert_eq!(res, Err(TrustFailureReason::TimestampOnlyOrNoSigner));
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

#[test]
fn test_trust_real_signed_binary_rejected_by_subject_oid() {
    // Verify against a real embedded-Authenticode-signed binary on PATH (e.g. node.exe)
    // so WinVerifyTrust succeeds and WTHelperGetProvSignerFromChain extracts the leaf
    // signer cert, which is then rejected strictly by Subject OID mismatch.
    if let Some(node_exe) = find_in_path("node.exe") {
        let res = verify_cage_executable_trust(&node_exe, None);
        assert!(
            matches!(
                res,
                Err(TrustFailureReason::SubjectMismatch
                    | TrustFailureReason::RevocationCacheUnavailable)
            ),
            "unexpected trust result for {}: {:?}",
            node_exe.display(),
            res
        );
    }
    // Catalog-only PE (cmd.exe) has no embedded signature -> UnsignedOrTampered.
    let cmd_path = Path::new(r"C:\Windows\System32\cmd.exe");
    assert!(cmd_path.is_file());
    let res_cmd = verify_cage_executable_trust(cmd_path, None);
    assert_eq!(res_cmd, Err(TrustFailureReason::UnsignedOrTampered));
}

#[test]
fn test_trust_unsigned_and_tampered_pe_fails_offline() {
    let tmp = TempDir::new().unwrap();
    // Copy valid PE (cmd.exe, which lacks embedded Authenticode) -> TRUST_E_NOSIGNATURE.
    let unsigned_pe = tmp.path().join("unsigned.exe");
    fs::copy(r"C:\Windows\System32\cmd.exe", &unsigned_pe).unwrap();
    let res = verify_cage_executable_trust(&unsigned_pe, None);
    assert_eq!(res, Err(TrustFailureReason::UnsignedOrTampered));

    // Also test non-PE garbage and tampered embedded-signed binary if available.
    let garbage_exe = tmp.path().join("garbage.exe");
    fs::write(&garbage_exe, b"MZ\x90\x00not a signed PE binary").unwrap();
    let res_garbage = verify_cage_executable_trust(&garbage_exe, None);
    assert!(res_garbage.is_err());

    if let Some(node_exe) = find_in_path("node.exe") {
        let tampered = tmp.path().join("tampered.exe");
        let mut bytes = fs::read(&node_exe).unwrap();
        let len = bytes.len();
        bytes[len / 2] ^= 0xFF;
        fs::write(&tampered, &bytes).unwrap();
        let res2 = verify_cage_executable_trust(&tampered, None);
        assert!(
            matches!(
                res2,
                Err(TrustFailureReason::UnsignedOrTampered | TrustFailureReason::OtherUntrusted)
            ),
            "unexpected result: {:?}",
            res2
        );
    }
}

#[test]
fn test_trust_classify_missing_root_and_intermediate() {
    assert_eq!(
        classify_trust_error(CERT_E_UNTRUSTEDROOT.0, None),
        TrustFailureReason::MissingRoot
    );
    assert_eq!(
        classify_trust_error(0, Some(CERT_TRUST_IS_UNTRUSTED_ROOT)),
        TrustFailureReason::MissingRoot
    );
    assert_eq!(
        classify_trust_error(CERT_E_CHAINING.0, None),
        TrustFailureReason::MissingIntermediate
    );
    assert_eq!(
        classify_trust_error(CERT_E_CHAINING.0, Some(CERT_TRUST_IS_PARTIAL_CHAIN)),
        TrustFailureReason::MissingIntermediate
    );
    assert_eq!(
        classify_trust_error(0, Some(CERT_TRUST_IS_PARTIAL_CHAIN)),
        TrustFailureReason::MissingIntermediate
    );
}

#[test]
fn test_trust_classify_revocation_offline_and_no_check() {
    assert_eq!(
        classify_trust_error(CRYPT_E_REVOCATION_OFFLINE.0, None),
        TrustFailureReason::RevocationCacheUnavailable
    );
    assert_eq!(
        classify_trust_error(CRYPT_E_NO_REVOCATION_CHECK.0, None),
        TrustFailureReason::RevocationCacheUnavailable
    );
    assert_eq!(
        classify_trust_error(CERT_E_REVOCATION_FAILURE.0, None),
        TrustFailureReason::RevocationCacheUnavailable
    );
    assert_eq!(
        classify_trust_error(0, Some(CERT_TRUST_IS_OFFLINE_REVOCATION)),
        TrustFailureReason::RevocationCacheUnavailable
    );
    assert_eq!(
        classify_trust_error(0, Some(CERT_TRUST_REVOCATION_STATUS_UNKNOWN)),
        TrustFailureReason::RevocationCacheUnavailable
    );
}

#[test]
fn test_trust_classify_revoked_expired_and_unsigned() {
    assert_eq!(
        classify_trust_error(CERT_E_REVOKED.0, None),
        TrustFailureReason::Revoked
    );
    assert_eq!(
        classify_trust_error(0, Some(CERT_TRUST_IS_REVOKED)),
        TrustFailureReason::Revoked
    );
    assert_eq!(
        classify_trust_error(CERT_E_EXPIRED.0, None),
        TrustFailureReason::UntrustedSignature
    );
    assert_eq!(
        classify_trust_error(TRUST_E_EXPLICIT_DISTRUST.0, None),
        TrustFailureReason::UntrustedSignature
    );
    assert_eq!(
        classify_trust_error(TRUST_E_SUBJECT_NOT_TRUSTED.0, None),
        TrustFailureReason::UntrustedSignature
    );
    assert_eq!(
        classify_trust_error(TRUST_E_NOSIGNATURE.0, None),
        TrustFailureReason::UnsignedOrTampered
    );
    assert_eq!(
        classify_trust_error(TRUST_E_BAD_DIGEST.0, None),
        TrustFailureReason::UnsignedOrTampered
    );
}

#[test]
fn test_trust_sanitized_reasons_leak_no_paths_or_hex() {
    let reasons = [
        TrustFailureReason::FileUnavailableOrReparse,
        TrustFailureReason::IdentityMismatch,
        TrustFailureReason::UnsignedOrTampered,
        TrustFailureReason::MissingRoot,
        TrustFailureReason::MissingIntermediate,
        TrustFailureReason::RevocationCacheUnavailable,
        TrustFailureReason::Revoked,
        TrustFailureReason::UntrustedSignature,
        TrustFailureReason::TimestampOnlyOrNoSigner,
        TrustFailureReason::SubjectMismatch,
        TrustFailureReason::OtherUntrusted,
    ];
    for r in reasons {
        let msg = r.sanitized_reason();
        assert!(!msg.is_empty());
        assert!(!msg.contains(":\\"));
        assert!(!msg.contains("0x"));
    }
}

// =========================================================================
// 2. Cloudflare verify_pe_authenticode Regression Test
// =========================================================================

#[test]
fn test_cloudflare_verify_pe_authenticode_regression_unchanged() {
    let tmp = TempDir::new().unwrap();
    let fake = tmp.path().join("cloudflared.exe");
    fs::write(&fake, b"not a valid pe").unwrap();
    let err = crate::platform::win::verify_pe_authenticode(&fake, "Cloudflare").unwrap_err();
    assert!(
        err.contains("WinVerifyTrust failed with status 0x"),
        "unexpected cloudflare verify error: {err}"
    );

    if let Some(node_exe) = find_in_path("node.exe") {
        let mismatch_err =
            crate::platform::win::verify_pe_authenticode(&node_exe, "Cloudflare").unwrap_err();
        assert!(
            mismatch_err.contains("Authenticode signer mismatch")
                || mismatch_err.contains("WinVerifyTrust failed with status 0x"),
            "unexpected mismatch error: {mismatch_err}"
        );
    }
}

// =========================================================================
// 3. Path Discovery, Reparse-Point Interception & TOCTOU Tests
// =========================================================================

#[test]
fn test_path_rejects_unc_verbatim_and_device_paths() {
    for bad in [
        r"\\server\share\ClaudeCage",
        "//server/share/ClaudeCage",
        r"\\?\C:\Programs\ClaudeCage",
        r"\\.\C:\Programs\ClaudeCage",
        r"\\?\UNC\server\share\ClaudeCage",
        r"\\.\pipe\cage",
    ] {
        assert_eq!(
            validate_install_location_syntax(bad),
            Err(CageProbeReason::InvalidPathOrReparse),
            "should reject {bad}"
        );
    }
}

#[test]
fn test_path_rejects_relative_parent_ads_and_forbidden_chars() {
    for bad in [
        "ClaudeCage",
        r"resources\cage.exe",
        "C:",
        "C:ClaudeCage",
        r"C:\Programs\..\ClaudeCage",
        r"C:\Programs\.\ClaudeCage",
        r"C:\Programs\ClaudeCage:stream",
        "C:\\Programs\\ClaudeCage\0",
        "C:\\Programs\\ClaudeCage\n",
        r#"C:\Programs\"ClaudeCage""#,
        r"C:\Programs\ClaudeCage.",
        r"C:\Programs\ClaudeCage ",
    ] {
        assert_eq!(
            validate_install_location_syntax(bad),
            Err(CageProbeReason::InvalidPathOrReparse),
            "should reject {bad}"
        );
    }
}

#[test]
fn test_path_accepts_clean_local_drive_and_joins_resources_cage_exe() {
    let dir = validate_install_location_syntax(r"C:\Users\Demo\AppData\Local\Programs\ClaudeCage\")
        .expect("valid local install location");
    assert_eq!(
        dir,
        PathBuf::from(r"C:\Users\Demo\AppData\Local\Programs\ClaudeCage")
    );
    assert_eq!(
        join_cage_executable(&dir),
        PathBuf::from(r"C:\Users\Demo\AppData\Local\Programs\ClaudeCage\resources\cage.exe")
    );
}

#[test]
fn test_path_chain_rejects_ntfs_junction_reparse_points() {
    let tmp = TempDir::new().unwrap();
    let real_target = tmp.path().join("real_target");
    let real_resources = real_target.join("resources");
    fs::create_dir_all(&real_resources).unwrap();
    fs::write(real_resources.join("cage.exe"), b"dummy").unwrap();

    // Create a junction at `<tmp>/junction_install` pointing to `real_target` (works without admin).
    let junction = tmp.path().join("junction_install");
    let status = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &real_target.to_string_lossy(),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .unwrap();
    assert!(status.status.success(), "mklink /J failed");

    let exe_via_junction = join_cage_executable(&junction);
    assert_eq!(
        validate_path_chain_no_reparse(&junction, false),
        Err(CageProbeReason::InvalidPathOrReparse)
    );
    assert_eq!(
        validate_path_chain_no_reparse(&exe_via_junction, true),
        Err(CageProbeReason::InvalidPathOrReparse)
    );

    // Also test junction at the `resources` subdirectory level.
    let clean_install = tmp.path().join("clean_install");
    fs::create_dir_all(&clean_install).unwrap();
    let sub_junction = clean_install.join("resources");
    let status2 = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &sub_junction.to_string_lossy(),
            &real_resources.to_string_lossy(),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .unwrap();
    assert!(status2.status.success(), "mklink /J sub failed");

    let exe_via_sub_junction = join_cage_executable(&clean_install);
    assert_eq!(
        validate_path_chain_no_reparse(&exe_via_sub_junction, true),
        Err(CageProbeReason::InvalidPathOrReparse)
    );

    // Real non-reparse path succeeds.
    assert_eq!(
        validate_path_chain_no_reparse(&real_resources.join("cage.exe"), true),
        Ok(())
    );
}

#[test]
fn test_path_chain_rejects_directory_as_cage_exe() {
    let tmp = TempDir::new().unwrap();
    let fake_dir_exe = tmp.path().join("resources").join("cage.exe");
    fs::create_dir_all(&fake_dir_exe).unwrap();

    assert_eq!(
        validate_path_chain_no_reparse(&fake_dir_exe, true),
        Err(CageProbeReason::InvalidPathOrReparse)
    );
    assert_eq!(
        open_locked_regular_file(&fake_dir_exe).err(),
        Some(TrustFailureReason::FileUnavailableOrReparse)
    );
}

#[test]
fn test_toctou_aborts_when_identity_changes_between_verify_and_call1() {
    let coord = CageQueryCoordinator::new();
    let backend = MockCageBackend {
        verify_result: RefCell::new(Some(Ok(sample_id(1)))),
        identities: RefCell::new(vec![Ok(sample_id(2)), Ok(sample_id(2))]),
        cli_outputs: RefCell::new(vec![Ok(CliCallOutput {
            exit_code: 0,
            stdout: valid_capabilities_json(),
            stderr: Vec::new(),
        })]),
        recorded_args: RefCell::new(Vec::new()),
        verify_delay: Duration::ZERO,
    };

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.reason, CageProbeReason::IdentityChanged);
    assert_eq!(out.view.environment, CageEnvironmentState::Unknown);
    assert_eq!(out.view.network, CageNetworkState::Unknown);
    assert!(backend.recorded_args.borrow().is_empty());
}

#[test]
fn test_toctou_aborts_when_identity_changes_between_call1_and_call2() {
    let coord = CageQueryCoordinator::new();
    let backend = MockCageBackend {
        verify_result: RefCell::new(Some(Ok(sample_id(1)))),
        identities: RefCell::new(vec![Ok(sample_id(1)), Ok(sample_id(99))]),
        cli_outputs: RefCell::new(vec![
            Ok(CliCallOutput {
                exit_code: 0,
                stdout: valid_capabilities_json(),
                stderr: Vec::new(),
            }),
            Ok(CliCallOutput {
                exit_code: 1,
                stdout: br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable"}}"#
                    .to_vec(),
                stderr: Vec::new(),
            }),
        ]),
        recorded_args: RefCell::new(Vec::new()),
        verify_delay: Duration::ZERO,
    };

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.reason, CageProbeReason::IdentityChanged);
    assert_eq!(out.view.environment, CageEnvironmentState::Unknown);
    assert_eq!(backend.recorded_args.borrow().len(), 1);
}

#[test]
fn test_real_pinned_handle_allows_create_process_and_reads_identity() {
    let cmd_path = Path::new(r"C:\Windows\System32\cmd.exe");
    let (_pinned_handle, id1) = open_locked_regular_file(cmd_path).unwrap();
    let id2 = read_file_identity_no_reparse(cmd_path).unwrap();
    assert_eq!(id1, id2);

    let cancel = Arc::new(AtomicBool::new(false));
    let out = run_restricted_cli_process(
        cmd_path,
        &["/C", "echo", "pinned-ok"],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        Instant::now() + Duration::from_secs(3),
        &cancel,
    )
    .unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("pinned-ok"));
}

// =========================================================================
// 4. Restricted CLI Process & Resource Limits Tests
// =========================================================================

#[test]
fn test_cli_removes_claude_cage_config_and_cage_env_overrides() {
    std::env::set_var("CLAUDE_CAGE_CONFIG", r"C:\evil\override.json");
    std::env::set_var("CAGE_TEST_OVERRIDE", "evil");

    let cancel = Arc::new(AtomicBool::new(false));
    let out = run_restricted_cli_process(
        Path::new(r"C:\Windows\System32\cmd.exe"),
        &[
            "/C",
            "if defined CLAUDE_CAGE_CONFIG (echo LEAK1) else (echo CLEAN1) & if defined CAGE_TEST_OVERRIDE (echo LEAK2) else (echo CLEAN2)",
        ],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        Instant::now() + Duration::from_secs(3),
        &cancel,
    )
    .unwrap();

    std::env::remove_var("CLAUDE_CAGE_CONFIG");
    std::env::remove_var("CAGE_TEST_OVERRIDE");

    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("CLEAN1"), "stdout={text}");
    assert!(text.contains("CLEAN2"), "stdout={text}");
    assert!(!text.contains("LEAK"));
}

#[test]
fn test_cli_256kib_combined_limit_exact_boundary_and_overflow() {
    let coord = CageQueryCoordinator::new();
    let cap_json = valid_capabilities_json();
    let cap_len = cap_json.len();
    let exact_status_pad = MAX_TOTAL_CLI_OUTPUT_BYTES - cap_len;

    // Build a valid status JSON that pads an unused string field to reach EXACTLY 262,144 B total.
    let base_prefix = br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable","pad":""#;
    let base_suffix = br#""}}"#;
    let pad_len = exact_status_pad - base_prefix.len() - base_suffix.len();
    let mut exact_status = Vec::with_capacity(exact_status_pad);
    exact_status.extend_from_slice(base_prefix);
    exact_status.resize(exact_status.len() + pad_len, b'a');
    exact_status.extend_from_slice(base_suffix);
    assert_eq!(cap_len + exact_status.len(), MAX_TOTAL_CLI_OUTPUT_BYTES);

    let backend_ok = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: cap_json.clone(),
            stderr: Vec::new(),
        }),
        Ok(CliCallOutput {
            exit_code: 1,
            stdout: exact_status.clone(),
            stderr: Vec::new(),
        }),
    ]);
    let res_ok = execute_cage_probe_with_backend(
        &backend_ok,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();
    assert_eq!(res_ok.reason, CageProbeReason::Ok);
    assert_eq!(res_ok.view.environment, CageEnvironmentState::Stopped);

    // 1 byte over on stderr -> MUST fail with OutputLimitExceeded!
    let backend_over = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: cap_json,
            stderr: Vec::new(),
        }),
        Ok(CliCallOutput {
            exit_code: 1,
            stdout: exact_status,
            stderr: vec![b'x'],
        }),
    ]);
    let res_over = execute_cage_probe_with_backend(
        &backend_over,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();
    assert_eq!(res_over.reason, CageProbeReason::OutputLimitExceeded);
    assert_eq!(res_over.view.environment, CageEnvironmentState::Unknown);
}

#[test]
fn test_cli_real_process_overflow_kills_and_rejects_stdout_plus_stderr() {
    let cancel = Arc::new(AtomicBool::new(false));
    // Emit > 256 KiB via cmd loop quickly; bounded reader must abort at > 1024 B limit.
    let res = run_restricted_cli_process(
        Path::new(r"C:\Windows\System32\cmd.exe"),
        &["/C", "for /L %i in (1,1,500) do @echo 12345678901234567890"],
        1024,
        Instant::now() + Duration::from_secs(3),
        &cancel,
    );
    assert_eq!(res.err(), Some(CageProbeReason::OutputLimitExceeded));
}

#[test]
fn test_cli_concurrent_stdout_and_stderr_no_pipe_deadlock() {
    let cancel = Arc::new(AtomicBool::new(false));
    // Write ~40 KiB to stdout and ~40 KiB to stderr concurrently.
    let res = run_restricted_cli_process(
        Path::new(r"C:\Windows\System32\cmd.exe"),
        &[
            "/C",
            "for /L %i in (1,1,400) do @(echo OUT_0123456789_0123456789_0123456789_0123456789_0123456789 & echo ERR_0123456789_0123456789_0123456789_0123456789_0123456789 1>&2)",
        ],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        Instant::now() + Duration::from_secs(5),
        &cancel,
    )
    .unwrap();
    assert_eq!(res.exit_code, 0);
    assert!(res.stdout.len() > 20_000);
    assert!(res.stderr.len() > 20_000);
    assert!(res.stdout.len() + res.stderr.len() <= MAX_TOTAL_CLI_OUTPUT_BYTES);
}

#[test]
fn test_cli_timeout_kills_and_reaps_child_promptly() {
    let cancel = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let res = run_restricted_cli_process(
        Path::new(r"C:\Windows\System32\cmd.exe"),
        &["/C", "ping -n 6 127.0.0.1 >NUL"],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        start + Duration::from_millis(120),
        &cancel,
    );
    assert_eq!(res.err(), Some(CageProbeReason::Timeout));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn test_cli_cancel_kills_and_reaps_child_promptly() {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        cancel_bg.store(true, Ordering::Release);
    });

    let start = Instant::now();
    let res = run_restricted_cli_process(
        Path::new(r"C:\Windows\System32\cmd.exe"),
        &["/C", "ping -n 6 127.0.0.1 >NUL"],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        start + Duration::from_secs(4),
        &cancel,
    );
    assert_eq!(res.err(), Some(CageProbeReason::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn test_probe_total_timeout_includes_trust_verification() {
    let coord = CageQueryCoordinator::new();
    let mut backend = MockCageBackend::new(sample_id(1));
    backend.verify_delay = Duration::from_millis(250);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_millis(60),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.reason, CageProbeReason::Timeout);
    assert_eq!(out.view.environment, CageEnvironmentState::Unknown);
    assert!(backend.recorded_args.borrow().is_empty());
}

// =========================================================================
// 5. Single-Flight, Out-of-Order `seq` & NextAction Safety Tests
// =========================================================================

#[test]
fn test_coordinator_single_flight_rejects_concurrent_query_with_busy() {
    let coord = CageQueryCoordinator::new();
    let ticket1 = coord.try_begin().expect("first ticket");
    let err = coord.try_begin().err().expect("second must be Busy");
    assert_eq!(err.code, FusionErrorCode::Busy);
    assert!(err.retryable);
    drop(ticket1);

    let ticket2 = coord.try_begin().expect("released after drop");
    assert_eq!(ticket2.seq, 2);
}

#[test]
fn test_coordinator_discards_out_of_order_seq_and_cancelled_epoch() {
    let coord = CageQueryCoordinator::new();
    let v1 = CageView {
        environment: CageEnvironmentState::Stopped,
        network: CageNetworkState::Closed,
        checked_at: 100,
        expires_at: None,
    };
    let v2 = CageView {
        environment: CageEnvironmentState::Running,
        network: CageNetworkState::ReportedOpen,
        checked_at: 200,
        expires_at: Some(60_200),
    };

    // Newer seq=2 commits first; late seq=1 MUST be discarded.
    assert_eq!(coord.accept_result(2, 0, v2.clone()), Some(v2));
    assert_eq!(coord.accept_result(1, 0, v1.clone()), None);

    // Cancel bumps epoch; result with old epoch=0 MUST be discarded even with higher seq=3.
    coord.cancel_active();
    assert_eq!(coord.accept_result(3, 0, v1.clone()), None);
    // Result with new epoch=1 succeeds.
    assert_eq!(coord.accept_result(4, 1, v1.clone()), Some(v1));
}

#[test]
fn test_probe_only_calls_capabilities_and_status_never_executes_next_action() {
    let coord = CageQueryCoordinator::new();
    let status_with_next_action = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "error",
        "error": {
            "code": "service_unavailable",
            "message": "not running",
            "next_action": "service.start"
        }
    }))
    .unwrap();

    let backend = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: valid_capabilities_json(),
            stderr: Vec::new(),
        }),
        Ok(CliCallOutput {
            exit_code: 1,
            stdout: status_with_next_action,
            stderr: Vec::new(),
        }),
    ]);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.view.environment, CageEnvironmentState::Stopped);
    let calls = backend.recorded_args.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], vec!["agent", "capabilities"]);
    assert_eq!(calls[1], vec!["agent", "call", "status"]);
}

// =========================================================================
// 6. Capabilities & Status Protocol Mapping Tests (SPEC §3.4)
// =========================================================================

#[test]
fn test_capabilities_valid_and_invalid_cases() {
    assert_eq!(validate_capabilities_reply(0, &valid_capabilities_json()), Ok(()));

    // Non-zero exit
    assert_eq!(
        validate_capabilities_reply(1, &valid_capabilities_json()),
        Err(CageProbeReason::ProtocolInvalid)
    );

    // Mutates=true rejected
    let mutating = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": { "operations": [{ "name": "status", "mutates": true }] }
    }))
    .unwrap();
    assert_eq!(
        validate_capabilities_reply(0, &mutating),
        Err(CageProbeReason::ProtocolInvalid)
    );

    // Missing status op rejected
    let missing_op = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": { "operations": [{ "name": "doctor", "mutates": false }] }
    }))
    .unwrap();
    assert_eq!(
        validate_capabilities_reply(0, &missing_op),
        Err(CageProbeReason::ProtocolInvalid)
    );

    // Protocol != 1, float protocol, non-completed, trailing JSON rejected
    for bad in [
        br#"{"protocol":2,"status":"completed","data":{"operations":[{"name":"status","mutates":false}]}}"#.as_slice(),
        br#"{"protocol":1.0,"status":"completed","data":{"operations":[{"name":"status","mutates":false}]}}"#.as_slice(),
        br#"{"protocol":1,"status":"error","data":{"operations":[{"name":"status","mutates":false}]}}"#.as_slice(),
        br#"{"protocol":1,"status":"completed","data":{"operations":[{"name":"status","mutates":false}]}}{}"#.as_slice(),
        br#"[{"protocol":1}]"#.as_slice(),
    ] {
        assert_eq!(
            validate_capabilities_reply(0, bad),
            Err(CageProbeReason::ProtocolInvalid)
        );
    }
}

#[test]
fn test_status_priority1_rejects_malformed_or_inconsistent_replies() {
    let now = 1_700_000_000_000;
    for (code, body) in [
        (0, br#"not json"#.as_slice()),
        (0, br#"[]"#.as_slice()),
        (0, br#"{"protocol":2,"status":"completed","data":{"vm_running":true,"ready":true}}"#.as_slice()),
        (1, br#"{"protocol":1,"status":"completed","data":{"vm_running":true,"ready":true}}"#.as_slice()),
        (0, br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable"}}"#.as_slice()),
        (0, br#"{"protocol":1,"status":"completed","data":{}}"#.as_slice()),
    ] {
        let (view, reason) = map_status_reply_to_cage_view(code, body, now);
        assert_eq!(reason, CageProbeReason::ProtocolInvalid);
        assert_eq!(view.environment, CageEnvironmentState::Unknown);
        assert_eq!(view.network, CageNetworkState::Unknown);
        assert_eq!(view.expires_at, None);
    }
}

#[test]
fn test_status_priority2_service_unavailable() {
    let now = 1_700_000_000_000;
    let body = br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable","next_action":"service.start"}}"#;
    let (view, reason) = map_status_reply_to_cage_view(1, body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Stopped);
    assert_eq!(view.network, CageNetworkState::Unknown);
    assert_eq!(view.expires_at, None);
}

#[test]
fn test_status_priority3_exit0_locked_agent_read_clears_network() {
    let now = 1_700_000_000_000;
    let body = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": {
            "account_locked": true,
            "ready": true,
            "vm_running": true,
            "network_open": true,
            "network_paused": false,
            "job": { "account_locked": true, "id": "abc", "running": false }
        }
    }))
    .unwrap();
    let (view, reason) = map_status_reply_to_cage_view(0, &body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Locked);
    assert_eq!(view.network, CageNetworkState::Unknown);
    assert_eq!(view.expires_at, None);
}

#[test]
fn test_status_priority3_exit3_account_locked() {
    let now = 1_700_000_000_000;
    let body = br#"{"protocol":1,"status":"error","error":{"code":"account_locked","http_status":423}}"#;
    let (view, reason) = map_status_reply_to_cage_view(3, body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Locked);
    assert_eq!(view.network, CageNetworkState::Unknown);
}

#[test]
fn test_status_priority4_account_missing_beats_423_and_exit3() {
    let now = 1_700_000_000_000;
    let body = br#"{"protocol":1,"status":"error","error":{"code":"account_missing","http_status":423,"next_action":"account.create"}}"#;
    let (view, reason) = map_status_reply_to_cage_view(3, body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Missing);
    assert_eq!(view.network, CageNetworkState::Unknown);
}

#[test]
fn test_status_priority5_user_action_required_exit3_and_423() {
    let now = 1_700_000_000_000;
    for (exit_code, body) in [
        (3, br#"{"protocol":1,"status":"error","error":{"code":"user_action_required","http_status":403}}"#.as_slice()),
        (1, br#"{"protocol":1,"status":"error","error":{"code":"locked_resource","http_status":423}}"#.as_slice()),
        (3, br#"{"protocol":1,"status":"error","error":{"code":"other_action"}}"#.as_slice()),
    ] {
        let (view, reason) = map_status_reply_to_cage_view(exit_code, body, now);
        assert_eq!(reason, CageProbeReason::Ok);
        assert_eq!(view.environment, CageEnvironmentState::ActionRequired);
        assert_eq!(view.network, CageNetworkState::Unknown);
    }
}

#[test]
fn test_status_other_protocol_error_maps_to_unavailable() {
    let now = 1_700_000_000_000;
    let body = br#"{"protocol":1,"status":"error","error":{"code":"service_busy","http_status":503,"retryable":true}}"#;
    let (view, reason) = map_status_reply_to_cage_view(1, body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Unavailable);
    assert_eq!(view.network, CageNetworkState::Unknown);
}

#[test]
fn test_status_running_reported_open_and_ttl_clamping() {
    // 2026-12-16T05:00:00.000Z in ms:
    let now = parse_rfc3339_utc_ms("2026-12-16T05:00:00Z").unwrap();

    // Case A: until is +90s -> clamped to min(now + 60s, until) = now + 60s
    let body_90s = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": {
            "vm_running": true,
            "ready": true,
            "network_open": true,
            "network_paused": false,
            "network_error": "",
            "safety": {
                "gate": {
                    "mode": "open",
                    "policy_verified": true,
                    "fault": false,
                    "until": "2026-12-16T05:01:30Z"
                }
            }
        }
    }))
    .unwrap();
    let (view_a, _) = map_status_reply_to_cage_view(0, &body_90s, now);
    assert_eq!(view_a.environment, CageEnvironmentState::Running);
    assert_eq!(view_a.network, CageNetworkState::ReportedOpen);
    assert_eq!(view_a.expires_at, Some(now + MAX_REPORTED_OPEN_TTL_MS));

    // Case B: until is +15s -> clamped to now + 15s
    let body_15s = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": {
            "vm_running": true,
            "ready": true,
            "network_open": true,
            "network_paused": false,
            "safety": {
                "gate": {
                    "mode": "open",
                    "policy_verified": true,
                    "fault": false,
                    "until": "2026-12-16T05:00:15Z"
                }
            }
        }
    }))
    .unwrap();
    let (view_b, _) = map_status_reply_to_cage_view(0, &body_15s, now);
    assert_eq!(view_b.environment, CageEnvironmentState::Running);
    assert_eq!(view_b.network, CageNetworkState::ReportedOpen);
    assert_eq!(view_b.expires_at, Some(now + 15_000));
    assert!(!view_b.is_expired(now + 14_999));
    assert!(view_b.is_expired(now + 15_000));
}

#[test]
fn test_status_downgrades_when_until_past_equal_missing_or_unparseable() {
    let now = parse_rfc3339_utc_ms("2026-12-16T05:00:00Z").unwrap();
    for until_val in [
        json!("2026-12-16T05:00:00Z"),        // equal to now
        json!("2026-12-16T04:59:59Z"),        // past
        json!("0001-01-01T00:00:00Z"),        // Go zero time.Time
        json!(""),                            // empty
        json!("not-a-timestamp"),             // garbage
        json!("2026-02-30T05:00:00Z"),        // invalid calendar date
        json!("2026-12-16T05:01:00"),         // missing timezone
        json!(null),                          // null
    ] {
        let body = serde_json::to_vec(&json!({
            "protocol": 1,
            "status": "completed",
            "data": {
                "vm_running": true,
                "ready": true,
                "network_open": true,
                "network_paused": false,
                "safety": {
                    "gate": {
                        "mode": "open",
                        "policy_verified": true,
                        "fault": false,
                        "until": until_val
                    }
                }
            }
        }))
        .unwrap();
        let (view, _) = map_status_reply_to_cage_view(0, &body, now);
        assert_eq!(view.environment, CageEnvironmentState::Running);
        assert_ne!(
            view.network,
            CageNetworkState::ReportedOpen,
            "must NOT report open for until={until_val}"
        );
        assert_eq!(view.network, CageNetworkState::Closed);
        assert_eq!(view.expires_at, None);
    }

    // Also test missing `until` key altogether.
    let body_missing_until = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": {
            "vm_running": true,
            "ready": true,
            "network_open": true,
            "network_paused": false,
            "safety": {
                "gate": {
                    "mode": "open",
                    "policy_verified": true,
                    "fault": false
                }
            }
        }
    }))
    .unwrap();
    let (view_missing, _) = map_status_reply_to_cage_view(0, &body_missing_until, now);
    assert_eq!(view_missing.network, CageNetworkState::Closed);
    assert_eq!(view_missing.expires_at, None);
}

#[test]
fn test_status_downgrades_on_unverified_policy_paused_checking_fault_and_starting() {
    let now = parse_rfc3339_utc_ms("2026-12-16T05:00:00Z").unwrap();

    // Unverified policy -> Closed, expiresAt None
    let unverified = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": {
            "vm_running": true, "ready": true, "network_open": true, "network_paused": false,
            "safety": { "gate": { "mode": "open", "policy_verified": false, "fault": false, "until": "2026-12-16T05:02:00Z" } }
        }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &unverified, now);
    assert_eq!(v.network, CageNetworkState::Closed);
    assert_eq!(v.expires_at, None);

    // Paused -> Paused
    let paused = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": {
            "vm_running": true, "ready": true, "network_open": false, "network_paused": true,
            "safety": { "gate": { "mode": "closed", "policy_verified": true, "fault": false } }
        }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &paused, now);
    assert_eq!(v.environment, CageEnvironmentState::Running);
    assert_eq!(v.network, CageNetworkState::Paused);
    assert_eq!(v.expires_at, None);

    // Checking -> Checking
    let checking = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": {
            "vm_running": true, "ready": true, "network_open": false, "network_paused": false,
            "safety": { "gate": { "mode": "checking", "policy_verified": true, "fault": false, "until": "2026-12-16T05:02:00Z" } }
        }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &checking, now);
    assert_eq!(v.network, CageNetworkState::Checking);
    assert_eq!(v.expires_at, None);

    // Fault -> Fault
    let fault = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": {
            "vm_running": true, "ready": true, "network_open": false, "network_paused": false,
            "safety": { "gate": { "mode": "open", "policy_verified": true, "fault": true, "until": "2026-12-16T05:02:00Z" } }
        }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &fault, now);
    assert_eq!(v.network, CageNetworkState::Fault);
    assert_eq!(v.expires_at, None);

    // Non-empty network_error -> Fault
    let net_err = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": {
            "vm_running": true, "ready": true, "network_open": true, "network_paused": false,
            "network_error": "proxy failed",
            "safety": { "gate": { "mode": "open", "policy_verified": true, "fault": false, "until": "2026-12-16T05:02:00Z" } }
        }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &net_err, now);
    assert_eq!(v.network, CageNetworkState::Fault);
    assert_eq!(v.expires_at, None);

    // vm_running=true, ready=false -> Starting + Closed
    let starting = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": { "vm_running": true, "ready": false, "network_open": false, "network_paused": false }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &starting, now);
    assert_eq!(v.environment, CageEnvironmentState::Starting);
    assert_eq!(v.network, CageNetworkState::Closed);

    // vm_running=false, job.running=true -> Starting
    let job_starting = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": { "vm_running": false, "ready": false, "network_open": false, "network_paused": false, "job": { "running": true } }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &job_starting, now);
    assert_eq!(v.environment, CageEnvironmentState::Starting);
    assert_eq!(v.network, CageNetworkState::Closed);

    // vm_running=false, job.running=false -> Stopped + Closed
    let stopped = serde_json::to_vec(&json!({
        "protocol": 1, "status": "completed",
        "data": { "vm_running": false, "ready": false, "network_open": false, "network_paused": false }
    }))
    .unwrap();
    let (v, _) = map_status_reply_to_cage_view(0, &stopped, now);
    assert_eq!(v.environment, CageEnvironmentState::Stopped);
    assert_eq!(v.network, CageNetworkState::Closed);
}

#[test]
fn test_rfc3339_parser_offsets_fractional_and_leap_years() {
    let utc = parse_rfc3339_utc_ms("2026-12-16T05:30:00.500Z").unwrap();
    assert_eq!(
        parse_rfc3339_utc_ms("2026-12-16T13:30:00.5+08:00"),
        Some(utc)
    );
    assert_eq!(
        parse_rfc3339_utc_ms("2026-12-16T13:30:00.500000+08:00"),
        Some(utc)
    );
    assert_eq!(
        parse_rfc3339_utc_ms("2026-12-16T00:30:00.500-05:00"),
        Some(utc)
    );
    assert!(parse_rfc3339_utc_ms("2024-02-29T23:59:59Z").is_some());
    assert!(parse_rfc3339_utc_ms("2025-02-29T00:00:00Z").is_none());
    assert!(parse_rfc3339_utc_ms("2026-12-16T05:30:00Zextra").is_none());
}

#[test]
fn test_trust_validates_reversed_rdn_order_with_exact_oids() {
    let ctx = make_self_signed_cert_with_subject("C=CN, L=Shanghai, O=\"LI SHI HAO\", CN=\"Other\"");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Ok(()));
}

#[test]
fn test_trust_rejects_empty_or_unrelated_subject() {
    let ctx = make_self_signed_cert_with_subject("CN=\"Unrelated\", OU=\"Engineering\"");
    let res = unsafe { verify_cert_subject_oids(ctx) };
    unsafe {
        let _ = CertFreeCertificateContext(Some(ctx));
    }
    assert_eq!(res, Err(TrustFailureReason::SubjectMismatch));
}

#[test]
fn test_path_rejects_root_only_and_nonexistent_paths() {
    assert_eq!(
        validate_install_location_syntax(r"C:\"),
        Err(CageProbeReason::InvalidPathOrReparse)
    );
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("does_not_exist").join("resources").join("cage.exe");
    assert_eq!(
        validate_path_chain_no_reparse(&missing, true),
        Err(CageProbeReason::InvalidPathOrReparse)
    );
    assert_eq!(
        open_locked_regular_file(&missing).err(),
        Some(TrustFailureReason::FileUnavailableOrReparse)
    );
}

#[test]
fn test_probe_rejects_bad_capabilities_without_running_status_call() {
    let coord = CageQueryCoordinator::new();
    let mutating_caps = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": { "operations": [{ "name": "status", "mutates": true }] }
    }))
    .unwrap();
    let backend = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: mutating_caps,
            stderr: Vec::new(),
        }),
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: br#"{"protocol":1,"status":"completed","data":{"vm_running":true,"ready":true}}"#.to_vec(),
            stderr: Vec::new(),
        }),
    ]);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.reason, CageProbeReason::ProtocolInvalid);
    assert_eq!(out.view.environment, CageEnvironmentState::Unknown);
    assert_eq!(backend.recorded_args.borrow().len(), 1);
}

#[test]
fn test_probe_rejects_oversize_in_call1_without_running_call2() {
    let coord = CageQueryCoordinator::new();
    let backend = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![Ok(CliCallOutput {
        exit_code: 0,
        stdout: vec![b' '; MAX_TOTAL_CLI_OUTPUT_BYTES + 1],
        stderr: Vec::new(),
    })]);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();

    assert_eq!(out.reason, CageProbeReason::OutputLimitExceeded);
    assert_eq!(out.view.environment, CageEnvironmentState::Unknown);
    assert_eq!(backend.recorded_args.borrow().len(), 1);
}

#[test]
fn test_probe_256kib_split_across_call1_stdout_stderr_and_call2() {
    let coord = CageQueryCoordinator::new();
    let cap_json = valid_capabilities_json();
    let cap_stderr = vec![b'e'; 100_000];
    let remaining = MAX_TOTAL_CLI_OUTPUT_BYTES - cap_json.len() - cap_stderr.len();

    let prefix = br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable","pad":""#;
    let suffix = br#""}}"#;
    let mut status_json = Vec::with_capacity(remaining);
    status_json.extend_from_slice(prefix);
    status_json.resize(remaining - suffix.len(), b'z');
    status_json.extend_from_slice(suffix);
    assert_eq!(
        cap_json.len() + cap_stderr.len() + status_json.len(),
        MAX_TOTAL_CLI_OUTPUT_BYTES
    );

    let backend = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: cap_json,
            stderr: cap_stderr,
        }),
        Ok(CliCallOutput {
            exit_code: 1,
            stdout: status_json,
            stderr: Vec::new(),
        }),
    ]);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();
    assert_eq!(out.reason, CageProbeReason::Ok);
    assert_eq!(out.view.environment, CageEnvironmentState::Stopped);
}

#[test]
fn test_status_priority2_service_unavailable_beats_423_and_exit3() {
    let now = 1_700_000_000_000;
    let body = br#"{"protocol":1,"status":"error","error":{"code":"service_unavailable","http_status":423}}"#;
    let (view, reason) = map_status_reply_to_cage_view(3, body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Stopped);
    assert_eq!(view.network, CageNetworkState::Unknown);
}

#[test]
fn test_status_locked_agent_read_ignores_open_gate_and_clears_expires() {
    let now = parse_rfc3339_utc_ms("2026-12-16T05:00:00Z").unwrap();
    let body = serde_json::to_vec(&json!({
        "protocol": 1,
        "status": "completed",
        "data": {
            "account_locked": true,
            "vm_running": true,
            "ready": true,
            "network_open": true,
            "network_paused": false,
            "safety": {
                "gate": {
                    "mode": "open",
                    "policy_verified": true,
                    "fault": false,
                    "until": "2026-12-16T05:05:00Z"
                }
            }
        }
    }))
    .unwrap();
    let (view, reason) = map_status_reply_to_cage_view(0, &body, now);
    assert_eq!(reason, CageProbeReason::Ok);
    assert_eq!(view.environment, CageEnvironmentState::Locked);
    assert_eq!(view.network, CageNetworkState::Unknown);
    assert_eq!(view.expires_at, None);
}

#[test]
fn test_probe_does_not_mutate_monitor_snapshot() {
    let engine = crate::monitor::MonitorEngine::new_in_memory(crate::config::CurrencyCode::CNY);
    let before = engine.get_snapshot();
    let coord = CageQueryCoordinator::new();
    let backend = MockCageBackend::new(sample_id(1)).with_cli_outputs(vec![
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: valid_capabilities_json(),
            stderr: Vec::new(),
        }),
        Ok(CliCallOutput {
            exit_code: 0,
            stdout: serde_json::to_vec(&json!({
                "protocol": 1,
                "status": "completed",
                "data": {
                    "vm_running": true,
                    "ready": true,
                    "network_open": true,
                    "network_paused": false,
                    "safety": { "gate": { "mode": "open", "policy_verified": true, "fault": false, "until": "2099-01-01T00:00:00Z" } }
                }
            }))
            .unwrap(),
            stderr: Vec::new(),
        }),
    ]);

    let out = execute_cage_probe_with_backend(
        &backend,
        &coord,
        Path::new(r"C:\Program Files\ClaudeCage\resources\cage.exe"),
        Duration::from_secs(5),
        || 1_700_000_000_000,
    )
    .unwrap();
    assert_eq!(out.view.environment, CageEnvironmentState::Running);
    assert_eq!(out.view.network, CageNetworkState::ReportedOpen);
    let after = engine.get_snapshot();
    assert_eq!(before, after);
}

#[test]
fn test_status_sanitized_no_projects_paths_or_raw_errors_leaked() {
    let now = parse_rfc3339_utc_ms("2026-12-16T05:00:00Z").unwrap();
    let raw_reply = serde_json::to_vec(&json!({
        "protocol": 1,
        "config_path": r"C:\Users\SecretName\.claude-cage\config.json",
        "status": "completed",
        "data": {
            "vm_running": true,
            "ready": true,
            "network_open": true,
            "network_paused": false,
            "network_error": r"C:\Users\SecretName\proxy_secret",
            "projects": [r"C:\Users\SecretName\Documents\PrivateRepo"],
            "project_groups": [{ "name": "SecretGroup" }],
            "location": { "ip": "203.0.113.42" },
            "safety": {
                "gate": {
                    "mode": "open",
                    "policy_verified": true,
                    "fault": false,
                    "until": "2026-12-16T05:02:00Z"
                }
            }
        }
    }))
    .unwrap();

    let (view, _) = map_status_reply_to_cage_view(0, &raw_reply, now);
    let serialized = serde_json::to_string(&view).unwrap();
    assert!(!serialized.contains("SecretName"));
    assert!(!serialized.contains("PrivateRepo"));
    assert!(!serialized.contains("SecretGroup"));
    assert!(!serialized.contains("203.0.113.42"));
    assert!(!serialized.contains("projects"));
    assert!(!serialized.contains("config_path"));
    assert!(serialized.contains("\"checkedAt\""));
    assert!(serialized.contains("\"expiresAt\""));
}

// =========================================================================
// 7. Window Hard Allowlist & Zero-Side-Effect Tests (P1-02)
// =========================================================================

#[test]
fn test_window_allowlist_rejects_five_unauthorized_windows_across_both_commands_with_zero_side_effects() {
    let engine = crate::monitor::MonitorEngine::new_in_memory(crate::config::CurrencyCode::CNY);
    let snap_before = engine.get_snapshot();
    let coord = CageQueryCoordinator::new();

    let unauthorized = [
        ("ball", "tauri://localhost/ball.html"),
        ("main", "tauri://localhost/index.html"),
        ("edge-dock", "tauri://localhost/edge-dock.html"),
        ("ball-menu", "tauri://localhost/ball-menu.html"),
        ("approve", "tauri://localhost/approve.html"),
    ];

    let mut denial_count = 0usize;
    for (label, url) in unauthorized {
        // Command 1: cage_candidate -> DENIED, probe never invoked
        let mut candidate_side_effect = false;
        let err_cand = cage_candidate_with(label, url, false, || {
            candidate_side_effect = true;
            true
        })
        .unwrap_err();
        assert_eq!(err_cand.code, FusionErrorCode::Denied, "label={label}");
        assert!(!err_cand.retryable, "DENIED must not be retryable");
        assert!(!candidate_side_effect, "cage_candidate side effect leaked for {label}");

        // Direct entry point also denies
        let err_cand_direct = cage_candidate_for_window(label, url, false).unwrap_err();
        assert_eq!(err_cand_direct.code, FusionErrorCode::Denied);
        denial_count += 1;

        // Command 2: cage_status_once -> DENIED, probe never invoked, seq unchanged
        let mut status_side_effect = false;
        let err_stat = cage_status_once_with(label, url, false, || {
            status_side_effect = true;
            Ok(CageView::unknown(0))
        })
        .unwrap_err();
        assert_eq!(err_stat.code, FusionErrorCode::Denied, "label={label}");
        assert!(!err_stat.retryable);
        assert!(!status_side_effect, "cage_status_once side effect leaked for {label}");

        let err_stat_direct = cage_status_once_for_window(label, url, false, &coord).unwrap_err();
        assert_eq!(err_stat_direct.code, FusionErrorCode::Denied);
        denial_count += 1;
    }

    assert_eq!(denial_count, 10);
    assert_eq!(coord.current_seq(), 0, "coordinator seq must remain 0 on denied requests");
    assert_eq!(engine.get_snapshot(), snap_before, "MonitorSnapshot must remain untouched");
}

#[test]
fn test_window_allowlist_rejects_remote_origins_wrong_paths_and_credentials_with_zero_side_effects() {
    let coord = CageQueryCoordinator::new();
    let bad_urls = [
        ("https://evil.example/dashboard.html", false),
        ("http://127.0.0.1:8084/dashboard.html", false),
        ("http://localhost:1420/dashboard.html", false), // dev URL disallowed when is_dev=false
        ("chrome-extension://abcdef/dashboard.html", true),
        ("file:///C:/Users/demo/dashboard.html", true),
        ("tauri://user:pass@localhost/dashboard.html", true),
        ("tauri://localhost/index.html", false),
        ("tauri://localhost/ball.html", false),
        ("tauri://localhost/", false),
        ("not a valid url", true),
    ];

    for (url, is_dev) in bad_urls {
        let mut side_effect = false;
        let err1 = cage_candidate_with("dashboard", url, is_dev, || {
            side_effect = true;
            true
        })
        .unwrap_err();
        assert_eq!(err1.code, FusionErrorCode::Denied, "url={url}");
        assert!(!side_effect);

        let err2 = cage_status_once_with("dashboard", url, is_dev, || {
            side_effect = true;
            Ok(CageView::unknown(0))
        })
        .unwrap_err();
        assert_eq!(err2.code, FusionErrorCode::Denied, "url={url}");
        assert!(!side_effect);

        let err2_direct = cage_status_once_for_window("dashboard", url, is_dev, &coord).unwrap_err();
        assert_eq!(err2_direct.code, FusionErrorCode::Denied, "url={url}");
    }
    assert_eq!(coord.current_seq(), 0);
}

#[test]
fn test_window_allowlist_accepts_bundled_dashboard_and_dev_dashboard_origins() {
    for (url, is_dev) in [
        ("tauri://localhost/dashboard.html", false),
        ("http://tauri.localhost/dashboard.html", false),
        ("https://tauri.localhost/dashboard.html", false),
        ("http://localhost:1420/dashboard.html", true),
    ] {
        assert_eq!(
            verify_cage_label_and_url("dashboard", url, is_dev),
            Ok(()),
            "should accept dashboard url={url} is_dev={is_dev}"
        );
    }
}
