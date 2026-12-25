//! 通用安全二进制下载、SHA-256 校验与原子替换/回滚逻辑（零业务依赖）。

use std::path::{Path, PathBuf};
use std::time::Duration;

/// 流式下载可执行文件至同目录 `.part` 临时文件，校验 SHA-256，设置权限并原子替换目标路径。
pub async fn download_verified_binary(
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    proxy_url: Option<&str>,
) -> Result<PathBuf, String> {
    let parent = dest
        .parent()
        .ok_or_else(|| "目标路径缺少父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("创建引擎目录失败: {}", e))?;

    let mut clients: Vec<reqwest::Client> = Vec::new();
    if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p.trim()) {
            if let Ok(c) = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
                .user_agent("LingoHub/2.0")
                .proxy(px)
                .build()
            {
                clients.push(c);
            }
        }
    }
    clients.push(
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .user_agent("LingoHub/2.0")
            .no_proxy()
            .build()
            .map_err(|e| format!("初始化下载客户端失败: {}", e))?,
    );

    let mut resp_opt = None;
    let mut last_dl_err = String::new();
    for client in &clients {
        match client.get(url).send().await {
            Ok(r) if r.status().is_success() => {
                resp_opt = Some(r);
                break;
            }
            Ok(r) => {
                last_dl_err = format!("HTTP {}", r.status().as_u16());
            }
            Err(e) => {
                last_dl_err = e.to_string();
            }
        }
    }
    let resp = resp_opt
        .ok_or_else(|| format!("自动下载引擎失败（请检查网络/代理）: {}", last_dl_err))?;

    use futures_util::StreamExt;
    use std::io::Write;

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("binary");
    let tmp_path = parent.join(format!("{}.part", file_name));
    let mut file =
        std::fs::File::create(&tmp_path).map_err(|e| format!("写入临时引擎失败: {}", e))?;
    let mut hasher = crate::crypto_util::sha256_context();
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("下载引擎中断: {}", e));
            }
        };
        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("写入引擎失败: {}", e));
        }
    }
    if let Err(e) = file.flush() {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("刷新临时引擎缓冲失败: {}", e));
    }
    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("同步临时引擎落盘失败: {}", e));
    }
    drop(file);

    let actual_sha256 = crate::crypto_util::hex_encode(hasher.finish().as_ref());
    let expected_clean = expected_sha256.trim();
    if !actual_sha256.eq_ignore_ascii_case(expected_clean) {
        let _ = std::fs::remove_file(&tmp_path);
        let exp_preview = &expected_clean[..expected_clean.len().min(12)];
        let act_preview = &actual_sha256[..actual_sha256.len().min(12)];
        return Err(format!(
            "引擎 SHA-256 校验不匹配（期望 {}，实际 {}）",
            exp_preview, act_preview
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755));
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&tmp_path)
            .output();
    }

    commit_staged_binary_with(&tmp_path, dest, |src, dst| std::fs::rename(src, dst))
}

/// 将已校验的暂存二进制文件原子切换至目标路径；若存在旧版则备份并在替换失败时回滚。
pub fn commit_staged_binary_with<F>(
    tmp_path: &Path,
    dest: &Path,
    promote_fn: F,
) -> Result<PathBuf, String>
where
    F: FnOnce(&Path, &Path) -> std::io::Result<()>,
{
    let parent = dest
        .parent()
        .ok_or_else(|| "目标路径缺少父目录".to_string())?;
    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("binary");

    let old_backup = if std::fs::symlink_metadata(dest).is_ok() {
        let old_path = parent.join(format!("{}.old", file_name));
        if std::fs::symlink_metadata(&old_path).is_ok() {
            if let Err(e) = std::fs::remove_file(&old_path) {
                let _ = std::fs::remove_file(tmp_path);
                return Err(format!("清理残留旧版备份失败: {}", e));
            }
        }
        if let Err(e) = std::fs::rename(dest, &old_path) {
            let _ = std::fs::remove_file(tmp_path);
            return Err(format!("备份旧版引擎失败: {}", e));
        }
        Some(old_path)
    } else {
        None
    };

    if let Err(e) = promote_fn(tmp_path, dest) {
        let _ = std::fs::remove_file(tmp_path);
        if let Some(ref old_path) = old_backup {
            if let Err(rb_err) = std::fs::rename(old_path, dest) {
                return Err(format!(
                    "安装引擎失败（{}），且回滚旧版失败: {}",
                    e, rb_err
                ));
            }
            return Err(format!("安装引擎失败（已恢复旧版）: {}", e));
        }
        return Err(format!("安装引擎失败: {}", e));
    }

    if let Some(old_path) = old_backup {
        let _ = std::fs::remove_file(&old_path);
    }
    Ok(dest.to_path_buf())
}
