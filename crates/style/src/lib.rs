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
mod class;
mod cursor;
mod list;
mod motion;
pub mod theme;
pub mod token;
pub mod vocabulary;

pub use class::{ClassError, MAX_GRID_TRACK_COUNT, MAX_LINE_CLAMP, parse_class_literal};
pub use cursor::Cursor;
pub use list::StyleList;
pub use motion::{LoopAnimation, LoopFrame, PaintTransform, Transition};

use std::fmt;
use std::hash::{Hash, Hasher};

use crate::token::{ColorToken, LineHeight, RadiusValue, ShadowValue, TokenId};
use crate::vocabulary::DataKey;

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
    /// 子节点之间的间距；同时设置行列间距。
    Gap,
    /// 网格的行间距；覆盖 [`Self::Gap`] 设置的垂直分量。
    RowGap,
    /// 网格的列间距；覆盖 [`Self::Gap`] 设置的水平分量。
    ColumnGap,
    /// 子布局模式：flexbox 或二维网格。
    ///
    /// 未声明时使用 intrinsic 的内建模式；`flex` 与 `grid` class 只替换
    /// 布局算法，不改变其它内建样式。
    Display,
    /// 显式网格列模板。
    GridTemplateColumns,
    /// 显式网格行模板。
    GridTemplateRows,
    /// 隐式网格列的尺寸。
    GridAutoColumns,
    /// 隐式网格行的尺寸。
    GridAutoRows,
    /// 自动放置的方向与密集程度。
    GridAutoFlow,
    /// 元素在列轴上跨越的轨道数。
    GridColumn,
    /// 元素在行轴上跨越的轨道数。
    GridRow,
    /// 主轴方向。
    FlexDirection,
    /// 子节点是否换行。
    FlexWrap,
    /// 交叉轴对齐方式。
    AlignItems,
    /// 水平轴的溢出处理方式。
    OverflowX,
    /// 垂直轴的溢出处理方式。
    OverflowY,
    /// 覆盖式滚动条的厚度 token；`0` 隐藏滚动条但保留滚动。
    ScrollbarWidth,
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
    /// 主轴空间不足时的收缩权重；`0` 保持声明尺寸，不参与压缩。
    FlexShrink,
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
    /// 文本装饰线：无、下划线或删除线。
    TextDecoration,
    /// 单行溢出且不换行时的收尾方式：裁剪或省略号。
    TextOverflow,
    /// 最大显示行数；超出部分按 [`Self::TextOverflow`] 收尾。
    LineClamp,
    /// 字距；相对元素字号的倍数。
    LetterSpacing,
    /// 单词内部是否允许断行。
    WordBreak,
    /// 软换行开关。
    TextWrap,
    /// 长词的紧急断行策略。
    OverflowWrap,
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
    /// 图像内容在内容盒内的适配方式。
    ///
    /// 只改变绘制与图像放置，不参与布局或测量；内容盒仍由宽高与内边距决定。
    ObjectFit,
    /// 图像适配后剩余空间（或 `cover` 裁掉的区域）的水平对齐。
    ObjectPositionX,
    /// 图像适配后剩余空间（或 `cover` 裁掉的区域）的垂直对齐。
    ObjectPositionY,
    /// 元素是否声明为尺寸条件的查询容器，以及查询覆盖的轴。
    ///
    /// 容器声明是基础样式：它决定后代 container 条件的查询目标，因此不允许
    /// 出现在任何条件变体里，避免查询拓扑随状态或尺寸变化。
    Container,
    /// 指针悬停元素时显示的语义光标。
    ///
    /// 光标不参与布局或绘制；状态变体不能设置它，禁用与抓取中的变化由
    /// 场景按已提交状态派生（[`Cursor`]）。
    Cursor,
    /// 绘制阴影；取值是主题的 `shadow.*` token。
    ///
    /// 阴影画在元素边框盒之下，不占布局空间，也不改变命中或辅助功能边界。
    Shadow,
    /// 绘制变换：平移、缩放与旋转。
    ///
    /// 变换只作用于绘制与 damage；布局、命中、焦点显露与辅助功能边界读取
    /// 稳定几何（[`PaintTransform`]）。
    Transform,
    /// paint 过渡：声明哪些绘制属性变化时产生中间帧以及时长与曲线。
    ///
    /// 过渡本身不是绘制值，只允许基础声明；未声明过渡的元素直接跳到最终值。
    Transition,
    /// 循环绘制动画：旋转或脉冲。
    ///
    /// 动画只改绘制变换与不透明度，不改变布局、命中或辅助功能几何；取值是
    /// 封闭集合 [`LoopAnimation`]。与 [`Self::Transition`] 一样只允许基础声明。
    Animation,
}

