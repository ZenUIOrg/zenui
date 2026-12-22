//! Taffy 布局计算：intrinsic 默认样式、文本 leaf 测量与几何约束。
//!
//! 场景构建把快照元素映射成 Taffy 树；本模块只放与布局引擎交互的默认样式、
//! 约束与测量，不持有快照、文本缓存或场景状态。

pub(crate) mod calc_tree;
pub(crate) mod geometry;

use self::calc_tree::CalcArena;

use taffy::prelude::{
    AlignItems, BoxSizing, Display, FlexDirection, JustifyContent, Style, auto, length, percent,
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
    // Taffy 的 known dimension 是 border box，而回调接收的 `available_space` 已由
    // `compute_leaf_layout` 按 `box-sizing`（`border-box` / `content-box`）与
    // `min`/`max` 夹取后扣除 padding + border，直接代表文本内容盒可用宽度。
    let inset =
        |size: Option<f32>, start: f32, end: f32| size.map(|size| (size - start - end).max(0.0));
    let mut measured_baseline = None;
    let mut output = compute_leaf_layout(inputs, style, resolve_calc, |known_dims, avail_space| {
        let known = TaffySize {
            width: inset(
                known_dims.width,
                padding.left + border.left,
                padding.right + border.right,
            ),
            height: inset(
                known_dims.height,
                padding.top + border.top,
                padding.bottom + border.bottom,
            ),
        };
        let (size, baseline) = shaper.measure(&context.text, known, avail_space, context.style);
        measured_baseline = Some(baseline);
        size
    });
    if let Some(baseline) = measured_baseline {
        output.baselines = Baselines::from_first(Some(baseline + padding.top + border.top));
    }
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

/// 合成根的样式（ADR-0075）：视口宽度、至少视口高度、标准块级容器（无隐式 flex 或 8pt 间距）。
///
/// 合成根不是快照元素，但仍携带环境方向；顶层元素相对它的行内方向与
/// 绝对定位都使用同一份方向。
pub(crate) fn root_style(viewport: Viewport, direction: Direction) -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        direction: match direction {
            Direction::Ltr => TaffyDirection::Ltr,
            Direction::Rtl => TaffyDirection::Rtl,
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

/// `view` / `form` 容器的默认样式（ADR-0075）：标准 `display: block`、`box-sizing: border-box`，零外边距/内边距/间距。
pub(crate) fn container_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        ..Style::default()
    }
}

/// `overlay` 容器的默认样式（ADR-0075）：标准 `display: block`、`box-sizing: border-box`，尺寸由内容决定。
///
/// overlay 根不在页面 Taffy 子树中；它按 `MaxContent` 独立测量，因此这里的
/// 默认样式只描述内容排布，不参与页面流。
pub(crate) fn overlay_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        ..Style::default()
    }
}

/// `text` 容器的默认样式（ADR-0075）：标准 `display: block`、`box-sizing: border-box`。
pub(crate) fn text_container_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        ..Style::default()
    }
}

/// 裸文本 leaf 的默认样式。
pub(crate) fn text_leaf_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        flex_shrink: 1.0,
        ..Style::default()
    }
}

/// `button` 的默认样式（ADR-0075 `Origin::Components` 固有基底）。
pub(crate) fn button_style() -> Style {
    Style {
        display: Display::Flex,
        box_sizing: BoxSizing::BorderBox,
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

/// `checkbox` 的默认样式（ADR-0075 `Origin::Components` 固有基底）。
pub(crate) fn checkbox_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        size: TaffySize {
            width: length(16.0),
            height: length(16.0),
        },
        border: TaffyRect::length(1.0),
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `icon` 的默认样式（ADR-0075 `Origin::Components` 固有基底）：16×16 叶子，不参与 flex 收缩。
///
/// `w-*`、`h-*` 与 `style:width`/`style:height` 可以在声明合并时覆盖尺寸；
/// 内边距与边框把字形限制在内容盒内。
pub(crate) fn icon_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        size: TaffySize {
            width: length(16.0),
            height: length(16.0),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `image` 的默认样式（ADR-0075 preflight：`display: block; max-width: 100%`）：按内容固有像素尺寸布局。
///
/// 标记为替换元素（`item_is_replaced: true`），使块级、网格与绝对定位在默认 `normal` 对齐下
/// 不对 `width: auto` 做拉伸填充（保障 `contain: size | inline-size` 抑制自然轴尺寸后归零而非撑满容器）。
/// 没有可解析内容时调用方传入 64×64 的占位尺寸；`w-*`、`h-*`、`style:width`
/// 与 `style:height` 可以在声明合并时覆盖任一轴。不适配的图像不随 flex
/// 收缩：内容盒由声明决定，fit 只改变绘制。
pub(crate) fn image_style(width: f32, height: f32) -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
        item_is_replaced: true,
        size: TaffySize {
            width: length(width),
            height: length(height),
        },
        max_size: TaffySize {
            width: percent(1.0),
            height: auto(),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// `text-input` 的默认样式（ADR-0075 `Origin::Components` 固有基底）。
pub(crate) fn input_style() -> Style {
    Style {
        display: Display::Block,
        box_sizing: BoxSizing::BorderBox,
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
