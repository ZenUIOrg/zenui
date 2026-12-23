//! 动作原语与未迁移 C 系列动作控件共享基础设施。
//!
//! - [`Button`]（[`button`] 模块）已是全新纯无样式 `@ui-sdk` 按钮原语，零视觉样式、
//!   零 `Pressable` 双桥接；视觉皮肤由 `zenui::shadcn::Button` 组合叠加。
//! - `ToggleButton`、`Link` 及 `Toolbar` 成员在各自 C 迁移单落地前暂沿用本模块的
//!   `Pressable` 适配与 `ActionOptions` / `ActionVariant` / `ActionSize`。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, RuntimeClock,
};
use zenui_behavior::pressable::{ActivationKey, Pressable, PressableEvent};
use zenui_runtime::{
    ElementRef, KeyEvent, Memo, MountError, MountResult, MouseButton, PointerEvent,
    PointerEventKind, PointerType, Read, memo, mount_cx,
};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, token::ColorToken};
use zenui_view::{
    Attr, CssInlineStyle, PlanNode, attr, keyed_attr, on_blur, on_focus, on_keydown, on_keyup,
    on_pointer_cancel, on_pointer_down, on_pointer_up, semantic_label, semantic_role,
    semantic_state, style_css,
};
use zenui_view::{ChangeEvent, ClickEvent, EventSource, on_change, on_click};

use crate::control::BoolProp;

mod button;
mod link;
mod toggle;

pub use button::{Button, ButtonType, DEFAULT_PENDING_ANNOUNCEMENT, PENDING_ANNOUNCEMENT_DELAY};
pub use link::Link;
pub use toggle::{ToggleButton, TogglePressed};

pub(crate) use toggle::toggle_button_node;

/// 动作回调：指针、键盘、助记符或 UIA 激活时调用一次。
///
/// 回调的入参只有可选的新状态；挂载错误走 `MountResult`，动作错误由回调
/// 自己的 handler outcome 承担。回调必须可重复调用（`Fn`），因为同一个
/// 组件可以经历多次激活。
#[derive(Clone)]
pub struct ActivateHandler(Rc<dyn Fn()>);

impl ActivateHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次激活。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for ActivateHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ActivateHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActivateHandler")
    }
}

/// 切换按钮的变化回调：接收这次激活之后的目标按下状态。
///
/// 受控模式下组件不写外部值，只把目标值交给回调；外部值是否跟随由应用
/// 决定。非受控模式下回调先运行，`details.cancel()` 之后不写入本地 signal。
#[derive(Clone)]
pub struct ToggleHandler(Rc<dyn Fn(bool, ChangeDetails)>);

impl ToggleHandler {
    /// 从接收目标状态与变化详情的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, pressed: bool, details: ChangeDetails) {
        (self.0)(pressed, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for ToggleHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ToggleHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ToggleHandler")
    }
}

/// 未迁移动作控件（`ToggleButton`、`Toolbar`）的视觉权重。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActionVariant {
    /// 主要操作：强调色底、反色文字。
    Primary,
    /// 次要操作：控件底色，可平移的悬浮与按下反馈。
    #[default]
    Secondary,
    /// 低强调操作：表面底色且不画边框，悬浮时才出现控件底色。
    Ghost,
    /// 破坏性操作：危险色底、反色文字。
    Destructive,
}

/// 未迁移动作控件（`ToggleButton`、`Toolbar`）的尺寸。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActionSize {
    /// 小号。
    Small,
    /// 中号，默认。
    #[default]
    Medium,
    /// 大号。
    Large,
}

/// 图标相对标签的逻辑位置。
///
/// 逻辑位置随窗口方向翻转：`flex-row` 在 RTL 中把 leading 放到右侧，组件
/// 不按物理左右写死顺序。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActionIconPosition {
    /// 标签之前（LTR 左侧）。
    #[default]
    Leading,
    /// 标签之后（LTR 右侧）。
    Trailing,
}

