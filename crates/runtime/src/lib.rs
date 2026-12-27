//! ZenUI 的无平台运行时：响应式句柄、挂载与 turn 引擎、窗口/会话/菜单/
//! 托盘/任务，以及呈现快照的发布。
//!
//! 本 crate 是 `zenui` facade 的实现层（Tier 3），公开路径由 facade 定义，
//! 直接依赖它不承诺路径稳定。它只依赖 `zenui-core`、`zenui-style`、
//! `zenui-presentation` 与 `zenui-view`，不链接 renderer 或平台 host。
//!
//! 不变量：runtime 是挂载树、turn、焦点与 close epoch 的唯一所有者；host 只
//! 驱动原生消息与 surface，不保留第二份关闭决定或编辑状态（`ADR-0007`）。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate self as zenui;

pub mod clock;
mod context;
pub mod dispatch;
pub mod element_ref;
pub mod file_dialog;
pub mod menu;
mod node;
pub mod owner;
#[allow(dead_code)]
mod reactive;
pub mod roving;
pub mod runtime;
pub mod selector;
pub mod session;
pub mod signal;
pub mod store;
pub mod task;
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support;
mod text_edit;
pub mod tray;
pub mod window;

pub use clock::{FakeClock, RuntimeClock};
pub use context::Phase;
pub use dispatch::{DispatchError, NodeOperation};
pub use element_ref::{
    ElementAnchor, ElementGeometry, ElementRef, ElementRefError, ScrollRequest, ScrollRequestKind,
    element_ref, element_ref_in,
};
pub use file_dialog::{
    FileDialogError, FileDialogKind, FileDialogOptions, FileDialogOutcome, FileDialogRequest,
    FileDialogRequestError, FileFilter,
};
pub use menu::{
    CommandError, CommandEvent, CommandSource, MenuCommand, MenuCommandState, MenuItem,
    MenuShortcut, MenuSpec, MenuStateError, ShortcutError, ShortcutKey, Submenu, TextMenuCommand,
};
pub use owner::{CreationError, MountCx, Owner, mount_cx};
pub use roving::{
    RovingFocus, RovingMemory, RovingMove, RovingOrientation, Typeahead, TypeaheadItem,
};
pub use runtime::facts::{AnchorFact, AnchorFactSubscription, OpenObservation};
pub use runtime::{
    ChangeSubject, ClipboardAction, ContextMenuError, ContextMenuReport, EventSource, EventTarget,
    FocusInfo, GestureSettings, Intent, IntentPayload, LongPressMenuRequest, MemoryReport,
    Modifiers, NON_WINDOWED_FOR_WARN_ROWS, NodeContextMenuRequest, PointerSettings, ReactiveError,
    RefreshReport, RowWindow, Runtime, RuntimeDiagnostic, StorageReport, TextKeyHint,
    TextPressHint, TurnBudget, TurnError, TurnOutcome, TurnReport,
};
pub use runtime::{
    DeadlineFault, DeadlineFaultKind, DeadlinePhase, DeadlineRegistration, DeadlineSource,
    DeadlineSourceError, DeadlineSourceId, FactFailure, PreparedDeadlines, ScheduleQuery,
};
pub use selector::{
    BitsetSelector, KeySelector, SetSelector, bitset_selector, hash_set_selector, key_selector,
    set_selector,
};
pub use session::{SessionCtx, SessionError, SessionPolicy};
pub use signal::{
    Memo, MemoCompute, Once, ReactiveValue, Signal, memo, memo_in, on_cleanup, once, signal,
    signal_in,
};
pub use store::{
    Field, FieldError, RowField, RowStoreField, Store, TodoId, TodoRow, Transaction, WriteError,
    WriteOp,
};
pub use task::{DeliveryReport, Task, TaskError, TaskScope, TaskStatus, TaskToken};
pub use tray::{TrayError, TraySpec};
pub use window::{
    ActivationId, CatalogError, CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest,
    CloseSource, DropError, DropEvent, WindowCatalog, WindowCtx, WindowError, WindowInfo,
    WindowRole, WindowSpec,
};
pub use zenui_core::model;
pub use zenui_core::model::{
    FieldId, FilterId, Row, RowId, RowKey, RowSet, Store as RowStore, StoreId,
};
pub use zenui_presentation::{NodeId, PresentationKey};
pub use zenui_style as style;
pub use zenui_view as view;
pub use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, BeforeInputEvent, BlurEvent, ChangeEvent, Children,
    ChildrenFactory, ClickEvent, ClipboardEvent, Code, CompositionEvent, CompositionPhase,
    ContextMenuEvent, EnterFinishedEvent, EventFlow, ExitFinishedEvent, FactTree, FocusCause,
    FocusEvent, FocusOrigin, For, ForSource, ForStore, GestureEvent, GestureEventKind,
    HandlerError, HandlerOutcome, HitLevel, HitPath, InputEvent, IntoForSource, IntoHandlerOutcome,
    Key, KeyEvent, MountError, MountPlan, MountResult, MouseButton, Point, PointerButtons,
    PointerEvent, PointerEventKind, PointerInput, PointerType, Read, ReadFault, ReadValue, Rect,
    ResetEvent, ResizeEvent, RowView, ScrollEvent, SelectionChangeEvent, StyleMountError,
    SubmitEvent, WheelDelta, WheelEvent, WheelInput, WindowClosedEvent, WindowHiddenEvent,
    WindowTarget,
};

