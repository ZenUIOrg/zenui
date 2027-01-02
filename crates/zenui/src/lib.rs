//! ZenUI 的公共入口（Tier 1）：只包含 re-export、prelude 与规范路径模块。
//!
//! normal dependencies 只有 `zenui-asset`、`zenui-core`、`zenui-icons-lucide`、
//! `zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro`、
//! `zenui-ui` 与 `zenui-shadcn`；本 crate 不链接 `zenui-render`、`zenui-host` 或
//! `zenui-windows`，也不包含实现逻辑。
//!
//! 规范路径只有十类入口：
//!
//! - 根：runtime 发布的常用类型（[`Runtime`]、[`Signal`]、[`WindowSpec`] 等），
//!   宏（`view!`、`component`、`css!`、`recipe!`、`icon_svg!`、`icon_file!`），
//!   以及它与契约共享的词汇（[`MountCx`]、[`CreationError`]、[`EventTarget`]）。
//! - [`asset`]：零引擎图标/图像/字体/窗口图标资产词表，定义于 `zenui-asset`。
//! - [`icons`]：官方 Lucide 零未用链接开销常量图标集，定义于 `zenui-icons-lucide`。
//! - [`model`]：行模型、行身份与事务词汇，定义于 `zenui-core`。
//! - [`style`]：编译期样式词表，定义于 `zenui-style`。
//! - [`mod@view`]：输入契约（挂载计划、事件、`Read` 与挂载错误），定义于
//!   `zenui-view`；它同时是宏展开的契约路径。
//! - [`presentation`]：呈现输出契约，定义于 `zenui-presentation`。
//! - `ui`（启用 `ui-*` 或 `ui-all` 特性时导出）：组件与行为层，定义于内部 crate `zenui-ui` 与
//!   `zenui-behavior`；行为经 `zenui::ui::behavior` 暴露。
//! - `shadcn`（启用 `shadcn-*` 或 `shadcn-all` 特性时导出）：shadcn 皮肤层，定义于内部
//!   crate `zenui-shadcn`；配方与部件皮肤只在这里导出。
//! - [`prelude`]：高频类型与宏的稳定子集，不承诺完整导出。
//!
//! 一个类型只有一个规范路径；实现 crate 的内部模块不在这里重新导出。
//! 完整路径表与 crate Tier 见 facade 规范路径文档。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod presentation;
pub mod view;

// 零引擎资产与 Lucide 图标集、行模型与样式词表以模块入口转发；`#[doc(inline)]` 只影响文档显示。
#[doc(inline)]
pub use zenui_asset as asset;
/// 官方 Lucide 零未用链接开销图标常量集（`zenui-icons-lucide`）。
pub mod icons {
    pub use zenui_icons_lucide::*;
}
#[doc(inline)]
pub use zenui_core::model;
#[doc(inline)]
pub use zenui_style as style;
// 组件层是内部实现 crate；它的规范路径只有 facade 这一处，行为层经
// `zenui::ui::behavior` 暴露。默认零拉入，按需通过 `ui-*` / `ui-all` 启用。
#[cfg(feature = "ui")]
#[doc(inline)]
pub use zenui_ui as ui;
// 皮肤层同样是内部实现 crate；配方与部件皮肤的规范路径只有 facade 这一处。
// 默认零拉入，按需通过 `shadcn-*` / `shadcn-all` 启用。
#[cfg(feature = "shadcn")]
#[doc(inline)]
pub use zenui_shadcn as shadcn;

pub use zenui_core::PanicInfo;
pub use zenui_macro::{component, css, icon_file, icon_svg, recipe, view};

// 根路径只承载 runtime 发布的类型和它与输入/呈现契约共享的词汇。契约模块
// 自身的类型（挂载计划、事件、快照、样式、行模型）只经规范路径模块导出。
pub use zenui_runtime::{
    ActivationId, AnchorFact, AnchorFactSubscription, BitsetSelector, CatalogError,
    ClipboardAction, CloseError, CloseEvent, CloseOutcome, ClosePolicy, CloseRequest, CloseSource,
    CommandError, CommandEvent, CommandSource, ContextMenuError, ContextMenuReport, CreationError,
    DeadlineFault, DeadlineFaultKind, DeadlinePhase, DeadlineRegistration, DeadlineSource,
    DeadlineSourceError, DeadlineSourceId, DeliveryReport, DispatchError, DropError, DropEvent,
    ElementAnchor, ElementGeometry, ElementRef, ElementRefError, EventSource, EventTarget,
    FakeClock, Field, FieldError, FileDialogError, FileDialogKind, FileDialogOptions,
    FileDialogOutcome, FileDialogRequest, FileDialogRequestError, FileFilter, FocusInfo,
    GestureSettings, Intent, IntentPayload, KeySelector, LongPressMenuRequest, Memo, MemoryReport,
    MenuCommand, MenuCommandState, MenuItem, MenuShortcut, MenuSpec, MenuStateError, Modifiers,
    MountCx, NON_WINDOWED_FOR_WARN_ROWS, NodeContextMenuRequest, NodeOperation, Once, Owner, Phase,
    PointerSettings, PreparedDeadlines, ReactiveError, ReactiveValue, RefreshReport, RovingFocus,
    RovingMemory, RovingMove, RovingOrientation, RowField, RowStoreField, RowStoreQuery, RowWindow,
    Runtime, RuntimeClock, RuntimeDiagnostic, ScheduleQuery, ScrollRequest, ScrollRequestKind,
    SessionCtx, SessionError, SessionPolicy, SetSelector, ShortcutError, ShortcutKey, Signal,
    StorageReport, Submenu, Task, TaskError, TaskScope, TaskStatus, TaskToken, TextKeyHint,
    TextMenuCommand, TextPressHint, TrayError, TraySpec, TurnBudget, TurnError, TurnOutcome,
    TurnReport, Typeahead, TypeaheadItem, WindowCatalog, WindowCtx, WindowError, WindowInfo,
    WindowRole, WindowSpec, WindowTarget, WriteError, bitset_selector, element_ref, element_ref_in,
    hash_set_selector, key_selector, memo, memo_in, mount_cx, on_cleanup, once, set_selector,
    signal_in,
};
// `zenui_runtime::signal` 同时命名模块与函数；只取函数，模块不进入 facade。
pub use zenui_runtime::signal::signal;

