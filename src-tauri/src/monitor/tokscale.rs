pub use crate::infra::download::{commit_staged_binary_with, download_verified_binary};
pub use crate::monitor::ports::DailyClientModelRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;
#[cfg(windows)]
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelThroughputSample {
    pub client_id: String,
    pub model: String,
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub ms_per_1k_tokens: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowedModelEntry {
    pub client_id: String,
    pub workspace_key: Option<String>,
    pub workspace_label: Option<String>,
    pub session_id: Option<String>,
    pub model: String,
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub ms_per_1k_tokens: Option<f64>,
}

impl WindowedModelEntry {
    pub fn to_throughput_sample(&self) -> ModelThroughputSample {
        ModelThroughputSample {
            client_id: self.client_id.clone(),
            model: self.model.clone(),
            provider: self.provider.clone(),
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            reasoning_tokens: self.reasoning_tokens,
            total_tokens: self.total_tokens,
            cost_usd: self.cost_usd,
            message_count: self.message_count,
            ms_per_1k_tokens: self.ms_per_1k_tokens,
        }
    }
}

/// Normalizes a raw `workspaceKey` / `workspaceLabel` pair into `(canonical_key, display_label, optional_full_path)`.
pub fn normalize_project_identity(
    raw_key: Option<&str>,
    raw_label: Option<&str>,
) -> Option<(String, String, Option<String>)> {
    let key_clean = raw_key
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"));
    let label_clean = raw_label
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"));

    let source = label_clean.or(key_clean)?;
    let normalized_slashes = source.replace('\\', "/");
    let trimmed_path = normalized_slashes.trim_end_matches('/');
    let display_label = trimmed_path
        .rsplit('/')
        .find(|seg| !seg.is_empty() && !seg.ends_with(':'))
        .unwrap_or(trimmed_path)
        .trim()
        .to_string();
    if display_label.is_empty() {
        return None;
    }
    if display_label.eq_ignore_ascii_case("unknown workspace") {
        return Some((
            "__unassigned_workspace__".to_string(),
            "未归属文件夹".to_string(),
            None,
        ));
    }

    let full_path = key_clean
        .map(|s| s.replace('\\', "/").trim_end_matches('/').to_string())
        .filter(|s| s.contains('/'));

    let canonical_key = full_path
        .as_deref()
        .unwrap_or(&display_label)
        .to_ascii_lowercase();

    Some((canonical_key, display_label, full_path))
}

/// Locates `tokscale` executable strictly in portable/standard locations (zero host-specific paths):
/// 1. `<exe_dir>/bin/tokscale(.exe)` or `<exe_dir>/tokscale(.exe)`
/// 2. `<data_dir>/bin/tokscale(.exe)`
/// 3. `PATH`
pub fn locate_tokscale_binary(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "tokscale.exe"
    } else {
        "tokscale"
    };

    if let Some(dir) = exe_dir {
        let in_bin = dir.join("bin").join(bin_name);
        if in_bin.is_file() {
            return Some(in_bin);
        }
        let beside = dir.join(bin_name);
        if beside.is_file() {
            return Some(beside);
        }
    }

    if let Some(dir) = data_dir {
        let p = dir.join("bin").join(bin_name);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

pub const PINNED_TOKSCALE_TAG: &str = "token-monitor-cd0294aa";

/// Pinned MIT release assets from Token-Monitor's fork (`Javis603/tokscale`, `v4.27.1+`, `token-monitor-cd0294aa`:
/// Antigravity desktop sync checkpoint + mtime fix & WorkBuddy duration tracking).
pub fn tokscale_release_asset_for(
    os: &str,
    arch: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    const TAG: &str = PINNED_TOKSCALE_TAG;
    match (os, arch) {
        ("windows", "x86_64") => Some((
            TAG,
            "tokscale-win32-x64.exe",
            "0d04c11f7cef1871675a4710372a3c5a0007a6bd1beb2ea172832367732d1bc0",
        )),
        ("windows", "aarch64") => Some((
            TAG,
            "tokscale-win32-arm64.exe",
            "22fa3e6490eb0d34774d4bccfeff031aea631342e8e2271942ef0ecd61a7620f",
        )),
        ("macos", "aarch64") => Some((
            TAG,
            "tokscale-darwin-arm64",
            "443334976c4720583114c61d66e7b12e7769617692950eb96b4c96153bbbd702",
        )),
        ("macos", "x86_64") => Some((
            TAG,
            "tokscale-darwin-x64",
            "88f1fc9744d1a3ab5969de626c2575b0a77ebb017b9b89e6b271a40241a6f041",
        )),
        ("linux", "x86_64") => Some((
            TAG,
            "tokscale-linux-x64",
            "a3506ac26b3cdb6f9dc89ab378de7aba430202806a33e2d09fee54cdb5a7f8df",
        )),
        ("linux", "aarch64") => Some((
            TAG,
            "tokscale-linux-arm64",
            "d3c13e9418d9b053e424de6c0801f32c75922339810e6592e683ba473da6076f",
        )),
        _ => None,
    }
}

/// Pinned MIT release assets for the active host platform (`Javis603/tokscale`, `token-monitor-cd0294aa`).
pub fn tokscale_release_asset() -> Option<(&'static str, &'static str, &'static str)> {
    tokscale_release_asset_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Ensures `tokscale` exists on a brand-new machine: returns an existing binary or
/// downloads & SHA-256 verifies the pinned MIT fork release into `<data_dir>/bin/`.
/// When a previously Axon-managed binary in `<data_dir>/bin/` carries an older
/// `.pinned_tag` marker, attempts a best-effort verified atomic upgrade while preserving
/// offline fallback to the existing binary.
pub async fn ensure_tokscale_binary(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Result<PathBuf, String> {
    let bin_name = if cfg!(windows) {
        "tokscale.exe"
    } else {
        "tokscale"
    };
    if let Some(found) = locate_tokscale_binary(exe_dir, data_dir) {
        if let (Some(data_root), Some((tag, asset, expected_sha256))) =
            (data_dir, tokscale_release_asset())
        {
            let managed_dest = data_root.join("bin").join(bin_name);
            let tag_sidecar = data_root.join("bin").join("tokscale.pinned_tag");
            if found == managed_dest && tag_sidecar.is_file() {
                let recorded = std::fs::read_to_string(&tag_sidecar)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if !recorded.is_empty() && recorded != tag {
                    let url = format!(
                        "https://github.com/Javis603/tokscale/releases/download/{}/{}",
                        tag, asset
                    );
                    if let Ok(upgraded) =
                        download_verified_binary(&url, expected_sha256, &managed_dest, proxy_url)
                            .await
                    {
                        let _ = std::fs::write(&tag_sidecar, tag);
                        return Ok(upgraded);
                    }
                }
            }
        }
        return Ok(found);
    }
    let Some(data_root) = data_dir else {
        return Err("缺少数据目录，无法自动下载全机扫描引擎".into());
    };
    let Some((tag, asset, expected_sha256)) = tokscale_release_asset() else {
        return Err("当前平台暂无预编译扫描引擎".into());
    };

    let bin_dir = data_root.join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| format!("创建扫描引擎目录失败: {}", e))?;
    let dest = bin_dir.join(bin_name);
    if dest.is_file() {
        return Ok(dest);
    }

    let url = format!(
        "https://github.com/Javis603/tokscale/releases/download/{}/{}",
        tag, asset
    );
    let installed = download_verified_binary(&url, expected_sha256, &dest, proxy_url).await?;
    let _ = std::fs::write(bin_dir.join("tokscale.pinned_tag"), tag);
    Ok(installed)
}

pub async fn run_hidden_command_stdout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    run_hidden_command_stdout_with_proxy(program, args, timeout, None).await
}

pub async fn run_hidden_command_stdout_with_proxy(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    proxy_url: Option<&str>,
) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // Drop blank XDG / TOKSCALE_HEADLESS_DIR values so tokscale falls back cleanly.
    for key in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "TOKSCALE_HEADLESS_DIR"] {
        if let Ok(v) = std::env::var(key) {
            if v.trim().is_empty() {
                cmd.env_remove(key);
            }
        }
    }

    // Forward resolved Windows/system proxy so tokscale can fetch LiteLLM pricing on a fresh PC.
    if let Some(px) = proxy_url.filter(|s| !s.trim().is_empty()) {
        if std::env::var("HTTPS_PROXY").map(|v| v.trim().is_empty()).unwrap_or(true) {
            cmd.env("HTTPS_PROXY", px);
        }
        if std::env::var("HTTP_PROXY").map(|v| v.trim().is_empty()).unwrap_or(true) {
            cmd.env("HTTP_PROXY", px);
        }
    }

    #[cfg(windows)]
    {
        // BELOW_NORMAL_PRIORITY_CLASS keeps foreground apps and the floating orb smooth
        // without starving tokscale.exe into a 75s+ timeout on multi-GB conversation histories.
        cmd.creation_flags(CREATE_NO_WINDOW_FLAG | BELOW_NORMAL_PRIORITY_CLASS);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {}", program.display(), e))?;

    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| format!("{} timed out after {}s", program.display(), timeout.as_secs()))?
        .map_err(|e| format!("{} wait failed: {}", program.display(), e))?;

    // Self-heal corrupted tokscale cache shards (e.g. "source message cache shard is invalid (<path>)")
    // so tokscale recovers warm incremental caching instead of re-reading cold files forever.
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    heal_corrupted_tokscale_shards(&stderr_text);

    if !output.status.success() {
        let stderr = stderr_text.trim().to_string();
        return Err(format!(
            "{} exited with {}: {}",
            program.display(),
            output.status,
            stderr.chars().take(240).collect::<String>()
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn heal_corrupted_tokscale_shards(stderr: &str) {
    for line in stderr.lines() {
        if !line.contains("source message cache shard") {
            continue;
        }
        let Some(open) = line.find('(') else { continue };
        let Some(close) = line[open + 1..].find(')') else { continue };
        let raw = line[open + 1..open + 1 + close].trim();
        let norm = raw.replace('\\', "/").to_ascii_lowercase();
        if norm.contains("/tokscale/cache/source-message-cache-v2/") && norm.ends_with(".bin") {
            let p = Path::new(raw);
            if p.is_file() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// Returns true when a tokscale execution failure indicates a local scan timeout.
pub fn is_tokscale_timeout_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout") || lower.contains("超时")
}

/// Collects standard tokscale cache directories (`~/.cache/tokscale` and `%LOCALAPPDATA%\tokscale`),
/// deliberately excluding `~/.config/tokscale` where credentials live.
pub fn tokscale_cache_candidate_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !roots.iter().any(|existing| existing == &p) {
            roots.push(p);
        }
    };
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".cache").join("tokscale"));
    }
    if let Some(cache_dir) = dirs::cache_dir() {
        push_unique(cache_dir.join("tokscale"));
    }
    if let Some(local_data) = dirs::data_local_dir() {
        push_unique(local_data.join("tokscale"));
    }
    roots
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokscaleCacheClearFailure {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokscaleCacheClearReport {
    pub removed_count: usize,
    pub removed_paths: Vec<String>,
    pub failed_paths: Vec<TokscaleCacheClearFailure>,
}

fn is_whitelisted_tokscale_cache_entry(name_lower: &str, is_dir: bool) -> bool {
    if name_lower.contains("credential")
        || name_lower.contains("secret")
        || name_lower.contains("auth")
        || name_lower.contains("token")
        || name_lower.contains("key")
        || name_lower.contains("config")
    {
        return false;
    }
    if is_dir {
        name_lower == "cache"
            || name_lower == "antigravity-cache"
            || name_lower.starts_with("source-message-cache")
            || name_lower.ends_with(".cache")
    } else {
        name_lower == "pricing-cache.json"
            || name_lower == "models-cache.json"
            || name_lower == "graph-cache.json"
            || name_lower.starts_with("source-message-cache")
            || name_lower.ends_with(".cache")
            || name_lower.ends_with(".idx")
    }
}

/// Clears ONLY strictly whitelisted regenerable cache directories and index files inside
/// the provided tokscale cache roots. Preserves all unknown business subdirectories and ordinary files.
pub fn clear_tokscale_cache_in_roots(roots: &[PathBuf]) -> TokscaleCacheClearReport {
    let mut report = TokscaleCacheClearReport::default();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(root) {
            Ok(rd) => rd,
            Err(e) => {
                report.failed_paths.push(TokscaleCacheClearFailure {
                    path: root.to_string_lossy().into_owned(),
                    error: e.to_string(),
                });
                continue;
            }
        };
        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(e) => {
                    report.failed_paths.push(TokscaleCacheClearFailure {
                        path: root.to_string_lossy().into_owned(),
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let is_dir = file_type.is_dir();
            let is_file = file_type.is_file();
            if !is_dir && !is_file {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !is_whitelisted_tokscale_cache_entry(&name, is_dir) {
                continue;
            }
            let res = if is_dir {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match res {
                Ok(()) => {
                    report.removed_count += 1;
                    report.removed_paths.push(path.to_string_lossy().into_owned());
                }
                Err(e) => {
                    report.failed_paths.push(TokscaleCacheClearFailure {
                        path: path.to_string_lossy().into_owned(),
                        error: e.to_string(),
                    });
                }
            }
        }
    }
    report
}

/// Clears tokscale cache shards across `~/.cache/tokscale` and `%LOCALAPPDATA%\tokscale`.
pub fn clear_tokscale_cache_dirs() -> TokscaleCacheClearReport {
    let roots = tokscale_cache_candidate_roots();
    clear_tokscale_cache_in_roots(&roots)
}

/// Runs Token-Monitor's pre-scan self-sync hooks (`tokscale antigravity sync`, `tokscale cursor sync`)
/// whenever local client stores exist, so fresh usage is captured without relying on any external app.
pub async fn run_pre_scan_self_syncs(bin: &Path, proxy_url: Option<&str>) {
    let Some(home) = dirs::home_dir() else {
        return;
    };

    let has_antigravity = [
        "antigravity",
        "antigravity-ide",
        "antigravity-insiders",
        "antigravity-backup",
    ]
    .iter()
    .any(|name| home.join(".gemini").join(name).is_dir());
    if has_antigravity {
        let _ = run_hidden_command_stdout_with_proxy(
            bin,
            &["antigravity", "sync", "--no-spinner"],
            Duration::from_secs(18),
            proxy_url,
        )
        .await;
    }

    let has_cursor_cred = home
        .join(".config")
        .join("tokscale")
        .join("cursor-credentials.json")
        .is_file();
    if has_cursor_cred {
        let _ = run_hidden_command_stdout_with_proxy(
            bin,
            &["cursor", "sync", "--no-spinner"],
            Duration::from_secs(15),
            proxy_url,
        )
        .await;
    }
}

pub async fn query_tokscale_version(bin: &Path) -> Option<String> {
    let out = run_hidden_command_stdout(bin, &["--version"], Duration::from_secs(5))
        .await
        .ok()?;
    let trimmed = out.lines().next()?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(
            trimmed
                .strip_prefix("tokscale ")
                .unwrap_or(trimmed)
                .trim()
                .to_string(),
        )
    }
}

pub fn normalize_client_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "unknown".to_string();
    }
    match lower.as_str() {
        "antigravity-cli" | "antigravity-extension" | "antigravity" => "antigravity".into(),
        "micode" | "micode-desktop" | "mimo" => "mimo".into(),
        "kilocode" | "kilo" | "kilo-code" => "kilo".into(),
        "devin-cli" | "devin-desktop" | "devin" => "devin".into(),
        "claude-code" | "claude" => "claude".into(),
        "qoder-cn" | "qodercn" => "qodercn".into(),
        "lm-studio" | "lmstudio" => "lmstudio".into(),
        "cherry-studio" | "cherrystudio" => "cherrystudio".into(),
        "oh-my-pi" | "omp" => "omp".into(),
        "command-code" | "commandcode" => "commandcode".into(),
        "mcode" | "minimax-code" | "minimaxcode" => "mcode".into(),
        "catpaw" | "cat-paw" => "catpaw".into(),
        "deeptutor" | "deep-tutor" => "deeptutor".into(),
        "goose" => "goose".into(),
        "vibe" | "mistral-vibe" | "mistralvibe" => "vibe".into(),
        "muse-code" | "muse" => "muse".into(),
        "axon" | "lingoball" | "lingo-ball" => "axon".into(),
        _ => {
            if lower.contains("claude") {
                "claude".into()
            } else if lower.contains("codex") {
                "codex".into()
            } else if lower.contains("antigravity") {
                "antigravity".into()
            } else if lower.contains("cursor") {
                "cursor".into()
            } else if lower.contains("copilot") {
                "copilot".into()
            } else if lower.contains("opencode") {
                "opencode".into()
            } else if lower.contains("openclaw") {
                "openclaw".into()
            } else if lower.contains("hermes") {
                "hermes".into()
            } else if lower.contains("kimi") {
                "kimi".into()
            } else if lower.contains("qwen") {
                "qwen".into()
            } else if lower.contains("gemini") {
                "gemini".into()
            } else if lower.contains("ollama") {
                "ollama".into()
            } else if lower.contains("zcode") {
                "zcode".into()
            } else if lower.contains("qodercn") {
                "qodercn".into()
            } else if lower.contains("qoder") {
                "qoder".into()
            } else if lower.contains("cherrystudio") || lower.contains("cherry_studio") {
                "cherrystudio".into()
            } else if lower.contains("lmstudio") || lower.contains("lm_studio") {
                "lmstudio".into()
            } else if lower.contains("muse") {
                "muse".into()
            } else {
                lower
            }
        }
    }
}

pub fn client_display_label(id: &str) -> String {
    match id {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "hermes" => "Hermes Agent",
        "openclaw" => "OpenClaw",
        "cline" => "Cline",
        "amp" => "Amp",
        "droid" => "Factory Droid",
        "kimi" => "Kimi",
        "qwen" => "Qwen",
        "grok" => "Grok Build",
        "copilot" => "GitHub Copilot",
        "pi" => "Pi",
        "omp" => "Oh My Pi",
        "zed" => "Zed",
        "kilo" => "Kilo",
        "commandcode" => "Command Code",
        "mcode" => "MiniMax Code",
        "catpaw" => "CatPaw",
        "deeptutor" => "DeepTutor",
        "goose" => "Goose",
        "vibe" => "Mistral Vibe",
        "mimo" => "Xiaomi MiMo",
        "muse" => "Muse Code",
        "zcode" => "ZCode",
        "kiro" => "Kiro",
        "codebuddy" => "CodeBuddy",
        "workbuddy" => "WorkBuddy",
        "proma" => "Proma",
        "qodercn" => "Qoder CN",
        "qoder" => "Qoder",
        "reasonix" => "Reasonix",
        "dsh" => "DeepSeek Harness",
        "cherrystudio" => "Cherry Studio",
        "lmstudio" => "LM Studio",
        "unsloth" => "Unsloth",
        "devin" => "Devin",
        "fx" => "fx",
        "gemini" => "Gemini",
        "ollama" => "Ollama",
        "axon" | "lingoball" => "智枢 MCP",
        "trae" => "Trae",
        "roocode" => "Roo Code",
        "windsurf" => "Windsurf",
        "augment" => "Augment",
        other => return other.to_string(),
    }
    .to_string()
}

pub fn infer_provider_from_model(model: &str, client_id: &str) -> String {
    let m = model.to_ascii_lowercase();
    if m.contains("claude") {
        "anthropic".into()
    } else if m.contains("gemini") {
        "google".into()
    } else if m.contains("gpt") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") || m.contains("codex") {
        "openai".into()
    } else if m.contains("deepseek") {
        "deepseek".into()
    } else if m.contains("glm") {
        "zhipu".into()
    } else if m.contains("kimi") || m.contains("moonshot") {
        "moonshot".into()
    } else if m.contains("minimax") {
        "minimax".into()
    } else if m.contains("qwen") {
        "alibaba".into()
    } else if m.contains("grok") {
        "xai".into()
    } else if m.contains("llama") || m.contains("mistral") || client_id == "ollama" || client_id == "lmstudio" {
        "local".into()
    } else if client_id == "axon" || client_id == "lingoball" {
        "axon".into()
    } else {
        "other".into()
    }
}

fn has_disjoint_reasoning(client_id: &str) -> bool {
    matches!(
        client_id,
        "reasonix" | "codex" | "droid" | "dsh" | "zcode" | "opencode" | "muse"
    )
}

fn as_u64(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0).round() as u64))
            .unwrap_or(0),
        Some(Value::String(s)) => s
            .trim()
            .replace(',', "")
            .parse::<f64>()
            .map(|f| f.max(0.0).round() as u64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn as_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
        Some(Value::String(s)) => s
            .trim()
            .replace(['$', ','], "")
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn extract_json_payload(stdout: &str) -> Result<Value, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err("empty stdout".into());
    }
    if let Ok(v) = serde_json::from_slice::<Value>(trimmed.as_bytes()) {
        return Ok(v);
    }
    for ch in ['{', '['] {
        if let Some(pos) = trimmed.find(ch) {
            if let Ok(v) = serde_json::from_slice::<Value>(trimmed[pos..].as_bytes()) {
                return Ok(v);
            }
        }
    }
    Err("failed to parse tokscale JSON output".into())
}