impl Property {
    /// 绘制属性不参与布局；状态变体只允许设置这些属性。
    ///
    /// 尺寸条件（[`Condition::is_size`]）不受这条限制：它们在场景构建期
    /// 解析，可以改变布局。层叠顺序（[`Self::ZIndex`]）虽然是绘制输入，但为了
    /// 交互期顺序稳定，它也只允许基础声明：`hover:z-modal` 与布局属性一样在
    /// 展开期拒绝。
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
                | Self::TextDecoration
                | Self::MirrorInRtl
                | Self::IconStroke
                | Self::ObjectFit
                | Self::ObjectPositionX
                | Self::ObjectPositionY
                | Self::Shadow
                | Self::Transform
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

/// 尺寸条件的断点档位。
///
/// 档位只给出名称；阈值是 `breakpoint.*` token，由主题解析，按最小尺寸
/// 比较：视口或容器在查询轴上大于等于阈值时条件成立。`sm` 是最小档位，
/// 也是所有更大档位的子集；同一属性被多个档位设置时，更大的档位优先。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Breakpoint {
    /// `sm` 档。
    Small,
    /// `md` 档。
    Medium,
    /// `lg` 档。
    Large,
    /// `xl` 档。
    XLarge,
    /// `3xl` 档。
    ThreeXLarge,
    /// `4xl` 档。
    FourXLarge,
}

impl Breakpoint {
    /// 全部档位，按从小到大排列。
    pub const ALL: [Self; 6] = [
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::XLarge,
        Self::ThreeXLarge,
        Self::FourXLarge,
    ];

    /// 档位在 `ALL` 中的下标；0 是最小档。
    pub const fn index(self) -> u8 {
        match self {
            Self::Small => 0,
            Self::Medium => 1,
            Self::Large => 2,
            Self::XLarge => 3,
            Self::ThreeXLarge => 4,
            Self::FourXLarge => 5,
        }
    }

    /// 对应的断点 token。
    pub const fn token(self) -> crate::token::BreakpointToken {
        use crate::token::BreakpointToken;
        match self {
            Self::Small => BreakpointToken::Small,
            Self::Medium => BreakpointToken::Medium,
            Self::Large => BreakpointToken::Large,
            Self::XLarge => BreakpointToken::XLarge,
            Self::ThreeXLarge => BreakpointToken::ThreeXLarge,
            Self::FourXLarge => BreakpointToken::FourXLarge,
        }
    }

    /// 按 class 词表里的档位名查找；`sm`、`md`、`lg`、`xl`、`3xl`、`4xl`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sm" => Some(Self::Small),
            "md" => Some(Self::Medium),
            "lg" => Some(Self::Large),
            "xl" => Some(Self::XLarge),
            "3xl" => Some(Self::ThreeXLarge),
            "4xl" => Some(Self::FourXLarge),
            _ => None,
        }
    }
}

/// 一个元素声明为尺寸条件容器时覆盖的轴。
///
/// 容器尺寸取内容盒；后代条件查询最近的合格祖先。`InlineSize` 只响应
/// inline 轴（宽度）条件，块轴（高度）条件继续向外找 `Size` 容器；`Size`
/// 同时响应两个轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerType {
    /// 只查询 inline 轴；对应 `container` class。
    InlineSize,
    /// 同时查询 inline 与块轴；对应 `container-size` class。
    Size,
}

/// 一层条件：封闭词表里的一个匹配器。
///
/// 层分三类：状态变体（`hover:`、`dark:` 等）只允许绘制属性，避免交互或
/// 外观变化改变几何；尺寸条件（`sm:`、`@md:` 等）可以设置布局属性，在场景
/// 构建期解析，不进入业务状态；数据属性条件读元素已提交的 `data-*` 属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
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
    /// 视口宽度至少达到断点（min-width）。
    ViewportWidth(Breakpoint),
    /// 视口高度至少达到断点（min-height）。
    ViewportHeight(Breakpoint),
    /// 最近的 inline-size 容器宽度至少达到断点。
    ContainerWidth(Breakpoint),
    /// 最近的 size 容器高度至少达到断点。
    ContainerHeight(Breakpoint),
    /// 元素自身的数据属性：`data-[<键>]` 命中属性存在，`data-[<键>=<值>]` 命中
    /// 属性文本相等。
    ///
    /// 属性条件描述组件变体而不是交互瞬态：它在场景构建期按已提交属性求值，
    /// 因此和尺寸条件一样可以设置布局属性。
    Attr {
        /// 数据属性键。
        key: DataKey,
        /// 期望的属性文本；`None` 只要求属性存在。
        value: Option<&'static str>,
    },
    /// 元素未展开；`data-closed` 的类型化状态条件。
    Closed,
    /// 复选框既未勾选也不是部分选中；`data-unchecked` 的类型化状态条件。
    Unchecked,
}

