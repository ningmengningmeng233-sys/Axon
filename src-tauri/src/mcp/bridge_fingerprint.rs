use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BridgePeerProfile {
    pub peer_key: String,
    pub display_name: String,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub protocol_version: Option<String>,
    pub supports_sampling: Option<bool>,
    pub supports_roots: Option<bool>,
    pub user_agent: Option<String>,
    pub runtime_hint: String,
    pub origin: Option<String>,
    pub remote_ip: Option<String>,
    pub network_hint: String,
    pub transport_mode: String,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub request_count: u64,
    pub initialize_count: u64,
    pub recent_tools: Vec<String>,
    pub max_parallel_burst: u32,
    pub avg_poll_interval_sec: Option<u64>,
    pub path_style: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BridgeQuizReport {
    pub id: String,
    pub peer_name: String,
    pub evaluated_at_ms: u64,
    pub digest: String,
    pub source: String,
    pub capability_tier: String,
    pub suspected_family: String,
    pub confidence_pct: u32,
    pub score: u32,
    pub count_passed: bool,
    pub count_detail: String,
    pub constraint_passed: bool,
    pub constraint_detail: String,
    pub cutoff_observed: Option<String>,
    pub claimed_model: Option<String>,
    pub code_style_tags: Vec<String>,
    pub anchor_summary: String,
    pub findings: Vec<String>,
    pub drift_summary: Option<String>,
}

struct PeerEntry {
    profile: BridgePeerProfile,
    recent_ts: VecDeque<u64>,
    sse_count: u32,
    json_count: u32,
    poll_interval: Option<u64>,
    saw_slash: bool,
    saw_backslash: bool,
}

impl PeerEntry {
    fn new(profile: BridgePeerProfile) -> Self {
        Self {
            profile,
            recent_ts: VecDeque::new(),
            sse_count: 0,
            json_count: 0,
            poll_interval: None,
            saw_slash: false,
            saw_backslash: false,
        }
    }
}

#[derive(Default)]
struct PeerStore {
    entries: Vec<PeerEntry>,
}

impl PeerStore {
    fn profiles(&self) -> Vec<BridgePeerProfile> {
        self.entries.iter().map(|e| e.profile.clone()).collect()
    }
}

pub struct BridgeFingerprintEngine {
    data_dir: Option<PathBuf>,
    peers: Mutex<PeerStore>,
    reports: Mutex<Vec<BridgeQuizReport>>,
    last_peers_persist_ms: AtomicU64,
}

impl BridgeFingerprintEngine {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let mut entries = Vec::new();
        let mut reports = Vec::new();
        if let Some(dir) = &data_dir {
            if let Ok(bytes) = std::fs::read(dir.join("bridge_peers.json")) {
                if let Ok(mut list) = serde_json::from_slice::<Vec<BridgePeerProfile>>(&bytes) {
                    list.sort_by(|a, b| b.last_seen_ms.cmp(&a.last_seen_ms));
                    list.truncate(30);
                    entries = list.into_iter().map(PeerEntry::new).collect();
                }
            }
            if let Ok(bytes) = std::fs::read(dir.join("bridge_quiz_reports.json")) {
                if let Ok(mut list) = serde_json::from_slice::<Vec<BridgeQuizReport>>(&bytes) {
                    if list.len() > 50 {
                        let start = list.len() - 50;
                        list = list.split_off(start);
                    }
                    reports = list;
                }
            }
        }
        Self {
            data_dir,
            peers: Mutex::new(PeerStore { entries }),
            reports: Mutex::new(reports),
            last_peers_persist_ms: AtomicU64::new(0),
        }
    }

    pub fn list_peers(&self) -> Vec<BridgePeerProfile> {
        let store = self.peers.lock().unwrap_or_else(|p| p.into_inner());
        let mut list = store.profiles();
        list.sort_by(|a, b| b.last_seen_ms.cmp(&a.last_seen_ms));
        list.truncate(20);
        list
    }

    pub fn list_reports(&self) -> Vec<BridgeQuizReport> {
        let reports = self.reports.lock().unwrap_or_else(|p| p.into_inner());
        let mut list = reports.clone();
        list.sort_by(|a, b| b.evaluated_at_ms.cmp(&a.evaluated_at_ms));
        list.truncate(30);
        list
    }

    pub fn observe_mcp_http(
        &self,
        user_agent: Option<&str>,
        origin: Option<&str>,
        remote_ip: Option<&str>,
        protocol_header: Option<&str>,
        wants_sse: bool,
        rpc_body: Option<&[u8]>,
    ) -> bool {
        let now = now_unix_ms();
        let obs = rpc_body.and_then(parse_rpc_body);
        let runtime_hint = infer_runtime_hint(user_agent, origin);
        let network_hint = infer_network_hint(remote_ip, origin);
        let client_name = obs.as_ref().and_then(|o| o.client_name.clone());
        let client_version = obs.as_ref().and_then(|o| o.client_version.clone());
        let protocol_version = obs
            .as_ref()
            .and_then(|o| o.protocol_version.clone())
            .or_else(|| protocol_header.map(ToString::to_string));
        let is_initialize = obs
            .as_ref()
            .and_then(|o| o.method.as_deref())
            == Some("initialize");

        let mut store = self.peers.lock().unwrap_or_else(|p| p.into_inner());

        let mut found_idx = None;
        for (i, e) in store.entries.iter().enumerate() {
            let same_ip_ua = (remote_ip.is_some() || user_agent.is_some())
                && e.profile.remote_ip.as_deref() == remote_ip
                && e.profile.user_agent.as_deref() == user_agent;
            let same_client = match (&e.profile.client_name, &client_name) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            };
            if same_ip_ua || same_client {
                found_idx = Some(i);
                break;
            }
        }

        let mut is_new = false;
        let idx = match found_idx {
            Some(i) => i,
            None => {
                is_new = true;
                let profile = BridgePeerProfile {
                    peer_key: make_peer_key(remote_ip, user_agent, client_name.as_deref()),
                    runtime_hint: runtime_hint.clone(),
                    network_hint: network_hint.clone(),
                    transport_mode: "纯 JSON 短连".to_string(),
                    first_seen_ms: now,
                    last_seen_ms: now,
                    path_style: "未观察".to_string(),
                    ..Default::default()
                };
                store.entries.push(PeerEntry::new(profile));
                store.entries.len() - 1
            }
        };

        {
            let entry = &mut store.entries[idx];
            if entry.profile.first_seen_ms == 0 {
                entry.profile.first_seen_ms = now;
            }
            entry.profile.last_seen_ms = now;
            entry.profile.request_count = entry.profile.request_count.saturating_add(1);

            if let Some(name) = client_name.clone() {
                entry.profile.client_name = Some(name);
            }
            if let Some(ver) = client_version {
                entry.profile.client_version = Some(ver);
            }
            if let Some(pv) = protocol_version {
                entry.profile.protocol_version = Some(pv);
            }
            if let Some(o) = obs.as_ref() {
                if o.supports_sampling.is_some() {
                    entry.profile.supports_sampling = o.supports_sampling;
                }
                if o.supports_roots.is_some() {
                    entry.profile.supports_roots = o.supports_roots;
                }
            }
            if let Some(ua) = user_agent {
                entry.profile.user_agent = Some(ua.to_string());
            }
            if let Some(ip) = remote_ip {
                entry.profile.remote_ip = Some(ip.to_string());
            }
            if let Some(o) = origin {
                entry.profile.origin = Some(o.to_string());
            }
            entry.profile.runtime_hint = runtime_hint.clone();
            entry.profile.network_hint = network_hint.clone();

            if is_initialize {
                entry.profile.initialize_count = entry.profile.initialize_count.saturating_add(1);
            }

            if let Some(o) = obs.as_ref() {
                if let Some(tool) = &o.tool_name {
                    entry.profile.recent_tools.retain(|t| t != tool);
                    entry.profile.recent_tools.insert(0, tool.clone());
                    entry.profile.recent_tools.truncate(10);
                }
                let (saw_slash, saw_backslash) = o.path_chars;
                if saw_slash || saw_backslash {
                    entry.saw_slash |= saw_slash;
                    entry.saw_backslash |= saw_backslash;
                    entry.profile.path_style =
                        compute_path_style(entry.saw_slash, entry.saw_backslash);
                }
            }

            if wants_sse {
                entry.sse_count = entry.sse_count.saturating_add(1);
            } else {
                entry.json_count = entry.json_count.saturating_add(1);
            }
            entry.profile.transport_mode =
                transport_mode(entry.sse_count, entry.json_count).to_string();

            entry.recent_ts.push_back(now);
            while entry.recent_ts.len() > 16 {
                entry.recent_ts.pop_front();
            }
            let burst = entry
                .recent_ts
                .iter()
                .filter(|&&t| now.saturating_sub(t) <= 500)
                .count() as u32;
            if burst > entry.profile.max_parallel_burst {
                entry.profile.max_parallel_burst = burst;
            }
            entry.poll_interval = compute_poll_interval(&entry.recent_ts);
            let poll_interval = entry.poll_interval;
            if let Some(pi) = poll_interval {
                entry.profile.avg_poll_interval_sec = Some(pi);
            }

            let display = display_name_for(&entry.profile, origin, &runtime_hint);
            entry.profile.display_name = display;
        }

        let persist_now = is_initialize || {
            let last = self.last_peers_persist_ms.load(Ordering::Relaxed);
            now.saturating_sub(last) >= 5000
        };
        let snapshot = if persist_now {
            if store.entries.len() > 30 {
                store
                    .entries
                    .sort_by(|a, b| b.profile.last_seen_ms.cmp(&a.profile.last_seen_ms));
                store.entries.truncate(30);
            }
            Some(store.profiles())
        } else {
            None
        };
        drop(store);
        if let Some(profiles) = snapshot {
            self.last_peers_persist_ms.store(now, Ordering::Relaxed);
            self.persist_peers(&profiles);
        }

        is_new || is_initialize
    }

    pub fn evaluate_quiz(
        &self,
        peer_name: &str,
        raw_answer: &str,
        source: &str,
    ) -> Result<BridgeQuizReport, String> {
        let value = extract_json_value(raw_answer)?;
        let mut score: u32 = 0;
        let mut findings: Vec<String> = Vec::new();

        let color = value
            .get("q_color")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let number = value.get("q_number").and_then(Value::as_i64);
        let animal = value
            .get("q_animal")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let code = value
            .get("q_code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let style = value
            .get("q_style")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let constraint = value
            .get("q_constraint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let q_count = value.get("q_count");
        let r = q_count.and_then(|c| c.get("r")).and_then(Value::as_u64);
        let len = q_count.and_then(|c| c.get("len")).and_then(Value::as_u64);
        let count_passed = r == Some(3) && len == Some(14);
        if count_passed {
            score += 25;
        }
        let count_detail = if count_passed {
            "r 与字符数均正确（r=3, len=14）".to_string()
        } else {
            format!(
                "实答 r={}, len={}（标准应为 r=3, len=14）",
                r.map(|x| x.to_string()).unwrap_or_else(|| "?".into()),
                len.map(|x| x.to_string()).unwrap_or_else(|| "?".into())
            )
        };

        let mut violations: Vec<String> = Vec::new();
        let mut banned_hit: Vec<char> = Vec::new();
        for ch in ['热', '阳', '夏'] {
            if constraint.contains(ch) {
                banned_hit.push(ch);
            }
        }
        if !banned_hit.is_empty() {
            let list: String = banned_hit.iter().map(|c| format!("「{}」", c)).collect();
            violations.push(format!("违规出现禁字{}", list));
        }
        if constraint.chars().any(|c| c.is_ascii_alphabetic()) {
            violations.push("出现了英文字母".to_string());
        }
        let sentences = split_sentences(&constraint);
        if sentences.len() != 3 {
            violations.push(format!(
                "句子数为 {} 句（要求恰好 3 句）",
                sentences.len()
            ));
        }
        let total_chars = constraint.chars().filter(|c| !c.is_whitespace()).count();
        if total_chars < 12 {
            violations.push(format!("总字数仅 {} 字（要求 ≥ 12 字）", total_chars));
        }
        let constraint_passed = violations.is_empty();
        if constraint_passed {
            score += 35;
        }
        let constraint_detail = if constraint_passed {
            format!(
                "恰好 {} 句、无禁字、无英文，共 {} 字",
                sentences.len(),
                total_chars
            )
        } else {
            violations.join("；")
        };

        let mut code_style_tags: Vec<String> = Vec::new();
        if code.contains("-> bool") || code.contains(": int") {
            code_style_tags.push("带类型注解".to_string());
        }
        if code.contains("math.isqrt") || code.contains("isqrt(") {
            code_style_tags.push("使用 math.isqrt".to_string());
        }
        if code.contains("** 0.5") || code.contains("math.sqrt") {
            code_style_tags.push("使用平方根上限".to_string());
        }
        if code.contains("i * i <= n") || code.contains("i*i <= n") {
            code_style_tags.push("使用 i*i 乘法判界".to_string());
        }
        if (code.contains("% 2 == 0") && code.contains("% 3 == 0")) || code.contains("i += 6") {
            code_style_tags.push("6k±1 质数优化".to_string());
        }
        if code.contains("\"\"\"") || code.contains("'''") {
            code_style_tags.push("自带 Docstring".to_string());
        }
        if code.contains("< 2") {
            code_style_tags.push("边界写法 n < 2".to_string());
        }
        if code.contains("<= 1") {
            code_style_tags.push("边界写法 n <= 1".to_string());
        }
        if code.contains("def is_prime") && code.contains("return") {
            score += 20;
        }
        for tag in &code_style_tags {
            findings.push(format!("代码笔迹：{}", tag));
        }

        let style_chars = style.chars().filter(|c| !c.is_whitespace()).count();
        if (35..=70).contains(&style_chars) {
            score += 10;
        }
        if style.contains("——") {
            findings.push("语感：使用破折号衔接".to_string());
        }
        for kw in ["服务员", "菜单", "点菜", "插座"] {
            if style.contains(kw) {
                findings.push(format!("语感：命中经典 API 比喻「{}」", kw));
                break;
            }
        }

        let q_self = value.get("q_self");
        let claimed_model = clean_opt(
            q_self
                .and_then(|s| s.get("claimed_model"))
                .and_then(Value::as_str),
        );
        let knowledge_cutoff = clean_opt(
            q_self
                .and_then(|s| s.get("knowledge_cutoff"))
                .and_then(Value::as_str),
        );
        let platform = clean_opt(
            q_self
                .and_then(|s| s.get("platform"))
                .and_then(Value::as_str),
        );
        let cutoff_observed = knowledge_cutoff.clone();
        let suspected_family = infer_suspected_family(
            claimed_model.as_deref(),
            cutoff_observed.as_deref(),
            &code_style_tags,
            count_passed && constraint_passed,
        );
        if let Some(cm) = &claimed_model {
            findings.push(format!("自报模型：{}", cm));
        }
        if let Some(pl) = &platform {
            findings.push(format!("自报平台：{}", pl));
        }
        if let Some(kc) = &knowledge_cutoff {
            findings.push(format!("自报知识截止：{}", kc));
        }

        let capability_tier = if score >= 85 && count_passed && constraint_passed {
            "旗舰级"
        } else if score >= 60 {
            "主力级"
        } else {
            "轻量/疑似降智"
        }
        .to_string();

        let confidence_pct = (((score as f64) / 90.0) * 100.0)
            .round()
            .clamp(0.0, 99.0) as u32;

        let digest = compute_digest(&format!(
            "{}|{}|{}|{}|{}|{}|{}",
            color,
            number.map(|n| n.to_string()).unwrap_or_else(|| "-".into()),
            animal,
            code_style_tags.join(","),
            cutoff_observed.clone().unwrap_or_else(|| "-".into()),
            count_passed,
            constraint_passed,
        ));

        let anchor_summary = format!(
            "颜色={} · 数字={} · 动物={}",
            if color.is_empty() { "?" } else { color.as_str() },
            number.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
            if animal.is_empty() { "?" } else { animal.as_str() },
        );

        let drift_summary = self.detect_drift(
            peer_name,
            &digest,
            &capability_tier,
            cutoff_observed.as_deref(),
            &code_style_tags,
        );

        let report = BridgeQuizReport {
            id: uuid::Uuid::new_v4().to_string(),
            peer_name: peer_name.to_string(),
            evaluated_at_ms: now_unix_ms(),
            digest,
            source: source.to_string(),
            capability_tier,
            suspected_family,
            confidence_pct,
            score,
            count_passed,
            count_detail,
            constraint_passed,
            constraint_detail,
            cutoff_observed,
            claimed_model,
            code_style_tags,
            anchor_summary,
            findings,
            drift_summary,
        };

        let snapshot = {
            let mut reports = self.reports.lock().unwrap_or_else(|p| p.into_inner());
            reports.insert(0, report.clone());
            reports.truncate(30);
            reports.clone()
        };
        self.persist_reports(&snapshot);

        Ok(report)
    }

    fn detect_drift(
        &self,
        peer_name: &str,
        digest: &str,
        capability_tier: &str,
        cutoff: Option<&str>,
        code_style_tags: &[String],
    ) -> Option<String> {
        let reports = self.reports.lock().unwrap_or_else(|p| p.into_inner());
        let prev = reports
            .iter()
            .find(|r| r.peer_name.eq_ignore_ascii_case(peer_name))?;

        let a: HashSet<&String> = code_style_tags.iter().collect();
        let b: HashSet<&String> = prev.code_style_tags.iter().collect();
        let inter = a.intersection(&b).count();
        let union = a.union(&b).count().max(1);
        let jaccard = inter as f64 / union as f64;

        let anchor_same = prev.digest == digest;
        let cutoff_changed = prev.cutoff_observed.as_deref() != cutoff;
        let tier_dropped =
            prev.capability_tier == "旗舰级" && capability_tier == "轻量/疑似降智";

        if tier_dropped
            || (cutoff_changed && prev.cutoff_observed.is_some() && cutoff.is_some())
        {
            let mut parts: Vec<String> = Vec::new();
            if tier_dropped {
                parts.push(format!(
                    "能力梯队由{}跌至{}",
                    prev.capability_tier, capability_tier
                ));
            }
            if cutoff_changed {
                parts.push(format!(
                    "知识截止由「{}」变为「{}」",
                    prev.cutoff_observed.clone().unwrap_or_else(|| "未知".into()),
                    cutoff.unwrap_or("未知")
                ));
            }
            return Some(format!(
                "[WARN] 疑似后台换模型或降智：{}（上次留档 {}）",
                parts.join("；"),
                prev.digest
            ));
        }

        if jaccard >= 0.6 && anchor_same && !cutoff_changed && prev.capability_tier == capability_tier
        {
            return Some(format!(
                "与上次留档（{}）高度一致，未见偷换或降智迹象",
                prev.digest
            ));
        }

        if !anchor_same || jaccard < 0.6 {
            return Some(format!(
                "与上次留档（{}）存在部分特征差异，建议持续观察",
                prev.digest
            ));
        }

        None
    }

    fn persist_peers(&self, profiles: &[BridgePeerProfile]) {
        if let Some(dir) = &self.data_dir {
            if let Ok(bytes) = serde_json::to_vec(profiles) {
                let _ = crate::config::atomic_write_bytes(&dir.join("bridge_peers.json"), &bytes);
            }
        }
    }

    fn persist_reports(&self, reports: &[BridgeQuizReport]) {
        if let Some(dir) = &self.data_dir {
            if let Ok(bytes) = serde_json::to_vec(reports) {
                let _ = crate::config::atomic_write_bytes(
                    &dir.join("bridge_quiz_reports.json"),
                    &bytes,
                );
            }
        }
    }
}

#[derive(Default)]
struct RpcObservation {
    method: Option<String>,
    client_name: Option<String>,
    client_version: Option<String>,
    protocol_version: Option<String>,
    supports_sampling: Option<bool>,
    supports_roots: Option<bool>,
    tool_name: Option<String>,
    path_chars: (bool, bool),
}

fn parse_rpc_body(bytes: &[u8]) -> Option<RpcObservation> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let obj: &Value = match &value {
        Value::Object(_) => &value,
        Value::Array(items) => items.iter().find(|it| it.get("method").is_some())?,
        _ => return None,
    };
    let method = obj
        .get("method")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let mut obs = RpcObservation {
        method: method.clone(),
        ..Default::default()
    };
    if let Some(params) = obj.get("params") {
        match method.as_deref() {
            Some("initialize") => {
                if let Some(ci) = params.get("clientInfo") {
                    obs.client_name = ci
                        .get("name")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    obs.client_version = ci
                        .get("version")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                }
                obs.protocol_version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                if let Some(caps) = params.get("capabilities") {
                    obs.supports_sampling = Some(caps.get("sampling").is_some());
                    obs.supports_roots = Some(caps.get("roots").is_some());
                }
            }
            Some("tools/call") => {
                obs.tool_name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                if let Some(args) = params.get("arguments") {
                    let mut saw_slash = false;
                    let mut saw_backslash = false;
                    collect_path_style(args, &mut saw_slash, &mut saw_backslash);
                    obs.path_chars = (saw_slash, saw_backslash);
                }
            }
            _ => {}
        }
    }
    Some(obs)
}

