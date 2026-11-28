use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyClientModelRecord {
    pub date: String,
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
    pub source: String,
}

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

/// Locates `tokscale` executable in strict priority order:
/// 1. `<exe_dir>/bin/tokscale.exe`
/// 2. `<data_dir>/bin/tokscale.exe`
/// 3. Token Monitor unpacked native CLI binary on Windows
/// 4. `PATH`
pub fn locate_tokscale_binary(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "tokscale.exe"
    } else {
        "tokscale"
    };

    if let Some(dir) = exe_dir {
        let p = dir.join("bin").join(bin_name);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(dir) = data_dir {
        let p = dir.join("bin").join(bin_name);
        if p.is_file() {
            return Some(p);
        }
    }

    #[cfg(windows)]
    {
        let tm_unpacked = PathBuf::from(
            r"F:\AI\Token-Monitor\Token Monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe",
        );
        if tm_unpacked.is_file() {
            return Some(tm_unpacked);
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

pub async fn run_hidden_command_stdout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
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

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {}", program.display(), e))?;

    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| format!("{} timed out after {}s", program.display(), timeout.as_secs()))?
        .map_err(|e| format!("{} wait failed: {}", program.display(), e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "{} exited with {}: {}",
            program.display(),
            output.status,
            stderr.chars().take(240).collect::<String>()
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
        "muse-code" | "muse" => "muse".into(),
        "lingoball" | "lingo-ball" => "lingoball".into(),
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
        "lingoball" => "灵桥 MCP",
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
    } else if client_id == "lingoball" {
        "lingoball".into()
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
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }
    for ch in ['{', '['] {
        if let Some(pos) = trimmed.find(ch) {
            if let Ok(v) = serde_json::from_str::<Value>(&trimmed[pos..]) {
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