pub fn parse_tokscale_graph_json(stdout: &str) -> Result<Vec<DailyClientModelRecord>, String> {
    let root = extract_json_payload(stdout)?;
    let Some(contribs) = root.get("contributions").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for day in contribs {
        let Some(date_raw) = day.get("date").and_then(|v| v.as_str()) else {
            continue;
        };
        let date: String = date_raw.chars().take(10).collect();
        if date.len() != 10 {
            continue;
        }

        let Some(clients) = day.get("clients").and_then(|v| v.as_array()) else {
            continue;
        };
        for row in clients {
            let raw_client = row
                .get("client")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let client_id = normalize_client_id(raw_client);
            let model_raw = row
                .get("modelId")
                .or_else(|| row.get("model"))
                .or_else(|| row.get("model_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .trim();
            let model = if client_id == "cursor"
                && (model_raw.eq_ignore_ascii_case("auto")
                    || model_raw.eq_ignore_ascii_case("default"))
            {
                "cursor-auto".to_string()
            } else if model_raw.is_empty() {
                "unknown".to_string()
            } else {
                model_raw.to_string()
            };

            let tok = row.get("tokens");
            let input = as_u64(tok.and_then(|t| t.get("input")));
            let output_raw = as_u64(tok.and_then(|t| t.get("output")));
            let cache_read = as_u64(
                tok.and_then(|t| t.get("cacheRead").or_else(|| t.get("cache_read"))),
            );
            let cache_write = as_u64(
                tok.and_then(|t| t.get("cacheWrite").or_else(|| t.get("cache_write"))),
            );
            let reasoning = as_u64(tok.and_then(|t| t.get("reasoning")));

            let disjoint = has_disjoint_reasoning(&client_id);
            let total = input
                .saturating_add(output_raw)
                .saturating_add(cache_read)
                .saturating_add(cache_write)
                .saturating_add(if disjoint { reasoning } else { 0 });
            let cost = as_f64(row.get("cost").or_else(|| row.get("costUsd")));
            let messages = if client_id == "reasonix" {
                0
            } else {
                as_u64(row.get("messages").or_else(|| row.get("messageCount")))
            };

            if total == 0 && cost == 0.0 && messages == 0 {
                continue;
            }

            let provider = row
                .get("provider")
                .or_else(|| row.get("providerId"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
                .map(ToString::to_string)
                .unwrap_or_else(|| infer_provider_from_model(&model, &client_id));

            out.push(DailyClientModelRecord {
                date: date.clone(),
                client_id,
                model,
                provider,
                input_tokens: input,
                output_tokens: output_raw,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                total_tokens: total,
                cost_usd: cost.max(0.0),
                message_count: messages,
                source: "tokscale".to_string(),
            });
        }
    }

    Ok(out)
}

pub fn parse_tokscale_models_json(stdout: &str) -> Result<Vec<ModelThroughputSample>, String> {
    let root = extract_json_payload(stdout)?;
    let Some(entries) = root.get("entries").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries {
        let client_id = normalize_client_id(
            entry
                .get("client")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown"),
        );
        let model = entry
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let provider = entry
            .get("provider")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| infer_provider_from_model(&model, &client_id));

        let input = as_u64(entry.get("input"));
        let output = as_u64(entry.get("output"));
        let cache_read = as_u64(entry.get("cacheRead"));
        let cache_write = as_u64(entry.get("cacheWrite"));
        let reasoning = as_u64(entry.get("reasoning"));
        let disjoint = has_disjoint_reasoning(&client_id);
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write)
            .saturating_add(if disjoint { reasoning } else { 0 });
        let cost = as_f64(entry.get("cost")).max(0.0);
        let messages = as_u64(entry.get("messageCount"));
        let ms_per_1k = entry
            .get("performance")
            .and_then(|p| p.get("msPer1KTokens"))
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0);

        out.push(ModelThroughputSample {
            client_id,
            model,
            provider,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            reasoning_tokens: reasoning,
            total_tokens: total,
            cost_usd: cost,
            message_count: messages,
            ms_per_1k_tokens: ms_per_1k,
        });
    }
    Ok(out)
}

fn parse_window_entries_array(entries: &[Value]) -> Vec<WindowedModelEntry> {
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let client_id = normalize_client_id(
            entry
                .get("client")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown"),
        );
        let model = entry
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let provider = entry
            .get("provider")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| infer_provider_from_model(&model, &client_id));

        let workspace_key = entry
            .get("workspaceKey")
            .or_else(|| entry.get("workspace"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let workspace_label = entry
            .get("workspaceLabel")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let session_id = entry
            .get("sessionId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let input = as_u64(entry.get("input"));
        let output = as_u64(entry.get("output"));
        let cache_read = as_u64(entry.get("cacheRead"));
        let cache_write = as_u64(entry.get("cacheWrite"));
        let reasoning = as_u64(entry.get("reasoning"));
        let disjoint = has_disjoint_reasoning(&client_id);
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write)
            .saturating_add(if disjoint { reasoning } else { 0 });
        let cost = as_f64(entry.get("cost")).max(0.0);
        let messages = as_u64(entry.get("messageCount"));
        if total == 0 && cost == 0.0 && messages == 0 {
            continue;
        }
        let ms_per_1k = entry
            .get("performance")
            .and_then(|p| p.get("msPer1KTokens"))
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0);

        out.push(WindowedModelEntry {
            client_id,
            workspace_key,
            workspace_label,
            session_id,
            model,
            provider,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            reasoning_tokens: reasoning,
            total_tokens: total,
            cost_usd: cost,
            message_count: messages,
            ms_per_1k_tokens: ms_per_1k,
        });
    }
    out
}