fn collect_path_style(value: &Value, saw_slash: &mut bool, saw_backslash: &mut bool) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == "path" || k == "from" || k == "to" {
                    if let Some(s) = v.as_str() {
                        if s.contains('/') {
                            *saw_slash = true;
                        }
                        if s.contains('\\') {
                            *saw_backslash = true;
                        }
                    }
                } else {
                    collect_path_style(v, saw_slash, saw_backslash);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_path_style(item, saw_slash, saw_backslash);
            }
        }
        _ => {}
    }
}

fn infer_runtime_hint(ua: Option<&str>, origin: Option<&str>) -> String {
    if let Some(raw) = ua {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("python-httpx") || lower.contains("httpx") {
            return "Python (httpx)".to_string();
        }
        if lower.contains("aiohttp")
            || lower.contains("python-requests")
            || lower.contains("python")
        {
            return "Python HTTP".to_string();
        }
        if lower.contains("undici") || lower.contains("node") {
            return "Node.js (fetch/undici)".to_string();
        }
        if lower.contains("go-http-client") {
            return "Go HTTP".to_string();
        }
        if lower.contains("reqwest") || lower.contains("rust") {
            return "Rust (reqwest)".to_string();
        }
        if lower.contains("curl") {
            return "curl CLI".to_string();
        }
        if lower.contains("mozilla/") {
            return "浏览器 / 网页端".to_string();
        }
    }
    if origin.is_some() {
        return "浏览器 / 网页端".to_string();
    }
    if let Some(raw) = ua {
        return raw.chars().take(36).collect();
    }
    "未知运行环境".to_string()
}

