use super::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

#[test]
fn snapshot_is_prompt_injection_suspected_threshold() {
    let cases = [
        (None, false),
        (Some(0), false),
        (Some(12), false),
        (Some(85), false),
        (Some(86), true),
        (Some(1024), true),
    ];
    for (tokens, expected) in cases {
        assert_eq!(
            is_prompt_injection_suspected(tokens),
            expected,
            "hi_prompt_tokens={:?}",
            tokens
        );
    }
}

#[test]
fn snapshot_jensen_shannon_divergence_boundaries_and_symmetry() {
    let empty: BTreeMap<String, u32> = BTreeMap::new();
    let single_a = BTreeMap::from([("42".to_string(), 10u32)]);
    let single_a_scaled = BTreeMap::from([("42".to_string(), 100u32)]);
    let single_b = BTreeMap::from([("99".to_string(), 10u32)]);
    let half_overlap = BTreeMap::from([("42".to_string(), 5u32), ("99".to_string(), 5u32)]);

    assert_eq!(jensen_shannon_divergence(&empty, &empty), 1.0);
    assert_eq!(jensen_shannon_divergence(&empty, &single_a), 1.0);
    assert_eq!(jensen_shannon_divergence(&single_a, &empty), 1.0);

    assert!(jensen_shannon_divergence(&single_a, &single_a).abs() < 1e-12);
    assert!(jensen_shannon_divergence(&single_a, &single_a_scaled).abs() < 1e-12);
    assert!((jensen_shannon_divergence(&single_a, &single_b) - 1.0).abs() < 1e-12);

    // Exact analytical JSD([1, 0], [0.5, 0.5]) = 0.5 * (1*log2(1/0.75) + 0.5*log2(0.5/0.75) + 0.5*log2(0.5/0.25))
    // = 1 - 0.75 * log2(3/2) * ... ≈ 0.31127812445913283
    let d_ab = jensen_shannon_divergence(&single_a, &half_overlap);
    let d_ba = jensen_shannon_divergence(&half_overlap, &single_a);
    assert!((d_ab - d_ba).abs() < 1e-12, "JSD must be symmetric");
    assert!(
        (d_ab - 0.311_278_124_459).abs() < 1e-9,
        "expected ~0.311278124, got {}",
        d_ab
    );
}

#[test]
fn snapshot_shannon_entropy_bits_exact_values() {
    let empty: BTreeMap<String, u32> = BTreeMap::new();
    let zeros = BTreeMap::from([("a".into(), 0u32), ("b".into(), 0u32)]);
    let deterministic = BTreeMap::from([("only".into(), 12u32)]);
    let fair_coin = BTreeMap::from([("heads".into(), 5u32), ("tails".into(), 5u32)]);
    let uniform_4 = BTreeMap::from([
        ("a".into(), 3u32),
        ("b".into(), 3u32),
        ("c".into(), 3u32),
        ("d".into(), 3u32),
    ]);
    let skewed_3_1 = BTreeMap::from([("x".into(), 3u32), ("y".into(), 1u32)]);

    assert_eq!(shannon_entropy_bits(&empty), 0.0);
    assert_eq!(shannon_entropy_bits(&zeros), 0.0);
    assert_eq!(shannon_entropy_bits(&deterministic), 0.0);
    assert_eq!(shannon_entropy_bits(&fair_coin), 1.0);
    assert_eq!(shannon_entropy_bits(&uniform_4), 2.0);
    // -(0.75*log2(0.75) + 0.25*log2(0.25)) = 0.811278... -> rounded to 2 decimals = 0.81
    assert_eq!(shannon_entropy_bits(&skewed_3_1), 0.81);
}

#[test]
fn snapshot_normalize_single_token_across_cell_types() {
    let cases = [
        ("random_color", "", "<empty>"),
        ("random_color", "   \n\t ", "<empty>"),
        ("random_number", "  42! ", "42"),
        ("random_number", "Sure, 007 is nice", "7"),
        ("random_number", "forty-two", "forty-two"),
        ("coin_flip", "HEADS.", "heads"),
        ("coin_flip", "正面！", "heads"),
        ("coin_flip", "  tails\n", "tails"),
        ("coin_flip", "反面", "tails"),
        ("coin_flip", "edge", "edge"),
        ("random_color", "  Sky-Blue! extra", "sky-blue"),
        (
            "random_city",
            "Supercalifragilisticexpialidocious",
            "supercalifragilistic",
        ),
    ];
    for (cell_id, raw, expected) in cases {
        assert_eq!(
            normalize_single_token(cell_id, raw),
            expected,
            "cell_id={cell_id}, raw={raw:?}"
        );
    }
}

