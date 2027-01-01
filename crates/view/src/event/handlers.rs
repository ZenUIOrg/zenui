//! 事件监听器构造器与同种事件链式合并。

use super::*;
use crate::{Attr, IntoHandlerOutcome};

/// 注册元素最近命中的 click 处理器；`consume` 停止后续捕获/冒泡与默认动作，
/// `prevent_default` 只跳过默认动作。
pub fn on_click<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 零参数 click 处理器：不接收 payload，因此不能控制传播或默认动作。
pub fn on_click0<R>(mut handler: impl FnMut() -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |_event| {
        handler().into_handler_outcome()
    })))
}

/// 注册捕获阶段 click 处理器；在从窗口根到命中节点的路径上运行，早于目标处理器。
pub fn on_click_capture<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 click 处理器；在从命中节点父级到窗口根的路径上运行，晚于目标处理器。
pub fn on_click_bubble<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册双击处理器；宿主报告 `click_count >= 2` 且常规 click 路由未停止时运行。
pub fn on_dblclick<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::DblClick(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 contextmenu 处理器；`consume` 停止后续捕获/冒泡与
/// 宿主默认，`prevent_default` 只跳过宿主默认。
pub fn on_contextmenu<R>(mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenu(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 contextmenu 处理器；在从窗口根到命中节点的路径上运行，
/// 早于目标处理器。
pub fn on_contextmenu_capture<R>(
    mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenuCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 contextmenu 处理器；在从命中节点父级到窗口根的路径上运行，
/// 晚于目标处理器。
pub fn on_contextmenu_bubble<R>(
    mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenuBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 text-input 编辑处理器；`value` 是编辑后的完整文本，caret/selection 移动不派发。
pub fn on_input<R>(mut handler: impl FnMut(&mut InputEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 兼容旧式的 `String` input 处理器；新代码应使用 [`InputEvent`]。
pub fn on_input_string<R>(mut handler: impl FnMut(String) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event.value().to_owned()).into_handler_outcome()
    })))
}

/// 兼容旧式的 `bool` change 处理器；新代码应使用 [`ChangeEvent`]。
pub fn on_change_bool<R>(mut handler: impl FnMut(bool) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event.proposed()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 focus 处理器；新代码应使用 `&mut FocusEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。焦点结算从不读取
/// flow（`fire_focus` 只看 handler 结果），`&mut FocusEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_focus with `&mut FocusEvent`; focus settlement reports errors only and never reads flow"
)]
pub fn on_focus_value<R>(mut handler: impl FnMut(FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 blur 处理器；新代码应使用 `&mut BlurEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。blur 结算从不读取
/// flow（`fire_blur` 只看 handler 结果），`&mut BlurEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_blur with `&mut BlurEvent`; blur settlement reports errors only and never reads flow"
)]
pub fn on_blur_value<R>(mut handler: impl FnMut(BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition start 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_start`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_start with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_start_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition update 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_update`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_update with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_update_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition end 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_end`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_end with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_end_value<R>(mut handler: impl FnMut(CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition cancel 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_cancel`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_cancel with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_cancel_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 注册布尔控件 change 处理器；`proposed` 是尚未应用的切换值。
pub fn on_change<R>(mut handler: impl FnMut(&mut ChangeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 form 提交处理器；按钮点击或输入框 Enter 触发。`consume` 与
/// `prevent_default` 只进入本 turn 的 outcome，submit 没有后续默认动作。
pub fn on_submit<R>(mut handler: impl FnMut(&mut SubmitEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Submit(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 form 重置处理器；`type="reset"` 按钮激活或显式派发触发。
pub fn on_reset<R>(mut handler: impl FnMut(&mut ResetEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Reset(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册节点 keyup 处理器；按 closest-wins 运行。
pub fn on_keyup<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUp(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 keyup 处理器。
pub fn on_keyup_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUpCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 keyup 处理器。
pub fn on_keyup_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUpBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡焦点进入处理器（`on:focusin`）。
pub fn on_focusin<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::FocusIn(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡焦点离开处理器（`on:focusout`）。
pub fn on_focusout<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::FocusOut(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册文本编辑应用前的可取消处理器（`on:beforeinput`）。
pub fn on_beforeinput<R>(mut handler: impl FnMut(&mut BeforeInputEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::BeforeInput(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板复制处理器（`on:copy`）。
pub fn on_copy<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Copy(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板粘贴处理器（`on:paste`）。
pub fn on_paste<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Paste(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板剪切处理器（`on:cut`）。
pub fn on_cut<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Cut(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册文本选区/光标变化处理器（`on:selectionchange`）。
pub fn on_selectionchange<R>(
    mut handler: impl FnMut(&mut SelectionChangeEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::SelectionChange(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册滚动事件处理器（`on:scroll`）。
pub fn on_scroll<R>(mut handler: impl FnMut(&mut ScrollEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Scroll(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册滚动结束事件处理器（`on:scrollend`）。
pub fn on_scrollend<R>(mut handler: impl FnMut(&mut ScrollEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ScrollEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素布局尺寸变化处理器（`on:resize`）。
pub fn on_resize<R>(mut handler: impl FnMut(&mut ResizeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Resize(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册节点 keydown 处理器；从派发目标节点向窗口根按 closest-wins 只运行
/// 一个节点处理器。
pub fn on_keydown<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDown(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 keydown 处理器；在窗口根到派发目标节点的路径上运行，早于
/// closest-wins 的节点处理器。
pub fn on_keydown_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 keydown 处理器；在派发目标节点父级到窗口根的路径上运行，
/// 晚于节点处理器。
pub fn on_keydown_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册焦点处理器；焦点结算只读取 [`HandlerOutcome`]，
/// `consume`/`prevent_default` 完全不会生效。
pub fn on_focus<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册失焦处理器；结算只读取 [`HandlerOutcome`]，flow 完全不会生效。
pub fn on_blur<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合开始处理器；`text` 是空 preedit。
pub fn on_composition_start<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合更新处理器；`text` 是新的 preedit 全文。
pub fn on_composition_update<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合确认处理器；本地文本提交已应用，`text` 是最终候选文本。
pub fn on_composition_end<R>(mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合取消处理器；编辑器已恢复组合前的位置，`text` 是被丢弃的 preedit。
pub fn on_composition_cancel<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册已提交场景的锚点可见性处理器。
///
/// 槽位只允许位于声明了元素 `anchor` 关系的锚定 `overlay` 根；该根在关闭
/// 或等待打开时仍须挂载。事实不冒泡，也不能被 `consume` 或
/// `prevent_default` 撤销；处理器结果只进入 turn 报告。
pub fn on_anchor_visibility<R>(
    mut handler: impl FnMut(&mut AnchorVisibilityEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::AnchorVisibility(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册已绑定锚点关系失效的处理器；位置约束与
/// [`on_anchor_visibility`] 相同。
pub fn on_anchor_lost<R>(mut handler: impl FnMut(&mut AnchorLostEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::AnchorLost(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 runtime 窗口隐藏处理器。
///
/// 可挂在任意 intrinsic 元素上；元素必须在窗口隐藏/关闭期间仍然挂载，
/// 例如稳定的触发器、lane 容器或窗口框架。事实不经过隐藏/禁用/惰性输入门。
pub fn on_window_hidden<R>(mut handler: impl FnMut(&mut WindowHiddenEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::WindowHidden(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 runtime 窗口最终关闭处理器。
///
/// 交付发生在关闭决定生效之后、节点与 owner 释放之前；关闭请求与
/// `Pending`/`Deny` 不产生这个事实。
pub fn on_window_closed<R>(mut handler: impl FnMut(&mut WindowClosedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::WindowClosed(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 overlay 进入动画完成处理器。
///
/// 只允许挂在 intrinsics `overlay` 根上；场景在该根的进入动画完成（或没有
/// 动画、直接呈现最终状态）的构建中交付一次。事实不冒泡，也不改变命中或
/// 布局。
pub fn on_enter_finished<R>(mut handler: impl FnMut(&mut EnterFinishedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::EnterFinished(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 overlay 退出动画完成处理器；位置约束与 [`on_enter_finished`] 相同。
///
/// 退出完成的 overlay 子树已经从快照移除；事实在该根的最后一次场景构建
/// 交付一次，之后再无该根的场景记录。
pub fn on_exit_finished<R>(mut handler: impl FnMut(&mut ExitFinishedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ExitFinished(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

trait FlowEvent {
    fn stops_later_handlers(&self) -> bool;
}

macro_rules! impl_flow_events {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl FlowEvent for $ty {
                #[inline]
                fn stops_later_handlers(&self) -> bool {
                    self.is_consumed() || self.prevents_default()
                }
            }
        )+
    };
}

impl_flow_events!(
    ClickEvent,
    ContextMenuEvent,
    InputEvent,
    ChangeEvent,
    SubmitEvent,
    ResetEvent,
    KeyEvent,
    FocusEvent,
    BlurEvent,
    CompositionEvent,
    BeforeInputEvent,
    ClipboardEvent,
    SelectionChangeEvent,
    ScrollEvent,
    ResizeEvent,
    crate::PointerEvent,
    crate::GestureEvent,
    crate::WheelEvent,
);

/// 同 payload 类型的交互事件共享单一链式合并闭包与 vtable（64 变体收敛为 18 份）。
fn chain_flow<E: FlowEvent + 'static>(
    mut first: Box<dyn FnMut(&mut E) -> HandlerOutcome>,
    mut second: Box<dyn FnMut(&mut E) -> HandlerOutcome>,
) -> Box<dyn FnMut(&mut E) -> HandlerOutcome> {
    Box::new(move |event: &mut E| {
        let outcome = first(event);
        if outcome.is_err() || event.stops_later_handlers() {
            return outcome;
        }
        let later = second(event);
        if later.is_err() { later } else { outcome }
    })
}

/// 同 payload 类型的宿主事实事件共享单一链式合并闭包与 vtable。
fn chain_fact<E: 'static>(
    mut first: Box<dyn FnMut(&mut E) -> HandlerOutcome>,
    mut second: Box<dyn FnMut(&mut E) -> HandlerOutcome>,
) -> Box<dyn FnMut(&mut E) -> HandlerOutcome> {
    Box::new(move |event: &mut E| {
        let outcome = first(event);
        if outcome.is_err() {
            return outcome;
        }
        let later = second(event);
        if later.is_err() { later } else { outcome }
    })
}

macro_rules! chain_events {
    ($first:expr, $second:expr; flow: [$($flow_variant:ident),+ $(,)?]; fact: [$($fact_variant:ident),+ $(,)?]) => {
        match ($first, $second) {
            $(
                (Event::$flow_variant(first), Event::$flow_variant(second)) => {
                    Ok(Event::$flow_variant(chain_flow(first, second)))
                }
            )+
            $(
                (Event::$fact_variant(first), Event::$fact_variant(second)) => {
                    Ok(Event::$fact_variant(chain_fact(first, second)))
                }
            )+
            (first, second) => Err((first, second)),
        }
    };
}
/// 把两个同种事件合并成一个处理器。
///
/// 合并后的处理器先运行 `first`（调用方处理器）：
/// - 若 `first` 返回错误，停止；
/// - 若为携带 [`EventFlow`] 的交互事件且 `first` 调用了 `consume()` 或 `prevent_default()`，
///   停止运行 `second`（部件默认行为处理器），使调用方可以显式拦截部件默认行为；
/// - 否则继续运行 `second`，任一错误优先返回。
///
/// 种类不同返回 `Err((first, second))`，调用方据此判断两个事件是否冲突。
pub fn chain_events(first: Event, second: Event) -> Result<Event, (Event, Event)> {
    chain_events!(
        first, second;
        flow: [
            Click, ClickCapture, ClickBubble, DblClick, ContextMenu, ContextMenuCapture,
            ContextMenuBubble, Input, Change, Submit, Reset, KeyDown, KeyDownCapture,
            KeyDownBubble, KeyUp, KeyUpCapture, KeyUpBubble, Focus, Blur, FocusIn, FocusOut,
            CompositionStart, CompositionUpdate, CompositionEnd, CompositionCancel, BeforeInput,
            Copy, Paste, Cut, SelectionChange, Scroll, ScrollEnd, Resize, PointerDown,
            PointerDownCapture, PointerDownBubble, PointerMove, PointerMoveCapture,
            PointerMoveBubble, PointerUp, PointerUpCapture, PointerUpBubble, PointerCancel,
            PointerCancelCapture, PointerCancelBubble, PointerEnter, PointerLeave,
            LostPointerCapture, GestureTap, GestureLongPress, GesturePanStart, GesturePanMove,
            GesturePanEnd, GesturePanCancel, GesturePinchStart, GesturePinchMove, GesturePinchEnd,
            GesturePinchCancel, Wheel, WheelCapture, WheelBubble,
        ];
        fact: [
            AnchorVisibility, AnchorLost, WindowHidden, WindowClosed, EnterFinished, ExitFinished,
        ]
    )
}
