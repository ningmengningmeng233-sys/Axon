//! 绿色版自升级全链路单测与 4 类必过故障注入测试：
//! 1. 篡改清单 Ed25519 签名 -> 拒装，旧版 exe 与 data/ 原封不动
//! 2. ZIP / 二进制 SHA-256 不匹配 -> 拒装，清理 `.part` / `.staged`，旧版 exe 原封不动
//! 3. 下载连接中断 / HTTP 错误 / 超时 -> 拒装，清理临时文件，旧版 exe 原封不动
//! 4. 原子替换失败与新版启动自检失败 -> 自动从 `.old` 回滚恢复 `Axon.exe`，`data/secrets.enc` 100% 无损

use super::edition::{BuildEdition, CURRENT_EDITION};
use super::manifest::{
    current_platform_arch, exact_edition_asset_key, verify_update_manifest_json,
    verify_update_manifest_json_for_edition, AssetKind, ManifestError,
};
use super::swap::{
    build_stored_zip_bytes, commit_portable_swap_with, failed_exe_path, old_exe_path,
    part_download_path, pending_marker_path, staged_exe_path, StartupCheckOutcome, SwapError,
};
use super::{UpdateManager, UpdateStateKind};
use crate::config::ProxyMode;
use crate::crypto_util::sha256_hex;
use crate::remote_config::canonicalize_json_value;
use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn gen_test_keypair() -> (Ed25519KeyPair, [u8; 32]) {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let mut pub32 = [0u8; 32];
    pub32.copy_from_slice(kp.public_key().as_ref());
    (kp, pub32)
}

fn sign_manifest_value(mut val: serde_json::Value, kp: &Ed25519KeyPair) -> String {
    let canonical = canonicalize_json_value(&val, true).unwrap();
    let sig = kp.sign(canonical.as_bytes());
    let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());
    val.as_object_mut()
        .unwrap()
        .insert("signature".to_string(), serde_json::Value::String(sig_b64));
    serde_json::to_string(&val).unwrap()
}

struct PortableSandbox {
    _dir: tempfile::TempDir,
    exe_dir: PathBuf,
    exe_path: PathBuf,
    secrets_path: PathBuf,
    config_path: PathBuf,
    old_exe_bytes: Vec<u8>,
    secrets_bytes: Vec<u8>,
    config_bytes: Vec<u8>,
}

impl PortableSandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe_dir = dir.path().join("智枢");
        let data_dir = exe_dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(exe_dir.join("portable.flag"), b"").unwrap();

        let exe_path = exe_dir.join("Axon.exe");
        let old_exe_bytes = build_fake_exe_with_edition("OLD_V2_3_0", CURRENT_EDITION);
        fs::write(&exe_path, &old_exe_bytes).unwrap();

        let secrets_path = data_dir.join("secrets.enc");
        let secrets_bytes =
            b"DPAPI_ENCRYPTED_USER_SECRETS_VAULT_DO_NOT_TOUCH_998877665544332211".to_vec();
        fs::write(&secrets_path, &secrets_bytes).unwrap();

        let config_path = data_dir.join("config.json");
        let config_bytes = br#"{"port":3927,"onboarding_profile":"full","update_policy":"notify"}"#.to_vec();
        fs::write(&config_path, &config_bytes).unwrap();

        Self {
            _dir: dir,
            exe_dir,
            exe_path,
            secrets_path,
            config_path,
            old_exe_bytes,
            secrets_bytes,
            config_bytes,
        }
    }

    fn assert_old_exe_and_data_intact(&self) {
        assert_eq!(
            fs::read(&self.exe_path).expect("Axon.exe must exist"),
            self.old_exe_bytes,
            "original Axon.exe must remain 100% untouched/restored"
        );
        self.assert_data_dir_intact();
    }

    fn assert_data_dir_intact(&self) {
        assert_eq!(
            fs::read(&self.secrets_path).expect("data/secrets.enc must exist"),
            self.secrets_bytes,
            "data/secrets.enc must remain 100% byte-for-byte intact"
        );
        assert_eq!(
            fs::read(&self.config_path).expect("data/config.json must exist"),
            self.config_bytes,
            "data/config.json must remain 100% byte-for-byte intact"
        );
        // Ensure zero updater marker/temp files were ever created inside data/
        let mut data_names: Vec<String> = fs::read_dir(self.exe_dir.join("data"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        data_names.sort();
        assert_eq!(data_names, vec!["config.json", "secrets.enc"]);
    }

    fn assert_no_temp_staging_leftovers(&self) {
        assert!(
            !part_download_path(&self.exe_dir).exists(),
            ".axon_update_download.part must be cleaned up"
        );
        assert!(
            !staged_exe_path(&self.exe_path).exists(),
            "Axon.exe.staged must be cleaned up"
        );
    }
}

enum MockRouteReply {
    Full {
        status: &'static str,
        content_type: &'static str,
        body: Vec<u8>,
    },
}

async fn spawn_mock_update_server(
    manifest_reply: MockRouteReply,
    asset_reply: MockRouteReply,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let asset_hits = Arc::new(AtomicUsize::new(0));
    let asset_hits_bg = Arc::clone(&asset_hits);

    let manifest_arc = Arc::new(manifest_reply);
    let asset_arc = Arc::new(asset_reply);

    let handle = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_rep = Arc::clone(&manifest_arc);
            let a_rep = Arc::clone(&asset_arc);
            let hits = Arc::clone(&asset_hits_bg);
            tokio::spawn(async move {
                let mut req_buf = [0u8; 2048];
                let n = match sock.read(&mut req_buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let req_head = String::from_utf8_lossy(&req_buf[..n]);
                let first_line = req_head.lines().next().unwrap_or("");
                let is_manifest = first_line.contains("/latest.json");
                let reply = if is_manifest {
                    m_rep.as_ref()
                } else {
                    hits.fetch_add(1, Ordering::SeqCst);
                    a_rep.as_ref()
                };

                match reply {
                    MockRouteReply::Full {
                        status,
                        content_type,
                        body,
                    } => {
                        let header = format!(
                            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            content_type,
                            body.len()
                        );
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                        let _ = sock.shutdown().await;
                    }
                }
            });
        }
    });

    (format!("http://127.0.0.1:{}", addr.port()), asset_hits, handle)
}

