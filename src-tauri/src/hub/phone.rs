//! 安卓手机 ADB 探测、同 Wi-Fi 无线调试连接与官方 Platform-Tools 按需下载。

use crate::config::ProxyMode;
use crate::infra::exec::{find_adb_bin, find_in_path, run_cmd_bytes_timeout, run_cmd_timeout};
use crate::infra::http::{build_http_client, proxy_candidates_for_url};
use super::services::is_local_port_open;
use super::{AdbDeviceInfo, HubActionResult, PhoneAdbStatus};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneUiElement {
    pub label: String,
    pub center_x: i32,
    pub center_y: i32,
    pub clickable: bool,
    pub editable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneScreenState {
    pub serial: String,
    pub focused_window: String,
    pub sensitive_blocked: bool,
    pub sensitive_reason: Option<String>,
    pub ui_elements: Vec<PhoneUiElement>,
    pub screenshot_base64: Option<String>,
    pub note: String,
}

pub fn parse_adb_devices_output(stdout: &str) -> Vec<AdbDeviceInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("List of devices")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        if !matches!(state, "device" | "unauthorized" | "offline" | "recovery") {
            continue;
        }
        let mut model = String::new();
        for token in parts {
            if let Some(m) = token.strip_prefix("model:") {
                model = m.replace('_', " ");
                break;
            }
        }
        if model.is_empty() {
            model = serial.to_string();
        }
        out.push(AdbDeviceInfo {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
        });
    }
    out
}

pub fn inspect_phone_adb(data_bin_dir: Option<&Path>) -> PhoneAdbStatus {
    let adb_path = find_adb_bin(data_bin_dir);
    let scrcpy_installed = find_in_path(&["scrcpy.exe", "scrcpy"]).is_some();
    let Some(adb) = adb_path else {
        return PhoneAdbStatus {
            adb_installed: false,
            adb_path: None,
            scrcpy_installed,
            devices: Vec::new(),
            hint: "本机尚未安装手机调试组件（ADB），点右侧「按需下载官方 ADB」即可，不会撑大智枢安装包。".to_string(),
        };
    };

    let adb_timeout = if is_local_port_open(5037) {
        Duration::from_secs(4)
    } else {
        Duration::from_secs(10)
    };
    let devices = match run_cmd_timeout(&adb, &["devices", "-l"], adb_timeout) {
        Ok(stdout) => parse_adb_devices_output(&stdout),
        Err(_) => Vec::new(),
    };
    let online_cnt = devices.iter().filter(|d| d.state == "device").count();
    let unauth_cnt = devices.iter().filter(|d| d.state == "unauthorized").count();
    let hint = if online_cnt > 0 {
        format!(
            "已连接 {} 台手机，Muse / 云电脑现在可以直接联动操控手机。",
            online_cnt
        )
    } else if unauth_cnt > 0 {
        "手机已插上，但屏幕弹出的「允许 USB 调试」还没点确定，请解锁手机点一下允许。".to_string()
    } else {
        "ADB 已就绪！用数据线插上手机（打开开发者选项 → USB 调试），或在下方输入无线调试 IP:端口即可连上。".to_string()
    };

    PhoneAdbStatus {
        adb_installed: true,
        adb_path: Some(adb.display().to_string()),
        scrcpy_installed,
        devices,
        hint,
    }
}

pub(crate) fn sanitize_host_port(raw: &str) -> Result<String, AppError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 {
        return Err(AppError::Config(
            "请输入正确的手机无线调试地址，例如 192.168.1.8:5555".into(),
        ));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-'))
        || !s.contains(':')
    {
        return Err(AppError::Config(
            "地址格式不对，应为「IP:端口」，例如 192.168.1.8:5555".into(),
        ));
    }
    Ok(s.to_string())
}

pub fn parse_adb_pair_result(stdout: &str, stderr: &str) -> Result<String, AppError> {
    let combined = format!("{}\n{}", stdout, stderr);
    if combined.to_ascii_lowercase().contains("successfully paired") {
        let summary = if !stdout.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Ok(format!("[OK] 无线配对成功：{}", summary));
    }
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        "ADB 未返回 successfully paired 确认"
    };
    Err(AppError::Config(format!("无线配对失败：{}", detail)))
}

pub fn adb_connect_wireless(
    data_bin_dir: Option<&Path>,
    addr: &str,
    pair_code: Option<&str>,
) -> Result<HubActionResult, AppError> {
    let clean_addr = sanitize_host_port(addr)?;
    let adb = find_adb_bin(data_bin_dir)
        .ok_or_else(|| AppError::Config("未找到 ADB，请先点「按需下载官方 ADB」。".into()))?;

    if let Some(code) = pair_code.map(str::trim).filter(|c| !c.is_empty()) {
        if !code.chars().all(|c| c.is_ascii_digit()) || code.len() != 6 {
            return Err(AppError::Config("无线配对码应为 6 位数字".into()));
        }
        let out = run_cmd_timeout(&adb, &["pair", &clean_addr, code], Duration::from_secs(10))
            .map_err(|e| AppError::Config(format!("无线配对失败：{}", e)))?;
        let message = parse_adb_pair_result(&out, "")?;
        super::invalidate_hub_env_cache();
        return Ok(HubActionResult {
            ok: true,
            message,
            url: None,
            detail: Some(out),
        });
    }

    let out = run_cmd_timeout(&adb, &["connect", &clean_addr], Duration::from_secs(10))
        .map_err(|e| AppError::Config(format!("连接手机失败：{}", e)))?;
    let ok = out.to_ascii_lowercase().contains("connected to");
    super::invalidate_hub_env_cache();
    Ok(HubActionResult {
        ok,
        message: if ok {
            format!("[OK] 手机已无线连通（{}）", clean_addr)
        } else {
            format!("未能连上 {}：{}", clean_addr, out.trim())
        },
        url: None,
        detail: Some(out),
    })
}

