//! shadcn `--base ui-sdk`（nova 风格）的 `ButtonGroup` 3 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/button-group.tsx` 与 `style-nova.css`：
//! - 导出部件：`ButtonGroup`（`role="group"`、`data-slot="button-group"`、`data-orientation`）、
//!   `ButtonGroupText`（多态 `render`）与 `ButtonGroupSeparator`（委托无样式 [`zenui_ui::Separator`]，
//!   默认垂直方向）；
//! - 水平方向使用逻辑 `rounded-e-none` / `rounded-s-none` / `border-s-0` 仅拉平相邻槽位之间的
//!   拼接边并去双边框，外侧首尾圆角保留子项自身的 `rounded-control`（与 [`crate::Button`] 配方中的
//!   `in-data-[slot=button-group]:rounded-control` 协同一致，在 LTR 与 RTL 下均自动镜像）；
//! - 嵌套 `ButtonGroup` 通过 `has-[>[data-slot=button-group]]:gap-2` 自动留出分组间隙。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_ui::{Separator as UiSeparator, SeparatorOrientation};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_role};

use crate::separator::separator_recipe;

/// `ButtonGroup` 的排列方向（镜像 `data-orientation="horizontal" | "vertical"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonGroupOrientation {
    /// 水平拼接（默认）。
    #[default]
    Horizontal,
    /// 垂直拼接。
    Vertical,
}

impl ButtonGroupOrientation {
    /// 全部 2 种方向（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];

    /// 写入 `data-orientation` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

fn button_group_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-fit items-stretch has-[>[data-slot=button-group]]:gap-2 *:focus-visible:relative *:focus-visible:z-10 [&>[data-slot=select-trigger]:not([class*='w-'])]:w-fit [&>text-input]:flex-1"
    )
}

fn button_group_orientation_sheet(orientation: ButtonGroupOrientation) -> &'static Sheet {
    match orientation {
        ButtonGroupOrientation::Horizontal => recipe!(
            root = ::zenui_runtime;
            "[&>[data-slot]:not([popover]):has(+[data-slot]:not([popover]))]:rounded-e-none [&>[data-slot]:not([popover])~[data-slot]:not([popover])]:rounded-s-none [&>[data-slot]:not([popover])~[data-slot]:not([popover])]:border-s-0"
        ),
        ButtonGroupOrientation::Vertical => recipe!(
            root = ::zenui_runtime;
            "flex-col [&>[data-slot=button]:not([data-size^=icon])]:w-auto [&>[data-slot]:not([popover]):has(+[data-slot]:not([popover]))]:rounded-b-none [&>[data-slot]:not([popover])~[data-slot]:not([popover])]:rounded-t-none [&>[data-slot]:not([popover])~[data-slot]:not([popover])]:border-t-0"
        ),
    }
}

/// 返回 `ButtonGroup` 的两张有序编译期 nova 配方表 `[base, orientation]`（`Origin::Components`）。
#[must_use]
pub fn button_group_variants(orientation: ButtonGroupOrientation) -> [&'static Sheet; 2] {
    [
        button_group_base_sheet(),
        button_group_orientation_sheet(orientation),
    ]
}

/// 返回携带 `role="group"`、`data-slot="button-group"`、`data-orientation` 与两张有序配方表的 [`PartContext`]。
#[must_use]
pub fn button_group_variants_part(orientation: ButtonGroupOrientation) -> PartContext {
    let [base, orient_sheet] = button_group_variants(orientation);
    PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(attr("data-slot", "button-group"))
        .attr(attr("data-orientation", orientation.as_str()))
        .sheet(base)
        .sheet(orient_sheet)
}

/// `ButtonGroupText` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn button_group_text_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex shrink-0 items-center bg-muted gap-2 rounded-lg border border-border px-2.5 text-sm font-medium [&_icon]:pointer-events-none [&_icon:not([class*='size-'])]:size-4"
    )
}

/// `ButtonGroupSeparator` 的编译期 nova 附加配方表（叠加在 `separator_recipe` 之后）。
#[must_use]
pub fn button_group_separator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "bg-input forced-colors:bg-[ButtonBorder] relative self-stretch data-[orientation=horizontal]:mx-px data-[orientation=horizontal]:w-auto data-[orientation=vertical]:my-px data-[orientation=vertical]:h-auto"
    )
}