fn build_fake_exe_with_edition(tag: &str, edition: BuildEdition) -> Vec<u8> {
    let mut out = b"MZ\x90\x00AXON_PORTABLE_".to_vec();
    out.extend_from_slice(tag.as_bytes());
    out.push(b'_');
    out.extend_from_slice(&edition.marker_bytes_vec());
    out.extend_from_slice(b"_TAIL_PAYLOAD");
    out
}

fn build_manifest_json_for_edition(
    kp: &Ed25519KeyPair,
    version: &str,
    asset_url: &str,
    sha256: &str,
    size: usize,
    asset_kind: &str,
    edition: BuildEdition,
) -> String {
    let (platform, arch) = current_platform_arch();
    let key = exact_edition_asset_key(platform, arch, edition);
    let mut assets = serde_json::Map::new();
    assets.insert(
        key,
        serde_json::json!({
            "url": asset_url,
            "sha256": sha256,
            "size": size,
            "asset_kind": asset_kind,
            "edition": edition.as_str(),
            "platform": platform,
            "arch": arch,
        }),
    );
    let val = serde_json::json!({
        "schema_version": 2,
        "version": version,
        "min_version": "2.0.0",
        "published_at": "2026-12-31T08:00:00Z",
        "channel": "public",
        "notes": "v2.6.0 双轨绿色版一键升级与规则/多开模块。",
        "release_url": "https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.6.0",
        "assets": assets,
    });
    sign_manifest_value(val, kp)
}

fn build_manifest_json_for_url(
    kp: &Ed25519KeyPair,
    version: &str,
    asset_url: &str,
    sha256: &str,
    size: usize,
    asset_kind: &str,
) -> String {
    build_manifest_json_for_edition(
        kp,
        version,
        asset_url,
        sha256,
        size,
        asset_kind,
        CURRENT_EDITION,
    )
}

