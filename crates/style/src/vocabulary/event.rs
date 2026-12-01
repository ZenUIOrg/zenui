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
    /// 键盘按下；在可聚焦元素上派发。
    KeyDown,
    /// 捕获阶段的键盘按下。
    KeyDownCapture,
    /// 冒泡阶段的键盘按下。
    KeyDownBubble,
    /// 元素获得焦点。
    Focus,
    /// 元素失去焦点。
    Blur,
    /// 输入法组合开始。
    CompositionStart,
    /// 输入法组合更新。
    CompositionUpdate,
    /// 输入法组合结束并提交。
    CompositionEnd,
    /// 输入法组合取消。
    CompositionCancel,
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
    VocabularyEntry::new(EventKey::KeyDown, "keydown"),
    VocabularyEntry::new(EventKey::KeyDownCapture, "keydown_capture"),
    VocabularyEntry::new(EventKey::KeyDownBubble, "keydown_bubble"),
    VocabularyEntry::new(EventKey::Focus, "focus"),
    VocabularyEntry::new(EventKey::Blur, "blur"),
    VocabularyEntry::new(EventKey::CompositionStart, "compositionstart"),
    VocabularyEntry::new(EventKey::CompositionUpdate, "compositionupdate"),
    VocabularyEntry::new(EventKey::CompositionEnd, "compositionend"),
    VocabularyEntry::new(EventKey::CompositionCancel, "compositioncancel"),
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
