use super::watchdog::ChannelGuardState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocaleCapsule {
    pub country_code: String,
    pub iana_tz: &'static str,
    pub bcp47_lang: &'static str,
    pub accept_languages: &'static str,
}

impl<'de> Deserialize<'de> for LocaleCapsule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            country_code: String,
            #[serde(default)]
            iana_tz: Option<String>,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(capsule_for_country(&w.country_code, w.iana_tz.as_deref()))
    }
}

const KNOWN_IANA_TIMEZONES: &[&str] = &[
    "America/Los_Angeles",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Phoenix",
    "America/Anchorage",
    "Pacific/Honolulu",
    "America/Toronto",
    "America/Vancouver",
    "Europe/London",
    "Europe/Berlin",
    "Europe/Paris",
    "Europe/Amsterdam",
    "Europe/Zurich",
    "Europe/Stockholm",
    "Europe/Dublin",
    "Europe/Madrid",
    "Europe/Rome",
    "Asia/Tokyo",
    "Asia/Singapore",
    "Asia/Seoul",
    "Asia/Taipei",
    "Australia/Sydney",
    "Australia/Melbourne",
    "UTC",
];

fn match_static_iana_tz(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    KNOWN_IANA_TIMEZONES
        .iter()
        .copied()
        .find(|cand| cand.eq_ignore_ascii_case(trimmed))
}

/// Maps an outbound country code to a deterministic process-level IANA timezone and BCP-47 language capsule
/// without ever mutating the host operating system clock or timezone settings.
pub fn capsule_for_country(country_code: &str, override_tz: Option<&str>) -> LocaleCapsule {
    let cc = country_code.trim().to_ascii_uppercase();
    let (default_tz, bcp47, accept) = match cc.as_str() {
        "US" => ("America/Los_Angeles", "en-US", "en-US,en"),
        "JP" => ("Asia/Tokyo", "ja-JP", "ja-JP,ja,en-US,en"),
        "SG" => ("Asia/Singapore", "en-SG", "en-SG,en-US,en"),
        "GB" | "UK" => ("Europe/London", "en-GB", "en-GB,en-US,en"),
        "DE" => ("Europe/Berlin", "de-DE", "de-DE,de,en-US,en"),
        "FR" => ("Europe/Paris", "fr-FR", "fr-FR,fr,en-US,en"),
        "KR" => ("Asia/Seoul", "ko-KR", "ko-KR,ko,en-US,en"),
        "TW" => ("Asia/Taipei", "zh-TW", "zh-TW,zh,en-US,en"),
        "CA" => ("America/Toronto", "en-CA", "en-CA,en-US,en"),
        "AU" => ("Australia/Sydney", "en-AU", "en-AU,en-US,en"),
        "NL" => ("Europe/Amsterdam", "nl-NL", "nl-NL,nl,en-US,en"),
        "CH" => ("Europe/Zurich", "de-CH", "de-CH,de,en-US,en"),
        "SE" => ("Europe/Stockholm", "sv-SE", "sv-SE,sv,en-US,en"),
        "IE" => ("Europe/Dublin", "en-IE", "en-IE,en-US,en"),
        _ => ("America/Los_Angeles", "en-US", "en-US,en"),
    };

    let resolved_tz = override_tz
        .and_then(match_static_iana_tz)
        .unwrap_or(default_tz);
    let norm_cc = if cc.len() == 2 && cc.chars().all(|c| c.is_ascii_alphabetic()) {
        cc
    } else {
        "US".to_string()
    };

    LocaleCapsule {
        country_code: norm_cc,
        iana_tz: resolved_tz,
        bcp47_lang: bcp47,
        accept_languages: accept,
    }
}

fn posix_utf8_locale_from_bcp47(bcp47: &str) -> String {
    format!("{}.UTF-8", bcp47.replace('-', "_"))
}

fn should_strip_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return true;
    }
    const SENSITIVE_PREFIXES: &[&str] = &[
        "AXON_",
        "LINGOHUB_",
        "LINGOBALL_",
        "WEBQUOTA_",
        "CAGE_",
        "CLASH_",
        "MIHOMO_",
        "ENV_SHIELD_",
        "SING_BOX_",
        "V2RAY_",
        "XRAY_",
    ];
    if SENSITIVE_PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return true;
    }
    matches!(
        upper.as_str(),
        "TZ"
            | "LANG"
            | "LC_ALL"
            | "LC_MESSAGES"
            | "LANGUAGE"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "FTP_PROXY"
    )
}

