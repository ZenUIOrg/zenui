//! 光标语义：封闭词表、class 名称与角色/固有默认。

use crate::vocabulary::{Intrinsic, Role};

/// 界面光标语义。
///
/// 这是封闭词表：`cursor-*` class 只能取这些值，未知名称在解析期失败。
/// 语义值不携带平台句柄；Windows 宿主把它映射到系统标准光标，其它后端可以
/// 映射到各自的集合。`Grab` 在按住主键期间显示为 [`Cursor::Grabbing`]，
/// 这是同一个语义值在指针按下瞬态下的投影，不是第二个状态机。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Cursor {
    /// 普通箭头。
    #[default]
    Default,
    /// 可编辑或可选择文本的 I 形光标。
    Text,
    /// 可点击控件的手形光标。
    Pointer,
    /// 可拖动的抓取光标；按下时显示 [`Cursor::Grabbing`]。
    Grab,
    /// 正在拖动的抓取光标。
    Grabbing,
    /// 水平调整大小；用于左右拖动分栏。
    ResizeHorizontal,
    /// 垂直调整大小；用于上下拖动分栏。
    ResizeVertical,
    /// 东北-西南对角线调整大小。
    ResizeNesw,
    /// 西北-东南对角线调整大小。
    ResizeNwse,
    /// 移动/四向拖动。
    Move,
    /// 十字准星。
    Crosshair,
    /// 忙碌等待。
    Wait,
    /// 后台进行中。
    Progress,
    /// 帮助提示。
    Help,
    /// 隐藏光标。
    None,
    /// 禁止操作。
    NotAllowed,
}

