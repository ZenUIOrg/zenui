use std::fmt;

use crate::WriteError;

/// 用户闭包返回的错误；在 turn 边界进入 `TurnReport::errors`。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HandlerError {
    message: String,
}

impl HandlerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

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
    Ok,
    Err(HandlerError),
}

impl HandlerOutcome {
    pub const fn is_err(&self) -> bool {
        matches!(self, Self::Err(_))
    }

    pub const fn error(&self) -> Option<&HandlerError> {
        match self {
            Self::Ok => None,
            Self::Err(error) => Some(error),
        }
    }
}

/// 把 `()`、`Result<(), E>` 或 [`HandlerOutcome`] 归一为事件槽结果。
pub trait IntoHandlerOutcome {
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

/// 事件处理器尾值的成功载荷：`()` 在 turn 边界执行一次。
///
/// `WriteOp<T>` 的实现位于 runtime（它拥有写事务）；本 trait 只定义归一契约。
pub trait IntoHandlerPayload {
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
