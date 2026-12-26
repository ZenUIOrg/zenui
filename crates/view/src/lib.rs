//! 宏与应用交给 runtime 的输入契约（Tier 3）。
//!
//! 本 crate 只描述“要挂载什么”：挂载计划、属性与事件载荷、`Show`/`For` 的
//! 结构、读源与挂载错误。它不执行挂载、不保存挂载树，也不持有 runtime 的
//! `Signal`/`Memo`/`Field` 句柄；公开路径由 `zenui::view` 定义。
//!
//! 读源分两类：[`Read::Static`]/[`Read::Once`] 只携带值；动态读源经
//! [`ReadSource`] 类型擦除，view 只保留来源身份 [`ReadIdentity`]，由 runtime
//! 在挂载时建立绑定槽并维持求值、故障与刷新代数语义。依赖仅为
//! `zenui-core`、`zenui-style` 与 `zenui-presentation`。
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod class;
mod error;
mod event;
mod focus_event;
mod gesture;
mod handler;
mod part;
mod plan;
mod pointer;
mod read;

pub use class::{ClassInput, DynamicClassSource, IntoClass};
pub use error::{
    CreationError, FieldError, MountError, MountResult, Phase, StyleMountError, WriteError,
};
// 兼容按值 payload 的旧适配器仍在公开路径上，展开它们的 re-export 不计为本
// crate 内部使用；弃用提示只在调用点出现。
#[allow(deprecated)]
pub use event::{
    ActivationId, AnchorLostEvent, AnchorVisibilityEvent, BeforeInputEvent, BlurEvent, ChangeEvent,
    ChangeSubject, ClickEvent, ClipboardEvent, Code, CompositionEvent, CompositionPhase,
    ContextMenuEvent, EnterFinishedEvent, Event, EventFlow, EventSource, EventTarget,
    ExitFinishedEvent, FactTree, FocusCause, FocusEvent, FocusOrigin, InputEvent, Key, KeyEvent,
    Modifiers, MouseButton, Point, ResetEvent, ResizeEvent, ScrollEvent, SelectionChangeEvent,
    SubmitEvent, WindowClosedEvent, WindowHiddenEvent, WindowTarget, chain_events, on_anchor_lost,
    on_anchor_visibility, on_beforeinput, on_blur, on_blur_value, on_change, on_change_bool,
    on_click, on_click_bubble, on_click_capture, on_click0, on_composition_cancel,
    on_composition_cancel_value, on_composition_end, on_composition_end_value,
    on_composition_start, on_composition_start_value, on_composition_update,
    on_composition_update_value, on_contextmenu, on_contextmenu_bubble, on_contextmenu_capture,
    on_copy, on_cut, on_dblclick, on_enter_finished, on_exit_finished, on_focus, on_focus_value,
    on_focusin, on_focusout, on_input, on_input_string, on_keydown, on_keydown_bubble,
    on_keydown_capture, on_keyup, on_keyup_bubble, on_keyup_capture, on_paste, on_reset, on_resize,
    on_scroll, on_scrollend, on_selectionchange, on_submit, on_window_closed, on_window_hidden,
};
pub use gesture::{
    GestureEvent, GestureEventKind, on_long_press, on_pan_cancel, on_pan_end, on_pan_move,
    on_pan_start, on_pinch_cancel, on_pinch_end, on_pinch_move, on_pinch_start, on_tap,
};
pub use handler::{HandlerError, HandlerOutcome, IntoHandlerOutcome, IntoHandlerPayload};
pub use part::{PartContext, PartRenderer};
pub use plan::{
    Attr, AttrValue, Children, ChildrenFactory, ComponentPlan, CssInlineStyle, CssStyleValue,
    ElementPlan, ElementRefId, ErasedRowView, ErasedStore, For, ForDriver, ForPlan, ForRows,
    ForSource, ForStore, IntoCssValue, IntoElementRef, IntoForSource, IntoNode, IntoOptionProp,
    IntoRelationTarget, IntoRoleRead, IntoStateRead, MountPlan, PartInline, PlanNode, RowView,
    SemanticsValue, ShowPlan, StoreCommitHook, StoreReader, attr, child, component, element,
    element_with_ref, for_each, for_each_windowed, for_source, intrinsic_element,
    intrinsic_element_with_ref, keyed_attr, semantic_label, semantic_relation, semantic_role,
    semantic_state, semantic_text, show, style_css, text_static,
};
pub use pointer::{
    HitLevel, HitPath, PointerButtons, PointerEvent, PointerEventKind, PointerInput, PointerType,
    Rect, WheelDelta, WheelEvent, WheelInput, on_lost_pointer_capture, on_pointer_cancel,
    on_pointer_cancel_bubble, on_pointer_cancel_capture, on_pointer_down, on_pointer_down_bubble,
    on_pointer_down_capture, on_pointer_enter, on_pointer_leave, on_pointer_move,
    on_pointer_move_bubble, on_pointer_move_capture, on_pointer_up, on_pointer_up_bubble,
    on_pointer_up_capture, on_wheel, on_wheel_bubble, on_wheel_capture,
};
pub use read::{
    FieldKey, IntoAttr, IntoText, OnceRead, Read, ReadFault, ReadIdentity, ReadSource, ReadValue,
    SourceRef,
};
