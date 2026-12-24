use crate::discovery::discover_endpoints_internal;
use crate::health::{
    clean_relay_base_url, infer_protocol_candidates, list_endpoint_models_with_proxy,
};
use crate::probe::{build_probe_client_with_proxy, is_reasoning_model_name, send_llm_probe};
use crate::{
    build_protocol_endpoint, build_protocol_post, extract_host_hint, now_unix_ms,
    should_inject_saved_relay_key, EndpointModelsRequest,
};
use lingo_core::AppError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
// ============================================================================
// Streaming LLM Speed Test (adapted from FearL0rd/LLMSpeedTest & stef41/infermark)
// ============================================================================

const SPEED_TEST_PROMPT: &str =
    "Write a single continuous, well-structured technical explanation of how HTTP/2 multiplexing and distributed caching reduce tail latency in modern web services. Keep it steady and concise without bullet points.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedTestRequest {
    pub protocol: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub endpoint_id: Option<String>,
    pub model: String,
    pub rounds: Option<u32>,
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub proxy_mode: Option<lingo_core::ProxyMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedWindowPoint {
    pub sec: f64,
    pub tps: f64,
}

fn default_legacy_sample_kind() -> String {
    String::new()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedRoundResult {
    pub round: u32,
    #[serde(default = "default_legacy_sample_kind")]
    pub sample_kind: String, // "complete_stream" | "non_stream" | "partial_stream" | "timeout" | "failed"
    #[serde(default)]
    pub protocol_eof_observed: bool,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    pub total_ms: u64,
    #[serde(default)]
    pub decode_ms: Option<u64>,
    pub output_tokens: u32,
    #[serde(default)]
    pub decode_tps: Option<f64>,
    #[serde(default)]
    pub peak_tps: Option<f64>,
    #[serde(default)]
    pub tpot_ms: Option<f64>,
    #[serde(default)]
    pub itl_jitter_ms: Option<f64>,
    #[serde(default)]
    pub max_stutter_ms: Option<u64>,
    #[serde(default)]
    pub overall_tps: Option<f64>,
    #[serde(default)]
    pub grade: Option<String>,
    #[serde(default)]
    pub unrated_reason: Option<String>,
    #[serde(default)]
    pub rankable: bool,
    pub timeline: Vec<SpeedWindowPoint>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedTestReport {
    pub protocol: String,
    pub host_hint: String,
    pub model: String,
    pub rounds_requested: u32,
    pub rounds_succeeded: u32,
    #[serde(default = "default_legacy_sample_kind")]
    pub sample_kind: String,
    #[serde(default)]
    pub rankable: bool,
    #[serde(default)]
    pub protocol_eof_observed: bool,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default)]
    pub total_ms: Option<u64>,
    #[serde(default)]
    pub ttft_p50_ms: Option<u64>,
    #[serde(default)]
    pub ttft_p95_ms: Option<u64>,
    #[serde(default)]
    pub decode_tps_avg: Option<f64>,
    #[serde(default)]
    pub peak_tps: Option<f64>,
    #[serde(default)]
    pub tpot_avg_ms: Option<f64>,
    #[serde(default)]
    pub itl_jitter_ms: Option<f64>,
    #[serde(default)]
    pub max_stutter_ms: Option<u64>,
    #[serde(default)]
    pub overall_tps: Option<f64>,
    #[serde(default)]
    pub smoothness_grade: Option<String>, // "丝滑" | "平稳" | "轻微抖动" | "明显卡顿"
    #[serde(default)]
    pub unrated_reason: Option<String>,
    pub timeline: Vec<SpeedWindowPoint>,
    pub rounds: Vec<SpeedRoundResult>,
    pub tested_at_ms: u64,
}

fn round1(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 10.0).round() / 10.0
    }
}

fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 100.0).round() / 100.0
    }
}

/// Estimates token count for a streamed text delta when the server does not report usage.
pub fn estimate_chunk_tokens(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let mut cjk = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{3000}'..='\u{303F}').contains(&ch)
        {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    let est = (cjk as f64 * 0.75 + other as f64 / 4.0).round() as u32;
    est.max(1)
}

pub fn classify_smoothness_grade(max_stutter_ms: u64, itl_jitter_ms: f64) -> &'static str {
    if max_stutter_ms <= 280 && itl_jitter_ms <= 60.0 {
        "丝滑"
    } else if max_stutter_ms <= 650 && itl_jitter_ms <= 140.0 {
        "平稳"
    } else if max_stutter_ms <= 1400 && itl_jitter_ms <= 300.0 {
        "轻微抖动"
    } else {
        "明显卡顿"
    }
}