/// Builds a sanitized child-process environment variable list:
/// - Strips all `AXON_*`, `LINGOHUB_*`, `WEBQUOTA_*`, `CAGE_*`, `CLASH_*`, `MIHOMO_*` self-exposing markers
/// - Injects process-scoped `TZ`, `LANG`, `LC_ALL`, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`
/// - When `cli_home_dir` is provided, isolates per-slot `CLAUDE_CONFIG_DIR` and `CODEX_HOME`
pub fn build_sanitized_slot_env(
    base_env: &[(String, String)],
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
    cli_home_dir: Option<&Path>,
) -> Vec<(String, String)> {
    let strip_cli_homes = cli_home_dir.is_some();
    let existing_no_proxy: Option<String> = {
        let vals: Vec<&str> = base_env
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"))
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.trim().is_empty())
            .collect();
        if vals.is_empty() {
            None
        } else {
            Some(vals.join(","))
        }
    };
    let merged_no_proxy = axon_core::net_hygiene::merge_no_proxy(
        existing_no_proxy.as_deref(),
        &["127.0.0.1", "localhost"],
    );
    let mut env_out: Vec<(String, String)> = base_env
        .iter()
        .filter(|(k, _)| {
            if should_strip_env_key(k) {
                return false;
            }
            if strip_cli_homes
                && (k.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR")
                    || k.eq_ignore_ascii_case("CODEX_HOME"))
            {
                return false;
            }
            true
        })
        .cloned()
        .collect();

    let proxy_url = format!("http://127.0.0.1:{}", local_proxy_port);
    let utf8_lang = posix_utf8_locale_from_bcp47(capsule.bcp47_lang);

    env_out.push(("TZ".to_string(), capsule.iana_tz.to_string()));
    env_out.push(("LANG".to_string(), utf8_lang.clone()));
    env_out.push(("LC_ALL".to_string(), utf8_lang));
    env_out.push(("HTTP_PROXY".to_string(), proxy_url.clone()));
    env_out.push(("HTTPS_PROXY".to_string(), proxy_url.clone()));
    env_out.push(("ALL_PROXY".to_string(), proxy_url.clone()));
    env_out.push(("NO_PROXY".to_string(), merged_no_proxy.clone()));

    if let Some(root) = cli_home_dir {
        env_out.push((
            "CLAUDE_CONFIG_DIR".to_string(),
            root.join("claude").display().to_string(),
        ));
        env_out.push((
            "CODEX_HOME".to_string(),
            root.join("codex").display().to_string(),
        ));
    }

    #[cfg(not(windows))]
    {
        env_out.push(("http_proxy".to_string(), proxy_url.clone()));
        env_out.push(("https_proxy".to_string(), proxy_url.clone()));
        env_out.push(("all_proxy".to_string(), proxy_url));
        env_out.push(("no_proxy".to_string(), merged_no_proxy));
    }

    env_out
}

pub fn build_sanitized_child_env(
    base_env: &[(String, String)],
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
) -> Vec<(String, String)> {
    build_sanitized_slot_env(base_env, local_proxy_port, capsule, None)
}

/// Builds Chromium CLI flags enforcing isolated user-data-dir, loopback proxy, kernel-level local DNS blackhole,
/// QUIC disabled (`UDP/443` off), non-proxied WebRTC UDP disabled, and target language alignment.
pub fn build_isolated_chromium_args(
    profile_dir: &Path,
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
    target_url: &str,
) -> Vec<String> {
    let safe_url = {
        let trimmed = target_url.trim();
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            trimmed.to_string()
        } else {
            "about:blank".to_string()
        }
    };

    vec![
        format!("--user-data-dir={}", profile_dir.display()),
        format!("--proxy-server=http://127.0.0.1:{}", local_proxy_port),
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string(),
        "--disable-quic".to_string(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string(),
        "--enforce-webrtc-ip-permission-check".to_string(),
        "--disable-features=AsyncDns,DnsOverHttps".to_string(),
        format!("--lang={}", capsule.bcp47_lang),
        format!("--accept-lang={}", capsule.accept_languages),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--new-window".to_string(),
        safe_url,
    ]
}