#[test]
fn snapshot_classify_channel_headers_all_branches() {
    let clue = |name: &str, value: &str| HeaderClue {
        name: name.into(),
        value: value.into(),
    };

    let cases: Vec<(&str, &str, Vec<HeaderClue>, &str, bool)> = vec![
        (
            "local_ip",
            "http://127.0.0.1:11434/v1",
            vec![],
            "本地推理引擎直连",
            false,
        ),
        (
            "localhost",
            "http://localhost:8080/v1",
            vec![clue("x-oneapi-request-id", "123")],
            "本地推理引擎直连",
            false,
        ),
        (
            "one_api_header",
            "https://proxy.example.com/v1",
            vec![clue("x-newapi-request-id", "req-1")],
            "检测到聚合中转网关 (One-API / New-API)",
            true,
        ),
        (
            "openrouter_host",
            "https://openrouter.ai/api/v1",
            vec![],
            "OpenRouter 路由网关",
            true,
        ),
        (
            "litellm_header",
            "https://gw.corp.example/v1",
            vec![clue("x-litellm-model-id", "claude")],
            "LiteLLM 代理网关",
            true,
        ),
        (
            "anthropic_official",
            "https://api.anthropic.com/v1",
            vec![clue("anthropic-organization-id", "org_abc")],
            "Anthropic 官方直连特征",
            false,
        ),
        (
            "openai_official",
            "https://api.openai.com/v1",
            vec![clue("openai-processing-ms", "142")],
            "OpenAI 官方直连特征",
            false,
        ),
        (
            "gemini_official",
            "https://generativelanguage.googleapis.com/v1beta",
            vec![],
            "Google Gemini 官方直连特征",
            false,
        ),
        (
            "deepseek_official",
            "https://api.deepseek.com/v1",
            vec![],
            "厂商官方 API 直连",
            false,
        ),
        (
            "via_proxy_header",
            "https://api.openai.com/v1",
            vec![clue("via", "1.1 relay-edge")],
            "第三方中转代理节点",
            true,
        ),
        (
            "custom_domain",
            "https://custom.relay.net/v1",
            vec![],
            "第三方自定义域名 (custom.relay.net)",
            true,
        ),
        (
            "plain_official_https",
            "https://api.openai.com/v1",
            vec![],
            "标准 HTTPS 接口",
            false,
        ),
    ];

    for (label, url, headers, expected_hint, expected_relay) in cases {
        let (hint, is_relay) = classify_channel_headers(url, &headers);
        assert_eq!(hint, expected_hint, "hint mismatch for case={label}");
        assert_eq!(is_relay, expected_relay, "relay flag mismatch for case={label}");
    }
}

#[test]
fn snapshot_infer_tokenizer_family_hint_boundaries() {
    assert_eq!(
        infer_tokenizer_family_hint(None),
        "接口未返回计费字数，暂无法判断切词特征"
    );
    assert!(infer_tokenizer_family_hint(Some(20)).contains("高压缩多语种词表"));
    assert!(infer_tokenizer_family_hint(Some(21)).contains("主流多语种词表"));
    assert!(infer_tokenizer_family_hint(Some(28)).contains("主流多语种词表"));
    assert!(infer_tokenizer_family_hint(Some(29)).contains("标准英文优化词表"));
    assert!(infer_tokenizer_family_hint(Some(36)).contains("标准英文优化词表"));
    assert!(infer_tokenizer_family_hint(Some(37)).contains("偏细粒度切分"));
}

