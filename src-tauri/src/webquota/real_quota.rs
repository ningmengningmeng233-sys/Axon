use crate::config::{atomic_write_bytes, QuotaSourceMode};
use crate::webquota::client_tx::build_local_http_client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use tokio::sync::Mutex as AsyncMutex;

pub const QUOTA_MIN_INTERVAL_MS: u64 = 900_000;
pub const QUOTA_HOURLY_WINDOW_MS: u64 = 3_600_000;
pub const QUOTA_HOURLY_MAX: usize = 4;
pub const QUOTA_DEFAULT_429_BACKOFF_MS: u64 = 3_600_000;
pub const FREE_TIER_5H_CAPACITY: u64 = 600;
pub const FREE_TIER_7D_CAPACITY: u64 = 12_096;

const QUOTA_TRANSIENT_BACKOFF_MS: [u64; 3] = [15 * 60_000, 30 * 60_000, 60 * 60_000];

/// 跨模块共享套餐档位分组（与前端 IPC `'ultra' | 'pro' | 'free' | 'unknown'` 及防串号槽位对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccountTierGroup {
    Ultra,
    Pro,
    Free,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRealQuota {
    #[serde(alias = "accountId")]
    pub account_id: i64,
    #[serde(alias = "tierGroup")]
    pub tier_group: AccountTierGroup,
    #[serde(alias = "remain5hPct")]
    pub remain_5h_pct: Option<u8>,
    #[serde(alias = "remain5hText")]
    pub remain_5h_text: String,
    #[serde(alias = "remain7dPct")]
    pub remain_7d_pct: Option<u8>,
    #[serde(alias = "remain7dText")]
    pub remain_7d_text: String,
    pub credits: Option<u32>,
    #[serde(alias = "isStale")]
    pub is_stale: bool,
    #[serde(alias = "observedAtMs")]
    pub observed_at_ms: u64,
    #[serde(alias = "errorCode")]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuotaRateLedger {
    version: u32,
    #[serde(default)]
    last_attempt_ms: u64,
    #[serde(default)]
    last_success_ms: u64,
    #[serde(default)]
    attempts: Vec<u64>,
    #[serde(default)]
    backoff_until_ms: u64,
    #[serde(default)]
    consecutive_failures: u32,
    #[serde(default)]
    auth_halted: bool,
    #[serde(default)]
    endpoint_missing: bool,
}

impl Default for QuotaRateLedger {
    fn default() -> Self {
        Self {
            version: 1,
            last_attempt_ms: 0,
            last_success_ms: 0,
            attempts: Vec::new(),
            backoff_until_ms: 0,
            consecutive_failures: 0,
            auth_halted: false,
            endpoint_missing: false,
        }
    }
}