// 宏契约：`component` 的展开直接引用 `::zenui::MountError`、`::zenui::MountResult`
// 与 `::zenui::MountPlan`。这三个类型的规范路径在 `view`，根别名由宏输出冻结。
pub use view::{MountError, MountPlan, MountResult};

pub mod prelude {
    //! 高频稳定类型的便利入口；不是完整导出，也不定义规范路径。
    //!
    //! 每个类型的规范路径见 crate 根文档；这里的 `RowStore` 是
    //! [`crate::model::Store`] 的 prelude 别名。

    pub use crate::asset::{IconGlyph, ImageHandle, WindowIcon};
    pub use crate::model::{Row, RowId, RowKey, RowSet, Store as RowStore};
    pub use crate::presentation::{
        Appearance, NodeId, NodeStatus, PresentationDelta, PresentationKey, PresentationSnapshot,
        PresentationUpdate, SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement,
        SnapshotMountedRow, SnapshotNode, SnapshotRowBand, SnapshotSemantics, SnapshotState,
        SnapshotText, SnapshotValue, TextEditState,
    };
    pub use crate::style::cascade::{Sheet, SheetRef, StyleSet};
    pub use crate::style::vocabulary::Role;
    pub use crate::style::{Color, Direction, Length, LengthUnit, Opacity, em, px};
    pub use crate::view::{
        AnchorLostEvent, AnchorVisibilityEvent, BeforeInputEvent, BlurEvent, ChangeEvent,
        ChangeSubject, Children, ChildrenFactory, ClassInput, ClickEvent, ClipboardEvent, Code,
        CompositionEvent, CompositionPhase, ContextMenuEvent, CssInlineStyle, CssStyleValue,
        EnterFinishedEvent, EventFlow, ExitFinishedEvent, FactTree, FocusCause, FocusEvent,
        FocusOrigin, For, ForSource, ForStore, GestureEvent, GestureEventKind, HandlerError,
        HandlerOutcome, HitLevel, HitPath, InputEvent, IntoClass, IntoCssValue, IntoForSource,
        IntoHandlerOutcome, Key, KeyEvent, MountError, MountPlan, MountResult, MouseButton,
        PartContext, PartRenderer, Point, PointerButtons, PointerEvent, PointerEventKind,
        PointerInput, PointerType, Read, ReadFault, ReadValue, Rect, ResetEvent, ResizeEvent,
        RowView, ScrollEvent, SelectionChangeEvent, StyleMountError, SubmitEvent, WheelDelta,
        WheelEvent, WheelInput, WindowClosedEvent, WindowHiddenEvent, style_css,
    };
    pub use crate::{
        ActivationId, BitsetSelector, CatalogError, ClipboardAction, CloseError, CloseEvent,
        CloseOutcome, ClosePolicy, CloseRequest, CloseSource, CommandError, CommandEvent,
        CommandSource, ContextMenuError, ContextMenuReport, CreationError, DeadlineFault,
        DeadlineFaultKind, DeadlinePhase, DeadlineRegistration, DeadlineSource,
        DeadlineSourceError, DeadlineSourceId, DeliveryReport, DispatchError, DropError, DropEvent,
        ElementAnchor, ElementGeometry, ElementRef, ElementRefError, EventSource, EventTarget,
        FakeClock, Field, FieldError, FileDialogError, FileDialogKind, FileDialogOptions,
        FileDialogOutcome, FileDialogRequest, FileDialogRequestError, FileFilter, FocusInfo,
        GestureSettings, Intent, IntentPayload, KeySelector, LongPressMenuRequest, Memo,
        MemoryReport, MenuCommand, MenuCommandState, MenuItem, MenuShortcut, MenuSpec,
        MenuStateError, Modifiers, MountCx, NodeContextMenuRequest, NodeOperation, Once, Owner,
        PanicInfo, Phase, PointerSettings, PreparedDeadlines, ReactiveError, ReactiveValue,
        RefreshReport, RowField, RowStoreField, RowStoreQuery, RowWindow, Runtime, RuntimeClock,
        ScheduleQuery, ScrollRequest, ScrollRequestKind, SessionCtx, SessionError, SessionPolicy,
        SetSelector, ShortcutError, ShortcutKey, Signal, StorageReport, Submenu, Task, TaskError,
        TaskScope, TaskStatus, TaskToken, TextKeyHint, TextMenuCommand, TextPressHint, TrayError,
        TraySpec, TurnBudget, TurnError, TurnOutcome, TurnReport, WindowCatalog, WindowCtx,
        WindowError, WindowInfo, WindowRole, WindowSpec, WindowTarget, WriteError, bitset_selector,
        component, css, element_ref, element_ref_in, hash_set_selector, icon_file, icon_svg,
        key_selector, memo, memo_in, mount_cx, on_cleanup, once, recipe, set_selector, signal,
        signal_in, view,
    };
}