pub async fn download_official_adb(
    data_bin_dir: &Path,
    proxy_mode: &ProxyMode,
) -> Result<HubActionResult, AppError> {
    if let Some(existing) = find_adb_bin(Some(data_bin_dir)) {
        return Ok(HubActionResult {
            ok: true,
            message: "本机已就绪 ADB，无需重复下载。".to_string(),
            url: None,
            detail: Some(existing.display().to_string()),
        });
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = (data_bin_dir, proxy_mode);
        return Err(AppError::Config(
            "当前系统请通过官方链接手动下载 Android Platform-Tools。".into(),
        ));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(data_bin_dir)?;
        let url = "https://dl.google.com/android/repository/platform-tools-latest-darwin.zip";
        let proxy_candidates = proxy_candidates_for_url(url, proxy_mode).await;

        let mut zip_bytes: Option<Vec<u8>> = None;
        let mut last_err = String::from("下载超时");
        for px_opt in proxy_candidates {
            let Ok(client) = build_http_client(
                px_opt.as_deref(),
                Duration::from_secs(10),
                Duration::from_secs(90),
            ) else {
                continue;
            };
            match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(b) if b.len() > 500_000 => {
                        zip_bytes = Some(b.to_vec());
                        break;
                    }
                    Ok(b) => last_err = format!("下载内容异常（仅 {} 字节）", b.len()),
                    Err(e) => last_err = e.to_string(),
                },
                Ok(resp) => last_err = format!("HTTP {}", resp.status()),
                Err(e) => last_err = e.to_string(),
            }
        }
        let bytes = zip_bytes.ok_or_else(|| {
            AppError::Tunnel(format!(
                "下载官方 macOS ADB 失败（{}），可先用 Homebrew 安装 `brew install --cask android-platform-tools`。",
                last_err
            ))
        })?;

        let stage_id = uuid::Uuid::new_v4().simple().to_string();
        let stage_dir = data_bin_dir.join(format!(".adb_stage_{}", stage_id));
        let zip_path = data_bin_dir.join(format!(".adb_dl_{}.zip", stage_id));
        std::fs::create_dir_all(&stage_dir)?;
        if let Err(e) = std::fs::write(&zip_path, &bytes) {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e.into());
        }
        let zip_for_extract = zip_path.clone();
        let stage_for_extract = stage_dir.clone();
        let extract = tokio::task::spawn_blocking(move || {
            let z = zip_for_extract.to_string_lossy().to_string();
            let d = stage_for_extract.to_string_lossy().to_string();
            run_cmd_timeout(
                Path::new("/usr/bin/unzip"),
                &["-o", &z, "-d", &d],
                Duration::from_secs(30),
            )
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        let _ = std::fs::remove_file(&zip_path);
        if let Err(e) = extract {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(AppError::Io(format!("解压 macOS ADB 失败：{}", e)));
        }

        let staged_pt = stage_dir.join("platform-tools");
        let staged_adb = staged_pt.join("adb");
        if !staged_adb.is_file() {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(AppError::Io("解压完成但未找到 adb 程序".into()));
        }
        let _ = std::fs::set_permissions(&staged_adb, std::fs::Permissions::from_mode(0o755));
        let adb_check = staged_adb.clone();
        let sig_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
            let p = adb_check.to_string_lossy().to_string();
            run_cmd_timeout(
                Path::new("/usr/bin/codesign"),
                &["--verify", "--strict", &p],
                Duration::from_secs(12),
            )?;
            let dv = std::process::Command::new("/usr/bin/codesign")
                .args(["-dv", "--verbose=2", &p])
                .output()
                .map_err(|e| format!("codesign -dv failed: {}", e))?;
            let info = format!(
                "{}\n{}",
                String::from_utf8_lossy(&dv.stdout),
                String::from_utf8_lossy(&dv.stderr)
            );
            if !dv.status.success()
                || !crate::platform::codesign_output_matches_vendor(&info, "Google")
            {
                return Err("macOS codesign signer is not Google".into());
            }
            Ok(())
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        if let Err(reason) = sig_res {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(AppError::Security(format!(
                "安全校验未通过：adb 未通过 Google 官方数字签名校验（{}），已清理临时目录",
                reason
            )));
        }

        let dest_pt = data_bin_dir.join("platform-tools");
        if dest_pt.exists() {
            let _ = std::fs::remove_dir_all(&dest_pt);
        }
        if let Err(e) = std::fs::rename(&staged_pt, &dest_pt) {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&stage_dir);
        let adb_bin = dest_pt.join("adb");
        super::invalidate_hub_env_cache();
        return Ok(HubActionResult {
            ok: true,
            message: "[OK] 官方 macOS ADB 已按需装入数据目录，插上手机即可检测！".to_string(),
            url: None,
            detail: Some(adb_bin.display().to_string()),
        });
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(data_bin_dir)?;
        let url = "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
        let proxy_candidates = proxy_candidates_for_url(url, proxy_mode).await;

        let mut zip_bytes: Option<Vec<u8>> = None;
        let mut last_err = String::from("下载超时");
        for px_opt in proxy_candidates {
            let Ok(client) = build_http_client(
                px_opt.as_deref(),
                Duration::from_secs(10),
                Duration::from_secs(90),
            ) else {
                continue;
            };
            match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(b) if b.len() > 500_000 => {
                        zip_bytes = Some(b.to_vec());
                        break;
                    }
                    Ok(b) => last_err = format!("下载内容异常（仅 {} 字节）", b.len()),
                    Err(e) => last_err = e.to_string(),
                },
                Ok(resp) => last_err = format!("HTTP {}", resp.status()),
                Err(e) => last_err = e.to_string(),
            }
        }
        let bytes = zip_bytes.ok_or_else(|| {
            AppError::Tunnel(format!(
                "下载官方 ADB 失败（{}），可先点「去官网下载」手动解压到 data/bin/platform-tools。",
                last_err
            ))
        })?;

        let stage_id = uuid::Uuid::new_v4().simple().to_string();
        let stage_dir = data_bin_dir.join(format!(".adb_stage_{}", stage_id));
        let zip_path = data_bin_dir.join(format!(".adb_dl_{}.zip", stage_id));
        std::fs::create_dir_all(&stage_dir)?;
        if let Err(e) = std::fs::write(&zip_path, &bytes) {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e.into());
        }
        let dest_str = stage_dir.display().to_string().replace('\'', "''");
        let zip_str = zip_path.display().to_string().replace('\'', "''");
        let ps_script = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            zip_str, dest_str
        );
        let extract = tokio::task::spawn_blocking(move || {
            run_cmd_timeout(
                Path::new("powershell"),
                &["-NoProfile", "-Command", &ps_script],
                Duration::from_secs(30),
            )
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        let _ = std::fs::remove_file(&zip_path);
        if let Err(e) = extract {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(AppError::Io(format!("解压 ADB 失败：{}", e)));
        }

        let staged_pt = stage_dir.join("platform-tools");
        let staged_pt_check = staged_pt.clone();
        let sig_res = tokio::task::spawn_blocking(move || {
            verify_staged_adb_dir_windows(&staged_pt_check)
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        if let Err(reason) = sig_res {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(AppError::Security(format!(
                "安全校验未通过：ADB 组件未通过 Google 官方数字签名校验（{}），已清理临时目录",
                reason
            )));
        }

        let dest_pt = data_bin_dir.join("platform-tools");
        if dest_pt.exists() {
            let _ = std::fs::remove_dir_all(&dest_pt);
        }
        if let Err(e) = std::fs::rename(&staged_pt, &dest_pt) {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&stage_dir);
        let adb_exe = dest_pt.join("adb.exe");
        super::invalidate_hub_env_cache();
        Ok(HubActionResult {
            ok: true,
            message: "[OK] 官方 ADB 已按需装入数据目录，插上手机即可检测！".to_string(),
            url: None,
            detail: Some(adb_exe.display().to_string()),
        })
    }
}

#[cfg(windows)]
pub fn verify_staged_adb_dir_windows(pt_dir: &Path) -> Result<(), String> {
    let adb_exe = pt_dir.join("adb.exe");
    if !adb_exe.is_file() {
        return Err("missing adb.exe in platform-tools".into());
    }
    crate::platform::win::verify_pe_authenticode(&adb_exe, "Google")?;
    for dll_name in ["AdbWinApi.dll", "AdbWinUsbApi.dll"] {
        let dll = pt_dir.join(dll_name);
        if dll.is_file() {
            crate::platform::win::verify_pe_authenticode(&dll, "Google")
                .map_err(|e| format!("{}: {}", dll_name, e))?;
        }
    }
    Ok(())
}

fn parse_wlan_ipv4_from_adb(adb: &Path, serial: &str) -> Option<String> {
    if let Ok(route) = run_cmd_timeout(
        adb,
        &["-s", serial, "shell", "ip", "route"],
        Duration::from_secs(4),
    ) {
        for line in route.lines() {
            if line.contains("wlan0") {
                let toks: Vec<&str> = line.split_whitespace().collect();
                for w in toks.windows(2) {
                    if w[0] == "src" && w[1].split('.').count() == 4 {
                        return Some(w[1].to_string());
                    }
                }
            }
        }
    }
    if let Ok(addr_out) = run_cmd_timeout(
        adb,
        &["-s", serial, "shell", "ip", "-f", "inet", "addr", "show", "wlan0"],
        Duration::from_secs(4),
    ) {
        for line in addr_out.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("inet ") {
                if let Some(ip) = rest.split('/').next().map(str::trim) {
                    if ip.split('.').count() == 4 && !ip.starts_with("127.") {
                        return Some(ip.to_string());
                    }
                }
            }
        }
    }
    None
}

/// One-click convert a USB-connected Android device to wireless ADB over Wi-Fi (port 5555).
pub fn usb_to_wireless_adb(data_bin_dir: Option<&Path>) -> Result<HubActionResult, AppError> {
    let status = inspect_phone_adb(data_bin_dir);
    let adb_path_str = status
        .adb_path
        .ok_or_else(|| AppError::Config("未找到 ADB，请先点击按需下载官方 ADB".into()))?;
    let adb = Path::new(&adb_path_str);

    let usb_dev = status
        .devices
        .iter()
        .find(|d| d.state == "device" && !d.serial.contains(':'))
        .ok_or_else(|| {
            AppError::Config(
                "未检测到通过 USB 数据线已授权连接的手机（请先插线并在手机上点允许 USB 调试）"
                    .into(),
            )
        })?;

    let ip = parse_wlan_ipv4_from_adb(adb, &usb_dev.serial).ok_or_else(|| {
        AppError::Config(
            "未能读到手机的 Wi-Fi 局域网 IP，请确认手机和电脑连在同一个 Wi-Fi 后重试".into(),
        )
    })?;

    run_cmd_timeout(adb, &["-s", &usb_dev.serial, "tcpip", "5555"], Duration::from_secs(6))
        .map_err(|e| AppError::Tunnel(format!("开启手机无线端口失败：{}", e)))?;
    std::thread::sleep(Duration::from_millis(750));

    let target = format!("{}:5555", ip);
    let conn = run_cmd_timeout(adb, &["connect", &target], Duration::from_secs(8))
        .map_err(|e| AppError::Tunnel(format!("无线连接 {} 失败：{}", target, e)))?;
    super::invalidate_hub_env_cache();
    let lower = conn.to_ascii_lowercase();
    let ok = lower.contains("connected to") || lower.contains("already connected");
    Ok(HubActionResult {
        ok,
        message: if ok {
            format!("[OK] 已切为 Wi-Fi 无线连接（{}），现在可以拔掉数据线了！", target)
        } else {
            format!("已开启手机 5555 端口，但连接 {} 未成功：{}", target, conn.trim())
        },
        url: None,
        detail: Some(target),
    })
}

fn resolve_target_serial(data_bin_dir: Option<&Path>, requested: Option<&str>) -> Result<(std::path::PathBuf, String), AppError> {
    let status = inspect_phone_adb(data_bin_dir);
    let adb = status
        .adb_path
        .map(std::path::PathBuf::from)
        .ok_or_else(|| AppError::Config("本机尚未配置 ADB".into()))?;
    let ready: Vec<&AdbDeviceInfo> = status
        .devices
        .iter()
        .filter(|d| d.state == "device")
        .collect();
    if ready.is_empty() {
        return Err(AppError::State("当前没有已授权在线的手机设备".into()));
    }
    if let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = ready.iter().find(|d| d.serial == req) {
            return Ok((adb, found.serial.clone()));
        }
        return Err(AppError::Config(format!("未找到设备序列号 {}", req)));
    }
    Ok((adb, ready[0].serial.clone()))
}

