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
//! 尺寸条件把断点档位（[`Breakpoint`]）与查询来源（视口或声明容器）编成
//! [`Layer`] 的变体；阈值是 `breakpoint.*` token，场景构建期按主题解析。
//! container 条件只查询 [`ContainerType`] 祖先的内容盒，本 crate 不执行布局。
//! [`Condition`] 按书写顺序叠加这些层。
//!
//! [`vocabulary`] 登记 intrinsic 标签、语义角色、属性键与事件键，供宏、呈现、
//! 场景与辅助技术共用；宏按它校验展开，呈现快照把语义键投影成类型化状态，
//! 场景与辅助功能树读取同一份状态。
//!
//! [`token`] 登记颜色、间距、圆角、字体、阴影、动效、z 层级、不透明度与
//! 绘制变换 token，[`theme`] 提供 light/dark/高对比度与自定义主题契约。
//!
//! 本 crate 是 Tier 1 公共面，依赖零依赖的 `zenui-css`；`zenui-macro` 与
//! facade 都转发它的类型与构造函数。公开面包含属性、条件、长度、值与词汇、
//! token 与主题登记，以及 [`cascade`] 的阶段、原点、紧凑声明与能力矩阵契约；
//! 不含布局与绘制，Tailwind 前端留在 `zenui-tailwind`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod cascade;
mod cursor;
mod motion;
pub mod theme;
pub mod token;
pub mod vocabulary;

pub use cursor::Cursor;
pub use motion::{LoopAnimation, LoopFrame, PaintTransform, Transition};

use crate::token::ColorToken;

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

/// 图像内容在内容盒内的适配方式；对应 CSS `object-fit`。
///
/// 只决定绘制时的缩放与裁剪，不改变元素几何。默认 [`ObjectFit::Contain`]：
/// 图像等比缩放并完整落在内容盒内，避免默认拉伸变形。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ObjectFit {
    /// 等比缩放，完整放入内容盒；剩余空间按位置对齐留空。
    #[default]
    Contain,
    /// 等比缩放，铺满内容盒；溢出的部分裁剪。
    Cover,
    /// 拉伸到内容盒的宽高，不保持宽高比。
    Fill,
    /// 不缩放；超出内容盒的部分裁剪。
    None,
    /// 比内容盒小时保持自然尺寸，否则等同 `Contain`。
    ScaleDown,
}

/// `object-fit` 之后的水平放置：逻辑起点/终点或显式物理边。
///
/// `Start` 与 `End` 随界面方向翻转；`Left` 与 `Right` 始终是物理边。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageAlignX {
    /// 行内起点：LTR 左、RTL 右。
    Start,
    /// 水平居中。
    #[default]
    Center,
    /// 行内终点：LTR 右、RTL 左。
    End,
    /// 物理左边。
    Left,
    /// 物理右边。
    Right,
}

/// `object-fit` 之后的垂直放置：逻辑起点/终点或居中。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageAlignY {
    /// 顶部。
    Start,
    /// 垂直居中。
    #[default]
    Center,
    /// 底部。
    End,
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

/// 一个轴上的溢出处理方式。
///
/// `Visible` 是未声明时的默认值：内容不裁剪，也不建立滚动容器。
/// `Hidden` 与 `Clip` 裁剪到 padding box，且不接受用户滚动；`Clip`
/// 不建立滚动容器，与另一轴 `Visible` 组合时另一轴保持 `Visible`（单轴裁剪，不转为 `Auto`）。
/// `Scroll` 与 `Auto` 建立可滚动容器：`Scroll` 在内容未溢出时也保留轨道，
/// `Auto` 只在内容溢出时出现滚动条。任一轴为 `Hidden` / `Scroll` / `Auto` 时，
/// 另一轴的 `Visible` 计算为 `Auto`；`Clip` 保持 `Clip`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Overflow {
    /// 不裁剪、不滚动。
    #[default]
    Visible,
    /// 裁剪内容，但不接受用户滚动。
    Hidden,
    /// 严格裁剪内容且不建立滚动容器。
    Clip,
    /// 裁剪内容，可滚动，始终保留滚动条轨道。
    Scroll,
    /// 裁剪内容，可滚动，内容溢出时才显示滚动条。
    Auto,
}

impl Overflow {
    /// 该轴是否裁剪内容。
    pub const fn clips(self) -> bool {
        !matches!(self, Self::Visible)
    }

    /// 该轴是否接受用户滚动（滚轮、键盘、滚动条与 UIA）。
    pub const fn is_scrollable(self) -> bool {
        matches!(self, Self::Scroll | Self::Auto)
    }
}

/// 元素的子布局模式。
///
/// `Flex` 是未声明时的默认值；class 的 `flex` 与 `grid` 只替换布局算法，
/// intrinsic 的内建间距、对齐与尺寸仍然生效。网格模式是 Taffy grid 的
/// 封闭词汇映射，不引入 CSS 字符串、selector 或媒体查询。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Display {
    /// 单轴 flexbox。
    #[default]
    Flex,
    /// 二维网格。
    Grid,
}

