//! 单一编译期渠道切换门面（`private-ext` 真实实现 vs 公开版零开销空壳）。
//!
//! 除 crate 根模块导出外，业务代码统一通过 `crate::ext::*` 访问私有扩展能力，
//! 禁止在业务文件中散落逐条 `#[cfg(feature = "private-ext")]`。

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
pub(crate) const IS_PERSONAL_CHANNEL: bool = cfg!(feature = "personal-gateways");

#[cfg(test)]
pub(crate) const IS_PRIVATE_EXT: bool = cfg!(feature = "private-ext");

#[cfg(feature = "private-ext")]
mod real;
#[cfg(feature = "private-ext")]
pub(crate) use real::*;

#[cfg(not(feature = "private-ext"))]
mod stub;
#[cfg(not(feature = "private-ext"))]
pub(crate) use stub::*;