impl Layer {
    /// 这一层在条件链里的优先级；数值大者胜出。
    ///
    /// 顺序是：环境（`dark`）最低；尺寸条件其次，先按断点档位递增，同一档位
    /// 下 container 高于视口（容器比视口更接近组件）；数据属性条件再次，它
    /// 描述组件变体而不是交互瞬态；指针与键盘瞬态（`hover`、`focus`、
    /// `focus-visible`、`active`、`drag-over`）再次；`disabled` 高于瞬态；
    /// 切换与选择语义（`checked`、`aria-pressed`、`selected`、`open`、
    /// `closed`、`highlighted`）再次；输入状态（`placeholder`、`read-only`、
    /// `indeterminate`、`unchecked`、`invalid`）最高，其中 `invalid` 胜出，
    /// 保证错误样式不会被其它状态覆盖。`open` 与 `closed`、`indeterminate`
    /// 与 `unchecked` 各自同 rank。
    pub const fn rank(self) -> u8 {
        match self {
            Self::Dark => 1,
            Self::ViewportWidth(bp) | Self::ViewportHeight(bp) => 2 + 2 * bp.index(),
            Self::ContainerWidth(bp) | Self::ContainerHeight(bp) => 3 + 2 * bp.index(),
            Self::Attr { .. } => 20,
            Self::Hover => 21,
            Self::Focus => 22,
            Self::FocusVisible => 23,
            Self::Active => 24,
            Self::DragOver => 25,
            Self::Disabled => 26,
            Self::Checked => 27,
            Self::AriaPressed => 28,
            Self::Selected => 29,
            Self::Open | Self::Closed => 30,
            Self::Highlighted => 31,
            Self::Placeholder => 32,
            Self::ReadOnly => 33,
            Self::Indeterminate | Self::Unchecked => 34,
            Self::Invalid => 35,
        }
    }

    /// 这一层是否是状态变体；状态变体只允许设置绘制属性。
    ///
    /// 尺寸条件与数据属性条件返回 `false`：前者在场景构建期解析，后者描述
    /// 组件变体（`data-[size=lg]:px-4` 改变几何是它的用途）。`Dark` 是环境
    /// 条件，但与状态一样只允许绘制属性，因为外观切换不应改变几何。
    pub const fn is_state_variant(self) -> bool {
        !matches!(
            self,
            Self::Attr { .. }
                | Self::ViewportWidth(_)
                | Self::ViewportHeight(_)
                | Self::ContainerWidth(_)
                | Self::ContainerHeight(_)
        )
    }

    /// 这一层是否是视口尺寸条件。
    pub const fn is_viewport_size(self) -> bool {
        matches!(self, Self::ViewportWidth(_) | Self::ViewportHeight(_))
    }

    /// 这一层是否是 container 尺寸条件；这类条件需要第二次布局。
    pub const fn is_container_size(self) -> bool {
        matches!(self, Self::ContainerWidth(_) | Self::ContainerHeight(_))
    }

    /// 这一层是否是尺寸条件（视口或 container）。
    pub const fn is_size(self) -> bool {
        self.is_viewport_size() || self.is_container_size()
    }
}

/// 一条声明生效的条件：按书写顺序排列的层列表。
///
/// 叠加是合取：每一层都成立时条件才成立，求值按书写顺序短路。层数有界
/// （[`MAX_LAYERS`]），因此条件保持 `Copy` 并能进入 `&'static` 配方表；
/// 每一层都取自封闭词表 [`Layer`]，没有任意选择器入口。零层即无条件。
#[derive(Clone, Copy)]
pub struct Condition {
    layers: [Layer; MAX_LAYERS],
    len: u8,
}

/// 一个条件最多叠加的层数；超过上限是解析错误。
pub const MAX_LAYERS: usize = 4;

impl Condition {
    /// 无条件，按源码顺序参与。
    pub const BASE: Self = Self {
        layers: [Layer::Dark; MAX_LAYERS],
        len: 0,
    };

    /// 只有一层的条件。
    pub const fn single(layer: Layer) -> Self {
        let mut layers = [Layer::Dark; MAX_LAYERS];
        layers[0] = layer;
        Self { layers, len: 1 }
    }