/// Parses `tokscale --json --window <k:since:until> ... --group-by client,workspace,session,model`.
pub fn parse_tokscale_windowed_models_json(
    stdout: &str,
) -> Result<std::collections::HashMap<String, Vec<WindowedModelEntry>>, String> {
    let root = extract_json_payload(stdout)?;
    let mut map = std::collections::HashMap::new();
    if let Some(windows) = root.get("windows").and_then(|v| v.as_object()) {
        for (name, body) in windows {
            if let Some(entries) = body.get("entries").and_then(|v| v.as_array()) {
                map.insert(name.clone(), parse_window_entries_array(entries));
            }
        }
        return Ok(map);
    }
    if let Some(entries) = root.get("entries").and_then(|v| v.as_array()) {
        map.insert("today".to_string(), parse_window_entries_array(entries));
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_error_detection_matches_local_scan_timeouts() {
        assert!(is_tokscale_timeout_error("tokscale.exe timed out after 60s"));
        assert!(is_tokscale_timeout_error("command TIMEOUT waiting"));
        assert!(is_tokscale_timeout_error("本地扫描超时"));
        assert!(!is_tokscale_timeout_error("exited with code 1: invalid json"));
    }

    #[test]
    fn clear_tokscale_cache_whitelist_removes_only_known_caches_and_preserves_unknown_items() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_root = tmp.path().join("tokscale");
        let shards = cache_root.join("cache").join("source-message-cache-v2");
        let msg_cache_dir = cache_root.join("source-message-cache-v3");
        let custom_dir = cache_root.join("custom-business-exports");
        std::fs::create_dir_all(&shards).unwrap();
        std::fs::create_dir_all(&msg_cache_dir).unwrap();
        std::fs::create_dir_all(&custom_dir).unwrap();

        std::fs::write(shards.join("shard-1.bin"), b"corrupt").unwrap();
        std::fs::write(msg_cache_dir.join("part.bin"), b"corrupt-2").unwrap();
        std::fs::write(cache_root.join("pricing-cache.json"), b"{}").unwrap();
        std::fs::write(cache_root.join("session.idx"), b"idx").unwrap();
        std::fs::write(cache_root.join("temp.cache"), b"cache").unwrap();
        std::fs::write(cache_root.join("cursor-credentials.json"), b"secret").unwrap();
        std::fs::write(cache_root.join("user-notes.txt"), b"keep-ordinary-file").unwrap();
        std::fs::write(custom_dir.join("report.json"), b"{\"keep\":true}").unwrap();

        let report = clear_tokscale_cache_in_roots(&[cache_root.clone()]);
        assert_eq!(report.removed_count, 5);
        assert!(report.failed_paths.is_empty());
        assert!(!shards.exists());
        assert!(!msg_cache_dir.exists());
        assert!(!cache_root.join("pricing-cache.json").exists());
        assert!(!cache_root.join("session.idx").exists());
        assert!(!cache_root.join("temp.cache").exists());

        // Unknown directories, ordinary files, and credentials must remain untouched
        assert!(cache_root.join("cursor-credentials.json").is_file());
        assert_eq!(
            std::fs::read_to_string(cache_root.join("user-notes.txt")).unwrap(),
            "keep-ordinary-file"
        );
        assert_eq!(
            std::fs::read_to_string(custom_dir.join("report.json")).unwrap(),
            "{\"keep\":true}"
        );
    }

    #[test]
    fn commit_staged_binary_rolls_back_to_old_on_final_rename_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let dest = bin_dir.join("tokscale.exe");
        let tmp_part = bin_dir.join("tokscale.exe.part");
        let old_bak = bin_dir.join("tokscale.exe.old");

        std::fs::write(&dest, b"old-working-binary-v1").unwrap();
        std::fs::write(&tmp_part, b"new-staged-binary-v2").unwrap();

        let err = commit_staged_binary_with(&tmp_part, &dest, |_src, _dst| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated final rename failure",
            ))
        })
        .unwrap_err();
        assert!(err.contains("已恢复旧版"), "unexpected error: {}", err);
        assert_eq!(std::fs::read(&dest).unwrap(), b"old-working-binary-v1");
        assert!(!tmp_part.exists(), ".part must be cleaned up on failure");
        assert!(!old_bak.exists(), ".old must be restored to dest");
    }

    #[test]
    fn commit_staged_binary_replaces_existing_and_removes_old_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let dest = bin_dir.join("tokscale.exe");
        let tmp_part = bin_dir.join("tokscale.exe.part");
        let old_bak = bin_dir.join("tokscale.exe.old");

        std::fs::write(&dest, b"old-working-binary-v1").unwrap();
        std::fs::write(&tmp_part, b"new-staged-binary-v2").unwrap();

        let out = commit_staged_binary_with(&tmp_part, &dest, |src, dst| std::fs::rename(src, dst))
            .unwrap();
        assert_eq!(out, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), b"new-staged-binary-v2");
        assert!(!tmp_part.exists());
        assert!(!old_bak.exists());
    }

    #[test]
    fn pinned_tokscale_release_assets_match_all_supported_platforms() {
        assert_eq!(PINNED_TOKSCALE_TAG, "token-monitor-cd0294aa");
        let targets = [
            (
                "windows",
                "x86_64",
                "tokscale-win32-x64.exe",
                "0d04c11f7cef1871675a4710372a3c5a0007a6bd1beb2ea172832367732d1bc0",
            ),
            (
                "windows",
                "aarch64",
                "tokscale-win32-arm64.exe",
                "22fa3e6490eb0d34774d4bccfeff031aea631342e8e2271942ef0ecd61a7620f",
            ),
            (
                "macos",
                "aarch64",
                "tokscale-darwin-arm64",
                "443334976c4720583114c61d66e7b12e7769617692950eb96b4c96153bbbd702",
            ),
            (
                "macos",
                "x86_64",
                "tokscale-darwin-x64",
                "88f1fc9744d1a3ab5969de626c2575b0a77ebb017b9b89e6b271a40241a6f041",
            ),
            (
                "linux",
                "x86_64",
                "tokscale-linux-x64",
                "a3506ac26b3cdb6f9dc89ab378de7aba430202806a33e2d09fee54cdb5a7f8df",
            ),
            (
                "linux",
                "aarch64",
                "tokscale-linux-arm64",
                "d3c13e9418d9b053e424de6c0801f32c75922339810e6592e683ba473da6076f",
            ),
        ];
        for (os, arch, expected_asset, expected_sha) in targets {
            let (tag, asset, sha) = tokscale_release_asset_for(os, arch)
                .unwrap_or_else(|| panic!("missing tokscale asset for {}/{}", os, arch));
            assert_eq!(tag, PINNED_TOKSCALE_TAG);
            assert_eq!(asset, expected_asset);
            assert_eq!(sha, expected_sha);
            assert_eq!(sha.len(), 64, "sha256 length mismatch for {}", asset);
            assert!(
                sha.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "non-lowercase-hex sha256 for {}",
                asset
            );
        }
        assert!(tokscale_release_asset_for("freebsd", "x86_64").is_none());
    }

    #[test]
    fn normalize_and_label_v427_fork_clients() {
        assert_eq!(normalize_client_id("minimax-code"), "mcode");
        assert_eq!(client_display_label("mcode"), "MiniMax Code");
        assert_eq!(normalize_client_id("CatPaw"), "catpaw");
        assert_eq!(client_display_label("catpaw"), "CatPaw");
        assert_eq!(normalize_client_id("DeepTutor"), "deeptutor");
        assert_eq!(client_display_label("deeptutor"), "DeepTutor");
        assert_eq!(normalize_client_id("mistral-vibe"), "vibe");
        assert_eq!(client_display_label("vibe"), "Mistral Vibe");
        assert_eq!(normalize_client_id("Goose"), "goose");
        assert_eq!(client_display_label("goose"), "Goose");
    }
}