pub fn percentile_u64(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let p = pct.clamp(0.0, 100.0) / 100.0;
    let rank = p * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = rank - lo as f64;
        (sorted[lo] as f64 * (1.0 - frac) + sorted[hi] as f64 * frac).round() as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundCompletionStatus {
    CompleteStream,
    NonStream,
    PartialStream { reason: Option<String> },
    Timeout,
}

/// Computes single-round streaming speed metrics strictly deducting TTFT from decode time.
/// `chunk_events`: list of `(elapsed_ms_since_request_start, estimated_tokens)` for each non-empty content delta.
pub fn compute_round_speed_metrics(
    round: u32,
    total_ms: u64,
    chunk_events: &[(u64, u32)],
    reported_output_tokens: Option<u32>,
) -> SpeedRoundResult {
    let status = if chunk_events.is_empty() {
        RoundCompletionStatus::NonStream
    } else {
        RoundCompletionStatus::CompleteStream
    };
    compute_round_speed_metrics_with_status(
        round,
        total_ms,
        chunk_events,
        reported_output_tokens,
        status,
    )
}

pub fn compute_round_speed_metrics_with_status(
    round: u32,
    total_ms: u64,
    chunk_events: &[(u64, u32)],
    reported_output_tokens: Option<u32>,
    status: RoundCompletionStatus,
) -> SpeedRoundResult {
    match status {
        RoundCompletionStatus::NonStream => {
            let tokens = reported_output_tokens.unwrap_or(0);
            let safe_total = total_ms.max(1);
            if tokens == 0 {
                let msg = "接口未返回可计量的输出内容".to_string();
                return SpeedRoundResult {
                    round,
                    sample_kind: "failed".into(),
                    protocol_eof_observed: false,
                    sample_count: 0,
                    ttft_ms: None,
                    total_ms: safe_total,
                    decode_ms: None,
                    output_tokens: 0,
                    decode_tps: None,
                    peak_tps: None,
                    tpot_ms: None,
                    itl_jitter_ms: None,
                    max_stutter_ms: None,
                    overall_tps: None,
                    grade: None,
                    unrated_reason: Some(msg.clone()),
                    rankable: false,
                    timeline: Vec::new(),
                    error: Some(msg),
                };
            }
            let overall_tps = round1(tokens as f64 / (safe_total as f64 / 1000.0));
            return SpeedRoundResult {
                round,
                sample_kind: "non_stream".into(),
                protocol_eof_observed: true,
                sample_count: 0,
                ttft_ms: None,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens: tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps: Some(overall_tps),
                grade: None,
                unrated_reason: Some(
                    "服务端返回非流式整包响应，无分块时间戳（未测 TTFT 与停顿，不参与排行）".into(),
                ),
                rankable: false,
                timeline: Vec::new(),
                error: None,
            };
        }
        RoundCompletionStatus::Timeout => {
            let sample_count = chunk_events.len();
            let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
            let output_tokens = reported_output_tokens.filter(|&n| n > 0).unwrap_or({
                if sample_count > 0 {
                    raw_est_sum.max(sample_count as u32)
                } else {
                    0
                }
            });
            let first_ms = chunk_events.first().map(|e| e.0);
            let last_ms = chunk_events.last().map(|e| e.0).unwrap_or(0);
            let safe_total = total_ms.max(last_ms).max(1);
            let reason = if sample_count > 0 {
                format!(
                    "流式响应超时中断（20s 无后续数据，已保留 {} 个输出块，不参与排行）",
                    sample_count
                )
            } else {
                "流式响应超时（20s 未收到有效输出块）".to_string()
            };
            let overall_tps = (output_tokens > 0)
                .then(|| round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));
            return SpeedRoundResult {
                round,
                sample_kind: "timeout".into(),
                protocol_eof_observed: false,
                sample_count,
                ttft_ms: first_ms,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps,
                grade: None,
                unrated_reason: Some(reason.clone()),
                rankable: false,
                timeline: Vec::new(),
                error: if sample_count == 0 && output_tokens == 0 {
                    Some(reason)
                } else {
                    None
                },
            };
        }
        RoundCompletionStatus::PartialStream { reason } => {
            let sample_count = chunk_events.len();
            let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
            let output_tokens = reported_output_tokens.filter(|&n| n > 0).unwrap_or({
                if sample_count > 0 {
                    raw_est_sum.max(sample_count as u32)
                } else {
                    0
                }
            });
            let first_ms = chunk_events.first().map(|e| e.0);
            let last_ms = chunk_events.last().map(|e| e.0).unwrap_or(0);
            let safe_total = total_ms.max(last_ms).max(1);
            let reason_text = reason.unwrap_or_else(|| {
                if sample_count > 0 {
                    format!(
                        "流式响应提前中断，未观察到协议结束信号（已保留 {} 个输出块，不参与排行）",
                        sample_count
                    )
                } else {
                    "流式读取中断，未收到有效输出".to_string()
                }
            });
            let overall_tps = (output_tokens > 0)
                .then(|| round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));
            let is_empty_fail = sample_count == 0 && output_tokens == 0;
            return SpeedRoundResult {
                round,
                sample_kind: if is_empty_fail {
                    "failed".into()
                } else {
                    "partial_stream".into()
                },
                protocol_eof_observed: false,
                sample_count,
                ttft_ms: first_ms,
                total_ms: safe_total,
                decode_ms: None,
                output_tokens,
                decode_tps: None,
                peak_tps: None,
                tpot_ms: None,
                itl_jitter_ms: None,
                max_stutter_ms: None,
                overall_tps,
                grade: None,
                unrated_reason: Some(reason_text.clone()),
                rankable: false,
                timeline: Vec::new(),
                error: if is_empty_fail {
                    Some(reason_text)
                } else {
                    None
                },
            };
        }
        RoundCompletionStatus::CompleteStream => {}
    }

    if chunk_events.is_empty() {
        let tokens = reported_output_tokens.unwrap_or(0);
        let safe_total = total_ms.max(1);
        let msg = "流式接口未返回任何输出块".to_string();
        return SpeedRoundResult {
            round,
            sample_kind: "failed".into(),
            protocol_eof_observed: true,
            sample_count: 0,
            ttft_ms: None,
            total_ms: safe_total,
            decode_ms: None,
            output_tokens: tokens,
            decode_tps: None,
            peak_tps: None,
            tpot_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps: (tokens > 0)
                .then(|| round1(tokens as f64 / (safe_total as f64 / 1000.0))),
            grade: None,
            unrated_reason: Some(msg.clone()),
            rankable: false,
            timeline: Vec::new(),
            error: Some(msg),
        };
    }

    if chunk_events.len() == 1 {
        let first_ms = chunk_events[0].0;
        let safe_total = total_ms.max(first_ms).max(1);
        let raw_est = chunk_events[0].1.max(1);
        let output_tokens = reported_output_tokens
            .filter(|&n| n > 0)
            .unwrap_or(raw_est);
        let overall_tps = round1(output_tokens as f64 / (safe_total as f64 / 1000.0));
        return SpeedRoundResult {
            round,
            sample_kind: "partial_stream".into(),
            protocol_eof_observed: true,
            sample_count: 1,
            ttft_ms: Some(first_ms),
            total_ms: safe_total,
            decode_ms: None,
            output_tokens,
            decode_tps: None,
            peak_tps: None,
            tpot_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps: Some(overall_tps),
            grade: None,
            unrated_reason: Some(
                "仅收到 1 个输出块，样本不足，无法估算 ITL 抖动与纯生成速度（不参与排行）".into(),
            ),
            rankable: false,
            timeline: Vec::new(),
            error: None,
        };
    }

    let first_ms = chunk_events[0].0;
    let last_ms = chunk_events[chunk_events.len() - 1].0.max(first_ms);
    let safe_total = total_ms.max(last_ms).max(1);
    let decode_ms = last_ms.saturating_sub(first_ms);

    let raw_est_sum: u32 = chunk_events.iter().map(|(_, t)| (*t).max(1)).sum();
    let output_tokens = reported_output_tokens
        .filter(|&n| n > 0)
        .unwrap_or(raw_est_sum.max(chunk_events.len() as u32));
    let overall_tps = Some(round1(output_tokens as f64 / (safe_total as f64 / 1000.0)));

    // Scale each chunk's token weight proportionally to match reported_output_tokens.
    let scale = if raw_est_sum > 0 {
        output_tokens as f64 / raw_est_sum as f64
    } else {
        1.0
    };
    let scaled_events: Vec<(f64, f64)> = chunk_events
        .iter()
        .map(|(ts, est)| {
            let rel_sec = ts.saturating_sub(first_ms) as f64 / 1000.0;
            (rel_sec, (*est).max(1) as f64 * scale)
        })
        .collect();

    // Decode TPS strictly deducts TTFT: (output_tokens - 1) / decode_sec when multi-chunk.
    let (decode_tps, tpot_ms) = if decode_ms > 0 && output_tokens > 1 {
        let decode_tokens = (output_tokens - 1) as f64;
        let decode_sec = decode_ms as f64 / 1000.0;
        (
            Some(round1(decode_tokens / decode_sec)),
            Some(round1(decode_ms as f64 / decode_tokens)),
        )
    } else {
        (None, None)
    };

    // Inter-Chunk Latency (ITL) sample standard deviation and max stutter.
    let mut itls: Vec<f64> = Vec::with_capacity(chunk_events.len().saturating_sub(1));
    let mut max_stutter_ms: u64 = 0;
    for pair in chunk_events.windows(2) {
        let gap = pair[1].0.saturating_sub(pair[0].0);
        if gap > max_stutter_ms {
            max_stutter_ms = gap;
        }
        itls.push(gap as f64);
    }
    let itl_jitter_ms = if itls.len() >= 2 {
        let mean = itls.iter().sum::<f64>() / itls.len() as f64;
        let var = itls
            .iter()
            .map(|x| {
                let d = x - mean;
                d * d
            })
            .sum::<f64>()
            / (itls.len() - 1) as f64;
        Some(round1(var.sqrt()))
    } else {
        None
    };

    let (timeline, peak_tps) = if let Some(dtps) = decode_tps {
        let total_decode_sec = (decode_ms as f64 / 1000.0).max(0.2);
        let step = if total_decode_sec <= 5.0 {
            0.25
        } else if total_decode_sec <= 15.0 {
            0.5
        } else {
            (total_decode_sec / 32.0).max(0.5)
        };
        let mut pts: Vec<SpeedWindowPoint> = Vec::new();
        let mut peak = dtps;
        let mut cursor = step.min(total_decode_sec);
        let mut guard = 0usize;
        while cursor <= total_decode_sec + 1e-6 && guard < 48 {
            guard += 1;
            let win_end = cursor.min(total_decode_sec);
            let win_start = (win_end - 1.0).max(0.0);
            let win_width = (win_end - win_start).max(0.2);
            let win_tokens: f64 = scaled_events
                .iter()
                .filter(|(t, _)| *t >= win_start && *t <= win_end + 1e-6)
                .map(|(_, tok)| *tok)
                .sum();
            let tps = round1(win_tokens / win_width);
            if tps > peak {
                peak = tps;
            }
            pts.push(SpeedWindowPoint {
                sec: round2(win_end),
                tps,
            });
            if (win_end - total_decode_sec).abs() < 1e-6 {
                break;
            }
            cursor = (cursor + step).min(total_decode_sec);
        }
        if pts.is_empty() {
            pts.push(SpeedWindowPoint {
                sec: round2(total_decode_sec),
                tps: dtps,
            });
        }
        (pts, Some(round1(peak)))
    } else {
        (Vec::new(), None)
    };

    let rankable = decode_tps.is_some();
    let grade = if rankable {
        Some(classify_smoothness_grade(max_stutter_ms, itl_jitter_ms.unwrap_or(0.0)).to_string())
    } else {
        None
    };

    SpeedRoundResult {
        round,
        sample_kind: if rankable {
            "complete_stream".into()
        } else {
            "partial_stream".into()
        },
        protocol_eof_observed: true,
        sample_count: chunk_events.len(),
        ttft_ms: Some(first_ms),
        total_ms: safe_total,
        decode_ms: Some(decode_ms),
        output_tokens,
        decode_tps,
        peak_tps,
        tpot_ms,
        itl_jitter_ms,
        max_stutter_ms: Some(max_stutter_ms),
        overall_tps,
        grade,
        unrated_reason: if rankable {
            None
        } else {
            Some("输出块在同一毫秒到达，无法扣除首字等待测算纯生成速度（不参与排行）".into())
        },
        rankable,
        timeline,
        error: None,
    }
}