/// shadcn nova 皮肤的 `ButtonGroup` 根容器。
#[component(root = ::zenui_runtime)]
pub fn ButtonGroup(
    #[optional] orientation: ButtonGroupOrientation,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = button_group_variants_part(orientation).class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `ButtonGroupText` 静态前缀/后缀标签槽。
#[component(root = ::zenui_runtime)]
pub fn ButtonGroupText(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "button-group-text"))
        .sheet(button_group_text_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `ButtonGroupSeparator` 组内分隔线（默认垂直方向，委托无样式 [`zenui_ui::Separator`]）。
#[component(root = ::zenui_runtime)]
pub fn ButtonGroupSeparator(
    #[optional] orientation: Option<SeparatorOrientation>,
    #[optional] decorative: bool,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let orientation = orientation.unwrap_or(SeparatorOrientation::Vertical);
    let skin = PartContext::new()
        .attr(attr("data-slot", "button-group-separator"))
        .sheet(separator_recipe(orientation))
        .sheet(button_group_separator_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        }),
    };
    view! {
        root = ::zenui_runtime;
        <UiSeparator
            orientation={orientation}
            decorative={decorative}
            render={composed_render}
        />
    }
}

#[cfg(all(test, feature = "button"))]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, Compose, ComposeInput, ElementTree, Environment, Facts, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use crate::button::{ButtonSize, ButtonVariant, button_variants};

    use super::{
        ButtonGroupOrientation, SeparatorOrientation, button_group_separator_recipe,
        button_group_text_recipe, button_group_variants,
    };

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    fn lp_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px length, got {other:?}"),
        }
    }

    #[test]
    fn button_group_flattens_inner_seams_and_mirrors_cleanly_in_ltr_and_rtl() {
        for orientation in ButtonGroupOrientation::ALL {
            for sheet in button_group_variants(orientation) {
                assert!(sheet.is_compiled());
            }
        }
        assert!(button_group_text_recipe().is_compiled());
        assert!(button_group_separator_recipe().is_compiled());

        let theme = Theme::light();
        let [bg_base, bg_horiz] = button_group_variants(ButtonGroupOrientation::Horizontal);
        let group_set = Compose::run(
            ComposeInput::new()
                .with_recipe(bg_base)
                .with_recipe(bg_horiz),
        )
        .unwrap();
        let group_desc = group_set.descendant_component_sheets();

        let [b_base, b_var, b_size] = button_variants(ButtonVariant::Outline, ButtonSize::Default);
        let btn_set = Compose::run(
            ComposeInput::new()
                .with_recipe(b_base)
                .with_recipe(b_var)
                .with_recipe(b_size),
        )
        .unwrap();

        for dir in [CascadeDirection::Ltr, CascadeDirection::Rtl] {
            let mut env = Environment::new();
            env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
            env.direction = dir;

            let mut tree = ElementTree::new();
            let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let mut group_facts = attach(
                attach(
                    NodeFacts::new("view")
                        .with_attr("role", "group")
                        .with_attr("data-slot", "button-group")
                        .with_attr("data-orientation", "horizontal"),
                    bg_base,
                ),
                bg_horiz,
            );
            group_facts.direction = Some(dir);
            let group_id = tree.add_node(Some(root), group_facts).expect("group");

            let make_btn = || {
                let mut f = NodeFacts::new("button").with_attr("data-slot", "button");
                f.direction = Some(dir);
                attach(attach(attach(f, b_base), b_var), b_size)
            };
            let first_id = tree.add_node(Some(group_id), make_btn()).expect("first");
            let mid_id = tree.add_node(Some(group_id), make_btn()).expect("mid");
            let last_id = tree.add_node(Some(group_id), make_btn()).expect("last");
            let tree = Arc::new(tree);

            let resolve_child = |id| {
                Resolve::run_with_written(
                    ResolveInput::new(
                        btn_set,
                        &Facts::in_tree(Arc::clone(&tree), id),
                        &Inherited::root(&env),
                        &env,
                        ThemeGeneration::INITIAL,
                    )
                    .with_ancestor_components(&group_desc),
                )
                .expect("resolve button in group")
                .style
            };

            let first = resolve_child(first_id);
            let mid = resolve_child(mid_id);
            let last = resolve_child(last_id);

            match dir {
                CascadeDirection::Ltr => {
                    assert!(lp_px(first.paint.border_radius.top_left) > 4.0);
                    assert!(lp_px(first.paint.border_radius.top_right).abs() < 0.05);
                    assert!(lp_px(mid.paint.border_radius.top_left).abs() < 0.05);
                    assert!(lp_px(mid.paint.border_radius.top_right).abs() < 0.05);
                    assert!(mid.layout.border_width.left.to_f64_px().abs() < 0.05);
                    assert!(lp_px(last.paint.border_radius.top_left).abs() < 0.05);
                    assert!(lp_px(last.paint.border_radius.top_right) > 4.0);
                    assert!(last.layout.border_width.left.to_f64_px().abs() < 0.05);
                }
                CascadeDirection::Rtl => {
                    assert!(lp_px(first.paint.border_radius.top_right) > 4.0);
                    assert!(lp_px(first.paint.border_radius.top_left).abs() < 0.05);
                    assert!(mid.layout.border_width.right.to_f64_px().abs() < 0.05);
                    assert!(lp_px(last.paint.border_radius.top_right).abs() < 0.05);
                    assert!(lp_px(last.paint.border_radius.top_left) > 4.0);
                    assert!(last.layout.border_width.right.to_f64_px().abs() < 0.05);
                }
            }
        }

        // 垂直方向拼缝拉平 + 单子项保留四角圆角 + 尾部 [popover] 不抹平最后一个按钮的尾圆角。
        let [_, bg_vert] = button_group_variants(ButtonGroupOrientation::Vertical);
        let vert_set = Compose::run(
            ComposeInput::new()
                .with_recipe(bg_base)
                .with_recipe(bg_vert),
        )
        .unwrap();
        let vert_desc = vert_set.descendant_component_sheets();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());

        let mut vtree = ElementTree::new();
        let vroot = vtree.add_node(None, NodeFacts::new("view")).expect("root");
        let vgroup = vtree
            .add_node(
                Some(vroot),
                attach(
                    attach(
                        NodeFacts::new("view")
                            .with_attr("role", "group")
                            .with_attr("data-slot", "button-group")
                            .with_attr("data-orientation", "vertical"),
                        bg_base,
                    ),
                    bg_vert,
                ),
            )
            .expect("vgroup");
        let make_vbtn = || {
            attach(
                attach(
                    attach(
                        NodeFacts::new("button")
                            .with_attr("data-slot", "button")
                            .with_attr("data-size", "default"),
                        b_base,
                    ),
                    b_var,
                ),
                b_size,
            )
        };
        let vfirst = vtree.add_node(Some(vgroup), make_vbtn()).expect("vfirst");
        let vmid = vtree.add_node(Some(vgroup), make_vbtn()).expect("vmid");
        let [ib_base, ib_var, ib_size] = button_variants(ButtonVariant::Outline, ButtonSize::Icon);
        let icon_btn_set = Compose::run(
            ComposeInput::new()
                .with_recipe(ib_base)
                .with_recipe(ib_var)
                .with_recipe(ib_size),
        )
        .unwrap();
        let vicon = vtree
            .add_node(
                Some(vgroup),
                attach(
                    attach(
                        attach(
                            NodeFacts::new("button")
                                .with_attr("data-slot", "button")
                                .with_attr("data-size", "icon"),
                            ib_base,
                        ),
                        ib_var,
                    ),
                    ib_size,
                ),
            )
            .expect("vicon");
        let vlast = vtree.add_node(Some(vgroup), make_vbtn()).expect("vlast");
        let _vpop = vtree
            .add_node(
                Some(vgroup),
                NodeFacts::new("view")
                    .with_attr("data-slot", "popover")
                    .with_attr("popover", ""),
            )
            .expect("vpop");
        let vtree = Arc::new(vtree);

        let resolve_v = |set, id| {
            Resolve::run_with_written(
                ResolveInput::new(
                    set,
                    &Facts::in_tree(Arc::clone(&vtree), id),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                )
                .with_ancestor_components(&vert_desc),
            )
            .expect("resolve vertical button")
            .style
        };
        let vf = resolve_v(btn_set, vfirst);
        let vm = resolve_v(btn_set, vmid);
        let vi = resolve_v(icon_btn_set, vicon);
        let vl = resolve_v(btn_set, vlast);
        assert!(lp_px(vf.paint.border_radius.top_left) > 4.0);
        assert!(lp_px(vf.paint.border_radius.bottom_left).abs() < 0.05);
        assert!(lp_px(vm.paint.border_radius.top_left).abs() < 0.05);
        assert!(lp_px(vm.paint.border_radius.bottom_left).abs() < 0.05);
        assert!(vm.layout.border_width.top.to_f64_px().abs() < 0.05);
        assert!(lp_px(vi.paint.border_radius.top_left).abs() < 0.05);
        assert!(lp_px(vi.paint.border_radius.bottom_left).abs() < 0.05);
        assert!(vi.layout.border_width.top.to_f64_px().abs() < 0.05);
        assert!(lp_px(vl.paint.border_radius.top_left).abs() < 0.05);
        assert!(vl.layout.border_width.top.to_f64_px().abs() < 0.05);
        assert!(
            lp_px(vl.paint.border_radius.bottom_left) > 4.0,
            "trailing [popover] sibling must not flatten the last real button's bottom radius"
        );
        assert_eq!(
            vf.layout.width,
            zenui_style::cascade::SizeValue::Auto,
            "vertical ButtonGroup text buttons must resolve w-auto so items-stretch equalizes widths"
        );
        assert!(
            matches!(
                vi.layout.width,
                zenui_style::cascade::SizeValue::Length(LengthPercentage::Px(px))
                    if (px.to_f64_px() - 32.0).abs() < 0.05
            ),
            "vertical ButtonGroup icon buttons must keep fixed square 32px width via :not([data-size^=icon]), got {:?}",
            vi.layout.width
        );

        // 单子项 ButtonGroup 保留四角圆角与全部边框；嵌套 ButtonGroup 自动获得 gap-2 (8px)。
        let mut stree = ElementTree::new();
        let sroot = stree.add_node(None, NodeFacts::new("view")).expect("root");
        let sgroup = stree
            .add_node(
                Some(sroot),
                attach(
                    attach(
                        NodeFacts::new("view")
                            .with_attr("role", "group")
                            .with_attr("data-slot", "button-group")
                            .with_attr("data-orientation", "horizontal"),
                        bg_base,
                    ),
                    bg_horiz,
                ),
            )
            .expect("single group");
        let only_btn = stree
            .add_node(Some(sgroup), make_vbtn())
            .expect("only button");
        let nested_outer = stree
            .add_node(
                Some(sroot),
                attach(
                    attach(
                        NodeFacts::new("view")
                            .with_attr("role", "group")
                            .with_attr("data-slot", "button-group")
                            .with_attr("data-orientation", "horizontal"),
                        bg_base,
                    ),
                    bg_horiz,
                ),
            )
            .expect("nested outer");
        let _nested_inner = stree
            .add_node(
                Some(nested_outer),
                NodeFacts::new("view").with_attr("data-slot", "button-group"),
            )
            .expect("nested inner");
        let stree = Arc::new(stree);
        let only_out = Resolve::run_with_written(
            ResolveInput::new(
                btn_set,
                &Facts::in_tree(Arc::clone(&stree), only_btn),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_components(&group_desc),
        )
        .expect("single button")
        .style;
        assert!(lp_px(only_out.paint.border_radius.top_left) > 4.0);
        assert!(lp_px(only_out.paint.border_radius.top_right) > 4.0);
        assert!(only_out.layout.border_width.left.to_f64_px() >= 1.0);

        let nested_out = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::clone(&stree), nested_outer),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("nested group")
        .style;
        assert!(
            (lp_px(nested_out.layout.column_gap.to_length_percentage()) - 8.0).abs() < 0.05,
            "nested ButtonGroup must resolve gap-2 (8px)"
        );

        // ButtonGroupSeparator 覆盖 bg-input 与高对比度 ButtonBorder。
        let sep_set = Compose::run(
            ComposeInput::new()
                .with_recipe(crate::separator::separator_recipe(
                    SeparatorOrientation::Vertical,
                ))
                .with_recipe(button_group_separator_recipe()),
        )
        .unwrap();
        let sep_facts = attach(
            attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "button-group-separator")
                    .with_attr("data-orientation", "vertical"),
                crate::separator::separator_recipe(SeparatorOrientation::Vertical),
            ),
            button_group_separator_recipe(),
        );
        let sep_out = Resolve::run_with_written(ResolveInput::new(
            sep_set,
            &Facts::standalone(sep_facts.clone()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("button group separator")
        .style;
        assert_eq!(
            sep_out.paint.background_color.0,
            theme.color(ColorToken::Input).expect("input")
        );
        let mut hc_env = env.clone();
        hc_env.forced_colors = zenui_style::cascade::ForcedColorsPref::Active;
        let sep_hc = Resolve::run_with_written(ResolveInput::new(
            sep_set,
            &Facts::standalone(sep_facts),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc button group separator")
        .style;
        assert_eq!(
            sep_hc.paint.background_color,
            hc_env.system_colors.button_border
        );

        // ButtonGroupText 显式采用 border-border 而非 currentColor。
        let text_set =
            Compose::run(ComposeInput::new().with_recipe(button_group_text_recipe())).unwrap();
        let text_out = Resolve::run_with_written(ResolveInput::new(
            text_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "button-group-text"),
                button_group_text_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("button group text")
        .style;
        assert_eq!(
            text_out.paint.border_color.top.0,
            theme.color(ColorToken::Border).expect("border")
        );
    }
}
