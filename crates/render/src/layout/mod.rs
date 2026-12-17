//! Taffy 布局计算：intrinsic 默认样式、文本 leaf 测量与几何约束。
//!
//! 场景构建把快照元素映射成 Taffy 树；本模块只放与布局引擎交互的默认样式、
//! 约束与测量，不持有快照、文本缓存或场景状态。

pub(crate) mod calc_tree;
pub(crate) mod geometry;

use self::calc_tree::CalcArena;

use taffy::prelude::{
    AlignItems, Display, FlexDirection, JustifyContent, Style, auto, length, zero,
};
use taffy::style::Direction as TaffyDirection;
use taffy::{
    Baselines, LayoutInput, LayoutOutput, Rect as TaffyRect, ResolveOrZero, Size as TaffySize,
    compute_leaf_layout,
};
use zenui_style::Direction;

use crate::SceneError;
use crate::text::{TextContext, TextShaper};

use self::geometry::{Point, Rect, Viewport};

/// 供 Taffy leaf 测量使用；返回边框盒尺寸与首行 baseline。
pub(crate) fn measure_leaf(
    shaper: &mut TextShaper,
    inputs: LayoutInput,
    context: Option<&mut TextContext>,
    style: &Style,
    calcs: &CalcArena,
) -> LayoutOutput {
    let resolve_calc = |val: *const (), basis: f32| calcs.resolve(val, basis);
    let Some(context) = context else {
        return compute_leaf_layout(inputs, style, resolve_calc, |_, _| TaffySize::ZERO);
    };
    let padding = style
        .padding
        .resolve_or_zero(inputs.parent_size.width, resolve_calc);
    let border = style
        .border
        .resolve_or_zero(inputs.parent_size.width, resolve_calc);
    // Taffy 的 known dimension 是 border box；文本按 content box 断行，
    // 否则带 padding 的文本（如 text-input）会按更宽的盒子测量，
    // 却在更窄的内容盒里绘制，行数和高度都对不上。
    let inset =
        |size: Option<f32>, start: f32, end: f32| size.map(|size| (size - start - end).max(0.0));
    let known = TaffySize {
        width: inset(
            inputs.known_dimensions.width,
            padding.left + border.left,
            padding.right + border.right,
        ),
        height: inset(
            inputs.known_dimensions.height,
            padding.top + border.top,
            padding.bottom + border.bottom,
        ),
    };
    let (size, baseline) =
        shaper.measure(&context.text, known, inputs.available_space, context.style);
    let mut output = compute_leaf_layout(inputs, style, resolve_calc, |_, _| size);
    output.baselines = Baselines::from_first(Some(baseline + padding.top + border.top));
    output
}

/// 边框盒内的内容原点与可用宽度。
pub(crate) fn content_box(rect: Rect, layout: &taffy::Layout) -> (Point, f32) {
    let origin = Point::new(
        rect.x + layout.border.left + layout.padding.left,
        rect.y + layout.border.top + layout.padding.top,
    );
    let width = (rect.width
        - layout.border.left
        - layout.border.right
        - layout.padding.left
        - layout.padding.right)
        .max(0.0);
    (origin, width)
}

/// 边框盒内的完整内容矩形；图标按它等比放置，内边距与边框不参与字形。
pub(crate) fn content_box_rect(rect: Rect, layout: &taffy::Layout) -> Rect {
    let (origin, width) = content_box(rect, layout);
    let height = (rect.height
        - layout.border.top
        - layout.border.bottom
        - layout.padding.top
        - layout.padding.bottom)
        .max(0.0);
    Rect::new(origin.x, origin.y, width, height)
}

/// 顶层元素占满交叉轴：合成根是纵向 flex，顶层元素需要 `flex-grow`。
pub(crate) fn with_grow(mut style: Style, top_level: bool) -> Style {
    if top_level {
        style.flex_grow = 1.0;
    }
    style
}

