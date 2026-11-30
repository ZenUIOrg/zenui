//! 场景样式：intrinsic 分类、class/inline 声明合并与解析后的绘制值。

use std::collections::HashMap;

use taffy::prelude::{AlignItems, FlexDirection, FlexWrap, JustifyContent, Style, length, percent};
use zenui_presentation::{NodeId, SnapshotElement};
use zenui_style::{Color, Condition, Property, StyleDeclaration, StyleOrigin, StyleValue};

use crate::SceneError;
use crate::text;

use super::Visual;

/// 场景理解的 intrinsic；其他 tag 是显式错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intrinsic {
    View,
    Form,
    Text,
    Button,
    Checkbox,
    TextInput,
}

impl Intrinsic {
    pub(super) fn from_tag(tag: &'static str) -> Option<Self> {
        match tag {
            "view" => Some(Self::View),
            "form" => Some(Self::Form),
            "text" => Some(Self::Text),
            "button" => Some(Self::Button),
            "checkbox" => Some(Self::Checkbox),
            "text-input" => Some(Self::TextInput),
            _ => None,
        }
    }

    pub(super) const fn is_leaf(self) -> bool {
        matches!(self, Self::Checkbox | Self::TextInput)
    }
}

/// class 与 inline 声明解析后的值；未声明的属性不参与覆盖。
///
/// 颜色保留角色或字面量形式，由后端按当前调色板解析。字号与字重进入
/// 文本整形、测量与 caret 几何；不透明度与圆角只影响绘制。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedStyle {
    background: Option<Color>,
    text_color: Option<Color>,
    border_color: Option<Color>,
    border_width: Option<f32>,
    radius: f32,
    opacity: f32,
    text: text::TextStyle,
}

impl ResolvedStyle {
    /// 没有任何声明的起点：颜色与边框未设置，圆角为 0，不透明度为 1，
    /// 文本使用 14 点、400 字重。
    const fn initial() -> Self {
        Self {
            background: None,
            text_color: None,
            border_color: None,
            border_width: None,
            radius: 0.0,
            opacity: 1.0,
            text: text::TextStyle::DEFAULT,
        }
    }

    /// 背景色；`None` 表示沿用 intrinsic 的内建视觉。
    pub const fn background(self) -> Option<Color> {
        self.background
    }

    /// 文本颜色；`None` 表示使用调色板的文本色。
    pub const fn text_color(self) -> Option<Color> {
        self.text_color
    }

    /// 边框颜色；`None` 表示使用调色板的边框色。
    pub const fn border_color(self) -> Option<Color> {
        self.border_color
    }

    /// class 声明的边框宽度（逻辑点）；`None` 表示沿用 intrinsic 默认。
    pub const fn border_width(self) -> Option<f32> {
        self.border_width
    }

    /// 圆角半径（逻辑点）；只影响绘制，不裁剪子节点或命中区域。
    pub const fn radius(self) -> f32 {
        self.radius
    }

    /// 元素自身绘制的不透明度（0–1）；不作用于子节点。
    pub const fn opacity(self) -> f32 {
        self.opacity
    }

    /// 文本字号（逻辑点）。
    pub const fn font_size(self) -> f32 {
        self.text.size
    }

    /// 文本字重。
    pub const fn font_weight(self) -> u16 {
        self.text.weight
    }

    /// 场景构建使用的文本整形样式；不属于公共绘制值。
    pub(super) const fn text_style(self) -> text::TextStyle {
        self.text
    }
}

/// 一条声明在解析时能看到的控件状态：语义字段来自已提交的快照，
/// hover/press 来自宿主交互路径。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ElementState {
    pub(super) dark: bool,
    pub(super) hovered: bool,
    pub(super) focus: bool,
    pub(super) focus_visible: bool,
    pub(super) pressed: bool,
    pub(super) disabled: bool,
    pub(super) checked: bool,
    pub(super) aria_pressed: bool,
}

impl ElementState {
    const fn active(self, condition: Condition) -> bool {
        match condition {
            Condition::Base => true,
            Condition::Dark => self.dark,
            Condition::Hover => self.hovered,
            Condition::Focus => self.focus,
            Condition::FocusVisible => self.focus_visible,
            Condition::Active => self.pressed,
            Condition::Disabled => self.disabled,
            Condition::Checked => self.checked,
            Condition::AriaPressed => self.aria_pressed,
        }
    }
}

