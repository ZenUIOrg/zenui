//! popup 集成测试共用的小工具与词汇。

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::popup::{
    DismissReason, PopupChange, PopupConfig, PopupEvent, PopupId, PopupPhase, PopupStack,
    PopupUpdate,
};

/// 测试命令目标；生产行为使用 `ElementRef`。
pub type TestTarget = &'static str;
/// 测试 update。
pub type TestUpdate = PopupUpdate<TestTarget>;

/// 空栈。
pub fn stack() -> PopupStack<TestTarget> {
    PopupStack::new()
}

/// 注册并返回标识。
pub fn register(stack: &mut PopupStack<TestTarget>, config: PopupConfig<TestTarget>) -> PopupId {
    stack.register(config).expect("register the popup")
}

/// 无额外策略的配置。
pub fn panel(target: TestTarget) -> PopupConfig<TestTarget> {
    PopupConfig::new(target)
}

/// 打开意图。
pub fn request_open(stack: &mut PopupStack<TestTarget>, id: PopupId) -> TestUpdate {
    stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    })
}

/// 显式关闭意图。
pub fn request_close(stack: &mut PopupStack<TestTarget>, id: PopupId) -> TestUpdate {
    stack.apply(PopupEvent::RequestClose {
        id,
        reason: ChangeReason::Imperative,
    })
}

/// 受控同步。
pub fn set_open(stack: &mut PopupStack<TestTarget>, id: PopupId, open: bool) -> TestUpdate {
    stack.apply(PopupEvent::SetOpen {
        id,
        open,
        reason: ChangeReason::Imperative,
    })
}

/// 断言阶段。
pub fn assert_phase(stack: &PopupStack<TestTarget>, id: PopupId, phase: PopupPhase) {
    assert_eq!(stack.state(id), Some(phase), "phase of {}", id.value());
}

/// 打开命令。
pub fn open_command(target: TestTarget, reason: ChangeReason) -> Command<TestTarget> {
    Command::Open { target, reason }
}

/// 关闭命令。
pub fn close_command(target: TestTarget, reason: ChangeReason) -> Command<TestTarget> {
    Command::Close { target, reason }
}

/// 焦点命令。
pub fn focus_command(target: TestTarget) -> Command<TestTarget> {
    Command::Focus(target)
}

/// 关闭变化。
pub fn closed(id: PopupId, reason: DismissReason) -> PopupChange {
    PopupChange::Closed { id, reason }
}

/// 打开变化。
pub fn opened(id: PopupId) -> PopupChange {
    PopupChange::Opened { id }
}

/// 打开提案。
pub fn open_requested(id: PopupId) -> PopupChange {
    PopupChange::OpenRequested { id }
}

/// 关闭提案。
pub fn dismiss_requested(id: PopupId, reason: DismissReason) -> PopupChange {
    PopupChange::DismissRequested { id, reason }
}
