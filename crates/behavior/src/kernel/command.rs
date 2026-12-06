//! 标准应用命令词表与执行 seam。
//!
//! 行为把意图表达成 [`Command`]，组件适配器决定如何落地。目标类型 `T` 由
//! 行为选择：生产行为通常用 `ElementRef`，测试用可比较的句柄。命令本身不带
//! 平台类型；执行能力由 [`CommandTarget`] 提供。
//!
//! 计时器不是应用命令：`SetTimer`/`CancelTimer` 由行为过渡返回
//! [`TimerCommand`](super::TimerCommand)，host 自己结算。词表里列出的命令
//! 只有 runtime 已有平台中立能力的那部分可以执行；其余在
//! [`CommandTarget`] 的默认实现里返回 [`CommandError::Unsupported`]，不会
//! 被静默丢弃。

use std::fmt;

use zenui_runtime::{ElementRef, ElementRefError};

use super::change::ChangeReason;

/// 命令类别；用于诊断、测试断言与“不支持”错误载荷。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum CommandKind {
    /// 激活目标。
    Activate,
    /// 把焦点移到目标。
    Focus,
    /// 打开目标（popup/overlay 等内容宿主）。
    Open,
    /// 关闭目标。
    Close,
    /// 在目标上选择一项。
    Select,
    /// 把目标滚动到视口内。
    ScrollIntoView,
    /// 把指针按下序列捕获到目标。
    CapturePointer,
    /// 释放目标的指针捕获。
    ReleasePointer,
    /// 关闭目标所在的 overlay。
    Dismiss,
}

impl CommandKind {
    /// 稳定的小写名称；用于日志与错误文本。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Activate => "activate",
            Self::Focus => "focus",
            Self::Open => "open",
            Self::Close => "close",
            Self::Select => "select",
            Self::ScrollIntoView => "scroll-into-view",
            Self::CapturePointer => "capture-pointer",
            Self::ReleasePointer => "release-pointer",
            Self::Dismiss => "dismiss",
        }
    }
}

impl fmt::Display for CommandKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// 标准应用命令。
///
/// `T` 是命令目标；行为在构造时拿到目标并在过渡里原样放进命令。选择等带
/// 参数的命令把参数与目标分开，适配器不需要解析状态。
///
/// 表示一次变化的命令（激活、打开、关闭、选择、dismiss）携带
/// [`ChangeReason`]：行为知道为什么，适配器据此与输入来源合成
/// [`ChangeDetails`](super::ChangeDetails)。焦点、滚动与指针捕获是效果而不是
/// 变化，不带原因。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Command<T> {
    /// 激活目标：指针 click/tap 或键盘 Enter/Space 的语义动作。
    Activate {
        /// 被激活的目标。
        target: T,
        /// 这次激活的原因。
        reason: ChangeReason,
    },
    /// 把焦点移到目标。
    Focus(T),
    /// 打开目标。
    Open {
        /// 被打开的目标。
        target: T,
        /// 这次打开的原因。
        reason: ChangeReason,
    },
    /// 关闭目标。
    Close {
        /// 被关闭的目标。
        target: T,
        /// 这次关闭的原因。
        reason: ChangeReason,
    },
    /// 选择目标中的第 `index` 项。
    Select {
        /// 选择发生在其上的容器或控件。
        target: T,
        /// 从零开始的项下标。
        index: usize,
        /// 这次选择的原因。
        reason: ChangeReason,
    },
    /// 把目标滚动到视口内。
    ScrollIntoView(T),
    /// 捕获当前指针序列到目标。
    CapturePointer(T),
    /// 释放目标的指针捕获。
    ReleasePointer(T),
    /// 关闭目标所在的 overlay。
    Dismiss {
        /// 被关闭的 overlay 目标。
        target: T,
        /// 这次关闭的原因。
        reason: ChangeReason,
    },
}

impl<T> Command<T> {
    /// 命令类别。
    pub fn kind(&self) -> CommandKind {
        match self {
            Self::Activate { .. } => CommandKind::Activate,
            Self::Focus(_) => CommandKind::Focus,
            Self::Open { .. } => CommandKind::Open,
            Self::Close { .. } => CommandKind::Close,
            Self::Select { .. } => CommandKind::Select,
            Self::ScrollIntoView(_) => CommandKind::ScrollIntoView,
            Self::CapturePointer(_) => CommandKind::CapturePointer,
            Self::ReleasePointer(_) => CommandKind::ReleasePointer,
            Self::Dismiss { .. } => CommandKind::Dismiss,
        }
    }

