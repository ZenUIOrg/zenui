//! 不透明度与绘制变换 token。

use super::{TokenDescriptor, TokenId, UnknownToken};

/// 不透明度 token；名称是 `opacity.<百分比>`，值以 0–100 的整数表示。
///
/// 与颜色 alpha 不同，不透明度是元素自身绘制的乘子；主题覆盖它只改变
/// 绘制结果，不改变布局、命中或辅助功能边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpacityToken {
    /// `opacity.25`：25%。
    Quarter,
    /// `opacity.50`：50%。
    Half,
    /// `opacity.75`：75%。
    ThreeQuarters,
    /// `opacity.100`：完全不透明。
    Full,
}

impl OpacityToken {
    /// 按 canonical 名称查找不透明度 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Opacity(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Opacity(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Opacity)
    }
}

/// 绘制变换 token；名称是 `transform.<分量>.<档位>`。
///
/// 值以 [`crate::PaintTransform`] 的定点表示存储：平移是 1/64 逻辑点，缩放是
/// 千分比，旋转是 1/64 度。变换只进入绘制载荷，不改变稳定几何。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransformToken {
    /// `transform.translate-x.1`：水平平移 4 逻辑点。
    TranslateX1,
    /// `transform.translate-x.2`：水平平移 8 逻辑点。
    TranslateX2,
    /// `transform.translate-y.1`：垂直平移 4 逻辑点。
    TranslateY1,
    /// `transform.translate-y.2`：垂直平移 8 逻辑点。
    TranslateY2,
    /// `transform.scale.95`：缩放 0.95 倍。
    Scale95,
    /// `transform.scale.100`：原尺寸。
    Scale100,
    /// `transform.scale.105`：缩放 1.05 倍。
    Scale105,
    /// `transform.rotate.90`：顺时针旋转 90 度。
    Rotate90,
    /// `transform.rotate.180`：顺时针旋转 180 度。
    Rotate180,
    /// `transform.rotate.270`：顺时针旋转 270 度。
    Rotate270,
}

impl TransformToken {
    /// 按 canonical 名称查找绘制变换 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Transform(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Transform(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Transform)
    }
}
