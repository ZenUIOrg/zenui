//! 事件键登记。

use super::{UnknownName, VocabularyEntry, VocabularyKind};

/// `view!` 登记的事件键。
///
/// 名称是 `on:` 之后的部分：`on:click` 对应 [`EventKey::Click`]；`on:` 属于属性
/// 语法，不属于事件名。名称区分大小写，目前没有旧别名。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKey {
    /// 普通点击；在命中元素的最接近处理器处派发。
    Click,
    /// 捕获阶段的点击；路由从根到命中元素。
    ClickCapture,
    /// 冒泡阶段的点击；路由从命中的父级回到根。
    ClickBubble,
    /// 双击；载荷中的点击计数为 2。
    DoubleClick,
    /// 普通上下文菜单请求；鼠标与键盘都可触发。
    ContextMenu,
    /// 捕获阶段的上下文菜单请求。
    ContextMenuCapture,
    /// 冒泡阶段的上下文菜单请求。
    ContextMenuBubble,
    /// 文本编辑产生的输入。
    Input,
    /// 勾选状态变化；`checkbox` 使用该事件。
    Change,
    /// 表单提交；聚焦输入中的 Enter 也会触发最近的表单。
    Submit,
    /// 表单重置；`<button type="reset">` 激活或显式派发触发最近的表单。
    Reset,
    /// 键盘按下；在可聚焦元素上派发。
    KeyDown,
    /// 捕获阶段的键盘按下。
    KeyDownCapture,
    /// 冒泡阶段的键盘按下。
    KeyDownBubble,
    /// 键盘抬起；在可聚焦元素上派发。
    KeyUp,
    /// 捕获阶段的键盘抬起。
    KeyUpCapture,
    /// 冒泡阶段的键盘抬起。
    KeyUpBubble,
    /// 元素获得焦点；不冒泡。
    Focus,
    /// 元素失去焦点；不冒泡。
    Blur,
    /// 元素或其后代获得焦点；沿祖先链冒泡。
    FocusIn,
    /// 元素或其后代失去焦点；沿祖先链冒泡。
    FocusOut,
    /// 输入法组合开始。
    CompositionStart,
    /// 输入法组合更新。
    CompositionUpdate,
    /// 输入法组合结束并提交。
    CompositionEnd,
    /// 输入法组合取消。
    CompositionCancel,
    /// 文本编辑应用前的可取消输入事件。
    BeforeInput,
    /// 剪贴板复制请求；沿祖先链冒泡。
    Copy,
    /// 剪贴板粘贴请求；沿祖先链冒泡。
    Paste,
    /// 剪贴板剪切请求；沿祖先链冒泡。
    Cut,
    /// 文本选区或光标位置变化。
    SelectionChange,
    /// 滚动容器发生滚动。
    Scroll,
    /// 滚动容器滚动结束。
    ScrollEnd,
    /// 元素布局尺寸变化。
    Resize,
    /// 指针按下；鼠标、笔与触控共享。
    PointerDown,
    /// 捕获阶段的指针按下。
    PointerDownCapture,
    /// 冒泡阶段的指针按下。
    PointerDownBubble,
    /// 指针移动。
    PointerMove,
    /// 捕获阶段的指针移动。
    PointerMoveCapture,
    /// 冒泡阶段的指针移动。
    PointerMoveBubble,
    /// 指针抬起。
    PointerUp,
    /// 捕获阶段的指针抬起。
    PointerUpCapture,
    /// 冒泡阶段的指针抬起。
    PointerUpBubble,
    /// 指针交互取消。
    PointerCancel,
    /// 捕获阶段的指针取消。
    PointerCancelCapture,
    /// 冒泡阶段的指针取消。
    PointerCancelBubble,
    /// 指针进入元素；不冒泡。
    PointerEnter,
    /// 指针离开元素；不冒泡。
    PointerLeave,
    /// 指针捕获释放或丢失；在原捕获元素上派发。
    LostPointerCapture,
    /// 笔/触控短按；与 click 二选一。
    Tap,
    /// 长按；默认触发上下文菜单。
    LongPress,
    /// 平移开始。
    PanStart,
    /// 平移移动。
    PanMove,
    /// 平移结束。
    PanEnd,
    /// 平移取消。
    PanCancel,
    /// 双指缩放/旋转开始。
    PinchStart,
    /// 双指缩放/旋转更新。
    PinchMove,
    /// 双指缩放/旋转结束。
    PinchEnd,
    /// 双指缩放/旋转取消。
    PinchCancel,
    /// 滚轮；路由到指针下的元素。
    Wheel,
    /// 捕获阶段的滚轮。
    WheelCapture,
    /// 冒泡阶段的滚轮。
    WheelBubble,
    /// 已提交场景的锚点可见性事实；只派发给声明它的 overlay 根，不冒泡。
    AnchorVisibility,
    /// 已绑定锚点关系失效；只派发给声明它的 overlay 根，不冒泡。
    AnchorLost,
    /// runtime 窗口隐藏事实；只派发给该 activation 的登记接收者。
    WindowHidden,
    /// runtime 窗口最终关闭事实；只派发给该 activation 的登记接收者。
    WindowClosed,
    /// 场景报告一个 overlay 根完成进入动画；只派发给该根。
    EnterFinished,
    /// 场景报告一个 overlay 根完成退出动画；只派发给该根。
    ExitFinished,
}