/// `ToggleButton` 与 `Toolbar` 成员的变体、尺寸与状态选项。
///
/// 用链式 setter 构造；未设置的字段取主题中立默认值。
#[derive(Clone, Debug, Default)]
pub struct ActionOptions {
    pub(crate) variant: ActionVariant,
    pub(crate) size: ActionSize,
    pub(crate) disabled: BoolProp,
    pub(crate) loading: BoolProp,
    pub(crate) access_key: Option<char>,
    pub(crate) icon: Option<&'static str>,
    pub(crate) icon_position: ActionIconPosition,
}

impl ActionOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置视觉权重。
    #[must_use]
    pub fn variant(mut self, variant: ActionVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 设置尺寸。
    #[must_use]
    pub fn size(mut self, size: ActionSize) -> Self {
        self.size = size;
        self
    }

    /// 设置禁用读源；禁用时拒绝指针、键盘、助记符与 UIA 激活。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置加载读源；加载按禁用语义处理，不产生第二次激活。
    ///
    /// 外观沿用禁用状态（降低不透明度、使用禁用文字色），可访问名称不变。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 声明 Alt 助记符；只接受单个字符，运行时按前序解析冲突。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 在标签前放置一个内建或已注册的图标名称；图标是装饰叶节点。
    #[must_use]
    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    /// 设置图标相对标签的逻辑位置。
    #[must_use]
    pub fn icon_position(mut self, position: ActionIconPosition) -> Self {
        self.icon_position = position;
        self
    }

    pub(crate) fn base(&self) -> BaseOptions {
        BaseOptions {
            disabled: self.disabled.clone(),
            loading: self.loading.clone(),
            access_key: self.access_key,
        }
    }

    /// 工具栏成员在挂载时固化启用状态：roving 成员列表不随读源变化，
    /// 动态值因此只按挂载时快照处理，加载折叠为同一禁用门。
    pub(crate) fn into_static_item(mut self, disabled: bool) -> Self {
        let frozen = self.static_disabled(disabled);
        self.disabled = BoolProp::from(frozen);
        self.loading = BoolProp::from(false);
        self
    }

    /// 挂载时快照的禁用状态；工具栏用它决定成员是否参与 roving。
    pub(crate) fn static_disabled(&self, disabled: bool) -> bool {
        self.disabled.read_once_or(true) || self.loading.read_once_or(true) || disabled
    }

    /// 声明的 Alt 助记符；组合控件在挂载期校验前读取。
    pub(crate) fn access_key_value(&self) -> Option<char> {
        self.access_key
    }
}

/// `ToolbarIconButton` 的变体、尺寸与状态选项；图标本身是必需参数。
#[derive(Clone, Debug, Default)]
pub struct IconActionOptions {
    variant: ActionVariant,
    size: ActionSize,
    disabled: BoolProp,
    loading: BoolProp,
    access_key: Option<char>,
}

impl IconActionOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置视觉权重。
    #[must_use]
    pub fn variant(mut self, variant: ActionVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 设置尺寸。
    #[must_use]
    pub fn size(mut self, size: ActionSize) -> Self {
        self.size = size;
        self
    }

    /// 设置禁用读源。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置加载读源；语义与 [`ActionOptions::loading`] 相同。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 声明 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    fn base(&self) -> BaseOptions {
        BaseOptions {
            disabled: self.disabled.clone(),
            loading: self.loading.clone(),
            access_key: self.access_key,
        }
    }

    /// 工具栏成员在挂载时固化启用状态；语义与 [`ActionOptions::into_static_item`] 相同。
    pub(crate) fn into_static_item(mut self, disabled: bool) -> Self {
        let frozen = self.static_disabled(disabled);
        self.disabled = BoolProp::from(frozen);
        self.loading = BoolProp::from(false);
        self
    }

    /// 挂载时快照的禁用状态；工具栏用它决定成员是否参与 roving。
    pub(crate) fn static_disabled(&self, disabled: bool) -> bool {
        self.disabled.read_once_or(true) || self.loading.read_once_or(true) || disabled
    }

    /// 声明的 Alt 助记符；组合控件在挂载期校验前读取。
    pub(crate) fn access_key_value(&self) -> Option<char> {
        self.access_key
    }
}

