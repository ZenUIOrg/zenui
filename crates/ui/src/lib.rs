//! ZenUI 的组件层（Tier 3 内部实现 crate）。
//!
//! 组件是平台无关的挂载单元：只使用 runtime、view、presentation 与 style 的
//! 公开契约，不依赖 renderer、host 或平台 crate；呈现仍由快照驱动。公共
//! 规范路径只有 facade 的 `zenui::ui`，行为层经 `zenui::ui::behavior` 暴露。
//!
//! 全部组件模块按 1:1 Cargo feature 垂直隔离（`default = []`），且 `zenui-behavior`
//! 为可选依赖：仅启用 `button` / `separator` / `progress` / `avatar` 等零行为原语时
//! 不编译 `zenui-behavior`。
//!
//! 宏根：内部 crate 用 `#[component(root = ::zenui_runtime)]` 与
//! `view! { root = ::zenui_runtime; … }` 显式指定根；公共用户省略该配置，
//! 默认解析 `::zenui` facade。同一套宏不需要 `extern crate … as zenui` 别名。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![allow(
    unused_braces,
    reason = "the view! macro emits braced attribute expressions"
)]
#![doc(hidden)]

#[cfg(any(feature = "button", feature = "_action-legacy", feature = "link"))]
mod action;
#[cfg(any(feature = "button", feature = "announcer"))]
mod announce_sink;
#[cfg(feature = "announcer")]
mod announcer;
#[cfg(feature = "autocomplete")]
pub mod autocomplete;
#[cfg(feature = "breadcrumb")]
mod breadcrumb;
#[cfg(feature = "calendar")]
mod calendar;
#[cfg(feature = "checkbox")]
mod checkbox;
#[cfg(feature = "combobox")]
pub mod combobox;
#[cfg(feature = "command-palette")]
mod command_palette;
#[cfg(any(feature = "_prop", feature = "_change"))]
mod control;
#[cfg(feature = "data-grid")]
mod data_grid;
#[cfg(feature = "date-picker")]
mod date_picker;
#[cfg(feature = "date-range")]
mod date_range;
#[cfg(feature = "dialog")]
mod dialog;
#[cfg(feature = "disclosure")]
mod disclosure;
#[cfg(feature = "drag-reorder")]
mod drag_reorder;
#[cfg(feature = "drop-zone")]
mod drop_zone;
#[cfg(any(
    feature = "avatar",
    feature = "image",
    feature = "meter",
    feature = "progress",
    feature = "separator",
))]
mod feedback;
#[cfg(feature = "field")]
mod field;
#[cfg(feature = "file-picker")]
mod file_picker;
#[cfg(feature = "form")]
mod form;
#[cfg(feature = "_form-bridge")]
mod form_bridge;
#[cfg(feature = "input")]
mod input;
#[cfg(feature = "listbox")]
pub mod listbox;
#[cfg(feature = "menu")]
pub mod menu;
#[cfg(feature = "native-select")]
mod native_select;
#[cfg(feature = "number-input")]
mod number_input;
#[cfg(feature = "_overlay-arrow")]
mod overlay_arrow;
#[cfg(feature = "overlay-host")]
mod overlay_host;
#[cfg(feature = "_overlay-shell")]
mod overlay_shell;
#[cfg(feature = "pagination")]
mod pagination;
#[cfg(feature = "_prop")]
mod prop;
#[cfg(feature = "_props")]
mod props;
#[cfg(feature = "radio")]
mod radio;
#[cfg(feature = "resizable-split")]
mod resizable_split;
#[cfg(feature = "scroll-view")]
mod scroll_view;
#[cfg(feature = "search-input")]
mod search_input;
#[cfg(feature = "segmented")]
mod segmented;
#[cfg(feature = "select")]
pub mod select;
#[cfg(feature = "sheet")]
mod sheet;
#[cfg(feature = "slider")]
mod slider;
#[cfg(feature = "switch")]
mod switch;
#[cfg(feature = "table")]
mod table;
#[cfg(feature = "tabs")]
mod tabs;
#[cfg(feature = "text-field")]
mod text_field;
#[cfg(feature = "textarea")]
mod textarea;
#[cfg(feature = "time-picker")]
mod time_picker;
#[cfg(feature = "toggle")]
mod toggle;
#[cfg(feature = "toolbar")]
mod toolbar;
#[cfg(feature = "tree")]
mod tree;
#[cfg(feature = "visually-hidden")]
mod visually_hidden;

