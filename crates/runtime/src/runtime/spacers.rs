//! 窗口化 `For` 的上下 spacer：行高换算、创建与高度更新。

use super::*;

/// `row_height × rows` 保持单位不变；定点乘法饱和，极端行数不会回绕。
pub(crate) fn rows_height(row_height: Length, rows: usize) -> Length {
    let factor = i64::try_from(rows).unwrap_or(i64::MAX);
    let fixed = i64::from(row_height.fixed())
        .saturating_mul(factor)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    Length::from_fixed(fixed as i32, row_height.unit())
}

/// 为窗口化 For 创建上下两个零高 spacer；高度由每次刷新按窗口更新。
///
/// spacer 是运行时自有的合成绑定：挂载时写入静态类型化角色 [`Role::Spacer`]
/// 与 CSS `height: 0px` 内联声明，之后高度由 [`set_spacer_height`] 直接写回级联通道。
pub(crate) fn ensure_spacers(
    state: &mut State,
    owner: u32,
    parent: Option<NodeRef>,
) -> (usize, usize) {
    let tree = state.building_tree_key();
    let initial_decls = style_mount::parse_css_inline_value("height", "0px").unwrap_or_default();
    let mut make = || {
        let slot = state.reserve_element(owner);
        let id = state.mint_element_node(slot, owner, parent);
        let (role_part, role, height_part, height) = {
            let table = state.nodes.binding_table_mut(tree);
            (
                table.part_id(BindingPart::Attr("role")),
                table.insert::<Role>(ReadSlot::Static, Some(Role::Spacer), None),
                table.part_id(BindingPart::CssStyle("height")),
                table.insert::<Length>(ReadSlot::Static, Some(Length::px(0.0)), None),
            )
        };
        let aux = state.nodes.reserve_element_aux(AuxSeed {
            attrs: vec![MountedAttr {
                name: "role",
                key: Some(AttrKey::Role),
                binding: Some(role),
                relation_ref: None,
            }],
            class_styles: zenui_view::ClassList::empty(),
            inline_styles: Vec::new(),
            style_set: zenui_style::cascade::StyleSet::EMPTY,
            events: Vec::new(),
            edit: LocalState::None,
            semantics: SnapshotSemantics::new(false, SnapshotActions::default()),
        });
        {
            let list = state.nodes.binding_list_mut(aux.bindings);
            debug_assert!(list.insert(role_part, role).is_none());
            debug_assert!(list.insert(height_part, height).is_none());
        }
        let tag = state.nodes.intern_tag("view");
        state.nodes.place_element_data(
            slot,
            ElementData {
                tag,
                flags: ElementFlags::NONE,
                owner,
                aux,
            },
        );
        state.place_element(
            slot,
            MountedElement {
                id,
                children: Vec::new(),
                element_refs: Vec::new(),
                ref_relations: false,
                active_descendant: None,
                active_descendant_dynamic: false,
            },
        );
        state.set_element_dynamic_css_styles(
            slot,
            vec![style_mount::MountedCssStyle {
                property: "height",
                binding: height,
                kind: style_mount::CssStyleKind::Length,
                decls: initial_decls.clone(),
            }],
        );
        slot
    };
    (make(), make())
}

/// 更新 spacer 的已提交高度；数量和单位一起保留，em 在场景里按最终字号解析。
pub(crate) fn set_spacer_height(state: &mut State, spacer: usize, rows: usize, row_height: Length) {
    let height = rows_height(row_height, rows);
    let Some(binding) = state
        .element_dynamic_css_styles(spacer)
        .iter()
        .find(|style| style.property == "height")
        .map(|style| style.binding)
    else {
        return;
    };
    let Some(tree) = state.element_tree(spacer) else {
        return;
    };
    let (changed, old) = {
        let Some(slot) = state
            .nodes
            .binding_table_mut(tree)
            .slot_mut::<Length>(binding)
        else {
            return;
        };
        let changed = slot.current != Some(height);
        let old = slot.current;
        slot.current = Some(height);
        slot.fault = None;
        (changed, old)
    };
    if changed {
        if let Ok(decls) = style_mount::parse_css_inline_value("height", &height.to_css_value())
            && let Some(list) = state.dynamic_css_styles.get_mut(&spacer)
            && let Some(entry) = list.iter_mut().find(|s| s.property == "height")
        {
            entry.decls = decls;
        }
        let node = state.elements[spacer].id.node();
        state.record_binding_patch(
            tree,
            node,
            BindingPart::CssStyle("height"),
            old,
            Some(height),
            None,
        );
        state.mark_element_changed(spacer);
    }
}