/// 工具栏未迁移成员的文本动作按钮节点。
pub(crate) fn action_button_node(
    target: ElementRef,
    label: String,
    on_click: ActivateHandler,
    options: ActionOptions,
    extra_attrs: Vec<Attr>,
    key_hook: Option<ActionKeyHook>,
) -> MountResult<PlanNode> {
    require_label(&label, "Toolbar")?;
    if let Some(icon) = options.icon {
        require_icon(icon, "Toolbar")?;
    }
    require_access_key(options.access_key, "Toolbar")?;
    let children = action_children(label.clone(), options.icon, options.icon_position);
    let mut attrs = extra_attrs;
    attrs.push(named(&label));
    let activate =
        Rc::new(move |_source: Option<ChangeSource>, _reason: ChangeReason| on_click.call());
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

/// 工具栏未迁移成员的图标动作按钮节点。
pub(crate) fn action_icon_button_node(
    target: ElementRef,
    label: String,
    icon: &'static str,
    on_click: ActivateHandler,
    options: IconActionOptions,
    extra_attrs: Vec<Attr>,
    key_hook: Option<ActionKeyHook>,
) -> MountResult<PlanNode> {
    require_label(&label, "Toolbar")?;
    require_icon(icon, "Toolbar")?;
    require_access_key(options.access_key, "Toolbar")?;
    let mut attrs = extra_attrs;
    attrs.push(named(&label));
    let activate =
        Rc::new(move |_source: Option<ChangeSource>, _reason: ChangeReason| on_click.call());
    mount_action_element(
        target,
        &options.base(),
        activate,
        ChangeReason::Press,
        "button",
        action_icon_button_styles(options.variant, options.size),
        Vec::new(),
        attrs,
        vec![icon_node(icon)],
        key_hook,
    )
}

/// 以调用方提供的引用挂载一个导航链接；组合控件用它保持成员顺序。
///
/// 视觉、按下语义与辅助功能投影与公开 [`Link`] 相同：焦点、Enter/Space、
/// 助记符与指针激活都走同一个 [`Pressable`](zenui_behavior::pressable)。
pub(crate) fn link_node(
    target: ElementRef,
    label: String,
    on_click: ActivateHandler,
    options: LinkOptions,
) -> MountResult<PlanNode> {
    require_label(&label, "Link")?;
    require_access_key(options.access_key, "Link")?;
    let color = link_color(&options.disabled, &options.visited);
    let mut attrs = focusable_attrs();
    attrs.push(named(&label));
    attrs.push(link_role());
    let activate =
        Rc::new(move |_source: Option<ChangeSource>, _reason: ChangeReason| on_click.call());
    mount_action_element(
        target,
        &options.base(),
        activate,
        ChangeReason::Press,
        "text",
        link_styles(),
        vec![link_text_style(color)],
        attrs,
        vec![PlanNode::Text(Read::Static(label))],
        None,
    )
}

/// `Link` 的禁用、已访问与助记符选项。
#[derive(Clone, Debug, Default)]
pub struct LinkOptions {
    disabled: BoolProp,
    visited: BoolProp,
    access_key: Option<char>,
}

impl LinkOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置禁用读源；禁用链接离开焦点顺序并拒绝激活。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置已访问读源；已访问链接使用次要文字色，由应用维护导航历史。
    #[must_use]
    pub fn visited(mut self, visited: impl Into<BoolProp>) -> Self {
        self.visited = visited.into();
        self
    }

    /// 声明 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    fn base(&self) -> BaseOptions {
        BaseOptions {
            disabled: self.disabled.clone(),
            loading: BoolProp::default(),
            access_key: self.access_key,
        }
    }
}

