//! shadcn `--base ui-sdk`（nova 风格）的 `Label` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/label.tsx` 与 `style-nova.css`（`.cn-label`）：
//! - 发布 `data-slot="label"`，采用 `flex items-center gap-2 text-sm leading-none font-medium select-none`；
//! - 自动响应祖先 `group` 的 `data-disabled="true"` / 布尔 `data-disabled=""`（`pointer-events-none` +
//!   `opacity-50`）以及前驱 `peer` 控件的 `:disabled`、`data-disabled="true"` 与布尔 `data-disabled=""`
//!   状态（`cursor-not-allowed` + `opacity-50`）；
//! - 配合 `ref` 与目标控件的 `labelled-by={label_ref}` 即可建立完整无障碍标签关系。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `Label` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn label_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex items-center select-none gap-2 text-sm leading-none font-medium group-data-[disabled=true]:pointer-events-none group-data-[disabled=true]:opacity-50 group-data-[disabled=]:pointer-events-none group-data-[disabled=]:opacity-50 peer-disabled:cursor-not-allowed peer-disabled:opacity-50 peer-data-[disabled=true]:cursor-not-allowed peer-data-[disabled=true]:opacity-50 peer-data-[disabled=]:cursor-not-allowed peer-data-[disabled=]:opacity-50"
    )
}

/// shadcn nova 皮肤的 `Label` 部件。
#[component(root = ::zenui_runtime)]
pub fn Label(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "label"))
        .sheet(label_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        Compose, ComposeInput, CursorVal, ElementTree, Environment, Facts, Inherited, NodeFacts,
        PointerEventsVal, PseudoStateFlags, Resolve, ResolveInput, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::label_recipe;

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn label_facts() -> NodeFacts {
        let mut f = NodeFacts::new("view").with_attr("data-slot", "label");
        for &tok in label_recipe().tokens().unwrap_or(&[]) {
            f = f.with_class(tok);
        }
        f
    }

    #[test]
    fn label_responds_to_group_disabled_and_peer_disabled() {
        assert!(label_recipe().is_compiled());
        let env = themed_env(Theme::light());
        let set = Compose::run(ComposeInput::new().with_recipe(label_recipe())).unwrap();

        let idle = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(label_facts()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("idle label")
        .style;
        assert!((idle.paint.opacity.to_f64() - 1.0).abs() < 1e-4);
        assert_eq!(idle.props.pointer_events, PointerEventsVal::Auto);

        for (attr_val, should_dim) in [("true", true), ("", true), ("false", false)] {
            let mut group_tree = ElementTree::new();
            let group = group_tree
                .add_node(
                    None,
                    NodeFacts::new("view")
                        .with_class("group")
                        .with_attr("data-disabled", attr_val),
                )
                .expect("group");
            let label_in_group = group_tree
                .add_node(Some(group), label_facts())
                .expect("label");
            let group_tree = Arc::new(group_tree);
            let resolved = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::in_tree(Arc::clone(&group_tree), label_in_group),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("group disabled")
            .style;
            if should_dim {
                assert!(
                    (resolved.paint.opacity.to_f64() - 0.5).abs() < 1e-4,
                    "group data-disabled={attr_val:?} must dim label"
                );
                assert_eq!(resolved.props.pointer_events, PointerEventsVal::None);
            } else {
                assert!(
                    (resolved.paint.opacity.to_f64() - 1.0).abs() < 1e-4,
                    "group data-disabled={attr_val:?} must keep label enabled"
                );
                assert_eq!(resolved.props.pointer_events, PointerEventsVal::Auto);
            }
        }

        let mut peer_tree = ElementTree::new();
        let parent = peer_tree
            .add_node(None, NodeFacts::new("view"))
            .expect("parent");
        let _peer = peer_tree
            .add_node(
                Some(parent),
                NodeFacts::new("button")
                    .with_class("peer")
                    .with_states(PseudoStateFlags::DISABLED),
            )
            .expect("peer");
        let label_after_peer = peer_tree
            .add_node(Some(parent), label_facts())
            .expect("label");
        let peer_tree = Arc::new(peer_tree);
        let peer_disabled = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::in_tree(Arc::clone(&peer_tree), label_after_peer),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("peer disabled")
        .style;
        assert!((peer_disabled.paint.opacity.to_f64() - 0.5).abs() < 1e-4);
        assert_eq!(peer_disabled.props.cursor, CursorVal::NotAllowed);

        for (attr_val, should_dim) in [("true", true), ("", true), ("false", false)] {
            let mut data_peer_tree = ElementTree::new();
            let data_parent = data_peer_tree
                .add_node(None, NodeFacts::new("view"))
                .expect("parent");
            let _data_peer = data_peer_tree
                .add_node(
                    Some(data_parent),
                    NodeFacts::new("button")
                        .with_class("peer")
                        .with_attr("data-disabled", attr_val),
                )
                .expect("data-disabled peer");
            let label_after_data_peer = data_peer_tree
                .add_node(Some(data_parent), label_facts())
                .expect("label");
            let data_peer_tree = Arc::new(data_peer_tree);
            let peer_data_disabled = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::in_tree(Arc::clone(&data_peer_tree), label_after_data_peer),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("peer data-disabled")
            .style;
            if should_dim {
                assert!(
                    (peer_data_disabled.paint.opacity.to_f64() - 0.5).abs() < 1e-4,
                    "peer data-disabled={attr_val:?} must dim label"
                );
                assert_eq!(peer_data_disabled.props.cursor, CursorVal::NotAllowed);
            } else {
                assert!(
                    (peer_data_disabled.paint.opacity.to_f64() - 1.0).abs() < 1e-4,
                    "peer data-disabled={attr_val:?} must keep label enabled"
                );
                assert_ne!(peer_data_disabled.props.cursor, CursorVal::NotAllowed);
            }
        }
    }
}
