//! 监控引擎外部用量数据源端口与共享明细 DTO（彻底消除 monitor -> webquota 反向耦合）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyClientModelRecord {
    pub date: String,
    #[serde(deserialize_with = "crate::monitor::deserialize_legacy_client_or_source")]
    pub client_id: String,
    pub model: String,
    #[serde(deserialize_with = "crate::monitor::deserialize_legacy_client_or_source")]
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    #[serde(deserialize_with = "crate::monitor::deserialize_legacy_client_or_source")]
    pub source: String,
}

/// 供 `MonitorEngine` 聚合的外部用量数据源抽象端口（由 `webquota` 等上层扩展模块实现）。
pub trait ExternalUsageSource: Send + Sync {
    fn to_daily_records(&self) -> Vec<DailyClientModelRecord>;
}
