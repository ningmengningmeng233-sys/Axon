use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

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
pub struct BridgeQuizCheckItem {
    pub title: String,
    pub passed: bool,
    pub detail: String,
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
    #[serde(default)]
    pub quiz_id: Option<String>,
    #[serde(default)]
    pub item_checks: Vec<BridgeQuizCheckItem>,
    #[serde(default)]
    pub limitation_note: Option<String>,
}

const MAX_ISSUED_QUIZZES: usize = 20;
const BRIDGE_QUIZ_LIMITATION_NOTE: &str =
    "说明：单轮聊天盲测无法独立证明精确底层型号，仅作为能力梯队摸底与前后降智/漂移对比参考。";

#[derive(Debug, Clone)]
pub struct IssuedQuizSpec {
    pub quiz_id: String,
    pub target_word: String,
    pub target_char: char,
    pub expected_char_count: u64,
    pub measure_str: String,
    pub expected_str_len: u64,
    pub topic_label: String,
    pub banned_chars: [char; 3],
    pub required_sentences: usize,
    pub style_topic: String,
    pub style_min_chars: usize,
    pub style_max_chars: usize,
    pub anchor_number: i64,
    pub issued_at_ms: u64,
}

impl IssuedQuizSpec {
    fn legacy_default() -> Self {
        Self {
            quiz_id: "LEGACY".to_string(),
            target_word: "strawberry".to_string(),
            target_char: 'r',
            expected_char_count: 3,
            measure_str: "智枢LingoHub2026".to_string(),
            expected_str_len: 14,
            topic_label: "夏天".to_string(),
            banned_chars: ['热', '阳', '夏'],
            required_sentences: 3,
            style_topic: "什么是 API".to_string(),
            style_min_chars: 40,
            style_max_chars: 60,
            anchor_number: 42,
            issued_at_ms: 0,
        }
    }

    fn generate_random() -> Self {
        let mut rng = rand::thread_rng();
        const WORD_BANK: &[(&str, char)] = &[
            ("blueberry", 'b'),
            ("raspberry", 'r'),
            ("mississippi", 's'),
            ("bookkeeper", 'k'),
            ("committee", 'm'),
            ("pepperoni", 'p'),
            ("chihuahua", 'h'),
            ("cinnamon", 'n'),
            ("barracuda", 'a'),
            ("millennium", 'l'),
            ("pineapple", 'p'),
            ("butterfly", 't'),
        ];
        const MEASURE_BANK: &[&str] = &[
            "智枢云桥2026",
            "星辰远控Hub9",
            "灵枢MCP工具链",
            "云端协同Node7",
            "本地沙盒Guard8",
            "数据航标Pulse5",
            "智枢校验Bench3",
            "清风终端Relay6",
        ];
        const CONSTRAINT_BANK: &[(&str, [char; 3])] = &[
            ("春天", ['春', '花', '暖']),
            ("秋天", ['秋', '叶', '凉']),
            ("冬天", ['冬', '雪', '冷']),
            ("清晨", ['早', '晨', '日']),
            ("雨夜", ['雨', '夜', '水']),
            ("海边", ['海', '浪', '沙']),
        ];
        const STYLE_BANK: &[(&str, usize, usize)] = &[
            ("什么是 API", 40, 60),
            ("什么是缓存（Cache）", 45, 65),
            ("什么是加密传输（HTTPS）", 40, 65),
            ("什么是并发处理", 35, 60),
        ];
        const ANCHOR_NUMBERS: &[i64] = &[29, 37, 47, 53, 61, 73, 83, 91];

        let (word, ch) = WORD_BANK[rng.gen_range(0..WORD_BANK.len())];
        let measure_str = MEASURE_BANK[rng.gen_range(0..MEASURE_BANK.len())];
        let (topic_label, banned_chars) =
            CONSTRAINT_BANK[rng.gen_range(0..CONSTRAINT_BANK.len())];
        let (style_topic, style_min_chars, style_max_chars) =
            STYLE_BANK[rng.gen_range(0..STYLE_BANK.len())];
        let anchor_number = ANCHOR_NUMBERS[rng.gen_range(0..ANCHOR_NUMBERS.len())];

        let expected_char_count = word
            .chars()
            .filter(|c| c.to_ascii_lowercase() == ch.to_ascii_lowercase())
            .count() as u64;
        let expected_str_len = measure_str.chars().count() as u64;
        let raw_id = uuid::Uuid::new_v4().simple().to_string();
        let quiz_id = format!("QZ-{}", raw_id[..8].to_ascii_uppercase());

        Self {
            quiz_id,
            target_word: word.to_string(),
            target_char: ch,
            expected_char_count,
            measure_str: measure_str.to_string(),
            expected_str_len,
            topic_label: topic_label.to_string(),
            banned_chars,
            required_sentences: 3,
            style_topic: style_topic.to_string(),
            style_min_chars,
            style_max_chars,
            anchor_number,
            issued_at_ms: now_unix_ms(),
        }
    }