/// Aggregates multiple speed test rounds into P50/P95 summary and smoothness grade.
/// Only complete, multi-chunk, rankable streaming rounds contribute to leaderboard ranking & grade.
pub fn aggregate_speed_test_report(
    protocol: String,
    host_hint: String,
    model: String,
    rounds_requested: u32,
    rounds: Vec<SpeedRoundResult>,
) -> SpeedTestReport {
    let rankable_rounds: Vec<&SpeedRoundResult> = rounds
        .iter()
        .filter(|r| {
            r.rankable
                && r.sample_kind == "complete_stream"
                && r.error.is_none()
                && r.output_tokens > 0
                && r.decode_tps.is_some()
                && r.ttft_ms.is_some()
        })
        .collect();
    let rounds_succeeded = rankable_rounds.len() as u32;

    if rankable_rounds.is_empty() {
        let has_non_stream = rounds.iter().any(|r| r.sample_kind == "non_stream");
        let has_timeout = rounds.iter().any(|r| r.sample_kind == "timeout");
        let has_partial = rounds.iter().any(|r| r.sample_kind == "partial_stream");
        let sample_kind = if has_non_stream {
            "non_stream"
        } else if has_timeout {
            "timeout"
        } else if has_partial {
            "partial_stream"
        } else {
            "failed"
        }
        .to_string();
        let protocol_eof_observed = rounds.iter().any(|r| r.protocol_eof_observed);
        let sample_count: usize = rounds.iter().map(|r| r.sample_count).sum();
        let usable: Vec<&SpeedRoundResult> = rounds
            .iter()
            .filter(|r| r.error.is_none() && (r.sample_count > 0 || r.output_tokens > 0))
            .collect();
        let total_ms = if usable.is_empty() {
            rounds
                .iter()
                .filter(|r| r.total_ms > 0)
                .map(|r| r.total_ms)
                .next()
        } else {
            let sum_ms: u64 = usable.iter().map(|r| r.total_ms).sum();
            Some((sum_ms as f64 / usable.len() as f64).round() as u64)
        };
        let mut ttfts: Vec<u64> = usable.iter().filter_map(|r| r.ttft_ms).collect();
        ttfts.sort_unstable();
        let (ttft_p50_ms, ttft_p95_ms) = if ttfts.is_empty() {
            (None, None)
        } else {
            (
                Some(percentile_u64(&ttfts, 50.0)),
                Some(percentile_u64(&ttfts, 95.0)),
            )
        };
        let overall_vals: Vec<f64> = usable.iter().filter_map(|r| r.overall_tps).collect();
        let overall_tps = if overall_vals.is_empty() {
            None
        } else {
            Some(round1(
                overall_vals.iter().sum::<f64>() / overall_vals.len() as f64,
            ))
        };
        let unrated_reason = rounds
            .iter()
            .find_map(|r| r.unrated_reason.clone().or_else(|| r.error.clone()));

        return SpeedTestReport {
            protocol,
            host_hint,
            model,
            rounds_requested,
            rounds_succeeded: 0,
            sample_kind,
            rankable: false,
            protocol_eof_observed,
            sample_count,
            total_ms,
            ttft_p50_ms,
            ttft_p95_ms,
            decode_tps_avg: None,
            peak_tps: None,
            tpot_avg_ms: None,
            itl_jitter_ms: None,
            max_stutter_ms: None,
            overall_tps,
            smoothness_grade: None,
            unrated_reason,
            timeline: Vec::new(),
            rounds,
            tested_at_ms: now_unix_ms(),
        };
    }

    let mut ttfts: Vec<u64> = rankable_rounds.iter().filter_map(|r| r.ttft_ms).collect();
    ttfts.sort_unstable();
    let ttft_p50_ms = Some(percentile_u64(&ttfts, 50.0));
    let ttft_p95_ms = Some(percentile_u64(&ttfts, 95.0));

    let n = rankable_rounds.len() as f64;
    let total_ms = Some(
        (rankable_rounds.iter().map(|r| r.total_ms).sum::<u64>() as f64 / n).round() as u64,
    );
    let decode_tps_avg = round1(
        rankable_rounds
            .iter()
            .filter_map(|r| r.decode_tps)
            .sum::<f64>()
            / n,
    );
    let peak_tps = round1(
        rankable_rounds
            .iter()
            .filter_map(|r| r.peak_tps)
            .fold(0.0_f64, f64::max),
    );
    let tpot_vals: Vec<f64> = rankable_rounds.iter().filter_map(|r| r.tpot_ms).collect();
    let tpot_avg_ms = (!tpot_vals.is_empty())
        .then(|| round1(tpot_vals.iter().sum::<f64>() / tpot_vals.len() as f64));
    let jitter_vals: Vec<f64> = rankable_rounds
        .iter()
        .filter_map(|r| r.itl_jitter_ms)
        .collect();
    let itl_jitter_ms = (!jitter_vals.is_empty())
        .then(|| round1(jitter_vals.iter().sum::<f64>() / jitter_vals.len() as f64));
    let max_stutter_ms = rankable_rounds
        .iter()
        .filter_map(|r| r.max_stutter_ms)
        .max();
    let overall_vals: Vec<f64> = rankable_rounds
        .iter()
        .filter_map(|r| r.overall_tps)
        .collect();
    let overall_tps = (!overall_vals.is_empty())
        .then(|| round1(overall_vals.iter().sum::<f64>() / overall_vals.len() as f64));

    let smoothness_grade = Some(
        classify_smoothness_grade(max_stutter_ms.unwrap_or(0), itl_jitter_ms.unwrap_or(0.0))
            .to_string(),
    );

    // Pick the median-TPS rankable round's timeline as the representative curve.
    let mut by_tps: Vec<&SpeedRoundResult> = rankable_rounds.clone();
    by_tps.sort_by(|a, b| {
        a.decode_tps
            .unwrap_or(0.0)
            .total_cmp(&b.decode_tps.unwrap_or(0.0))
    });
    let timeline = by_tps[by_tps.len() / 2].timeline.clone();
    let sample_count: usize = rankable_rounds.iter().map(|r| r.sample_count).sum();

    SpeedTestReport {
        protocol,
        host_hint,
        model,
        rounds_requested,
        rounds_succeeded,
        sample_kind: "complete_stream".into(),
        rankable: true,
        protocol_eof_observed: true,
        sample_count,
        total_ms,
        ttft_p50_ms,
        ttft_p95_ms,
        decode_tps_avg: Some(decode_tps_avg),
        peak_tps: Some(peak_tps),
        tpot_avg_ms,
        itl_jitter_ms,
        max_stutter_ms,
        overall_tps,
        smoothness_grade,
        unrated_reason: None,
        timeline,
        rounds,
        tested_at_ms: now_unix_ms(),
    }
}

