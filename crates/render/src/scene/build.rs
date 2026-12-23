//! 从 presentation snapshot 构建 Taffy 树：元素分类、属性校验与样式输入。
//!
//! 全量构建与保留构建共用 [`element_layout`]：它把快照元素解析成 Taffy
//! `Style`、绘制用的 [`ResolvedStyle`] 与文本输入的显示文本。保留构建按
//! `PresentationKey` 复用节点，因此这里同时记录每个 Taffy 节点的布局输入，
//! 供 delta 应用时比较。

use std::collections::HashMap;
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use taffy::ResolveOrZero;
use taffy::Size as TaffySize;
use taffy::prelude::{AvailableSpace, Style, length};
use zenui_presentation::{
    Appearance, NodeId, PresentationKey, PresentationSnapshot, SnapshotAttr, SnapshotElement,
    SnapshotNode, SnapshotOrientation, SnapshotState,
};
use zenui_style::Cursor;
use zenui_style::cascade::{
    ComputedStyle, Environment, MatchDepRecorder, StandardProperty, ThemeVars, WrittenProperties,
};
use zenui_style::vocabulary::{DataKey, Role};

use crate::SceneError;
use crate::icon::IconShape;
use crate::image::ResolvedImage;
use crate::layout::calc_tree::{CalcArena, CalcTaffyTree};
use crate::layout::geometry::{Point, Viewport};
use crate::layout::{
    button_style, checkbox_style, container_style, icon_style, image_style, input_style,
    layout_error, measure_leaf, overlay_style, root_style, text_container_style, text_leaf_style,
};
use crate::text::{TextContext, TextShaper};

use super::cascade_bridge::apply_cascade_overlay;
use super::cascade_bridge_conv::apply_effective_contain_and_overflow;
use super::cascade_tree::{RetainedCascadeTree, build_cascade_environment_with_theme_vars};
use super::display_text;
use super::interaction::{InteractionPaths, SceneEnv, hovered_path_contains, press_path_contains};
use super::motion::{CascadeTransform, PaintMatrix, SlideSide};
use super::pseudo::{
    PseudoNodeEntry, PseudoSlot, ResolvedPseudoBox, create_pseudo_taffy_node,
    effective_input_text_style, merge_pseudo_paint_visuals, resolve_pseudo_elements,
};
use super::retained::NodeMeta;
use super::style::{ElementState, Intrinsic, ResolvedStyle, SizeContext, resolve_style};
use super::style_interp::physical_text_align;

/// 快照发布的数据属性。class 与 style:* 不在其中：场景 seam 不理解它们，
/// 因此显式报错而不是静默丢弃。角色、名称、状态、方向、层级、值范围与关系
/// 不进入属性列表，场景从 `SnapshotSemantics` 读取。
const SUPPORTED_ATTRS: &[&str] = &[
    "value",
    "checked",
    "disabled",
    "id",
    "type",
    "name",
    "alt",
    "handle",
    "multiline",
    "rows",
    "placeholder",
    "password",
    "max-length",
    "tab-index",
    "access-key",
    "slide-from",
    "hit-transparent",
];

/// 只有 `overlay` intrinsic 接受的数据属性；放置键落在快照属性列表里。
pub(super) const OVERLAY_ATTRS: &[&str] = &[
    "open",
    "side",
    "align",
    "offset",
    "align-offset",
    "collision",
    "collision-padding",
    "arrow-padding",
    "anchor-x",
    "anchor-y",
    "frame",
    "anchor-facts",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Element(NodeId),
    Pseudo(NodeId, PseudoSlot),
    Text,
}