// ============================================================================
// 故障注入 (1)：篡改 Ed25519 签名（篡改版本号/下载链接/伪造签名/错误公钥） -> 严禁下载或替换
// ============================================================================
#[tokio::test]
async fn fault_injection_1_tampered_ed25519_manifest_signature_is_rejected() {
    let sb = PortableSandbox::new();
    let (kp, trusted_pub) = gen_test_keypair();
    let (attacker_kp, _) = gen_test_keypair();

    let evil_exe = b"MZ_ATTACKER_PAYLOAD";
    let evil_zip = build_stored_zip_bytes(&[("智枢/Axon.exe", evil_exe)]);
    let evil_sha = sha256_hex(&evil_zip);

    // 1a. 签名后篡改清单内容（例如篡改版本号或下载链接）
    let valid_signed = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.4.0/axon.zip",
        &evil_sha,
        evil_zip.len(),
        "zip",
    );
    let tampered_url_json = valid_signed.replace("v2.4.0/axon.zip", "v2.4.0/evil.zip");
    assert!(matches!(
        verify_update_manifest_json(&tampered_url_json, &trusted_pub, true),
        Err(ManifestError::Signature(_))
    ));

    // 1b. 攻击者使用非受信任私钥伪造完整签名清单并托管在服务端
    let placeholder_url = "http://127.0.0.1:9/axon.zip";
    let forged_placeholder = build_manifest_json_for_url(
        &attacker_kp,
        "2.9.9",
        placeholder_url,
        &evil_sha,
        evil_zip.len(),
        "zip",
    );

    let (base_url, asset_hits, srv) = spawn_mock_update_server(
        MockRouteReply::Full {
            status: "200 OK",
            content_type: "application/json",
            body: forged_placeholder.into_bytes(),
        },
        MockRouteReply::Full {
            status: "200 OK",
            content_type: "application/zip",
            body: evil_zip,
        },
    )
    .await;

    let manifest_url = format!("{}/latest.json", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        trusted_pub,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    );

    // 后台静默检查必须拒绝伪造清单（不得进入 Available）
    let bg_status = mgr
        .check_for_update(false, &ProxyMode::Direct, None, |_| {})
        .await
        .expect("background check degrades silently without throwing");
    assert_eq!(bg_status.state, UpdateStateKind::Idle);

    // 手动检查与强行 apply 均必须报 Security 错误，且对升级包发起的下载请求数严格为 0
    let manual_err = mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("manual check must reject tampered signature");
    assert!(matches!(manual_err, crate::AppError::Security(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::Error);

    let apply_err = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("apply must reject tampered manifest signature");
    assert!(matches!(apply_err, crate::AppError::Security(_)));
    assert_eq!(
        asset_hits.load(Ordering::SeqCst),
        0,
        "must NEVER request asset URL when manifest signature fails"
    );

    sb.assert_no_temp_staging_leftovers();
    sb.assert_old_exe_and_data_intact();
    srv.abort();
}

// ============================================================================
// 故障注入 (2)：ZIP / 二进制 SHA-256 不匹配 -> 拒装，清理 `.part` 与 `.staged`，旧版无损
// ============================================================================
#[tokio::test]
async fn fault_injection_2_sha256_mismatch_rejects_and_cleans_staging_files() {
    let sb = PortableSandbox::new();
    let (kp, pub32) = gen_test_keypair();

    let expected_zip = build_stored_zip_bytes(&[(
        "智枢/Axon.exe",
        b"MZ\x90\x00GENUINE_NEW_AXON_V2_4_0",
    )]);
    let expected_sha = sha256_hex(&expected_zip);

    // CDN/传输层返回被篡改的 ZIP 字节（与签名清单中的 SHA-256 不一致）
    let corrupted_zip = build_stored_zip_bytes(&[(
        "智枢/Axon.exe",
        b"MZ\x90\x00TAMPERED_CDN_BINARY_PAYLOAD",
    )]);

    // 先绑定随机端口，再用真实地址构造合法签名清单
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    // 使用动态服务：对 /latest.json 返回引用自身端口的有效签名清单，对 /pkg.zip 返回篡改字节
    let listener = TcpListener::bind(("127.0.0.1", port)).await;
    let listener = match listener {
        Ok(l) => l,
        Err(_) => TcpListener::bind("127.0.0.1:0").await.unwrap(),
    };
    let actual_port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", actual_port);
    let asset_url = format!("{}/pkg.zip", base_url);
    let signed_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        &asset_url,
        &expected_sha,
        corrupted_zip.len(),
        "zip",
    );

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_body = signed_manifest.clone().into_bytes();
            let a_body = corrupted_zip.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let body = if head.contains("/latest.json") {
                    m_body
                } else {
                    a_body
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    );

    let check_st = mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect("signed manifest check succeeds");
    assert_eq!(check_st.state, UpdateStateKind::Available);

    let apply_err = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("SHA-256 mismatch must be rejected");
    assert!(matches!(apply_err, crate::AppError::Security(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::Error);
    assert!(mgr
        .status()
        .error
        .unwrap_or_default()
        .contains("SHA-256"));

    sb.assert_no_temp_staging_leftovers();
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    sb.assert_old_exe_and_data_intact();
    srv.abort();
}

// ============================================================================
// 故障注入 (3)：下载中途断流 / HTTP 500 错误 -> 拒装，清理 `.part`，旧版无损
// ============================================================================
#[tokio::test]
async fn fault_injection_3_download_interrupted_or_http_error_preserves_old_exe() {
    let sb = PortableSandbox::new();
    let (kp, pub32) = gen_test_keypair();

    let full_exe = vec![b'A'; 32_768];
    let expected_sha = sha256_hex(&full_exe);

    // 3a. 下载中途 TCP 连接断开（声明 32768 字节，仅发 4096 字节后断连）
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);
    let asset_url = format!("{}/Axon.exe", base_url);
    let signed_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        &asset_url,
        &expected_sha,
        full_exe.len(),
        "exe",
    );

    let mode_flag = Arc::new(AtomicUsize::new(0)); // 0 = truncated drop, 1 = HTTP 502
    let mode_bg = Arc::clone(&mode_flag);
    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_body = signed_manifest.clone().into_bytes();
            let mode = mode_bg.load(Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                if head.contains("/latest.json") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        m_body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&m_body).await;
                    let _ = sock.shutdown().await;
                } else if mode == 0 {
                    let hdr = "HTTP/1.1 200 OK\r\nContent-Length: 32768\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&[b'A'; 4096]).await;
                    drop(sock);
                } else {
                    let hdr = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 11\r\nConnection: close\r\n\r\nbad gateway";
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.shutdown().await;
                }
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(3),
    );

    // 场景 3a：半途断连
    let err_trunc = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("truncated download must fail");
    assert!(matches!(err_trunc, crate::AppError::Io(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::Error);
    sb.assert_no_temp_staging_leftovers();
    sb.assert_old_exe_and_data_intact();

    // 场景 3b：HTTP 502 错误
    mode_flag.store(1, Ordering::SeqCst);
    let err_502 = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("HTTP 502 download must fail");
    assert!(matches!(err_502, crate::AppError::Io(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::Error);
    sb.assert_no_temp_staging_leftovers();
    sb.assert_old_exe_and_data_intact();

    srv.abort();
}

// ============================================================================
// 故障注入 (4)：原子替换失败 & 启动期健康自检失败 -> 自动从 `.old` 回滚恢复 `Axon.exe` 且 `data/secrets.enc` 100% 无损
// ============================================================================
#[tokio::test]
async fn fault_injection_4_swap_and_startup_self_check_failures_auto_rollback_preserving_data() {
    let sb = PortableSandbox::new();
    let (kp, pub32) = gen_test_keypair();

    let new_exe_bytes = build_fake_exe_with_edition("NEW_V2_4_0", CURRENT_EDITION);
    let new_zip_bytes = build_stored_zip_bytes(&[
        ("智枢/portable.flag", b""),
        ("智枢/Axon.exe", &new_exe_bytes),
    ]);
    let zip_sha = sha256_hex(&new_zip_bytes);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);
    let asset_url = format!("{}/智枢-v2.4.0-Windows轻量精简版.zip", base_url);
    let signed_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        &asset_url,
        &zip_sha,
        new_zip_bytes.len(),
        "zip",
    );

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_body = signed_manifest.clone().into_bytes();
            let a_body = new_zip_bytes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let body = if head.contains("/latest.json") {
                    m_body
                } else {
                    a_body
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        pub32,
        manifest_url.clone(),
        manifest_url.clone(),
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    );

    // 阶段 4a：模拟将 `Axon.exe` 改名为 `Axon.exe.old` 后，`Axon.exe.staged -> Axon.exe` 提权/杀软拦截失败
    let swap_fail = mgr
        .download_verify_and_swap_with(
            &ProxyMode::Direct,
            None,
            |_| {},
            |_staged, _target| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated AV lock during promote",
                ))
            },
        )
        .await
        .expect_err("promote failure must trigger swap rollback");
    assert!(matches!(swap_fail, crate::AppError::Io(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::RolledBack);
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    sb.assert_no_temp_staging_leftovers();
    sb.assert_old_exe_and_data_intact();

    // 阶段 4b：正常完成原子替换（`Axon.exe` 变为 v2.4.0，`Axon.exe.old` 保留 v2.3.0，写入 `.update_pending.json`），
    // 随后模拟新版首次启动时健康自检失败 -> 自动把 `Axon.exe.old` 回滚恢复为 `Axon.exe`！
    let ready_st = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect("normal swap succeeds");
    assert_eq!(ready_st.state, UpdateStateKind::Ready);
    assert_eq!(fs::read(&sb.exe_path).unwrap(), new_exe_bytes);
    assert_eq!(
        fs::read(old_exe_path(&sb.exe_path)).unwrap(),
        sb.old_exe_bytes
    );
    assert!(pending_marker_path(&sb.exe_dir).is_file());
    sb.assert_data_dir_intact();

    // 模拟新版（v2.4.0）启动，但启动健康自检探针报错
    let booted_new_mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.4.0",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    );
    let outcome = booted_new_mgr
        .run_startup_self_check_with(None, |_marker| {
            Err("simulated WebView2 / runtime self-check failure".into())
        });
    assert!(matches!(outcome, StartupCheckOutcome::RolledBack { .. }));
    assert_eq!(booted_new_mgr.status().state, UpdateStateKind::RolledBack);
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!failed_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());

    // 验证 `Axon.exe` 已 100% 恢复为旧版字节，且 `data/secrets.enc` 与 `data/config.json` 100% 无损！
    sb.assert_old_exe_and_data_intact();
    srv.abort();
}

