//! 颜色 token。

use super::{TokenDescriptor, TokenId, UnknownToken};

/// 语义颜色 token。
///
/// 名称以 `color.` 为前缀；RGBA 字节由主题提供，组件与 class 只引用角色，
/// 不写具体颜色。浅色值同时是颜色登记的基础值，dark 与高对比度由主题覆盖。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorToken {
    /// `color.background`：页面与窗口的底色。
    Background,
    /// `color.surface`：卡片、表单与浮层等内容的表面底色。
    Surface,
    /// `color.foreground`：默认正文颜色。
    Foreground,
    /// `color.muted`：次要区域与控件的底色。
    Muted,
    /// `color.muted-hover`：次要控件在指针悬停时的底色。
    MutedHover,
    /// `color.muted-pressed`：次要控件在指针按下时的底色。
    MutedPressed,
    /// `color.muted-foreground`：次要区域上的正文颜色。
    MutedForeground,
    /// `color.disabled-foreground`：禁用状态的正文颜色。
    DisabledForeground,
    /// `color.border`：默认边框颜色。
    Border,
    /// `color.input`：输入控件的底色。
    Input,
    /// `color.primary`：主强调色与主要操作底色。
    Primary,
    /// `color.primary-hover`：主强调色在指针悬停时的取值。
    PrimaryHover,
    /// `color.primary-pressed`：主强调色在指针按下时的取值。
    PrimaryPressed,
    /// `color.primary-foreground`：主强调色上的正文颜色。
    PrimaryForeground,
    /// `color.destructive`：破坏性操作的底色。
    Destructive,
    /// `color.destructive-hover`：破坏性操作在指针悬停时的取值。
    DestructiveHover,
    /// `color.destructive-foreground`：破坏性底色上的正文颜色。
    DestructiveForeground,
    /// `color.ring`：焦点环颜色。
    Ring,
    /// `color.ring-border`：焦点环外沿的边框颜色。
    RingBorder,
    /// `color.overlay`：模态背景遮罩；alpha 参与合成。
    Overlay,
    /// `color.shadow`：阴影颜色；alpha 参与合成。
    Shadow,
    /// `color.success`：成功状态的强调色。
    Success,
    /// `color.warning`：警告状态的强调色。
    Warning,
    /// `color.info`：信息状态的强调色。
    Info,
}

impl ColorToken {
    /// 按 canonical 名称查找颜色 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Color(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Color(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Color)
    }
}