/// 一个元素解析后的布局与绘制输入。
pub(super) struct ElementLayout {
    pub(super) intrinsic: Intrinsic,
    pub(super) style: Style,
    pub(super) pre_gutter_box: Option<super::scroll_snap::PreGutterBox>,
    pub(super) resolved: ResolvedStyle,
    /// `text-input` 的显示文本与最终整形样式（含 `::placeholder` 覆写）；其他 intrinsic 为 `None`。
    pub(super) display_text: Option<TextContext>,
    /// `icon` 已解析的字形；其他 intrinsic 或解析失败前为 `None`。
    pub(super) icon: Option<IconShape>,
    /// `image` 已解析的内容；其他 intrinsic 或解析失败前为 `None`。
    pub(super) image: Option<ResolvedImage>,
    /// 元素自身声明的光标或角色/固有默认；`None` 表示沿用祖先解析值。
    pub(super) cursor: Option<Cursor>,
    /// 元素是否是禁用时显示 `not-allowed` 的交互控件。
    pub(super) cursor_control: bool,
    /// `slide-from` 的解析结果；没有声明时为 `None`。
    pub(super) slide: Option<SlideSide>,
    /// `hit-transparent`：元素矩形不参与指针命中，子元素仍然命中。
    pub(super) hit_transparent: bool,
    /// 若本快照激活了新级联引擎，保存该元素的 `(主样式, 后代样式, 是否读取父级非继承属性)` 以供保留缓存。
    pub(super) cascade_computed: Option<(Arc<ComputedStyle>, Arc<ComputedStyle>, bool)>,
    /// 保留声明顺序与百分比基数的级联 2D 变换（无级联变换时为 `None`）。
    pub(super) cascade_transform: Option<CascadeTransform>,
    /// 稀疏 S03 扩展绘制属性块（无 S03 扩展绘制时为 `None`）。
    pub(super) paint_visuals: Option<Arc<super::PaintVisuals>>,
    /// 元素的 CSS `order`（仅 Flex/Grid 容器用于布局与绘制排序）。
    pub(super) order: i32,
    /// 已解析的 `::before` 合成盒（未生成时为 `None`）。
    pub(super) pseudo_before: Option<ResolvedPseudoBox>,
    /// 已解析的 `::after` 合成盒（未生成时为 `None`）。
    pub(super) pseudo_after: Option<ResolvedPseudoBox>,
    /// 显式声明的标准物理属性掩码（供 S06 父级继承动画传播保护）。
    pub(super) written_explicit: WrittenProperties,
    /// `image` 固有宽高比（供 S06 预布局动效重投影复用）。
    pub(super) intrinsic_aspect_ratio: Option<f32>,
    /// 逻辑化物理对齐前的原始 `TextAlignVal`（供 S06 预布局动效重投影复用）。
    pub(super) owner_logical_align: zenui_style::cascade::TextAlignVal,
}