/// 网格自动放置的方向与密集程度。
///
/// `Row` 按行填满后换行，`Column` 按列填满后换列；`Dense` 变体允许自动
/// 放置回填前面留下的空单元。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridAutoFlow {
    /// 逐行填充；默认值。
    #[default]
    Row,
    /// 逐列填充。
    Column,
    /// 逐行填充并回填空单元。
    RowDense,
    /// 逐列填充并回填空单元。
    ColumnDense,
}

/// 一个网格轨道的尺寸函数。
///
/// 词表只包含固定逻辑点、弹性份额与三个内容关键字；百分比、`calc()` 与
/// 任意字符串不进入布局词汇。`Fraction` 映射为 `minmax(0, Nfr)`，即轨道
/// 最小为 0、按份额分配剩余空间。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridTrack {
    /// 由内容与可用空间自动决定。
    Auto,
    /// 最小内容尺寸。
    MinContent,
    /// 最大内容尺寸。
    MaxContent,
    /// 固定逻辑点。
    Fixed(i32),
    /// 弹性份额；正整数，`0` 在布局时按 1 处理。
    Fraction(u16),
}

/// 显式网格模板：无模板、单个轨道或同一轨道的重复。
///
/// 模板只描述显式轨道；放不下的自动放置项进入由 [`GridAutoFlow`] 与
/// [`StyleValue::GridTrack`] 描述的隐式轨道。重复次数来自封闭词表的
/// 1–12；手工构造的 0 次重复按无模板处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridTemplate {
    /// 没有显式轨道。
    None,
    /// 一个显式轨道。
    Single(GridTrack),
    /// 同一轨道重复 `count` 次。
    Repeat {
        /// 重复次数。
        count: u8,
        /// 重复的轨道尺寸。
        track: GridTrack,
    },
}

impl GridTemplate {
    /// 没有显式轨道。
    pub const fn none() -> Self {
        Self::None
    }

    /// 一个显式轨道。
    pub const fn single(track: GridTrack) -> Self {
        Self::Single(track)
    }

    /// 同一轨道重复 `count` 次；词表只产生 1–12。
    pub const fn repeat(count: u8, track: GridTrack) -> Self {
        Self::Repeat { count, track }
    }
}

/// 元素在一个网格轴上跨越的轨道数。
///
/// `Tracks` 从自动放置的位置开始跨过指定数量；`Full` 跨过整个显式网格
/// （CSS 的 `1 / -1` 线上跨度）。逻辑方向由场景环境决定：RTL 下起始边在
/// 右侧，跨度语义不变。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridSpan {
    /// 跨过指定数量的轨道；`0` 在布局时按自动放置处理。
    Tracks(u16),
    /// 跨过整个显式网格。
    Full,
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

/// 文本装饰线。
///
/// 装饰线只影响绘制：它不改字形位置、布局尺寸、命中测试或辅助功能文本，
/// 因此可以出现在 `hover:` 等状态变体里。下划线与删除线各自按文本行发射
/// 一条装饰矩形，颜色跟随元素文本色与不透明度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextDecoration {
    /// 不绘制装饰线。
    #[default]
    None,
    /// 下划线；绘制在基线下方。
    Underline,
    /// 删除线；绘制在基线略上方，穿过字形中部。
    LineThrough,
}

/// 文本溢出并需要收尾时使用的方式。
///
/// `Ellipsis` 只在存在行数限制时生效：显式 `LineClamp`，或
/// `TextOverflow::Ellipsis` 与 [`TextWrapMode::NoWrap`] 同时声明（`truncate`
/// class 的写法）。省略号按实际字体宽度测量，只占据可见文本之后的位置，
/// 不计入源文本的字符偏移。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextOverflow {
    /// 直接裁掉溢出的文本，不添加省略号。
    #[default]
    Clip,
    /// 在可见前缀之后追加 U+2026 省略号。
    Ellipsis,
}

/// 软换行开关。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapMode {
    /// 按断行规则换行；默认值。
    #[default]
    Wrap,
    /// 不在软换行机会处换行；显式换行符仍然有效。
    NoWrap,
}

/// 单词内部的断行规则。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordBreak {
    /// 按语言的通常规则断行；默认值。
    #[default]
    Normal,
    /// 允许在单词内部任意字符之间断行。
    BreakAll,
    /// 禁止在单词内部断行；CJK 连续文本仍按 Unicode 规则处理。
    KeepAll,
}

/// 长词超出可用宽度时的紧急断行策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverflowWrap {
    /// 只在 [`WordBreak`] 允许的位置断行；默认值。
    #[default]
    Normal,
    /// 单词无法放入一行时允许在任意位置紧急断行。
    BreakWord,
    /// 与 `BreakWord` 相同，但按 CSS 语义影响 min-content 的测量。
    Anywhere,
}

