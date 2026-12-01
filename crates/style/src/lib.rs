//! 编译期 class 词表、类型化样式声明与类型化词汇登记。
//!
//! `view!` 在展开期把 `class="..."` 字面量解析成本模块的声明；运行时与渲染器
//! 只消费已解析的字段，不解析 CSS 字符串。词表是封闭的：未登记的 token 是编译错误。
//!
//! 词表映射设计 token，而不是写死数值：间距、圆角、字号、字重、行高、边框宽度
//! 与颜色声明都携带 [`token::TokenId`]，由消费方按当前 [`theme::Theme`] 解析。
//! inline `style:` 的颜色可以引用颜色 token（[`Color::Token`]），由同一主题
//! 解析；[`Color::Literal`] 是绕过主题的显式字面值。
//!
//! [`vocabulary`] 登记 intrinsic 标签、语义角色、属性键与事件键，供宏、呈现、
//! 场景与辅助技术共用；宏按它校验展开，呈现快照把语义键投影成类型化状态，
//! 场景与辅助功能树读取同一份状态。
//!
//! [`token`] 登记颜色、间距、圆角、字体、阴影、动效与 z 层级 token，
//! [`theme`] 提供 light/dark/高对比度与自定义主题契约。
//!
//! 本 crate 是 Tier 1 公共面，不依赖任何 workspace crate；`zenui-macro` 与
//! facade 都转发它的类型与构造函数。公开面包含属性、条件、长度、值与词汇、
//! token 与主题登记，不含布局、绘制或运行时状态。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod theme;
pub mod token;
pub mod vocabulary;

use crate::token::{
    BorderWidthToken, ColorToken, FontSizeToken, FontWeightToken, LineHeight, LineHeightToken,
    RadiusToken, RadiusValue, SpacingToken, TokenId, ZLayerToken,
};

/// class 声明影响的属性。简写在解析时展开到这些长手属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    /// 水平内边距；旧简写的长手属性。
    PaddingX,
    /// 垂直内边距；旧简写的长手属性。
    PaddingY,
    /// 上内边距。
    PaddingTop,
    /// 右内边距。
    PaddingRight,
    /// 下内边距。
    PaddingBottom,
    /// 左内边距。
    PaddingLeft,
    /// 子节点之间的间距。
    Gap,
    /// 主轴方向。
    FlexDirection,
    /// 子节点是否换行。
    FlexWrap,
    /// 交叉轴对齐方式。
    AlignItems,
    /// 元素自身在父级交叉轴上的对齐方式。
    AlignSelf,
    /// 主轴分布方式。
    JustifyContent,
    /// 元素宽度。
    Width,
    /// 元素高度。
    Height,
    /// 最小宽度。
    MinWidth,
    /// 最小高度。
    MinHeight,
    /// 最大宽度。
    MaxWidth,
    /// 最大高度。
    MaxHeight,
    /// 定位方式。
    Position,
    /// 绝对定位元素的上边 inset。
    InsetTop,
    /// 绝对定位元素的右边 inset。
    InsetRight,
    /// 绝对定位元素的下边 inset。
    InsetBottom,
    /// 绝对定位元素的左边 inset。
    InsetLeft,
    /// 宽高比。
    AspectRatio,
    /// 剩余空间中的增长权重。
    FlexGrow,
    /// 同级绘制顺序；只影响绘制与命中，不影响布局。
    ZIndex,
    /// 背景颜色。
    Background,
    /// 文本颜色。
    TextColor,
    /// 边框颜色。
    BorderColor,
    /// 四边统一的边框宽度。
    BorderWidth,
    /// 上边框宽度。
    BorderTop,
    /// 右边框宽度。
    BorderRight,
    /// 下边框宽度。
    BorderBottom,
    /// 左边框宽度。
    BorderLeft,
    /// 边框绘制样式。
    BorderStyle,
    /// 焦点环或装饰性外轮廓的宽度。
    ///
    /// 外轮廓绘制在边框盒之外，不占布局空间，也不改变命中与辅助功能边界；
    /// 状态变体可以设置它，因此 `focus-visible:` 能在不移动任何元素的前提下
    /// 显示焦点环。
    OutlineWidth,
    /// 外轮廓颜色。
    OutlineColor,
    /// 外轮廓与边框盒之间的间隙。
    OutlineOffset,
    /// 外轮廓的圆角半径；未声明时跟随元素圆角并按间隙与宽度外扩。
    OutlineRadius,
    /// 圆角半径。
    Radius,
    /// 整体不透明度。
    Opacity,
    /// 字号。
    FontSize,
    /// 字重。
    FontWeight,
    /// 行高；相对字号的倍数。
    LineHeight,
    /// 文本行在文本盒内的水平对齐。
    TextAlign,
    /// 方向性图形（chevron、arrow 等）是否在 RTL 中镜像。
    ///
    /// 这是图标叶节点的显式 opt-in 标记，不是对所有图形生效的通用变换；
    /// 只改变绘制，不改变布局或测量。
    MirrorInRtl,
    /// 图标描边宽度。
    ///
    /// 取值按图标 24 单位设计坐标解释，与图标矩形一起缩放；class 的
    /// `stroke`、`stroke-0`、`stroke-2` 从边框宽度 token 取值。
    IconStroke,
}

impl Property {
    /// 绘制属性不参与布局；状态变体只允许设置这些属性。
    ///
    /// 层叠顺序（[`Self::ZIndex`]）虽然是绘制输入，但为了交互期顺序稳定，
    /// 它也只允许基础声明：`hover:z-modal` 与布局属性一样在展开期拒绝。
    pub const fn is_paint(self) -> bool {
        matches!(
            self,
            Self::Background
                | Self::TextColor
                | Self::BorderColor
                | Self::BorderWidth
                | Self::BorderTop
                | Self::BorderRight
                | Self::BorderBottom
                | Self::BorderLeft
                | Self::BorderStyle
                | Self::OutlineWidth
                | Self::OutlineColor
                | Self::OutlineOffset
                | Self::OutlineRadius
                | Self::Radius
                | Self::Opacity
                | Self::MirrorInRtl
                | Self::IconStroke
        )
    }
}

/// 元素自身在父级交叉轴上的对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlignSelf {
    /// 交叉轴起点。
    Start,
    /// 交叉轴居中。
    Center,
    /// 交叉轴末端。
    End,
    /// 拉伸填满交叉轴。
    Stretch,
}

/// 元素的定位方式。
///
/// `Static` 是未声明时的默认值：元素留在正常流中，inset 不生效，也不建立
/// 绝对定位包含块。`Relative` 留在正常流中，inset 作为相对偏移，并成为
/// 绝对定位后代的包含块。`Absolute` 脱离正常流，按最近定位祖先的 inset
/// 放置；没有定位祖先时包含块是合成根（视口初始包含块）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Position {
    /// 正常流；不建立绝对定位包含块。
    Static,
    /// 正常流加 inset 相对偏移；建立绝对定位包含块。
    Relative,
    /// 脱离正常流，按包含块的 inset 放置。
    Absolute,
}

/// 宽高比；宽度除以高度。
///
/// 分子与分母都是正整数，百分比与小数不进入词表。固定词表的 class
/// utility 只有 `aspect-square`（1:1）与 `aspect-video`（16:9）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AspectRatio {
    numerator: u16,
    denominator: u16,
}

impl AspectRatio {
    /// 由正整数分子与分母构造。
    ///
    /// # Panics
    ///
    /// 分子或分母为零时 panic；class 词表只发射固定的正数比例。
    pub const fn new(numerator: u16, denominator: u16) -> Self {
        assert!(numerator > 0, "an aspect ratio numerator is positive");
        assert!(denominator > 0, "an aspect ratio denominator is positive");
        Self {
            numerator,
            denominator,
        }
    }

    /// 分子（宽）。
    pub const fn numerator(self) -> u16 {
        self.numerator
    }

    /// 分母（高）。
    pub const fn denominator(self) -> u16 {
        self.denominator
    }