/// 解析一个元素。
///
/// 这是全量构建与增量重解析的唯一入口：两处必须看到同一组布局输入，
/// 否则保留树与全量构建会在样式边界上分叉。
#[allow(clippy::too_many_arguments)]
pub(super) fn element_layout(
    snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    paths: &InteractionPaths,
    element: &SnapshotElement,
    size: SizeContext,
    cascade: &RetainedCascadeTree,
    cascade_env: &Environment,
    parent_computed: Option<&ComputedStyle>,
    calcs: &mut CalcArena,
    mut dep_recorder: Option<&mut MatchDepRecorder>,
) -> Result<ElementLayout, SceneError> {
    let intrinsic =
        Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
            node: element.id(),
            tag: element.tag(),
        })?;
    for attr in element.attrs() {
        if SUPPORTED_ATTRS.contains(&attr.name()) {
            continue;
        }
        if intrinsic == Intrinsic::Overlay && OVERLAY_ATTRS.contains(&attr.name()) {
            continue;
        }
        // `data-*` 属性支持开放命名空间（含旧封闭 `DataKey` 与新 `data:*` 开放属性），
        // 供级联选择器 `[data-*]` 与 Tailwind `data-[...]:` 变体直接匹配。
        if DataKey::from_name(attr.name()).is_ok()
            || (attr.name().starts_with("data-") && attr.name().len() > 5)
        {
            continue;
        }
        return Err(SceneError::UnsupportedAttribute {
            node: element.id(),
            name: attr.name(),
        });
    }
    if intrinsic.is_leaf() && element.child_count() != 0 {
        return Err(SceneError::UnsupportedContent {
            node: element.id(),
            reason: "a leaf intrinsic cannot have children",
        });
    }

    let role = element.semantics().role();
    // 图像内容必须先解析再决定默认尺寸：命名资产按固有像素尺寸布局，
    // 占位使用 64×64 的逻辑点盒子。两者都可以被宽高声明覆盖。
    let image = (intrinsic == Intrinsic::Image)
        .then(|| resolve_image(element, env))
        .transpose()?;
    let (image_width, image_height) = image
        .as_ref()
        .and_then(ResolvedImage::size)
        .map_or((64.0, 64.0), |(width, height)| {
            (width as f32, height as f32)
        });
    let base = match intrinsic {
        Intrinsic::TextInput => input_style(),
        Intrinsic::Checkbox => checkbox_style(),
        Intrinsic::Icon => icon_style(),
        Intrinsic::Image => image_style(image_width, image_height),
        Intrinsic::Button => button_style(),
        Intrinsic::Text => text_container_style(),
        Intrinsic::View | Intrinsic::Form => container_style(),
        Intrinsic::Overlay => overlay_style(),
    };
    // 条件读取类型化三态语义，不重新解析属性字符串；手工快照没有类型化
    // 状态时按缺省处理。
    let semantics = element.semantics();
    let state_flag = |state| semantics.state(state) == Some(true);
    let placeholder = intrinsic == Intrinsic::TextInput
        && element.text_value().is_none_or(|value| value.is_empty());
    let state = ElementState {
        dark: snapshot.appearance() == Appearance::Dark,
        hovered: hovered_path_contains(env, paths, element.id()),
        focus: snapshot.focus() == Some(element.id()),
        focus_visible: env.focus_visible() && snapshot.focus() == Some(element.id()),
        pressed: press_path_contains(env, paths, element.id()),
        drag_over: env.drag_over() == Some(element.id()),
        disabled: element.disabled(),
        checked: state_flag(SnapshotState::Checked),
        aria_pressed: state_flag(SnapshotState::Pressed),
        selected: state_flag(SnapshotState::Selected),
        open: state_flag(SnapshotState::Expanded),
        highlighted: state_flag(SnapshotState::Highlighted),
        placeholder,
        read_only: state_flag(SnapshotState::ReadOnly),
        indeterminate: state_flag(SnapshotState::Indeterminate),
        invalid: state_flag(SnapshotState::Invalid),
        size,
    };
    let (
        mut style,
        mut resolved,
        mut declared_cursor,
        legacy_winners,
        legacy_coexistence,
        legacy_missing_tokens,
    ) = resolve_style(
        base,
        element.id(),
        element.styles(),
        element.attrs(),
        state,
        env.theme(),
        env.text_scale_percent(),
        env.direction(),
    )?;
    let has_intrinsic_border = matches!(
        intrinsic,
        Intrinsic::Button | Intrinsic::Checkbox | Intrinsic::TextInput
    );
    let intrinsic_aspect_ratio = image
        .as_ref()
        .and_then(ResolvedImage::size)
        .and_then(|(w, h)| (h > 0).then_some(w as f32 / h as f32));
    let cascade_overlay = apply_cascade_overlay(
        cascade,
        cascade_env,
        element,
        parent_computed,
        has_intrinsic_border,
        intrinsic_aspect_ratio,
        legacy_winners,
        legacy_coexistence,
        legacy_missing_tokens,
        calcs,
        &mut style,
        &mut resolved,
        &mut declared_cursor,
        dep_recorder.as_deref_mut(),
    )?;
    // 逻辑文本对齐与方向性图形镜像标记须按最终生效的逐元素/环境方向收敛（支持 `style="direction: rtl"` 覆盖 LTR 环境）。
    let owner_logical_align = resolved.text.align;
    resolved.text.direction = resolved.direction();
    resolved.text.align = physical_text_align(resolved.text.align, resolved.direction());
    resolved.mirrored &= resolved.direction().is_rtl();
    let (
        cascade_computed,
        cascade_written,
        written_explicit,
        cascade_reverted,
        cascade_transform,
        mut paint_visuals,
        order,
    ) = match cascade_overlay {
        Some(res) => (
            Some((res.primary, res.descendant, res.read_parent_non_inherited)),
            res.written,
            res.written_explicit,
            res.reverted_utilities_or_above,
            res.cascade_transform,
            res.paint_visuals,
            res.order,
        ),
        None => {
            let stop_vis = (legacy_winners.contains(zenui_style::Property::TextDecoration)
                && resolved.text_decoration() == zenui_style::TextDecoration::None)
                .then(|| {
                    Arc::new(super::paint_visuals::PaintVisuals {
                        text_decoration_stop: true,
                        ..super::paint_visuals::PaintVisuals::default()
                    })
                });
            (
                None,
                WrittenProperties::EMPTY,
                WrittenProperties::EMPTY,
                WrittenProperties::EMPTY,
                None,
                stop_vis,
                0,
            )
        }
    };
    let (pseudo_before, pseudo_after) = if let Some((ref primary, ..)) = cascade_computed
        && let Some(pseudos) = resolve_pseudo_elements(
            cascade,
            cascade_env,
            element,
            intrinsic,
            primary,
            resolved,
            owner_logical_align,
            calcs,
            dep_recorder,
        )? {
        merge_pseudo_paint_visuals(&mut paint_visuals, pseudos.placeholder, pseudos.selection);
        (pseudos.before, pseudos.after)
    } else {
        (None, None)
    };
    // CSS Containment 2：替换元素 `<image>` 的 `size`/`inline-size` 隔离抑制对应轴固有像素尺寸与自然宽高比；
    // 多行 `<text-input>` 在 `contain: size` 下同样不注入由 `rows` 派生的默认内容高度。
    let declared = |property, cascade_prop| {
        cascade_written.contains(cascade_prop)
            || (legacy_winners.contains(property) && !cascade_reverted.contains(cascade_prop))
    };
    if intrinsic == Intrinsic::Image {
        if (resolved.contain().size() || resolved.contain().inline_size())
            && !declared(zenui_style::Property::Width, StandardProperty::Width)
        {
            style.size.width = taffy::prelude::auto();
        }
        if resolved.contain().size()
            && !declared(zenui_style::Property::Height, StandardProperty::Height)
        {
            style.size.height = taffy::prelude::auto();
        }
    }
    if intrinsic == Intrinsic::TextInput && element.multiline() {
        if !resolved.contain().size()
            && !declared(zenui_style::Property::Height, StandardProperty::Height)
        {
            let resolve_calc = |val: *const (), basis: f32| calcs.resolve(val, basis);
            let padding = style.padding.resolve_or_zero(None, resolve_calc);
            let border = style.border.resolve_or_zero(None, resolve_calc);
            let line_height = resolved.font_size() * resolved.line_height();
            let rows = f32::from(element.rows().unwrap_or(3).max(1));
            style.size.height = length(
                rows * line_height + padding.top + padding.bottom + border.top + border.bottom,
            );
        }
        if !declared(
            zenui_style::Property::OverflowY,
            StandardProperty::OverflowY,
        ) {
            resolved.set_overflow_y(zenui_style::Overflow::Auto);
        }
    }
    apply_effective_contain_and_overflow(&mut style, resolved);
    let pre_gutter_box = super::scroll_snap::apply_scrollbar_gutter_to_taffy(
        &mut style,
        resolved,
        paint_visuals.as_deref(),
        calcs,
    );
    // 声明值覆盖默认；分隔条按语义方向细化默认，方向环境不参与。
    let vocabulary_intrinsic = cursor_intrinsic(intrinsic);
    let cursor = declared_cursor.or_else(|| {
        if role == Some(Role::Separator) {
            Some(Cursor::separator(
                semantics.orientation() == Some(SnapshotOrientation::Vertical),
            ))
        } else {
            Cursor::default_for(vocabulary_intrinsic, role)
        }
    });
    let cursor_control = Cursor::is_control(vocabulary_intrinsic, role);
    let display_text = (intrinsic == Intrinsic::TextInput).then(|| {
        let display = display_text(element);
        let style =
            effective_input_text_style(display.placeholder, resolved, paint_visuals.as_deref());
        TextContext::new(display.text, style)
    });
    let icon = (intrinsic == Intrinsic::Icon)
        .then(|| resolve_icon(element, env))
        .transpose()?;
    let slide = match element.attr("slide-from") {
        Some(attr) => {
            let text = attr
                .as_text()
                .ok_or_else(|| SceneError::InvalidAttributeValue {
                    node: element.id(),
                    name: "slide-from",
                    reason: String::from("expected text"),
                })?;
            Some(
                SlideSide::parse(text).ok_or_else(|| SceneError::InvalidAttributeValue {
                    node: element.id(),
                    name: "slide-from",
                    reason: format!(
                        "expected start, end, left, right, top or bottom, found {text:?}"
                    ),
                })?,
            )
        }
        None => None,
    };
    let hit_transparent = match element.attr("hit-transparent") {
        Some(attr) => attr
            .as_bool()
            .ok_or_else(|| SceneError::InvalidAttributeValue {
                node: element.id(),
                name: "hit-transparent",
                reason: String::from("expected a bool"),
            })?,
        None => false,
    };
    Ok(ElementLayout {
        intrinsic,
        style,
        pre_gutter_box,
        resolved,
        display_text,
        icon,
        image,
        cursor,
        cursor_control,
        slide,
        hit_transparent,
        cascade_computed,
        cascade_transform,
        paint_visuals,
        order,
        pseudo_before,
        pseudo_after,
        written_explicit,
        intrinsic_aspect_ratio,
        owner_logical_align,
    })
}