// ============================================================================
// 正向全链路 + 防 Zip-Slip 穿越 + 生产 HTTPS 强制校验单测
// ============================================================================
#[tokio::test]
async fn happy_path_upgrade_and_healthy_startup_cleans_old_backup_and_blocks_zip_slip_or_plain_http() {
    let sb = PortableSandbox::new();
    let (kp, pub32) = gen_test_keypair();

    // 1. 生产策略（allow_loopback_http = false）必须拦截 http://127.0.0.1；
    // 测试策略（allow_loopback_http = true）仍必须拦截外部明文 http://evil.example.com
    let dummy_sha = "a".repeat(64);
    let loopback_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        "http://127.0.0.1:8080/pkg.zip",
        &dummy_sha,
        128,
        "zip",
    );
    assert!(matches!(
        verify_update_manifest_json(&loopback_manifest, &pub32, false),
        Err(ManifestError::InsecureUrl(_))
    ));
    let remote_http_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        "http://releases.example.com/pkg.zip",
        &dummy_sha,
        128,
        "zip",
    );
    assert!(matches!(
        verify_update_manifest_json(&remote_http_manifest, &pub32, true),
        Err(ManifestError::InsecureUrl(_))
    ));

    // 2. Zip-Slip 路径穿越攻击包（即便通过了签名与 SHA-256 校验，提取前中央目录扫描也必须直接拒绝！）
    let zip_slip_bytes = build_stored_zip_bytes(&[
        ("../../evil.dll", b"MALICIOUS_DLL"),
        ("智枢/Axon.exe", b"MZ\x90\x00NEW_EXE"),
    ]);
    let slip_zip_path = sb.exe_dir.join("slip_test.zip");
    fs::write(&slip_zip_path, &zip_slip_bytes).unwrap();
    let slip_res =
        super::swap::extract_verified_zip_to_staged(&slip_zip_path, &staged_exe_path(&sb.exe_path));
    fs::remove_file(&slip_zip_path).unwrap();
    assert!(slip_res.is_err(), "Zip-Slip archive must be rejected");
    assert!(!staged_exe_path(&sb.exe_path).exists());

    // 3. 正向完整升级（Windows 环境下使用真实 Deflate 压缩 ZIP 验证 .NET 流式解压，其他平台用 Stored ZIP）
    let new_exe_bytes = build_fake_exe_with_edition("GENUINE_RELEASE_V2_4_0", CURRENT_EDITION);
    let release_zip_bytes = create_test_release_zip(&sb.exe_dir, &new_exe_bytes);
    let zip_sha = sha256_hex(&release_zip_bytes);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);
    let asset_url = format!("{}/axon-v2.4.0.zip", base_url);
    let signed_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        &asset_url,
        &zip_sha,
        release_zip_bytes.len(),
        "zip",
    );

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_body = signed_manifest.clone().into_bytes();
            let a_body = release_zip_bytes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let body = if head.contains("/latest.json") {
                    m_body
                } else {
                    a_body
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        pub32,
        "http://127.0.0.1:1/unreachable_primary.json".into(),
        manifest_url.clone(),
        true,
        Duration::from_secs(2),
        Duration::from_secs(10),
    );

    // 验证主源不可达时自动回退备源并成功完成检查与原子替换
    let avail = mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect("fallback manifest succeeds");
    assert_eq!(avail.state, UpdateStateKind::Available);
    assert_eq!(avail.latest_version.as_deref(), Some("2.4.0"));

    let ready = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await
        .expect("deflate zip download + verify + extract + swap succeeds");
    assert_eq!(ready.state, UpdateStateKind::Ready);
    assert_eq!(fs::read(&sb.exe_path).unwrap(), new_exe_bytes);
    assert!(old_exe_path(&sb.exe_path).is_file());
    assert!(pending_marker_path(&sb.exe_dir).is_file());

    // 新版 v2.4.0 启动通过健康自检 -> 自动清理 `.old` 与 `.update_pending.json`
    let v24_mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.4.0",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(2),
        Duration::from_secs(5),
    );
    let startup_out = v24_mgr.run_startup_self_check(None);
    assert_eq!(
        startup_out,
        StartupCheckOutcome::HealthyUpgraded {
            from_version: "2.3.0".into(),
            to_version: "2.4.0".into(),
        }
    );
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    assert_eq!(fs::read(&sb.exe_path).unwrap(), new_exe_bytes);
    sb.assert_data_dir_intact();

    // 再次检查更新应返回 UpToDate
    let up_to_date = v24_mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .unwrap();
    assert_eq!(up_to_date.state, UpdateStateKind::UpToDate);
    assert_eq!(AssetKind::default(), AssetKind::Zip);

    srv.abort();
}