#[derive(Debug, Default)]
pub(crate) struct IncrementalSseDecoder {
    buf: Vec<u8>,
}

impl IncrementalSseDecoder {
    pub(crate) fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(nl_pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw = &self.buf[..nl_pos];
            let trimmed = raw.strip_suffix(b"\r").unwrap_or(raw);
            let line = match std::str::from_utf8(trimmed) {
                Ok(s) => s.to_string(),
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        std::str::from_utf8(&trimmed[..valid])
                            .unwrap_or("")
                            .to_string()
                    } else {
                        String::new()
                    }
                }
            };
            lines.push(line);
            self.buf.drain(..=nl_pos);
        }
        lines
    }

    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let trimmed = self.buf.strip_suffix(b"\r").unwrap_or(&self.buf);
        let out = match std::str::from_utf8(trimmed) {
            Ok(s) => s.to_string(),
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    std::str::from_utf8(&trimmed[..valid])
                        .unwrap_or("")
                        .to_string()
                } else {
                    String::new()
                }
            }
        };
        self.buf.clear();
        if out.trim().is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SseEventInfo {
    pub(crate) text: Option<String>,
    pub(crate) usage: Option<u32>,
    pub(crate) protocol_eof: bool,
    pub(crate) terminal_frame: bool,
}

pub(crate) fn parse_sse_event(
    protocol: &str,
    event_name: Option<&str>,
    data_str: &str,
) -> SseEventInfo {
    let trimmed = data_str.trim();
    if trimmed == "[DONE]" {
        return SseEventInfo {
            text: None,
            usage: None,
            protocol_eof: true,
            terminal_frame: true,
        };
    }
    if trimmed.is_empty() {
        let is_anthropic_stop = protocol == "anthropic" && event_name == Some("message_stop");
        return SseEventInfo {
            text: None,
            usage: None,
            protocol_eof: is_anthropic_stop,
            terminal_frame: is_anthropic_stop,
        };
    }
    let Ok(v) = serde_json::from_slice::<Value>(trimmed.as_bytes()) else {
        return SseEventInfo::default();
    };
    match protocol {
        "anthropic" => {
            let mut text_out = String::new();
            if let Some(t) = v.pointer("/delta/text").and_then(|s| s.as_str()) {
                text_out.push_str(t);
            }
            if let Some(th) = v.pointer("/delta/thinking").and_then(|s| s.as_str()) {
                text_out.push_str(th);
            }
            let usage = v
                .pointer("/usage/output_tokens")
                .or_else(|| v.pointer("/message/usage/output_tokens"))
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            let is_msg_stop = event_name == Some("message_stop")
                || v.get("type").and_then(|s| s.as_str()) == Some("message_stop");
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: is_msg_stop,
                terminal_frame: is_msg_stop,
            }
        }
        "gemini" => {
            let mut text_out = String::new();
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(|s| s.as_str()) {
                        text_out.push_str(t);
                    }
                }
            }
            let cand = v
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let thoughts = v
                .pointer("/usageMetadata/thoughtsTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let usage = if cand + thoughts > 0 {
                Some((cand + thoughts) as u32)
            } else {
                None
            };
            let finish_reason = v
                .pointer("/candidates/0/finishReason")
                .and_then(|s| s.as_str())
                .is_some_and(|s| !s.is_empty() && s != "FINISH_REASON_UNSPECIFIED");
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: finish_reason,
                terminal_frame: false,
            }
        }
        _ => {
            let mut text_out = String::new();
            if let Some(delta) = v.pointer("/choices/0/delta") {
                if let Some(c) = delta.get("content").and_then(|s| s.as_str()) {
                    text_out.push_str(c);
                }
                if let Some(r) = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(|s| s.as_str())
                {
                    text_out.push_str(r);
                }
            } else if let Some(c) = v.pointer("/choices/0/text").and_then(|s| s.as_str()) {
                text_out.push_str(c);
            }
            let usage = v
                .pointer("/usage/completion_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            let finish_reason = v
                .pointer("/choices/0/finish_reason")
                .and_then(|s| s.as_str())
                .is_some_and(|s| !s.is_empty());
            SseEventInfo {
                text: (!text_out.is_empty()).then_some(text_out),
                usage,
                protocol_eof: finish_reason,
                terminal_frame: false,
            }
        }
    }
}


