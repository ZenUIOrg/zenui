//! `ToggleButton`：带持久按下状态的动作按钮。

use std::rc::Rc;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{
    ElementRef, Memo, MountPlan, MountResult, Once, Read, Signal, element_ref, signal,
};
use zenui_view::{Attr, PlanNode};

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};

use super::{
    ActionKeyHook, ActionOptions, ToggleHandler, action_button_styles, action_children,
    change_attr, mount_action_element, named, pressed_attr, require_access_key, require_icon,
    require_label,
};

/// 切换按钮的值模型。
///
/// `Uncontrolled` 在组件内部持有状态并以该值初始化；`Controlled` 的读源是
/// 唯一权威，组件只通过 `on_change` 提议新值，不写外部值。受控分支因此在
/// 应用忽略提案时保持原值，不会出现“组件本地先翻转、再被 props 拉回”的
/// 双重状态。
#[derive(Clone, Debug)]
pub enum TogglePressed {
    /// 组件内部持有按下状态，初始值由调用方给出。
    Uncontrolled(bool),
    /// 外部读源持有按下状态；激活只提议新值。
    Controlled(Read<bool>),
}

impl From<bool> for TogglePressed {
    fn from(value: bool) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Once<bool>> for TogglePressed {
    fn from(value: Once<bool>) -> Self {
        Self::Uncontrolled(value.into_inner())
    }
}

impl From<Signal<bool>> for TogglePressed {
    fn from(value: Signal<bool>) -> Self {
        Self::Controlled(Read::from(value))
    }
}

impl From<Memo<bool>> for TogglePressed {
    fn from(value: Memo<bool>) -> Self {
        Self::Controlled(Read::from(value))
    }
}

impl From<Read<bool>> for TogglePressed {
    fn from(value: Read<bool>) -> Self {
        Self::Controlled(value)
    }
}

#[derive(Clone)]
enum ToggleMode {
    Uncontrolled(Signal<bool>),
    Controlled(Read<bool>),
}

impl ToggleMode {
    fn current(&self) -> bool {
        match self {
            Self::Uncontrolled(signal) => signal.get(),
            Self::Controlled(read) => read.clone().read_once().unwrap_or(false),
        }
    }

    fn read(&self) -> Read<bool> {
        match self {
            Self::Uncontrolled(signal) => Read::from(*signal),
            Self::Controlled(read) => read.clone(),
        }
    }
}

/// 回调先于本地提交运行：取消的变化既不写非受控值，也不留给父级。
fn apply_toggle(
    mode: &ToggleMode,
    next: bool,
    handler: &ToggleHandler,
    source: Option<ChangeSource>,
    reason: ChangeReason,
) {
    let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
    handler.call(next, details.clone());
    if details.is_canceled() {
        return;
    }
    if let ToggleMode::Uncontrolled(signal) = mode {
        signal.set(next);
    }
}

/// 持久按下状态的动作按钮。
///
/// 状态模型由 [`TogglePressed`] 选择：非受控值保存在组件自己的 signal，
/// 受控值只经 `on_change` 提案。按下状态发布为类型化 `pressed` 语义，
/// 视觉使用 `aria-pressed:` class 条件；UIA 因此获得 Toggle 模式与
/// ToggleState。UIA Toggle 动作走 `change` 事件，与指针/键盘/助记符激活
/// 共用同一份提案逻辑，一次交互只调用一次 `on_change`。
#[component(root = ::zenui_runtime)]
pub fn ToggleButton(
    label: impl Into<String>,
    pressed: TogglePressed,
    on_change: ToggleHandler,
    options: ActionOptions,
) -> MountResult<MountPlan> {
    let element = toggle_button_node(
        element_ref(),
        label.into(),
        pressed,
        on_change,
        options,
        Vec::new(),
        None,
    )?;
    Ok(MountPlan::new(vec![element]))
}

/// 组合控件版本的 [`ToggleButton`]；切换值模型与视觉同公开组件。
pub(crate) fn toggle_button_node(
    target: ElementRef,
    label: String,
    pressed: TogglePressed,
    on_change: ToggleHandler,
    options: ActionOptions,
    extra_attrs: Vec<Attr>,
    key_hook: Option<ActionKeyHook>,
) -> MountResult<PlanNode> {
    require_label(&label, "ToggleButton")?;
    if let Some(icon) = options.icon {
        require_icon(icon, "ToggleButton")?;
    }
    require_access_key(options.access_key, "ToggleButton")?;
    let mode = match pressed {
        TogglePressed::Uncontrolled(initial) => ToggleMode::Uncontrolled(signal(initial)),
        TogglePressed::Controlled(read) => ToggleMode::Controlled(read),
    };
    let pressed_read = mode.read();

    let change = {
        let mode = mode.clone();
        let handler = on_change.clone();
        move |proposed: bool, source: Option<ChangeSource>| {
            // 辅助技术动作没有可按下命令，原因就是控件被按下。
            apply_toggle(&mode, proposed, &handler, source, ChangeReason::Press)
        }
    };
    let activate = {
        let mode = mode.clone();
        let handler = on_change;
        Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
            let next = !mode.current();
            apply_toggle(&mode, next, &handler, source, reason);
        })
    };

    let children = action_children(label.clone(), options.icon, options.icon_position);
    let mut attrs = extra_attrs;
    attrs.push(named(&label));
    attrs.push(pressed_attr(pressed_read));
    attrs.push(change_attr(change));
    mount_action_element(
        target,
        &options.base(),
        activate,
        ChangeReason::Press,
        "button",
        action_button_styles(options.variant, options.size),
        Vec::new(),
        attrs,
        children,
        key_hook,
    )
}