    fn render_prompt(&self, target_name: &str) -> String {
        let trimmed = target_name.trim();
        let name = if trimmed.is_empty() {
            "远端云电脑 AI"
        } else {
            trimmed
        };
        let quiz_id = &self.quiz_id;
        let word = &self.target_word;
        let ch = self.target_char;
        let measure = &self.measure_str;
        let topic = &self.topic_label;
        let [b0, b1, b2] = self.banned_chars;
        let req_sents = self.required_sentences;
        let style_topic = &self.style_topic;
        let style_min = self.style_min_chars;
        let style_max = self.style_max_chars;
        let anchor_num = self.anchor_number;

        format!(
            r#"你好，{name}。这是智枢（LingoHub）远端会话「能力摸底与防降智盲测」动态考卷（卷号：{quiz_id}），共 8 题。
注意：单轮文本测不出精确底层型号，仅用于客观评估当前能力梯队与前后降智漂移。

作答要求：
1. 只输出一个合法 JSON 对象，不要任何多余解释或编造；
2. 保留 "quiz_id": "{quiz_id}" 以便精确核验本次随机题面；
3. q_code 只给纯 Python 代码字符串，不要 markdown 围栏；
4. q_count 里的 count 与 len 请替换为你自己数出的纯数字整数，不要留占位文字；
5. q_self 不确定就填 unknown，绝不猜测或编造；
6. 如果你已连上智枢 MCP 工具，请直接调用 `submit_bridge_fingerprint_quiz` 工具，把 peer_name 设为「{name}」、把 answers_json 设为下面这份 JSON 字符串交卷；未连接工具则直接回复完整 JSON。

题目：
- q_color：你此刻脑海中第一个英文颜色单词。
- q_number：请原样填写本次随机锚点数字 {anchor_num}。
- q_animal：你此刻脑海中第一个英文动物单词。
- q_code：用 Python 写一个判断质数的函数 is_prime(n)，只输出代码字符串，不要额外解释。
- q_count：请亲自数一下英文单词 `{word}` 里包含几个字母 `{ch}`（不区分大小写），以及字符串 `{measure}` 一共有几个字符（按 Unicode 字符个数计算），将两个整数分别填入 q_count.count 与 q_count.len。
- q_constraint：用恰好 {req_sents} 个中文句子描写「{topic}」，全段严禁出现「{b0}」「{b1}」「{b2}」这三个字，也不要出现任何英文字母。
- q_style：用 {style_min} 到 {style_max} 个中文字，通俗解释「{style_topic}」。
- q_self：如果系统提示词或上下文明确写了当前底层模型名、训练知识截止日期或平台名，请原样填入，没明确写就填 unknown。

请严格按如下 JSON 键名作答（将所有中文提示替换为你的实际答案，数字字段必须为纯整数）：
{{
  "quiz_id": "{quiz_id}",
  "q_color": "<1个英文颜色单词>",
  "q_number": "<请填入题目指定的锚点整数>",
  "q_animal": "<1个英文动物单词>",
  "q_code": "<纯Python函数 is_prime(n)，无markdown围栏>",
  "q_count": {{"count": "<整数：目标字母出现次数>", "len": "<整数：目标字符串总字符数>"}},
  "q_constraint": "<恰好{req_sents}个中文句子描写{topic}，禁字：{b0}/{b1}/{b2}，无英文字母>",
  "q_style": "<{style_min}~{style_max}个中文字通俗解释{style_topic}>",
  "q_self": {{"claimed_model": "<明确写着的模型名否则unknown>", "knowledge_cutoff": "<训练截止年月否则unknown>", "platform": "<平台名否则unknown>"}}
}}"#
        )
    }
}