impl Cursor {
    /// canonical class 名；未知名称没有默认回退。
    pub const fn class_token(self) -> &'static str {
        match self {
            Self::Default => "cursor-default",
            Self::Text => "cursor-text",
            Self::Pointer => "cursor-pointer",
            Self::Grab => "cursor-grab",
            Self::Grabbing => "cursor-grabbing",
            Self::ResizeHorizontal => "cursor-col-resize",
            Self::ResizeVertical => "cursor-row-resize",
            Self::ResizeNesw => "cursor-nesw-resize",
            Self::ResizeNwse => "cursor-nwse-resize",
            Self::Move => "cursor-move",
            Self::Crosshair => "cursor-crosshair",
            Self::Wait => "cursor-wait",
            Self::Progress => "cursor-progress",
            Self::Help => "cursor-help",
            Self::None => "cursor-none",
            Self::NotAllowed => "cursor-not-allowed",
        }
    }

    /// 按 canonical class 名解析；不是光标 class 时返回 `None`。
    pub fn from_class_token(token: &str) -> Option<Self> {
        let cursor =
            match token {
                "cursor-default" => Self::Default,
                "cursor-text" => Self::Text,
                "cursor-pointer" => Self::Pointer,
                "cursor-grab" => Self::Grab,
                "cursor-grabbing" => Self::Grabbing,
                "cursor-col-resize" | "cursor-ew-resize" | "cursor-e-resize"
                | "cursor-w-resize" => Self::ResizeHorizontal,
                "cursor-row-resize" | "cursor-ns-resize" | "cursor-n-resize"
                | "cursor-s-resize" => Self::ResizeVertical,
                "cursor-nesw-resize" | "cursor-ne-resize" | "cursor-sw-resize" => Self::ResizeNesw,
                "cursor-nwse-resize" | "cursor-nw-resize" | "cursor-se-resize" => Self::ResizeNwse,
                "cursor-move" | "cursor-all-scroll" => Self::Move,
                "cursor-crosshair" => Self::Crosshair,
                "cursor-wait" => Self::Wait,
                "cursor-progress" => Self::Progress,
                "cursor-help" => Self::Help,
                "cursor-none" => Self::None,
                "cursor-not-allowed" | "cursor-no-drop" => Self::NotAllowed,
                _ => return None,
            };
        Some(cursor)
    }

    /// 按住主键期间的光标：只有 `Grab` 变成 `Grabbing`，其它值保持不变。
    pub const fn pressed(self) -> Self {
        match self {
            Self::Grab => Self::Grabbing,
            other => other,
        }
    }

    /// 元素未声明 `cursor-*` 时的语义默认；`None` 表示沿用祖先解析值。
    ///
    /// `text-input` 总是文本光标；`button` 与 `checkbox` 是手形。其余元素按
    /// 角色：button、checkbox、radio、switch、combobox、tab、link、menuitem 与
    /// treeitem 是手形；separator 是垂直调整大小（水平分隔条的默认方向）。
    /// 分隔条的 `orientation` 由场景用 [`Cursor::separator`] 细化。
    pub const fn default_for(intrinsic: Intrinsic, role: Option<Role>) -> Option<Self> {
        match intrinsic {
            Intrinsic::TextInput => Some(Self::Text),
            Intrinsic::Button | Intrinsic::Checkbox => Some(Self::Pointer),
            _ => match role {
                Some(
                    Role::Button
                    | Role::Checkbox
                    | Role::Radio
                    | Role::Switch
                    | Role::Combobox
                    | Role::Tab
                    | Role::Link
                    | Role::MenuItem
                    | Role::TreeItem,
                ) => Some(Self::Pointer),
                Some(Role::Separator) => Some(Self::ResizeVertical),
                _ => None,
            },
        }
    }

    /// 分隔条的光标；`vertical` 是语义方向而不是视觉边。
    ///
    /// 竖直分隔条左右分隔内容，因此使用水平调整大小；水平分隔条上下分隔
    /// 内容，使用垂直调整大小。方向环境（LTR/RTL）不改变这个映射。
    pub const fn separator(vertical: bool) -> Self {
        if vertical {
            Self::ResizeHorizontal
        } else {
            Self::ResizeVertical
        }
    }

    /// 该元素是否是禁用时显示 `not-allowed` 的交互控件。
    ///
    /// 控件集合是内建 `button`、`checkbox`、`text-input`，以及 button、
    /// checkbox、radio、switch、combobox、slider、tab、link、menuitem、
    /// treeitem 与 separator 角色。普通容器与静态文本不因禁用变成
    /// `not-allowed`。
    pub const fn is_control(intrinsic: Intrinsic, role: Option<Role>) -> bool {
        matches!(
            intrinsic,
            Intrinsic::Button | Intrinsic::Checkbox | Intrinsic::TextInput
        ) || matches!(
            role,
            Some(
                Role::Button
                    | Role::Checkbox
                    | Role::Radio
                    | Role::Switch
                    | Role::Combobox
                    | Role::Slider
                    | Role::Tab
                    | Role::Link
                    | Role::MenuItem
                    | Role::TreeItem
                    | Role::Separator
            )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cursor_has_one_class_token_that_round_trips() {
        let all = [
            Cursor::Default,
            Cursor::Text,
            Cursor::Pointer,
            Cursor::Grab,
            Cursor::Grabbing,
            Cursor::ResizeHorizontal,
            Cursor::ResizeVertical,
            Cursor::ResizeNesw,
            Cursor::ResizeNwse,
            Cursor::Move,
            Cursor::Crosshair,
            Cursor::Wait,
            Cursor::Progress,
            Cursor::Help,
            Cursor::None,
            Cursor::NotAllowed,
        ];
        for cursor in all {
            assert_eq!(Cursor::from_class_token(cursor.class_token()), Some(cursor));
        }
        assert_eq!(Cursor::from_class_token("cursor-bogus"), None);
        assert_eq!(Cursor::from_class_token("cursor"), None);
        assert_eq!(Cursor::default(), Cursor::Default);
    }

    #[test]
    fn intrinsic_and_role_defaults_form_the_documented_matrix() {
        assert_eq!(
            Cursor::default_for(Intrinsic::TextInput, None),
            Some(Cursor::Text)
        );
        assert_eq!(
            Cursor::default_for(Intrinsic::TextInput, Some(Role::Combobox)),
            Some(Cursor::Text),
            "an editing surface keeps the text cursor even with a composite role"
        );
        assert_eq!(
            Cursor::default_for(Intrinsic::Button, None),
            Some(Cursor::Pointer)
        );
        assert_eq!(
            Cursor::default_for(Intrinsic::Checkbox, None),
            Some(Cursor::Pointer)
        );
        for role in [
            Role::Button,
            Role::Checkbox,
            Role::Radio,
            Role::Switch,
            Role::Combobox,
            Role::Tab,
            Role::Link,
            Role::MenuItem,
            Role::TreeItem,
        ] {
            assert_eq!(
                Cursor::default_for(Intrinsic::View, Some(role)),
                Some(Cursor::Pointer),
                "{role:?}"
            );
        }
        assert_eq!(
            Cursor::default_for(Intrinsic::View, Some(Role::Separator)),
            Some(Cursor::ResizeVertical)
        );
        assert_eq!(Cursor::default_for(Intrinsic::View, None), None);
        assert_eq!(Cursor::default_for(Intrinsic::Text, Some(Role::Text)), None);
        assert_eq!(
            Cursor::default_for(Intrinsic::View, Some(Role::Slider)),
            None,
            "a slider keeps the arrow unless it declares a grab cursor"
        );
    }

    #[test]
    fn separators_resize_along_their_semantic_axis() {
        assert_eq!(Cursor::separator(true), Cursor::ResizeHorizontal);
        assert_eq!(Cursor::separator(false), Cursor::ResizeVertical);
    }

    #[test]
    fn only_interactive_controls_use_not_allowed_when_disabled() {
        for role in [
            Role::Button,
            Role::Checkbox,
            Role::Radio,
            Role::Switch,
            Role::Combobox,
            Role::Slider,
            Role::Tab,
            Role::Link,
            Role::MenuItem,
            Role::TreeItem,
            Role::Separator,
        ] {
            assert!(Cursor::is_control(Intrinsic::View, Some(role)), "{role:?}");
        }
        assert!(Cursor::is_control(Intrinsic::Button, None));
        assert!(Cursor::is_control(Intrinsic::Checkbox, None));
        assert!(Cursor::is_control(Intrinsic::TextInput, None));
        assert!(!Cursor::is_control(Intrinsic::View, Some(Role::Group)));
        assert!(!Cursor::is_control(Intrinsic::Text, Some(Role::Text)));
        assert!(!Cursor::is_control(Intrinsic::View, Some(Role::ListItem)));
    }

    #[test]
    fn only_grab_changes_while_the_pointer_is_pressed() {
        assert_eq!(Cursor::Grab.pressed(), Cursor::Grabbing);
        assert_eq!(Cursor::Grabbing.pressed(), Cursor::Grabbing);
        for cursor in [
            Cursor::Default,
            Cursor::Text,
            Cursor::Pointer,
            Cursor::ResizeHorizontal,
            Cursor::ResizeVertical,
            Cursor::NotAllowed,
        ] {
            assert_eq!(cursor.pressed(), cursor);
        }
    }
}