    /// 按书写顺序叠加若干层。
    ///
    /// # Panics
    ///
    /// 层数超过 [`MAX_LAYERS`] 时 panic；在宏展开的 const 上下文里这是
    /// 编译期错误。
    pub const fn from_layers<const N: usize>(layers: [Layer; N]) -> Self {
        assert!(
            N <= MAX_LAYERS,
            "a condition stacks at most MAX_LAYERS layers"
        );
        let mut stored = [Layer::Dark; MAX_LAYERS];
        let mut index = 0;
        while index < N {
            stored[index] = layers[index];
            index += 1;
        }
        Self {
            layers: stored,
            len: N as u8,
        }
    }

    /// 按书写顺序叠加若干层；层数超过 [`MAX_LAYERS`] 时返回 `None`。
    pub fn from_slice(layers: &[Layer]) -> Option<Self> {
        if layers.len() > MAX_LAYERS {
            return None;
        }
        let mut stored = [Layer::Dark; MAX_LAYERS];
        stored[..layers.len()].copy_from_slice(layers);
        Some(Self {
            layers: stored,
            len: layers.len() as u8,
        })
    }

    /// 视口宽度至少达到断点。
    pub const fn viewport_width(breakpoint: Breakpoint) -> Self {
        Self::single(Layer::ViewportWidth(breakpoint))
    }

    /// 视口高度至少达到断点。
    pub const fn viewport_height(breakpoint: Breakpoint) -> Self {
        Self::single(Layer::ViewportHeight(breakpoint))
    }

    /// 最近的 inline-size 容器宽度至少达到断点。
    pub const fn container_width(breakpoint: Breakpoint) -> Self {
        Self::single(Layer::ContainerWidth(breakpoint))
    }

    /// 最近的 size 容器高度至少达到断点。
    pub const fn container_height(breakpoint: Breakpoint) -> Self {
        Self::single(Layer::ContainerHeight(breakpoint))
    }

    /// 元素自身的数据属性条件；`value` 为 `None` 时只要求属性存在。
    pub const fn attr(key: DataKey, value: Option<&'static str>) -> Self {
        Self::single(Layer::Attr { key, value })
    }

    /// 应用处于深色外观。
    pub const DARK: Self = Self::single(Layer::Dark);
    /// 命中测试的最上层元素就是该节点。
    pub const HOVER: Self = Self::single(Layer::Hover);
    /// 元素持有焦点。
    pub const FOCUS: Self = Self::single(Layer::Focus);
    /// 键盘输入方式下的焦点。
    pub const FOCUS_VISIBLE: Self = Self::single(Layer::FocusVisible);
    /// 指针正按在该节点上。
    pub const ACTIVE: Self = Self::single(Layer::Active);
    /// 元素处于禁用状态。
    pub const DISABLED: Self = Self::single(Layer::Disabled);
    /// checkbox 处于勾选状态。
    pub const CHECKED: Self = Self::single(Layer::Checked);
    /// 按钮的按下语义状态。
    pub const ARIA_PRESSED: Self = Self::single(Layer::AriaPressed);
    /// 指针正拖到该节点上。
    pub const DRAG_OVER: Self = Self::single(Layer::DragOver);
    /// 列表项或标签处于选中状态。
    pub const SELECTED: Self = Self::single(Layer::Selected);
    /// 元素处于展开状态。
    pub const OPEN: Self = Self::single(Layer::Open);
    /// 元素被键盘或指针高亮。
    pub const HIGHLIGHTED: Self = Self::single(Layer::Highlighted);
    /// 文本输入显示占位内容。
    pub const PLACEHOLDER: Self = Self::single(Layer::Placeholder);
    /// 元素只读。
    pub const READ_ONLY: Self = Self::single(Layer::ReadOnly);
    /// 复选框处于部分选中状态。
    pub const INDETERMINATE: Self = Self::single(Layer::Indeterminate);
    /// 输入值无效。
    pub const INVALID: Self = Self::single(Layer::Invalid);
    /// 元素未展开。
    pub const CLOSED: Self = Self::single(Layer::Closed);
    /// 复选框既未勾选也不是部分选中。
    pub const UNCHECKED: Self = Self::single(Layer::Unchecked);