fn build_speed_stream_request(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    include_stream_options: bool,
    use_max_completion_tokens: bool,
) -> (String, Value, reqwest::RequestBuilder) {
    let base = base_url.trim().trim_end_matches('/');
    let budget = if is_reasoning_model_name(model) {
        max_tokens.max(512)
    } else {
        max_tokens
    };
    let endpoint = build_protocol_endpoint(protocol, base, model, true);
    let b = build_protocol_post(client, protocol, &endpoint, api_key, true);
    let payload = match protocol {
        "anthropic" => json!({
            "model": model,
            "max_tokens": budget,
            "stream": true,
            "messages": [{ "role": "user", "content": SPEED_TEST_PROMPT }]
        }),
        "gemini" => json!({
            "contents": [{ "role": "user", "parts": [{ "text": SPEED_TEST_PROMPT }] }],
            "generationConfig": { "maxOutputTokens": budget }
        }),
        _ => {
            let mut payload = json!({
                "model": model,
                "stream": true,
                "messages": [{ "role": "user", "content": SPEED_TEST_PROMPT }]
            });
            if use_max_completion_tokens {
                payload["max_completion_tokens"] = json!(budget);
            } else {
                payload["max_tokens"] = json!(budget);
            }
            if include_stream_options {
                payload["stream_options"] = json!({ "include_usage": true });
            }
            payload
        }
    };
    (endpoint, payload, b)
}