/// 合成根的样式：viewport 宽度、至少 viewport 高度、纵向排列。
///
/// 合成根不是快照元素，但仍携带环境方向；顶层元素相对它的交叉轴对齐与
/// 绝对定位都使用同一份方向。
pub(crate) fn root_style(viewport: Viewport, direction: Direction) -> Style {
    Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Column,
        direction: match direction {
            Direction::Ltr => TaffyDirection::Ltr,
            Direction::Rtl => TaffyDirection::Rtl,
        },
        align_items: AlignItems::STRETCH,
        justify_content: JustifyContent::FLEX_START,
        gap: TaffySize {
            width: zero(),
            height: length(8.0),
        },
        size: TaffySize {
            width: length(viewport.width()),
            height: auto(),
        },
        min_size: TaffySize {
            width: auto(),
            height: length(viewport.height()),
        },
        ..Style::default()
    }
}

/// `view` / `form` 容器的默认样式；`row` 与 `main` 由 intrinsic 与 role 派生。
pub(crate) fn container_style(row: bool, main: bool) -> Style {
    let gap = if row || main { 8.0 } else { 4.0 };
    Style {
        display: Display::Flex,
        flex_direction: if row {
            FlexDirection::Row
        } else {
            FlexDirection::Column
        },
        align_items: if row {
            AlignItems::CENTER
        } else {
            AlignItems::STRETCH
        },
        justify_content: JustifyContent::FLEX_START,
        padding: if main {
            TaffyRect::length(16.0)
        } else {
            TaffyRect::length(0.0)
        },
        gap: TaffySize {
            width: if row { length(gap) } else { zero() },
            height: if row { zero() } else { length(gap) },
        },
        ..Style::default()
    }
}

/// `overlay` 容器的默认样式：纵向排布、子节点拉伸，尺寸由内容决定。
///
/// overlay 根不在页面 Taffy 子树中；它按 `MaxContent` 独立测量，因此这里的
/// 默认样式只描述内容排布，不参与页面流。
pub(crate) fn overlay_style() -> Style {
    Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::STRETCH,
        justify_content: JustifyContent::FLEX_START,
        gap: TaffySize {
            width: zero(),
            height: length(4.0),
        },
        ..Style::default()
    }
}

/// `text` 容器的默认样式。
pub(crate) fn text_container_style() -> Style {
    Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::STRETCH,
        ..Style::default()
    }
}

/// 裸文本 leaf 的默认样式。
pub(crate) fn text_leaf_style() -> Style {
    Style {
        flex_shrink: 1.0,
        ..Style::default()
    }
}

/// `button` 的默认样式。
pub(crate) fn button_style() -> Style {
    Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::CENTER,
        justify_content: JustifyContent::CENTER,
        padding: TaffyRect {
            left: length(12.0),
            right: length(12.0),
            top: length(4.0),
            bottom: length(4.0),
        },
        border: TaffyRect::length(1.0),
        min_size: TaffySize {
            width: auto(),
            height: length(24.0),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `checkbox` 的默认样式。
pub(crate) fn checkbox_style() -> Style {
    Style {
        size: TaffySize {
            width: length(16.0),
            height: length(16.0),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `icon` 的默认样式：16×16 叶子，不参与 flex 收缩。
///
/// `w-*`、`h-*` 与 `style:width`/`style:height` 可以在声明合并时覆盖尺寸；
/// 内边距与边框把字形限制在内容盒内。
pub(crate) fn icon_style() -> Style {
    Style {
        size: TaffySize {
            width: length(16.0),
            height: length(16.0),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `image` 的默认样式：按内容固有像素尺寸（一个图像像素一个逻辑点）布局。
///
/// 没有可解析内容时调用方传入 64×64 的占位尺寸；`w-*`、`h-*`、`style:width`
/// 与 `style:height` 可以在声明合并时覆盖任一轴。不适配的图像不随 flex
/// 收缩：内容盒由声明决定，fit 只改变绘制。
pub(crate) fn image_style(width: f32, height: f32) -> Style {
    Style {
        size: TaffySize {
            width: length(width),
            height: length(height),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `text-input` 的默认样式。
pub(crate) fn input_style() -> Style {
    Style {
        min_size: TaffySize {
            width: length(80.0),
            height: length(24.0),
        },
        padding: TaffyRect {
            left: length(6.0),
            right: length(6.0),
            top: length(4.0),
            bottom: length(4.0),
        },
        border: TaffyRect::length(1.0),
        flex_grow: 1.0,
        flex_basis: auto(),
        ..Style::default()
    }
}

/// Taffy 错误到场景错误的统一映射。
pub(crate) fn layout_error(error: taffy::TaffyError) -> SceneError {
    SceneError::Layout {
        message: error.to_string(),
    }
}