/// 当前事件键登记表；顺序即迭代顺序。
pub const EVENT_KEYS: &[VocabularyEntry<EventKey>] = &[
    VocabularyEntry::new(EventKey::Click, "click"),
    VocabularyEntry::new(EventKey::ClickCapture, "click_capture"),
    VocabularyEntry::new(EventKey::ClickBubble, "click_bubble"),
    VocabularyEntry::new(EventKey::DoubleClick, "dblclick"),
    VocabularyEntry::new(EventKey::ContextMenu, "contextmenu"),
    VocabularyEntry::new(EventKey::ContextMenuCapture, "contextmenu_capture"),
    VocabularyEntry::new(EventKey::ContextMenuBubble, "contextmenu_bubble"),
    VocabularyEntry::new(EventKey::Input, "input"),
    VocabularyEntry::new(EventKey::Change, "change"),
    VocabularyEntry::new(EventKey::Submit, "submit"),
    VocabularyEntry::new(EventKey::Reset, "reset"),
    VocabularyEntry::new(EventKey::KeyDown, "keydown"),
    VocabularyEntry::new(EventKey::KeyDownCapture, "keydown_capture"),
    VocabularyEntry::new(EventKey::KeyDownBubble, "keydown_bubble"),
    VocabularyEntry::new(EventKey::KeyUp, "keyup"),
    VocabularyEntry::new(EventKey::KeyUpCapture, "keyup_capture"),
    VocabularyEntry::new(EventKey::KeyUpBubble, "keyup_bubble"),
    VocabularyEntry::new(EventKey::Focus, "focus"),
    VocabularyEntry::new(EventKey::Blur, "blur"),
    VocabularyEntry::new(EventKey::FocusIn, "focusin"),
    VocabularyEntry::new(EventKey::FocusOut, "focusout"),
    VocabularyEntry::new(EventKey::CompositionStart, "compositionstart"),
    VocabularyEntry::new(EventKey::CompositionUpdate, "compositionupdate"),
    VocabularyEntry::new(EventKey::CompositionEnd, "compositionend"),
    VocabularyEntry::new(EventKey::CompositionCancel, "compositioncancel"),
    VocabularyEntry::new(EventKey::BeforeInput, "beforeinput"),
    VocabularyEntry::new(EventKey::Copy, "copy"),
    VocabularyEntry::new(EventKey::Paste, "paste"),
    VocabularyEntry::new(EventKey::Cut, "cut"),
    VocabularyEntry::new(EventKey::SelectionChange, "selectionchange"),
    VocabularyEntry::new(EventKey::Scroll, "scroll"),
    VocabularyEntry::new(EventKey::ScrollEnd, "scrollend"),
    VocabularyEntry::new(EventKey::Resize, "resize"),
    VocabularyEntry::new(EventKey::PointerDown, "pointerdown"),
    VocabularyEntry::new(EventKey::PointerDownCapture, "pointerdown_capture"),
    VocabularyEntry::new(EventKey::PointerDownBubble, "pointerdown_bubble"),
    VocabularyEntry::new(EventKey::PointerMove, "pointermove"),
    VocabularyEntry::new(EventKey::PointerMoveCapture, "pointermove_capture"),
    VocabularyEntry::new(EventKey::PointerMoveBubble, "pointermove_bubble"),
    VocabularyEntry::new(EventKey::PointerUp, "pointerup"),
    VocabularyEntry::new(EventKey::PointerUpCapture, "pointerup_capture"),
    VocabularyEntry::new(EventKey::PointerUpBubble, "pointerup_bubble"),
    VocabularyEntry::new(EventKey::PointerCancel, "pointercancel"),
    VocabularyEntry::new(EventKey::PointerCancelCapture, "pointercancel_capture"),
    VocabularyEntry::new(EventKey::PointerCancelBubble, "pointercancel_bubble"),
    VocabularyEntry::new(EventKey::PointerEnter, "pointerenter"),
    VocabularyEntry::new(EventKey::PointerLeave, "pointerleave"),
    VocabularyEntry::new(EventKey::LostPointerCapture, "lostpointercapture"),
    VocabularyEntry::new(EventKey::Tap, "tap"),
    VocabularyEntry::new(EventKey::LongPress, "longpress"),
    VocabularyEntry::new(EventKey::PanStart, "panstart"),
    VocabularyEntry::new(EventKey::PanMove, "panmove"),
    VocabularyEntry::new(EventKey::PanEnd, "panend"),
    VocabularyEntry::new(EventKey::PanCancel, "pancancel"),
    VocabularyEntry::new(EventKey::PinchStart, "pinchstart"),
    VocabularyEntry::new(EventKey::PinchMove, "pinchmove"),
    VocabularyEntry::new(EventKey::PinchEnd, "pinchend"),
    VocabularyEntry::new(EventKey::PinchCancel, "pinchcancel"),
    VocabularyEntry::new(EventKey::Wheel, "wheel"),
    VocabularyEntry::new(EventKey::WheelCapture, "wheel_capture"),
    VocabularyEntry::new(EventKey::WheelBubble, "wheel_bubble"),
    VocabularyEntry::new(EventKey::AnchorVisibility, "anchorvisibility"),
    VocabularyEntry::new(EventKey::AnchorLost, "anchorlost"),
    VocabularyEntry::new(EventKey::WindowHidden, "windowhidden"),
    VocabularyEntry::new(EventKey::WindowClosed, "windowclosed"),
    VocabularyEntry::new(EventKey::EnterFinished, "enterfinished"),
    VocabularyEntry::new(EventKey::ExitFinished, "exitfinished"),
];

impl EventKey {
    /// 按 canonical 事件名查找。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::Event`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(EVENT_KEYS, VocabularyKind::Event, name)
    }

    /// 这个事件键的登记项。
    ///
    /// 每个 variant 在 [`EVENT_KEYS`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static VocabularyEntry<Self> {
        super::descriptor(EVENT_KEYS, self)
    }

    /// canonical 事件名。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 仍被接受的旧事件名；目前为空。
    pub fn aliases(self) -> &'static [&'static str] {
        self.descriptor().aliases()
    }
}