#[cfg(test)]
mod test_seam;

#[cfg(test)]
use zenui_macro::{component, view};
#[cfg(test)]
use zenui_runtime::once;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[cfg(test)]
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_view::{MountPlan, MountResult};

#[cfg(feature = "link")]
pub use action::Link;
#[cfg(feature = "_action-legacy")]
pub use action::{
    ActionIconPosition, ActionOptions, ActionSize, ActionVariant, ActivateHandler,
    IconActionOptions, LinkOptions,
};
#[cfg(feature = "button")]
pub use action::{Button, ButtonType, DEFAULT_PENDING_ANNOUNCEMENT, PENDING_ANNOUNCEMENT_DELAY};
#[cfg(feature = "announcer")]
pub use announcer::AnnouncerHost;
#[cfg(feature = "autocomplete")]
pub use autocomplete::{
    Autocomplete, AutocompleteHandle, AutocompleteOptions, AutocompleteSelectHandler,
};
#[cfg(feature = "breadcrumb")]
pub use breadcrumb::{Breadcrumb, BreadcrumbItem, BreadcrumbOptions};
#[cfg(feature = "calendar")]
pub use calendar::{
    Calendar, CalendarHandler, CalendarMonth, CalendarMonthHandler, CalendarOptions, CalendarValue,
    DateRangeHandler, DateRangeValue, RangeCalendar, RangeCalendarOptions,
};
#[cfg(feature = "checkbox")]
pub use checkbox::{
    Checkbox, CheckboxContext, CheckboxController, CheckboxIndicator, CheckboxValue, CheckedState,
};
#[cfg(feature = "combobox")]
pub use combobox::{
    Combobox, ComboboxExternal, ComboboxFilter, ComboboxHandle, ComboboxInputHandler,
    ComboboxMatches, ComboboxMatchesSource, ComboboxOpen, ComboboxOpenChange, ComboboxOptions,
    ComboboxSelectHandler, ComboboxText,
};
#[cfg(feature = "command-palette")]
pub use command_palette::{
    CommandEntry, CommandExternal, CommandFilter, CommandMatches, CommandMatchesSource,
    CommandPalette, CommandPaletteController, CommandPaletteOpen, CommandPaletteOpenChange,
    CommandPaletteOptions, CommandPaletteQuery, CommandPaletteQueryChange,
    CommandPaletteSelectHandler, CommandRecents,
};
#[cfg(feature = "_change")]
pub use control::{BoolChange, StringChange, StringsChange};
#[cfg(feature = "_prop")]
pub use control::{BoolProp, DirectionProp};
#[cfg(feature = "data-grid")]
pub use data_grid::{
    DataGrid, DataGridCellEdit, DataGridColumnOrder, DataGridColumnWidths, DataGridCompare,
    DataGridEditHandler, DataGridEditMode, DataGridOptions, DataGridOrderChange, DataGridRowKey,
    DataGridSort, DataGridSortChange, DataGridSortDirection, DataGridSortKey, DataGridWidthChange,
    DataGridWidths,
};
#[cfg(feature = "date-picker")]
pub use date_picker::{
    DatePicker, DatePickerHandler, DatePickerOpen, DatePickerOpenChange, DatePickerOptions,
    DatePickerValue,
};
#[cfg(feature = "date-range")]
pub use date_range::{DateRangePicker, DateRangePickerOptions};
#[cfg(feature = "dialog")]
pub use dialog::{
    AlertDialog, AlertDialogOptions, Dialog, DialogActionHandler, DialogChangeHandler,
    DialogCloseHandler, DialogController, DialogOpen, DialogOptions,
};
#[cfg(feature = "disclosure")]
pub use disclosure::{
    Accordion, AccordionExpansion, AccordionHandler, AccordionItem, AccordionOptions,
    AccordionPolicy, Collapsible, CollapsibleHandler, CollapsibleOpen, CollapsibleOptions,
};
#[cfg(feature = "drag-reorder")]
pub use drag_reorder::{
    DragReorder, DragReorderOptions, ReorderHandler, ReorderItem, ReorderOrder, ReorderSelection,
    ReorderSelectionHandler,
};
#[cfg(feature = "drop-zone")]
pub use drop_zone::{
    DropZone, DropZoneAccept, DropZoneController, DropZoneHandler, DropZoneOptions, DropZoneReport,
};
#[cfg(any(feature = "progress", feature = "meter"))]
pub use feedback::NumberProp;
#[cfg(feature = "avatar")]
pub use feedback::{
    Avatar, AvatarContext, AvatarFallback, AvatarImage, AvatarLoadingStatus, AvatarStatus,
    avatar_initials,
};
#[cfg(feature = "image")]
pub use feedback::{Image, ImageOptions, ImageRadius, ImageSource};
#[cfg(feature = "meter")]
pub use feedback::{Meter, MeterOptions, ProgressSize};
#[cfg(feature = "progress")]
pub use feedback::{
    Progress, ProgressContext, ProgressIndicator, ProgressLabel, ProgressReading, ProgressStatus,
    ProgressTrack, ProgressValue,
};
#[cfg(feature = "separator")]
pub use feedback::{Separator, SeparatorOrientation};
#[cfg(feature = "field")]
pub use field::{Field, FieldContext, FieldControl, FieldOptions, FieldSubmitHandler};
#[cfg(feature = "file-picker")]
pub use file_picker::{
    FilePicker, FilePickerController, FilePickerError, FilePickerOptions, FilePickerPresenter,
    FilePickerResult, FilePickerResultHandler, FilePickerScope, FilePickerStatus,
};
#[cfg(feature = "form")]
pub use form::{
    Form, FormCancelHandler, FormController, FormOptions, FormRejectHandler, FormResetHandler,
    FormSubmitHandler,
};
#[cfg(feature = "_form-bridge")]
pub use form_bridge::FormField;
#[cfg(feature = "input")]
pub use input::{Input, InputController, InputSubmit, InputValue, TextareaSubmitShortcut};
#[cfg(feature = "listbox")]
pub use listbox::{
    ListEntry, ListGroup, ListOption, ListSelection, ListSelectionChange, Listbox, ListboxOptions,
};
#[cfg(feature = "menu")]
pub use menu::{
    DropdownMenu, DropdownMenuOptions, Menu, MenuActivate, MenuCheckboxItem, MenuChecked,
    MenuCheckedChange, MenuDismiss, MenuEntry, MenuGroup, MenuHandle, MenuItem, MenuOpen,
    MenuOpenChange, MenuOptions, MenuRadioItem, MenuSelection, MenuSubmenu,
};
#[cfg(feature = "native-select")]
pub use native_select::{
    NativeSelect, NativeSelectContext, NativeSelectContextBuilder, NativeSelectController,
    NativeSelectOpen, NativeSelectOpenChange, NativeSelectOptGroup, NativeSelectOption,
    NativeSelectValue,
};
#[cfg(feature = "number-input")]
pub use number_input::{NumberInput, NumberInputHandler, NumberInputInitial, NumberInputOptions};
#[cfg(feature = "overlay-host")]
pub use overlay_host::{
    ConfirmAnswer, ConfirmOutcome, ConfirmRequest, OverlayDiagnostic, OverlayDiagnosticKind,
    OverlayEntry, OverlayEntryId, OverlayEntryKind, OverlayHost, OverlayHostGuard, OverlayRegistry,
    OverlaySubscription,
};
#[cfg(feature = "pagination")]
pub use pagination::{Pagination, PaginationCurrent, PaginationHandler, PaginationOptions};
#[cfg(any(
    feature = "field",
    feature = "form",
    feature = "drop-zone",
    feature = "file-picker",
))]
pub use prop::FieldFlag;
#[cfg(feature = "radio")]
pub use radio::{
    Radio, RadioGroup, RadioGroupContext, RadioGroupContextBuilder, RadioGroupController,
    RadioIndicator, RadioOrientation, RadioValue,
};
#[cfg(feature = "resizable-split")]
pub use resizable_split::{
    ResizableSplit, SplitHandler, SplitOptions, SplitOrientation, SplitRatio,
};
#[cfg(feature = "scroll-view")]
pub use scroll_view::{ScrollView, ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};
#[cfg(feature = "search-input")]
pub use search_input::{SearchInput, SearchInputOptions};
#[cfg(feature = "segmented")]
pub use segmented::{
    SegmentEntry, SegmentedChange, SegmentedControl, SegmentedOptions, SegmentedSelection,
};
#[cfg(feature = "select")]
pub use select::{Select, SelectHandle, SelectOpen, SelectOpenChange, SelectOptions};
#[cfg(feature = "sheet")]
pub use sheet::{
    Drawer, DrawerController, Sheet, SheetChangeHandler, SheetCloseHandler, SheetController,
    SheetOpen, SheetOptions, SheetSide,
};
#[cfg(feature = "slider")]
pub use slider::{
    Slider, SliderChange, SliderChangeDetails, SliderCommit, SliderCommitDetails, SliderContext,
    SliderContextBuilder, SliderControl, SliderController, SliderFormat, SliderIndicator,
    SliderOrientation, SliderRange, SliderThumb, SliderThumbAlignment, SliderTrack, SliderValue,
    SliderValues,
};
#[cfg(feature = "switch")]
pub use switch::{Switch, SwitchContext, SwitchController, SwitchThumb, SwitchValue};
#[cfg(feature = "table")]
pub use table::{
    Table, TableActivate, TableColumn, TableColumnWidth, TableOptions, TableRow, TableRowKey,
    TableSelection, TableSelectionChange, TableStore,
};
#[cfg(feature = "tabs")]
pub use tabs::{TabEntry, Tabs, TabsHandler, TabsOptions, TabsSelection};
#[cfg(feature = "text-field")]
pub use text_field::{
    PasswordInput, TextField, TextFieldHandler, TextFieldOptions, TextFieldValue,
};
#[cfg(feature = "textarea")]
pub use textarea::{Textarea, TextareaHandler, TextareaOptions, TextareaValue};
#[cfg(feature = "time-picker")]
pub use time_picker::{TimePicker, TimePickerHandler, TimePickerOptions, TimePickerValue};
#[cfg(feature = "toggle")]
pub use toggle::{
    Toggle, ToggleController, ToggleGroup, ToggleGroupContext, ToggleGroupContextBuilder,
    ToggleGroupController, ToggleGroupOrientation, ToggleGroupValue, ToggleValue,
};
#[cfg(feature = "toolbar")]
pub use toolbar::{
    Toolbar, ToolbarButton, ToolbarFocus, ToolbarGroup, ToolbarIconButton, ToolbarItem,
    ToolbarOptions, ToolbarToggleButton,
};
#[cfg(feature = "tree")]
pub use tree::{
    Tree, TreeCheckHandler, TreeChecked, TreeChildren, TreeExpandHandler, TreeExpansion, TreeNode,
    TreeOptions, TreeSelectHandler, TreeSelection,
};
#[cfg(feature = "visually-hidden")]
pub use visually_hidden::VisuallyHidden;
#[cfg(feature = "behavior")]
pub use zenui_behavior as behavior;

