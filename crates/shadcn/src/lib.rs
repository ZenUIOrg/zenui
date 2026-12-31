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
//! 公共规范路径只有 facade 的 `zenui::shadcn`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

mod alert;
mod aspect_ratio;
mod avatar;
mod badge;
mod button;
mod button_group;
mod card;
mod checkbox;
mod empty;
mod field;
mod input;
mod input_group;
mod item;
mod kbd;
mod label;
mod marker;
mod native_select;
mod progress;
mod radio_group;
mod separator;
mod skeleton;
mod slider;
mod spinner;
mod switch;
mod textarea;
#[cfg(test)]
mod theme_presets_tests;
mod toggle;
mod toggle_group;

pub use alert::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, alert_action_recipe,
    alert_description_recipe, alert_title_recipe, alert_variants,
};
pub use aspect_ratio::{AspectRatio, aspect_ratio_recipe};
pub use avatar::{
    Avatar, AvatarBadge, AvatarFallback, AvatarGroup, AvatarGroupCount, AvatarImage, AvatarSize,
    avatar_badge_recipe, avatar_fallback_recipe, avatar_group_count_recipe, avatar_group_recipe,
    avatar_image_recipe, avatar_recipe,
};
pub use badge::{Badge, BadgeVariant, badge_variants, badge_variants_part};
pub use button::{Button, ButtonSize, ButtonVariant, button_variants, button_variants_part};
pub use button_group::{
    ButtonGroup, ButtonGroupOrientation, ButtonGroupSeparator, ButtonGroupText,
    button_group_separator_recipe, button_group_text_recipe, button_group_variants,
    button_group_variants_part,
};
pub use card::{
    Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle,
    card_action_recipe, card_content_recipe, card_description_recipe, card_footer_recipe,
    card_header_recipe, card_recipe, card_title_recipe,
};
pub use checkbox::{Checkbox, checkbox_indicator_recipe, checkbox_recipe};
pub use empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
    empty_content_recipe, empty_description_recipe, empty_header_recipe, empty_media_variants,
    empty_recipe, empty_title_recipe,
};
pub use field::{
    Field, FieldContent, FieldDescription, FieldError, FieldErrors, FieldGroup, FieldLabel,
    FieldLegend, FieldLegendVariant, FieldOrientation, FieldSeparator, FieldSet, FieldTitle,
    field_content_recipe, field_description_recipe, field_error_recipe, field_group_recipe,
    field_label_recipe, field_legend_recipe, field_separator_content_recipe,
    field_separator_recipe, field_set_recipe, field_title_recipe, field_variants,
};
pub use input::{Input, input_recipe};
pub use input_group::{
    InputGroup, InputGroupAddon, InputGroupAddonAlign, InputGroupButton, InputGroupButtonSize,
    InputGroupInput, InputGroupText, InputGroupTextarea, input_group_addon_variants,
    input_group_button_variants, input_group_input_recipe, input_group_recipe,
    input_group_text_recipe, input_group_textarea_recipe,
};
pub use item::{
    Item, ItemActions, ItemContent, ItemDescription, ItemFooter, ItemGroup, ItemHeader, ItemMedia,
    ItemMediaVariant, ItemSeparator, ItemSize, ItemTitle, ItemVariant, item_actions_recipe,
    item_content_recipe, item_description_recipe, item_footer_recipe, item_group_recipe,
    item_header_recipe, item_media_variants, item_separator_recipe, item_title_recipe,
    item_variants, item_variants_part,
};
pub use kbd::{Kbd, KbdGroup, kbd_group_recipe, kbd_recipe};
pub use label::{Label, label_recipe};
pub use marker::{
    Marker, MarkerContent, MarkerIcon, MarkerVariant, marker_content_recipe, marker_icon_recipe,
    marker_variants, marker_variants_part,
};
pub use native_select::{
    NativeSelect, NativeSelectOptGroup, NativeSelectOption, NativeSelectSize,
    native_select_icon_recipe, native_select_optgroup_label_recipe, native_select_optgroup_recipe,
    native_select_option_recipe, native_select_popup_recipe, native_select_recipe,
    native_select_wrapper_recipe,
};
pub use progress::{
    Progress, ProgressIndicator, ProgressLabel, ProgressTrack, ProgressValue,
    progress_indicator_recipe, progress_label_recipe, progress_recipe, progress_track_recipe,
    progress_value_recipe,
};
pub use radio_group::{
    RadioGroup, RadioGroupItem, radio_group_indicator_icon_recipe, radio_group_indicator_recipe,
    radio_group_item_recipe, radio_group_recipe,
};
pub use separator::{Separator, separator_recipe};
pub use skeleton::{Skeleton, skeleton_recipe};
pub use slider::{
    Slider, slider_control_recipe, slider_indicator_recipe, slider_recipe, slider_thumb_recipe,
    slider_track_recipe,
};
pub use spinner::{Spinner, spinner_recipe};
pub use switch::{Switch, SwitchSize, switch_recipe, switch_thumb_recipe};
pub use textarea::{Textarea, textarea_recipe};
pub use toggle::{Toggle, ToggleSize, ToggleVariant, toggle_variants, toggle_variants_part};
pub use toggle_group::{
    ToggleGroup, ToggleGroupItem, ToggleGroupStyle, toggle_group_item_recipe, toggle_group_recipe,
};
