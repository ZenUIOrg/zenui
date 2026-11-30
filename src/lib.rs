//! ZenUI 的公开入口：转发 `zenui-runtime` 的运行时实现，以及 `zenui-view`、
//! `zenui-presentation` 的输入与呈现契约。
//!
//! 运行时类型在这里以既有根路径导出。`zenui-runtime` 的模块属于 Tier 3
//! 实现面：路径保留，但不作为独立文档入口，直接依赖它不承诺路径稳定。

#![forbid(unsafe_code)]

// `zenui::runtime`、`zenui::signal` 等既有模块路径保留为转发；文档入口是
// 本 crate 的根类型与 `view`/`presentation` 契约模块。
#[doc(hidden)]
pub use zenui_runtime::{
    dispatch, file_dialog, menu, owner, runtime, session, signal, store, task, tray, window,
};

pub use zenui_runtime::{
    ActivationId, CatalogError, CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest,
    CloseSource, CommandError, CommandEvent, CommandSource, CreationError, DeliveryReport,
    DispatchError, DropError, DropEvent, EventSource, EventTarget, Field, FieldError,
    FileDialogError, FileDialogKind, FileDialogOptions, FileDialogOutcome, FileDialogRequest,
    FileDialogRequestError, FileFilter, FocusInfo, Intent, IntentPayload, Memo, MemoCompute,
    MemoryReport, MenuCommand, MenuCommandState, MenuItem, MenuShortcut, MenuSpec, MenuStateError,
    Modifiers, MountCx, NON_WINDOWED_FOR_WARN_ROWS, NodeOperation, Once, Owner, Phase,
    ReactiveError, ReactiveValue, RefreshReport, RowField, RowStoreField, RowWindow, Runtime,
    RuntimeDiagnostic, SessionCtx, SessionError, SessionPolicy, ShortcutError, ShortcutKey, Signal,
    StorageReport, Store, Submenu, Task, TaskError, TaskScope, TaskStatus, TaskToken, TodoId,
    TodoRow, Transaction, TrayError, TraySpec, TurnBudget, TurnError, TurnOutcome, TurnReport,
    WindowCatalog, WindowCtx, WindowError, WindowInfo, WindowRole, WindowSpec, WriteError, WriteOp,
    memo, memo_in, mount_cx, on_cleanup, once, signal_in,
};
pub mod presentation;
pub mod view;
pub use presentation::{
    Appearance, NodeId, NodeStatus, PresentationDelta, PresentationSnapshot, PresentationUpdate,
    SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotRowBand,
    SnapshotSemantics, SnapshotText, SnapshotValue, TextEditState,
};
pub use view::{
    BlurEvent, ChangeEvent, Children, ChildrenFactory, ClickEvent, Code, CompositionEvent,
    CompositionPhase, EventFlow, FocusCause, FocusEvent, For, ForSource, ForStore, HandlerError,
    HandlerOutcome, InputEvent, IntoForSource, IntoHandlerOutcome, Key, KeyEvent, MountError,
    MountPlan, MountResult, MouseButton, Point, Read, ReadFault, ReadValue, RowView, SubmitEvent,
};
pub use zenui_core::PanicInfo;
pub use zenui_core::model;
pub use zenui_core::model::{
    FieldId, FilterId, Row, RowId, RowKey, RowSet, Store as RowStore, StoreId,
};
pub use zenui_macro::{component, view};
pub use zenui_presentation::PresentationKey;
pub use zenui_style as style;
pub use zenui_style::{
    Color, ColorRole, Condition, Length, LengthUnit, Opacity, Property, StyleDeclaration,
    StyleOrigin, StyleValue, em, px,
};
pub use zenui_view::WindowTarget;

pub mod prelude {
    pub use crate::{
        ActivationId, Appearance, BlurEvent, CatalogError, ChangeEvent, Children, ChildrenFactory,
        ClickEvent, CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest, CloseSource,
        Code, Color, ColorRole, CommandError, CommandEvent, CommandSource, CompositionEvent,
        CompositionPhase, Condition, CreationError, DeliveryReport, DispatchError, DropError,
        DropEvent, EventFlow, EventSource, EventTarget, Field, FieldError, FileDialogError,
        FileDialogKind, FileDialogOptions, FileDialogOutcome, FileDialogRequest,
        FileDialogRequestError, FileFilter, FocusCause, FocusEvent, FocusInfo, For, ForSource,
        ForStore, HandlerError, HandlerOutcome, InputEvent, Intent, IntentPayload, IntoForSource,
        IntoHandlerOutcome, Key, KeyEvent, Length, LengthUnit, Memo, MemoCompute, MemoryReport,
        MenuCommand, MenuCommandState, MenuItem, MenuShortcut, MenuSpec, MenuStateError, Modifiers,
        MountCx, MountError, MountPlan, MountResult, MouseButton, NodeId, NodeOperation,
        NodeStatus, Once, Opacity, Owner, PanicInfo, Phase, Point, PresentationDelta,
        PresentationKey, PresentationSnapshot, PresentationUpdate, Property, ReactiveError,
        ReactiveValue, Read, ReadFault, ReadValue, RefreshReport, Row, RowField, RowId, RowKey,
        RowSet, RowStore, RowStoreField, RowView, RowWindow, Runtime, SessionCtx, SessionError,
        SessionPolicy, ShortcutError, ShortcutKey, Signal, SnapshotAction, SnapshotActions,
        SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotRowBand, SnapshotSemantics,
        SnapshotText, SnapshotValue, StorageReport, Store, StyleDeclaration, StyleOrigin,
        StyleValue, Submenu, SubmitEvent, Task, TaskError, TaskScope, TaskStatus, TaskToken,
        TextEditState, TodoId, TodoRow, Transaction, TrayError, TraySpec, TurnBudget, TurnError,
        TurnOutcome, TurnReport, WindowCatalog, WindowCtx, WindowError, WindowInfo, WindowRole,
        WindowSpec, WindowTarget, WriteError, WriteOp, component, em, memo, memo_in, mount_cx,
        on_cleanup, once, px, signal, signal_in, view,
    };
    pub use zenui_core::Filter;
}