/// 一个在逻辑树中声明、但不进入页面 Taffy 流的 overlay 根。
#[derive(Clone, Copy, Debug)]
pub(super) struct OverlayRoot {
    pub(super) key: PresentationKey,
    pub(super) node: TaffyNodeId,
}

/// 场景内部 intrinsic 到类型化词汇登记 intrinsic 的映射。
///
/// 两个枚举一一对应；光标默认与控件判定读取词汇层，场景分类仍使用本地枚举，
/// 避免渲染 seam 依赖调用方可见的标签名称。
const fn cursor_intrinsic(intrinsic: Intrinsic) -> zenui_style::vocabulary::Intrinsic {
    use zenui_style::vocabulary::Intrinsic as Vocabulary;
    match intrinsic {
        Intrinsic::View => Vocabulary::View,
        Intrinsic::Form => Vocabulary::Form,
        Intrinsic::Text => Vocabulary::Text,
        Intrinsic::Button => Vocabulary::Button,
        Intrinsic::Checkbox => Vocabulary::Checkbox,
        Intrinsic::TextInput => Vocabulary::TextInput,
        Intrinsic::Overlay => Vocabulary::Overlay,
        Intrinsic::Icon => Vocabulary::Icon,
        Intrinsic::Image => Vocabulary::Image,
    }
}