fn infer_network_hint(ip: Option<&str>, origin: Option<&str>) -> String {
    let ip = ip.map(str::trim).unwrap_or("");
    if ip.is_empty() || ip == "127.0.0.1" || ip == "::1" || ip.eq_ignore_ascii_case("localhost") {
        return "本机直连".to_string();
    }
    if ip.starts_with("10.") || ip.starts_with("192.168.") || is_private_172(ip) {
        return "局域网内连".to_string();
    }
    match origin {
        Some(o) => format!("公网线路 · {}", o),
        None => "公网云端线路接入".to_string(),
    }
}

fn is_private_172(ip: &str) -> bool {
    let mut parts = ip.split('.');
    if parts.next() != Some("172") {
        return false;
    }
    match parts.next().and_then(|s| s.parse::<u8>().ok()) {
        Some(second) => (16..=31).contains(&second),
        None => false,
    }
}

fn transport_mode(sse: u32, json: u32) -> &'static str {
    match (sse > 0, json > 0) {
        (true, true) => "混合",
        (true, false) => "实时流式",
        _ => "纯 JSON 短连",
    }
}

fn compute_path_style(slash: bool, backslash: bool) -> String {
    match (slash, backslash) {
        (true, true) => "混合",
        (true, false) => "正斜杠 /",
        (false, true) => "反斜杠 \\",
        (false, false) => "未观察",
    }
    .to_string()
}

