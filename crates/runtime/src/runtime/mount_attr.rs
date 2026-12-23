//! 元素挂载时登记数据、语义与引用关系属性。

use super::*;

/// 登记一条已挂载属性；同名属性以最后一个声明为准。
///
/// 先归还被替换的绑定槽，保证元素分配的每个槽都在它的绑定列表里。
/// 语义属性使用 canonical 名称，因此 `label` 与 `aria:label`、`pressed`
/// 与 `aria:pressed` 各自落到同一个槽。
pub(crate) fn push_mounted_attr(
    state: &mut State,
    tree: TreeKey,
    attrs: &mut Vec<MountedAttr>,
    bindings: &mut Vec<(PartId, BindingRef)>,
    name: &'static str,
    key: Option<AttrKey>,
    binding: (PartId, BindingRef),
) {
    let (part, binding) = binding;
    if let Some(index) = attrs.iter().position(|attr| attr.name == name) {
        let replaced = attrs.remove(index);
        bindings.retain(|(item, _)| *item != part);
        if let Some(replaced_binding) = replaced.binding {
            state.nodes.release_binding(tree, replaced_binding);
        }
    }
    attrs.push(MountedAttr {
        name,
        key,
        binding: Some(binding),
        relation_refs: Vec::new(),
    });
    bindings.push((part, binding));
}

/// 登记一条引用关系属性；同名属性以最后一个声明为准。
///
/// 关系属性没有绑定槽：目标在快照构建时按引用当前绑定解析。被替换的
/// 旧属性若仍持有绑定槽（防御性兼容手工计划），立即归还。
pub(crate) fn push_relation_attr(
    state: &mut State,
    tree: TreeKey,
    attrs: &mut Vec<MountedAttr>,
    bindings: &mut Vec<(PartId, BindingRef)>,
    name: &'static str,
    key: AttrKey,
    references: Vec<zenui_view::ElementRefId>,
) {
    if let Some(index) = attrs.iter().position(|attr| attr.name == name) {
        let replaced = attrs.remove(index);
        if let Some(binding) = replaced.binding {
            bindings.retain(|(_, item)| *item != binding);
            state.nodes.release_binding(tree, binding);
        }
    }
    attrs.push(MountedAttr {
        name,
        key: Some(key),
        binding: None,
        relation_refs: references,
    });
}
