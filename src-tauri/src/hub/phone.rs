//! 安卓手机 ADB 探测、同 Wi-Fi 无线调试连接与官方 Platform-Tools 按需下载。

use super::exec::{find_adb_bin, find_in_path, run_cmd_timeout};
use super::{AdbDeviceInfo, HubActionResult, PhoneAdbStatus};
use crate::config::ProxyMode;
use crate::tunnel::net_diag::{build_http_client, proxy_candidates_for_url};
use crate::AppError;
use std::path::Path;
use std::time::Duration;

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

    let devices = match run_cmd_timeout(&adb, &["devices", "-l"], Duration::from_secs(3)) {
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
        super::invalidate_hub_env_cache();
        return Ok(HubActionResult {
            ok: true,
            message: format!("无线配对已执行：{}", out.trim()),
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
            format!("✅ 手机已无线连通（{}）", clean_addr)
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
    #[cfg(not(windows))]
    {
        let _ = (data_bin_dir, proxy_mode);
        return Err(AppError::Config(
            "当前系统请通过官方链接手动下载 Android Platform-Tools。".into(),
        ));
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

        let zip_path = data_bin_dir.join("platform-tools-latest-windows.zip");
        std::fs::write(&zip_path, &bytes)?;
        let dest_str = data_bin_dir.display().to_string().replace('\'', "''");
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
        extract.map_err(|e| AppError::Io(format!("解压 ADB 失败：{}", e)))?;

        let adb_exe = data_bin_dir.join("platform-tools").join("adb.exe");
        if !adb_exe.is_file() {
            return Err(AppError::Io("解压完成但未找到 adb.exe".into()));
        }
        super::invalidate_hub_env_cache();
        Ok(HubActionResult {
            ok: true,
            message: "✅ 官方 ADB 已按需装入数据目录，插上手机即可检测！".to_string(),
            url: None,
            detail: Some(adb_exe.display().to_string()),
        })
    }
}
