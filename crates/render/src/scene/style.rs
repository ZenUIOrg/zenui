//! 场景样式：intrinsic 分类与解析后的绘制值。

use zenui_style::cascade::{
    BlendModeVal, ContainFlags, FontFamilyId, FontFeatureSettingsId, FontSmoothingVal,
    FontVariantCapsVal, FontVariationSettingsId, HyphensVal, IsolationVal, LengthPercentage,
    PointerEventsVal, TextAlignVal, TextOverflowVal, TextTransformVal, TextWrapStyleVal,
    TransitionEasing, UserSelectVal, VisibilityVal, WhiteSpaceCollapseVal, WillChangeFlags,
};
use zenui_style::{
    BorderStyle, Color, ContainerType, Direction, ImageAlignX, ImageAlignY, LoopAnimation,
    ObjectFit, Overflow, OverflowWrap, PaintTransform, TextAlign, TextDecoration, TextOverflow,
    TextWrapMode, WordBreak,
};

use crate::text;

pub(crate) use super::style_interp::sample_cubic_bezier_f64;
pub(super) use super::style_interp::visual;
pub use super::style_interp::{PaintTransition, Shadow};

/// 场景理解的 intrinsic；其他 tag 是显式错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intrinsic {
    View,
    Form,
    Text,
    Button,
    Checkbox,
    TextInput,
    Overlay,
    Icon,
    Image,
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
            "overlay" => Some(Self::Overlay),
            "icon" => Some(Self::Icon),
            "image" => Some(Self::Image),
            _ => None,
        }
    }

    pub(super) const fn is_leaf(self) -> bool {
        matches!(
            self,
            Self::Checkbox | Self::TextInput | Self::Icon | Self::Image
        )
    }
}