/// Pre-writes hardened WebRTC, DoH-off, and Accept-Language settings into `<profile_dir>/Default/Preferences`
/// while preserving any existing user profile JSON keys (cookies/login metadata).
pub fn write_hardened_chromium_preferences(
    profile_dir: &Path,
    capsule: &LocaleCapsule,
) -> Result<(), String> {
    let default_dir = profile_dir.join("Default");
    std::fs::create_dir_all(&default_dir)
        .map_err(|e| format!("创建隔离浏览器配置目录失败: {}", e))?;

    let prefs_path = default_dir.join("Preferences");
    let mut root: Value = if prefs_path.is_file() {
        std::fs::read(&prefs_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    if let Some(obj) = root.as_object_mut() {
        let webrtc_entry = obj
            .entry("webrtc".to_string())
            .or_insert_with(|| json!({}));
        if !webrtc_entry.is_object() {
            *webrtc_entry = json!({});
        }
        if let Some(w) = webrtc_entry.as_object_mut() {
            w.insert(
                "ip_handling_policy".to_string(),
                Value::String("disable_non_proxied_udp".to_string()),
            );
            w.insert("multiple_routes_enabled".to_string(), Value::Bool(false));
            w.insert("nonproxied_udp_enabled".to_string(), Value::Bool(false));
        }

        let intl_entry = obj.entry("intl".to_string()).or_insert_with(|| json!({}));
        if !intl_entry.is_object() {
            *intl_entry = json!({});
        }
        if let Some(intl) = intl_entry.as_object_mut() {
            intl.insert(
                "accept_languages".to_string(),
                Value::String(capsule.accept_languages.to_string()),
            );
            intl.insert(
                "selected_languages".to_string(),
                Value::String(capsule.accept_languages.to_string()),
            );
        }

        let doh_entry = obj
            .entry("dns_over_https".to_string())
            .or_insert_with(|| json!({}));
        if !doh_entry.is_object() {
            *doh_entry = json!({});
        }
        if let Some(doh) = doh_entry.as_object_mut() {
            doh.insert("mode".to_string(), Value::String("off".to_string()));
        }
    }

    let serialized = serde_json::to_vec_pretty(&root)
        .map_err(|e| format!("序列化浏览器硬化配置失败: {}", e))?;
    let tmp_path = default_dir.join(format!("Preferences.{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp_path, &serialized)
        .map_err(|e| format!("写入浏览器临时配置失败: {}", e))?;
    match std::fs::rename(&tmp_path, &prefs_path) {
        Ok(()) => Ok(()),
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                || e.raw_os_error() == Some(32) =>
        {
            // Browser profile is already open and holding a lock on Preferences;
            // skip rewriting gracefully so Chromium reuses the active profile window.
            let _ = std::fs::remove_file(&tmp_path);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(format!("原子更新浏览器硬化配置失败: {}", e))
        }
    }
}

pub fn ensure_channel_protected_for_capsule(state: &ChannelGuardState) -> Result<(), String> {
    match state {
        ChannelGuardState::Protected { .. } => Ok(()),
        ChannelGuardState::Stopped => Err(
            "当前账号专属通道尚未启动，为防止本机直连泄露真实 IP，已阻止打开窗口".to_string(),
        ),
        ChannelGuardState::Verifying => Err(
            "正在核验专属出口 IP 与地区（4 秒内完成），请待绿灯就绪后再打开窗口".to_string(),
        ),
        ChannelGuardState::TrippedReject { reason } => Err(format!(
            "当前通道处于断网熔断保护态（{}），已禁止启动浏览器或终端以防串号泄露",
            reason
        )),
    }
}

/// Discovers an installed local Chromium-family browser (Chrome, Edge, Brave, Chromium) without shell calls.
pub fn discover_local_chromium_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = Vec::new();
        for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                candidates.push(root.join(r"Google\Chrome\Application\chrome.exe"));
                candidates.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
                candidates.push(root.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
                candidates.push(root.join(r"Chromium\Application\chrome.exe"));
            }
        }
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    crate::infra::exec::find_in_path(&[
        "google-chrome",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
    ])
}

/// Launches an isolated Chromium browser bound to `profile_dir`, `local_proxy_port`, and `capsule`.
/// Strictly refuses to launch unless `guard_state` is `ChannelGuardState::Protected`.
pub fn launch_isolated_chromium_capsule(
    guard_state: &ChannelGuardState,
    browser_bin: Option<&Path>,
    profile_dir: &Path,
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
    target_url: &str,
) -> Result<u32, String> {
    ensure_channel_protected_for_capsule(guard_state)?;
    let bin = match browser_bin {
        Some(b) if b.is_file() => b.to_path_buf(),
        _ => discover_local_chromium_binary().ok_or_else(|| {
            "未在本机找到 Chrome / Edge / Brave 浏览器，请先安装任一 Chromium 内核浏览器".to_string()
        })?,
    };

    write_hardened_chromium_preferences(profile_dir, capsule)?;
    let args = build_isolated_chromium_args(profile_dir, local_proxy_port, capsule, target_url);
    let host_env: Vec<(String, String)> = std::env::vars().collect();
    let clean_env = build_sanitized_child_env(&host_env, local_proxy_port, capsule);

    let mut cmd = Command::new(&bin);
    cmd.env_clear()
        .envs(clean_env)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let child = cmd
        .spawn()
        .map_err(|e| format!("拉起隔离纯净浏览器失败: {}", e))?;
    Ok(child.id())
}

/// Builds Windows PowerShell arguments with `-NoProfile` so user `$PROFILE` scripts
/// cannot overwrite `HTTPS_PROXY` / `TZ` / isolated CLI home variables.
pub fn build_windows_terminal_capsule_args(
    capsule: &LocaleCapsule,
    local_proxy_port: u16,
    cli_home_dir: Option<&Path>,
) -> Vec<String> {
    let iso_note = if cli_home_dir.is_some() {
        " · 已隔离 CLAUDE_CONFIG_DIR/CODEX_HOME"
    } else {
        ""
    };
    let banner = format!(
        "$Host.UI.RawUI.WindowTitle = '智枢专属纯净终端 [{0} | {1} | 127.0.0.1:{2}]'; Write-Host '[智枢胶囊已就绪] 地区={0} 虚拟时区={1} 专属端口=127.0.0.1:{2}{3}（宿主机系统时间未做任何改动）' -ForegroundColor Green",
        capsule.country_code, capsule.iana_tz, local_proxy_port, iso_note
    );
    vec![
        "-NoProfile".to_string(),
        "-NoExit".to_string(),
        "-NoLogo".to_string(),
        "-Command".to_string(),
        banner,
    ]
}

#[cfg(target_os = "macos")]
fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Launches an isolated terminal window pre-injected with virtual timezone/language capsule,
/// dedicated proxy environment variables, and optional per-slot `CLAUDE_CONFIG_DIR`/`CODEX_HOME`,
/// strictly gated on `ChannelGuardState::Protected`.
pub fn launch_isolated_terminal_capsule_in(
    guard_state: &ChannelGuardState,
    working_dir: Option<&Path>,
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
    cli_home_dir: Option<&Path>,
) -> Result<u32, String> {
    ensure_channel_protected_for_capsule(guard_state)?;
    if let Some(root) = cli_home_dir {
        std::fs::create_dir_all(root.join("claude"))
            .map_err(|e| format!("创建 Claude 独立配置目录失败: {}", e))?;
        std::fs::create_dir_all(root.join("codex"))
            .map_err(|e| format!("创建 Codex 独立配置目录失败: {}", e))?;
    }
    let host_env: Vec<(String, String)> = std::env::vars().collect();
    let clean_env = build_sanitized_slot_env(&host_env, local_proxy_port, capsule, cli_home_dir);

    #[cfg(windows)]
    let mut cmd = {
        let args = build_windows_terminal_capsule_args(capsule, local_proxy_port, cli_home_dir);
        let mut c = Command::new("powershell.exe");
        c.args(&args);
        c
    };

    #[cfg(target_os = "macos")]
    let mut cmd = {
        use std::os::unix::fs::PermissionsExt;
        let script_dir = cli_home_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&script_dir);
        let script_path = script_dir.join(format!("capsule_term_{}.command", local_proxy_port));
        let mut script = String::from("#!/bin/sh\n");
        for key in [
            "TZ",
            "LANG",
            "LC_ALL",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
        ] {
            if let Some((_, val)) = clean_env.iter().find(|(k, _)| k == key) {
                script.push_str(&format!("export {}={}\n", key, shell_single_quote(val)));
            }
        }
        if let Some(dir) = working_dir.filter(|d| d.is_dir()) {
            script.push_str(&format!(
                "cd {}\n",
                shell_single_quote(&dir.display().to_string())
            ));
        }
        script.push_str("exec \"${SHELL:-/bin/zsh}\" -l\n");
        std::fs::write(&script_path, script.as_bytes())
            .map_err(|e| format!("写入 macOS 胶囊终端启动脚本失败: {}", e))?;
        let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700));
        let mut c = Command::new("/usr/bin/open");
        c.args(["-a", "Terminal"]).arg(&script_path);
        c
    };

    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut cmd = {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        Command::new(shell)
    };

    cmd.env_clear().envs(clean_env);
    if let Some(dir) = working_dir.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("拉起防串号专属终端失败: {}", e))?;
    Ok(child.id())
}

