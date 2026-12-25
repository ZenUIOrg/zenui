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
mod badge;
mod button;
mod card;
mod kbd;
mod label;
mod separator;
mod skeleton;
mod spinner;

pub use alert::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, alert_action_recipe,
    alert_description_recipe, alert_title_recipe, alert_variants,
};
pub use badge::{Badge, BadgeVariant, badge_variants, badge_variants_part};
pub use button::{Button, ButtonSize, ButtonVariant, button_variants, button_variants_part};
pub use card::{
    Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle,
    card_action_recipe, card_content_recipe, card_description_recipe, card_footer_recipe,
    card_header_recipe, card_recipe, card_title_recipe,
};
pub use kbd::{Kbd, KbdGroup, kbd_group_recipe, kbd_recipe};
pub use label::{Label, label_recipe};
pub use separator::{Separator, SeparatorOrientation, separator_recipe};
pub use skeleton::{Skeleton, skeleton_recipe};
pub use spinner::{Spinner, spinner_recipe};
