//! 输入契约的公开入口；类型定义位于 `zenui-view`。
//!
//! 这里只转发拆分前 `zenui::view` 已有的公开类型、构造函数与错误词汇，保持
//! 宏契约路径。runtime 专用 seam（`ForPlan` 之外的计划擦除、读源身份与
//! Store 读取器）只在本 crate 内可见，不扩大 facade 的公开面。

pub use zenui_view::{
    Attr, AttrValue, BlurEvent, ChangeEvent, Children, ChildrenFactory, ClickEvent, Code,
    ComponentPlan, CompositionEvent, CompositionPhase, ElementPlan, Event, EventFlow, FocusCause,
    FocusEvent, For, ForPlan, ForSource, ForStore, HandlerError, HandlerOutcome, InlineStyle,
    InputEvent, IntoAttr, IntoForSource, IntoHandlerOutcome, IntoHandlerPayload, IntoNode,
    IntoText, Key, KeyEvent, MountError, MountPlan, MountResult, MouseButton, PlanNode, Point,
    Read, ReadFault, ReadValue, RowView, ShowPlan, StyleSlot, SubmitEvent, attr, child, component,
    element, for_each, for_each_windowed, for_source, show, style_background, style_border_color,
    style_color, style_height, style_opacity, style_width, styled_element, text_static,
};
// 拆分层：按值 payload 的旧适配器仍属于既有公开面。
#[allow(deprecated)]
pub use zenui_view::{
    on_blur, on_blur_value, on_change, on_change_bool, on_click, on_click_bubble, on_click_capture,
    on_click0, on_composition_cancel, on_composition_cancel_value, on_composition_end,
    on_composition_end_value, on_composition_start, on_composition_start_value,
    on_composition_update, on_composition_update_value, on_dblclick, on_focus, on_focus_value,
    on_input, on_input_string, on_keydown, on_keydown_bubble, on_keydown_capture, on_submit,
};

// runtime 计划求值使用的 seam；它们不是 `zenui::view` 的公开面。
pub(crate) use zenui_view::{
    ErasedRowView, ErasedStore, ForDriver, ForRows, OnceRead, ReadIdentity,
};