/// 解析 `image` 的内容选择器（`name` 或 `handle`）与占位状态。
///
/// 没有选择器或带 `invalid` 状态的图像是占位：没有选择器时是“尚未加载”，
/// `invalid` 是解码/加载失败。选择器存在且状态有效却查不到资产是显式错误，
/// 把拼写错误留到构建期；`invalid` 时仍尽量解析资产以便用固有尺寸占位，
/// 但未知选择器不会反过来让整棵场景构建失败。
///
/// `name` 与 `handle` 互斥：前者按注册表名称选择，后者按 Copy 内容身份选择。
/// `handle` 只能是十进制 `u64`；两种选择器同时出现或数值无法解析是输入错误，
/// 即使处在 `invalid` 状态也显式报告。
fn resolve_image(element: &SnapshotElement, env: &SceneEnv) -> Result<ResolvedImage, SceneError> {
    let name = element
        .attr("name")
        .and_then(SnapshotAttr::as_text)
        .filter(|name| !name.is_empty());
    let handle_id = element
        .attr("handle")
        .and_then(SnapshotAttr::as_text)
        .filter(|handle| !handle.is_empty())
        .map(|handle| {
            handle
                .parse::<u64>()
                .map_err(|_| SceneError::InvalidAttributeValue {
                    node: element.id(),
                    name: "handle",
                    reason: String::from("the image handle must be a decimal content id"),
                })
        })
        .transpose()?;
    if name.is_some() && handle_id.is_some() {
        return Err(SceneError::InvalidAttributeValue {
            node: element.id(),
            name: "handle",
            reason: String::from("an image selects content by name or by handle, not both"),
        });
    }
    let invalid = element.semantics().state(SnapshotState::Invalid) == Some(true);
    let asset = match (name, handle_id) {
        (Some(name), _) => env.images().get(name).cloned(),
        (_, Some(id)) => env.images().get_by_handle_id(id).cloned(),
        _ => None,
    };
    if invalid || (name.is_none() && handle_id.is_none()) {
        return Ok(ResolvedImage::placeholder(asset));
    }
    if let Some(name) = name {
        let Some(asset) = asset else {
            return Err(SceneError::UnknownImage {
                node: element.id(),
                name: name.to_owned(),
            });
        };
        return Ok(ResolvedImage::ready(asset));
    }
    let id = handle_id.expect("a checked handle is present");
    let Some(asset) = asset else {
        return Err(SceneError::UnknownImageHandle {
            node: element.id(),
            id,
        });
    };
    Ok(ResolvedImage::ready(asset))
}

/// 解析 `icon` 的 `name`：自定义登记项优先，其次内建集合；缺失与未知都显式报错。
fn resolve_icon(element: &SnapshotElement, env: &SceneEnv) -> Result<IconShape, SceneError> {
    let name = element
        .attr("name")
        .and_then(SnapshotAttr::as_text)
        .filter(|name| !name.is_empty());
    let Some(name) = name else {
        return Err(SceneError::MissingIconName { node: element.id() });
    };
    env.icons()
        .resolve(name)
        .ok_or_else(|| SceneError::UnknownIcon {
            node: element.id(),
            name: name.to_owned(),
        })
}

/// 非 overlay 退出幽灵卸载前最近固定定位包含块祖先（`establishes_fixed_cb`）的 padding-box 几何快照。
#[derive(Clone, Copy, Debug)]
pub(super) struct GhostFixedCb {
    /// 祖先 padding-box 到场景坐标的完整 2D 变换（含祖先变换、边框偏移与自身滚动偏移）。
    pub(super) transform: PaintMatrix,
    /// 离场根元素在祖先 padding-box 坐标系内的变换前局部原点（含中间滚动容器偏移，零逆矩阵求值）。
    pub(super) local_origin: Point,
    /// 离场根元素在祖先 padding-box 坐标系内的未滚动静态原点（排除中间滚动容器偏移，供提升的 `position: fixed` 后代对齐 Taffy 静态位置）。
    pub(super) fixed_static_origin: Point,
    /// 祖先 padding-box 尺寸 `(width, height)`，供 Taffy `fixed_icb` 求值 `%` 与 `right`/`bottom`。
    pub(super) size: (f32, f32),
    /// 祖先 Taffy 排版方向（供 `fixed_icb_direction`）。
    pub(super) direction: taffy::style::Direction,
}

/// 独立退出幽灵微场景的根上下文：保留卸载前父级计算样式、祖先工具表、兄弟序号、父容器内容尺寸与最近固定包含块。
pub(super) struct GhostRootContext<'a> {
    pub(super) detached: bool,
    pub(super) parent_computed: Option<Arc<zenui_style::cascade::ComputedStyle>>,
    pub(super) ancestor_components: &'a [zenui_style::cascade::SheetRef],
    pub(super) ancestor_utilities: &'a [zenui_style::cascade::SheetRef],
    pub(super) root_sibling_position: Option<zenui_style::cascade::LogicalSiblingPosition>,
    /// 非 overlay 幽灵卸载前的父容器内容尺寸 `(pw, ph)`；仅约束合成根布局可用区，不替换真实视口。
    pub(super) container_size: Option<(f32, f32)>,
    /// 非 overlay 幽灵卸载前最近的 `establishes_fixed_cb` 祖先快照；无此类祖先时为 `None`。
    pub(super) fixed_cb: Option<GhostFixedCb>,
}

