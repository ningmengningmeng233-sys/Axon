//! 兼容导出壳：可信环境（`env_shield`）真实实现已拆分并整体迁入 `src/ext/real/env_shield/`，
//! 对外 `crate::env_shield::*` 与 `lingoball_v2_lib::env_shield::*` 保持 100% 零破坏兼容。

pub use crate::ext::env_shield::*;