/// class 与 inline 声明解析后的值；未声明的属性不参与覆盖。
///
/// token 引用在场景构建时按当前主题解析成具体值：class 的 token 与 inline
/// [`Color::Token`] 都成为 [`Color::Literal`]，几何与排版值成为逻辑点、字重
/// 或倍数。绘制因此只看到主题解析后的字面值，不再有第二套颜色分派。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedStyle {
    pub(super) background: Option<Color>,
    pub(super) text_color: Option<Color>,
    pub(super) border_color: Option<Color>,
    /// 每边声明的边框宽度，顺序为上、右、下、左；`None` 表示沿用 intrinsic。
    pub(super) border_widths: [Option<f32>; 4],
    pub(super) border_style: BorderStyle,
    /// 外轮廓宽度（逻辑点）；0 表示不绘制。
    pub(super) outline_width: f32,
    /// 外轮廓颜色；`None` 表示使用调色板的 ring 颜色。
    pub(super) outline_color: Option<Color>,
    /// 外轮廓与边框盒之间的间隙（逻辑点）。
    pub(super) outline_offset: f32,
    /// 声明的外轮廓圆角（逻辑点）；`None` 表示跟随元素圆角外扩。
    pub(super) outline_radius: Option<f32>,
    /// 外轮廓圆角是否取环带较短边的一半；与 [`Self::outline_radius`] 互斥。
    pub(super) outline_radius_full: bool,
    pub(super) radius: f32,
    pub(super) radius_full: bool,
    /// CSS 百分比或 `calc()`/`min()`/`max()`/`clamp()` 圆角；非 `None` 时在绘制阶段按边框盒宽高求值。
    pub(super) radius_lp: Option<LengthPercentage>,
    pub(super) opacity: f32,
    pub(super) z_index: Option<i32>,
    pub(super) overflow_x: Overflow,
    pub(super) overflow_y: Overflow,
    pub(super) scrollbar_width: Option<f32>,
    pub(super) mirrored: bool,
    /// 图标描边宽度；单位是图标 24 单位设计坐标。
    pub(super) icon_stroke: f32,
    /// 图像适配方式；只影响图像绘制。
    pub(super) object_fit: ObjectFit,
    /// 图像水平放置；`start`/`end` 在布局时按环境方向解析。
    pub(super) image_align_x: ImageAlignX,
    /// 图像垂直放置。
    pub(super) image_align_y: ImageAlignY,
    /// 主题解析后的绘制阴影；`None` 表示不绘制。
    pub(super) shadow: Option<Shadow>,
    /// 绘制变换；只影响像素位置与 damage。
    pub(super) transform: PaintTransform,
    /// 声明并解析后的 paint 过渡；`None` 表示直接跳到目标值。
    pub(super) transition: Option<PaintTransition>,
    /// 声明的循环绘制动画；静止值表示不循环。
    pub(super) animation: LoopAnimation,
    /// 级联 `animation-duration` 覆盖的循环动画周期（毫秒）；`None` 沿用旧内建周期。
    pub(super) loop_period_ms: Option<u32>,
    /// 级联 `animation-timing-function` 覆盖的循环动画缓动；`None` 沿用旧内建曲线。
    pub(super) loop_easing: Option<TransitionEasing>,
    /// 元素是否声明为尺寸条件的查询容器。
    pub(super) container: Option<ContainerType>,
    /// CSS `visibility` 计算值；`Hidden` / `Collapse` 保留布局盒但跳过绘制、命中与 UIA。
    pub(super) visibility: VisibilityVal,
    /// CSS `isolation` 计算值（`Isolate` 创建层叠上下文并在存在混合后代时建组）。
    pub(super) isolation: IsolationVal,
    /// CSS `pointer-events` 继承计算值（`None` 使节点不参与指针命中，后代可覆写为 `Auto`）。
    pub(super) pointer_events: PointerEventsVal,
    /// CSS `user-select` / `-webkit-user-select` 继承计算值。
    pub(super) user_select: UserSelectVal,
    /// 是否显式声明了非 `none` 的 2D 变换（即使求值为恒等矩阵，仍创建层叠上下文与 `fixed` 包含块）。
    pub(super) has_declared_transform: bool,
    /// 是否显式声明了非 `none` 的 CSS `filter`（即使求值为恒等操作，仍创建层叠上下文与 `fixed` 包含块）。
    pub(super) has_declared_filter: bool,
    /// 是否显式声明了非 `none` 的 CSS `backdrop-filter`（即使求值为恒等操作，仍创建层叠上下文、Backdrop Root 与 `fixed` 包含块）。
    pub(super) has_declared_backdrop_filter: bool,
    /// 是否显式声明了至少一层非 `none` 的 CSS `mask-image`（创建层叠上下文与 Backdrop Root，但不建立 `fixed` 包含块）。
    pub(super) has_declared_mask: bool,
    /// CSS `mix-blend-mode` 计算值（非 `Normal` 时创建层叠上下文与 GPU 混合图层）。
    pub(super) mix_blend_mode: BlendModeVal,
    /// CSS `contain` 紧凑位集（驱动包含块、层叠上下文、BFC、绘制裁剪与尺寸隔离）。
    pub(super) contain: ContainFlags,
    /// CSS `will-change` 派生语义与增量合成提示位集。
    pub(super) will_change: WillChangeFlags,
    /// 元素生效的书写方向（默认继承环境方向，可由 CSS `direction` 逐元素覆盖）。
    pub(super) direction: Direction,
    pub(super) text: text::TextStyle,
}

/// 未声明 `stroke-*` 时图标使用的设计单位描边宽度。
const DEFAULT_ICON_STROKE: f32 = 2.0;