/// 全量构建的 Taffy 树；结果交给 `RetainedLayout` 成为下一轮保留状态。
pub(super) struct Builder<'a> {
    pub(super) snapshot: &'a PresentationSnapshot,
    pub(super) env: &'a SceneEnv,
    pub(super) paths: &'a InteractionPaths,
    /// 本次构建的视口；视口尺寸条件在第一次布局就解析。
    viewport: Viewport,
    pub(super) tree: CalcTaffyTree<TextContext>,
    /// 保留式级联元素树（纯旧快照时为空，零开销）。
    pub(super) cascade: RetainedCascadeTree,
    /// 缓存的级联主题变量表（供 `RetainedLayout` 跨交互刷新零分配复用）。
    pub(super) theme_vars: Arc<ThemeVars>,
    /// 本次全量构建调用样式解析的元素次数。
    pub(super) styles_resolved: u64,
    /// 本次构建对应的级联环境（主题变量 + 媒体偏好 + 视口）。
    cascade_env: Environment,
    /// key → Taffy 节点；文本与元素都登记。
    pub(super) nodes: HashMap<PresentationKey, TaffyNodeId>,
    /// Taffy 节点 → 布局输入与上次解析结果；合成根不在其中。
    pub(super) meta: HashMap<TaffyNodeId, NodeMeta>,
    /// 与页面根断开的 overlay 子树根；成员资格供层叠与发射查询。
    pub(super) overlays: Vec<OverlayRoot>,
    /// 挂接在源元素 Taffy 节点下的 `::before` / `::after` 合成节点记录。
    pub(super) pseudo_nodes: HashMap<(TaffyNodeId, PseudoSlot), PseudoNodeEntry>,
    /// 退出幽灵微场景根部继承的卸载前父节点计算样式（常规主场景为 `None`）。
    root_parent_computed: Option<Arc<zenui_style::cascade::ComputedStyle>>,
    /// 非 overlay 退出幽灵合成根的父容器内容尺寸（常规主场景与 overlay 幽灵为 `None`）。
    ghost_container_size: Option<(f32, f32)>,
}

/// 元素是否是 overlay intrinsic；调用方据此把子树从页面流中摘出。
pub(super) fn is_overlay_element(element: &SnapshotElement) -> bool {
    Intrinsic::from_tag(element.tag()) == Some(Intrinsic::Overlay)
}

impl<'a> Builder<'a> {
    pub(super) fn new(
        snapshot: &'a PresentationSnapshot,
        env: &'a SceneEnv,
        paths: &'a InteractionPaths,
        viewport: Viewport,
        registered_fonts: Option<Arc<[String]>>,
    ) -> Self {
        let uses_cascade = RetainedCascadeTree::snapshot_uses_cascade(snapshot);
        let theme_vars = if uses_cascade {
            Arc::new(env.theme().to_cascade_theme_vars())
        } else {
            Arc::new(ThemeVars::new())
        };
        let cascade_env = if uses_cascade {
            build_cascade_environment_with_theme_vars(
                snapshot,
                viewport,
                env,
                Arc::clone(&theme_vars),
                registered_fonts,
            )
        } else {
            Environment::default()
        };
        let cascade = if uses_cascade {
            RetainedCascadeTree::build(snapshot, env, paths, &cascade_env)
        } else {
            RetainedCascadeTree::empty()
        };
        Self {
            snapshot,
            env,
            paths,
            viewport,
            tree: CalcTaffyTree::new(),
            cascade,
            theme_vars,
            styles_resolved: 0,
            cascade_env,
            nodes: HashMap::new(),
            meta: HashMap::new(),
            overlays: Vec::new(),
            pseudo_nodes: HashMap::new(),
            root_parent_computed: None,
            ghost_container_size: None,
        }
    }

    /// 为独立退出幽灵微场景注入卸载前保留的父节点计算样式、祖先工具类表、兄弟序号与父容器尺寸。
    pub(super) fn with_ghost_root_context(mut self, ctx: GhostRootContext<'_>) -> Self {
        if ctx.detached || ctx.parent_computed.is_some() {
            self.cascade
                .mark_detached_subtree(ctx.root_sibling_position);
        }
        self.root_parent_computed = ctx.parent_computed;
        self.cascade
            .prepend_ancestor_components(ctx.ancestor_components);
        self.cascade
            .prepend_ancestor_utilities(ctx.ancestor_utilities);
        self.ghost_container_size = ctx.container_size;
        self
    }