async fn run_single_speed_round(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    round: u32,
) -> SpeedRoundResult {
    run_single_speed_round_with_timeout(
        client,
        protocol,
        base_url,
        api_key,
        model,
        max_tokens,
        round,
        Duration::from_secs(20),
    )
    .await
}

pub(crate) async fn run_single_speed_round_with_timeout(
    client: &reqwest::Client,
    protocol: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    round: u32,
    chunk_idle_timeout: Duration,
) -> SpeedRoundResult {
    use futures_util::StreamExt;

    let mut include_stream_options = protocol == "openai";
    let mut use_mct = false;
    let mut last_err: Option<String> = None;

    for _attempt in 0..3 {
        let (endpoint, payload, req) = build_speed_stream_request(
            client,
            protocol,
            base_url,
            api_key,
            model,
            max_tokens,
            include_stream_options,
            use_mct,
        );
        let started = Instant::now();
        let resp = match lingo_core::crypto_util::send_json_bytes(
            req,
            serde_json::to_vec(&payload).unwrap_or_default(),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(format!("请求失败 ({}): {}", extract_host_hint(&endpoint), e));
                break;
            }
        };
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let lower = body.to_ascii_lowercase();
            if status.as_u16() == 400 {
                if include_stream_options && lower.contains("stream_options") {
                    include_stream_options = false;
                    continue;
                }
                if protocol == "openai"
                    && !use_mct
                    && (lower.contains("max_completion_tokens") || lower.contains("max_tokens"))
                {
                    use_mct = true;
                    continue;
                }
                if lower.contains("stream") {
                    // Graceful fallback to non-streaming estimation below.
                    last_err = Some("stream_unsupported".into());
                    break;
                }
            }
            let preview: String = body.chars().take(160).collect();
            last_err = Some(lingo_core::redact::redact_sensitive_text(&format!(
                "HTTP {} — {}",
                status.as_u16(),
                preview
            )));
            break;
        }

        // Some relays ignore `stream: true` and return a complete application/json response.
        if content_type.contains("application/json") && !content_type.contains("event-stream") {
            let body = resp.text().await.unwrap_or_default();
            let total_ms = started.elapsed().as_millis() as u64;
            if let Ok(v) = serde_json::from_slice::<Value>(body.as_bytes()) {
                let (text, reported) = extract_non_stream_text_and_usage(protocol, &v);
                let tokens = reported.or_else(|| {
                    let est = estimate_chunk_tokens(&text);
                    (est > 0).then_some(est)
                });
                return compute_round_speed_metrics_with_status(
                    round,
                    total_ms,
                    &[],
                    tokens,
                    RoundCompletionStatus::NonStream,
                );
            }
            last_err = Some("stream_empty".into());
            break;
        }

        // Parse real SSE stream chunks with incremental UTF-8 line decoder and arrival timestamps.
        let mut stream = resp.bytes_stream();
        let mut decoder = IncrementalSseDecoder::new();
        let mut events: Vec<(u64, u32)> = Vec::new();
        let mut reported_tokens: Option<u32> = None;
        let mut protocol_eof_observed = false;
        let mut timed_out = false;
        let mut stream_read_error: Option<String> = None;
        let mut current_event: Option<String> = None;

        'sse_loop: loop {
            match tokio::time::timeout(chunk_idle_timeout, stream.next()).await {
                Err(_) => {
                    timed_out = true;
                    break 'sse_loop;
                }
                Ok(None) => break 'sse_loop,
                Ok(Some(Err(e))) => {
                    stream_read_error = Some(lingo_core::redact::redact_sensitive_text(&e.to_string()));
                    break 'sse_loop;
                }
                Ok(Some(Ok(bytes))) => {
                    let now_ms = started.elapsed().as_millis() as u64;
                    for raw_line in decoder.push_bytes(&bytes) {
                        let trimmed = raw_line.trim();
                        if trimmed.is_empty() {
                            if protocol == "anthropic"
                                && current_event.as_deref() == Some("message_stop")
                            {
                                protocol_eof_observed = true;
                                break 'sse_loop;
                            }
                            current_event = None;
                            continue;
                        }
                        if let Some(ev_name) = trimmed.strip_prefix("event:") {
                            current_event = Some(ev_name.trim().to_string());
                            continue;
                        }
                        let payload_str = if let Some(rest) = trimmed.strip_prefix("data:") {
                            rest.trim()
                        } else if trimmed.starts_with('{') {
                            trimmed
                        } else {
                            continue;
                        };
                        let ev_info =
                            parse_sse_event(protocol, current_event.as_deref(), payload_str);
                        if ev_info.protocol_eof {
                            protocol_eof_observed = true;
                        }
                        if let Some(u) = ev_info.usage {
                            reported_tokens = Some(reported_tokens.map_or(u, |prev| prev.max(u)));
                        }
                        if let Some(txt) = ev_info.text {
                            if !txt.is_empty() {
                                events.push((now_ms.max(1), estimate_chunk_tokens(&txt)));
                            }
                        }
                        if ev_info.terminal_frame {
                            break 'sse_loop;
                        }
                    }
                }
            }
        }

        // Flush any trailing partial buffer only when stream ended normally without error/timeout.
        if !timed_out && stream_read_error.is_none() {
            if let Some(rem) = decoder.finish() {
                let trimmed = rem.trim();
                if protocol == "anthropic" && current_event.as_deref() == Some("message_stop") {
                    protocol_eof_observed = true;
                } else {
                    let payload_str = trimmed
                        .strip_prefix("data:")
                        .map(str::trim)
                        .unwrap_or(trimmed);
                    let ev_info =
                        parse_sse_event(protocol, current_event.as_deref(), payload_str);
                    if ev_info.protocol_eof {
                        protocol_eof_observed = true;
                    }
                    if let Some(u) = ev_info.usage {
                        reported_tokens = Some(reported_tokens.map_or(u, |prev| prev.max(u)));
                    }
                    if let Some(txt) = ev_info.text {
                        if !txt.is_empty() {
                            let now_ms = started.elapsed().as_millis() as u64;
                            events.push((now_ms.max(1), estimate_chunk_tokens(&txt)));
                        }
                    }
                }
            }
        }

        let total_ms = started.elapsed().as_millis() as u64;
        if timed_out {
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                RoundCompletionStatus::Timeout,
            );
        }
        if let Some(read_err) = stream_read_error {
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                RoundCompletionStatus::PartialStream {
                    reason: Some(if events.is_empty() {
                        format!("流式读取中断：{}", read_err)
                    } else {
                        format!(
                            "流式读取中断（已接收 {} 个输出块，不参与排行）：{}",
                            events.len(),
                            read_err
                        )
                    }),
                },
            );
        }
        if !events.is_empty() || reported_tokens.unwrap_or(0) > 0 || protocol_eof_observed {
            let status = if protocol_eof_observed {
                RoundCompletionStatus::CompleteStream
            } else {
                RoundCompletionStatus::PartialStream {
                    reason: Some(format!(
                        "流式连接已关闭但未观察到协议结束信号（已接收 {} 个输出块，不参与排行）",
                        events.len()
                    )),
                }
            };
            return compute_round_speed_metrics_with_status(
                round,
                total_ms,
                &events,
                reported_tokens,
                status,
            );
        }
        last_err = Some("stream_empty".into());
        break;
    }

    // Graceful fallback to non-streaming single-shot probe when SSE is unsupported or empty.
    if matches!(
        last_err.as_deref(),
        Some("stream_unsupported") | Some("stream_empty")
    ) {
        if let Ok(outcome) = send_llm_probe(
            client,
            protocol,
            base_url,
            api_key,
            model,
            SPEED_TEST_PROMPT,
            max_tokens,
            None,
            false,
            false,
        )
        .await
        {
            let tokens = outcome
                .completion_tokens
                .map(|n| n as u32)
                .filter(|&n| n > 0)
                .or_else(|| {
                    let est = estimate_chunk_tokens(&outcome.text);
                    (est > 0).then_some(est)
                });
            return compute_round_speed_metrics_with_status(
                round,
                outcome.latency_ms,
                &[],
                tokens,
                RoundCompletionStatus::NonStream,
            );
        }
    }

    let err_msg = last_err.unwrap_or_else(|| "测速请求失败".into());
    SpeedRoundResult {
        round,
        sample_kind: "failed".into(),
        protocol_eof_observed: false,
        sample_count: 0,
        ttft_ms: None,
        total_ms: 0,
        decode_ms: None,
        output_tokens: 0,
        decode_tps: None,
        peak_tps: None,
        tpot_ms: None,
        itl_jitter_ms: None,
        max_stutter_ms: None,
        overall_tps: None,
        grade: None,
        unrated_reason: Some(err_msg.clone()),
        rankable: false,
        timeline: Vec::new(),
        error: Some(err_msg),
    }
}