pub fn check_sensitive_phone_screen(focused: &str, ui_xml: &str) -> Option<&'static str> {
    let f_low = focused.to_ascii_lowercase();
    for kw in [
        "alipaygphone",
        "com.eg.android.alipaygphone",
        "wallet",
        "tenpay",
        "unionpay",
        "icbc",
        "chinamworld",
        "cmbchina",
        "masterclear",
        "bank",
    ] {
        if f_low.contains(kw) {
            return Some("检测到支付/网银/恢复出厂设置界面，已自动拦截屏幕读取与遥控操作");
        }
    }
    for kw in [
        "付款码",
        "向商家付款",
        "收银台",
        "支付密码",
        "指纹支付",
        "短信验证码",
        "银行卡",
        "重置手机",
        "恢复出厂",
        "verification code",
        "enter pin",
        "one-time password",
    ] {
        if ui_xml.contains(kw) || ui_xml.to_ascii_lowercase().contains(kw) {
            return Some("检测到验证码、密码或资金支付关键词，已自动暂停自动操控，请用户本人查看手机");
        }
    }
    None
}

fn extract_focused_window(dumpsys_out: &str) -> String {
    for line in dumpsys_out.lines() {
        let t = line.trim();
        if t.contains("mCurrentFocus")
            || t.contains("mFocusedApp")
            || t.contains("topResumedActivity")
            || t.contains("mResumedActivity")
        {
            if let Some((_, rest)) = t.split_once('=') {
                let clean = rest.trim();
                if !clean.is_empty() && clean != "null" {
                    return clean.to_string();
                }
            }
        }
    }
    String::new()
}