#[cfg(feature = "popover")]
mod popover;
#[cfg(feature = "toast")]
mod toast;
#[cfg(feature = "tooltip")]
mod tooltip;

#[cfg(feature = "popover")]
pub use popover::{
    Popconfirm, PopconfirmHandler, PopconfirmOptions, Popover, PopoverChangeHandler,
    PopoverController, PopoverOpen, PopoverOptions, PopoverTrigger,
};
#[cfg(feature = "toast")]
pub use toast::{
    ToastAction, ToastClosed, ToastHost, ToastOptions, ToastPlacement, ToastQueue, ToastRequest,
    ToastSlot, ToastVariant,
};
#[cfg(feature = "tooltip")]
pub use tooltip::{HoverCard, Tooltip, TooltipController, TooltipOptions};

/// 编译期下沉 UI 内部组件配方表（经 Tailwind 4.3.5 + `CapabilityMatrix::CURRENT` 校验，
/// 直接复用 `recipe!` 内部单静态表，零冗余外层 `OnceLock`/`LazyLock` 包装）。
#[allow(unused_macros)]
macro_rules! ui_recipe {
    ($classes:literal) => {
        ::zenui_macro::recipe!(root = ::zenui_runtime; $classes)
    };
}
#[allow(unused_imports)]
pub(crate) use ui_recipe;

