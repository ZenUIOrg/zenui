//! shadcn `--base ui-sdk`（nova 风格）的皮肤层（Tier 3 内部实现 crate）。
//!
//! 本 crate 按组件模块组织，只承载皮肤配方与部件组合：配方由类型化变体枚举与
//! 编译期下沉的 Tailwind 4.3.5 级联 [`Sheet`](zenui_style::cascade::Sheet)
//! （`Origin::Components`）组成；组件把 `data-slot`、变体 `data-*`、配方表与
//! 调用方 `class`（`Origin::Utilities`）交给底层无样式原语（`zenui-ui`）或
//! 调用方自定义 `render` 元素。交互行为、键盘与焦点状态机全部属于 `zenui-ui`
//! 与 `zenui-runtime`，本 crate 不复制也不覆盖它们；纯展示与结构原语在皮肤部件上
//! 直接发布静态 WAI-ARIA 角色、默认标签或装饰隐藏属性。
//!
//! 所有 27 个组件按 1:1 Cargo feature 垂直隔离，`default = []` 零编译期拉入；
//! 公共规范路径只有 facade 的 `zenui::shadcn`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

#[cfg(feature = "alert")]
mod alert;
#[cfg(feature = "aspect-ratio")]
mod aspect_ratio;
#[cfg(feature = "avatar")]
mod avatar;
#[cfg(feature = "badge")]
mod badge;
#[cfg(feature = "button")]
mod button;
#[cfg(feature = "button-group")]
mod button_group;
#[cfg(feature = "card")]
mod card;
#[cfg(feature = "checkbox")]
mod checkbox;
#[cfg(feature = "empty")]
mod empty;
#[cfg(feature = "field")]
mod field;
#[cfg(feature = "input")]
mod input;
#[cfg(feature = "input-group")]
mod input_group;
#[cfg(feature = "item")]
mod item;
#[cfg(feature = "kbd")]
mod kbd;
#[cfg(feature = "label")]
mod label;
#[cfg(feature = "marker")]
mod marker;
#[cfg(feature = "native-select")]
mod native_select;
#[cfg(feature = "progress")]
mod progress;
#[cfg(feature = "radio-group")]
mod radio_group;
#[cfg(feature = "separator")]
mod separator;
#[cfg(feature = "skeleton")]
mod skeleton;
#[cfg(feature = "slider")]
mod slider;
#[cfg(feature = "spinner")]
mod spinner;
#[cfg(feature = "switch")]
mod switch;
#[cfg(feature = "textarea")]
mod textarea;
#[cfg(all(
    test,
    feature = "button",
    feature = "card",
    feature = "checkbox",
    feature = "input",
    feature = "textarea",
    feature = "toggle-group"
))]
mod theme_presets_tests;
#[cfg(feature = "toggle")]
mod toggle;
#[cfg(feature = "toggle-group")]
mod toggle_group;