fn query_focused_window(adb: &Path, serial: &str) -> String {
    // Android 11-16 / HyperOS moved mCurrentFocus/mFocusedApp out of `dumpsys window windows`
    // into `dumpsys window displays`, and exposes `topResumedActivity` via activity service.
    for cmd in [
        "dumpsys window displays | grep -E 'mCurrentFocus|mFocusedApp'",
        "dumpsys activity activities | grep -E 'topResumedActivity|mResumedActivity'",
    ] {
        if let Ok(out) = run_cmd_timeout(adb, &["-s", serial, "shell", cmd], Duration::from_secs(4)) {
            let found = extract_focused_window(&out);
            if !found.is_empty() {
                return found;
            }
        }
    }
    let fallback = run_cmd_timeout(
        adb,
        &["-s", serial, "shell", "dumpsys", "window", "windows"],
        Duration::from_secs(5),
    )
    .unwrap_or_default();
    extract_focused_window(&fallback)
}

fn parse_attr(node: &str, attr: &str) -> Option<String> {
    let pat = format!("{}=\"", attr);
    let idx = node.find(&pat)?;
    let after = &node[idx + pat.len()..];
    let end = after.find('"')?;
    Some(after[..end].to_string())
}

fn parse_bounds_center(bounds: &str) -> Option<(i32, i32)> {
    // [x1,y1][x2,y2]
    let inner = bounds.trim().strip_prefix('[')?;
    let (p1, p2_raw) = inner.split_once("][")?;
    let p2 = p2_raw.strip_suffix(']')?;
    let (x1s, y1s) = p1.split_once(',')?;
    let (x2s, y2s) = p2.split_once(',')?;
    let x1: i32 = x1s.parse().ok()?;
    let y1: i32 = y1s.parse().ok()?;
    let x2: i32 = x2s.parse().ok()?;
    let y2: i32 = y2s.parse().ok()?;
    Some(((x1 + x2) / 2, (y1 + y2) / 2))
}

fn parse_ui_elements(xml: &str) -> Vec<PhoneUiElement> {
    let mut out = Vec::new();
    for seg in xml.split("<node ").skip(1) {
        let text = parse_attr(seg, "text").unwrap_or_default();
        let desc = parse_attr(seg, "content-desc").unwrap_or_default();
        let clickable = parse_attr(seg, "clickable").as_deref() == Some("true");
        let class_name = parse_attr(seg, "class").unwrap_or_default();
        let editable = class_name.contains("EditText");
        let label = if !text.trim().is_empty() {
            text.trim().to_string()
        } else {
            desc.trim().to_string()
        };
        if label.is_empty() && !clickable && !editable {
            continue;
        }
        let Some((cx, cy)) = parse_attr(seg, "bounds").as_deref().and_then(parse_bounds_center) else {
            continue;
        };
        let display_label = if label.is_empty() {
            class_name.rsplit('.').next().unwrap_or("控件").to_string()
        } else {
            label.chars().take(48).collect()
        };
        out.push(PhoneUiElement {
            label: display_label,
            center_x: cx,
            center_y: cy,
            clickable,
            editable,
        });
        if out.len() >= 45 {
            break;
        }
    }
    out
}

pub fn phone_inspect_screen(
    data_bin_dir: Option<&Path>,
    serial_opt: Option<&str>,
    include_screenshot: bool,
) -> Result<PhoneScreenState, AppError> {
    let (adb, serial) = resolve_target_serial(data_bin_dir, serial_opt)?;
    let focused_window = query_focused_window(&adb, &serial);

    let _ = run_cmd_timeout(
        &adb,
        &["-s", &serial, "shell", "uiautomator", "dump", "/sdcard/.lingo_ui.xml"],
        Duration::from_secs(6),
    );
    let ui_xml = run_cmd_timeout(
        &adb,
        &["-s", &serial, "shell", "cat", "/sdcard/.lingo_ui.xml"],
        Duration::from_secs(4),
    )
    .unwrap_or_default();
    let _ = run_cmd_timeout(
        &adb,
        &["-s", &serial, "shell", "rm", "-f", "/sdcard/.lingo_ui.xml"],
        Duration::from_secs(2),
    );

    if let Some(reason) = check_sensitive_phone_screen(&focused_window, &ui_xml) {
        return Ok(PhoneScreenState {
            serial,
            focused_window,
            sensitive_blocked: true,
            sensitive_reason: Some(reason.to_string()),
            ui_elements: Vec::new(),
            screenshot_base64: None,
            note: reason.to_string(),
        });
    }

    let ui_elements = parse_ui_elements(&ui_xml);
    let mut screenshot_base64 = None;
    let mut note = format!("已提取 {} 个屏幕可交互控件及坐标", ui_elements.len());
    if include_screenshot {
        match run_cmd_bytes_timeout(
            &adb,
            &["-s", &serial, "exec-out", "screencap", "-p"],
            Duration::from_secs(8),
            2 * 1024 * 1024,
        ) {
            Ok(bytes) if !bytes.is_empty() => {
                if bytes.len() <= 40 * 1024 {
                    use base64::Engine as _;
                    screenshot_base64 =
                        Some(base64::engine::general_purpose::STANDARD.encode(&bytes));
                } else {
                    note = format!(
                        "原图 {} KB 超出安全负载上限，已返回轻量结构化控件树（可直接按 center_x/center_y 点击）",
                        bytes.len() / 1024
                    );
                }
            }
            Ok(_) => {}
            Err(e) => {
                note = format!(
                    "已提取 {} 个屏幕可交互控件及坐标（截屏未成功：{}）",
                    ui_elements.len(),
                    e
                );
            }
        }
    }

    Ok(PhoneScreenState {
        serial,
        focused_window,
        sensitive_blocked: false,
        sensitive_reason: None,
        ui_elements,
        screenshot_base64,
        note,
    })
}