/// 按下适配器共享的启用、加载与助记符输入。
#[derive(Clone, Debug)]
pub(crate) struct BaseOptions {
    pub(crate) disabled: BoolProp,
    pub(crate) loading: BoolProp,
    pub(crate) access_key: Option<char>,
}

impl BaseOptions {
    /// 只带静态状态的输入；工具栏与分段控件要求成员在挂载时固定。
    pub(crate) fn static_state(disabled: bool, access_key: Option<char>) -> Self {
        Self {
            disabled: BoolProp::from(disabled),
            loading: BoolProp::from(false),
            access_key,
        }
    }
}

/// 一个组件实例的事件适配槽。
type ActionSlot = Rc<RefCell<PressableAdapter>>;

/// 把视图事件喂给 `Pressable` 并落地命令。
struct PressableAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<Pressable<ElementRef>>,
    activate: Rc<dyn Fn(Option<ChangeSource>, ChangeReason)>,
    disabled: Memo<bool>,
}

impl PressableAdapter {
    /// 以当前禁用状态同步行为门，再派发一个事件。
    ///
    /// `source` 是解释这次事件的输入来源；它随这次派发产生的激活命令一起
    /// 交给回调，因此激活报告的来源与产生它的那次输入一致。
    fn dispatch(&mut self, event: PressableEvent, source: Option<ChangeSource>) {
        let enabled = !self.disabled.try_get().unwrap_or(true);
        self.apply(PressableEvent::SetEnabled(enabled), None);
        if !enabled {
            return;
        }
        self.apply(event, source);
    }

    fn apply(&mut self, event: PressableEvent, source: Option<ChangeSource>) {
        let commands = self.host.dispatch(&self.key, event).into_commands();
        for command in commands {
            match command {
                // 激活的原因来自行为命令，不在适配器里重新合成。
                Command::Activate { reason, .. } => {
                    #[cfg(test)]
                    crate::test_seam::record_activation(reason);
                    (self.activate)(source, reason);
                }
                other => {
                    // 焦点与指针捕获落到元素能力；其余命令当前没有平台
                    // 中立能力，显式忽略而不是静默改变业务状态。
                    let _ = other.apply();
                }
            }
        }
    }
}

fn pointer_handler(slot: ActionSlot) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let source = ChangeSource::of_input(EventSource::Pointer, Some(event.pointer_type()));
        let press = match event.kind() {
            PointerEventKind::Down => PressableEvent::PointerDown {
                pointer_id: event.pointer_id(),
                primary: primary_pointer(event),
            },
            PointerEventKind::Up => PressableEvent::PointerUp {
                pointer_id: event.pointer_id(),
            },
            PointerEventKind::Cancel => PressableEvent::PointerCancel {
                pointer_id: event.pointer_id(),
            },
            PointerEventKind::Move
            | PointerEventKind::Enter
            | PointerEventKind::Leave
            | PointerEventKind::LostCapture => return,
        };
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.dispatch(press, Some(source));
        }
    }
}

/// 主指针 + 主键（触控/笔为主触点）；第二根触点不开始新的按压。
fn primary_pointer(event: &PointerEvent) -> bool {
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

/// 组合控件安装在动作元素上的导航键钩子。
///
/// 钩子先于可按下行为的 Enter/Space 处理运行；返回 `true` 表示它已消费
/// 该键（方向移动、Home/End、typeahead），可按下行为不再看到它。返回
/// `false` 的事件继续进入激活路径，因此一次按键只有一条归属。
pub(crate) type ActionKeyHook = Rc<RefCell<dyn FnMut(&mut KeyEvent) -> bool>>;

fn key_handler(
    slot: ActionSlot,
    hook: Option<ActionKeyHook>,
) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        if event.key() == zenui_view::Key::Escape
            && let Ok(mut adapter) = slot.try_borrow_mut()
        {
            adapter.dispatch(PressableEvent::CancelKeyboard, None);
        }
        if let Some(hook) = &hook {
            let handled = hook.try_borrow_mut().is_ok_and(|mut hook| hook(event));
            if handled {
                event.consume();
                return;
            }
        }
        let Some(key) = ActivationKey::from_key(event.key()) else {
            return;
        };
        let repeat = event.repeat();
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.dispatch(
                PressableEvent::KeyDown { key, repeat },
                Some(ChangeSource::Keyboard),
            );
        }
        // 行为拥有键盘激活：消费激活键，运行时原生按钮默认不再激活一次；
        // 按住重复同样消费但不激活。
        event.consume();
    }
}