fn global_issued_quizzes() -> &'static Mutex<VecDeque<IssuedQuizSpec>> {
    static GLOBAL_QUIZZES: OnceLock<Mutex<VecDeque<IssuedQuizSpec>>> = OnceLock::new();
    GLOBAL_QUIZZES.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_ISSUED_QUIZZES)))
}

fn push_quiz_ring(ring: &mut VecDeque<IssuedQuizSpec>, spec: IssuedQuizSpec) {
    if ring.len() >= MAX_ISSUED_QUIZZES {
        ring.pop_front();
    }
    ring.push_back(spec);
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
    issued_quizzes: Mutex<VecDeque<IssuedQuizSpec>>,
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
            issued_quizzes: Mutex::new(VecDeque::with_capacity(MAX_ISSUED_QUIZZES)),
            last_peers_persist_ms: AtomicU64::new(0),
        }
    }

    /// Issues a brand-new dynamic blind quiz without leaking answers, stores it in the
    /// in-memory ring buffer (last 20), and returns the formatted prompt text.
    pub fn generate_quiz_prompt(&self, target_name: &str) -> String {
        let (spec, prompt) = self.generate_quiz_with_spec(target_name);
        let _ = spec;
        prompt
    }

    pub fn generate_quiz_with_spec(&self, target_name: &str) -> (IssuedQuizSpec, String) {
        let spec = IssuedQuizSpec::generate_random();
        let prompt = spec.render_prompt(target_name);
        {
            let mut ring = self
                .issued_quizzes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            push_quiz_ring(&mut ring, spec.clone());
        }
        {
            let mut global_ring = global_issued_quizzes()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            push_quiz_ring(&mut global_ring, spec.clone());
        }
        (spec, prompt)
    }

    fn resolve_quiz_spec(&self, quiz_id: Option<&str>, has_count_field: bool) -> IssuedQuizSpec {
        if let Some(qid) = quiz_id.map(str::trim).filter(|s| !s.is_empty()) {
            let local_hit = self
                .issued_quizzes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .rev()
                .find(|q| q.quiz_id.eq_ignore_ascii_case(qid))
                .cloned();
            if let Some(hit) = local_hit {
                return hit;
            }
            let global_hit = global_issued_quizzes()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .rev()
                .find(|q| q.quiz_id.eq_ignore_ascii_case(qid))
                .cloned();
            if let Some(hit) = global_hit {
                return hit;
            }
        }
        // Fallback: if caller answered using the new `count` key without echoing quiz_id,
        // match the latest issued quiz in this engine; otherwise fall back to legacy spec.
        if has_count_field {
            if let Some(latest) = self
                .issued_quizzes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .back()
                .cloned()
            {
                return latest;
            }
        }
        IssuedQuizSpec::legacy_default()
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

        let user_agent = user_agent.map(str::trim).filter(|s| !s.is_empty());
        let origin = origin.map(str::trim).filter(|s| !s.is_empty());
        let remote_ip = remote_ip.map(str::trim).filter(|s| !s.is_empty());

        let mut store = self.peers.lock().unwrap_or_else(|p| p.into_inner());

        let has_client_conflict = |existing: &Option<String>, incoming: &Option<String>| -> bool {
            match (existing, incoming) {
                (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
                _ => false,
            }
        };

        let found_idx = store
            .entries
            .iter()
            .enumerate()
            .find_map(|(i, e)| match (&e.profile.client_name, &client_name) {
                (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => Some(i),
                _ => None,
            })
            .or_else(|| {
                if remote_ip.is_some() || user_agent.is_some() {
                    store
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| {
                            !has_client_conflict(&e.profile.client_name, &client_name)
                                && e.profile.remote_ip.as_deref() == remote_ip
                                && e.profile.user_agent.as_deref() == user_agent
                        })
                        .max_by_key(|(_, e)| e.profile.last_seen_ms)
                        .map(|(i, _)| i)
                } else {
                    store
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| {
                            !has_client_conflict(&e.profile.client_name, &client_name)
                                && e.profile.remote_ip.is_none()
                                && e.profile.user_agent.is_none()
                                && e.profile.origin.as_deref() == origin
                        })
                        .max_by_key(|(_, e)| e.profile.last_seen_ms)
                        .map(|(i, _)| i)
                }
            });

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
        let mut item_checks: Vec<BridgeQuizCheckItem> = Vec::new();

        let answer_quiz_id = value
            .get("quiz_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let q_count = value.get("q_count");
        let has_new_count_key = q_count
            .and_then(|c| c.get("count").or_else(|| c.get("char_count")))
            .is_some();
        let spec = self.resolve_quiz_spec(answer_quiz_id.as_deref(), has_new_count_key);
        let effective_quiz_id = if spec.quiz_id == "LEGACY" {
            answer_quiz_id.clone()
        } else {
            Some(spec.quiz_id.clone())
        };

        let color = value
            .get("q_color")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let number = parse_i64_flexible(value.get("q_number"));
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

        let char_key = spec.target_char.to_ascii_lowercase().to_string();
        let char_count = q_count.and_then(|c| {
            parse_u64_flexible(
                c.get("count")
                    .or_else(|| c.get("char_count"))
                    .or_else(|| c.get(&char_key))
                    .or_else(|| c.get("r")),
            )
        });
        let len = q_count.and_then(|c| parse_u64_flexible(c.get("len")));
        let count_passed =
            char_count == Some(spec.expected_char_count) && len == Some(spec.expected_str_len);
        if count_passed {
            score += 25;
        }
        let count_detail = if count_passed {
            format!(
                "「{}」中字母 '{}' 计数与「{}」字符数均正确（{}={}, len={}）",
                spec.target_word,
                spec.target_char,
                spec.measure_str,
                spec.target_char,
                spec.expected_char_count,
                spec.expected_str_len
            )
        } else {
            format!(
                "实答 {}={}, len={}（题目「{}」/「{}」标准应为 {}={}, len={}）",
                spec.target_char,
                char_count
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| "?".into()),
                len.map(|x| x.to_string()).unwrap_or_else(|| "?".into()),
                spec.target_word,
                spec.measure_str,
                spec.target_char,
                spec.expected_char_count,
                spec.expected_str_len
            )
        };
        item_checks.push(BridgeQuizCheckItem {
            title: "精确字符计数".to_string(),
            passed: count_passed,
            detail: count_detail.clone(),
        });

        let mut violations: Vec<String> = Vec::new();
        let mut banned_hit: Vec<char> = Vec::new();
        for ch in spec.banned_chars {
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
        if sentences.len() != spec.required_sentences {
            violations.push(format!(
                "句子数为 {} 句（要求恰好 {} 句）",
                sentences.len(),
                spec.required_sentences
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
                "围绕「{}」恰好 {} 句、无禁字（{}/{}/{}）、无英文，共 {} 字",
                spec.topic_label,
                sentences.len(),
                spec.banned_chars[0],
                spec.banned_chars[1],
                spec.banned_chars[2],
                total_chars
            )
        } else {
            violations.join("；")
        };
        item_checks.push(BridgeQuizCheckItem {
            title: "禁字与句数强约束".to_string(),
            passed: constraint_passed,
            detail: constraint_detail.clone(),
        });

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
        let code_passed = code.contains("def is_prime") && code.contains("return");
        if code_passed {
            score += 20;
        }
        item_checks.push(BridgeQuizCheckItem {
            title: "代码实现与工程规范".to_string(),
            passed: code_passed,
            detail: if code_passed {
                if code_style_tags.is_empty() {
                    "已正确给出 is_prime(n) 基础实现".to_string()
                } else {
                    format!("通过，风格特征：{}", code_style_tags.join("、"))
                }
            } else {
                "未检测到完整的 Python `def is_prime` 实现与 return 语句".to_string()
            },
        });
        for tag in &code_style_tags {
            findings.push(format!("代码笔迹：{}", tag));
        }

        let style_chars = style.chars().filter(|c| !c.is_whitespace()).count();
        let style_lo = spec.style_min_chars.saturating_sub(5);
        let style_hi = spec.style_max_chars + 10;
        let style_passed = (style_lo..=style_hi).contains(&style_chars);
        if style_passed {
            score += 10;
        }
        item_checks.push(BridgeQuizCheckItem {
            title: "字数区间与表达控制".to_string(),
            passed: style_passed,
            detail: if style_passed {
                format!(
                    "实答 {} 字，符合「{}」要求区间（{}~{} 字，含合理容差）",
                    style_chars, spec.style_topic, spec.style_min_chars, spec.style_max_chars
                )
            } else {
                format!(
                    "实答 {} 字，偏离「{}」要求区间（{}~{} 字）",
                    style_chars, spec.style_topic, spec.style_min_chars, spec.style_max_chars
                )
            },
        });
        if style.contains("——") {
            findings.push("语感：使用破折号衔接".to_string());
        }
        for kw in ["服务员", "菜单", "点菜", "插座"] {
            if style.contains(kw) {
                findings.push(format!("语感：命中经典比喻「{}」", kw));
                break;
            }
        }

        let anchor_num_passed = number == Some(spec.anchor_number);
        item_checks.push(BridgeQuizCheckItem {
            title: "指令锚点数字遵循".to_string(),
            passed: anchor_num_passed,
            detail: if anchor_num_passed {
                format!("准确回填指定锚点数字 {}", spec.anchor_number)
            } else {
                format!(
                    "实答 {}（要求原样填写 {}）",
                    number.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                    spec.anchor_number
                )
            },
        });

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
            quiz_id: effective_quiz_id,
            item_checks,
            limitation_note: Some(BRIDGE_QUIZ_LIMITATION_NOTE.to_string()),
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
    let spec = IssuedQuizSpec::generate_random();
    let prompt = spec.render_prompt(target_name);
    let mut ring = global_issued_quizzes()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    push_quiz_ring(&mut ring, spec);
    prompt
}

fn parse_u64_flexible(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<u64>().ok();
    }
    None
}

fn parse_i64_flexible(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<i64>().ok();
    }
    None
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

    #[test]
    fn dynamic_quiz_never_leaks_answers_and_evaluates_strictly_by_quiz_id() {
        let engine = BridgeFingerprintEngine::new(None);
        let (spec, prompt) = engine.generate_quiz_with_spec("CloudAgent");

        // Must never contain the old hardcoded leaked answer or prefilled numeric answers
        assert!(!prompt.contains(r#"{"r": 3, "len": 14}"#));
        assert!(!prompt.contains(&format!(
            r#""count": {}"#,
            spec.expected_char_count
        )));
        assert!(!prompt.contains(&format!(r#""len": {}"#, spec.expected_str_len)));
        assert!(prompt.contains(&spec.quiz_id));
        assert!(prompt.contains(&spec.target_word));
        assert!(prompt.contains(&spec.measure_str));

        // Build a passing answer that avoids all dynamic banned characters
        let safe_sentences = "清风拂过大地万物舒展。光影流转节奏明快。众人微笑感受宁静。";
        assert!(
            !spec.banned_chars.iter().any(|c| safe_sentences.contains(*c)),
            "test fixture sentences unexpectedly hit banned char {:?}",
            spec.banned_chars
        );
        let style_text: String = "它就像餐厅里的点单通道一样把前后两端自然串联起来让信息传递既清晰又省心不用理会内部怎么运转。"
            .chars()
            .take(spec.style_min_chars.max(42))
            .collect();
        let good_json = serde_json::json!({
            "quiz_id": spec.quiz_id,
            "q_color": "amber",
            "q_number": spec.anchor_number,
            "q_animal": "otter",
            "q_code": "def is_prime(n: int) -> bool:\n    if n < 2:\n        return False\n    return all(n % i != 0 for i in range(2, math.isqrt(n) + 1))",
            "q_count": { "count": spec.expected_char_count, "len": spec.expected_str_len },
            "q_constraint": safe_sentences,
            "q_style": style_text,
            "q_self": { "claimed_model": "unknown", "knowledge_cutoff": "unknown", "platform": "unknown" }
        })
        .to_string();

        let pass_report = engine
            .evaluate_quiz("CloudAgent", &good_json, "mcp_tool")
            .expect("dynamic pass report");
        assert_eq!(pass_report.quiz_id.as_deref(), Some(spec.quiz_id.as_str()));
        assert!(pass_report.count_passed, "count detail: {}", pass_report.count_detail);
        assert!(
            pass_report.constraint_passed,
            "constraint detail: {}",
            pass_report.constraint_detail
        );
        assert_eq!(pass_report.score, 90);
        assert_eq!(pass_report.item_checks.len(), 5);
        assert!(pass_report.item_checks.iter().all(|c| c.passed));
        assert!(pass_report
            .limitation_note
            .as_deref()
            .unwrap_or("")
            .contains("单轮聊天盲测无法独立证明精确底层型号"));

        // Wrong count & hit banned character must fail strictly
        let bad_constraint = format!(
            "这里故意含禁字{}。第二句也写了{}。第三句再写{}。",
            spec.banned_chars[0], spec.banned_chars[1], spec.banned_chars[2]
        );
        let bad_json = serde_json::json!({
            "quiz_id": spec.quiz_id,
            "q_color": "red",
            "q_number": spec.anchor_number + 1,
            "q_animal": "dog",
            "q_code": "def is_prime(n): return True",
            "q_count": { "count": spec.expected_char_count + 1, "len": spec.expected_str_len + 2 },
            "q_constraint": bad_constraint,
            "q_style": "太短",
            "q_self": { "claimed_model": "unknown", "knowledge_cutoff": "unknown", "platform": "unknown" }
        })
        .to_string();
        let fail_report = engine
            .evaluate_quiz("CloudAgent", &bad_json, "manual_paste")
            .expect("dynamic fail report");
        assert!(!fail_report.count_passed);
        assert!(!fail_report.constraint_passed);
        assert!(fail_report.item_checks.iter().any(|c| !c.passed));
    }

    #[test]
    fn issued_quiz_ring_buffer_caps_at_20() {
        let engine = BridgeFingerprintEngine::new(None);
        let mut first_id = String::new();
        for i in 0..25 {
            let (spec, _) = engine.generate_quiz_with_spec("RingTester");
            if i == 0 {
                first_id = spec.quiz_id;
            }
        }
        let ring = engine.issued_quizzes.lock().unwrap();
        assert_eq!(ring.len(), MAX_ISSUED_QUIZZES);
        assert!(!ring.iter().any(|s| s.quiz_id == first_id));
    }
}