pub fn phone_execute_action(
    data_bin_dir: Option<&Path>,
    serial_opt: Option<&str>,
    action: &str,
    x: Option<i32>,
    y: Option<i32>,
    x2: Option<i32>,
    y2: Option<i32>,
    text: Option<&str>,
    key: Option<&str>,
    package: Option<&str>,
) -> Result<String, AppError> {
    let (adb, serial) = resolve_target_serial(data_bin_dir, serial_opt)?;
    let focused = query_focused_window(&adb, &serial);
    if let Some(reason) = check_sensitive_phone_screen(&focused, "") {
        return Err(AppError::Security(reason.to_string()));
    }

    match action.trim().to_ascii_lowercase().as_str() {
        "tap" => {
            let (px, py) = (
                x.ok_or_else(|| AppError::Config("tap 需要 x 坐标".into()))?,
                y.ok_or_else(|| AppError::Config("tap 需要 y 坐标".into()))?,
            );
            run_cmd_timeout(
                &adb,
                &["-s", &serial, "shell", "input", "tap", &px.to_string(), &py.to_string()],
                Duration::from_secs(5),
            )
            .map_err(|e| AppError::Io(e))?;
            Ok(format!("已点击手机屏幕 ({}, {})", px, py))
        }
        "swipe" => {
            let (ax, ay, bx, by) = (
                x.ok_or_else(|| AppError::Config("swipe 需要起点 x".into()))?,
                y.ok_or_else(|| AppError::Config("swipe 需要起点 y".into()))?,
                x2.ok_or_else(|| AppError::Config("swipe 需要终点 x2".into()))?,
                y2.ok_or_else(|| AppError::Config("swipe 需要终点 y2".into()))?,
            );
            run_cmd_timeout(
                &adb,
                &[
                    "-s",
                    &serial,
                    "shell",
                    "input",
                    "swipe",
                    &ax.to_string(),
                    &ay.to_string(),
                    &bx.to_string(),
                    &by.to_string(),
                    "280",
                ],
                Duration::from_secs(5),
            )
            .map_err(|e| AppError::Io(e))?;
            Ok(format!("已从 ({},{}) 滑动到 ({},{})", ax, ay, bx, by))
        }
        "key" => {
            let k = key.unwrap_or("").trim().to_ascii_lowercase();
            let code = match k.as_str() {
                "home" => "3",
                "back" => "4",
                "enter" => "66",
                "recent" | "app_switch" => "187",
                "del" | "backspace" => "67",
                _ => return Err(AppError::Config("key 仅支持 home/back/enter/recent/del".into())),
            };
            run_cmd_timeout(
                &adb,
                &["-s", &serial, "shell", "input", "keyevent", code],
                Duration::from_secs(5),
            )
            .map_err(|e| AppError::Io(e))?;
            Ok(format!("已发送按键 {}", k))
        }
        "input" => {
            let raw = text.ok_or_else(|| AppError::Config("input 需要 text".into()))?;
            let adb_args = build_phone_input_adb_args(&serial, raw)?;
            let arg_refs: Vec<&str> = adb_args.iter().map(String::as_str).collect();
            if raw.is_ascii() {
                run_cmd_timeout(&adb, &arg_refs, Duration::from_secs(5))
                    .map_err(|e| AppError::Io(e))?;
                Ok("已输入英文内容到当前手机焦点".to_string())
            } else {
                // Non-ASCII / Chinese text: stage into Android clipboard, verify it succeeded, then trigger PASTE (KEYCODE_PASTE = 279)
                let set_out = run_cmd_timeout(&adb, &arg_refs, Duration::from_secs(5))
                    .map_err(|e| AppError::Io(format!("写入手机剪贴板失败：{}", e)))?;
                verify_adb_clipboard_set_output(&set_out)?;
                if let Ok(got) = run_cmd_timeout(
                    &adb,
                    &["-s", &serial, "shell", "cmd", "clipboard", "get", "text"],
                    Duration::from_secs(3),
                ) {
                    let got_trim = got.trim();
                    let got_low = got_trim.to_ascii_lowercase();
                    let readable = !got_trim.is_empty()
                        && !got_low.contains("unknown")
                        && !got_low.contains("no shell command")
                        && !got_low.contains("exception")
                        && !got_low.contains("error")
                        && !got_low.contains("denied");
                    if readable && got_trim != raw.trim() {
                        return Err(AppError::Config(
                            "手机剪贴板内容未更新为目标中文，已取消粘贴以防误贴旧内容".into(),
                        ));
                    }
                }
                let paste_res = run_cmd_timeout(
                    &adb,
                    &["-s", &serial, "shell", "input", "keyevent", "279"],
                    Duration::from_secs(4),
                );
                match paste_res {
                    Ok(_) => Ok("已将中文内容写入手机剪贴板并粘贴到当前输入框".to_string()),
                    Err(e) => Err(AppError::Io(format!("手机粘贴中文失败：{}", e))),
                }
            }
        }
        "open_app" => {
            let pkg = package.unwrap_or("").trim();
            if pkg.is_empty()
                || pkg.len() > 120
                || !pkg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
            {
                return Err(AppError::Config("package 包名格式不合法".into()));
            }
            run_cmd_timeout(
                &adb,
                &[
                    "-s",
                    &serial,
                    "shell",
                    "monkey",
                    "-p",
                    pkg,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
                Duration::from_secs(6),
            )
            .map_err(|e| AppError::Io(e))?;
            Ok(format!("已启动手机应用 {}", pkg))
        }
        other => Err(AppError::Config(format!("不支持的手机操作类型：{}", other))),
    }
}

fn posix_shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn verify_adb_clipboard_set_output(out: &str) -> Result<(), AppError> {
    let lower = out.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return Ok(());
    }
    for kw in [
        "unknown command",
        "no shell command",
        "exception",
        "securityexception",
        "error:",
        "failed",
        "not supported",
        "denied",
    ] {
        if lower.contains(kw) {
            return Err(AppError::Config(format!(
                "当前手机系统不支持通过 ADB 静默写入中文剪贴板（{}），已取消粘贴以防误贴旧内容",
                out.trim()
            )));
        }
    }
    Ok(())
}

pub(crate) fn build_phone_input_adb_args(
    serial: &str,
    raw: &str,
) -> Result<Vec<String>, AppError> {
    if raw.is_empty() {
        return Err(AppError::Config("input 需要非空 text".into()));
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err(AppError::Security(
            "手机输入内容包含换行或控制字符，已拦截以防命令注入".into(),
        ));
    }
    let shell_cmd = if raw.is_ascii() {
        let encoded = raw.replace(' ', "%s");
        format!("input text {}", posix_shell_single_quote(&encoded))
    } else {
        format!("cmd clipboard set text {}", posix_shell_single_quote(raw))
    };
    Ok(vec![
        "-s".to_string(),
        serial.to_string(),
        "shell".to_string(),
        shell_cmd,
    ])
}

const FORBIDDEN_ADB_MUTATION_TOKENS: &[&str] = &[
    "put",
    "delete",
    "reset",
    "input",
    "clear",
    "install",
    "uninstall",
    "rm",
    "mv",
    "cp",
    "chmod",
    "chown",
    "svc",
    "am",
    "pm",
    "monkey",
    "reboot",
    "root",
    "remount",
    "setprop",
];

