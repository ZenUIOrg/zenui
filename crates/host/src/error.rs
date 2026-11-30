//! presenter 失败。

use std::fmt;

/// 宿主 presenter 的失败原因。
///
/// 消息供诊断保留；具体宿主把它映射为自己的错误类型。契约不携带 renderer
/// 或 runtime 的错误变体，因此实现方可以在任意宿主中复用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderError {
    message: String,
}

impl ProviderError {
    /// 用诊断消息构造错误。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// 失败的诊断消息。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}