pub fn launch_isolated_terminal_capsule(
    guard_state: &ChannelGuardState,
    working_dir: Option<&Path>,
    local_proxy_port: u16,
    capsule: &LocaleCapsule,
) -> Result<u32, String> {
    launch_isolated_terminal_capsule_in(guard_state, working_dir, local_proxy_port, capsule, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitized_env_injects_capsule_tz_proxy_and_strips_all_toolbox_markers() {
        let base_env = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("USERPROFILE".to_string(), "C:\\Users\\Demo".to_string()),
            ("LINGOHUB_TOKEN".to_string(), "secret_lh_123".to_string()),
            ("LINGOBALL_DEBUG".to_string(), "1".to_string()),
            ("WEBQUOTA_ROOT".to_string(), "C:\\wq".to_string()),
            ("CAGE_PROFILE".to_string(), "vm0".to_string()),
            ("CLASH_API".to_string(), "http://127.0.0.1:9090".to_string()),
            ("MIHOMO_SECRET".to_string(), "abc".to_string()),
            ("TZ".to_string(), "Asia/Shanghai".to_string()),
            ("HTTP_PROXY".to_string(), "http://127.0.0.1:7890".to_string()),
        ];

        let cap = capsule_for_country("US", None);
        assert_eq!(cap.iana_tz, "America/Los_Angeles");
        assert_eq!(cap.bcp47_lang, "en-US");

        let out = build_sanitized_child_env(&base_env, 17901, &cap);
        let lookup = |key: &str| -> Option<String> {
            out.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        assert_eq!(lookup("TZ").as_deref(), Some("America/Los_Angeles"));
        assert_eq!(lookup("LANG").as_deref(), Some("en_US.UTF-8"));
        assert_eq!(
            lookup("HTTP_PROXY").as_deref(),
            Some("http://127.0.0.1:17901")
        );
        assert_eq!(
            lookup("HTTPS_PROXY").as_deref(),
            Some("http://127.0.0.1:17901")
        );
        assert_eq!(
            lookup("ALL_PROXY").as_deref(),
            Some("http://127.0.0.1:17901")
        );
        assert_eq!(lookup("NO_PROXY").as_deref(), Some("127.0.0.1,localhost"));
        assert_eq!(lookup("PATH").as_deref(), Some("/usr/bin"));

        // Preserves existing user NO_PROXY entries (e.g. Tailscale / Clash LAN rules) without duplicates
        let with_custom_no_proxy = build_sanitized_child_env(
            &[
                ("NO_PROXY".into(), "localhost,*.ts.net,192.168.0.0/16".into()),
                ("PATH".into(), "/usr/bin".into()),
            ],
            17901,
            &cap,
        );
        let merged_val = with_custom_no_proxy
            .iter()
            .find(|(k, _)| k == "NO_PROXY")
            .map(|(_, v)| v.as_str());
        assert_eq!(merged_val, Some("127.0.0.1,localhost,*.ts.net,192.168.0.0/16"));

        for forbidden in [
            "LINGOHUB_TOKEN",
            "LINGOBALL_DEBUG",
            "WEBQUOTA_ROOT",
            "CAGE_PROFILE",
            "CLASH_API",
            "MIHOMO_SECRET",
        ] {
            assert!(
                !out.iter().any(|(k, _)| k.eq_ignore_ascii_case(forbidden)),
                "sensitive marker {} must be stripped",
                forbidden
            );
        }
    }

    #[test]
    fn chromium_args_enforce_dns_blackhole_no_quic_and_webrtc_non_proxied_udp_off() {
        let tmp = tempfile::tempdir().unwrap();
        let profile_dir = tmp.path().join("slot_claude_us");
        let cap = capsule_for_country("US", None);

        let args = build_isolated_chromium_args(
            &profile_dir,
            17901,
            &cap,
            "https://claude.ai/chats",
        );

        assert!(args.contains(&"--proxy-server=http://127.0.0.1:17901".to_string()));
        assert!(
            args.contains(&"--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string())
        );
        assert!(args.contains(&"--disable-quic".to_string()));
        assert!(args.contains(
            &"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()
        ));
        assert!(args.contains(&"--lang=en-US".to_string()));

        write_hardened_chromium_preferences(&profile_dir, &cap)
            .expect("writing Preferences JSON must succeed");
        let prefs_bytes = std::fs::read(profile_dir.join("Default").join("Preferences")).unwrap();
        let prefs: Value = serde_json::from_slice(&prefs_bytes).unwrap();
        assert_eq!(
            prefs["webrtc"]["ip_handling_policy"],
            "disable_non_proxied_udp"
        );
        assert_eq!(prefs["webrtc"]["nonproxied_udp_enabled"], false);
        assert_eq!(prefs["intl"]["accept_languages"], "en-US,en");
        assert_eq!(prefs["dns_over_https"]["mode"], "off");
    }

    #[test]
    fn capsule_launcher_refuses_stopped_or_tripped_channels() {
        assert!(ensure_channel_protected_for_capsule(&ChannelGuardState::Stopped).is_err());
        assert!(ensure_channel_protected_for_capsule(&ChannelGuardState::Verifying).is_err());
        assert!(ensure_channel_protected_for_capsule(&ChannelGuardState::TrippedReject {
            reason: "IP drift".into()
        })
        .is_err());
        assert!(ensure_channel_protected_for_capsule(&ChannelGuardState::Protected {
            exit_ip: "203.0.113.10".into(),
            country: "US".into()
        })
        .is_ok());
    }

    #[test]
    fn terminal_capsule_enforces_noprofile_and_slot_isolated_cli_homes() {
        let tmp = tempfile::tempdir().unwrap();
        let slot_cli_home = tmp.path().join("cli_homes").join("claude_primary");
        let cap = capsule_for_country("JP", None);

        let args = build_windows_terminal_capsule_args(&cap, 17901, Some(&slot_cli_home));
        assert!(
            args.iter().any(|a| a == "-NoProfile"),
            "Windows PowerShell terminal MUST pass -NoProfile to prevent $PROFILE proxy override"
        );
        assert!(args.iter().any(|a| a.contains("Asia/Tokyo")));

        let base_env = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("CLAUDE_CONFIG_DIR".to_string(), "C:\\old_claude".to_string()),
            ("CODEX_HOME".to_string(), "C:\\old_codex".to_string()),
            ("HTTPS_PROXY".to_string(), "http://127.0.0.1:7890".to_string()),
        ];
        let out = build_sanitized_slot_env(&base_env, 17901, &cap, Some(&slot_cli_home));
        let claude_vals: Vec<&str> = out
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR"))
            .map(|(_, v)| v.as_str())
            .collect();
        let codex_vals: Vec<&str> = out
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("CODEX_HOME"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(claude_vals.len(), 1);
        assert_eq!(codex_vals.len(), 1);
        assert_eq!(claude_vals[0], slot_cli_home.join("claude").display().to_string());
        assert_eq!(codex_vals[0], slot_cli_home.join("codex").display().to_string());
    }
}