/// Hard static whitelist enforcing that Android anti-risk diagnostics execute 100% read-only ADB queries.
pub fn assert_readonly_phone_adb_args(shell_tokens: &[&str]) -> Result<(), AppError> {
    if shell_tokens.is_empty() {
        return Err(AppError::Security("空 ADB shell 参数被拒绝".into()));
    }
    for tok in shell_tokens {
        let trimmed = tok.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.chars().any(|c| {
            c.is_control() || matches!(c, ';' | '&' | '|' | '`' | '$' | '>' | '<' | '(' | ')')
        }) {
            return Err(AppError::Security(
                "手机只读体检拦截了含特殊元字符的 ADB 参数".into(),
            ));
        }
        if FORBIDDEN_ADB_MUTATION_TOKENS.contains(&lower.as_str()) {
            return Err(AppError::Security(format!(
                "手机防风控体检严格保持 100% 纯只读，已拒绝写/操控类指令词：{}",
                trimmed
            )));
        }
    }

    let allowed = matches!(shell_tokens, ["getprop", _])
        || matches!(shell_tokens, ["settings", "get", "secure" | "global" | "system", _])
        || matches!(shell_tokens, ["ip", "-6", "addr", "show", "scope", "global"]);

    if !allowed {
        return Err(AppError::Security(
            "手机防风控体检仅放行只读白名单查询（getprop / settings get / ip -6 addr show）".into(),
        ));
    }
    Ok(())
}

pub fn count_global_unicast_ipv6_addrs(ip_v6_stdout: &str) -> usize {
    let mut count = 0usize;
    for line in ip_v6_stdout.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("inet6 ") else {
            continue;
        };
        let addr_part = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if addr_part.is_empty()
            || addr_part == "::1"
            || addr_part.starts_with("fe80:")
            || addr_part.starts_with("fc")
            || addr_part.starts_with("fd")
        {
            continue;
        }
        count += 1;
    }
    count
}

fn phone_tz_matches_target_country(phone_tz: &str, target_country: &str, expected_iana: &str) -> bool {
    let tz = phone_tz.trim();
    if tz.is_empty() {
        return false;
    }
    let lower = tz.to_ascii_lowercase();
    if [
        "asia/shanghai",
        "asia/chongqing",
        "asia/harbin",
        "asia/urumqi",
        "asia/beijing",
        "asia/hong_kong",
        "asia/macau",
    ]
    .contains(&lower.as_str())
    {
        return false;
    }
    if tz.eq_ignore_ascii_case(expected_iana) {
        return true;
    }
    if target_country.trim().eq_ignore_ascii_case("US") {
        return lower.starts_with("america/") || lower == "pacific/honolulu";
    }
    false
}

fn phone_locale_matches_capsule(phone_locale: &str, expected_bcp47: &str) -> bool {
    let loc = phone_locale.trim().replace('_', "-").to_ascii_lowercase();
    if loc.is_empty() {
        return true;
    }
    if (loc.starts_with("zh-cn") || loc.starts_with("zh-hans"))
        && !expected_bcp47.to_ascii_lowercase().starts_with("zh")
    {
        return false;
    }
    let exp_primary = expected_bcp47
        .split('-')
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase();
    loc.starts_with(&exp_primary)
}

/// Pure parser turning 5 read-only Android system properties into plain-Chinese anti-risk check items.
pub fn parse_phone_env_shield_props(
    sim_mcc_mnc: &str,
    location_mode: &str,
    tz: &str,
    locale: &str,
    http_proxy: &str,
    ipv6_global_addrs: usize,
    target_country: &str,
) -> Vec<crate::env_shield::diagnostic::EnvCheckItem> {
    use crate::env_shield::capsule::capsule_for_country;
    use crate::env_shield::diagnostic::EnvCheckItem;

    let expected_cap = capsule_for_country(target_country, None);
    let mut items = Vec::with_capacity(5);

    // 1. Domestic SIM MCC `460*` check
    let has_domestic_460 = sim_mcc_mnc
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .any(|tok| tok.starts_with("460"));
    items.push(if has_domestic_460 {
        EnvCheckItem {
            id: "phone_sim_mcc",
            title: "手机国内实体 SIM 卡检查".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "检测到在位国内运营商 SIM 卡（{}），海外 AI 原生客户端可直接读取卡槽归属地触发封号",
                sim_mcc_mnc.trim()
            ),
            fix_hint: Some(
                "操作前请先拔出国内 SIM 卡（或在手机双卡设置中彻底停用国内卡槽并开飞行模式连 Wi-Fi）"
                    .to_string(),
            ),
        }
    } else {
        EnvCheckItem {
            id: "phone_sim_mcc",
            title: "手机国内实体 SIM 卡检查".to_string(),
            passed: true,
            severity: "ok",
            summary: "未检测到国内 460 运营商 SIM 卡在位暴露".to_string(),
            fix_hint: None,
        }
    });

    // 2. Android system Location / GPS switch (`location_mode == 0`)
    let loc_trimmed = location_mode.trim();
    let gps_off = loc_trimmed == "0" || loc_trimmed.eq_ignore_ascii_case("off");
    items.push(if gps_off {
        EnvCheckItem {
            id: "phone_gps_location",
            title: "手机系统 GPS 定位关闭检查".to_string(),
            passed: true,
            severity: "ok",
            summary: "手机系统定位服务已彻底关闭（location_mode = 0）".to_string(),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "phone_gps_location",
            title: "手机系统 GPS 定位关闭检查".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "手机系统定位仍处于开启状态（location_mode = {}），会暴露真实经纬度与周边 Wi-Fi 地理坐标",
                if loc_trimmed.is_empty() { "未知" } else { loc_trimmed }
            ),
            fix_hint: Some("请在手机下拉控制中心或「设置 → 位置信息」中关闭定位开关".to_string()),
        }
    });

    // 3. Phone timezone & system language match target region
    let tz_ok = phone_tz_matches_target_country(tz, &expected_cap.country_code, expected_cap.iana_tz);
    let locale_ok = phone_locale_matches_capsule(locale, expected_cap.bcp47_lang);
    items.push(if tz_ok && locale_ok {
        EnvCheckItem {
            id: "phone_tz_locale",
            title: "手机时区与语言地区一致性".to_string(),
            passed: true,
            severity: "ok",
            summary: format!(
                "手机时区与语言（{} / {}）已与目标地区 {} 对齐",
                tz.trim(),
                if locale.trim().is_empty() {
                    expected_cap.bcp47_lang
                } else {
                    locale.trim()
                },
                expected_cap.country_code
            ),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "phone_tz_locale",
            title: "手机时区与语言地区一致性".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "手机当前时区或语言（{} / {}）与目标地区 {}（期望 {} / {}）不一致",
                if tz.trim().is_empty() { "未知" } else { tz.trim() },
                if locale.trim().is_empty() { "默认" } else { locale.trim() },
                expected_cap.country_code,
                expected_cap.iana_tz,
                expected_cap.bcp47_lang
            ),
            fix_hint: Some(format!(
                "请在手机系统设置中关闭自动时区，手动将时区设为 {}、系统语言设为 {}",
                expected_cap.iana_tz, expected_cap.bcp47_lang
            )),
        }
    });

    // 4. Phone HTTP proxy setting status
    let px_trimmed = http_proxy.trim();
    let proxy_set = !px_trimmed.is_empty()
        && px_trimmed != ":0"
        && !px_trimmed.eq_ignore_ascii_case("null")
        && !px_trimmed.eq_ignore_ascii_case("none");
    items.push(if proxy_set {
        EnvCheckItem {
            id: "phone_http_proxy",
            title: "手机代理通道设置状态".to_string(),
            passed: true,
            severity: "ok",
            summary: format!("检测到手机已配置 HTTP 代理（{}）", px_trimmed),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "phone_http_proxy",
            title: "手机代理通道设置状态".to_string(),
            passed: false,
            severity: "warn",
            summary: "手机系统未设置全局 HTTP 代理（若正在使用手机端 TUN 模式软件请确认已开启全局防漏）"
                .to_string(),
            fix_hint: Some(
                "建议在手机 Wi-Fi 代理中配置智枢专属住宅出口，或确认手机端 TUN 软件处于全局接管状态"
                    .to_string(),
            ),
        }
    });

    // 5. Phone public global IPv6 exposure check
    items.push(if ipv6_global_addrs == 0 {
        EnvCheckItem {
            id: "phone_ipv6_leak",
            title: "手机公网 IPv6 旁路暴露检查".to_string(),
            passed: true,
            severity: "ok",
            summary: "未检测到手机持有公网 IPv6 地址，无 IPv6 绕行直漏风险".to_string(),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "phone_ipv6_leak",
            title: "手机公网 IPv6 旁路暴露检查".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "检测到手机分配有 {} 个公网 IPv6 地址，极易绕过代理直接向平台暴露国内宽带/基站位置",
                ipv6_global_addrs
            ),
            fix_hint: Some(
                "请在路由器关闭 IPv6 或在手机代理软件中开启「阻断 IPv6 / 仅 IPv4 路由」".to_string(),
            ),
        }
    });

    items
}