#[test]
fn snapshot_collect_interesting_headers_filters_truncates_and_caps_at_12() {
    let mut map = HeaderMap::new();
    // Noise / secret headers that must NOT be collected
    map.insert("content-type", HeaderValue::from_static("application/json"));
    map.insert("authorization", HeaderValue::from_static("Bearer sk-secret"));
    map.insert("set-cookie", HeaderValue::from_static("sid=secret"));
    map.insert("server", HeaderValue::from_static("   ")); // blank value skipped

    // Interesting exact + prefix headers (>12 entries to verify cap at 12)
    let long_val = "v".repeat(100);
    map.insert(
        "openai-processing-ms",
        HeaderValue::from_str(&long_val).unwrap(),
    );
    for i in 1..=15 {
        let name = HeaderName::from_bytes(format!("anthropic-custom-{i}").as_bytes()).unwrap();
        let val = HeaderValue::from_str(&format!("val-{i}")).unwrap();
        map.insert(name, val);
    }

    let clues = collect_interesting_headers(&map);
    assert_eq!(clues.len(), 12, "interesting headers must be capped at 12");
    assert!(
        clues
            .iter()
            .all(|c| !matches!(c.name.as_str(), "content-type" | "authorization" | "set-cookie" | "server")),
        "uninteresting or blank headers must be filtered out: {:?}",
        clues
    );
    if let Some(long_clue) = clues.iter().find(|c| c.name == "openai-processing-ms") {
        assert_eq!(
            long_clue.value.chars().count(),
            72,
            "header values longer than 72 chars must be truncated to 72"
        );
    }
}

#[test]
fn snapshot_model_match_no_proxy_and_digest_pure_helpers() {
    // models_match_lenient: version/provider tolerant, tier-crossing strict
    assert!(models_match_lenient("gpt-4o", None));
    assert!(models_match_lenient("anthropic/claude-sonnet-4-5", Some("claude-sonnet-4-5-20250929")));
    assert!(models_match_lenient("gpt-5", Some("gpt-5-latest")));
    assert!(!models_match_lenient("gpt-4o", Some("gpt-4o-mini")));
    assert!(!models_match_lenient("claude-sonnet-4", Some("claude-opus-4")));

    // no_proxy_matches
    assert!(!no_proxy_matches(None, "api.openai.com"));
    assert!(!no_proxy_matches(Some("*"), "api.openai.com"));
    assert!(no_proxy_matches(Some("localhost,example.com:8080"), "api.example.com"));
    assert!(!no_proxy_matches(Some("other.com"), "api.example.com"));

    // is_reasoning_model_name & effective_probe_max_tokens
    assert!(is_reasoning_model_name("openai/o3-mini"));
    assert!(is_reasoning_model_name("deepseek-r1"));
    assert!(!is_reasoning_model_name("gpt-4o"));
    assert_eq!(effective_probe_max_tokens("anthropic", "claude-sonnet-4", 16, true), 1200);
    assert_eq!(effective_probe_max_tokens("openai", "o3-mini", 16, false), 512);
    assert_eq!(effective_probe_max_tokens("openai", "gpt-4o", 4, false), 12);
    assert_eq!(effective_probe_max_tokens("gemini", "gemini-2.0-flash", 4, false), 16);

    // pick_resolved_model
    let candidates = vec!["gpt-5".to_string(), "claude-sonnet-4-5".to_string()];
    assert_eq!(
        pick_resolved_model("claude-sonnet-4", &candidates).as_deref(),
        Some("claude-sonnet-4-5")
    );
    assert_eq!(
        pick_resolved_model("unknown-model", &candidates).as_deref(),
        Some("gpt-5")
    );
    assert_eq!(pick_resolved_model("gpt-5", &[]), None);

    // compute_report_digest deterministic & sensitive
    let cell = BehavioralCellResult {
        cell_id: "random_number".into(),
        title: "随机数".into(),
        samples: 2,
        counts: BTreeMap::from([("42".into(), 2)]),
        top_token: "42".into(),
        top_ratio: 1.0,
        entropy_bits: 0.0,
        jsd_vs_baseline: None,
    };
    let d1 = compute_report_digest(Some("claude-sonnet-4-5"), Some(31), std::slice::from_ref(&cell));
    let d2 = compute_report_digest(Some("claude-sonnet-4-5"), Some(31), std::slice::from_ref(&cell));
    let d3 = compute_report_digest(Some("claude-sonnet-4-5"), Some(24), std::slice::from_ref(&cell));
    assert_eq!(d1, d2);
    assert_ne!(d1, d3);
    assert!(d1.starts_with("FP-") && d1.len() == 12);
}