/// 按条件优先级与源码顺序把活动声明合并到 intrinsic 默认样式上。
///
/// 高 rank 的条件胜出；相同 rank 时后出现的声明覆盖先出现的。
pub(super) fn resolve_style(
    mut style: Style,
    node: NodeId,
    declarations: &[StyleDeclaration],
    state: ElementState,
    text_scale_percent: u16,
) -> Result<(Style, ResolvedStyle), SceneError> {
    let mut resolved = ResolvedStyle::initial();
    let mut width = None;
    let mut height = None;
    let mut winners: HashMap<Property, (StyleOrigin, Condition)> = HashMap::new();
    for declaration in declarations {
        let condition = declaration.condition();
        // 宏在展开期就拒绝状态变体里的布局属性；手工构造的快照必须由场景
        // 守同一规则，否则一次 hover 会改变几何。
        if condition != Condition::Base && !declaration.property().is_paint() {
            return Err(SceneError::UnsupportedStyle {
                node,
                property: declaration.property(),
                value: declaration.value(),
            });
        }
        if !state.active(condition) {
            continue;
        }
        let origin = declaration.origin();
        let beats = match winners.get(&declaration.property()) {
            None => true,
            Some((best_origin, best_condition)) => match (origin, best_origin) {
                (StyleOrigin::Inline, StyleOrigin::Class) => true,
                (StyleOrigin::Class, StyleOrigin::Inline) => false,
                _ => condition.rank() >= best_condition.rank(),
            },
        };
        if !beats {
            continue;
        }
        winners.insert(declaration.property(), (origin, condition));
        apply_declaration(
            &mut style,
            &mut resolved,
            &mut width,
            &mut height,
            node,
            *declaration,
        )?;
    }
    // 文本缩放放大最终字号；固定 px 长度保持逻辑像素，`em` 宽度与高度
    // 因此要等这里缩放之后再解析。
    resolved.text.size *= f32::from(text_scale_percent) / 100.0;
    if let Some(width) = width {
        style.size.width = length(width.resolve(resolved.text.size));
    }
    if let Some(height) = height {
        style.size.height = length(height.resolve(resolved.text.size));
    }
    Ok((style, resolved))
}

fn apply_declaration(
    style: &mut Style,
    resolved: &mut ResolvedStyle,
    width: &mut Option<zenui_style::Length>,
    height: &mut Option<zenui_style::Length>,
    node: NodeId,
    declaration: StyleDeclaration,
) -> Result<(), SceneError> {
    let (property, value) = (declaration.property(), declaration.value());
    match (property, value) {
        (Property::PaddingX, StyleValue::Points(points)) => {
            let points = points as f32;
            style.padding.left = length(points);
            style.padding.right = length(points);
        }
        (Property::PaddingY, StyleValue::Points(points)) => {
            let points = points as f32;
            style.padding.top = length(points);
            style.padding.bottom = length(points);
        }
        (Property::Gap, StyleValue::Points(points)) => {
            let points = points as f32;
            style.gap.width = length(points);
            style.gap.height = length(points);
        }
        (Property::FlexDirection, StyleValue::Row) => style.flex_direction = FlexDirection::Row,
        (Property::FlexDirection, StyleValue::Column) => {
            style.flex_direction = FlexDirection::Column;
        }
        (Property::FlexWrap, StyleValue::Wrap) => style.flex_wrap = FlexWrap::Wrap,
        (Property::AlignItems, StyleValue::CenterItems) => style.align_items = AlignItems::CENTER,
        (Property::JustifyContent, StyleValue::SpaceBetween) => {
            style.justify_content = JustifyContent::SPACE_BETWEEN;
        }
        (Property::Width, StyleValue::FullWidth) => {
            style.size.width = percent(1.0);
            *width = None;
        }
        (Property::Width, StyleValue::Length(extent)) => *width = Some(extent),
        (Property::Height, StyleValue::Length(extent)) => *height = Some(extent),
        (Property::FlexGrow, StyleValue::Grow) => {
            style.flex_grow = 1.0;
            style.flex_shrink = 1.0;
            style.flex_basis = length(0.0);
        }
        (Property::Background, StyleValue::Color(color)) => resolved.background = Some(color),
        (Property::TextColor, StyleValue::Color(color)) => resolved.text_color = Some(color),
        (Property::BorderColor, StyleValue::Color(color)) => resolved.border_color = Some(color),
        (Property::BorderWidth, StyleValue::Points(points)) => {
            resolved.border_width = Some(points as f32);
        }
        (Property::Radius, StyleValue::Points(points)) => resolved.radius = points as f32,
        (Property::Opacity, StyleValue::Opacity(percent)) => {
            resolved.opacity = f32::from(percent) / 100.0;
        }
        (Property::FontSize, StyleValue::Points(points)) => {
            resolved.text.size = points as f32;
        }
        (Property::FontWeight, StyleValue::Weight(weight)) => {
            resolved.text.weight = weight;
        }
        _ => {
            return Err(SceneError::UnsupportedStyle {
                node,
                property,
                value,
            });
        }
    }
    Ok(())
}

/// 后端为该元素绘制哪一种内建视觉。
pub(super) fn visual(intrinsic: Intrinsic, element: &SnapshotElement) -> Visual {
    match intrinsic {
        Intrinsic::Text => Visual::Text,
        Intrinsic::Button => Visual::Button {
            pressed: element.pressed(),
        },
        Intrinsic::Checkbox => Visual::Checkbox {
            checked: element.checked().unwrap_or(false),
        },
        Intrinsic::TextInput => Visual::TextInput,
        Intrinsic::View | Intrinsic::Form => Visual::Container,
    }
}