    /// 命令目标。
    pub fn target(&self) -> &T {
        match self {
            Self::Activate { target, .. }
            | Self::Open { target, .. }
            | Self::Close { target, .. }
            | Self::Dismiss { target, .. }
            | Self::Select { target, .. } => target,
            Self::Focus(target)
            | Self::ScrollIntoView(target)
            | Self::CapturePointer(target)
            | Self::ReleasePointer(target) => target,
        }
    }

    /// 这条命令表示的变化的原因；效果类命令没有原因。
    pub const fn reason(&self) -> Option<ChangeReason> {
        match self {
            Self::Activate { reason, .. }
            | Self::Open { reason, .. }
            | Self::Close { reason, .. }
            | Self::Select { reason, .. }
            | Self::Dismiss { reason, .. } => Some(*reason),
            Self::Focus(_)
            | Self::ScrollIntoView(_)
            | Self::CapturePointer(_)
            | Self::ReleasePointer(_) => None,
        }
    }

    /// 把命令交给目标执行。
    ///
    /// 能力以目标为准：目标没有实现的命令返回
    /// [`CommandError::Unsupported`]，不会按相邻元素或默认值替代。
    ///
    /// # Errors
    ///
    /// 目标拒绝或运行时能力失败时返回 [`CommandError`]。
    pub fn apply(self) -> Result<(), CommandError>
    where
        T: CommandTarget,
    {
        match self {
            Self::Activate { target, .. } => target.activate(),
            Self::Focus(target) => target.focus(),
            Self::Open { target, .. } => target.open(),
            Self::Close { target, .. } => target.close(),
            Self::Select { target, index, .. } => target.select(index),
            Self::ScrollIntoView(target) => target.scroll_into_view(),
            Self::CapturePointer(target) => target.capture_pointer(),
            Self::ReleasePointer(target) => target.release_pointer(),
            Self::Dismiss { target, .. } => target.dismiss(),
        }
    }
}

/// 命令目标的执行能力。
///
/// 默认实现把没有平台中立能力的命令报告为
/// [`CommandError::Unsupported`]；适配器只覆盖自己真正支持的方法。这样
/// “命令存在但落不了地”是显式错误，而不是静默无操作。
pub trait CommandTarget {
    /// 激活目标。
    ///
    /// 激活是应用语义：元素引用没有平台中立的激活能力，该命令由组件
    /// 适配器落到业务回调或运行时 click 路由；默认实现显式报告不支持。
    fn activate(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Activate))
    }

    /// 把焦点移到目标。
    fn focus(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Focus))
    }

    /// 打开目标。
    fn open(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Open))
    }

    /// 关闭目标。
    fn close(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Close))
    }

    /// 选择目标中的第 `index` 项。
    fn select(&self, _index: usize) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Select))
    }

    /// 把目标滚动到视口内。
    fn scroll_into_view(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::ScrollIntoView))
    }

    /// 捕获当前指针序列到目标。
    fn capture_pointer(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::CapturePointer))
    }

    /// 释放目标的指针捕获。
    fn release_pointer(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::ReleasePointer))
    }

    /// 关闭目标所在的 overlay。
    fn dismiss(&self) -> Result<(), CommandError> {
        Err(CommandError::Unsupported(CommandKind::Dismiss))
    }
}

/// 元素引用支持的命令。
///
/// 焦点、滚动、指针捕获与释放映射到 runtime 的既有元素引用能力；打开、
/// 关闭、选择、激活与 dismiss 没有平台中立的 runtime 命令，因此保留
/// [`CommandTarget`] 的默认实现，返回
/// [`CommandError::Unsupported`]。激活是组件语义（业务回调或 click 路由），
/// 由看到命令的适配器落脚；本层不新增第二套能力，也不静默跳过。
impl CommandTarget for ElementRef {
    fn focus(&self) -> Result<(), CommandError> {
        ElementRef::focus(*self).map_err(CommandError::Failed)
    }

    fn scroll_into_view(&self) -> Result<(), CommandError> {
        ElementRef::scroll_into_view(*self).map_err(CommandError::Failed)
    }

    fn capture_pointer(&self) -> Result<(), CommandError> {
        ElementRef::capture_pointer(*self).map_err(CommandError::Failed)
    }