impl QuotaRateLedger {
    fn max_recorded_ms(&self) -> u64 {
        let max_att = self.attempts.iter().copied().max().unwrap_or(0);
        self.last_attempt_ms
            .max(self.last_success_ms)
            .max(max_att)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedRealQuotaEnvelope {
    version: u32,
    items: Vec<AccountRealQuota>,
}

/// 识别账号真实套餐档位：
/// - 容量命中 `600 / 12096` 或上游 `tier == 1` 强制优先判定为 `Free`（即使旧标签仍写着 `Ultra` 也能揪出掉级！）；
/// - 其次依据上游 `tier` 与标签区分 `Pro` / `Ultra`。
pub fn detect_account_tier_group(
    label: &str,
    upstream_tier: Option<i64>,
    cap_5h: Option<u64>,
    cap_7d: Option<u64>,
) -> AccountTierGroup {
    if (cap_5h == Some(FREE_TIER_5H_CAPACITY) && cap_7d == Some(FREE_TIER_7D_CAPACITY))
        || cap_7d == Some(FREE_TIER_7D_CAPACITY)
        || (cap_5h == Some(FREE_TIER_5H_CAPACITY) && cap_7d.is_none())
    {
        return AccountTierGroup::Free;
    }

    if let Some(t) = upstream_tier {
        if t == 1 {
            return AccountTierGroup::Free;
        }
        if t < 0 {
            return AccountTierGroup::Unknown;
        }
    }

    let lower = label.to_ascii_lowercase();
    if lower.contains("free") || label.contains("免费") {
        return AccountTierGroup::Free;
    }
    if lower.contains("pro") && !lower.contains("ultra") {
        return AccountTierGroup::Pro;
    }
    if lower.contains("ultra") {
        return AccountTierGroup::Ultra;
    }

    if let Some(t) = upstream_tier {
        if t == 2 {
            return AccountTierGroup::Pro;
        }
        if t > 2 {
            return AccountTierGroup::Ultra;
        }
    }

    if cap_5h.is_some() || cap_7d.is_some() {
        return AccountTierGroup::Ultra;
    }

    AccountTierGroup::Unknown
}

/// 将上游原始错误字符串脱敏映射为安全枚举码（严禁泄露邮箱、Cookie、Token 或路径）。
pub fn sanitize_quota_error_code(raw_err: &str) -> Option<String> {
    let trimmed = raw_err.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let code = if lower.contains("workspace") {
        "workspace_unsupported"
    } else if lower.contains("not signed in")
        || lower.contains("xsrf")
        || lower.contains("login")
        || lower.contains("cookie")
        || lower.contains("unauthorized")
    {
        "not_signed_in"
    } else if lower.contains("timeout") || lower.contains("deadline") {
        "timeout"
    } else if lower.contains("429") || lower.contains("quota") || lower.contains("rate") {
        "rate_limited"
    } else if lower.contains("proxy") {
        "proxy_error"
    } else {
        "account_fetch_failed"
    };
    Some(code.to_string())
}

/// 解析 HTTP `Retry-After` 响应头（秒数整数），返回毫秒退避时长。
pub fn parse_retry_after_ms(raw_header: Option<&str>) -> Option<u64> {
    let trimmed = raw_header?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        if secs > 0 {
            return Some(secs.saturating_mul(1_000));
        }
    }
    None
}

struct ParsedBucket {
    left_pct: Option<u8>,
    capacity: Option<u64>,
    text: String,
}

fn as_finite_f64(val: Option<&Value>) -> Option<f64> {
    val.and_then(|v| v.as_f64()).filter(|n| n.is_finite())
}

fn parse_quota_window_bucket(bucket: &Value, now_ms: u64) -> ParsedBucket {
    let Some(obj) = bucket.as_object() else {
        return ParsedBucket {
            left_pct: None,
            capacity: None,
            text: "--".to_string(),
        };
    };

    let resets_at_ms = as_finite_f64(obj.get("resets_at"))
        .filter(|&s| s > 0.0)
        .map(|s| (s * 1_000.0).round() as u64);
    if resets_at_ms.is_some_and(|r| now_ms >= r) {
        return ParsedBucket {
            left_pct: None,
            capacity: as_finite_f64(obj.get("capacity"))
                .filter(|&c| c > 0.0)
                .map(|c| c.round() as u64),
            text: "待刷新".to_string(),
        };
    }

    let capacity_f = as_finite_f64(obj.get("capacity")).filter(|&c| c > 0.0);
    let remaining_f = as_finite_f64(obj.get("remaining")).filter(|&r| r >= 0.0);
    let capacity_u64 = capacity_f.map(|c| c.round() as u64);

    let pct_f = if let Some(used_pct) = as_finite_f64(obj.get("used_percent")) {
        Some((100.0 - used_pct).clamp(0.0, 100.0))
    } else if let Some(used_ratio) = as_finite_f64(obj.get("used_ratio")) {
        Some((100.0 * (1.0 - used_ratio)).clamp(0.0, 100.0))
    } else if let Some(left_direct) =
        as_finite_f64(obj.get("left_pct").or_else(|| obj.get("remain_pct")))
    {
        Some(left_direct.clamp(0.0, 100.0))
    } else if let (Some(rem), Some(cap)) = (remaining_f, capacity_f) {
        Some((100.0 * (rem / cap)).clamp(0.0, 100.0))
    } else {
        None
    };

    let left_pct = pct_f.map(|p| p.round().clamp(0.0, 100.0) as u8);
    let text = match (left_pct, remaining_f, capacity_u64) {
        (Some(p), Some(rem), Some(cap)) => format!("{}% ({}/{})", p, rem.round() as u64, cap),
        (Some(p), _, _) => format!("{}%", p),
        _ => "--".to_string(),
    };

    ParsedBucket {
        left_pct,
        capacity: capacity_u64,
        text,
    }
}

pub struct RealQuotaGovernor {
    ledger_path: Option<PathBuf>,
    cache_path: Option<PathBuf>,
    op_lock: AsyncMutex<()>,
    ledger: RwLock<QuotaRateLedger>,
    cache: RwLock<BTreeMap<i64, AccountRealQuota>>,
    effective_source: RwLock<QuotaSourceMode>,
    http_client: reqwest::Client,
}

impl RealQuotaGovernor {
    /// 初始化真实额度节流器：仅只读加载已有磁盘账本与脱敏缓存，绝不在构造函数中创建目录或写入任何新文件。
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let ledger_path = data_dir
            .as_ref()
            .map(|d| d.join("webquota").join("quota_rate_ledger.json"));
        let cache_path = data_dir
            .as_ref()
            .map(|d| d.join("webquota").join("real_quota_cache.json"));