#[cfg(feature = "alert")]
pub use alert::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, alert_action_recipe,
    alert_description_recipe, alert_title_recipe, alert_variants,
};
#[cfg(feature = "aspect-ratio")]
pub use aspect_ratio::{AspectRatio, aspect_ratio_recipe};
#[cfg(feature = "avatar")]
pub use avatar::{
    Avatar, AvatarBadge, AvatarFallback, AvatarGroup, AvatarGroupCount, AvatarImage, AvatarSize,
    avatar_badge_recipe, avatar_fallback_recipe, avatar_group_count_recipe, avatar_group_recipe,
    avatar_image_recipe, avatar_recipe,
};
#[cfg(feature = "badge")]
pub use badge::{Badge, BadgeVariant, badge_variants, badge_variants_part};
#[cfg(feature = "button")]
pub use button::{Button, ButtonSize, ButtonVariant, button_variants, button_variants_part};
#[cfg(feature = "button-group")]
pub use button_group::{
    ButtonGroup, ButtonGroupOrientation, ButtonGroupSeparator, ButtonGroupText,
    button_group_separator_recipe, button_group_text_recipe, button_group_variants,
    button_group_variants_part,
};
#[cfg(feature = "card")]
pub use card::{
    Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle,
    card_action_recipe, card_content_recipe, card_description_recipe, card_footer_recipe,
    card_header_recipe, card_recipe, card_title_recipe,
};
#[cfg(feature = "checkbox")]
pub use checkbox::{Checkbox, checkbox_indicator_recipe, checkbox_recipe};
#[cfg(feature = "empty")]
pub use empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
    empty_content_recipe, empty_description_recipe, empty_header_recipe, empty_media_variants,
    empty_recipe, empty_title_recipe,
};
#[cfg(feature = "field")]
pub use field::{
    Field, FieldContent, FieldDescription, FieldError, FieldErrors, FieldGroup, FieldLabel,
    FieldLegend, FieldLegendVariant, FieldOrientation, FieldSeparator, FieldSet, FieldTitle,
    field_content_recipe, field_description_recipe, field_error_recipe, field_group_recipe,
    field_label_recipe, field_legend_recipe, field_separator_content_recipe,
    field_separator_recipe, field_set_recipe, field_title_recipe, field_variants,
};
#[cfg(feature = "input")]
pub use input::{Input, input_recipe};
#[cfg(feature = "input-group")]
pub use input_group::{
    InputGroup, InputGroupAddon, InputGroupAddonAlign, InputGroupButton, InputGroupButtonSize,
    InputGroupInput, InputGroupText, InputGroupTextarea, input_group_addon_variants,
    input_group_button_variants, input_group_input_recipe, input_group_recipe,
    input_group_text_recipe, input_group_textarea_recipe,
};
#[cfg(feature = "item")]
pub use item::{
    Item, ItemActions, ItemContent, ItemDescription, ItemFooter, ItemGroup, ItemHeader, ItemMedia,
    ItemMediaVariant, ItemSeparator, ItemSize, ItemTitle, ItemVariant, item_actions_recipe,
    item_content_recipe, item_description_recipe, item_footer_recipe, item_group_recipe,
    item_header_recipe, item_media_variants, item_separator_recipe, item_title_recipe,
    item_variants, item_variants_part,
};
#[cfg(feature = "kbd")]
pub use kbd::{Kbd, KbdGroup, kbd_group_recipe, kbd_recipe};
#[cfg(feature = "label")]
pub use label::{Label, label_recipe};
#[cfg(feature = "marker")]
pub use marker::{
    Marker, MarkerContent, MarkerIcon, MarkerVariant, marker_content_recipe, marker_icon_recipe,
    marker_variants, marker_variants_part,
};
#[cfg(feature = "native-select")]
pub use native_select::{
    NativeSelect, NativeSelectOptGroup, NativeSelectOption, NativeSelectSize,
    native_select_icon_recipe, native_select_optgroup_label_recipe, native_select_optgroup_recipe,
    native_select_option_recipe, native_select_popup_recipe, native_select_recipe,
    native_select_wrapper_recipe,
};
#[cfg(feature = "progress")]
pub use progress::{
    Progress, ProgressIndicator, ProgressLabel, ProgressTrack, ProgressValue,
    progress_indicator_recipe, progress_label_recipe, progress_recipe, progress_track_recipe,
    progress_value_recipe,
};
#[cfg(feature = "radio-group")]
pub use radio_group::{
    RadioGroup, RadioGroupItem, radio_group_indicator_icon_recipe, radio_group_indicator_recipe,
    radio_group_item_recipe, radio_group_recipe,
};
#[cfg(feature = "separator")]
pub use separator::{Separator, separator_recipe};
#[cfg(feature = "skeleton")]
pub use skeleton::{Skeleton, skeleton_recipe};
#[cfg(feature = "slider")]
pub use slider::{
    Slider, slider_control_recipe, slider_indicator_recipe, slider_recipe, slider_thumb_recipe,
    slider_track_recipe,
};
#[cfg(feature = "spinner")]
pub use spinner::{Spinner, spinner_recipe};
#[cfg(feature = "switch")]
pub use switch::{Switch, SwitchSize, switch_recipe, switch_thumb_recipe};
#[cfg(feature = "textarea")]
pub use textarea::{Textarea, textarea_recipe};
#[cfg(feature = "toggle")]
pub use toggle::{Toggle, ToggleSize, ToggleVariant, toggle_variants, toggle_variants_part};
#[cfg(feature = "toggle-group")]
pub use toggle_group::{
    ToggleGroup, ToggleGroupItem, ToggleGroupStyle, toggle_group_item_recipe, toggle_group_recipe,
};