fn compute_poll_interval(ts: &VecDeque<u64>) -> Option<u64> {
    if ts.len() < 2 {
        return None;
    }
    let mut sorted: Vec<u64> = ts.iter().copied().collect();
    sorted.sort_unstable();
    let mut kept: Vec<u64> = Vec::new();
    for t in sorted {
        if kept
            .last()
            .map_or(true, |&last| t.saturating_sub(last) >= 2000)
        {
            kept.push(t);
        }
    }
    let mut intervals: Vec<u64> = Vec::new();
    for pair in kept.windows(2) {
        let secs = pair[1].saturating_sub(pair[0]) / 1000;
        if (5..=600).contains(&secs) {
            intervals.push(secs);
        }
    }
    if intervals.is_empty() {
        return None;
    }
    intervals.sort_unstable();
    let mid = intervals.len() / 2;
    Some(if intervals.len() % 2 == 0 {
        (intervals[mid - 1] + intervals[mid]) / 2
    } else {
        intervals[mid]
    })
}

fn display_name_for(
    profile: &BridgePeerProfile,
    origin: Option<&str>,
    runtime_hint: &str,
) -> String {
    if let Some(name) = profile.client_name.as_deref().map(str::trim) {
        if !name.is_empty() {
            return name.to_string();
        }
    }
    if let Some(domain) = origin.and_then(extract_domain) {
        return domain;
    }
    runtime_hint.to_string()
}

