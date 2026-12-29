//! ZenUI 的组件层（Tier 3 内部实现 crate）。
//!
//! 组件是平台无关的挂载单元：只使用 runtime、view、presentation 与 style 的
//! 公开契约，不依赖 renderer、host 或平台 crate；呈现仍由快照驱动。公共
//! 规范路径只有 facade 的 `zenui::ui`，行为层经 `zenui::ui::behavior` 暴露。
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

mod action;
mod announcer;
pub mod autocomplete;
mod breadcrumb;
mod calendar;
mod checkbox;
pub mod combobox;
mod command_palette;
mod control;
mod data_grid;
mod date_picker;
mod date_range;
mod dialog;
mod disclosure;
mod drag_reorder;
mod drop_zone;
mod feedback;
mod field;
mod file_picker;
mod form;
mod input;
pub mod listbox;
pub mod menu;
mod native_select;
mod number_input;
mod overlay_arrow;
mod overlay_host;
mod overlay_shell;
mod pagination;
mod props;
mod radio;
mod resizable_split;
mod scroll_view;
mod search_input;
mod segmented;
pub mod select;
mod sheet;
mod slider;
mod switch;
mod table;
mod tabs;
mod text_field;
mod textarea;
mod time_picker;
mod toggle;
mod toolbar;
mod tree;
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