fn keyup_handler(slot: ActionSlot) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        let Some(key) = ActivationKey::from_key(event.key()) else {
            return;
        };
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.dispatch(PressableEvent::KeyUp { key }, Some(ChangeSource::Keyboard));
        }
        event.consume();
    }
}

fn click_handler(slot: ActionSlot) -> impl FnMut(&mut ClickEvent) + 'static {
    move |event: &mut ClickEvent| {
        let source = ChangeSource::of_input(event.source(), event.pointer_type());
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.dispatch(PressableEvent::Click, Some(source));
        }
    }
}

fn blur_handler(slot: ActionSlot) -> impl FnMut(&mut zenui_view::BlurEvent) + 'static {
    move |_event: &mut zenui_view::BlurEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.dispatch(PressableEvent::Blur, None);
        }
    }
}

/// 创建元素引用、行为宿主与共享适配槽，并返回适配器。
///
/// 禁用绑定使用同一个 `Memo<bool>`：事件的启用门与已提交 `disabled` 数据
/// 属性读同一份值，加载因此自然复用禁用语义。
fn mount_adapter(
    base: &BaseOptions,
    activate: Rc<dyn Fn(Option<ChangeSource>, ChangeReason)>,
    reason: ChangeReason,
    target: ElementRef,
) -> MountResult<(ElementRef, ActionSlot, Memo<bool>)> {
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(Pressable::new(target).activation_reason(reason))
        .map_err(|_| MountError::Setup("pressable behavior host is stopped or exhausted"))?;
    let disabled = {
        let disabled = base.disabled.clone();
        let loading = base.loading.clone();
        memo(move || disabled.current_or(true) || loading.current_or(true))
    };
    let slot = Rc::new(RefCell::new(PressableAdapter {
        host,
        key,
        activate,
        disabled,
    }));
    Ok((target, slot, disabled))
}

/// 以调用方提供的元素引用挂载一个可按下元素。
///
/// 组合控件自己拥有成员引用以便把 roving 焦点命令落到它们；按下瞬态、
/// Enter/Space、焦点与指针捕获仍只由 [`Pressable`](zenui_behavior::pressable)
/// 产生，组合层不合成第二套 click。`key_hook` 只叠加导航键，激活键仍由
/// 可按下行为消费。
#[allow(
    clippy::too_many_arguments,
    reason = "the call sites are the composed controls; naming the positional values would only move the same fields"
)]
pub(crate) fn mount_action_element(
    target: ElementRef,
    base: &BaseOptions,
    activate: Rc<dyn Fn(Option<ChangeSource>, ChangeReason)>,
    reason: ChangeReason,
    tag: &'static str,
    class_styles: impl crate::IntoUiRecipes,
    inline_styles: Vec<CssInlineStyle>,
    extra_attrs: Vec<Attr>,
    children: Vec<PlanNode>,
    key_hook: Option<ActionKeyHook>,
) -> MountResult<PlanNode> {
    let (target, slot, disabled) = mount_adapter(base, activate, reason, target)?;
    let mut attrs = extra_attrs;
    attrs.push(keyed_attr(
        "disabled",
        AttrKey::Disabled,
        Read::from(disabled),
    ));
    if let Some(key) = base.access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::Static(key.to_string()),
        ));
    }
    attrs.push(on_pointer_down(pointer_handler(Rc::clone(&slot))));
    attrs.push(on_pointer_up(pointer_handler(Rc::clone(&slot))));
    attrs.push(on_pointer_cancel(pointer_handler(Rc::clone(&slot))));
    attrs.push(on_keydown(key_handler(Rc::clone(&slot), key_hook)));
    attrs.push(on_keyup(keyup_handler(Rc::clone(&slot))));
    attrs.push(on_click(click_handler(Rc::clone(&slot))));
    attrs.push(on_blur(blur_handler(Rc::clone(&slot))));
    Ok(crate::ui_element_with_ref(
        tag,
        target,
        attrs,
        class_styles,
        inline_styles,
        children,
    ))
}