fn extract_non_stream_text_and_usage(protocol: &str, v: &Value) -> (String, Option<u32>) {
    match protocol {
        "anthropic" => {
            let mut text = String::new();
            if let Some(arr) = v.get("content").and_then(|c| c.as_array()) {
                for blk in arr {
                    if let Some(t) = blk.get("text").and_then(|s| s.as_str()) {
                        text.push_str(t);
                    }
                }
            }
            let usage = v
                .pointer("/usage/output_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            (text, usage)
        }
        "gemini" => {
            let mut text = String::new();
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(|s| s.as_str()) {
                        text.push_str(t);
                    }
                }
            }
            let cand = v
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let thoughts = v
                .pointer("/usageMetadata/thoughtsTokenCount")
                .and_then(|n| n.as_u64())
                .unwrap_or(0);
            let usage = if cand + thoughts > 0 {
                Some((cand + thoughts) as u32)
            } else {
                None
            };
            (text, usage)
        }
        _ => {
            let text = v
                .pointer("/choices/0/message/content")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let usage = v
                .pointer("/usage/completion_tokens")
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            (text, usage)
        }
    }
}

/// Runs a real streaming LLM speed test (1..=3 rounds) measuring TTFT, Decode TPS (excluding TTFT),
/// TPOT, ITL jitter, max stutter, and 1-second sliding window TPS timeline.
pub async fn run_speed_test(req: SpeedTestRequest) -> Result<SpeedTestReport, AppError> {
    let raw_proto = req.protocol.trim().to_ascii_lowercase();
    let want_auto_proto = raw_proto.is_empty() || raw_proto == "auto";
    let requested_raw = req.model.trim().to_string();

    let mut base_url = clean_relay_base_url(&req.base_url);
    let mut resolved_key = req.api_key.clone().unwrap_or_default().trim().to_string();
    if let Some(ref eid) = req.endpoint_id {
        if let Some(found) = discover_endpoints_internal()
            .into_iter()
            .find(|e| e.info.id == *eid)
        {
            let same_host = should_inject_saved_relay_key(&req.base_url, &found.info.base_url);
            if base_url.is_empty() {
                base_url = clean_relay_base_url(&found.info.base_url);
            }
            if resolved_key.is_empty() && same_host {
                resolved_key = found.raw_key;
            }
        }
    }

    let mut protocol: &'static str = match raw_proto.as_str() {
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        "openai" => "openai",
        _ => infer_protocol_candidates("auto", &base_url, &resolved_key, &requested_raw)[0],
    };

    if base_url.is_empty() {
        base_url = match protocol {
            "anthropic" => "https://api.anthropic.com".to_string(),
            "gemini" => "https://generativelanguage.googleapis.com".to_string(),
            _ => "https://api.openai.com/v1".to_string(),
        };
    }

    let mut model = requested_raw;
    if want_auto_proto || model.is_empty() || model.eq_ignore_ascii_case("auto") {
        let resp = list_endpoint_models_with_proxy(
            EndpointModelsRequest {
                protocol: if want_auto_proto {
                    "auto".to_string()
                } else {
                    protocol.to_string()
                },
                base_url: base_url.clone(),
                api_key: Some(resolved_key.clone()).filter(|k| !k.is_empty()),
                endpoint_id: req.endpoint_id.clone(),
            },
            req.proxy_mode
                .as_ref()
                .unwrap_or(&lingo_core::ProxyMode::Auto),
        )
        .await?;
        if want_auto_proto {
            if let Some(det) = resp.detected_protocol.as_deref() {
                protocol = match det {
                    "anthropic" => "anthropic",
                    "gemini" => "gemini",
                    _ => "openai",
                };
            }
        }
        if model.is_empty() || model.eq_ignore_ascii_case("auto") {
            match resp.models.first().cloned() {
                Some(picked) => model = picked,
                None => {
                    return Err(AppError::Config(
                        "无法自动选择测速模型：请先手动填写模型名称".into(),
                    ))
                }
            }
        }
    }

    let rounds_requested = req.rounds.unwrap_or(1).clamp(1, 3);
    let max_tokens = req.max_tokens.unwrap_or(160).clamp(32, 1024);
    let host_hint = extract_host_hint(&base_url);

    let mut client = build_probe_client_with_proxy(
        protocol,
        &base_url,
        Duration::from_secs(45),
        req.proxy_mode.as_ref(),
    )?;

    let mut rounds: Vec<SpeedRoundResult> = Vec::with_capacity(rounds_requested as usize);
    for round_idx in 1..=rounds_requested {
        let mut res = run_single_speed_round(
            &client,
            protocol,
            &base_url,
            &resolved_key,
            &model,
            max_tokens,
            round_idx,
        )
        .await;

        // Protocol mismatch self-healing on round 1.
        if round_idx == 1 {
            if let Some(ref err) = res.error {
                let lower = err.to_ascii_lowercase();
                let alt_proto = if protocol == "openai"
                    && (lower.contains("/v1/messages") || lower.contains("anthropic"))
                {
                    Some("anthropic")
                } else if protocol == "anthropic"
                    && (lower.contains("/chat/completions") || lower.contains("openai"))
                {
                    Some("openai")
                } else {
                    None
                };
                if let Some(next_proto) = alt_proto {
                    if let Ok(next_client) = build_probe_client_with_proxy(
                        next_proto,
                        &base_url,
                        Duration::from_secs(45),
                        req.proxy_mode.as_ref(),
                    ) {
                        let retry = run_single_speed_round(
                            &next_client,
                            next_proto,
                            &base_url,
                            &resolved_key,
                            &model,
                            max_tokens,
                            round_idx,
                        )
                        .await;
                        if retry.error.is_none() {
                            protocol = next_proto;
                            client = next_client;
                            res = retry;
                        }
                    }
                }
            }
        }
        rounds.push(res);
    }

    let report = aggregate_speed_test_report(
        protocol.to_string(),
        host_hint,
        model,
        rounds_requested,
        rounds,
    );
    let has_usable_result = report.rounds.iter().any(|r| {
        r.error.is_none()
            && (r.rankable
                || r.sample_kind == "non_stream"
                || r.sample_count > 0
                || r.output_tokens > 0)
    });
    if !has_usable_result {
        let first_err = report
            .rounds
            .first()
            .and_then(|r| r.error.clone().or_else(|| r.unrated_reason.clone()))
            .unwrap_or_else(|| "测速请求全部失败".into());
        return Err(AppError::Io(format!("流式测速失败：{}", first_err)));
    }
    Ok(report)
}