// ============================================================================
// 启动自检失败且 `.old` 备份缺失 -> 必须返回 `RollbackFailed` / `Error`，绝不误报 `RolledBack`
// ============================================================================
#[test]
fn startup_self_check_failure_with_missing_old_backup_reports_rollback_failed_error() {
    let sb = PortableSandbox::new();
    let (_, pub32) = gen_test_keypair();
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.4.0",
        pub32,
        "http://127.0.0.1:1/latest.json".into(),
        "http://127.0.0.1:1/latest.json".into(),
        true,
        Duration::from_secs(2),
        Duration::from_secs(5),
    );

    // 场景 A：合法 `.update_pending.json` 自检失败，但 `.old` 备份文件不存在
    let exe_sha = super::swap::sha256_file_hex(&sb.exe_path).unwrap();
    let marker = super::swap::UpdatePendingMarker {
        schema_version: 2,
        edition: CURRENT_EDITION.as_str().into(),
        from_version: "2.3.0".into(),
        to_version: "2.4.0".into(),
        old_exe_sha256: "0".repeat(64),
        new_exe_sha256: exe_sha,
        created_unix: 1_700_000_000,
    };
    let marker_path = pending_marker_path(&sb.exe_dir);
    fs::write(&marker_path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();
    assert!(!old_exe_path(&sb.exe_path).exists());

    let outcome = mgr.run_startup_self_check_with(None, |_m| {
        Err("simulated startup health probe failure".into())
    });
    match outcome {
        StartupCheckOutcome::RollbackFailed {
            from_version,
            failed_version,
            reason,
            rollback_error,
        } => {
            assert_eq!(from_version, "2.3.0");
            assert_eq!(failed_version, "2.4.0");
            assert!(reason.contains("simulated startup health probe failure"));
            assert!(rollback_error.contains(".old"));
        }
        other => panic!("expected RollbackFailed when .old is missing, got {:?}", other),
    }
    let st = mgr.status();
    assert_eq!(st.state, UpdateStateKind::RollbackFailed);
    assert_ne!(st.state, UpdateStateKind::RolledBack);
    let err_text = st.error.unwrap_or_default();
    assert!(
        err_text.contains(".old") && err_text.contains("失败"),
        "error message should diagnose failed rollback: {}",
        err_text
    );
    assert!(!marker_path.exists());
    sb.assert_data_dir_intact();

    // 场景 B：损坏的 `.update_pending.json` 且 `.old` 缺失 -> 同样返回 RollbackFailed / Error
    fs::write(&marker_path, b"{not-valid-json").unwrap();
    let corrupted_outcome = mgr.run_startup_self_check(None);
    assert!(
        matches!(corrupted_outcome, StartupCheckOutcome::RollbackFailed { .. }),
        "corrupted marker with missing .old must return RollbackFailed, got {:?}",
        corrupted_outcome
    );
    assert_eq!(mgr.status().state, UpdateStateKind::RollbackFailed);
    assert_ne!(mgr.status().state, UpdateStateKind::RolledBack);
    sb.assert_data_dir_intact();

    // 场景 C：拉起新版失败且 `.old` 缺失 -> rollback_after_relaunch_failure 也必须报告 RollbackFailed 而非 RolledBack
    let rb_status = mgr.rollback_after_relaunch_failure("simulated spawn error", None);
    assert_eq!(rb_status.state, UpdateStateKind::RollbackFailed);
    assert_ne!(rb_status.state, UpdateStateKind::RolledBack);
    assert!(rb_status.error.unwrap_or_default().contains(".old"));
    sb.assert_data_dir_intact();
}

fn create_test_release_zip(work_parent: &Path, exe_bytes: &[u8]) -> Vec<u8> {
    #[cfg(windows)]
    {
        let stage_root = work_parent.join("_deflate_build");
        let app_dir = stage_root.join("智枢");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(app_dir.join("Axon.exe"), exe_bytes).unwrap();
        fs::write(app_dir.join("portable.flag"), b"").unwrap();
        let out_zip = work_parent.join("_deflate_out.zip");
        let status = crate::infra::exec::hidden_command_str("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory($env:SRC_DIR, $env:DST_ZIP, [System.IO.Compression.CompressionLevel]::Optimal, $false, [System.Text.Encoding]::UTF8)",
            ])
            .env("SRC_DIR", &stage_root)
            .env("DST_ZIP", &out_zip)
            .status()
            .unwrap();
        let _ = fs::remove_dir_all(&stage_root);
        if status.success() && out_zip.is_file() {
            let data = fs::read(&out_zip).unwrap();
            let _ = fs::remove_file(&out_zip);
            return data;
        }
    }
    let _ = work_parent;
    build_stored_zip_bytes(&[("智枢/portable.flag", b""), ("智枢/Axon.exe", exe_bytes)])
}

#[tokio::test]
async fn github_release_fallback_notifies_without_auto_apply_and_refuses_unsigned_swap() {
    let sb = PortableSandbox::new();
    let (_kp, pub32) = gen_test_keypair();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);
    let release_json = serde_json::json!({
        "tag_name": "v2.4.0",
        "name": "智枢 v2.4.0",
        "body": "新增双通道智能更新提醒与上游引擎同步",
        "html_url": "https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0",
        "draft": false,
        "prerelease": false
    })
    .to_string();

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let body = release_json.clone().into_bytes();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                if head.contains("/latest.json") {
                    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                }
                let _ = sock.shutdown().await;
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let gh_url = format!("{}/releases/latest", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    )
    .with_github_releases_urls(gh_url.clone(), gh_url);

    let st = mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect("GitHub Releases fallback should notify on 404 latest.json");
    assert_eq!(st.state, UpdateStateKind::Available);
    assert_eq!(st.latest_version.as_deref(), Some("2.4.0"));
    assert!(!st.can_auto_apply, "GitHub Release fallback must be remind-only");
    assert!(st.download_url.is_none());
    assert!(st.sha256.is_none());
    assert_eq!(
        st.release_url.as_deref(),
        Some("https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0")
    );

    // Unsigned GitHub Release MUST NEVER trigger binary replacement!
    let swap_res = mgr
        .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
        .await;
    assert!(
        swap_res.is_err(),
        "download_verify_and_swap must refuse unsigned GitHub Release fallback"
    );
    sb.assert_old_exe_and_data_intact();
    srv.abort();
}