impl ResolvedStyle {
    /// 没有任何声明的起点：颜色与边框未设置，圆角为 0，不透明度为 1，
    /// 未声明同级绘制顺序，文本使用 16 点、400 字重、1.5 倍行高与方向
    /// 相关起始对齐。
    pub(crate) const fn initial() -> Self {
        Self {
            background: None,
            text_color: None,
            border_color: None,
            border_widths: [None; 4],
            border_style: BorderStyle::Solid,
            outline_width: 0.0,
            outline_color: None,
            outline_offset: 0.0,
            outline_radius: None,
            outline_radius_full: false,
            radius: 0.0,
            radius_full: false,
            radius_lp: None,
            opacity: 1.0,
            z_index: None,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            scrollbar_width: None,
            mirrored: false,
            icon_stroke: DEFAULT_ICON_STROKE,
            object_fit: ObjectFit::Contain,
            image_align_x: ImageAlignX::Center,
            image_align_y: ImageAlignY::Center,
            shadow: None,
            transform: PaintTransform::IDENTITY,
            transition: None,
            animation: LoopAnimation::None,
            loop_period_ms: None,
            loop_easing: None,
            container: None,
            visibility: VisibilityVal::Visible,
            isolation: IsolationVal::Auto,
            pointer_events: PointerEventsVal::Auto,
            user_select: UserSelectVal::Auto,
            has_declared_transform: false,
            has_declared_filter: false,
            has_declared_backdrop_filter: false,
            has_declared_mask: false,
            mix_blend_mode: BlendModeVal::Normal,
            contain: ContainFlags::NONE,
            will_change: WillChangeFlags::EMPTY,
            direction: Direction::Ltr,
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

    /// 四边都用同一声明设置的边框宽度（逻辑点）；`None` 表示沿用 intrinsic
    /// 默认或按边声明。
    pub const fn border_width(self) -> Option<f32> {
        let [top, right, bottom, left] = self.border_widths;
        match (top, right, bottom, left) {
            (Some(top), Some(right), Some(bottom), Some(left))
                if top == right && right == bottom && bottom == left =>
            {
                Some(top)
            }
            _ => None,
        }
    }

    /// 每边声明的边框宽度，顺序为上、右、下、左。
    pub(crate) const fn border_widths(self) -> [Option<f32>; 4] {
        self.border_widths
    }

    /// 边框绘制样式；`None` 不绘制任何边框。
    pub const fn border_style(self) -> BorderStyle {
        self.border_style
    }

    /// 外轮廓宽度（逻辑点）；0 表示不绘制。
    ///
    /// 外轮廓不参与布局，也不改变元素矩形、命中测试或辅助功能边界。
    pub const fn outline_width(self) -> f32 {
        self.outline_width
    }

    /// 外轮廓颜色；`None` 表示绘制使用调色板的 ring 颜色。
    pub const fn outline_color(self) -> Option<Color> {
        self.outline_color
    }

    /// 外轮廓与边框盒之间的间隙（逻辑点）。
    pub const fn outline_offset(self) -> f32 {
        self.outline_offset
    }

    /// 声明的外轮廓圆角半径（逻辑点）；`None` 表示跟随元素圆角外扩。
    pub const fn outline_radius(self) -> Option<f32> {
        self.outline_radius
    }

    /// 外轮廓圆角是否取环带较短边的一半；与 [`Self::outline_radius`] 互斥。
    pub const fn is_outline_radius_full(self) -> bool {
        self.outline_radius_full
    }

    /// 圆角半径（逻辑点）；只影响绘制，不裁剪子节点或命中区域。
    pub const fn radius(self) -> f32 {
        self.radius
    }

    /// 圆角是否取较短边的一半；与 [`Self::radius`] 互斥。
    pub const fn is_radius_full(self) -> bool {
        self.radius_full
    }

    /// 在给定逻辑边框盒宽高下求值有效的水平/垂直圆角半径 `(rx, ry)`（含 CSS 叠角缩减）。
    ///
    /// - 百分比与 `calc()` 圆角分别按盒宽、盒高解析水平与垂直半径（非正方形盒产生真实椭圆圆角）；
    /// - 胶囊圆角取较短边一半；
    /// - 按 CSS Backgrounds & Borders 3 规则对超界角半径做统一比例缩放。
    pub fn effective_radii(self, width: f32, height: f32) -> (f32, f32) {
        let width = width.max(0.0);
        let height = height.max(0.0);
        if width <= 0.0 || height <= 0.0 {
            return (0.0, 0.0);
        }
        let (rx, ry) = if let Some(lp) = self.radius_lp {
            (
                lp.resolve_px(width).max(0.0),
                lp.resolve_px(height).max(0.0),
            )
        } else if self.radius_full {
            let r = width.min(height) * 0.5;
            (r, r)
        } else {
            let r = self.radius.max(0.0);
            (r, r)
        };
        if rx <= 0.0 || ry <= 0.0 || !rx.is_finite() || !ry.is_finite() {
            return (0.0, 0.0);
        }
        let scale_x = width / (2.0 * rx);
        let scale_y = height / (2.0 * ry);
        let f = 1.0_f32.min(scale_x).min(scale_y);
        (rx * f, ry * f)
    }

    /// 元素自身绘制的不透明度（0–1）；不作用于子节点。
    pub const fn opacity(self) -> f32 {
        self.opacity
    }

    /// 主题解析后的绘制阴影；`None` 表示不绘制。
    pub const fn shadow(self) -> Option<Shadow> {
        self.shadow
    }

    /// 绘制变换；进入正交属性树并统一作用于绘制、damage、命中、caret、UIA 与焦点显露（ADR-0077）。
    pub const fn transform(self) -> PaintTransform {
        self.transform
    }

    /// 元素是否声明了非 `none` 的 2D 变换（用于层叠上下文与 `position: fixed` 包含块判定）。
    pub const fn has_declared_transform(self) -> bool {
        self.has_declared_transform
    }

    /// 元素是否声明了非 `none` 的 CSS `filter`（用于层叠上下文与 `position: fixed` 包含块判定）。
    pub const fn has_declared_filter(self) -> bool {
        self.has_declared_filter
    }

    /// 元素是否声明了非 `none` 的 CSS `backdrop-filter`（用于层叠上下文、Backdrop Root 与 `position: fixed` 包含块判定）。
    pub const fn has_declared_backdrop_filter(self) -> bool {
        self.has_declared_backdrop_filter
    }

    /// 元素是否声明了至少一层非 `none` 的 CSS `mask-image`（用于层叠上下文与 Backdrop Root 判定）。
    pub const fn has_declared_mask(self) -> bool {
        self.has_declared_mask
    }

    /// 元素是否建立 `position: fixed` / `position: absolute` 包含块（CSS Transforms 1 /
    /// Filter Effects 1 & 2 / Containment 2 / Will Change 1）。
    pub const fn establishes_fixed_cb(self) -> bool {
        self.has_declared_transform
            || self.has_declared_filter
            || self.has_declared_backdrop_filter
            || self.contain.establishes_containing_block()
            || self.will_change.establishes_fixed_cb()
    }

    /// 元素是否额外为 `position: absolute` 后代建立包含块（`establishes_fixed_cb` 或 `will-change: position`）。
    pub const fn establishes_abs_cb(self) -> bool {
        self.establishes_fixed_cb() || self.will_change.establishes_abs_cb()
    }

    /// CSS `contain` 计算位集。
    pub const fn contain(self) -> ContainFlags {
        self.contain
    }

    /// CSS `will-change` 派生语义与增量合成提示位集。
    pub const fn will_change(self) -> WillChangeFlags {
        self.will_change
    }

    /// 供布局缓存失效判定的包含块与尺寸隔离签名。
    pub(super) const fn layout_containment_key(self) -> (bool, bool, ContainFlags) {
        (
            self.establishes_fixed_cb(),
            self.establishes_abs_cb(),
            self.contain,
        )
    }

    /// CSS `mix-blend-mode` 计算值。
    pub const fn mix_blend_mode(self) -> BlendModeVal {
        self.mix_blend_mode
    }

    /// CSS `isolation` 计算值。
    pub const fn isolation(self) -> IsolationVal {
        self.isolation
    }

    /// CSS `pointer-events` 计算值。
    pub const fn pointer_events(self) -> PointerEventsVal {
        self.pointer_events
    }

    /// CSS `user-select` 计算值。
    pub const fn user_select(self) -> UserSelectVal {
        self.user_select
    }

    /// 声明并解析后的 paint 过渡；`None` 表示绘制属性变化直接跳到最终值。
    pub const fn transition(self) -> Option<PaintTransition> {
        self.transition
    }

    /// 声明的循环绘制动画；静止值表示不循环。
    ///
    /// 是否实际采样由场景环境决定：减少动态与高对比度下直接使用静止值。
    pub const fn animation(self) -> LoopAnimation {
        self.animation
    }

    /// 覆盖不透明度；overlay 进出场把整体透明度乘到每个元素上。
    pub(super) const fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// 声明的同级绘制顺序；`None` 表示未声明，参与同级 0 层。
    ///
    /// 值只在同一父级的兄弟之间比较；声明任何值的元素同时建立自己的
    /// 层叠上下文。负值先于零与正值绘制，但仍在父元素自身之后。
    pub const fn z_index(self) -> Option<i32> {
        self.z_index
    }

    /// 水平轴声明的溢出处理方式。
    pub const fn overflow_x(self) -> Overflow {
        self.overflow_x
    }

    /// 设置垂直轴溢出；多行编辑器在没有显式声明时用它打开内部滚动。
    pub(super) fn set_overflow_y(&mut self, overflow: Overflow) {
        self.overflow_y = overflow;
    }

    /// 垂直轴声明的溢出处理方式。
    pub const fn overflow_y(self) -> Overflow {
        self.overflow_y
    }

    /// 水平轴 CSS Overflow 3 配对规范化值（不含 `contain: paint` 裁剪覆写，供 CSSOM 回写使用）。
    pub const fn paired_overflow_x(self) -> Overflow {
        match (self.overflow_x, self.overflow_y) {
            (Overflow::Visible, Overflow::Hidden | Overflow::Scroll | Overflow::Auto) => {
                Overflow::Auto
            }
            (x, _) => x,
        }
    }

    /// 垂直轴 CSS Overflow 3 配对规范化值（与 [`Self::paired_overflow_x`] 对称）。
    pub const fn paired_overflow_y(self) -> Overflow {
        match (self.overflow_y, self.overflow_x) {
            (Overflow::Visible, Overflow::Hidden | Overflow::Scroll | Overflow::Auto) => {
                Overflow::Auto
            }
            (y, _) => y,
        }
    }

    /// 水平轴实际生效的溢出：先按 CSS Overflow 3 配对规范化，再叠加 `contain: paint`
    /// 对 `visible` 轴的等价 `clip` 裁剪（不创建滚动容器，也不改写 CSSOM `overflow` 计算值）。
    pub const fn effective_overflow_x(self) -> Overflow {
        match self.paired_overflow_x() {
            Overflow::Visible if self.contain.paint() => Overflow::Clip,
            other => other,
        }
    }

    /// 垂直轴实际生效的溢出（与 [`Self::effective_overflow_x`] 对称）。
    pub const fn effective_overflow_y(self) -> Overflow {
        match self.paired_overflow_y() {
            Overflow::Visible if self.contain.paint() => Overflow::Clip,
            other => other,
        }
    }

    /// 元素的 CSS `visibility` 计算值。
    pub const fn visibility(self) -> VisibilityVal {
        self.visibility
    }

    /// 元素自身是否按 CSS `visibility` 可见（仅 `Visible` 为真）。
    pub const fn is_css_visible(self) -> bool {
        matches!(self.visibility, VisibilityVal::Visible)
    }

    /// 元素生效的书写方向（默认继承场景环境，可由 CSS `direction` 覆盖）。
    pub const fn direction(self) -> Direction {
        self.direction
    }

    /// 元素解析后的驻留字体族回退链句柄。
    pub const fn font_family(self) -> FontFamilyId {
        self.text.font_family
    }

    /// 声明的覆盖式滚动条厚度（逻辑点）；`None` 表示使用默认厚度。
    pub const fn scrollbar_width(self) -> Option<f32> {
        self.scrollbar_width
    }

    /// 该元素声明的方向性图形是否在当前环境方向下镜像。
    ///
    /// 只有显式声明 `mirror-rtl` 的元素在 RTL 中为 `true`；普通图形不镜像。
    /// 图标叶节点据此选择镜像后的绘制几何。
    pub const fn mirrored(self) -> bool {
        self.mirrored
    }

    /// 图标描边宽度，单位是 24 单位设计坐标；默认 2。
    pub const fn icon_stroke(self) -> f32 {
        self.icon_stroke
    }

    /// 图像在内容盒内的适配方式；默认 `contain`。
    pub const fn object_fit(self) -> ObjectFit {
        self.object_fit
    }

    /// 图像水平放置；逻辑 `start`/`end` 在放置时按环境方向取物理边。
    pub const fn image_align_x(self) -> ImageAlignX {
        self.image_align_x
    }

    /// 图像垂直放置。
    pub const fn image_align_y(self) -> ImageAlignY {
        self.image_align_y
    }

    /// 元素声明为尺寸条件查询容器时的轴；`None` 表示不是容器。
    ///
    /// 后代条件查询最近的合格祖先：宽度条件接受两种容器，高度条件只接受
    /// [`ContainerType::Size`]。容器尺寸取内容盒。
    pub const fn container(self) -> Option<ContainerType> {
        self.container
    }

    /// 文本字号（逻辑点）。
    pub const fn font_size(self) -> f32 {
        self.text.size
    }

    /// 文本字重。
    pub const fn font_weight(self) -> u16 {
        self.text.weight
    }

    /// 行高相对字号的倍数。
    pub const fn line_height(self) -> f32 {
        self.text.line_height
    }

    /// 文本行在文本盒内的水平对齐，已按环境方向解析为物理边。
    ///
    /// 声明 `text-start`/`text-end` 的元素在 LTR 中报告 `Left`/`Right`，在 RTL
    /// 中报告 `Right`/`Left`；显式 `text-left`/`text-right` 不随方向改变；
    /// `text-align: justify` 在该兼容视图下报告 `Start`（完整值见 [`Self::text_align_val`]）。
    pub const fn text_align(self) -> TextAlign {
        match self.text.align {
            TextAlignVal::Start | TextAlignVal::Justify => TextAlign::Start,
            TextAlignVal::End => TextAlign::End,
            TextAlignVal::Left => TextAlign::Left,
            TextAlignVal::Right => TextAlign::Right,
            TextAlignVal::Center => TextAlign::Center,
        }
    }

    /// 完整级联文本对齐值（含 `Justify`；逻辑边已按方向解析为物理边）。
    pub const fn text_align_val(self) -> TextAlignVal {
        self.text.align
    }

    /// 文本装饰线。
    pub const fn text_decoration(self) -> TextDecoration {
        self.text.decoration
    }

    /// 解析后的字距（逻辑点）；已按文本缩放后的字号换算。
    pub fn letter_spacing(self) -> f32 {
        self.text.letter_spacing.resolve(self.text.size)
    }

    /// 单行溢出的收尾方式（自定义截断串在该兼容视图下报告 `Ellipsis`，完整值见 [`Self::text_overflow_val`]）。
    pub const fn text_overflow(self) -> TextOverflow {
        match self.text.text_overflow {
            TextOverflowVal::Clip => TextOverflow::Clip,
            TextOverflowVal::Ellipsis | TextOverflowVal::Custom(_) => TextOverflow::Ellipsis,
        }
    }

    /// 完整级联文本溢出策略（含自定义截断串）。
    pub const fn text_overflow_val(self) -> TextOverflowVal {
        self.text.text_overflow
    }

    /// 排版断行策略（`auto` / `balance` / `pretty` / `stable`）。
    pub const fn text_wrap_style(self) -> TextWrapStyleVal {
        self.text.text_wrap_style
    }

    /// 空白折叠策略。
    pub const fn white_space_collapse(self) -> WhiteSpaceCollapseVal {
        self.text.white_space_collapse
    }

    /// 文本大小写与全角/假名变换策略。
    pub const fn text_transform(self) -> TextTransformVal {
        self.text.text_transform
    }

    /// 连字符断词策略。
    pub const fn hyphens(self) -> HyphensVal {
        self.text.hyphens
    }

    /// 小型大写/标题大写字体变体。
    pub const fn font_variant_caps(self) -> FontVariantCapsVal {
        self.text.font_variant_caps
    }

    /// OpenType 特性设置（`font-feature-settings`）。
    pub const fn font_features(self) -> FontFeatureSettingsId {
        self.text.font_features
    }

    /// 可变字体轴设置（`font-variation-settings`）。
    pub const fn font_variations(self) -> FontVariationSettingsId {
        self.text.font_variations
    }

    /// `-webkit-font-smoothing` 渲染微调/抗锯齿提示。
    pub const fn font_smoothing(self) -> FontSmoothingVal {
        self.text.font_smoothing
    }

    /// 声明的最大行数；`None` 表示没有行数限制。
    pub const fn line_clamp(self) -> Option<u16> {
        self.text.line_clamp
    }

    /// 软换行开关。
    pub const fn text_wrap(self) -> TextWrapMode {
        self.text.text_wrap
    }

    /// 单词内部断行规则。
    pub const fn word_break(self) -> WordBreak {
        self.text.word_break
    }

    /// 长词的紧急断行策略。
    pub const fn overflow_wrap(self) -> OverflowWrap {
        self.text.overflow_wrap
    }

    /// 场景构建使用的文本整形样式；不属于公共绘制值。
    pub(super) const fn text_style(self) -> text::TextStyle {
        self.text
    }
}

/// 尺寸条件解析时的环境尺寸。
///
/// 视口尺寸在每次构建时已知；container 尺寸来自最近合格祖先的内容盒，
/// 第一次布局时还没有测量值，因此是 `None`，所有 container 条件都不成立。
/// 这些值是解析输入，不进入快照、Node ID 或业务状态。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct SizeContext {
    pub(super) viewport_width: f32,
    pub(super) viewport_height: f32,
    /// 最近 inline-size 容器的内容宽度。
    pub(super) container_width: Option<f32>,
    /// 最近 size 容器的内容高度。
    pub(super) container_height: Option<f32>,
}

impl SizeContext {
    /// 只有视口尺寸、没有容器测量的上下文；第一次布局使用它。
    pub(super) const fn viewport(width: f32, height: f32) -> Self {
        Self {
            viewport_width: width,
            viewport_height: height,
            container_width: None,
            container_height: None,
        }
    }
}