        let loaded_ledger = ledger_path
            .as_deref()
            .and_then(Self::read_ledger_from_disk)
            .unwrap_or_default();
        let initial_source = if loaded_ledger.endpoint_missing {
            QuotaSourceMode::Local
        } else {
            QuotaSourceMode::WebReal
        };
        let loaded_cache = cache_path
            .as_deref()
            .and_then(Self::read_cache_from_disk)
            .unwrap_or_default();

        let http_client = build_local_http_client(4, 15).unwrap_or_else(|_| {
            reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_default()
        });

        Self {
            ledger_path,
            cache_path,
            op_lock: AsyncMutex::new(()),
            ledger: RwLock::new(loaded_ledger),
            cache: RwLock::new(loaded_cache),
            effective_source: RwLock::new(initial_source),
            http_client,
        }
    }

    fn read_ledger_from_disk(path: &Path) -> Option<QuotaRateLedger> {
        if !path.is_file() {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let parsed: QuotaRateLedger = serde_json::from_slice(&bytes).ok()?;
        if parsed.version != 1 {
            return None;
        }
        Some(parsed)
    }

    fn read_cache_from_disk(path: &Path) -> Option<BTreeMap<i64, AccountRealQuota>> {
        if !path.is_file() {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let env: CachedRealQuotaEnvelope = serde_json::from_slice(&bytes).ok()?;
        if env.version != 1 {
            return None;
        }
        let mut map = BTreeMap::new();
        for item in env.items {
            map.insert(item.account_id, item);
        }
        Some(map)
    }

    fn persist_ledger(&self, ledger: &QuotaRateLedger) -> Result<(), String> {
        let Some(ref path) = self.ledger_path else {
            return Ok(());
        };
        let bytes = serde_json::to_vec_pretty(ledger)
            .map_err(|e| format!("序列化真实额度速率账本失败: {}", e))?;
        atomic_write_bytes(path, &bytes)
            .map_err(|e| format!("原子落盘真实额度速率账本失败: {}", e))
    }

    fn persist_cache(&self, map: &BTreeMap<i64, AccountRealQuota>) {
        let Some(ref path) = self.cache_path else {
            return;
        };
        let env = CachedRealQuotaEnvelope {
            version: 1,
            items: map.values().cloned().collect(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&env) {
            let _ = atomic_write_bytes(path, &bytes);
        }
    }

    fn mark_all_cached_stale(&self) {
        let mut guard = self.cache.write().unwrap_or_else(|p| p.into_inner());
        let mut changed = false;
        for entry in guard.values_mut() {
            if !entry.is_stale {
                entry.is_stale = true;
                changed = true;
            }
        }
        if changed {
            self.persist_cache(&guard);
        }
    }

    pub fn ledger_path(&self) -> Option<&Path> {
        self.ledger_path.as_deref()
    }

    pub fn effective_quota_source(&self) -> QuotaSourceMode {
        *self
            .effective_source
            .read()
            .unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_auth_halted(&self) -> bool {
        self.ledger
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .auth_halted
    }

    pub fn backoff_until_ms(&self) -> u64 {
        self.ledger
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .backoff_until_ms
    }

    pub fn reset_auth_halt(&self) {
        let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
        lg.auth_halted = false;
        lg.backoff_until_ms = 0;
        lg.consecutive_failures = 0;
        let _ = self.persist_ledger(&lg);
    }

    /// 无网络、零磁盘写入的只读缓存快照（供 `wq_snapshot` 直接使用，绝不被动触发上游请求）。
    pub fn cached_snapshot(&self) -> Vec<AccountRealQuota> {
        self.cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// 在严格遵守防封节流（面板可见、15 分钟冷却、每小时最多 4 次、前置原子落盘账本）的前提下刷新真实额度。
    pub async fn refresh_if_allowed(
        &self,
        gateway_base: &str,
        admin_token: &str,
        now_ms: u64,
        panel_visible: bool,
    ) -> Result<Vec<AccountRealQuota>, String> {
        // 面板隐藏时零后台请求、零磁盘写入
        if !panel_visible {
            return Ok(self.cached_snapshot());
        }

        let _guard = self.op_lock.lock().await;

        {
            // 若磁盘账本已被其他实例或重启前更新，先同步读取最新状态
            if let Some(ref lp) = self.ledger_path {
                if let Some(disk_ledger) = Self::read_ledger_from_disk(lp) {
                    let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
                    *lg = disk_ledger;
                    if lg.endpoint_missing {
                        *self
                            .effective_source
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) = QuotaSourceMode::Local;
                    }
                }
            }

            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            if lg.auth_halted {
                return Err("真实额度查询已因管理凭证鉴权失败（401/403）熔断停查".to_string());
            }
            if lg.endpoint_missing
                || *self
                    .effective_source
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    == QuotaSourceMode::Local
            {
                return Ok(self.cached_snapshot());
            }
            let max_rec = lg.max_recorded_ms();
            if max_rec > 0 && now_ms.saturating_add(1_000) < max_rec {
                return Err("检测到系统时钟回拨，已暂停真实额度查询以保护防封节流".to_string());
            }
            if lg.backoff_until_ms > now_ms {
                return Ok(self.cached_snapshot());
            }
            if lg.last_attempt_ms > 0
                && now_ms.saturating_sub(lg.last_attempt_ms) < QUOTA_MIN_INTERVAL_MS
            {
                return Ok(self.cached_snapshot());
            }

            let mut recent: Vec<u64> = lg
                .attempts
                .iter()
                .copied()
                .filter(|&t| {
                    t <= now_ms.saturating_add(1_000)
                        && now_ms.saturating_sub(t) < QUOTA_HOURLY_WINDOW_MS
                })
                .collect();
            recent.sort_unstable();
            if recent.len() >= QUOTA_HOURLY_MAX {
                return Ok(self.cached_snapshot());
            }

            // 铁律：发起上游 HTTP 请求【之前】先更新并原子落盘速率账本！
            recent.push(now_ms);
            lg.attempts = recent;
            lg.last_attempt_ms = now_ms;
            self.persist_ledger(&lg)?;
        }

        let clean_base = gateway_base.trim_end_matches('/');
        let url = format!("{}/admin/api/quota", clean_base);
        let mut req = self.http_client.get(&url);
        let trimmed_tok = admin_token.trim();
        if !trimmed_tok.is_empty() {
            req = req.header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", trimmed_tok),
            );
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(_) => {
                let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
                lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
                let idx = (lg.consecutive_failures.saturating_sub(1) as usize)
                    .min(QUOTA_TRANSIENT_BACKOFF_MS.len() - 1);
                lg.backoff_until_ms = now_ms.saturating_add(QUOTA_TRANSIENT_BACKOFF_MS[idx]);
                let _ = self.persist_ledger(&lg);
                self.mark_all_cached_stale();
                return Err("连接本地网关查询真实额度失败，已进入退避保护".to_string());
            }
        };

        let status = resp.status().as_u16();
        let retry_after_hdr = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);

        if status == 401 || status == 403 {
            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            lg.auth_halted = true;
            lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
            let _ = self.persist_ledger(&lg);
            self.mark_all_cached_stale();
            return Err(format!(
                "网关拒绝真实额度鉴权（HTTP {}），已熔断停查",
                status
            ));
        }

        if status == 404 {
            {
                let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
                lg.endpoint_missing = true;
                lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
                let _ = self.persist_ledger(&lg);
            }
            *self
                .effective_source
                .write()
                .unwrap_or_else(|p| p.into_inner()) = QuotaSourceMode::Local;
            self.mark_all_cached_stale();
            return Ok(self.cached_snapshot());
        }

        if status == 429 {
            let wait_ms = parse_retry_after_ms(retry_after_hdr.as_deref())
                .map(|ms| ms.max(QUOTA_MIN_INTERVAL_MS))
                .unwrap_or(QUOTA_DEFAULT_429_BACKOFF_MS);
            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
            lg.backoff_until_ms = now_ms.saturating_add(wait_ms);
            let _ = self.persist_ledger(&lg);
            self.mark_all_cached_stale();
            return Err("真实额度接口触发上游限流（HTTP 429），已按 Retry-After 退避".to_string());
        }

        if status != 200 {
            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
            let idx = (lg.consecutive_failures.saturating_sub(1) as usize)
                .min(QUOTA_TRANSIENT_BACKOFF_MS.len() - 1);
            lg.backoff_until_ms = now_ms.saturating_add(QUOTA_TRANSIENT_BACKOFF_MS[idx]);
            let _ = self.persist_ledger(&lg);
            self.mark_all_cached_stale();
            return Err(format!("真实额度接口返回异常状态（HTTP {}）", status));
        }

        let body_bytes = resp
            .bytes()
            .await
            .map_err(|_| "读取真实额度响应失败".to_string())?;
        let payload: Value = serde_json::from_slice(&body_bytes)
            .map_err(|_| "解析真实额度 JSON 失败".to_string())?;

        let Some(accounts_arr) = payload
            .get("accounts")
            .or_else(|| payload.get("items"))
            .and_then(|v| v.as_array())
        else {
            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            lg.consecutive_failures = lg.consecutive_failures.saturating_add(1);
            lg.backoff_until_ms = now_ms.saturating_add(QUOTA_TRANSIENT_BACKOFF_MS[0]);
            let _ = self.persist_ledger(&lg);
            self.mark_all_cached_stale();
            return Err("真实额度响应缺少 accounts 列表".to_string());
        };

        {
            let mut cache_map = self.cache.write().unwrap_or_else(|p| p.into_inner());
            let mut seen_ids = Vec::with_capacity(accounts_arr.len());

            for acc in accounts_arr {
                let Some(acc_obj) = acc.as_object() else {
                    continue;
                };
                let Some(account_id) = acc_obj.get("id").and_then(|v| v.as_i64()) else {
                    continue;
                };
                seen_ids.push(account_id);

                let label = acc_obj
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let upstream_tier = acc_obj.get("tier").and_then(|v| v.as_i64());
                let sanitized_err = acc_obj
                    .get("error")
                    .and_then(|v| v.as_str())
                    .and_then(sanitize_quota_error_code);

                if let Some(err_code) = sanitized_err {
                    // 单账号失败容错：若存在旧有效桶，保留旧 5h/7d 数据并置 is_stale = true
                    if let Some(prev) = cache_map.get_mut(&account_id) {
                        prev.is_stale = true;
                        prev.error_code = Some(err_code);
                    } else {
                        let tier_group =
                            detect_account_tier_group(label, upstream_tier, None, None);
                        cache_map.insert(
                            account_id,
                            AccountRealQuota {
                                account_id,
                                tier_group,
                                remain_5h_pct: None,
                                remain_5h_text: "--".to_string(),
                                remain_7d_pct: None,
                                remain_7d_text: "--".to_string(),
                                credits: None,
                                is_stale: true,
                                observed_at_ms: now_ms,
                                error_code: Some(err_code),
                            },
                        );
                    }
                    continue;
                }

                let mut parsed_5h = ParsedBucket {
                    left_pct: None,
                    capacity: None,
                    text: "--".to_string(),
                };
                let mut parsed_7d = ParsedBucket {
                    left_pct: None,
                    capacity: None,
                    text: "--".to_string(),
                };
                let mut overage_credits: Option<u32> = acc_obj
                    .get("credits")
                    .and_then(|v| v.as_u64())
                    .map(|c| c.min(u32::MAX as u64) as u32);

                if let Some(buckets) = acc_obj.get("buckets").and_then(|v| v.as_array()) {
                    for b in buckets {
                        let win = b
                            .get("window")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        match win {
                            "5h" | "five_hour" | "5_hour" => {
                                parsed_5h = parse_quota_window_bucket(b, now_ms);
                            }
                            "weekly" | "7d" | "week" => {
                                parsed_7d = parse_quota_window_bucket(b, now_ms);
                            }
                            "overage_credits" | "credits" => {
                                if let Some(rem) = as_finite_f64(b.get("remaining")) {
                                    if rem >= 0.0 {
                                        overage_credits =
                                            Some((rem.round() as u64).min(u32::MAX as u64) as u32);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }

                let tier_group = detect_account_tier_group(
                    label,
                    upstream_tier,
                    parsed_5h.capacity,
                    parsed_7d.capacity,
                );

                cache_map.insert(
                    account_id,
                    AccountRealQuota {
                        account_id,
                        tier_group,
                        remain_5h_pct: parsed_5h.left_pct,
                        remain_5h_text: parsed_5h.text,
                        remain_7d_pct: parsed_7d.left_pct,
                        remain_7d_text: parsed_7d.text,
                        credits: overage_credits,
                        is_stale: false,
                        observed_at_ms: now_ms,
                        error_code: None,
                    },
                );
            }

            // 本批次未返回的旧缓存账号标记为 stale
            for (&cid, entry) in cache_map.iter_mut() {
                if !seen_ids.contains(&cid) {
                    entry.is_stale = true;
                }
            }

            self.persist_cache(&cache_map);
        }

        {
            let mut lg = self.ledger.write().unwrap_or_else(|p| p.into_inner());
            lg.last_success_ms = now_ms;
            lg.consecutive_failures = 0;
            lg.backoff_until_ms = 0;
            lg.auth_halted = false;
            lg.endpoint_missing = false;
            let _ = self.persist_ledger(&lg);
        }

        Ok(self.cached_snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State as AxumState,
        http::{header, StatusCode},
        response::IntoResponse,
        routing::get,
        Json, Router,
    };
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn governor_enforces_15min_cooldown_hourly_max_4_and_skips_when_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_file = dir.path().join("webquota").join("quota_rate_ledger.json");
        let ledger_for_srv: PathBuf = ledger_file.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let app = Router::new().route(
            "/admin/api/quota",
            get(move || {
                let lf = ledger_for_srv.clone();
                let h = Arc::clone(&hits_srv);
                async move {
                    let cur = h.fetch_add(1, Ordering::SeqCst) + 1;
                    // Verify ledger was ALREADY persisted to disk BEFORE upstream responded!
                    let raw = std::fs::read_to_string(&lf)
                        .expect("rate ledger must exist on disk BEFORE HTTP request completes");
                    let parsed: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(parsed["attempts"].as_array().unwrap().len(), cur);
                    Json(json!({
                        "now": 1_800_000_000,
                        "accounts": [{
                            "id": 1,
                            "label": "Ultra#1",
                            "tier": 3,
                            "buckets": [
                                {"window": "5h", "used_percent": 12.0},
                                {"window": "weekly", "used_percent": 9.0}
                            ]
                        }]
                    }))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let gov = RealQuotaGovernor::new(Some(dir.path().to_path_buf()));
        let base = format!("http://{}", addr);
        let t0: u64 = 1_800_000_000_000;

        // 1) Hidden panel -> zero upstream requests, zero ledger file written
        let hidden_res = gov
            .refresh_if_allowed(&base, "adm-tok", t0, false)
            .await
            .unwrap();
        assert!(hidden_res.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!ledger_file.exists());

        // 2) First visible call -> hits upstream once (attempt 1 at t0)
        let r1 = gov
            .refresh_if_allowed(&base, "adm-tok", t0, true)
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].remain_5h_pct, Some(88));
        assert_eq!(r1[0].remain_7d_pct, Some(91));

        // 3) Call within 15 min (t0 + 899_999 ms) -> throttled, zero extra HTTP request
        let _ = gov
            .refresh_if_allowed(&base, "adm-tok", t0 + 899_999, true)
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // 4) Attempts 2, 3, 4 spaced by 15 min (t0 + 15m, +30m, +45m) -> allowed up to 4/hour
        for step in 1..=3u64 {
            let _ = gov
                .refresh_if_allowed(&base, "adm-tok", t0 + step * QUOTA_MIN_INTERVAL_MS, true)
                .await
                .unwrap();
        }
        assert_eq!(hits.load(Ordering::SeqCst), 4);

        // 5) Independent hourly_max_4 check across restart (4 prior attempts in last 40m, >15m since last):
        let dir_hourly = tempfile::tempdir().unwrap();
        let seeded_ledger = dir_hourly
            .path()
            .join("webquota")
            .join("quota_rate_ledger.json");
        std::fs::create_dir_all(seeded_ledger.parent().unwrap()).unwrap();
        std::fs::write(
            &seeded_ledger,
            serde_json::to_vec(&json!({
                "version": 1,
                "last_attempt_ms": t0 + 1_800_000,
                "last_success_ms": t0 + 1_800_000,
                "attempts": [t0, t0 + 600_000, t0 + 1_200_000, t0 + 1_800_000],
                "backoff_until_ms": 0,
                "consecutive_failures": 0,
                "auth_halted": false,
                "endpoint_missing": false
            }))
            .unwrap(),
        )
        .unwrap();
        let gov_hourly = RealQuotaGovernor::new(Some(dir_hourly.path().to_path_buf()));
        // At t0 + 2_800_000: 1_000_000 ms (> 15m) since last_attempt, but 4 attempts still inside 1h window!
        let _ = gov_hourly
            .refresh_if_allowed(&base, "adm-tok", t0 + 2_800_000, true)
            .await
            .unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            4,
            "hourly max 4 must block 5th call within 3600s even after 15m cooldown"
        );

        // Reload original governor from disk -> cached_snapshot preserved without network!
        let reloaded = RealQuotaGovernor::new(Some(dir.path().to_path_buf()));
        assert_eq!(reloaded.cached_snapshot().len(), 1);
        assert_eq!(reloaded.cached_snapshot()[0].remain_5h_pct, Some(88));
        assert_eq!(hits.load(Ordering::SeqCst), 4);

        srv.abort();
    }

    #[tokio::test]
    async fn governor_halts_on_401_falls_back_local_on_404_and_respects_429_retry_after() {
        #[derive(Clone)]
        struct ModeState {
            code: Arc<AtomicUsize>,
            hits: Arc<AtomicUsize>,
        }
        let st = ModeState {
            code: Arc::new(AtomicUsize::new(401)),
            hits: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route(
                "/admin/api/quota",
                get(|AxumState(s): AxumState<ModeState>| async move {
                    s.hits.fetch_add(1, Ordering::SeqCst);
                    match s.code.load(Ordering::SeqCst) {
                        401 => (StatusCode::UNAUTHORIZED, "unauthorized").into_response(),
                        404 => (StatusCode::NOT_FOUND, "not found").into_response(),
                        429 => (
                            StatusCode::TOO_MANY_REQUESTS,
                            [(header::RETRY_AFTER, "1800")],
                            "rate limited",
                        )
                            .into_response(),
                        _ => Json(json!({"accounts": []})).into_response(),
                    }
                }),
            )
            .with_state(st.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{}", addr);
        let t0: u64 = 1_800_000_000_000;

        // A) 401 -> auth_halted, subsequent call even 2 hours later sends 0 requests
        let d401 = tempfile::tempdir().unwrap();
        let g401 = RealQuotaGovernor::new(Some(d401.path().to_path_buf()));
        assert!(g401.refresh_if_allowed(&base, "bad", t0, true).await.is_err());
        assert!(g401.is_auth_halted());
        assert_eq!(st.hits.load(Ordering::SeqCst), 1);
        assert!(g401
            .refresh_if_allowed(&base, "bad", t0 + 7_200_000, true)
            .await
            .is_err());
        assert_eq!(st.hits.load(Ordering::SeqCst), 1);

        // B) 404 -> falls back to QuotaSourceMode::Local, subsequent call sends 0 requests
        st.code.store(404, Ordering::SeqCst);
        let d404 = tempfile::tempdir().unwrap();
        let g404 = RealQuotaGovernor::new(Some(d404.path().to_path_buf()));
        let _ = g404.refresh_if_allowed(&base, "tok", t0, true).await.unwrap();
        assert_eq!(g404.effective_quota_source(), QuotaSourceMode::Local);
        assert_eq!(st.hits.load(Ordering::SeqCst), 2);
        let _ = g404
            .refresh_if_allowed(&base, "tok", t0 + 7_200_000, true)
            .await
            .unwrap();
        assert_eq!(st.hits.load(Ordering::SeqCst), 2);

        // C) 429 with Retry-After: 1800 -> skips at +20min (1200s), resumes at +31min (1860s)
        st.code.store(429, Ordering::SeqCst);
        let d429 = tempfile::tempdir().unwrap();
        let g429 = RealQuotaGovernor::new(Some(d429.path().to_path_buf()));
        assert!(g429.refresh_if_allowed(&base, "tok", t0, true).await.is_err());
        assert_eq!(st.hits.load(Ordering::SeqCst), 3);

        st.code.store(200, Ordering::SeqCst);
        let _ = g429
            .refresh_if_allowed(&base, "tok", t0 + 1_200_000, true)
            .await;
        assert_eq!(
            st.hits.load(Ordering::SeqCst),
            3,
            "must respect 1800s Retry-After even after 15m min interval"
        );
        let ok_after = g429
            .refresh_if_allowed(&base, "tok", t0 + 1_860_000, true)
            .await
            .unwrap();
        assert!(ok_after.is_empty());
        assert_eq!(st.hits.load(Ordering::SeqCst), 4);

        srv.abort();
    }

    #[tokio::test]
    async fn partial_account_failure_preserves_previous_buckets_as_stale_and_detects_free_tier() {
        let round = Arc::new(AtomicUsize::new(0));
        let round_srv = Arc::clone(&round);
        let app = Router::new().route(
            "/admin/api/quota",
            get(move || {
                let r = round_srv.fetch_add(1, Ordering::SeqCst);
                async move {
                    if r == 0 {
                        Json(json!({
                            "now": 1_800_000_000,
                            "accounts": [
                                {
                                    "id": 1,
                                    "label": "主力 Ultra",
                                    "tier": 3,
                                    "buckets": [
                                        {"window": "5h", "remaining": 2100, "capacity": 2400},
                                        {"window": "weekly", "used_percent": 10.0},
                                        {"window": "overage_credits", "remaining": 500}
                                    ]
                                },
                                {
                                    "id": 2,
                                    "label": "曾经是 Ultra#2 但已掉级",
                                    "buckets": [
                                        {"window": "5h", "remaining": 540, "capacity": 600},
                                        {"window": "weekly", "remaining": 10886, "capacity": 12096}
                                    ]
                                }
                            ]
                        }))
                    } else {
                        Json(json!({
                            "now": 1_800_001_000,
                            "accounts": [
                                {
                                    "id": 1,
                                    "label": "主力 Ultra",
                                    "error": "not signed in for secret_user@gmail.com cookie=1PSID_XYZ"
                                },
                                {
                                    "id": 2,
                                    "label": "曾经是 Ultra#2 但已掉级",
                                    "buckets": [
                                        {"window": "5h", "remaining": 300, "capacity": 600},
                                        {"window": "weekly", "remaining": 6048, "capacity": 12096}
                                    ]
                                }
                            ]
                        }))
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let gov = RealQuotaGovernor::new(Some(dir.path().to_path_buf()));
        let base = format!("http://{}", addr);
        let t0: u64 = 1_800_000_000_000;

        // Round 1: both accounts succeed; account #2 (600 / 12096) detected as Free!
        let snap1 = gov
            .refresh_if_allowed(&base, "adm", t0, true)
            .await
            .unwrap();
        assert_eq!(snap1.len(), 2);
        let acc1 = snap1.iter().find(|a| a.account_id == 1).unwrap();
        assert_eq!(acc1.tier_group, AccountTierGroup::Ultra);
        assert_eq!(acc1.remain_5h_pct, Some(88));
        assert_eq!(acc1.remain_7d_pct, Some(90));
        assert_eq!(acc1.credits, Some(500));
        assert!(!acc1.is_stale);

        let acc2 = snap1.iter().find(|a| a.account_id == 2).unwrap();
        assert_eq!(
            acc2.tier_group,
            AccountTierGroup::Free,
            "600 / 12096 capacity MUST be detected as Free tier even if label says Ultra"
        );
        assert_eq!(acc2.remain_5h_pct, Some(90));
        assert_eq!(acc2.remain_7d_pct, Some(90));

        // Round 2 (+16 min): account #1 errors -> preserves previous 5h/7d buckets with is_stale=true & sanitized error_code
        let snap2 = gov
            .refresh_if_allowed(&base, "adm", t0 + 960_000, true)
            .await
            .unwrap();
        let acc1_stale = snap2.iter().find(|a| a.account_id == 1).unwrap();
        assert!(acc1_stale.is_stale);
        assert_eq!(acc1_stale.remain_5h_pct, Some(88));
        assert_eq!(acc1_stale.remain_7d_pct, Some(90));
        assert_eq!(acc1_stale.credits, Some(500));
        assert_eq!(acc1_stale.error_code.as_deref(), Some("not_signed_in"));
        let serialized = serde_json::to_string(&snap2).unwrap();
        assert!(!serialized.contains("secret_user@gmail.com"));
        assert!(!serialized.contains("1PSID_XYZ"));

        let acc2_fresh = snap2.iter().find(|a| a.account_id == 2).unwrap();
        assert!(!acc2_fresh.is_stale);
        assert_eq!(acc2_fresh.remain_5h_pct, Some(50));
        assert_eq!(acc2_fresh.remain_7d_pct, Some(50));

        srv.abort();
    }
}
