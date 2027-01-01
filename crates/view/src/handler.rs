use std::fmt;

use zenui_core::model::StoreError;

use crate::WriteError;

/// 用户闭包返回的错误；在 turn 边界进入 `TurnReport::errors`。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HandlerError {
    message: String,
}

impl HandlerError {
    /// 用一条消息构造处理器错误；消息原样保留，`Display` 与
    /// [`HandlerError::message`] 返回同一文本。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// 原始错误消息；进入 turn 报告后仍保持同一文本。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for HandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HandlerError {}

impl From<WriteError> for HandlerError {
    fn from(error: WriteError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<StoreError> for HandlerError {
    fn from(error: StoreError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<&str> for HandlerError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<String> for HandlerError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// 事件槽的返回值；`Err` 停止本事件剩余 handler 与默认动作。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HandlerOutcome {
    /// 处理器成功；事件继续后续阶段与默认动作，除非 payload 的 flow 另有
    /// 决定。
    Ok,
    /// 处理器失败；在普通路由中停止本事件剩余处理器、传播阶段与默认动作，
    /// 错误进入 turn 报告。已提交的写入保留并继续 flush；焦点/失焦结算只
    /// 报告错误，不读取这个停止语义。
    Err(HandlerError),
}

impl HandlerOutcome {
    /// 是否为 [`HandlerOutcome::Err`]。
    pub const fn is_err(&self) -> bool {
        matches!(self, Self::Err(_))
    }

    /// 失败载荷；`Ok` 返回 `None`。
    pub const fn error(&self) -> Option<&HandlerError> {
        match self {
            Self::Ok => None,
            Self::Err(error) => Some(error),
        }
    }
}

/// 把 `()`、`Result<(), E>` 或 [`HandlerOutcome`] 归一为事件槽结果。
pub trait IntoHandlerOutcome {
    /// 把槽返回值归一；成功尾值经 [`IntoHandlerPayload`] 决定是否需要额外
    /// 步骤，`Err` 转为 [`HandlerError`]。
    fn into_handler_outcome(self) -> HandlerOutcome;
}

impl IntoHandlerOutcome for HandlerOutcome {
    fn into_handler_outcome(self) -> HandlerOutcome {
        self
    }
}

impl IntoHandlerOutcome for () {
    fn into_handler_outcome(self) -> HandlerOutcome {
        HandlerOutcome::Ok
    }
}

/// 事件处理器尾值的成功载荷：`()` 与 [`HandlerOutcome`] 在此结束。
pub trait IntoHandlerPayload {
    /// 把 `Result` 的成功尾值归一为槽结果。
    fn into_handler_outcome(self) -> HandlerOutcome;
}

impl IntoHandlerPayload for () {
    fn into_handler_outcome(self) -> HandlerOutcome {
        HandlerOutcome::Ok
    }
}

impl IntoHandlerPayload for HandlerOutcome {
    fn into_handler_outcome(self) -> HandlerOutcome {
        self
    }
}

impl<T, E> IntoHandlerOutcome for Result<T, E>
where
    T: IntoHandlerPayload,
    E: Into<HandlerError>,
{
    fn into_handler_outcome(self) -> HandlerOutcome {
        match self {
            Ok(value) => value.into_handler_outcome(),
            Err(error) => HandlerOutcome::Err(error.into()),
        }
    }
}