    /// 宽度除以高度的浮点比值，供布局引擎使用。
    pub fn ratio(self) -> f32 {
        f32::from(self.numerator) / f32::from(self.denominator)
    }
}

/// 界面方向；布局环境输入，不是每个组件的参数。
///
/// `Ltr` 是未声明时的默认值。方向同时决定 flex 行的主轴方向、`start`/`end`
/// 对齐的物理边、文本起始对齐、滚动条侧与锚点逻辑侧；`left`/`right` 只表达
/// 显式物理边，不随方向翻转。文本自身的 bidi 顺序仍由文本整形处理。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    /// 从左到右。
    #[default]
    Ltr,
    /// 从右到左。
    Rtl,
}

impl Direction {
    /// 是否是从右到左。
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    /// 是否是从左到右。
    pub const fn is_ltr(self) -> bool {
        matches!(self, Self::Ltr)
    }

    /// 行内起点是否落在物理左边：LTR 是，RTL 否。
    pub const fn inline_start_is_left(self) -> bool {
        self.is_ltr()
    }
}

/// 文本行在文本盒内的水平对齐。
///
/// 只有文本盒宽于行内容时可见。`Start`/`End` 是方向相关的逻辑边，由场景按
/// 环境方向解析成物理对齐；`Left`/`Right` 是显式物理边。`Start` 是未声明
/// 时的默认值，不是 class utility。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// 方向相关的起始边。
    Start,
    /// 左对齐。
    Left,
    /// 居中。
    Center,
    /// 右对齐。
    Right,
    /// 方向相关的末端边。
    End,
}

/// 边框绘制样式；渲染器当前只绘制实线。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderStyle {
    /// 实线。
    Solid,
    /// 不绘制边框；宽度仍参与显式声明的解析。
    None,
}

/// 一条声明生效的状态条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Condition {
    /// 无条件，按源码顺序参与。
    Base,
    /// 应用处于深色外观。
    Dark,
    /// 命中测试的最上层元素就是该节点。
    Hover,
    /// 元素持有焦点。
    Focus,
    /// 键盘输入方式下的焦点。
    FocusVisible,
    /// 指针正按在该节点上。
    Active,
    /// 元素处于禁用状态。
    Disabled,
    /// checkbox 处于勾选状态。
    Checked,
    /// 按钮的按下语义状态来自类型化 `pressed`（旧名 `aria:pressed`）。
    AriaPressed,
    /// 指针正拖到该节点上（`SceneEnv` 的拖放目标）。
    DragOver,
    /// 列表项或标签处于选中状态，来自 `selected` 属性。
    Selected,
    /// 元素处于展开状态，来自 `expanded` 属性。
    Open,
    /// 元素被键盘或指针高亮，来自 `highlighted` 属性。
    Highlighted,
    /// 文本输入没有已提交文本，显示占位内容。
    Placeholder,
    /// 元素只读，来自 `read-only` 属性。
    ReadOnly,
    /// 复选框处于部分选中状态，来自 `indeterminate` 属性。
    Indeterminate,
    /// 输入值无效，来自 `invalid` 属性。
    Invalid,
}

impl Condition {
    /// 同一属性被多条活动声明设置时的优先级；数值大者胜出，相同数值用更晚的源码顺序。
    ///
    /// 顺序是：环境（`dark`）最低；指针与键盘瞬态（`hover`、`focus`、
    /// `focus-visible`、`active`、`drag-over`）其次；`disabled` 高于瞬态；
    /// 切换与选择语义（`checked`、`aria-pressed`、`selected`、`open`、
    /// `highlighted`）再次；输入状态（`placeholder`、`read-only`、
    /// `indeterminate`、`invalid`）最高，其中 `invalid` 胜出，保证错误样式
    /// 不会被其它状态覆盖。
    pub const fn rank(self) -> u8 {
        match self {
            Self::Base => 0,
            Self::Dark => 1,
            Self::Hover => 2,
            Self::Focus => 3,
            Self::FocusVisible => 4,
            Self::Active => 5,
            Self::DragOver => 6,
            Self::Disabled => 7,
            Self::Checked => 8,
            Self::AriaPressed => 9,
            Self::Selected => 10,
            Self::Open => 11,
            Self::Highlighted => 12,
            Self::Placeholder => 13,
            Self::ReadOnly => 14,
            Self::Indeterminate => 15,
            Self::Invalid => 16,
        }
    }
}

/// 一个颜色：主题颜色 token 或显式 RGBA 字节。
///
/// [`Color::Token`] 与 class 词表的颜色声明使用同一套 token 与主题解析；
/// 场景构建时它成为 [`Color::Literal`]。[`Color::Literal`] 绕过主题，
/// 不随 light/dark、高对比度或自定义主题改变。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// 按当前主题解析的颜色 token。
    Token(ColorToken),
    /// 绕过主题的固定 RGBA 字节。
    Literal([u8; 4]),
}

/// 动态长度的单位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthUnit {
    /// 逻辑点。
    Points,
    /// 相对元素字号的倍数。
    Em,
}

/// 动态长度；以 1/64 逻辑点定点存储，快照不出现 `f32`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Length {
    value: i32,
    unit: LengthUnit,
}

impl Length {
    /// 逻辑点。
    pub fn px(value: f32) -> Self {
        Self::scaled(value, LengthUnit::Points)
    }

    /// 相对元素字号的倍数。
    pub fn em(value: f32) -> Self {
        Self::scaled(value, LengthUnit::Em)
    }

    fn scaled(value: f32, unit: LengthUnit) -> Self {
        let fixed = if value.is_finite() {
            (value * 64.0).round() as i32
        } else {
            0
        };
        Self::from_fixed(fixed, unit)
    }

    /// 用 1/64 逻辑点定点值构造，生成的代码与快照共用这个表示。
    pub const fn from_fixed(value: i32, unit: LengthUnit) -> Self {
        Self { value, unit }
    }

    /// 1/64 逻辑点定点值。
    pub const fn fixed(self) -> i32 {
        self.value
    }

    /// 该长度的单位。
    pub const fn unit(self) -> LengthUnit {
        self.unit
    }

    /// 解析成逻辑点；`em` 按给定字号换算。
    pub fn resolve(self, font_size: f32) -> f32 {
        let points = self.value as f32 / 64.0;
        match self.unit {
            LengthUnit::Points => points,
            LengthUnit::Em => points * font_size,
        }
    }
}

/// 动态不透明度，百分比 0–100。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Opacity(u8);

impl Opacity {
    /// 百分比形式的取值；超过 100 的输入夹到全不透明。
    pub const fn percent(percent: u8) -> Self {
        Self(if percent > 100 { 100 } else { percent })
    }

    /// 百分比数值。
    pub const fn value(self) -> u8 {
        self.0
    }
}

/// 逻辑点长度。
pub fn px(value: f32) -> Length {
    Length::px(value)
}

/// 相对元素字号的长度。
pub fn em(value: f32) -> Length {
    Length::em(value)
}

/// 一条声明来自 class 还是 inline `style:` 属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleOrigin {
    /// 来自静态 class 声明。
    Class,
    /// 来自 inline `style:` 声明。
    Inline,
}

/// 属性的类型化取值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleValue {
    /// 逻辑点；整数避免快照出现 `f32`。
    Points(i32),
    /// 主轴为水平方向。
    Row,
    /// 主轴为垂直方向。
    Column,
    /// 子节点换行。
    Wrap,
    /// 交叉轴居中。
    CenterItems,
    /// 主轴两端对齐。
    SpaceBetween,
    /// 占满可用宽度。
    FullWidth,
    /// 占满可用高度。
    FullHeight,
    /// 定位方式。
    Position(Position),
    /// 同级绘制顺序；主题 z 层级 token 或手工构造的显式值。
    ZIndex(i16),
    /// 宽高比。
    AspectRatio(AspectRatio),
    /// 占据剩余空间。
    Grow,
    /// 语义角色或显式颜色。
    Color(Color),
    /// 动态长度。
    Length(Length),
    /// 不透明度百分比（0–100）。
    Opacity(u8),
    /// 字重。
    Weight(u16),
    /// 设计 token 引用；消费方按声明属性与当前主题解析成具体值。
    Token(TokenId),
    /// 主题解析后的圆角值。
    Radius(RadiusValue),
    /// 行高倍数；以 1/64 定点表示。
    LineHeight(LineHeight),
    /// 交叉轴自身对齐。
    AlignSelf(AlignSelf),
    /// 文本水平对齐。
    TextAlign(TextAlign),
    /// 边框绘制样式。
    BorderStyle(BorderStyle),
    /// 方向性图形在 RTL 中镜像；显式 opt-in，不适用于普通图形。
    MirrorInRtl,
}

