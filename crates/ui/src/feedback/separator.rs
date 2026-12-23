//! `Separator`：水平或垂直的分隔线。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::Read;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, Length, token::ColorToken};
use zenui_view::{PlanNode, semantic_role, semantic_text, style_css};

/// 分隔线的方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SeparatorOrientation {
    /// 水平线，占满包含块宽度，默认。
    #[default]
    Horizontal,
    /// 垂直线，拉伸到行高。
    Vertical,
}

impl SeparatorOrientation {
    const fn semantic_name(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// `Separator` 的方向与装饰模式。
///
/// 默认是语义分隔线：发布 `separator` 角色与方向，进入辅助功能树。装饰模式
/// 只画线，不发布节点；它使用布局占位角色，让辅助功能树整体跳过。
#[derive(Clone, Debug, Default)]
pub struct SeparatorOptions {
    orientation: SeparatorOrientation,
    decorative: bool,
}

impl SeparatorOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置方向。
    #[must_use]
    pub fn orientation(mut self, orientation: SeparatorOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 装饰模式：不发布 `separator` 角色，辅助功能树跳过。
    #[must_use]
    pub fn decorative(mut self) -> Self {
        self.decorative = true;
        self
    }
}

/// 分隔视觉或语义区域的一条线。
///
/// 线本身只有 1 逻辑点厚：水平线占满宽度，垂直线在 flex 行中拉伸到交叉轴
/// 高度。没有外边距或内边距，因此不会挤动相邻内容。颜色引用主题的边框
/// token，随 light/dark 与高对比度解析。
///
/// 语义模式发布 `separator` 角色与 `orientation`，UIA 映射为 Separator 控制
/// 类型并带方向；装饰模式发布布局占位角色，不进入辅助功能树。
#[component(root = ::zenui_runtime)]
pub fn Separator(options: SeparatorOptions) -> MountResult<MountPlan> {
    let attrs = if options.decorative {
        vec![semantic_role(Role::Spacer)]
    } else {
        vec![
            semantic_role(Role::Separator),
            semantic_text(
                AttrKey::Orientation,
                Read::Static(options.orientation.semantic_name().to_owned()),
            ),
        ]
    };
    let styles = match options.orientation {
        SeparatorOrientation::Horizontal => crate::ui_recipe!("w-full"),
        SeparatorOrientation::Vertical => crate::ui_recipe!("self-stretch"),
    };
    let inline = match options.orientation {
        SeparatorOrientation::Horizontal => vec![
            style_css("height", Length::px(1.0)),
            style_css("background-color", Color::Token(ColorToken::Border)),
        ],
        SeparatorOrientation::Vertical => vec![
            style_css("width", Length::px(1.0)),
            style_css("background-color", Color::Token(ColorToken::Border)),
        ],
    };
    let element = crate::ui_element("view", attrs, styles, inline, Vec::<PlanNode>::new());
    Ok(MountPlan::new(vec![element]))
}
