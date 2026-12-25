//! 统一 Unix 时间戳辅助函数（零业务依赖）。

use std::time::{SystemTime, UNIX_EPOCH};

/// 当前 UTC 时间戳（毫秒）。
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 当前 UTC 时间戳（秒）。
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_time_helpers_return_consistent_positive_timestamps() {
        let secs_before = now_unix_secs();
        let ms = now_unix_ms();
        let secs_after = now_unix_secs();
        assert!(ms > 1_700_000_000_000);
        assert!(secs_before <= ms / 1000);
        assert!(ms / 1000 <= secs_after);
    }
}
