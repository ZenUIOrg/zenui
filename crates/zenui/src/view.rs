//! 输入契约的公开入口；类型定义位于 `zenui-view`。
//!
//! 这里只转发拆分前 `zenui::view` 已有的公开类型、构造函数与错误词汇，保持
//! 宏契约路径；`zenui-view` 的计划求值 seam 不在 facade 重新导出。

pub use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, Attr, AttrValue, BeforeInputEvent, BlurEvent,
    ChangeEvent, ChangeSubject, Children, ChildrenFactory, ClassInput, ClickEvent, ClipboardEvent,
    Code, ComponentPlan, CompositionEvent, CompositionPhase, ContextMenuEvent, CssInlineStyle,
    CssStyleValue, ElementPlan, ElementRefId, EnterFinishedEvent, Event, EventFlow,
    ExitFinishedEvent, FactTree, FocusCause, FocusEvent, FocusOrigin, For, ForPlan, ForSource,
    ForStore, GestureEvent, GestureEventKind, HandlerError, HandlerOutcome, HitLevel, HitPath,
    InputEvent, IntoAttr, IntoClass, IntoCssValue, IntoElementRef, IntoForSource,
    IntoHandlerOutcome, IntoHandlerPayload, IntoNode, IntoOptionProp, IntoRelationTarget,
    IntoRoleRead, IntoStateRead, IntoText, Key, KeyEvent, MountError, MountPlan, MountResult,
    MouseButton, PartContext, PartRenderer, PlanNode, Point, PointerButtons, PointerEvent,
    PointerEventKind, PointerInput, PointerType, Read, ReadFault, ReadValue, Rect, ResetEvent,
    ResizeEvent, RowView, ScrollEvent, SelectionChangeEvent, SemanticsValue, ShowPlan,
    StyleMountError, SubmitEvent, WheelDelta, WheelEvent, WheelInput, WindowClosedEvent,
    WindowHiddenEvent, attr, chain_events, child, component, element, element_with_ref, for_each,
    for_each_windowed, for_source, intrinsic_element, intrinsic_element_with_ref, keyed_attr,
    semantic_label, semantic_relation, semantic_role, semantic_state, semantic_text, show,
    style_css, text_static,
};
// 拆分层：按值 payload 的旧适配器仍属于既有公开面。
#[allow(deprecated)]
pub use zenui_view::{
    on_anchor_lost, on_anchor_visibility, on_beforeinput, on_blur, on_blur_value, on_change,
    on_change_bool, on_click, on_click_bubble, on_click_capture, on_click0, on_composition_cancel,
    on_composition_cancel_value, on_composition_end, on_composition_end_value,
    on_composition_start, on_composition_start_value, on_composition_update,
    on_composition_update_value, on_contextmenu, on_contextmenu_bubble, on_contextmenu_capture,
    on_copy, on_cut, on_dblclick, on_enter_finished, on_exit_finished, on_focus, on_focus_value,
    on_focusin, on_focusout, on_input, on_input_string, on_keydown, on_keydown_bubble,
    on_keydown_capture, on_keyup, on_keyup_bubble, on_keyup_capture, on_long_press,
    on_lost_pointer_capture, on_pan_cancel, on_pan_end, on_pan_move, on_pan_start, on_paste,
    on_pinch_cancel, on_pinch_end, on_pinch_move, on_pinch_start, on_pointer_cancel,
    on_pointer_cancel_bubble, on_pointer_cancel_capture, on_pointer_down, on_pointer_down_bubble,
    on_pointer_down_capture, on_pointer_enter, on_pointer_leave, on_pointer_move,
    on_pointer_move_bubble, on_pointer_move_capture, on_pointer_up, on_pointer_up_bubble,
    on_pointer_up_capture, on_reset, on_resize, on_scroll, on_scrollend, on_selectionchange,
    on_submit, on_tap, on_wheel, on_wheel_bubble, on_wheel_capture, on_window_closed,
    on_window_hidden,
};
