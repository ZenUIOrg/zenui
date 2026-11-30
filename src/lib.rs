//! 目标 SDK 的最小 stage-one 实现：Copy 句柄、安装的执行上下文、
//! mount-once 组件、`view!` 数据位和 retain 的行键结构。
//!
//! 本 crate 只覆盖 headless Todo 所需的行为；原生窗口、平台 IME 适配与平台能力不在其中。

#![forbid(unsafe_code)]

extern crate self as zenui;

mod context;
pub mod dispatch;
pub mod file_dialog;
pub mod menu;
mod node;
#[cfg(test)]
mod oracle;
pub mod owner;
pub mod presentation;
pub mod runtime;
pub mod session;
pub mod signal;
pub mod store;
pub mod task;
mod text_edit;
pub mod tray;
pub mod view;
pub mod window;

pub use context::Phase;
pub use dispatch::{DispatchError, NodeOperation};
pub use file_dialog::{
    FileDialogError, FileDialogKind, FileDialogOptions, FileDialogOutcome, FileDialogRequest,
    FileDialogRequestError, FileFilter,
};
pub use menu::{
    CommandError, CommandEvent, CommandSource, MenuCommand, MenuCommandState, MenuItem,
    MenuShortcut, MenuSpec, MenuStateError, ShortcutError, ShortcutKey, Submenu,
};
pub use owner::{CreationError, MountCx, Owner, mount_cx};
pub use presentation::{
    Appearance, NodeId, NodeStatus, PresentationDelta, PresentationSnapshot, PresentationUpdate,
    SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotRowBand,
    SnapshotSemantics, SnapshotText, SnapshotValue, TextEditState,
};
pub use runtime::{
    EventSource, EventTarget, FocusInfo, Intent, IntentPayload, MemoryReport, Modifiers,
    NON_WINDOWED_FOR_WARN_ROWS, ReactiveError, RefreshReport, RowWindow, Runtime,
    RuntimeDiagnostic, StorageReport, TurnBudget, TurnError, TurnOutcome, TurnReport,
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
pub use view::{
    BlurEvent, ChangeEvent, Children, ChildrenFactory, ClickEvent, Code, CompositionEvent,
    CompositionPhase, EventFlow, FocusCause, FocusEvent, For, ForSource, ForStore, HandlerError,
    HandlerOutcome, InputEvent, IntoForSource, IntoHandlerOutcome, Key, KeyEvent, MountError,
    MountPlan, MountResult, MouseButton, Point, Read, ReadFault, ReadValue, RowView, SubmitEvent,
};
pub use window::{
    ActivationId, CatalogError, CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest,
    CloseSource, DropError, DropEvent, WindowCatalog, WindowCtx, WindowError, WindowInfo,
    WindowRole, WindowSpec,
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