    fn release_pointer(&self) -> Result<(), CommandError> {
        ElementRef::release_pointer(*self).map_err(CommandError::Failed)
    }
}

/// 命令执行失败。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CommandError {
    /// 目标没有该命令的平台中立能力；载荷是命令类别。
    Unsupported(CommandKind),
    /// 元素引用能力失败；载荷保留 runtime 的显式错误。
    Failed(ElementRefError),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(kind) => write!(f, "`{kind}` is not available for this target"),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed(error) => Some(error),
            Self::Unsupported(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Clone)]
    struct RecordingTarget {
        seen: Rc<RefCell<Vec<String>>>,
    }

    impl RecordingTarget {
        fn new() -> Self {
            Self {
                seen: Rc::new(RefCell::new(Vec::new())),
            }
        }

        fn record(&self, entry: impl Into<String>) -> Result<(), CommandError> {
            self.seen.borrow_mut().push(entry.into());
            Ok(())
        }
    }

    impl CommandTarget for RecordingTarget {
        fn activate(&self) -> Result<(), CommandError> {
            self.record("activate")
        }

        fn focus(&self) -> Result<(), CommandError> {
            self.record("focus")
        }

        fn select(&self, index: usize) -> Result<(), CommandError> {
            self.record(format!("select:{index}"))
        }
    }

    #[test]
    fn supported_commands_reach_the_target_in_order() {
        let target = RecordingTarget::new();
        Command::Activate {
            target: target.clone(),
            reason: ChangeReason::Press,
        }
        .apply()
        .expect("activate");
        Command::Focus(target.clone()).apply().expect("focus");
        Command::Select {
            target: target.clone(),
            index: 2,
            reason: ChangeReason::ItemPress,
        }
        .apply()
        .expect("select");
        assert_eq!(*target.seen.borrow(), vec!["activate", "focus", "select:2"]);
    }

    #[test]
    fn unsupported_commands_are_explicit() {
        let target = RecordingTarget::new();
        let error = Command::Open {
            target: target.clone(),
            reason: ChangeReason::TriggerPress,
        }
        .apply()
        .expect_err("open");
        assert_eq!(error, CommandError::Unsupported(CommandKind::Open));
        assert_eq!(
            Command::Dismiss {
                target: target.clone(),
                reason: ChangeReason::EscapeKey,
            }
            .apply(),
            Err(CommandError::Unsupported(CommandKind::Dismiss))
        );
        assert!(target.seen.borrow().is_empty());
    }

    #[test]
    fn activation_is_unsupported_by_default() {
        // 元素引用没有平台中立的激活能力：适配器必须自己落地激活，
        // 不能把应用语义偷偷变成元素命令。
        #[derive(Clone, Copy)]
        struct Bare;
        impl CommandTarget for Bare {}
        assert_eq!(
            Command::Activate {
                target: Bare,
                reason: ChangeReason::Press,
            }
            .apply(),
            Err(CommandError::Unsupported(CommandKind::Activate))
        );
        assert_eq!(CommandKind::Activate.label(), "activate");
    }

    #[test]
    fn kinds_and_targets_are_stable() {
        let target = RecordingTarget::new();
        let command = Command::ScrollIntoView(target);
        assert_eq!(command.kind(), CommandKind::ScrollIntoView);
        assert_eq!(command.kind().label(), "scroll-into-view");
        assert_eq!(command.kind().to_string(), "scroll-into-view");
        let command = Command::Select {
            target: 9_u8,
            index: 4,
            reason: ChangeReason::ListNavigation,
        };
        assert_eq!(command.kind(), CommandKind::Select);
        assert_eq!(*command.target(), 9);
    }

    #[test]
    fn only_change_commands_carry_a_reason() {
        let change = Command::Close {
            target: 1_u8,
            reason: ChangeReason::EscapeKey,
        };
        assert_eq!(change.reason(), Some(ChangeReason::EscapeKey));
        for effect in [
            Command::Focus(1_u8),
            Command::ScrollIntoView(1_u8),
            Command::CapturePointer(1_u8),
            Command::ReleasePointer(1_u8),
        ] {
            assert_eq!(effect.reason(), None, "{:?}", effect.kind());
        }
    }

    #[test]
    fn element_refs_are_command_targets() {
        fn assert_target<T: CommandTarget>() {}
        assert_target::<ElementRef>();
    }
}