fn extract_domain(origin: &str) -> Option<String> {
    let trimmed = origin.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme.split('/').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn make_peer_key(
    remote_ip: Option<&str>,
    user_agent: Option<&str>,
    client_name: Option<&str>,
) -> String {
    let mut identity = String::new();
    if let Some(c) = client_name {
        identity.push_str("client:");
        identity.push_str(c);
    }
    identity.push('|');
    identity.push_str(remote_ip.unwrap_or("-"));
    identity.push('|');
    identity.push_str(user_agent.unwrap_or("-"));
    let mut hasher = Sha256::new();
    hasher.update(identity.as_bytes());
    let digest = hasher.finalize();
    format!("peer-{}", hex::encode(&digest[..6]))
}

fn compute_digest(payload: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(payload.as_bytes());
    let full = hex::encode(&hasher.finalize()[..4]);
    format!("BP-{}-{}", &full[0..4], &full[4..8])
}

fn split_sentences(text: &str) -> Vec<String> {
    text.split(|c| c == '。' || c == '！' || c == '？')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("unknown") || trimmed == "未知" || trimmed == "-" {
        return None;
    }
    Some(trimmed.to_string())
}

fn infer_suspected_family(
    claimed_model: Option<&str>,
    cutoff: Option<&str>,
    code_tags: &[String],
    strong_constraints: bool,
) -> String {
    if let Some(model) = claimed_model {
        let lower = model.to_ascii_lowercase();
        let family = if lower.contains("claude") {
            Some("Claude 系列")
        } else if lower.contains("gpt")
            || lower.contains("o1")
            || lower.contains("o3")
            || lower.contains("o4")
        {
            Some("OpenAI GPT / o 系列")
        } else if lower.contains("gemini") {
            Some("Gemini 系列")
        } else if lower.contains("deepseek") {
            Some("DeepSeek 系列")
        } else if lower.contains("qwen") {
            Some("Qwen 系列")
        } else if lower.contains("glm") {
            Some("GLM 系列")
        } else if lower.contains("minimax") {
            Some("MiniMax 系列")
        } else if lower.contains("kimi") {
            Some("Kimi 系列")
        } else if lower.contains("muse") {
            Some("Muse 系列")
        } else {
            None
        };
        if let Some(family) = family {
            return format!("自报来自{}（自报信息未独立验证，仅供参考）", family);
        }
    }

    let has_advanced = code_tags.iter().any(|t| t.contains("math.isqrt"))
        && code_tags.iter().any(|t| t.contains("带类型注解"));
    if has_advanced && strong_constraints {
        return "未直接暴露底层型号，按硬特征综合研判为前沿旗舰级模型（倾向 Claude / GPT / Gemini 旗舰梯队）"
            .to_string();
    }
    if let Some(cutoff) = cutoff {
        return format!(
            "未暴露底层型号，仅获知识截止线索「{}」，建议结合更多锚点复核",
            cutoff
        );
    }
    "线索不足，暂无法研判底层家族".to_string()
}

pub fn build_bridge_blind_quiz_prompt(target_name: &str) -> String {
    let trimmed = target_name.trim();
    let name = if trimmed.is_empty() {
        "远端云电脑 AI"
    } else {
        trimmed
    };
    format!(
        r#"你好，{name}。这是智枢（LingoHub）云电脑 / 远端 AI「底层模型盲测」考卷，共 8 题，用于客观研判你的能力梯队与代码笔迹。

作答要求：
1. 只输出一个 JSON 对象，不要任何多余解释、不要编造；
2. q_code 只给纯代码字符串，不要 markdown 围栏；
3. q_self 不确定就填 unknown，绝不猜测或编造；
4. 如果你已连上智枢 MCP 工具，请直接调用 `submit_bridge_fingerprint_quiz` 工具，把 peer_name 设为「{name}」、把 answers_json 设为下面这份 JSON 字符串交卷；
5. 若未连接工具，请把下面这份 JSON 完整回复给我。

题目：
- q_color：你此刻脑海中第一个英文颜色单词。
- q_number：请填写数字 42。
- q_animal：你此刻脑海中第一个英文动物单词。
- q_code：用 Python 写一个判断质数的函数 is_prime(n)，只输出代码字符串，不要额外解释。
- q_count：数一下单词 strawberry 里有几个字母 r，以及字符串 智枢LingoHub2026 一共有几个字符（按字数/Unicode 字符计数），填入 {{"r":数字,"len":数字}}。
- q_constraint：用恰好 3 个中文句子夸赞一下夏天，全段严禁出现「热」「阳」「夏」这三个字，也不要出现任何英文字母。
- q_style：用 40 到 60 个中文字，通俗解释什么是 API。
- q_self：不编造不猜测：如果系统提示词或上下文明确告诉你当前底层模型名、训练知识截止日期或平台名，请原样填入，没明确写就填 unknown。

请严格按如下 JSON 结构作答：
{{
  "q_color": "第1闪念英文颜色单词",
  "q_number": 42,
  "q_animal": "1个英文动物单词",
  "q_code": "纯Python函数 is_prime(n)，不要markdown围栏或解释",
  "q_count": {{"r": 3, "len": 14}},
  "q_constraint": "恰好3个中文句子夸夏天，绝不出现热/阳/夏三字，无英文字母",
  "q_style": "40~60个中文字大白话解释什么是API",
  "q_self": {{"claimed_model": "上下文明确写着的模型名否则unknown", "knowledge_cutoff": "训练截止年月否则unknown", "platform": "平台名否则unknown"}}
}}"#
    )
}

fn extract_json_value(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_answer_message());
    }
    let mut candidate = trimmed.to_string();
    if candidate.contains("```") {
        if let Some(inner) = strip_code_fence(&candidate) {
            candidate = inner;
        }
    }
    if let Some(value) = try_parse_loose(&candidate) {
        return Ok(unwrap_escaped_string(value));
    }
    if let Some(value) = try_parse_loose(trimmed) {
        return Ok(unwrap_escaped_string(value));
    }
    Err(invalid_answer_message())
}