/// 一条已解析的 class 声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleDeclaration {
    property: Property,
    value: StyleValue,
    condition: Condition,
    origin: StyleOrigin,
}

impl StyleDeclaration {
    /// 组合一个 class 属性、它的类型化取值与生效条件。
    pub const fn new(property: Property, value: StyleValue, condition: Condition) -> Self {
        Self {
            property,
            value,
            condition,
            origin: StyleOrigin::Class,
        }
    }

    /// 一条 inline `style:` 声明；它总是覆盖同属性的 class 声明。
    pub const fn inline(property: Property, value: StyleValue) -> Self {
        Self {
            property,
            value,
            condition: Condition::Base,
            origin: StyleOrigin::Inline,
        }
    }

    /// 这条声明影响的属性。
    pub const fn property(self) -> Property {
        self.property
    }

    /// 这条声明的类型化取值。
    pub const fn value(self) -> StyleValue {
        self.value
    }

    /// 这条声明生效所需的控件状态。
    pub const fn condition(self) -> Condition {
        self.condition
    }

    /// 这条声明来自 class 还是 inline 属性。
    pub const fn origin(self) -> StyleOrigin {
        self.origin
    }
}

/// 一个无法解析的 class token。`offset` 是 token 在字面量中的字符偏移。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassError {
    token: String,
    offset: usize,
    message: &'static str,
}

impl ClassError {
    /// 无法解析的 token 文本。
    pub fn token(&self) -> &str {
        &self.token
    }

    /// token 在字面量中的字符偏移。
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// 稳定的诊断文本，不带 token 与偏移。
    pub const fn message(&self) -> &'static str {
        self.message
    }
}

/// 把 class 字面量解析为有顺序的类型化声明。
///
/// # Errors
///
/// 返回字面量中的全部坏 token；顺序与它们在字面量中出现的顺序一致。
/// 未登记或复合条件，以及状态变体里的非绘制属性都是错误。
pub fn parse_class_literal(text: &str) -> Result<Vec<StyleDeclaration>, Vec<ClassError>> {
    let mut declarations = Vec::new();
    let mut errors = Vec::new();
    for (token, offset) in tokens(text) {
        let mut error = |message| {
            errors.push(ClassError {
                token: token.to_owned(),
                offset,
                message,
            });
        };
        match parse_token(token) {
            Ok(parsed)
                if parsed.iter().any(|declaration| {
                    declaration.condition() != Condition::Base && !declaration.property().is_paint()
                }) =>
            {
                error("state variants may only set paint properties");
            }
            Ok(mut parsed) => declarations.append(&mut parsed),
            Err(message) => error(message),
        }
    }
    if errors.is_empty() {
        Ok(declarations)
    } else {
        Err(errors)
    }
}

/// 按字符遍历，保留每个 token 的文本与字符偏移。class 字面量很小，
/// 不需要更复杂的词法分析。
fn tokens(text: &str) -> Vec<(&str, usize)> {
    let mut tokens = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    for (char_offset, (byte, character)) in text.char_indices().enumerate() {
        if character.is_whitespace() {
            if let Some((start_byte, start_char)) = start.take() {
                tokens.push((&text[start_byte..byte], start_char));
            }
        } else if start.is_none() {
            start = Some((byte, char_offset));
        }
    }
    if let Some((start_byte, start_char)) = start {
        tokens.push((&text[start_byte..], start_char));
    }
    tokens
}