    /// 构建合成根及其顶层元素，返回合成根节点。
    pub(super) fn build_roots(&mut self) -> Result<TaffyNodeId, SceneError> {
        let viewport = self.viewport;
        let mut roots = Vec::new();
        for (idx, root) in self.snapshot.roots().iter().enumerate() {
            match root {
                SnapshotNode::Element(element) if is_overlay_element(element) => {
                    let node = self.build_element(element, None, idx)?;
                    self.overlays.push(OverlayRoot {
                        key: element.key(),
                        node,
                    });
                }
                SnapshotNode::Element(element) => {
                    roots.push(self.build_element(element, None, idx)?)
                }
                SnapshotNode::Text(_) => return Err(SceneError::BareRootText),
            }
        }
        let mut style = root_style(viewport, self.env.direction());
        if let Some((pw, ph)) = self.ghost_container_size {
            style.size.width = taffy::style::Dimension::length(pw);
            style.min_size.height = taffy::style::LengthPercentageAuto::length(ph);
        }
        self.tree
            .new_with_children(style, &roots)
            .map_err(layout_error)
    }

    pub(super) fn build_element(
        &mut self,
        element: &SnapshotElement,
        parent_key: Option<PresentationKey>,
        child_index: usize,
    ) -> Result<TaffyNodeId, SceneError> {
        // 第一次布局只有视口尺寸；container 条件在测量后由场景的第二次
        // 布局解析，因此这里不激活任何容器条件。
        let size = SizeContext::viewport(self.viewport.width(), self.viewport.height());
        let parent_computed = parent_key
            .and_then(|pk| self.cascade.computed(pk))
            .or(self.root_parent_computed.as_deref());
        let mut dep_recorder = self.cascade.is_active().then(MatchDepRecorder::new);
        let layout = element_layout(
            self.snapshot,
            self.env,
            self.paths,
            element,
            size,
            &self.cascade,
            &self.cascade_env,
            parent_computed,
            self.tree.calcs_mut(),
            dep_recorder.as_mut(),
        )?;
        self.styles_resolved += 1;
        let key = element.key();
        if let Some((primary, descendant, read_parent_non_inherited)) = layout.cascade_computed {
            self.cascade.set_computed_cached(
                key,
                primary,
                descendant,
                read_parent_non_inherited,
                dep_recorder,
            );
        }
        let node = match layout.intrinsic {
            Intrinsic::TextInput => {
                let context = layout.display_text.clone().unwrap_or_else(|| {
                    TextContext::new(String::new(), layout.resolved.text_style())
                });
                self.tree
                    .new_leaf_with_context(layout.style.clone(), context)
                    .map_err(layout_error)?
            }
            Intrinsic::Checkbox | Intrinsic::Icon | Intrinsic::Image => self
                .tree
                .new_leaf(layout.style.clone())
                .map_err(layout_error)?,
            Intrinsic::Button
            | Intrinsic::Text
            | Intrinsic::View
            | Intrinsic::Form
            | Intrinsic::Overlay => self.container(
                element,
                layout.style.clone(),
                layout.resolved,
                layout.pseudo_before,
                layout.pseudo_after,
            )?,
        };
        let text = layout.display_text;
        if layout.order != 0 {
            self.tree
                .set_order(node, layout.order)
                .map_err(layout_error)?;
        }
        if layout.resolved.establishes_abs_cb() || !layout.resolved.contain().is_none() {
            self.tree
                .set_layout_roles(
                    node,
                    layout.resolved.establishes_fixed_cb(),
                    layout.resolved.establishes_abs_cb(),
                    layout.resolved.contain(),
                )
                .map_err(layout_error)?;
        }
        self.nodes.insert(key, node);
        self.meta.insert(
            node,
            NodeMeta {
                kind: Kind::Element(element.id()),
                snapshot_key: Some(key),
                intrinsic: Some(layout.intrinsic),
                style: Some(layout.style.clone()),
                order: layout.order,
                text: text.clone(),
                resolved: Some(layout.resolved),
                cascade_transform: layout.cascade_transform.clone(),
                paint_visuals: layout.paint_visuals.clone(),
                target_computed: None,
                target_style: Some(layout.style),
                pre_gutter_box: layout.pre_gutter_box,
                target_order: layout.order,
                target_text: text,
                target_resolved: Some(layout.resolved),
                target_cascade_transform: layout.cascade_transform,
                target_paint_visuals: layout.paint_visuals,
                written_explicit: layout.written_explicit,
                intrinsic_aspect_ratio: layout.intrinsic_aspect_ratio,
                owner_logical_align: layout.owner_logical_align,
                logical_parent: parent_key,
                child_index,
                icon: layout.icon,
                image: layout.image,
                cursor: layout.cursor,
                cursor_control: layout.cursor_control,
                slide: layout.slide,
                hit_transparent: layout.hit_transparent,
                child_keys: element.children().map(SnapshotNode::key).collect(),
                size_context: size,
            },
        );
        Ok(node)
    }

