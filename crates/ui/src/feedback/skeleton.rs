//! `Skeleton`：加载占位块。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_style::Length;
use zenui_style::vocabulary::Role;
use zenui_view::{semantic_role, style_css};

/// 占位块的形状。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SkeletonShape {
    /// 单行文本行块：全宽、16 逻辑点高、小圆角，默认。
    #[default]
    Text,
    /// 矩形块：全宽、24 逻辑点高、中圆角。
    Rectangle,
    /// 圆形块：32×32 逻辑点。
    Circle,
}

/// `Skeleton` 的形状、显式尺寸与动画开关。
#[derive(Clone, Debug)]
pub struct SkeletonOptions {
    shape: SkeletonShape,
    width: Option<Length>,
    height: Option<Length>,
    animated: bool,
}

impl Default for SkeletonOptions {
    fn default() -> Self {
        Self {
            shape: SkeletonShape::Text,
            width: None,
            height: None,
            animated: true,
        }
    }
}

impl SkeletonOptions {
    /// 默认选项：文本行形状，随脉冲呼吸。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置形状。
    #[must_use]
    pub fn shape(mut self, shape: SkeletonShape) -> Self {
        self.shape = shape;
        self
    }

    /// 覆盖宽度；接受逻辑点、em 与百分比。
    #[must_use]
    pub fn width(mut self, width: Length) -> Self {
        self.width = Some(width);
        self
    }

    /// 覆盖高度。
    #[must_use]
    pub fn height(mut self, height: Length) -> Self {
        self.height = Some(height);
        self
    }

    /// 关闭脉冲动画，只保留静止占位。
    #[must_use]
    pub fn static_placeholder(mut self) -> Self {
        self.animated = false;
        self
    }
}

/// 加载中的占位块。
///
/// 占位块没有名称、动作或焦点：它使用布局占位角色，辅助功能树整体跳过，
/// 因此不会被读屏播报为内容。默认形状是文本行的全宽块；`width`/`height`
/// 用类型化长度覆盖默认尺寸，百分比相对包含块解析。
///
/// 动画是 `animate-pulse`：不透明度由 renderer 的注入时钟采样，组件不写
/// Signal；系统减少动态（`reduced_motion`）下场景直接呈现静止块（与高对比度正交）。没有内容真正加载
/// 完成时，由应用用真实内容替换占位块。
#[component(root = ::zenui_runtime)]
pub fn Skeleton(options: SkeletonOptions) -> MountResult<MountPlan> {
    let attrs = vec![semantic_role(Role::Spacer)];
    let mut inline = Vec::new();
    if let Some(width) = options.width {
        inline.push(style_css("width", width));
    }
    if let Some(height) = options.height {
        inline.push(style_css("height", height));
    }
    let element = crate::ui_element(
        "view",
        attrs,
        skeleton_styles(options.shape, options.animated),
        inline,
        Vec::new(),
    );
    Ok(MountPlan::new(vec![element]))
}

fn skeleton_styles(
    shape: SkeletonShape,
    animated: bool,
) -> [&'static zenui_style::cascade::Sheet; 2] {
    let specific = match (shape, animated) {
        (SkeletonShape::Text, false) => crate::ui_recipe!("w-full h-4 rounded-sm animate-none"),
        (SkeletonShape::Text, true) => crate::ui_recipe!("w-full h-4 rounded-sm animate-pulse"),
        (SkeletonShape::Rectangle, false) => {
            crate::ui_recipe!("w-full h-6 rounded-md animate-none")
        }
        (SkeletonShape::Rectangle, true) => {
            crate::ui_recipe!("w-full h-6 rounded-md animate-pulse")
        }
        (SkeletonShape::Circle, false) => crate::ui_recipe!("w-8 h-8 rounded-full animate-none"),
        (SkeletonShape::Circle, true) => crate::ui_recipe!("w-8 h-8 rounded-full animate-pulse"),
    };
    [specific, crate::ui_recipe!("bg-muted")]
}
