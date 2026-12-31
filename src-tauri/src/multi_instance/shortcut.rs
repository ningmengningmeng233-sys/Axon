//! 跨平台快捷方式管理：
//! - Windows：原生 COM `IShellLinkW` + `IPersistFile` 读写 `.lnk`（零 `.vbs`/`.cmd`/PowerShell）；
//! - macOS：应用内启动 + 轻量 `.command` 与最小化 `.app` 启动束生成与健康校验。

use super::store::{is_same_path, normalize_path_for_compare};
use super::types::{
    HealthIssue, IssueSeverity, ShortcutHealthState, ShortcutStatus, LAUNCH_INSTANCE_FLAG,
};
use crate::AppError;
use std::fs;
use std::path::{Path, PathBuf};

/// 严格解析 `--launch-instance <UUID>` 参数串（拒绝携带多余参数或非 UUID 值）。
pub fn parse_launch_instance_arg(arguments: &str) -> Option<String> {
    let trimmed = arguments.trim();
    let rest = trimmed
        .strip_prefix(LAUNCH_INSTANCE_FLAG)?
        .trim_start();
    if rest.is_empty() {
        return None;
    }
    // 兼容 `--launch-instance=<uuid>` 或 `--launch-instance <uuid>`，禁止额外尾随参数
    let candidate = rest.strip_prefix('=').unwrap_or(rest).trim();
    let unquoted = candidate
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            candidate
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(candidate);
    if unquoted.contains(char::is_whitespace) {
        return None;
    }
    uuid::Uuid::parse_str(unquoted).ok().map(|u| u.to_string())
}

/// 清理快捷方式文件名中的非法路径字符，完整保留中文与空格。
pub fn sanitize_shortcut_filename(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        "Axon Instance".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// 计算实例默认快捷方式完整路径（测试可传入 `shortcut_dir_override` 隔离桌面目录）。
pub fn default_shortcut_path(
    display_name: &str,
    instance_name: &str,
    display_index: u32,
    shortcut_dir_override: Option<&Path>,
) -> Result<PathBuf, AppError> {
    let base_dir = if let Some(dir) = shortcut_dir_override {
        dir.to_path_buf()
    } else {
        dirs::desktop_dir()
            .or_else(dirs::home_dir)
            .ok_or_else(|| AppError::Platform("无法解析系统桌面目录".into()))?
    };
    let stem_raw = if instance_name.trim().is_empty() {
        format!("{} #{}", display_name, display_index)
    } else {
        format!("{} - {}", display_name, instance_name.trim())
    };
    let stem = sanitize_shortcut_filename(&stem_raw);
    #[cfg(windows)]
    {
        Ok(base_dir.join(format!("{}.lnk", stem)))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(base_dir.join(format!("{}.command", stem)))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Ok(base_dir.join(format!("{}.sh", stem)))
    }
}

/// 单引号安全转义（POSIX Shell）。
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// XML 实体转义（供 macOS `Info.plist` 生成使用）。
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 纯函数：生成 macOS 外部轻量 `.command` 启动脚本（全平台可测）。
pub fn render_macos_command_script(axon_bin: &Path, instance_id: &str) -> String {
    let bin_str = axon_bin.to_string_lossy();
    format!(
        "#!/bin/sh\n# AXON-LAUNCH-TARGET={}\n# AXON-LAUNCH-INSTANCE={}\nexec {} {} {}\n",
        bin_str.replace('\n', ""),
        instance_id.trim(),
        sh_single_quote(&bin_str),
        LAUNCH_INSTANCE_FLAG,
        sh_single_quote(instance_id.trim())
    )
}

/// 纯函数：生成 macOS 最小化 `.app` 启动束的 `Contents/Info.plist`（全平台可测）。
pub fn render_macos_app_info_plist(
    bundle_name: &str,
    bundle_id: &str,
    executable_name: &str,
) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>{exec}</string>
  <key>CFBundleIdentifier</key>
  <string>{bid}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>{name}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>2.6.0</string>
  <key>LSUIElement</key>
  <true/>
</dict>
</plist>
"#,
        exec = xml_escape(executable_name),
        bid = xml_escape(bundle_id),
        name = xml_escape(bundle_name),
    )
}