#[tokio::test]
async fn signature_tampering_never_falls_back_to_github_releases() {
    let sb = PortableSandbox::new();
    let (kp, _pub32) = gen_test_keypair();
    let (_wrong_kp, wrong_pub32) = gen_test_keypair();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);
    let tampered_manifest = build_manifest_json_for_url(
        &kp,
        "2.4.0",
        &format!("{}/pkg.zip", base_url),
        &"a".repeat(64),
        1024,
        "zip",
    );
    let release_json = serde_json::json!({
        "tag_name": "v2.4.0",
        "name": "智枢 v2.4.0",
        "body": "should never be used after signature tamper",
        "html_url": "https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0",
        "draft": false,
        "prerelease": false
    })
    .to_string();

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let m_body = tampered_manifest.clone().into_bytes();
            let g_body = release_json.clone().into_bytes();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let body = if head.contains("/latest.json") { m_body } else { g_body };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let manifest_url = format!("{}/latest.json", base_url);
    let gh_url = format!("{}/releases/latest", base_url);
    let mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.3.0",
        wrong_pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    )
    .with_github_releases_urls(gh_url.clone(), gh_url);

    let err = mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("signature failure must fail closed without falling back to unsigned release");
    assert!(matches!(err, crate::AppError::Security(_)));
    assert_eq!(mgr.status().state, UpdateStateKind::Error);
    srv.abort();
}

#[test]
fn github_release_parser_rejects_draft_prerelease_and_untrusted_html_url() {
    use super::manifest::{parse_github_release_json, ManifestError};

    let draft = r#"{"tag_name":"v2.4.0","html_url":"https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0","draft":true,"prerelease":false}"#;
    assert!(matches!(
        parse_github_release_json(draft, false),
        Err(ManifestError::InvalidSchema(_))
    ));

    let pre = r#"{"tag_name":"v2.4.0-rc1","html_url":"https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0-rc1","draft":false,"prerelease":true}"#;
    assert!(matches!(
        parse_github_release_json(pre, false),
        Err(ManifestError::InvalidSchema(_))
    ));

    let evil_url = r#"{"tag_name":"v2.4.0","html_url":"https://evil.example.com/phish","draft":false,"prerelease":false}"#;
    assert!(matches!(
        parse_github_release_json(evil_url, false),
        Err(ManifestError::InsecureUrl(_))
    ));

    let ok = r###"{"tag_name":"v2.4.0","name":"智枢 v2.4.0","body":"## 更新亮点\n- 修复问题","html_url":"https://github.com/ningmengningmeng233-sys/Axon/releases/tag/v2.4.0","draft":false,"prerelease":false}"###;
    let parsed = parse_github_release_json(ok, false).expect("trusted release parses");
    assert_eq!(parsed.version_str, "2.4.0");
    assert!(parsed.notes.contains("智枢 v2.4.0"));
}

// ============================================================================
// 裁决 1 双轨更新器必测 6 项回归用例
// ============================================================================

#[tokio::test]
async fn dual_track_1_same_edition_upgrade_succeeds_for_lite_and_full() {
    for edition in [BuildEdition::Lite, BuildEdition::Full] {
        let sb = PortableSandbox::new();
        let old_ed_exe = build_fake_exe_with_edition("OLD_251", edition);
        fs::write(&sb.exe_path, &old_ed_exe).unwrap();

        let (kp, pub32) = gen_test_keypair();
        let new_exe = build_fake_exe_with_edition("NEW_260", edition);
        let zip_bytes = build_stored_zip_bytes(&[("智枢/Axon.exe", &new_exe)]);
        let zip_sha = sha256_hex(&zip_bytes);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{}", port);
        let asset_url = format!("{}/axon-v2.6.0-{}.zip", base_url, edition.as_str());
        let signed = build_manifest_json_for_edition(
            &kp,
            "2.6.0",
            &asset_url,
            &zip_sha,
            zip_bytes.len(),
            "portable_zip",
            edition,
        );

        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let m = signed.clone().into_bytes();
                let a = zip_bytes.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let body = if head.contains("/latest.json") { m } else { a };
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let manifest_url = format!("{}/latest.json", base_url);
        let mgr = UpdateManager::new_for_test(
            Some(sb.exe_path.clone()),
            "2.5.1",
            pub32,
            manifest_url.clone(),
            manifest_url.clone(),
            true,
            Duration::from_secs(3),
            Duration::from_secs(5),
        )
        .with_edition(edition);

        let st = mgr
            .check_for_update(true, &ProxyMode::Direct, None, |_| {})
            .await
            .expect("same-edition check succeeds");
        assert_eq!(st.state, UpdateStateKind::Available);
        assert!(st.can_auto_apply);

        let ready = mgr
            .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
            .await
            .expect("same-edition swap succeeds");
        assert_eq!(ready.state, UpdateStateKind::Ready);
        assert_eq!(fs::read(&sb.exe_path).unwrap(), new_exe);

        // 验证 UpdatePendingMarker schema_version == 2 且记录准确 edition
        let marker_raw = fs::read_to_string(pending_marker_path(&sb.exe_dir)).unwrap();
        let marker: super::swap::UpdatePendingMarker = serde_json::from_str(&marker_raw).unwrap();
        assert_eq!(marker.schema_version, 2);
        assert_eq!(marker.edition, edition.as_str());

        let booted = UpdateManager::new_for_test(
            Some(sb.exe_path.clone()),
            "2.6.0",
            pub32,
            manifest_url.clone(),
            manifest_url,
            true,
            Duration::from_secs(3),
            Duration::from_secs(5),
        )
        .with_edition(edition);
        assert_eq!(
            booted.run_startup_self_check(None),
            StartupCheckOutcome::HealthyUpgraded {
                from_version: "2.5.1".into(),
                to_version: "2.6.0".into(),
            }
        );
        sb.assert_data_dir_intact();
        srv.abort();
    }
}