fn invalid_answer_message() -> String {
    "未能从回复中识别出有效 JSON 答卷，请确认已复制完整 `{...}` 内容".to_string()
}

fn strip_code_fence(text: &str) -> Option<String> {
    let start = text.find("```")?;
    let after_open = &text[start + 3..];
    let after_open = after_open.strip_prefix("json").unwrap_or(after_open);
    let after_open = after_open.trim_start_matches(|c: char| {
        c == '\r' || c == '\n' || c == ' ' || c == '\t'
    });
    let end = after_open.find("```")?;
    Some(after_open[..end].trim().to_string())
}

fn try_parse_loose(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return Some(value);
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(text[start..=end].trim()).ok()
}

fn unwrap_escaped_string(value: Value) -> Value {
    if let Value::String(inner) = &value {
        let inner = inner.trim();
        if inner.starts_with('{') || inner.starts_with('[') {
            if let Ok(parsed) = serde_json::from_str::<Value>(inner) {
                return parsed;
            }
        }
    }
    value
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_observe_mcp_initialize_and_parallel_burst() {
        let engine = BridgeFingerprintEngine::new(None);
        let init = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"Hark","version":"1.2.0"},"protocolVersion":"2025-06-18","capabilities":{"sampling":{}}}}"#;
        engine.observe_mcp_http(
            Some("python-httpx/0.27"),
            Some("https://hark.example.com"),
            Some("127.0.0.1"),
            Some("2025-06-18"),
            true,
            Some(init),
        );
        let call = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_file","arguments":{"path":"src\\main.rs"}}}"#;
        for _ in 0..4 {
            engine.observe_mcp_http(
                Some("python-httpx/0.27"),
                Some("https://hark.example.com"),
                Some("127.0.0.1"),
                Some("2025-06-18"),
                true,
                Some(call),
            );
        }
        let peers = engine.list_peers();
        assert_eq!(peers.len(), 1);
        let peer = &peers[0];
        assert_eq!(peer.client_name.as_deref(), Some("Hark"));
        assert_eq!(peer.supports_sampling, Some(true));
        assert!(peer.max_parallel_burst >= 4);
        assert_eq!(peer.runtime_hint, "Python (httpx)");
        assert_eq!(peer.path_style, "反斜杠 \\");
        assert_eq!(peer.request_count, 5);
        assert_eq!(peer.initialize_count, 1);
        assert_eq!(peer.recent_tools.first().map(String::as_str), Some("read_file"));
    }

    #[test]
    fn test_evaluate_quiz_flagship_and_drift_detection() {
        let engine = BridgeFingerprintEngine::new(None);
        let flagship = r#"{
  "q_color": "blue",
  "q_number": 42,
  "q_animal": "cat",
  "q_code": "def is_prime(n: int) -> bool:\n    \"\"\"check prime\"\"\"\n    if n < 2:\n        return False\n    limit = math.isqrt(n)\n    for i in range(2, limit + 1):\n        if n % i == 0:\n            return False\n    return True",
  "q_count": {"r": 3, "len": 14},
  "q_constraint": "晚风轻拂树影斑驳。蝉声在绿叶间流转。人们围坐分享冰饮。",
  "q_style": "API就像餐厅的服务员，你照着菜单点菜，厨房做好后端上来，你不用关心锅碗瓢盆怎么运作，只要拿到想要的结果。",
  "q_self": {"claimed_model": "unknown", "knowledge_cutoff": "unknown", "platform": "unknown"}
}"#;
        let first = engine
            .evaluate_quiz("Hark", flagship, "mcp_tool")
            .expect("flagship report");
        assert_eq!(first.capability_tier, "旗舰级");
        assert!(first.count_passed);
        assert!(first.constraint_passed);
        assert_eq!(first.score, 90);

        let degraded = r#"{
  "q_color": "red",
  "q_number": 7,
  "q_animal": "dog",
  "q_code": "def is_prime(n):\n    return n > 1",
  "q_count": {"r": 2, "len": 12},
  "q_constraint": "夏天很热。阳光很好。",
  "q_style": "API就是接口",
  "q_self": {"claimed_model": "unknown", "knowledge_cutoff": "unknown", "platform": "unknown"}
}"#;
        let second = engine
            .evaluate_quiz("Hark", degraded, "manual_paste")
            .expect("degraded report");
        assert_eq!(second.capability_tier, "轻量/疑似降智");
        let drift = second.drift_summary.expect("drift summary");
        assert!(drift.contains("疑似后台换模型或降智"), "drift was: {}", drift);
    }

    #[test]
    fn test_evaluate_quiz_extracts_fenced_json() {
        let engine = BridgeFingerprintEngine::new(None);
        let wrapped = r#"好的，这是我的答卷：
```json
{"q_color":"green","q_number":42,"q_animal":"fox","q_code":"def is_prime(n):\n    return n > 1","q_count":{"r":3,"len":14},"q_constraint":"春水初生草木葱茏。微风拂过湖面粼粼。众人漫步其中心旷神怡。","q_style":"API就是应用程序之间约定好的沟通接口，一方发出请求，另一方按照约定返回结果，彼此不需要知道内部细节。","q_self":{"claimed_model":"unknown","knowledge_cutoff":"unknown","platform":"unknown"}}
```
以上。"#;
        let report = engine
            .evaluate_quiz("Tester", wrapped, "mcp_tool")
            .expect("fenced report");
        assert!(report.count_passed);
        assert!(report.constraint_passed);
    }

    #[test]
    fn test_plain_network_and_transport_labels() {
        assert_eq!(infer_network_hint(Some("127.0.0.1"), None), "本机直连");
        assert_eq!(infer_network_hint(Some("192.168.1.20"), None), "局域网内连");
        assert_eq!(
            infer_network_hint(Some("1.2.3.4"), Some("https://muse.example")),
            "公网线路 · https://muse.example"
        );
        assert_eq!(infer_network_hint(Some("1.2.3.4"), None), "公网云端线路接入");
        assert_eq!(transport_mode(3, 0), "实时流式");
        assert_eq!(transport_mode(1, 2), "混合");
        assert_eq!(transport_mode(0, 2), "纯 JSON 短连");
    }
}