/// 声明一个可访问名称；名称也能从可见文本推导，但显式名称在标签被截断
/// 或替换时仍稳定。
pub(crate) fn named(label: &str) -> Attr {
    semantic_label(Read::Static(label.to_owned()))
}

/// 动作组件必须能导出可访问名称；空标签在挂载期拒绝，而不是发布无名控件。
pub(crate) fn require_label(label: &str, component: &'static str) -> MountResult<()> {
    if label.trim().is_empty() {
        Err(MountError::Component(component))
    } else {
        Ok(())
    }
}

/// 图标名称是场景的内容键；空名称在挂载期拒绝，而不是等场景构建失败。
pub(crate) fn require_icon(icon: &str, component: &'static str) -> MountResult<()> {
    if icon.trim().is_empty() {
        Err(MountError::Component(component))
    } else {
        Ok(())
    }
}

/// 空白字符不是可激活的助记符；声明了却永远读不到会误导 UIA 与用户。
pub(crate) fn require_access_key(key: Option<char>, component: &'static str) -> MountResult<()> {
    match key {
        Some(key) if key.is_whitespace() => Err(MountError::Component(component)),
        _ => Ok(()),
    }
}

/// 构造标签文本子节点。
fn label_node(label: String) -> PlanNode {
    PlanNode::Text(Read::Static(label))
}

/// 构造装饰图标子节点；方向性箭头按 RTL 显式镜像。
pub(crate) fn icon_node(name: &'static str) -> PlanNode {
    let recipe = if matches!(name, "chevron-left" | "chevron-right") {
        crate::ui_recipe!("w-4 h-4 rtl:-scale-x-100")
    } else {
        crate::ui_recipe!("w-4 h-4")
    };
    crate::ui_element(
        "icon",
        vec![attr("name", name)],
        recipe,
        Vec::new(),
        Vec::new(),
    )
}

/// 未迁移动作控件子节点：leading 图标在标签前，trailing 在标签后。
pub(crate) fn action_children(
    label: String,
    icon: Option<&'static str>,
    position: ActionIconPosition,
) -> Vec<PlanNode> {
    let mut children = Vec::with_capacity(2);
    if let Some(icon) = icon
        && position == ActionIconPosition::Leading
    {
        children.push(icon_node(icon));
    }
    children.push(label_node(label));
    if let Some(icon) = icon
        && position == ActionIconPosition::Trailing
    {
        children.push(icon_node(icon));
    }
    children
}

fn action_button_common() -> &'static Sheet {
    crate::ui_recipe!(
        "gap-2 rounded-sm focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground aria-pressed:bg-primary aria-pressed:text-primary-foreground"
    )
}