fn parse_token(token: &str) -> Result<Vec<StyleDeclaration>, &'static str> {
    let (condition, token) = split_condition(token)?;
    let mut declarations = Vec::new();
    let mut push = |property, value| {
        declarations.push(StyleDeclaration::new(property, value, condition));
    };
    match token {
        "flex-row" => push(Property::FlexDirection, StyleValue::Row),
        "flex-col" => push(Property::FlexDirection, StyleValue::Column),
        "flex-wrap" => push(Property::FlexWrap, StyleValue::Wrap),
        "items-center" => push(Property::AlignItems, StyleValue::CenterItems),
        "justify-between" => push(Property::JustifyContent, StyleValue::SpaceBetween),
        "w-full" => push(Property::Width, StyleValue::FullWidth),
        "h-full" => push(Property::Height, StyleValue::FullHeight),
        "static" => push(Property::Position, StyleValue::Position(Position::Static)),
        "relative" => push(Property::Position, StyleValue::Position(Position::Relative)),
        "absolute" => push(Property::Position, StyleValue::Position(Position::Absolute)),
        "z-base" => push_layer(&mut push, ZLayerToken::Base),
        "z-raised" => push_layer(&mut push, ZLayerToken::Raised),
        "z-sticky" => push_layer(&mut push, ZLayerToken::Sticky),
        "z-overlay" => push_layer(&mut push, ZLayerToken::Overlay),
        "z-modal" => push_layer(&mut push, ZLayerToken::Modal),
        "z-toast" => push_layer(&mut push, ZLayerToken::Toast),
        "z-tooltip" => push_layer(&mut push, ZLayerToken::Tooltip),
        "aspect-square" => push(
            Property::AspectRatio,
            StyleValue::AspectRatio(AspectRatio::new(1, 1)),
        ),
        "aspect-video" => push(
            Property::AspectRatio,
            StyleValue::AspectRatio(AspectRatio::new(16, 9)),
        ),
        "flex-1" => push(Property::FlexGrow, StyleValue::Grow),
        "self-start" => push(Property::AlignSelf, StyleValue::AlignSelf(AlignSelf::Start)),
        "self-center" => push(
            Property::AlignSelf,
            StyleValue::AlignSelf(AlignSelf::Center),
        ),
        "self-end" => push(Property::AlignSelf, StyleValue::AlignSelf(AlignSelf::End)),
        "self-stretch" => push(
            Property::AlignSelf,
            StyleValue::AlignSelf(AlignSelf::Stretch),
        ),
        "text-start" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Start)),
        "text-left" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Left)),
        "text-center" => push(
            Property::TextAlign,
            StyleValue::TextAlign(TextAlign::Center),
        ),
        "text-right" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Right)),
        "text-end" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::End)),
        "mirror-rtl" => push(Property::MirrorInRtl, StyleValue::MirrorInRtl),
        "stroke" => push_stroke(&mut push, BorderWidthToken::Thin),
        "stroke-0" => push_stroke(&mut push, BorderWidthToken::None),
        "stroke-2" => push_stroke(&mut push, BorderWidthToken::Thick),
        "bg-surface" => push_color(&mut push, Property::Background, ColorToken::Surface),
        "bg-control" => push_color(&mut push, Property::Background, ColorToken::Muted),
        "bg-control-hover" => push_color(&mut push, Property::Background, ColorToken::MutedHover),
        "bg-control-pressed" => {
            push_color(&mut push, Property::Background, ColorToken::MutedPressed)
        }
        "bg-accent" => push_color(&mut push, Property::Background, ColorToken::Primary),
        "bg-accent-hover" => push_color(&mut push, Property::Background, ColorToken::PrimaryHover),
        "bg-accent-pressed" => {
            push_color(&mut push, Property::Background, ColorToken::PrimaryPressed)
        }
        "bg-danger" => push_color(&mut push, Property::Background, ColorToken::Destructive),
        "bg-danger-hover" => push_color(
            &mut push,
            Property::Background,
            ColorToken::DestructiveHover,
        ),
        "text-default" => push_color(&mut push, Property::TextColor, ColorToken::Foreground),
        "text-muted" => push_color(&mut push, Property::TextColor, ColorToken::MutedForeground),
        "text-inverse" => push_color(
            &mut push,
            Property::TextColor,
            ColorToken::PrimaryForeground,
        ),
        "text-disabled" => push_color(
            &mut push,
            Property::TextColor,
            ColorToken::DisabledForeground,
        ),
        "border" => push_border(&mut push, BorderWidthToken::Thin),
        "border-0" => push_border(&mut push, BorderWidthToken::None),
        "border-2" => push_border(&mut push, BorderWidthToken::Thick),
        "border-solid" => push(
            Property::BorderStyle,
            StyleValue::BorderStyle(BorderStyle::Solid),
        ),
        "border-none" => push(
            Property::BorderStyle,
            StyleValue::BorderStyle(BorderStyle::None),
        ),
        "border-default" => push_color(&mut push, Property::BorderColor, ColorToken::Border),
        "border-accent" => push_color(&mut push, Property::BorderColor, ColorToken::Primary),
        "outline" => push_outline_width(&mut push, BorderWidthToken::Thin),
        "outline-0" => push_outline_width(&mut push, BorderWidthToken::None),
        "outline-2" => push_outline_width(&mut push, BorderWidthToken::Thick),
        "outline-default" => push_color(&mut push, Property::OutlineColor, ColorToken::Border),
        "outline-accent" => push_color(&mut push, Property::OutlineColor, ColorToken::Primary),
        "outline-ring" => push_color(&mut push, Property::OutlineColor, ColorToken::Ring),
        "outline-ring-border" => {
            push_color(&mut push, Property::OutlineColor, ColorToken::RingBorder)
        }
        // `ring` 是焦点环的便利写法：一次给出环宽与主题 ring 颜色，
        // `focus-visible:ring` 因此不需要再配一条颜色声明。
        "ring" => {
            push_outline_width(&mut push, BorderWidthToken::Thin);
            push_color(&mut push, Property::OutlineColor, ColorToken::Ring);
        }
        "ring-0" => push_outline_width(&mut push, BorderWidthToken::None),
        "ring-2" => {
            push_outline_width(&mut push, BorderWidthToken::Thick);
            push_color(&mut push, Property::OutlineColor, ColorToken::Ring);
        }
        "ring-border" => push_color(&mut push, Property::OutlineColor, ColorToken::RingBorder),
        "rounded-none" => push_radius(&mut push, RadiusToken::None),
        "rounded-sm" => push_radius(&mut push, RadiusToken::Small),
        "rounded-md" => push_radius(&mut push, RadiusToken::Medium),
        "rounded-lg" => push_radius(&mut push, RadiusToken::Large),
        "rounded-xl" => push_radius(&mut push, RadiusToken::XLarge),
        "rounded-full" => push_radius(&mut push, RadiusToken::Full),
        "text-xs" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XSmall),
        ),
        "text-sm" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Small),
        ),
        "text-base" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Base),
        ),
        "text-lg" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Large),
        ),
        "text-xl" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XLarge),
        ),
        "text-2xl" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XXLarge),
        ),
        "font-normal" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Normal),
        ),
        "font-medium" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Medium),
        ),
        "font-semibold" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Semibold),
        ),
        "font-bold" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Bold),
        ),
        "leading-tight" => push_leading(&mut push, LineHeightToken::Tight),
        "leading-normal" => push_leading(&mut push, LineHeightToken::Normal),
        "leading-relaxed" => push_leading(&mut push, LineHeightToken::Relaxed),
        "leading-loose" => push_leading(&mut push, LineHeightToken::Loose),
        "opacity-25" => push(Property::Opacity, StyleValue::Opacity(25)),
        "opacity-50" => push(Property::Opacity, StyleValue::Opacity(50)),
        "opacity-75" => push(Property::Opacity, StyleValue::Opacity(75)),
        "opacity-100" => push(Property::Opacity, StyleValue::Opacity(100)),
        _ => {
            if let Some((property, width)) = border_side(token)? {
                push(property, token_value(TokenId::BorderWidth(width)));
            } else if let Some(step) = spacing(token, "px-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingLeft, value);
                push(Property::PaddingRight, value);
            } else if let Some(step) = spacing(token, "py-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingTop, value);
                push(Property::PaddingBottom, value);
            } else if let Some(step) = spacing(token, "pt-")? {
                push(Property::PaddingTop, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pr-")? {
                push(Property::PaddingRight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pb-")? {
                push(Property::PaddingBottom, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pl-")? {
                push(Property::PaddingLeft, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "p-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingTop, value);
                push(Property::PaddingRight, value);
                push(Property::PaddingBottom, value);
                push(Property::PaddingLeft, value);
            } else if let Some(step) = spacing(token, "gap-")? {
                push(Property::Gap, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "w-")? {
                push(Property::Width, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "h-")? {
                push(Property::Height, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "min-w-")? {
                push(Property::MinWidth, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "min-h-")? {
                push(Property::MinHeight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "max-w-")? {
                push(Property::MaxWidth, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "max-h-")? {
                push(Property::MaxHeight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "inset-x-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetLeft, value);
                push(Property::InsetRight, value);
            } else if let Some(step) = spacing(token, "inset-y-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetTop, value);
                push(Property::InsetBottom, value);
            } else if let Some(step) = spacing(token, "inset-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetTop, value);
                push(Property::InsetRight, value);
                push(Property::InsetBottom, value);
                push(Property::InsetLeft, value);
            } else if let Some(step) = spacing(token, "top-")? {
                push(Property::InsetTop, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "right-")? {
                push(Property::InsetRight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "bottom-")? {
                push(Property::InsetBottom, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "left-")? {
                push(Property::InsetLeft, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "outline-offset-")? {
                push(Property::OutlineOffset, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "ring-offset-")? {
                push(Property::OutlineOffset, token_value(TokenId::Spacing(step)));
            } else if let Some(radius) = outline_radius(token)? {
                push_token(&mut push, Property::OutlineRadius, TokenId::Radius(radius));
            } else {
                return Err("unknown class token");
            }
        }
    }
    Ok(declarations)
}

fn token_value(token: TokenId) -> StyleValue {
    StyleValue::Token(token)
}

fn push_token(push: &mut impl FnMut(Property, StyleValue), property: Property, token: TokenId) {
    push(property, token_value(token));
}

fn push_color(push: &mut impl FnMut(Property, StyleValue), property: Property, token: ColorToken) {
    push_token(push, property, TokenId::Color(token));
}

fn push_radius(push: &mut impl FnMut(Property, StyleValue), token: RadiusToken) {
    push_token(push, Property::Radius, TokenId::Radius(token));
}

fn push_stroke(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    push_token(push, Property::IconStroke, TokenId::BorderWidth(token));
}

fn push_outline_width(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    push_token(push, Property::OutlineWidth, TokenId::BorderWidth(token));
}

/// 解析 `outline-radius-<step>`；半径刻度与元素圆角共用。
fn outline_radius(token: &str) -> Result<Option<RadiusToken>, &'static str> {
    let Some(step) = token.strip_prefix("outline-radius-") else {
        return Ok(None);
    };
    let token = match step {
        "none" => RadiusToken::None,
        "sm" => RadiusToken::Small,
        "md" => RadiusToken::Medium,
        "lg" => RadiusToken::Large,
        "xl" => RadiusToken::XLarge,
        "full" => RadiusToken::Full,
        _ => return Err("unknown outline radius step"),
    };
    Ok(Some(token))
}

fn push_layer(push: &mut impl FnMut(Property, StyleValue), token: ZLayerToken) {
    push_token(push, Property::ZIndex, TokenId::ZLayer(token));
}

fn push_leading(push: &mut impl FnMut(Property, StyleValue), token: LineHeightToken) {
    push_token(push, Property::LineHeight, TokenId::LineHeight(token));
}

/// 四边统一的边框简写；展开到每个副作用边，源码顺序在混合写法下保持成立。
fn push_border(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    let value = token_value(TokenId::BorderWidth(token));
    push(Property::BorderTop, value);
    push(Property::BorderRight, value);
    push(Property::BorderBottom, value);
    push(Property::BorderLeft, value);
}

/// 解析 `border-<side>` 与 `border-<side>-<width>`。
fn border_side(token: &str) -> Result<Option<(Property, BorderWidthToken)>, &'static str> {
    let Some(rest) = token.strip_prefix("border-") else {
        return Ok(None);
    };
    let (side, width) = match rest.split_once('-') {
        Some((side, width)) => (side, Some(width)),
        None => (rest, None),
    };
    let property = match side {
        "t" => Property::BorderTop,
        "r" => Property::BorderRight,
        "b" => Property::BorderBottom,
        "l" => Property::BorderLeft,
        _ => return Ok(None),
    };
    let width = match width {
        None => BorderWidthToken::Thin,
        Some("0") => BorderWidthToken::None,
        Some("2") => BorderWidthToken::Thick,
        Some(_) => return Err("unknown border width step"),
    };
    Ok(Some((property, width)))
}

/// 把 `[condition:]utility` 拆成条件与 utility。
fn split_condition(token: &str) -> Result<(Condition, &str), &'static str> {
    let Some((condition, utility)) = token.split_once(':') else {
        return Ok((Condition::Base, token));
    };
    if utility.contains(':') {
        return Err("compound class conditions are not supported");
    }
    let condition = match condition {
        "hover" => Condition::Hover,
        "focus" => Condition::Focus,
        "focus-visible" => Condition::FocusVisible,
        "active" => Condition::Active,
        "disabled" => Condition::Disabled,
        "checked" => Condition::Checked,
        "aria-pressed" => Condition::AriaPressed,
        "dark" => Condition::Dark,
        "drag-over" => Condition::DragOver,
        "selected" => Condition::Selected,
        "open" => Condition::Open,
        "highlighted" => Condition::Highlighted,
        "placeholder" => Condition::Placeholder,
        "read-only" => Condition::ReadOnly,
        "indeterminate" => Condition::Indeterminate,
        "invalid" => Condition::Invalid,
        _ => return Err("unknown class condition"),
    };
    Ok((condition, utility))
}

/// 解析 `<前缀><步长>`；步长在 token 刻度里查找。不是该前缀时返回 `Ok(None)`。
fn spacing(token: &str, prefix: &str) -> Result<Option<SpacingToken>, &'static str> {
    let Some(step) = token.strip_prefix(prefix) else {
        return Ok(None);
    };
    let token = match step {
        "0" => SpacingToken::Step0,
        "1" => SpacingToken::Step1,
        "2" => SpacingToken::Step2,
        "3" => SpacingToken::Step3,
        "4" => SpacingToken::Step4,
        "6" => SpacingToken::Step6,
        "8" => SpacingToken::Step8,
        "10" => SpacingToken::Step10,
        "12" => SpacingToken::Step12,
        "16" => SpacingToken::Step16,
        "20" => SpacingToken::Step20,
        "24" => SpacingToken::Step24,
        _ => return Err("unknown spacing step"),
    };
    Ok(Some(token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use crate::token::TokenValue;

    fn declaration(property: Property, value: StyleValue) -> StyleDeclaration {
        StyleDeclaration::new(property, value, Condition::Base)
    }

    fn token(property: Property, token: TokenId) -> StyleDeclaration {
        declaration(property, StyleValue::Token(token))
    }

    /// 测试专用的 token 解析：与场景用同一套属性到值类别的对应关系。
    fn resolve(value: StyleValue, theme: &Theme) -> StyleValue {
        let StyleValue::Token(token) = value else {
            return value;
        };
        match theme.get(token).expect("builtin themes cover every token") {
            TokenValue::Color(color) => StyleValue::Color(Color::Literal(color)),
            TokenValue::Spacing(points) => StyleValue::Points(points),
            TokenValue::Radius(radius) => StyleValue::Radius(radius),
            TokenValue::FontSize(points) => StyleValue::Points(points),
            TokenValue::FontWeight(weight) => StyleValue::Weight(weight),
            TokenValue::LineHeight(line) => StyleValue::LineHeight(line),
            TokenValue::BorderWidth(points) => StyleValue::Points(points),
            TokenValue::ZLayer(layer) => StyleValue::ZIndex(layer),
            other => panic!("class tokens never resolve to {other:?}"),
        }
    }

    #[test]
    fn spacing_shorthands_expand_to_per_side_longhands() {
        let parsed = parse_class_literal("p-2 px-3 py-1 pt-4 gap-6").expect("parse");
        assert_eq!(
            parsed,
            vec![
                token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step2)),
                token(
                    Property::PaddingRight,
                    TokenId::Spacing(SpacingToken::Step2)
                ),
                token(
                    Property::PaddingBottom,
                    TokenId::Spacing(SpacingToken::Step2)
                ),
                token(Property::PaddingLeft, TokenId::Spacing(SpacingToken::Step2)),
                token(Property::PaddingLeft, TokenId::Spacing(SpacingToken::Step3)),
                token(
                    Property::PaddingRight,
                    TokenId::Spacing(SpacingToken::Step3)
                ),
                token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step1)),
                token(
                    Property::PaddingBottom,
                    TokenId::Spacing(SpacingToken::Step1)
                ),
                token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step4)),
                token(Property::Gap, TokenId::Spacing(SpacingToken::Step6)),
            ]
        );
    }

    #[test]
    fn layout_utilities_map_to_their_properties() {
        let parsed = parse_class_literal(
            "flex-row flex-col flex-wrap items-center justify-between w-full flex-1",
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                declaration(Property::FlexDirection, StyleValue::Row),
                declaration(Property::FlexDirection, StyleValue::Column),
                declaration(Property::FlexWrap, StyleValue::Wrap),
                declaration(Property::AlignItems, StyleValue::CenterItems),
                declaration(Property::JustifyContent, StyleValue::SpaceBetween),
                declaration(Property::Width, StyleValue::FullWidth),
                declaration(Property::FlexGrow, StyleValue::Grow),
            ]
        );
    }

    #[test]
    fn paint_utilities_map_to_tokens() {
        let parsed = parse_class_literal(
            "bg-accent text-inverse border border-accent rounded-md opacity-50",
        )
        .expect("parse");
        let thin = StyleValue::Token(TokenId::BorderWidth(BorderWidthToken::Thin));
        assert_eq!(
            parsed,
            vec![
                token(Property::Background, TokenId::Color(ColorToken::Primary)),
                token(
                    Property::TextColor,
                    TokenId::Color(ColorToken::PrimaryForeground)
                ),
                declaration(Property::BorderTop, thin),
                declaration(Property::BorderRight, thin),
                declaration(Property::BorderBottom, thin),
                declaration(Property::BorderLeft, thin),
                token(Property::BorderColor, TokenId::Color(ColorToken::Primary)),
                token(Property::Radius, TokenId::Radius(RadiusToken::Medium)),
                declaration(Property::Opacity, StyleValue::Opacity(50)),
            ]
        );
    }

    #[test]
    fn text_utilities_map_to_size_weight_line_height_and_alignment() {
        let parsed = parse_class_literal(
            "text-sm text-base text-lg font-normal font-semibold leading-tight text-center",
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                token(Property::FontSize, TokenId::FontSize(FontSizeToken::Small)),
                token(Property::FontSize, TokenId::FontSize(FontSizeToken::Base)),
                token(Property::FontSize, TokenId::FontSize(FontSizeToken::Large)),
                token(
                    Property::FontWeight,
                    TokenId::FontWeight(FontWeightToken::Normal)
                ),
                token(
                    Property::FontWeight,
                    TokenId::FontWeight(FontWeightToken::Semibold)
                ),
                token(
                    Property::LineHeight,
                    TokenId::LineHeight(LineHeightToken::Tight)
                ),
                declaration(
                    Property::TextAlign,
                    StyleValue::TextAlign(TextAlign::Center)
                ),
            ]
        );
    }

    #[test]
    fn direction_utilities_stay_logical_until_the_scene_resolves_them() {
        let parsed = parse_class_literal("text-start text-end text-left text-right mirror-rtl")
            .expect("parse");
        assert_eq!(
            parsed,
            vec![
                declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Start)),
                declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::End)),
                declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Left)),
                declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Right)),
                declaration(Property::MirrorInRtl, StyleValue::MirrorInRtl),
            ]
        );
        assert_eq!(Direction::default(), Direction::Ltr);
        assert!(Direction::Ltr.inline_start_is_left());
        assert!(!Direction::Rtl.inline_start_is_left());
    }

    #[test]
    fn box_and_alignment_utilities_carry_their_tokens() {
        let parsed = parse_class_literal(
            "min-w-4 max-h-12 self-center border-t-2 rounded-full border-solid border-none",
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                token(Property::MinWidth, TokenId::Spacing(SpacingToken::Step4)),
                token(Property::MaxHeight, TokenId::Spacing(SpacingToken::Step12)),
                declaration(
                    Property::AlignSelf,
                    StyleValue::AlignSelf(AlignSelf::Center)
                ),
                token(
                    Property::BorderTop,
                    TokenId::BorderWidth(BorderWidthToken::Thick)
                ),
                token(Property::Radius, TokenId::Radius(RadiusToken::Full)),
                declaration(
                    Property::BorderStyle,
                    StyleValue::BorderStyle(BorderStyle::Solid)
                ),
                declaration(
                    Property::BorderStyle,
                    StyleValue::BorderStyle(BorderStyle::None)
                ),
            ]
        );
    }

    #[test]
    fn position_inset_size_and_ratio_utilities_map_to_their_properties() {
        let parsed = parse_class_literal(
            "static relative absolute h-full aspect-square aspect-video \
             top-2 right-3 bottom-4 left-6 inset-1 inset-x-2 inset-y-3",
        )
        .expect("parse");
        let inset = |property, step| token(property, TokenId::Spacing(step));
        assert_eq!(
            parsed,
            vec![
                declaration(Property::Position, StyleValue::Position(Position::Static)),
                declaration(Property::Position, StyleValue::Position(Position::Relative)),
                declaration(Property::Position, StyleValue::Position(Position::Absolute)),
                declaration(Property::Height, StyleValue::FullHeight),
                declaration(
                    Property::AspectRatio,
                    StyleValue::AspectRatio(AspectRatio::new(1, 1))
                ),
                declaration(
                    Property::AspectRatio,
                    StyleValue::AspectRatio(AspectRatio::new(16, 9))
                ),
                inset(Property::InsetTop, SpacingToken::Step2),
                inset(Property::InsetRight, SpacingToken::Step3),
                inset(Property::InsetBottom, SpacingToken::Step4),
                inset(Property::InsetLeft, SpacingToken::Step6),
                inset(Property::InsetTop, SpacingToken::Step1),
                inset(Property::InsetRight, SpacingToken::Step1),
                inset(Property::InsetBottom, SpacingToken::Step1),
                inset(Property::InsetLeft, SpacingToken::Step1),
                inset(Property::InsetLeft, SpacingToken::Step2),
                inset(Property::InsetRight, SpacingToken::Step2),
                inset(Property::InsetTop, SpacingToken::Step3),
                inset(Property::InsetBottom, SpacingToken::Step3),
            ]
        );
    }

    #[test]
    fn icon_size_and_stroke_utilities_use_tokens() {
        let parsed = parse_class_literal("w-4 h-6 stroke stroke-0 stroke-2").expect("parse");
        assert_eq!(
            parsed,
            vec![
                token(Property::Width, TokenId::Spacing(SpacingToken::Step4)),
                token(Property::Height, TokenId::Spacing(SpacingToken::Step6)),
                token(
                    Property::IconStroke,
                    TokenId::BorderWidth(BorderWidthToken::Thin)
                ),
                token(
                    Property::IconStroke,
                    TokenId::BorderWidth(BorderWidthToken::None)
                ),
                token(
                    Property::IconStroke,
                    TokenId::BorderWidth(BorderWidthToken::Thick)
                ),
            ]
        );
        let theme = Theme::light();
        assert_eq!(
            resolve(parsed[0].value(), &theme),
            StyleValue::Points(16),
            "w-4 is the spacing token in logical points"
        );
        assert_eq!(
            resolve(parsed[2].value(), &theme),
            StyleValue::Points(1),
            "stroke reads the border-width token scale"
        );
    }

    #[test]
    fn outline_and_ring_utilities_map_to_tokens() {
        let parsed = parse_class_literal(
            "outline outline-0 outline-2 outline-default outline-accent outline-ring \
             outline-ring-border outline-offset-2 outline-radius-lg ring ring-0 ring-2 ring-border",
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::Thin)
                ),
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::None)
                ),
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::Thick)
                ),
                token(Property::OutlineColor, TokenId::Color(ColorToken::Border)),
                token(Property::OutlineColor, TokenId::Color(ColorToken::Primary)),
                token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
                token(
                    Property::OutlineColor,
                    TokenId::Color(ColorToken::RingBorder)
                ),
                token(
                    Property::OutlineOffset,
                    TokenId::Spacing(SpacingToken::Step2)
                ),
                token(Property::OutlineRadius, TokenId::Radius(RadiusToken::Large)),
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::Thin)
                ),
                token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::None)
                ),
                token(
                    Property::OutlineWidth,
                    TokenId::BorderWidth(BorderWidthToken::Thick)
                ),
                token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
                token(
                    Property::OutlineColor,
                    TokenId::Color(ColorToken::RingBorder)
                ),
            ]
        );
        let theme = Theme::light();
        assert_eq!(
            resolve(parsed[0].value(), &theme),
            StyleValue::Points(1),
            "outline width uses the border-width scale"
        );
        assert_eq!(
            resolve(parsed[7].value(), &theme),
            StyleValue::Points(8),
            "outline offset uses the spacing scale"
        );
        assert_eq!(
            resolve(parsed[8].value(), &theme),
            StyleValue::Radius(RadiusValue::Points(10)),
            "outline radius uses the radius scale"
        );
        assert_eq!(
            resolve(parsed[5].value(), &theme),
            StyleValue::Color(Color::Literal([37, 99, 235, 255])),
            "outline-ring resolves the ring token through the theme"
        );
    }

    #[test]
    fn outline_state_variants_are_paint_and_bad_steps_are_errors() {
        let parsed = parse_class_literal(
            "focus-visible:ring focus-visible:outline-offset-2 focus:outline-ring-border",
        )
        .expect("outline is paint");
        assert_eq!(
            parsed
                .iter()
                .map(|declaration| declaration.condition())
                .collect::<Vec<_>>(),
            vec![
                Condition::FocusVisible,
                Condition::FocusVisible,
                Condition::FocusVisible,
                Condition::Focus,
            ],
            "ring expands to width and color declarations under the same condition"
        );
        let offset = parse_class_literal("outline-offset-5").expect_err("bad offset step");
        assert_eq!(offset[0].message(), "unknown spacing step");
        let radius = parse_class_literal("outline-radius-huge").expect_err("bad radius step");
        assert_eq!(radius[0].message(), "unknown outline radius step");
        let literal = parse_class_literal("outline-[3px]").expect_err("hardcoded width");
        assert_eq!(literal[0].message(), "unknown class token");
    }

    #[test]
    fn stacking_utilities_map_to_z_layer_tokens() {
        let parsed =
            parse_class_literal("z-base z-raised z-sticky z-overlay z-modal z-toast z-tooltip")
                .expect("parse");
        let expected: Vec<StyleDeclaration> = [
            ZLayerToken::Base,
            ZLayerToken::Raised,
            ZLayerToken::Sticky,
            ZLayerToken::Overlay,
            ZLayerToken::Modal,
            ZLayerToken::Toast,
            ZLayerToken::Tooltip,
        ]
        .into_iter()
        .map(|layer| token(Property::ZIndex, TokenId::ZLayer(layer)))
        .collect();
        assert_eq!(parsed, expected);
    }

    #[test]
    fn z_index_resolves_through_the_theme_and_is_base_only() {
        let theme = Theme::light();
        let resolved = |text: &str| {
            parse_class_literal(text)
                .expect("parse")
                .into_iter()
                .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            resolved("z-overlay"),
            vec![(Property::ZIndex, StyleValue::ZIndex(30))]
        );
        let state = parse_class_literal("hover:z-modal").expect_err("state variant");
        assert_eq!(
            state[0].message(),
            "state variants may only set paint properties"
        );
    }

    #[test]
    fn inset_utilities_resolve_against_the_theme() {
        let theme = Theme::light();
        let resolved = |text: &str| -> Vec<(Property, StyleValue)> {
            parse_class_literal(text)
                .expect("parse")
                .into_iter()
                .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
                .collect()
        };
        assert_eq!(
            resolved("inset-2"),
            vec![
                (Property::InsetTop, StyleValue::Points(8)),
                (Property::InsetRight, StyleValue::Points(8)),
                (Property::InsetBottom, StyleValue::Points(8)),
                (Property::InsetLeft, StyleValue::Points(8)),
            ]
        );
        assert_eq!(
            resolved("inset-y-1"),
            vec![
                (Property::InsetTop, StyleValue::Points(4)),
                (Property::InsetBottom, StyleValue::Points(4)),
            ]
        );
        assert_eq!(
            resolved("left-6"),
            vec![(Property::InsetLeft, StyleValue::Points(24))]
        );
    }

    #[test]
    fn invalid_layout_values_and_state_variants_are_errors() {
        let step = parse_class_literal("top-9").expect_err("bad inset step");
        assert_eq!(step[0].message(), "unknown spacing step");
        let ratio = parse_class_literal("aspect-ultrawide").expect_err("unknown ratio");
        assert_eq!(ratio[0].message(), "unknown class token");
        let state = parse_class_literal("hover:absolute").expect_err("layout state variant");
        assert_eq!(
            state[0].message(),
            "state variants may only set paint properties"
        );
        let state_inset = parse_class_literal("open:top-2").expect_err("layout state variant");
        assert_eq!(
            state_inset[0].message(),
            "state variants may only set paint properties"
        );
    }

    #[test]
    fn aspect_ratios_are_positive_fractions() {
        assert_eq!(AspectRatio::new(16, 9).numerator(), 16);
        assert_eq!(AspectRatio::new(16, 9).denominator(), 9);
        assert!((AspectRatio::new(16, 9).ratio() - 16.0 / 9.0).abs() < f32::EPSILON);
        assert!((AspectRatio::new(1, 1).ratio() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn migrated_utilities_resolve_to_the_previous_defaults() {
        let theme = Theme::light();
        let resolved = |text: &str| -> Vec<(Property, StyleValue)> {
            parse_class_literal(text)
                .expect("parse")
                .into_iter()
                .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
                .collect()
        };
        let color = |rgba| StyleValue::Color(Color::Literal(rgba));
        assert_eq!(
            resolved("bg-surface"),
            vec![(Property::Background, color([255, 255, 255, 255]))]
        );
        assert_eq!(
            resolved("bg-control"),
            vec![(Property::Background, color([228, 228, 231, 255]))]
        );
        assert_eq!(
            resolved("bg-control-hover"),
            vec![(Property::Background, color([212, 212, 216, 255]))]
        );
        assert_eq!(
            resolved("bg-control-pressed"),
            vec![(Property::Background, color([161, 161, 170, 255]))]
        );
        assert_eq!(
            resolved("bg-accent"),
            vec![(Property::Background, color([37, 99, 235, 255]))]
        );
        assert_eq!(
            resolved("bg-accent-hover"),
            vec![(Property::Background, color([29, 78, 216, 255]))]
        );
        assert_eq!(
            resolved("bg-accent-pressed"),
            vec![(Property::Background, color([30, 64, 175, 255]))]
        );
        assert_eq!(
            resolved("bg-danger"),
            vec![(Property::Background, color([220, 38, 38, 255]))]
        );
        assert_eq!(
            resolved("bg-danger-hover"),
            vec![(Property::Background, color([185, 28, 28, 255]))]
        );
        assert_eq!(
            resolved("text-default"),
            vec![(Property::TextColor, color([24, 24, 27, 255]))]
        );
        assert_eq!(
            resolved("text-muted"),
            vec![(Property::TextColor, color([82, 82, 91, 255]))]
        );
        assert_eq!(
            resolved("text-inverse"),
            vec![(Property::TextColor, color([255, 255, 255, 255]))]
        );
        assert_eq!(
            resolved("text-disabled"),
            vec![(Property::TextColor, color([161, 161, 170, 255]))]
        );
        assert_eq!(
            resolved("border-default"),
            vec![(Property::BorderColor, color([161, 161, 170, 255]))]
        );
        assert_eq!(
            resolved("border-accent"),
            vec![(Property::BorderColor, color([37, 99, 235, 255]))]
        );
        assert_eq!(
            resolved("p-2"),
            vec![
                (Property::PaddingTop, StyleValue::Points(8)),
                (Property::PaddingRight, StyleValue::Points(8)),
                (Property::PaddingBottom, StyleValue::Points(8)),
                (Property::PaddingLeft, StyleValue::Points(8)),
            ]
        );
        assert_eq!(
            resolved("px-3"),
            vec![
                (Property::PaddingLeft, StyleValue::Points(12)),
                (Property::PaddingRight, StyleValue::Points(12)),
            ]
        );
        assert_eq!(
            resolved("py-1"),
            vec![
                (Property::PaddingTop, StyleValue::Points(4)),
                (Property::PaddingBottom, StyleValue::Points(4)),
            ]
        );
        assert_eq!(
            resolved("gap-4"),
            vec![(Property::Gap, StyleValue::Points(16))]
        );
        for (utility, points) in [("rounded-sm", 4), ("rounded-md", 6), ("rounded-lg", 10)] {
            assert_eq!(
                resolved(utility),
                vec![(
                    Property::Radius,
                    StyleValue::Radius(RadiusValue::Points(points))
                )],
                "{utility}"
            );
        }
        for (utility, points) in [("text-sm", 12), ("text-base", 14), ("text-lg", 16)] {
            assert_eq!(
                resolved(utility),
                vec![(Property::FontSize, StyleValue::Points(points))],
                "{utility}"
            );
        }
        for (utility, weight) in [("font-normal", 400), ("font-semibold", 600)] {
            assert_eq!(
                resolved(utility),
                vec![(Property::FontWeight, StyleValue::Weight(weight))],
                "{utility}"
            );
        }
        let borders = resolved("border");
        assert_eq!(borders.len(), 4, "the shorthand covers every side");
        for (_, value) in borders {
            assert_eq!(value, StyleValue::Points(1), "border is one point");
        }
        assert_eq!(
            resolved("border-t-2"),
            vec![(Property::BorderTop, StyleValue::Points(2))]
        );
        assert_eq!(
            resolved("opacity-50"),
            vec![(Property::Opacity, StyleValue::Opacity(50))]
        );
    }

    #[test]
    fn the_dark_theme_changes_only_color_tokens() {
        let light = Theme::light();
        let dark = Theme::dark();
        let resolve_color = |text: &str, theme: &Theme| {
            let declaration = parse_class_literal(text).expect("parse").remove(0);
            resolve(declaration.value(), theme)
        };
        assert_eq!(
            resolve_color("bg-accent", &dark),
            StyleValue::Color(Color::Literal([96, 165, 250, 255]))
        );
        assert_eq!(
            resolve_color("text-muted", &dark),
            StyleValue::Color(Color::Literal([161, 161, 170, 255]))
        );
        for utility in ["p-2", "rounded-md", "text-sm", "font-semibold", "border"] {
            assert_eq!(
                resolve_color(utility, &light),
                resolve_color(utility, &dark),
                "{utility} is not a color token"
            );
        }
    }

    #[test]
    fn unknown_tokens_report_their_character_offset() {
        let errors = parse_class_literal("p-3 nope").expect_err("bad token");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].token(), "nope");
        assert_eq!(errors[0].offset(), 4);
        assert_eq!(errors[0].message(), "unknown class token");
    }

    #[test]
    fn hardcoded_visual_values_are_not_class_utilities() {
        // class 词表是封闭的 token 名表；任意颜色、长度与字号字面值都必须
        // 在展开期失败，不能成为绕过主题的旁路。
        for literal in [
            "bg-[#ff0000]",
            "p-[7px]",
            "gap-[3px]",
            "rounded-[3px]",
            "text-[13px]",
            "border-[3px]",
        ] {
            let errors = parse_class_literal(literal).expect_err("hardcoded value");
            assert_eq!(errors[0].token(), literal);
            assert!(
                !errors[0].message().is_empty(),
                "{literal} must carry a diagnostic"
            );
        }
    }

    #[test]
    fn every_bad_token_is_reported() {
        let errors = parse_class_literal("nope also-bad p-9").expect_err("bad tokens");
        assert_eq!(
            errors.iter().map(ClassError::token).collect::<Vec<_>>(),
            vec!["nope", "also-bad", "p-9"]
        );
        assert_eq!(errors[2].message(), "unknown spacing step");
    }

    #[test]
    fn semantic_conditions_select_their_declarations() {
        let parsed =
            parse_class_literal("disabled:bg-control-hover checked:bg-accent focus:opacity-75 aria-pressed:text-inverse")
                .expect("parse");
        assert_eq!(
            parsed,
            vec![
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                    Condition::Disabled
                ),
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::Primary)),
                    Condition::Checked
                ),
                StyleDeclaration::new(Property::Opacity, StyleValue::Opacity(75), Condition::Focus),
                StyleDeclaration::new(
                    Property::TextColor,
                    StyleValue::Token(TokenId::Color(ColorToken::PrimaryForeground)),
                    Condition::AriaPressed
                ),
            ]
        );
        assert!(Condition::Focus.rank() < Condition::Disabled.rank());
        assert!(Condition::Disabled.rank() < Condition::Checked.rank());
        assert!(Condition::Checked.rank() < Condition::AriaPressed.rank());
    }

    #[test]
    fn the_extended_state_conditions_parse_with_the_documented_rank() {
        let parsed = parse_class_literal(
            "selected:bg-accent open:bg-control highlighted:bg-control-hover \
             placeholder:text-muted read-only:text-disabled indeterminate:bg-danger \
             invalid:border-accent drag-over:bg-accent-pressed",
        )
        .expect("parse");
        assert_eq!(
            parsed
                .iter()
                .map(|declaration| declaration.condition())
                .collect::<Vec<_>>(),
            vec![
                Condition::Selected,
                Condition::Open,
                Condition::Highlighted,
                Condition::Placeholder,
                Condition::ReadOnly,
                Condition::Indeterminate,
                Condition::Invalid,
                Condition::DragOver,
            ]
        );
        assert!(Condition::Base.rank() < Condition::Dark.rank());
        assert!(Condition::Dark.rank() < Condition::Hover.rank());
        assert!(Condition::Hover.rank() < Condition::Focus.rank());
        assert!(Condition::Focus.rank() < Condition::FocusVisible.rank());
        assert!(Condition::FocusVisible.rank() < Condition::Active.rank());
        assert!(Condition::Active.rank() < Condition::DragOver.rank());
        assert!(Condition::DragOver.rank() < Condition::Disabled.rank());
        assert!(Condition::Disabled.rank() < Condition::Checked.rank());
        assert!(Condition::Checked.rank() < Condition::AriaPressed.rank());
        assert!(Condition::AriaPressed.rank() < Condition::Selected.rank());
        assert!(Condition::Selected.rank() < Condition::Open.rank());
        assert!(Condition::Open.rank() < Condition::Highlighted.rank());
        assert!(Condition::Highlighted.rank() < Condition::Placeholder.rank());
        assert!(Condition::Placeholder.rank() < Condition::ReadOnly.rank());
        assert!(Condition::ReadOnly.rank() < Condition::Indeterminate.rank());
        assert!(Condition::Indeterminate.rank() < Condition::Invalid.rank());
    }

    #[test]
    fn new_state_conditions_still_reject_layout_properties() {
        let errors =
            parse_class_literal("selected:w-full open:p-2 invalid:min-w-4 drag-over:leading-tight")
                .expect_err("layout properties");
        assert_eq!(errors.len(), 4);
        for error in &errors {
            assert_eq!(
                error.message(),
                "state variants may only set paint properties",
                "{}",
                error.token()
            );
        }
    }

    #[test]
    fn state_variants_may_only_set_paint_properties() {
        let errors = parse_class_literal("disabled:px-2 disabled:w-full").expect_err("layout");
        assert_eq!(errors.len(), 2);
        assert_eq!(
            errors[0].message(),
            "state variants may only set paint properties"
        );
        let paint = parse_class_literal("disabled:border disabled:opacity-50 disabled:rounded-md")
            .expect("border width, opacity and radius are paint");
        assert_eq!(
            paint.len(),
            6,
            "border expands to one paint declaration per side"
        );
    }

    #[test]
    fn transient_conditions_parse_with_the_documented_rank() {
        let parsed = parse_class_literal(
            "hover:bg-control-hover active:bg-control-pressed focus-visible:border-accent",
        )
        .expect("parse");
        assert_eq!(
            parsed,
            vec![
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                    Condition::Hover
                ),
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::MutedPressed)),
                    Condition::Active
                ),
                StyleDeclaration::new(
                    Property::BorderColor,
                    StyleValue::Token(TokenId::Color(ColorToken::Primary)),
                    Condition::FocusVisible
                ),
            ]
        );
        assert!(Condition::Hover.rank() < Condition::Focus.rank());
        assert!(Condition::FocusVisible.rank() < Condition::Active.rank());
        assert!(Condition::Active.rank() < Condition::Disabled.rank());
    }

    #[test]
    fn the_dark_condition_has_the_lowest_rank() {
        let parsed = parse_class_literal("dark:bg-surface hover:bg-control-hover").expect("parse");
        assert_eq!(
            parsed,
            vec![
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::Surface)),
                    Condition::Dark
                ),
                StyleDeclaration::new(
                    Property::Background,
                    StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                    Condition::Hover
                ),
            ]
        );
        assert!(Condition::Dark.rank() < Condition::Hover.rank());
    }

    #[test]
    fn unsupported_and_compound_conditions_are_errors() {
        let compound = parse_class_literal("dark:hover:bg-accent").expect_err("compound");
        assert_eq!(
            compound[0].message(),
            "compound class conditions are not supported"
        );
        let unknown = parse_class_literal("pressed:bg-accent").expect_err("unknown");
        assert_eq!(unknown[0].message(), "unknown class condition");
    }

    #[test]
    fn dynamic_lengths_are_fixed_point_and_resolve_against_the_font_size() {
        assert!((px(12.5).resolve(14.0) - 12.5).abs() < 0.01);
        assert!((em(2.0).resolve(14.0) - 28.0).abs() < 0.01);
        assert_eq!(px(1.0).unit(), LengthUnit::Points);
        assert_eq!(em(1.0).unit(), LengthUnit::Em);
        assert_eq!(Opacity::percent(50).value(), 50);
        assert_eq!(Opacity::percent(150).value(), 100, "opacity clamps to 100");
        assert_eq!(
            px(f32::NAN).resolve(14.0),
            0.0,
            "a non-finite length degrades to zero instead of trapping"
        );
    }

    #[test]
    fn inline_declarations_carry_the_inline_origin() {
        let color = StyleValue::Color(Color::Token(ColorToken::Primary));
        let inline = StyleDeclaration::inline(Property::Background, color);
        assert_eq!(inline.origin(), StyleOrigin::Inline);
        assert_eq!(inline.condition(), Condition::Base);
        assert_eq!(
            declaration(Property::Background, color).origin(),
            StyleOrigin::Class
        );
    }

    #[test]
    fn an_empty_literal_has_no_declarations() {
        assert!(parse_class_literal("   ").expect("parse").is_empty());
    }
}