#[cfg(test)]
pub use zenui_macro::{component, css, view};

pub mod prelude {
    //! 高频公共类型的便利导入入口。
    //!
    //! 与 facade 的 `zenui::prelude` 同源；它只是便利集合，不定义规范路径，
    //! 也不承诺完整导出，稳定导入应使用 facade 的规范路径。

    pub use crate::{
        ActivationId, BeforeInputEvent, BitsetSelector, BlurEvent, CatalogError, ChangeEvent,
        ChangeSubject, Children, ChildrenFactory, ClickEvent, ClipboardAction, ClipboardEvent,
        CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest, CloseSource, Code,
        CommandError, CommandEvent, CommandSource, CompositionEvent, CompositionPhase,
        ContextMenuError, ContextMenuEvent, ContextMenuReport, CreationError, DeadlineFault,
        DeadlineFaultKind, DeadlinePhase, DeadlineRegistration, DeadlineSource,
        DeadlineSourceError, DeadlineSourceId, DeliveryReport, DispatchError, DropError, DropEvent,
        ElementAnchor, ElementGeometry, ElementRef, ElementRefError, EventFlow, EventSource,
        EventTarget, FakeClock, Field, FieldError, FileDialogError, FileDialogKind,
        FileDialogOptions, FileDialogOutcome, FileDialogRequest, FileDialogRequestError,
        FileFilter, FocusCause, FocusEvent, FocusInfo, FocusOrigin, For, ForSource, ForStore,
        GestureEvent, GestureEventKind, GestureSettings, HandlerError, HandlerOutcome, HitLevel,
        HitPath, InputEvent, Intent, IntentPayload, IntoForSource, IntoHandlerOutcome, Key,
        KeyEvent, KeySelector, LongPressMenuRequest, Memo, MemoCompute, MemoryReport, MenuCommand,
        MenuCommandState, MenuItem, MenuShortcut, MenuSpec, MenuStateError, Modifiers, MountCx,
        MountError, MountPlan, MountResult, MouseButton, NodeContextMenuRequest, NodeOperation,
        Once, Owner, Phase, Point, PointerButtons, PointerEvent, PointerEventKind, PointerInput,
        PointerSettings, PointerType, PreparedDeadlines, ReactiveError, ReactiveValue, Read,
        ReadFault, ReadValue, Rect, RefreshReport, ResetEvent, ResizeEvent, RowField,
        RowStoreField, RowView, RowWindow, Runtime, RuntimeClock, ScheduleQuery, ScrollEvent,
        ScrollRequest, ScrollRequestKind, SelectionChangeEvent, SessionCtx, SessionError,
        SessionPolicy, SetSelector, ShortcutError, ShortcutKey, Signal, StorageReport, Store,
        Submenu, SubmitEvent, Task, TaskError, TaskScope, TaskStatus, TaskToken, TextKeyHint,
        TextMenuCommand, TextPressHint, TodoId, TodoRow, Transaction, TrayError, TraySpec,
        TurnBudget, TurnError, TurnOutcome, TurnReport, WheelDelta, WheelEvent, WheelInput,
        WindowCatalog, WindowCtx, WindowError, WindowInfo, WindowRole, WindowSpec, WindowTarget,
        WriteError, WriteOp, bitset_selector, element_ref, element_ref_in, hash_set_selector,
        key_selector, memo, memo_in, mount_cx, on_cleanup, once, set_selector, signal, signal_in,
    };
    #[cfg(test)]
    pub use crate::{component, view};
    pub use zenui_core::model::{Row, RowId, RowKey, RowSet, Store as RowStore};
    pub use zenui_core::{Filter, PanicInfo};
    pub use zenui_presentation::{
        Appearance, NodeId, NodeStatus, PresentationDelta, PresentationKey, PresentationSnapshot,
        PresentationUpdate, SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement,
        SnapshotMountedRow, SnapshotNode, SnapshotRowBand, SnapshotSemantics, SnapshotState,
        SnapshotText, SnapshotValue, TextEditState,
    };
    pub use zenui_style::{Color, Direction, Length, LengthUnit, Opacity, em, px};
}
