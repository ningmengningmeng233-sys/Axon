pub mod config_gen;
pub mod mihomo_bin;
pub mod net_iface;
pub mod watchdog;

use crate::AppError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum EnvShieldError {
    #[error("未找到可用的真实物理网卡（当前仅检测到虚拟网卡或物理网络已断开），为防止流量落入本机 Clash TUN 套娃或直连泄露，已阻止通道启动")]
    NoPhysicalInterface,
    #[error("检测到本机已有活跃虚拟网卡（{0}），无法同时开启增强型 TUN 模式，请继续使用默认的独立端口防套娃模式")]
    ActiveTunConflict(String),
    #[error("链式代理存在环路：{0}")]
    DialerCycle(String),
    #[error("链式代理前置节点不存在：{0}")]
    DanglingDialerHop(String),
    #[error("出口地区受限或不匹配：{0}")]
    UnsupportedRegion(String),
    #[error("独立代理引擎校验失败：{0}")]
    BinaryVerifyFailed(String),
    #[error("环境防护读写或执行失败：{0}")]
    Io(String),
}

impl From<EnvShieldError> for AppError {
    fn from(err: EnvShieldError) -> Self {
        match err {
            EnvShieldError::NoPhysicalInterface
            | EnvShieldError::ActiveTunConflict(_)
            | EnvShieldError::DialerCycle(_)
            | EnvShieldError::DanglingDialerHop(_) => AppError::Config(err.to_string()),
            EnvShieldError::UnsupportedRegion(_) | EnvShieldError::BinaryVerifyFailed(_) => {
                AppError::Security(err.to_string())
            }
            EnvShieldError::Io(_) => AppError::Io(err.to_string()),
        }
    }
}