#[tokio::test]
async fn dual_track_2_and_3_bidirectional_cross_edition_rejection_at_manifest_and_binary_layers() {
    for (client_ed, wrong_ed) in [
        (BuildEdition::Lite, BuildEdition::Full),
        (BuildEdition::Full, BuildEdition::Lite),
    ] {
        let sb = PortableSandbox::new();
        let orig_exe = build_fake_exe_with_edition("ORIG_251", client_ed);
        fs::write(&sb.exe_path, &orig_exe).unwrap();
        let (kp, pub32) = gen_test_keypair();
        let (platform, arch) = current_platform_arch();

        // A. 清单键名虽为 client_ed，但签名覆盖的 edition 字段声明为 wrong_ed -> 必须报 EditionMismatch
        let key = exact_edition_asset_key(platform, arch, client_ed);
        let mut assets = serde_json::Map::new();
        assets.insert(
            key,
            serde_json::json!({
                "url": "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/wrong.zip",
                "sha256": "b".repeat(64),
                "size": 1024,
                "asset_kind": "portable_zip",
                "edition": wrong_ed.as_str(),
                "platform": platform,
                "arch": arch,
            }),
        );
        let bad_manifest = sign_manifest_value(
            serde_json::json!({
                "schema_version": 2,
                "version": "2.6.0",
                "min_version": "2.0.0",
                "published_at": "2026-12-31T08:00:00Z",
                "channel": "public",
                "notes": "bad edition",
                "assets": assets,
            }),
            &kp,
        );
        assert!(matches!(
            verify_update_manifest_json_for_edition(
                &bad_manifest,
                &pub32,
                true,
                client_ed,
                platform,
                arch,
            ),
            Err(ManifestError::EditionMismatch(_))
        ));

        // B. 清单合法声明 client_ed，但 ZIP 内实际塞入 wrong_ed 版 EXE -> 解包后静态扫描必须拒装并清理暂存！
        let wrong_exe = build_fake_exe_with_edition("WRONG_BIN", wrong_ed);
        let wrong_zip = build_stored_zip_bytes(&[("智枢/Axon.exe", &wrong_exe)]);
        let wrong_sha = sha256_hex(&wrong_zip);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{}", port);
        let asset_url = format!("{}/sneaky.zip", base_url);
        let signed = build_manifest_json_for_edition(
            &kp,
            "2.6.0",
            &asset_url,
            &wrong_sha,
            wrong_zip.len(),
            "portable_zip",
            client_ed,
        );

        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let m = signed.clone().into_bytes();
                let a = wrong_zip.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let body = if head.contains("/latest.json") { m } else { a };
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        // 预先植入旧暂存与旧 pending，确认被主动清理
        fs::write(staged_exe_path(&sb.exe_path), b"stale_staged").unwrap();
        fs::write(pending_marker_path(&sb.exe_dir), b"stale_pending").unwrap();

        let manifest_url = format!("{}/latest.json", base_url);
        let mgr = UpdateManager::new_for_test(
            Some(sb.exe_path.clone()),
            "2.5.1",
            pub32,
            manifest_url.clone(),
            manifest_url,
            true,
            Duration::from_secs(3),
            Duration::from_secs(5),
        )
        .with_edition(client_ed);

        let err = mgr
            .download_verify_and_swap(&ProxyMode::Direct, None, |_| {})
            .await
            .expect_err("wrong-edition binary inside zip must be rejected");
        assert!(matches!(err, crate::AppError::Security(_)));
        assert_eq!(mgr.status().state, UpdateStateKind::Error);
        assert!(!mgr.status().can_auto_apply);
        sb.assert_no_temp_staging_leftovers();
        assert!(!pending_marker_path(&sb.exe_dir).exists());
        assert_eq!(fs::read(&sb.exe_path).unwrap(), orig_exe);
        sb.assert_data_dir_intact();
        srv.abort();
    }
}

#[tokio::test]
async fn dual_track_4_only_other_edition_available_rejects_forbids_generic_fallback_and_cleans_staging() {
    let sb = PortableSandbox::new();
    let (kp, pub32) = gen_test_keypair();
    let (platform, arch) = current_platform_arch();

    // 清单包含 Full 资产 + 通用键 windows_x64/default/any + 顶层 download_url，但故意缺少 Lite 资产！
    let full_key = exact_edition_asset_key(platform, arch, BuildEdition::Full);
    let mut assets = serde_json::Map::new();
    assets.insert(
        full_key,
        serde_json::json!({
            "url": "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/full.zip",
            "sha256": "c".repeat(64),
            "size": 2048,
            "asset_kind": "portable_zip",
            "edition": "full",
            "platform": platform,
            "arch": arch,
        }),
    );
    for generic_key in ["windows_x64", "default", "any"] {
        assets.insert(
            generic_key.to_string(),
            serde_json::json!({
                "url": "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/generic.zip",
                "sha256": "d".repeat(64),
                "size": 2048,
                "asset_kind": "portable_zip",
                "edition": "full",
                "platform": platform,
                "arch": arch,
            }),
        );
    }
    let only_full_manifest = sign_manifest_value(
        serde_json::json!({
            "schema_version": 2,
            "version": "2.6.0",
            "min_version": "2.0.0",
            "published_at": "2026-12-31T08:00:00Z",
            "channel": "public",
            "notes": "only full available",
            "download_url": "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/top.zip",
            "sha256": "e".repeat(64),
            "assets": assets,
        }),
        &kp,
    );

    let (base_url, asset_hits, srv) = spawn_mock_update_server(
        MockRouteReply::Full {
            status: "200 OK",
            content_type: "application/json",
            body: only_full_manifest.into_bytes(),
        },
        MockRouteReply::Full {
            status: "200 OK",
            content_type: "application/zip",
            body: b"SHOULD_NEVER_DOWNLOAD".to_vec(),
        },
    )
    .await;

    // 预先存在旧暂存和旧待自检标记，检查失败后必须被彻底清理
    fs::write(part_download_path(&sb.exe_dir), b"old_part").unwrap();
    fs::write(staged_exe_path(&sb.exe_path), b"old_staged").unwrap();
    fs::write(pending_marker_path(&sb.exe_dir), b"old_pending").unwrap();

    let manifest_url = format!("{}/latest.json", base_url);
    let lite_mgr = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.5.1",
        pub32,
        manifest_url.clone(),
        manifest_url,
        true,
        Duration::from_secs(3),
        Duration::from_secs(5),
    )
    .with_edition(BuildEdition::Lite);

    let err = lite_mgr
        .check_for_update(true, &ProxyMode::Direct, None, |_| {})
        .await
        .expect_err("Lite client must reject Full-only manifest without falling back to generic keys");
    assert!(matches!(err, crate::AppError::Security(_)));
    assert_eq!(lite_mgr.status().state, UpdateStateKind::Error);
    assert!(!lite_mgr.status().can_auto_apply);
    assert!(lite_mgr.status().download_url.is_none());
    assert_eq!(asset_hits.load(Ordering::SeqCst), 0);
    sb.assert_no_temp_staging_leftovers();
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    sb.assert_old_exe_and_data_intact();
    srv.abort();
}