/// 字距；以 1/64 em 定点存储，相对元素字号解析。
///
/// 负值收紧、正值放宽。定点表示让 class 声明、快照与缓存键不出现 `f32`；
/// [`Self::resolve`] 在整形前按最终字号（含文本缩放）换算成逻辑点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LetterSpacing(i16);

impl LetterSpacing {
    /// 用 1/64 em 定点值构造；64 表示 1em。
    pub const fn from_fixed(value: i16) -> Self {
        Self(value)
    }

    /// 1/64 em 定点值。
    pub const fn fixed(self) -> i16 {
        self.0
    }

    /// 按字号（逻辑点）换算成逻辑点字距。
    pub fn resolve(self, font_size: f32) -> f32 {
        f32::from(self.0) / 64.0 * font_size
    }
}

/// 边框绘制样式；渲染器当前只绘制实线。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderStyle {
    /// 实线。
    Solid,
    /// 不绘制边框；宽度仍参与显式声明的解析。
    None,
}

/// 一个元素声明为尺寸条件容器时覆盖的轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerType {
    /// 只查询 inline 轴。
    InlineSize,
    /// 同时查询 inline 与块轴。
    Size,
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
    /// 按当前主题解析并按百分比缩放 alpha 的颜色 token。
    ///
    /// class 的 `bg-accent/50` 这类 alpha 修饰产生它：主题给出 RGBA，alpha
    /// 通道再乘以百分比；百分比是 0–100 的整数，结果按四舍五入取整。
    TokenAlpha(ColorToken, u8),
    /// 绕过主题的固定 RGBA 字节。
    Literal([u8; 4]),
}

impl Color {
    /// 序列化为标准 CSS 颜色值（token 输出 `var(--color-*)`，带透明度的 token 输出 `color-mix()`，字面量输出无损十六进制）。
    #[must_use]
    pub fn to_css_value(self) -> String {
        match self {
            Self::Token(token) => format!("var({})", crate::theme::color_token_css_var(token)),
            Self::TokenAlpha(token, pct) => format!(
                "color-mix(in srgb, var({}) {}%, transparent)",
                crate::theme::color_token_css_var(token),
                pct.min(100),
            ),
            Self::Literal([r, g, b, 255]) => format!("#{r:02x}{g:02x}{b:02x}"),
            Self::Literal([r, g, b, a]) => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
        }
    }
}

/// 动态长度的单位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthUnit {
    /// 逻辑点。
    Points,
    /// 相对元素字号的倍数。
    Em,
    /// 相对包含块尺寸的百分比，取值 0–100；只在宽度与高度上有意义。
    Percent,
}

/// 动态长度；以 1/64 单位定点存储，快照不出现 `f32`。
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

    /// 相对包含块宽/高的百分比；非有限值按 0 处理，超出范围夹到 0–100。
    ///
    /// 百分比只用于宽度、高度与最大高度：布局按包含块尺寸解析；其它消费方
    /// 没有包含块可参照，[`Length::resolve`] 对百分比返回 0。
    pub fn percent(value: f32) -> Self {
        let clamped = if value.is_finite() {
            value.clamp(0.0, 100.0)
        } else {
            0.0
        };
        Self::scaled(clamped, LengthUnit::Percent)
    }

    fn scaled(value: f32, unit: LengthUnit) -> Self {
        let fixed = if value.is_finite() {
            (value * 64.0).round() as i32
        } else {
            0
        };
        Self::from_fixed(fixed, unit)
    }

    /// 用 1/64 单位定点值构造，生成的代码与快照共用这个表示。
    pub const fn from_fixed(value: i32, unit: LengthUnit) -> Self {
        Self { value, unit }
    }

    /// 1/64 单位的定点值：逻辑点、em 或百分比。
    pub const fn fixed(self) -> i32 {
        self.value
    }

    /// 该长度的单位。
    pub const fn unit(self) -> LengthUnit {
        self.unit
    }

    /// 百分比数值；其它单位返回 `None`。
    pub fn percent_value(self) -> Option<f32> {
        (self.unit == LengthUnit::Percent).then(|| self.value as f32 / 64.0)
    }

    /// 解析成逻辑点；`em` 按给定字号换算，百分比没有逻辑点等价物，返回 0。
    pub fn resolve(self, font_size: f32) -> f32 {
        let points = self.value as f32 / 64.0;
        match self.unit {
            LengthUnit::Points => points,
            LengthUnit::Em => points * font_size,
            LengthUnit::Percent => 0.0,
        }
    }

    /// 序列化为标准 CSS 长度/百分比值（如 `16px`、`1.5em`、`50%`）。
    #[must_use]
    pub fn to_css_value(self) -> String {
        let val = self.value as f32 / 64.0;
        match self.unit {
            LengthUnit::Points => format!("{val}px"),
            LengthUnit::Em => format!("{val}em"),
            LengthUnit::Percent => format!("{val}%"),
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

    /// 序列化为标准 CSS `opacity` 数值（`0`..=`1`）。
    #[must_use]
    pub fn to_css_value(self) -> String {
        format!("{}", f32::from(self.0) / 100.0)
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

#[cfg(test)]
mod tests;
