//! 零业务依赖的底层基础设施层（子进程与 CLI 发现、网卡/IP 纯判定、统一 HTTP 与代理工厂、时间戳与安全二进制下载）。

pub mod download;
pub mod exec;
pub mod http;
pub mod net;
pub mod time;