#[test]
fn dual_track_5_v2_manifest_omits_legacy_v251_auto_apply_keys_for_safe_remind_only_migration() {
    let (kp, pub32) = gen_test_keypair();
    let signed_v2 = build_manifest_json_for_edition(
        &kp,
        "2.6.0",
        "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/axon-lite.zip",
        &"f".repeat(64),
        4096,
        "portable_zip",
        BuildEdition::Lite,
    );

    let parsed: serde_json::Value = serde_json::from_str(&signed_v2).unwrap();
    // 裁决 1 铁律：schema_version == 2 必须故意不写顶层 download_url 与通用键 windows_x64/default/any，
    // 确保现网 v2.5.1（仅认 schema_version == 1 且回退通用键）无法自动替换，而是安全走仅提醒迁移流程！
    assert_eq!(parsed["schema_version"], 2);
    assert!(parsed.get("download_url").is_none());
    let assets = parsed["assets"].as_object().unwrap();
    for legacy_key in ["windows_x64", "windows-x86_64", "win-x64", "windows", "default", "any"] {
        assert!(
            !assets.contains_key(legacy_key),
            "v2 manifest must NOT contain legacy key '{}'",
            legacy_key
        );
    }

    // 模拟现网 v2.5.1 解析逻辑：只接受 schema_version == 1
    let v251_accepts_auto_apply = parsed["schema_version"].as_u64() == Some(1);
    assert!(
        !v251_accepts_auto_apply,
        "legacy v2.5.1 must reject v2 manifest and fall back to remind-only migration"
    );

    // 而新 v2.6.0 Lite 客户端能正常验签并精确匹配
    let (platform, arch) = current_platform_arch();
    let verified = verify_update_manifest_json_for_edition(
        &signed_v2,
        &pub32,
        false,
        BuildEdition::Lite,
        platform,
        arch,
    )
    .expect("v2.6.0 Lite verifies v2 manifest");
    assert_eq!(verified.edition, BuildEdition::Lite);
    assert_eq!(verified.version_str, "2.6.0");
}

#[test]
fn dual_track_6_cached_wrong_edition_staged_and_pending_marker_reject_and_rollback() {
    let sb = PortableSandbox::new();
    let lite_orig = build_fake_exe_with_edition("ORIG_LITE_251", BuildEdition::Lite);
    fs::write(&sb.exe_path, &lite_orig).unwrap();

    // A. 预先暂存一份错版（Full）二进制，直接调用 commit_portable_swap_with 必须在动 Axon.exe 前拦截！
    let wrong_staged = staged_exe_path(&sb.exe_path);
    let full_bin = build_fake_exe_with_edition("WRONG_FULL_260", BuildEdition::Full);
    fs::write(&wrong_staged, &full_bin).unwrap();
    let swap_err = commit_portable_swap_with(
        &sb.exe_path,
        &wrong_staged,
        "2.5.1",
        "2.6.0",
        BuildEdition::Lite,
        |s, t| fs::rename(s, t),
    )
    .expect_err("commit_portable_swap_with must reject pre-staged wrong-edition binary");
    assert!(matches!(swap_err, SwapError::EditionMismatch(_)));
    assert!(!wrong_staged.exists(), "wrong-edition staged exe must be deleted");
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    assert_eq!(fs::read(&sb.exe_path).unwrap(), lite_orig);
    sb.assert_data_dir_intact();

    // B. 模拟启动自检时 `.update_pending.json` 声明的版别与当前运行版别不符 -> 自动从 `.old` 回滚恢复且无损 data/！
    fs::write(old_exe_path(&sb.exe_path), &lite_orig).unwrap();
    fs::write(&sb.exe_path, &full_bin).unwrap();
    let bad_marker = super::swap::UpdatePendingMarker {
        schema_version: 2,
        edition: "full".into(),
        from_version: "2.5.1".into(),
        to_version: "2.6.0".into(),
        old_exe_sha256: sha256_hex(&lite_orig),
        new_exe_sha256: sha256_hex(&full_bin),
        created_unix: 1_700_000_000,
    };
    fs::write(
        pending_marker_path(&sb.exe_dir),
        serde_json::to_vec_pretty(&bad_marker).unwrap(),
    )
    .unwrap();

    let (_, pub32) = gen_test_keypair();
    let lite_boot = UpdateManager::new_for_test(
        Some(sb.exe_path.clone()),
        "2.6.0",
        pub32,
        "http://127.0.0.1:1/latest.json".into(),
        "http://127.0.0.1:1/latest.json".into(),
        true,
        Duration::from_secs(2),
        Duration::from_secs(5),
    )
    .with_edition(BuildEdition::Lite);

    let outcome = lite_boot.run_startup_self_check(None);
    assert!(matches!(outcome, StartupCheckOutcome::RolledBack { .. }));
    assert_eq!(lite_boot.status().state, UpdateStateKind::RolledBack);
    assert_eq!(fs::read(&sb.exe_path).unwrap(), lite_orig);
    assert!(!old_exe_path(&sb.exe_path).exists());
    assert!(!pending_marker_path(&sb.exe_dir).exists());
    sb.assert_data_dir_intact();
}