/// 解析由 Axon 生成的 `.command` 启动脚本文本，提取 `(target_path, arguments)`。
pub fn parse_macos_command_script(script: &str) -> Option<(String, String)> {
    let mut target: Option<String> = None;
    let mut inst_id: Option<String> = None;
    for line in script.lines() {
        if let Some(rest) = line.strip_prefix("# AXON-LAUNCH-TARGET=") {
            target = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("# AXON-LAUNCH-INSTANCE=") {
            inst_id = Some(rest.trim().to_string());
        }
    }
    let t = target.filter(|s| !s.is_empty())?;
    let id = inst_id.filter(|s| !s.is_empty())?;
    Some((t, format!("{} {}", LAUNCH_INSTANCE_FLAG, id)))
}

/// 在指定路径写出最小化 macOS `.app` 启动束（全平台可写目录结构；Unix 附加 0o755 执行权限）。
pub fn write_macos_app_bundle(
    bundle_dir: &Path,
    axon_bin: &Path,
    instance_id: &str,
    display_name: &str,
) -> Result<PathBuf, AppError> {
    let contents = bundle_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    fs::create_dir_all(&macos_dir)?;

    let exec_name = "axon-launcher";
    let safe_id: String = instance_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let bundle_id = format!("ai.axon.instance.{}", safe_id);
    let plist = render_macos_app_info_plist(display_name, &bundle_id, exec_name);
    fs::write(contents.join("Info.plist"), plist.as_bytes())?;

    let launcher_path = macos_dir.join(exec_name);
    let script = render_macos_command_script(axon_bin, instance_id);
    fs::write(&launcher_path, script.as_bytes())?;
    set_unix_executable(&launcher_path)?;
    Ok(bundle_dir.to_path_buf())
}

#[cfg(unix)]
fn set_unix_executable(path: &Path) -> Result<(), AppError> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_unix_executable(_path: &Path) -> Result<(), AppError> {
    Ok(())
}

/// 创建或覆盖快捷方式：
/// - Windows：原生 COM `IShellLinkW` + `IPersistFile`，Target=Axon.exe、Args 仅为 `--launch-instance <UUID>`、Icon=目标程序；
/// - macOS/Unix：生成可执行 `.command` 启动脚本（也可生成 `.app` 启动束）。
pub fn create_shortcut(
    shortcut_path: &Path,
    axon_exe: &Path,
    instance_id: &str,
    target_binary_for_icon: &Path,
    description: &str,
) -> Result<(), AppError> {
    if uuid::Uuid::parse_str(instance_id.trim()).is_err() {
        return Err(AppError::Config(format!(
            "创建快捷方式失败：无效实例 UUID ({})",
            instance_id
        )));
    }
    if let Some(parent) = shortcut_path.parent() {
        fs::create_dir_all(parent)?;
    }

    #[cfg(windows)]
    {
        let icon_src = if target_binary_for_icon.is_file() {
            target_binary_for_icon
        } else {
            axon_exe
        };
        let args = format!("{} {}", LAUNCH_INSTANCE_FLAG, instance_id.trim());
        let working_dir = axon_exe
            .parent()
            .unwrap_or_else(|| Path::new("."));
        win_lnk::create_lnk(
            shortcut_path,
            axon_exe,
            &args,
            icon_src,
            description,
            working_dir,
        )?;
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let _ = (target_binary_for_icon, description);
        if shortcut_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        {
            write_macos_app_bundle(shortcut_path, axon_exe, instance_id, description)?;
        } else {
            let script = render_macos_command_script(axon_exe, instance_id);
            fs::write(shortcut_path, script.as_bytes())?;
            set_unix_executable(shortcut_path)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct ReadShortcutData {
    target_path: String,
    arguments: String,
    icon_path: Option<String>,
}

fn read_shortcut(shortcut_path: &Path) -> Result<ReadShortcutData, AppError> {
    #[cfg(windows)]
    {
        let info = win_lnk::read_lnk(shortcut_path)?;
        return Ok(ReadShortcutData {
            target_path: info.target_path,
            arguments: info.arguments,
            icon_path: if info.icon_path.is_empty() {
                None
            } else {
                Some(info.icon_path)
            },
        });
    }

    #[cfg(not(windows))]
    {
        let script_path = if shortcut_path.is_dir() {
            shortcut_path
                .join("Contents")
                .join("MacOS")
                .join("axon-launcher")
        } else {
            shortcut_path.to_path_buf()
        };
        let raw = fs::read_to_string(&script_path)?;
        let (target_path, arguments) = parse_macos_command_script(&raw)
            .ok_or_else(|| AppError::Config("无法解析启动脚本中的目标与实例 ID".into()))?;
        Ok(ReadShortcutData {
            target_path,
            arguments,
            icon_path: None,
        })
    }
}

/// 只读检查快捷方式健康状态（检测缺失、Axon 搬家、参数被改写、旧/失效 UUID）。
pub fn inspect_shortcut(
    shortcut_path: Option<&Path>,
    expected_axon_exe: &Path,
    expected_instance_id: &str,
    known_instance_ids: &[String],
) -> ShortcutStatus {
    let Some(path) = shortcut_path else {
        return ShortcutStatus {
            state: ShortcutHealthState::Missing,
            shortcut_path: None,
            target_path: None,
            arguments: None,
            icon_path: None,
            issues: Vec::new(),
        };
    };

    let path_str = path.to_string_lossy().into_owned();
    if !path.exists() {
        return ShortcutStatus {
            state: ShortcutHealthState::Missing,
            shortcut_path: Some(path_str),
            target_path: None,
            arguments: None,
            icon_path: None,
            issues: vec![HealthIssue::new(
                "SHORTCUT_MISSING",
                IssueSeverity::Warning,
                "快捷方式文件不存在，可一键重建",
                None,
            )],
        };
    }

    let data = match read_shortcut(path) {
        Ok(d) => d,
        Err(e) => {
            return ShortcutStatus {
                state: ShortcutHealthState::BrokenArgs,
                shortcut_path: Some(path_str),
                target_path: None,
                arguments: None,
                icon_path: None,
                issues: vec![HealthIssue::new(
                    "SHORTCUT_READ_ERROR",
                    IssueSeverity::Warning,
                    format!("无法读取快捷方式内容: {}", e),
                    None,
                )],
            };
        }
    };

    let mut issues = Vec::new();

    // 1. 校验参数是否严格为 `--launch-instance <UUID>`
    let Some(parsed_id) = parse_launch_instance_arg(&data.arguments) else {
        issues.push(HealthIssue::new(
            "SHORTCUT_BROKEN_ARGS",
            IssueSeverity::Error,
            "快捷方式参数不是有效的 --launch-instance <UUID>，建议重建",
            Some(data.arguments.clone()),
        ));
        return ShortcutStatus {
            state: ShortcutHealthState::BrokenArgs,
            shortcut_path: Some(path_str),
            target_path: Some(data.target_path),
            arguments: Some(data.arguments),
            icon_path: data.icon_path,
            issues,
        };
    };

    // 2. 校验 UUID 是否指向当前实例且仍有效
    if parsed_id != expected_instance_id
        || !known_instance_ids.iter().any(|id| id == &parsed_id)
    {
        issues.push(HealthIssue::new(
            "SHORTCUT_STALE_INSTANCE_ID",
            IssueSeverity::Error,
            "快捷方式指向的实例 ID 已失效或与当前实例不一致，请重建",
            Some(parsed_id),
        ));
        return ShortcutStatus {
            state: ShortcutHealthState::StaleInstanceId,
            shortcut_path: Some(path_str),
            target_path: Some(data.target_path),
            arguments: Some(data.arguments),
            icon_path: data.icon_path,
            issues,
        };
    }

    // 3. 校验 Target 是否仍指向当前 Axon.exe 且存在（检测搬家失效）
    let target_p = Path::new(&data.target_path);
    let target_matches = target_p.exists()
        && normalize_path_for_compare(target_p)
            .ok()
            .zip(normalize_path_for_compare(expected_axon_exe).ok())
            .is_some_and(|(a, b)| is_same_path(&a, &b));

    if !target_matches {
        issues.push(HealthIssue::new(
            "SHORTCUT_BROKEN_TARGET",
            IssueSeverity::Warning,
            "智枢主程序路径已变更（可能已搬家），请点击一键重建快捷方式",
            Some(data.target_path.clone()),
        ));
        return ShortcutStatus {
            state: ShortcutHealthState::BrokenTarget,
            shortcut_path: Some(path_str),
            target_path: Some(data.target_path),
            arguments: Some(data.arguments),
            icon_path: data.icon_path,
            issues,
        };
    }

    ShortcutStatus {
        state: ShortcutHealthState::Healthy,
        shortcut_path: Some(path_str),
        target_path: Some(data.target_path),
        arguments: Some(data.arguments),
        icon_path: data.icon_path,
        issues,
    }
}

/// 删除快捷方式文件（仅删 `.lnk` / `.command` / `.app` 启动入口，绝不碰实例数据目录）。
pub fn remove_shortcut_file(shortcut_path: &Path) -> Result<bool, AppError> {
    if !shortcut_path.exists() {
        return Ok(false);
    }
    let ext = shortcut_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "lnk" | "command" | "sh" => {
            fs::remove_file(shortcut_path)?;
            Ok(true)
        }
        "app" if shortcut_path.is_dir() => {
            // 仅删除包含我们专属 axon-launcher 的轻量启动束
            let marker = shortcut_path
                .join("Contents")
                .join("MacOS")
                .join("axon-launcher");
            if marker.is_file() {
                fs::remove_dir_all(shortcut_path)?;
                Ok(true)
            } else {
                Err(AppError::Security(
                    "拒绝删除非智枢生成的 .app 目录".into(),
                ))
            }
        }
        _ => Err(AppError::Security(format!(
            "拒绝删除未知类型的快捷方式路径: {}",
            shortcut_path.display()
        ))),
    }
}

#[cfg(windows)]
mod win_lnk {
    use crate::AppError;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    pub(super) struct LnkInfo {
        pub target_path: String,
        pub arguments: String,
        pub icon_path: String,
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Result<Self, AppError> {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_ok() {
                Ok(Self { should_uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                // 当前线程已按其他套间模式（如 MTA）初始化，无需也不应调用 CoUninitialize
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(AppError::Platform(format!(
                    "COM 初始化失败 (CoInitializeEx HRESULT={:?})",
                    hr
                )))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn utf16_z_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    pub(super) fn create_lnk(
        lnk_path: &Path,
        target_exe: &Path,
        arguments: &str,
        icon_path: &Path,
        description: &str,
        working_dir: &Path,
    ) -> Result<(), AppError> {
        let _com = ComGuard::init()?;

        let target_w = to_wide_null(target_exe.as_os_str());
        let args_w = to_wide_null(OsStr::new(arguments));
        let icon_w = to_wide_null(icon_path.as_os_str());
        let desc_w = to_wide_null(OsStr::new(description));
        let work_w = to_wide_null(working_dir.as_os_str());
        let lnk_w = to_wide_null(lnk_path.as_os_str());

        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| AppError::Platform(format!("创建 IShellLinkW 失败: {}", e)))?;

            link.SetPath(PCWSTR::from_raw(target_w.as_ptr()))
                .map_err(|e| AppError::Platform(format!("设置快捷方式目标失败: {}", e)))?;
            link.SetArguments(PCWSTR::from_raw(args_w.as_ptr()))
                .map_err(|e| AppError::Platform(format!("设置快捷方式参数失败: {}", e)))?;
            link.SetIconLocation(PCWSTR::from_raw(icon_w.as_ptr()), 0)
                .map_err(|e| AppError::Platform(format!("设置快捷方式图标失败: {}", e)))?;
            link.SetDescription(PCWSTR::from_raw(desc_w.as_ptr()))
                .map_err(|e| AppError::Platform(format!("设置快捷方式描述失败: {}", e)))?;
            link.SetWorkingDirectory(PCWSTR::from_raw(work_w.as_ptr()))
                .map_err(|e| AppError::Platform(format!("设置快捷方式工作目录失败: {}", e)))?;

            let persist: IPersistFile = link
                .cast()
                .map_err(|e| AppError::Platform(format!("查询 IPersistFile 接口失败: {}", e)))?;
            persist
                .Save(PCWSTR::from_raw(lnk_w.as_ptr()), true)
                .map_err(|e| AppError::Platform(format!("保存 .lnk 快捷方式失败: {}", e)))?;
        }
        Ok(())
    }

    pub(super) fn read_lnk(lnk_path: &Path) -> Result<LnkInfo, AppError> {
        let _com = ComGuard::init()?;
        let lnk_w = to_wide_null(lnk_path.as_os_str());

        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| AppError::Platform(format!("创建 IShellLinkW 失败: {}", e)))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| AppError::Platform(format!("查询 IPersistFile 接口失败: {}", e)))?;
            // STGM(0) 即 STGM_READ
            persist
                .Load(PCWSTR::from_raw(lnk_w.as_ptr()), STGM(0))
                .map_err(|e| AppError::Platform(format!("加载 .lnk 快捷方式失败: {}", e)))?;

            let mut path_buf = [0u16; 1024];
            let mut find_data = WIN32_FIND_DATAW::default();
            link.GetPath(&mut path_buf, &mut find_data, 0)
                .map_err(|e| AppError::Platform(format!("读取快捷方式目标失败: {}", e)))?;

            let mut args_buf = [0u16; 1024];
            link.GetArguments(&mut args_buf)
                .map_err(|e| AppError::Platform(format!("读取快捷方式参数失败: {}", e)))?;

            let mut icon_buf = [0u16; 1024];
            let mut icon_idx: i32 = 0;
            let _ = link.GetIconLocation(&mut icon_buf, &mut icon_idx);

            Ok(LnkInfo {
                target_path: utf16_z_to_string(&path_buf),
                arguments: utf16_z_to_string(&args_buf),
                icon_path: utf16_z_to_string(&icon_buf),
            })
        }
    }
}