pub(crate) fn action_button_styles(
    variant: ActionVariant,
    size: ActionSize,
) -> [&'static Sheet; 2] {
    let specific = match (variant, size) {
        (ActionVariant::Primary, ActionSize::Small) => crate::ui_recipe!(
            "px-2 py-1 text-sm bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Primary, ActionSize::Medium) => crate::ui_recipe!(
            "px-3 py-2 text-base bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Primary, ActionSize::Large) => crate::ui_recipe!(
            "px-4 py-3 text-lg bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Small) => crate::ui_recipe!(
            "px-2 py-1 text-sm bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Medium) => crate::ui_recipe!(
            "px-3 py-2 text-base bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Large) => crate::ui_recipe!(
            "px-4 py-3 text-lg bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Small) => crate::ui_recipe!(
            "px-2 py-1 text-sm bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Medium) => crate::ui_recipe!(
            "px-3 py-2 text-base bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Large) => crate::ui_recipe!(
            "px-4 py-3 text-lg bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Destructive, ActionSize::Small) => crate::ui_recipe!(
            "px-2 py-1 text-sm bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
        (ActionVariant::Destructive, ActionSize::Medium) => crate::ui_recipe!(
            "px-3 py-2 text-base bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
        (ActionVariant::Destructive, ActionSize::Large) => crate::ui_recipe!(
            "px-4 py-3 text-lg bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
    };
    [specific, action_button_common()]
}

pub(crate) fn action_icon_button_styles(
    variant: ActionVariant,
    size: ActionSize,
) -> [&'static Sheet; 2] {
    let specific = match (variant, size) {
        (ActionVariant::Primary, ActionSize::Small) => crate::ui_recipe!(
            "p-1 min-w-6 min-h-6 bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Primary, ActionSize::Medium) => crate::ui_recipe!(
            "p-2 min-w-8 min-h-8 bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Primary, ActionSize::Large) => crate::ui_recipe!(
            "p-3 min-w-10 min-h-10 bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Small) => crate::ui_recipe!(
            "p-1 min-w-6 min-h-6 bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Medium) => crate::ui_recipe!(
            "p-2 min-w-8 min-h-8 bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Secondary, ActionSize::Large) => crate::ui_recipe!(
            "p-3 min-w-10 min-h-10 bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Small) => crate::ui_recipe!(
            "p-1 min-w-6 min-h-6 bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Medium) => crate::ui_recipe!(
            "p-2 min-w-8 min-h-8 bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Ghost, ActionSize::Large) => crate::ui_recipe!(
            "p-3 min-w-10 min-h-10 bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed"
        ),
        (ActionVariant::Destructive, ActionSize::Small) => crate::ui_recipe!(
            "p-1 min-w-6 min-h-6 bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
        (ActionVariant::Destructive, ActionSize::Medium) => crate::ui_recipe!(
            "p-2 min-w-8 min-h-8 bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
        (ActionVariant::Destructive, ActionSize::Large) => crate::ui_recipe!(
            "p-3 min-w-10 min-h-10 bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover active:bg-destructive-hover"
        ),
    };
    [specific, action_button_common()]
}

pub(crate) fn link_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "underline hover:underline rounded-sm cursor-pointer focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2"
    )
}

/// 链接的颜色：禁用优先，其次已访问，最后主强调色。
pub(crate) fn link_color(disabled: &BoolProp, visited: &BoolProp) -> Memo<Color> {
    let disabled = disabled.clone();
    let visited = visited.clone();
    memo(move || {
        if disabled.current_or(true) {
            Color::Token(ColorToken::DisabledForeground)
        } else if visited.current_or(false) {
            Color::Token(ColorToken::MutedForeground)
        } else {
            Color::Token(ColorToken::Primary)
        }
    })
}

pub(crate) fn link_text_style(color: Memo<Color>) -> CssInlineStyle {
    style_css("color", color)
}

/// 链接存在显式 focus handler：普通文本元素借此进入焦点顺序。
pub(crate) fn focusable_attrs() -> Vec<Attr> {
    vec![on_focus(|_event: &mut zenui_view::FocusEvent| {})]
}

pub(crate) fn link_role() -> Attr {
    semantic_role(Role::Link)
}

pub(crate) fn pressed_attr(pressed: Read<bool>) -> Attr {
    semantic_state(AttrKey::Pressed, pressed)
}

/// 声明一个布尔 change 处理器；辅助技术动作走这条路径。
pub(crate) fn change_attr(mut handler: impl FnMut(bool, Option<ChangeSource>) + 'static) -> Attr {
    on_change(move |event: &mut ChangeEvent| {
        let source = ChangeSource::of_input(event.source(), None);
        handler(event.proposed(), Some(source));
    })
}

#[cfg(test)]
mod tests;
