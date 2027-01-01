//! 动作原语与未迁移 C 系列动作控件入口。
//!
//! - [`Button`](button::Button)（`button` 特性）是纯无样式 `@ui-sdk` 按钮原语，
//!   零视觉样式、零 `zenui-behavior` 依赖；
//! - 遗留 `Pressable` 动作基础设施（`_action-legacy`）与 `Link`（`link`）按需独立门控。

#[cfg(feature = "button")]
mod button;
#[cfg(feature = "_action-legacy")]
mod legacy;
#[cfg(feature = "link")]
mod link;

#[cfg(feature = "button")]
pub use button::{Button, ButtonType, DEFAULT_PENDING_ANNOUNCEMENT, PENDING_ANNOUNCEMENT_DELAY};
#[cfg(feature = "_action-legacy")]
pub use legacy::{
    ActionIconPosition, ActionOptions, ActionSize, ActionVariant, ActivateHandler,
    IconActionOptions, LinkOptions,
};
#[cfg(feature = "_action-legacy")]
#[allow(unused_imports)]
pub(crate) use legacy::{
    ActionKeyHook, BaseOptions, action_button_node, action_button_styles, action_children,
    action_icon_button_node, action_icon_button_styles, focusable_attrs, icon_node, link_color,
    link_node, link_role, link_styles, link_text_style, mount_action_element, named,
    require_access_key, require_icon, require_label,
};
#[cfg(feature = "link")]
pub use link::Link;

#[cfg(all(test, feature = "button", feature = "_action-legacy", feature = "link"))]
mod tests;
