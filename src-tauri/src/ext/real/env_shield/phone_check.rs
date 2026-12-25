//! 安卓手机可信环境防风控只读体检（基于纯只读 ADB 白名单查询）。

use super::capsule::capsule_for_country;
use super::diagnostic::EnvCheckItem;
use crate::ext::validate_adb_serial_token;
use crate::hub::phone::parse_adb_devices_output;
use crate::infra::exec::{find_adb_bin, run_cmd_timeout};
use crate::AppError;
use std::path::Path;
use std::time::Duration;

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
) -> Vec<EnvCheckItem> {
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
) -> Result<Vec<EnvCheckItem>, AppError> {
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