    fn container(
        &mut self,
        element: &SnapshotElement,
        style: Style,
        resolved: ResolvedStyle,
        pseudo_before: Option<ResolvedPseudoBox>,
        pseudo_after: Option<ResolvedPseudoBox>,
    ) -> Result<TaffyNodeId, SceneError> {
        let parent_key = Some(element.key());
        let viewport_size = SizeContext::viewport(self.viewport.width(), self.viewport.height());
        let mut children = Vec::new();
        let before_entry = match pseudo_before {
            Some(spec) => {
                let entry = create_pseudo_taffy_node(
                    &mut self.tree,
                    &mut self.meta,
                    element.id(),
                    PseudoSlot::Before,
                    spec,
                    viewport_size,
                )?;
                children.push(entry.box_node);
                Some(entry)
            }
            None => None,
        };
        for (idx, child) in element.children().enumerate() {
            match child {
                SnapshotNode::Element(element) if is_overlay_element(element) => {
                    // overlay 子树的布局坐标由放置决定，不属于父级的 Taffy 流。
                    let node = self.build_element(element, parent_key, idx)?;
                    self.overlays.push(OverlayRoot {
                        key: element.key(),
                        node,
                    });
                }
                SnapshotNode::Element(element) => {
                    children.push(self.build_element(element, parent_key, idx)?)
                }
                SnapshotNode::Text(text) => children.push(self.build_text(
                    text.key(),
                    text.text(),
                    resolved,
                    parent_key,
                    idx,
                )?),
            }
        }
        let after_entry = match pseudo_after {
            Some(spec) => {
                let entry = create_pseudo_taffy_node(
                    &mut self.tree,
                    &mut self.meta,
                    element.id(),
                    PseudoSlot::After,
                    spec,
                    viewport_size,
                )?;
                children.push(entry.box_node);
                Some(entry)
            }
            None => None,
        };
        let made = self
            .tree
            .new_with_children(style, &children)
            .map_err(layout_error)?;
        if let Some(entry) = before_entry {
            self.pseudo_nodes.insert((made, PseudoSlot::Before), entry);
        }
        if let Some(entry) = after_entry {
            self.pseudo_nodes.insert((made, PseudoSlot::After), entry);
        }
        Ok(made)
    }

    fn build_text(
        &mut self,
        key: PresentationKey,
        text: &str,
        resolved: ResolvedStyle,
        parent_key: Option<PresentationKey>,
        child_index: usize,
    ) -> Result<TaffyNodeId, SceneError> {
        let context = TextContext::new(text.to_owned(), resolved.text_style());
        let node = self
            .tree
            .new_leaf_with_context(text_leaf_style(), context.clone())
            .map_err(layout_error)?;
        self.nodes.insert(key, node);
        self.meta.insert(
            node,
            NodeMeta::text_leaf(
                context,
                parent_key,
                child_index,
                SizeContext::viewport(self.viewport.width(), self.viewport.height()),
            ),
        );
        Ok(node)
    }
}

/// 一个 Taffy 子树（含根）的节点数；用于把 overlay 测量计入 `LayoutStats`。
pub(super) fn count_nodes(tree: &CalcTaffyTree<TextContext>, node: TaffyNodeId) -> u64 {
    let mut count = 1;
    if let Ok(children) = tree.children(node) {
        for child in children {
            count += count_nodes(tree, child);
        }
    }
    count
}

pub(super) fn compute_layout(
    tree: &mut CalcTaffyTree<TextContext>,
    root: TaffyNodeId,
    viewport: Viewport,
    shaper: &mut TextShaper,
) -> Result<(), SceneError> {
    compute_layout_with_ghost_bounds(tree, root, viewport, None, None, shaper)
}

pub(super) fn compute_layout_with_ghost_bounds(
    tree: &mut CalcTaffyTree<TextContext>,
    root: TaffyNodeId,
    viewport: Viewport,
    root_width: Option<f32>,
    fixed_cb: Option<GhostFixedCb>,
    shaper: &mut TextShaper,
) -> Result<(), SceneError> {
    let available = TaffySize {
        width: AvailableSpace::Definite(root_width.unwrap_or(viewport.width())),
        height: AvailableSpace::MaxContent,
    };
    let fixed_icb = match fixed_cb {
        Some(cb) => TaffySize {
            width: cb.size.0,
            height: cb.size.1,
        },
        None => TaffySize {
            width: viewport.width(),
            height: viewport.height(),
        },
    };
    let fixed_icb_direction = match fixed_cb {
        Some(cb) => cb.direction,
        None => tree.style(root).map_err(layout_error)?.direction,
    };
    tree.compute_layout_with_viewport(
        root,
        available,
        fixed_icb,
        fixed_icb_direction,
        |inputs, _node, context, style, calcs| measure_leaf(shaper, inputs, context, style, calcs),
    )
    .map_err(layout_error)
}