/// 单张或多张编译期 `recipe!` 样式表的统一参数契约。
#[allow(dead_code)]
pub(crate) trait IntoUiRecipes {
    fn apply_recipes(self, node: zenui_view::PlanNode) -> zenui_view::PlanNode;
}

impl IntoUiRecipes for &'static zenui_style::cascade::Sheet {
    fn apply_recipes(self, node: zenui_view::PlanNode) -> zenui_view::PlanNode {
        if self.is_empty() {
            node
        } else {
            node.with_recipe_sheet(self)
        }
    }
}

impl IntoUiRecipes for &[&'static zenui_style::cascade::Sheet] {
    fn apply_recipes(self, mut node: zenui_view::PlanNode) -> zenui_view::PlanNode {
        for &sheet in self {
            node = sheet.apply_recipes(node);
        }
        node
    }
}

impl<const N: usize> IntoUiRecipes for [&'static zenui_style::cascade::Sheet; N] {
    fn apply_recipes(self, node: zenui_view::PlanNode) -> zenui_view::PlanNode {
        self.as_slice().apply_recipes(node)
    }
}

/// 构造单引擎 UI 元素：挂载编译期 `recipe!` 样式表（落入 `Origin::Components`）与统一 `CssInlineStyle`。
#[allow(dead_code)]
pub(crate) fn ui_element(
    tag: &'static str,
    attrs: Vec<zenui_view::Attr>,
    recipes: impl IntoUiRecipes,
    css_styles: Vec<zenui_view::CssInlineStyle>,
    children: Vec<zenui_view::PlanNode>,
) -> zenui_view::PlanNode {
    let mut node = recipes.apply_recipes(zenui_view::element(tag, attrs, children));
    for style in css_styles {
        node = node.with_css_style(style.property, style.value);
    }
    node
}

/// 构造带 `ElementRef` 绑定的单引擎 UI 元素。
#[allow(dead_code)]
pub(crate) fn ui_element_with_ref(
    tag: &'static str,
    element_ref: impl zenui_view::IntoElementRef,
    attrs: Vec<zenui_view::Attr>,
    recipes: impl IntoUiRecipes,
    css_styles: Vec<zenui_view::CssInlineStyle>,
    children: Vec<zenui_view::PlanNode>,
) -> zenui_view::PlanNode {
    let mut node = recipes.apply_recipes(zenui_view::element_with_ref(
        tag,
        element_ref,
        attrs,
        children,
    ));
    for style in css_styles {
        node = node.with_css_style(style.property, style.value);
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_runtime::Runtime;

    #[component(root = ::zenui_runtime)]
    fn ProofText(text: impl Into<String>) -> MountResult<MountPlan> {
        let text = text.into();
        view! {
            root = ::zenui_runtime;
            <text>{once(text)}</text>
        }
    }

    #[test]
    fn the_proof_component_mounts_through_the_internal_macro_root() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { root = ::zenui_runtime; <ProofText text="label" /> })
            .expect("mount");
        assert_eq!(runtime.texts(), vec!["label"]);
    }
}