    /// 按书写顺序排列的层；无条件时为空。
    pub fn layers(&self) -> &[Layer] {
        self.layers.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// 是否无条件。
    pub const fn is_base(self) -> bool {
        self.len == 0
    }

    /// 同一属性被多条活动声明设置时的优先级；数值大者胜出，相同数值用更晚的源码顺序。
    ///
    /// 叠加条件取各层 rank 的最大值，并按层数递增：叠加因此不弱于它的任何
    /// 一层，同最大值时层数多的一方更具体；单层之间的相对顺序保持不变，
    /// `invalid` 仍然最高。书写顺序不影响 rank，同一组层的不同顺序按源码
    /// 顺序决胜。
    pub const fn rank(self) -> u16 {
        let mut max = 0;
        let mut index = 0;
        while index < self.len as usize {
            let rank = self.layers[index].rank() as u16;
            if rank > max {
                max = rank;
            }
            index += 1;
        }
        max * MAX_LAYERS as u16 + self.len.saturating_sub(1) as u16
    }

    /// 是否是状态变体；状态变体只允许设置绘制属性。
    ///
    /// 叠加里只要有一层是状态变体，整个条件就按状态变体处理。
    pub const fn is_state_variant(self) -> bool {
        let mut index = 0;
        while index < self.len as usize {
            if self.layers[index].is_state_variant() {
                return true;
            }
            index += 1;
        }
        false
    }

    /// 是否含视口尺寸条件。
    pub fn is_viewport_size(self) -> bool {
        self.layers().iter().any(|layer| layer.is_viewport_size())
    }

    /// 是否含 container 尺寸条件；这类条件需要第二次布局。
    pub fn is_container_size(self) -> bool {
        self.layers().iter().any(|layer| layer.is_container_size())
    }

    /// 是否含尺寸条件（视口或 container）。
    pub fn is_size(self) -> bool {
        self.layers().iter().any(|layer| layer.is_size())
    }
}

/// 层列表按内容比较：未使用的槽位不参与。
impl PartialEq for Condition {
    fn eq(&self, other: &Self) -> bool {
        self.layers() == other.layers()
    }
}

impl Eq for Condition {}

impl Hash for Condition {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.layers().hash(state);
    }
}

impl fmt::Debug for Condition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_base() {
            return formatter.write_str("Condition::BASE");
        }
        formatter
            .debug_tuple("Condition")
            .field(&self.layers())
            .finish()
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
    /// 子布局模式。
    Display(Display),
    /// 显式网格模板。
    GridTemplate(GridTemplate),
    /// 一个隐式轨道的尺寸。
    GridTrack(GridTrack),
    /// 网格自动放置策略。
    GridAutoFlow(GridAutoFlow),
    /// 一个轴上的跨越轨道数。
    GridSpan(GridSpan),
    /// 子节点换行。
    Wrap,
    /// 交叉轴居中。
    CenterItems,
    /// 主轴两端对齐。
    SpaceBetween,
    /// 主轴居中。
    Center,
    /// 占满可用宽度。
    FullWidth,
    /// 占满可用高度。
    FullHeight,
    /// 定位方式。
    Position(Position),
    /// 一个轴上的溢出处理方式。
    Overflow(Overflow),
    /// 同级绘制顺序；主题 z 层级 token 或手工构造的显式值。
    ZIndex(i16),
    /// 宽高比。
    AspectRatio(AspectRatio),
    /// 占据剩余空间。
    Grow,
    /// 不参与主轴收缩；滚动内容用它保住声明尺寸。
    Shrink,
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
    /// 文本装饰线。
    TextDecoration(TextDecoration),
    /// 溢出收尾方式。
    TextOverflow(TextOverflow),
    /// 最大显示行数；1..=32。
    LineClamp(u16),
    /// 字距。
    LetterSpacing(LetterSpacing),
    /// 单词内的断行规则。
    WordBreak(WordBreak),
    /// 软换行开关。
    TextWrap(TextWrapMode),
    /// 长词的紧急断行策略。
    OverflowWrap(OverflowWrap),
    /// 边框绘制样式。
    BorderStyle(BorderStyle),
    /// 方向性图形在 RTL 中镜像；显式 opt-in，不适用于普通图形。
    MirrorInRtl,
    /// 图像适配方式。
    ObjectFit(ObjectFit),
    /// 图像水平放置。
    ImageAlignX(ImageAlignX),
    /// 图像垂直放置。
    ImageAlignY(ImageAlignY),
    /// 查询容器的声明。
    Container(ContainerType),
    /// 语义光标。
    Cursor(Cursor),
    /// 阴影 token 解析后的偏移、模糊、扩散与颜色来源。
    Shadow(ShadowValue),
    /// 绘制变换。
    Transform(PaintTransform),
    /// paint 过渡的时长与曲线。
    Transition(Transition),
    /// 循环绘制动画。
    Animation(LoopAnimation),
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
            condition: Condition::BASE,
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

#[cfg(test)]
mod tests;