fn validate_adb_serial_token(raw: &str) -> Result<String, AppError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 || s.starts_with('-') {
        return Err(AppError::Config("手机序列号格式无效".into()));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(AppError::Security("手机序列号包含非法字符".into()));
    }
    Ok(s.to_string())
}

fn run_readonly_phone_shell_query(
    adb: &Path,
    serial: &str,
    shell_tokens: &[&str],
) -> Result<String, AppError> {
    assert_readonly_phone_adb_args(shell_tokens)?;
    let mut full_args: Vec<&str> = Vec::with_capacity(3 + shell_tokens.len());
    full_args.push("-s");
    full_args.push(serial);
    full_args.push("shell");
    full_args.extend_from_slice(shell_tokens);
    run_cmd_timeout(adb, &full_args, Duration::from_millis(1800))
        .map(|s| s.trim().to_string())
        .map_err(AppError::Io)
}

/// Executes 5 strictly read-only ADB probes (`getprop`, `settings get`, `ip -6 addr show scope global`)
/// against a connected Android phone. Never modifies settings, clears packages, or touches the phone screen.
pub fn inspect_phone_env_shield_readonly(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    serial: Option<&str>,
    target_country: &str,
) -> Result<Vec<crate::env_shield::diagnostic::EnvCheckItem>, AppError> {
    let adb = exe_dir
        .and_then(|d| find_adb_bin(Some(&d.join("bin"))))
        .or_else(|| data_dir.and_then(|d| find_adb_bin(Some(&d.join("bin")))))
        .or_else(|| find_adb_bin(None))
        .ok_or_else(|| {
            AppError::Config(
                "本机尚未安装手机调试组件（ADB），请先在互联中心点击「按需下载官方 ADB」".into(),
            )
        })?;

    let target_serial = match serial.map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => validate_adb_serial_token(explicit)?,
        None => {
            let dev_out = run_cmd_timeout(&adb, &["devices", "-l"], Duration::from_secs(4))
                .map_err(|e| AppError::Io(format!("查询已连接手机列表失败：{}", e)))?;
            let devices = parse_adb_devices_output(&dev_out);
            if let Some(online) = devices.iter().find(|d| d.state == "device") {
                validate_adb_serial_token(&online.serial)?
            } else if devices.iter().any(|d| d.state == "unauthorized") {
                return Err(AppError::Config(
                    "手机已连接但尚未授权 USB 调试，请先在手机屏幕上点击「允许 USB 调试」".into(),
                ));
            } else {
                return Err(AppError::Config(
                    "未检测到已连上的安卓手机，请插上数据线并开启「开发者选项 → USB 调试」".into(),
                ));
            }
        }
    };

    let sim_mcc = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["getprop", "gsm.sim.operator.numeric"],
    )
    .unwrap_or_default();
    let loc_mode = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["settings", "get", "secure", "location_mode"],
    )
    .unwrap_or_default();
    let tz = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["getprop", "persist.sys.timezone"],
    )
    .unwrap_or_default();
    let mut locale = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["getprop", "persist.sys.locale"],
    )
    .unwrap_or_default();
    if locale.is_empty() {
        locale = run_readonly_phone_shell_query(
            &adb,
            &target_serial,
            &["getprop", "ro.product.locale"],
        )
        .unwrap_or_default();
    }
    let http_proxy = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["settings", "get", "global", "http_proxy"],
    )
    .unwrap_or_default();
    let ipv6_raw = run_readonly_phone_shell_query(
        &adb,
        &target_serial,
        &["ip", "-6", "addr", "show", "scope", "global"],
    )
    .unwrap_or_default();
    let ipv6_count = count_global_unicast_ipv6_addrs(&ipv6_raw);

    Ok(parse_phone_env_shield_props(
        &sim_mcc,
        &loc_mode,
        &tz,
        &locale,
        &http_proxy,
        ipv6_count,
        target_country,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_phone_input_adb_args_single_quotes_all_metacharacters_and_blocks_control_chars() {
        // Spaces become %s inside a single POSIX single-quoted shell argument
        let args_space = build_phone_input_adb_args("SER1", "hello world!").unwrap();
        assert_eq!(args_space, vec!["-s", "SER1", "shell", "input text 'hello%sworld!'"]);

        // ASCII injection payloads stay strictly single-quoted inside one shell arg
        for payload in [
            "hi$(id>/data/local/tmp/pwn)|sh",
            "testing;id",
            "`id`",
            "a|sh",
            "a&b;c\"d",
        ] {
            let args = build_phone_input_adb_args("SER1", payload).unwrap();
            assert_eq!(args.len(), 4);
            assert_eq!(args[2], "shell");
            assert!(args[3].starts_with("input text '") && args[3].ends_with('\''));
        }

        // Embedded single quotes are escaped cleanly as '\''
        let args_sq = build_phone_input_adb_args("SER1", "it's $(id)").unwrap();
        assert_eq!(args_sq[3], "input text 'it'\\''s%s$(id)'");

        // Non-ASCII clipboard path is also single-quoted in one shell arg
        let args_zh = build_phone_input_adb_args("SER1", "测试;id>/data/local/tmp/pwn'ok").unwrap();
        assert_eq!(
            args_zh,
            vec![
                "-s",
                "SER1",
                "shell",
                "cmd clipboard set text '测试;id>/data/local/tmp/pwn'\\''ok'"
            ]
        );

        // Control chars (\r, \n, \0) and empty text are explicitly rejected
        assert!(build_phone_input_adb_args("SER1", "hi\nid").is_err());
        assert!(build_phone_input_adb_args("SER1", "hi\rid").is_err());
        assert!(build_phone_input_adb_args("SER1", "hi\0id").is_err());
        assert!(build_phone_input_adb_args("SER1", "").is_err());
    }

    #[test]
    fn parse_adb_pair_result_requires_successfully_paired() {
        assert!(parse_adb_pair_result(
            "Successfully paired to 192.168.1.5:37123 [guid=adb-123]",
            ""
        )
        .is_ok());
        assert!(parse_adb_pair_result("Failed: Wrong password", "").is_err());
        assert!(parse_adb_pair_result("", "error: protocol fault").is_err());
        assert!(parse_adb_pair_result("", "").is_err());
    }

    #[test]
    fn verify_adb_clipboard_set_output_rejects_unsupported_rom_errors() {
        assert!(verify_adb_clipboard_set_output("").is_ok());
        assert!(verify_adb_clipboard_set_output("Unknown command: clipboard").is_err());
        assert!(verify_adb_clipboard_set_output("No shell command implementation").is_err());
        assert!(verify_adb_clipboard_set_output("SecurityException: Permission Denial").is_err());
    }

    #[test]
    fn extract_focused_window_handles_android15_displays_and_resumed_activity() {
        let displays = "  mCurrentFocus=Window{d18bc45 u0 com.eg.android.AlipayGphone/.AlipayLogin}\n";
        let f1 = extract_focused_window(displays);
        assert!(f1.contains("AlipayGphone"));
        assert!(check_sensitive_phone_screen(&f1, "").is_some());

        let activity = "      topResumedActivity=ActivityRecord{163030709 u0 com.miui.home/.launcher.Launcher t2}\n";
        let f2 = extract_focused_window(activity);
        assert!(f2.contains("com.miui.home/.launcher.Launcher"));
        assert!(check_sensitive_phone_screen(&f2, "").is_none());
    }

    #[test]
    fn phone_env_parser_flags_domestic_460_sim_gps_on_tz_mismatch_and_ipv6_exposure() {
        // Risky phone sample: domestic 460 SIMs present, GPS location_mode=3, Asia/Shanghai, 2 global IPv6 addrs
        let flagged = parse_phone_env_shield_props(
            "46000,46011",
            "3",
            "Asia/Shanghai",
            "zh-CN",
            "127.0.0.1:7890",
            2,
            "US",
        );
        assert_eq!(flagged.len(), 5);

        let failed_ids: Vec<&str> = flagged.iter().filter(|i| !i.passed).map(|i| i.id).collect();
        assert_eq!(
            failed_ids,
            vec![
                "phone_sim_mcc",
                "phone_gps_location",
                "phone_tz_locale",
                "phone_ipv6_leak"
            ]
        );
        assert!(flagged
            .iter()
            .find(|i| i.id == "phone_sim_mcc")
            .unwrap()
            .fix_hint
            .as_deref()
            .unwrap_or("")
            .contains("拔出国内 SIM 卡"));
        assert!(flagged
            .iter()
            .find(|i| i.id == "phone_gps_location")
            .unwrap()
            .fix_hint
            .as_deref()
            .unwrap_or("")
            .contains("关闭定位"));
        assert!(flagged
            .iter()
            .find(|i| i.id == "phone_tz_locale")
            .unwrap()
            .summary
            .contains("时区"));
        assert!(flagged
            .iter()
            .find(|i| i.id == "phone_ipv6_leak")
            .unwrap()
            .summary
            .contains("IPv6"));

        // Clean overseas-ready phone sample -> all 5 checks pass!
        let clean = parse_phone_env_shield_props(
            "",
            "0",
            "America/Los_Angeles",
            "en-US",
            "127.0.0.1:7890",
            0,
            "US",
        );
        assert_eq!(clean.len(), 5);
        assert!(
            clean.iter().all(|i| i.passed && i.severity == "ok"),
            "all clean checks must pass: {:?}",
            clean
        );
    }

    #[test]
    fn readonly_phone_adb_guard_blocks_all_write_and_control_commands() {
        assert!(assert_readonly_phone_adb_args(&["getprop", "gsm.sim.operator.numeric"]).is_ok());
        assert!(
            assert_readonly_phone_adb_args(&["settings", "get", "secure", "location_mode"]).is_ok()
        );
        assert!(assert_readonly_phone_adb_args(&[
            "ip", "-6", "addr", "show", "scope", "global"
        ])
        .is_ok());

        // Any mutation / UI touch / package command must be hard-blocked!
        for forbidden in [
            &["settings", "put", "secure", "location_mode", "0"][..],
            &["input", "tap", "100", "200"][..],
            &["pm", "clear", "com.openai.chatgpt"][..],
            &["svc", "data", "disable"][..],
            &["setprop", "persist.sys.timezone", "America/Los_Angeles"][..],
            &["getprop", "persist.sys.timezone;id"][..],
        ] {
            assert!(
                assert_readonly_phone_adb_args(forbidden).is_err(),
                "must reject mutation command: {:?}",
                forbidden
            );
        }

        let sample_ip6 = "    inet6 240e:3b0:1234:5678::1/64 scope global dynamic \n    inet6 2409:8a00:abcd::9/128 scope global \n    inet6 fe80::1234/64 scope link \n    inet6 fd00::1/64 scope global \n";
        assert_eq!(count_global_unicast_ipv6_addrs(sample_ip6), 2);
    }
}