pub use action::{
    ActionIconPosition, ActionOptions, ActionSize, ActionVariant, ActivateHandler, Button,
    ButtonType, DEFAULT_PENDING_ANNOUNCEMENT, IconActionOptions, Link, LinkOptions,
    PENDING_ANNOUNCEMENT_DELAY,
};
pub use announcer::AnnouncerHost;
pub use autocomplete::{
    Autocomplete, AutocompleteHandle, AutocompleteOptions, AutocompleteSelectHandler,
};
pub use breadcrumb::{Breadcrumb, BreadcrumbItem, BreadcrumbOptions};
pub use calendar::{
    Calendar, CalendarHandler, CalendarMonth, CalendarMonthHandler, CalendarOptions, CalendarValue,
    DateRangeHandler, DateRangeValue, RangeCalendar, RangeCalendarOptions,
};
pub use checkbox::{
    Checkbox, CheckboxContext, CheckboxController, CheckboxIndicator, CheckboxValue, CheckedState,
};
pub use combobox::{
    Combobox, ComboboxExternal, ComboboxFilter, ComboboxHandle, ComboboxInputHandler,
    ComboboxMatches, ComboboxMatchesSource, ComboboxOpen, ComboboxOpenChange, ComboboxOptions,
    ComboboxSelectHandler, ComboboxText,
};
pub use command_palette::{
    CommandEntry, CommandExternal, CommandFilter, CommandMatches, CommandMatchesSource,
    CommandPalette, CommandPaletteController, CommandPaletteOpen, CommandPaletteOpenChange,
    CommandPaletteOptions, CommandPaletteQuery, CommandPaletteQueryChange,
    CommandPaletteSelectHandler, CommandRecents,
};
pub use control::{BoolChange, BoolProp, DirectionProp, StringChange, StringsChange};
pub use data_grid::{
    DataGrid, DataGridCellEdit, DataGridColumnOrder, DataGridColumnWidths, DataGridCompare,
    DataGridEditHandler, DataGridEditMode, DataGridOptions, DataGridOrderChange, DataGridRowKey,
    DataGridSort, DataGridSortChange, DataGridSortDirection, DataGridSortKey, DataGridWidthChange,
    DataGridWidths,
};
pub use date_picker::{
    DatePicker, DatePickerHandler, DatePickerOpen, DatePickerOpenChange, DatePickerOptions,
    DatePickerValue,
};
pub use date_range::{DateRangePicker, DateRangePickerOptions};
pub use dialog::{
    AlertDialog, AlertDialogOptions, Dialog, DialogActionHandler, DialogChangeHandler,
    DialogCloseHandler, DialogController, DialogOpen, DialogOptions,
};
pub use disclosure::{
    Accordion, AccordionExpansion, AccordionHandler, AccordionItem, AccordionOptions,
    AccordionPolicy, Collapsible, CollapsibleHandler, CollapsibleOpen, CollapsibleOptions,
};
pub use drag_reorder::{
    DragReorder, DragReorderOptions, ReorderHandler, ReorderItem, ReorderOrder, ReorderSelection,
    ReorderSelectionHandler,
};
pub use drop_zone::{
    DropZone, DropZoneAccept, DropZoneController, DropZoneHandler, DropZoneOptions, DropZoneReport,
};
pub use feedback::{
    Avatar, AvatarContext, AvatarFallback, AvatarImage, AvatarLoadingStatus, AvatarStatus, Image,
    ImageOptions, ImageRadius, ImageSource, Meter, MeterOptions, NumberProp, Progress,
    ProgressContext, ProgressIndicator, ProgressLabel, ProgressReading, ProgressSize,
    ProgressStatus, ProgressTrack, ProgressValue, Separator, SeparatorOrientation, avatar_initials,
};
pub use field::{Field, FieldContext, FieldControl, FieldFlag, FieldOptions, FieldSubmitHandler};
pub use file_picker::{
    FilePicker, FilePickerController, FilePickerError, FilePickerOptions, FilePickerPresenter,
    FilePickerResult, FilePickerResultHandler, FilePickerScope, FilePickerStatus,
};
pub use form::{
    Form, FormCancelHandler, FormController, FormField, FormOptions, FormRejectHandler,
    FormResetHandler, FormSubmitHandler,
};
pub use input::{Input, InputController, InputSubmit, InputValue, TextareaSubmitShortcut};
pub use listbox::{
    ListEntry, ListGroup, ListOption, ListSelection, ListSelectionChange, Listbox, ListboxOptions,
};
pub use menu::{
    DropdownMenu, DropdownMenuOptions, Menu, MenuActivate, MenuCheckboxItem, MenuChecked,
    MenuCheckedChange, MenuDismiss, MenuEntry, MenuGroup, MenuHandle, MenuItem, MenuOpen,
    MenuOpenChange, MenuOptions, MenuRadioItem, MenuSelection, MenuSubmenu,
};
pub use native_select::{
    NativeSelect, NativeSelectContext, NativeSelectContextBuilder, NativeSelectController,
    NativeSelectOpen, NativeSelectOpenChange, NativeSelectOptGroup, NativeSelectOption,
    NativeSelectValue,
};
pub use number_input::{NumberInput, NumberInputHandler, NumberInputInitial, NumberInputOptions};
pub use overlay_host::{
    ConfirmAnswer, ConfirmOutcome, ConfirmRequest, OverlayDiagnostic, OverlayDiagnosticKind,
    OverlayEntry, OverlayEntryId, OverlayEntryKind, OverlayHost, OverlayHostGuard, OverlayRegistry,
    OverlaySubscription,
};
pub use pagination::{Pagination, PaginationCurrent, PaginationHandler, PaginationOptions};
pub use radio::{
    Radio, RadioGroup, RadioGroupContext, RadioGroupContextBuilder, RadioGroupController,
    RadioIndicator, RadioOrientation, RadioValue,
};
pub use resizable_split::{
    ResizableSplit, SplitHandler, SplitOptions, SplitOrientation, SplitRatio,
};
pub use scroll_view::{ScrollView, ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};
pub use search_input::{SearchInput, SearchInputOptions};
pub use segmented::{
    SegmentEntry, SegmentedChange, SegmentedControl, SegmentedOptions, SegmentedSelection,
};
pub use select::{Select, SelectHandle, SelectOpen, SelectOpenChange, SelectOptions};
pub use sheet::{
    Drawer, DrawerController, Sheet, SheetChangeHandler, SheetCloseHandler, SheetController,
    SheetOpen, SheetOptions, SheetSide,
};
pub use slider::{
    Slider, SliderChange, SliderChangeDetails, SliderCommit, SliderCommitDetails, SliderContext,
    SliderContextBuilder, SliderControl, SliderController, SliderFormat, SliderIndicator,
    SliderOrientation, SliderRange, SliderThumb, SliderThumbAlignment, SliderTrack, SliderValue,
    SliderValues,
};
pub use switch::{Switch, SwitchContext, SwitchController, SwitchThumb, SwitchValue};
pub use table::{
    Table, TableActivate, TableColumn, TableColumnWidth, TableOptions, TableRow, TableRowKey,
    TableSelection, TableSelectionChange, TableStore,
};
pub use tabs::{TabEntry, Tabs, TabsHandler, TabsOptions, TabsSelection};
pub use text_field::{
    PasswordInput, TextField, TextFieldHandler, TextFieldOptions, TextFieldValue,
};
pub use textarea::{Textarea, TextareaHandler, TextareaOptions, TextareaValue};
pub use time_picker::{TimePicker, TimePickerHandler, TimePickerOptions, TimePickerValue};
pub use toggle::{
    Toggle, ToggleController, ToggleGroup, ToggleGroupContext, ToggleGroupContextBuilder,
    ToggleGroupController, ToggleGroupOrientation, ToggleGroupValue, ToggleValue,
};
pub use toolbar::{
    Toolbar, ToolbarButton, ToolbarFocus, ToolbarGroup, ToolbarIconButton, ToolbarItem,
    ToolbarOptions, ToolbarToggleButton,
};
pub use tree::{
    Tree, TreeCheckHandler, TreeChecked, TreeChildren, TreeExpandHandler, TreeExpansion, TreeNode,
    TreeOptions, TreeSelectHandler, TreeSelection,
};
pub use visually_hidden::VisuallyHidden;
pub use zenui_behavior as behavior;

mod popover;
mod toast;
mod tooltip;

pub use popover::{
    Popconfirm, PopconfirmHandler, PopconfirmOptions, Popover, PopoverChangeHandler,
    PopoverController, PopoverOpen, PopoverOptions, PopoverTrigger,
};
pub use toast::{
    ToastAction, ToastClosed, ToastHost, ToastOptions, ToastPlacement, ToastQueue, ToastRequest,
    ToastSlot, ToastVariant,
};
pub use tooltip::{HoverCard, Tooltip, TooltipController, TooltipOptions};

/// 编译期下沉 UI 内部组件配方表（经 Tailwind 4.3.5 + `CapabilityMatrix::CURRENT` 校验，首次调用后零锁复用）。
macro_rules! ui_recipe {
    ($classes:literal) => {{
        static __ZENUI_UI_RECIPE: ::std::sync::OnceLock<&'static ::zenui_style::cascade::Sheet> =
            ::std::sync::OnceLock::new();
        *__ZENUI_UI_RECIPE.get_or_init(|| ::zenui_macro::recipe!(root = ::zenui_runtime; $classes))
    }};
}
pub(crate) use ui_recipe;

/// 单张或多张编译期 `recipe!` 样式表的统一参数契约。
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
