//! 元素属性、样式、事件、绑定表与语义的只读访问器。

use super::*;
use crate::text_edit::EditorConfig;

impl State {
    pub(crate) fn element_tag(&self, element: usize) -> &'static str {
        self.element_tag_opt(element)
            .expect("a mounted element has a tag")
    }

    pub(crate) fn element_tag_opt(&self, element: usize) -> Option<&'static str> {
        let payload = self.element_payload(element)?;
        self.nodes
            .element_data(payload)
            .map(|data| self.nodes.tag(data.tag))
    }

    pub(crate) fn element_owner(&self, element: usize) -> u32 {
        self.element_data(element).owner
    }

    pub(crate) fn element_aux(&self, element: usize) -> AuxHandles {
        self.element_data(element).aux
    }

    pub(crate) fn element_aux_opt(&self, element: usize) -> Option<AuxHandles> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        self.nodes
            .element_data(slot.payload as usize)
            .map(|data| data.aux)
    }

    /// 元素是否声明了引用关系目标；这类元素在快照构建时不走干净子树复用，
    /// 因为目标可以在元素之外挂载或卸载。
    pub(crate) fn element_has_ref_relations(&self, element: usize) -> bool {
        self.elements
            .get(element)
            .is_some_and(|element| element.ref_relations)
    }

    pub(crate) fn element_attrs(&self, element: usize) -> &[MountedAttr] {
        self.nodes.attrs(self.element_aux(element).attrs)
    }

    pub(crate) fn element_attrs_mut(&mut self, element: usize) -> &mut Vec<MountedAttr> {
        let aux = self.element_aux(element);
        self.nodes.attrs_mut(aux.attrs)
    }

    pub(crate) fn element_class_styles(&self, element: usize) -> &[zenui_style::StyleDeclaration] {
        self.nodes
            .class_styles(self.element_aux(element).class_styles)
    }

    /// 元素 class 声明的存储句柄；快照与 arena 共享同一份列表，不复制内容。
    pub(crate) fn element_class_styles_list(&self, element: usize) -> zenui_style::StyleList {
        self.nodes
            .aux
            .class_styles
            .get(self.element_aux(element).class_styles.raw())
            .cloned()
            .unwrap_or_default()
    }

    /// 元素挂载时合成的样式集句柄；快照构建直接复制它。
    pub(crate) fn element_style_set(&self, element: usize) -> zenui_style::cascade::StyleSet {
        self.element_aux(element).style_set
    }

    pub(crate) fn element_inline_styles(&self, element: usize) -> &[MountedInlineStyle] {
        self.nodes
            .inline_styles(self.element_aux(element).inline_styles)
    }

    pub(crate) fn element_inline_styles_mut(
        &mut self,
        element: usize,
    ) -> &mut Vec<MountedInlineStyle> {
        let aux = self.element_aux(element);
        self.nodes.inline_styles_mut(aux.inline_styles)
    }

    pub(crate) fn element_events(&self, element: usize) -> &[usize] {
        self.nodes.events(self.element_aux(element).events)
    }

    pub(crate) fn element_local(&self, element: usize) -> &LocalState {
        self.nodes.edit(self.element_aux(element).edit)
    }

    pub(crate) fn element_local_mut(&mut self, element: usize) -> &mut LocalState {
        let aux = self.element_aux(element);
        self.nodes.edit_mut(aux.edit)
    }

    pub(crate) fn element_semantics(&self, element: usize) -> SnapshotSemantics {
        self.nodes.semantics(self.element_aux(element).semantics)
    }

    /// 已提交的辅助技术名称。
    ///
    /// `label` 与旧名 `aria:label` 在挂载时落到同一个 canonical 语义键；
    /// 语义属性不进入快照属性列表，这里直接读绑定槽。
    pub(crate) fn element_label_text(&self, element: usize) -> Option<&str> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.key == Some(AttrKey::Label))
            .and_then(|attr| attr.binding)?;
        self.element_binding_table(element)?.text_current(binding)
    }

    /// 已提交的文本属性；`type` 等标记只读取当前值。
    pub(crate) fn element_attr_text(&self, element: usize, name: &str) -> Option<&str> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == name)
            .and_then(|attr| attr.binding)?;
        self.element_binding_table(element)?.text_current(binding)
    }

    /// 挂载期属性列表里的已提交文本属性。
    ///
    /// 元素的 aux 在语义构建之后才就位；挂载期需要按本轮收集的属性判断
    /// 声明式语义时读这份列表。
    pub(crate) fn mounted_attr_text<'a>(
        &'a self,
        tree: TreeKey,
        attrs: &'a [MountedAttr],
        name: &str,
    ) -> Option<&'a str> {
        let binding = attrs
            .iter()
            .find(|attr| attr.name == name)
            .and_then(|attr| attr.binding)?;
        self.nodes.binding_table(tree)?.text_current(binding)
    }

    /// 已提交的布尔数据属性。
    pub(crate) fn element_attr_bool(&self, element: usize, name: &str) -> Option<bool> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == name)
            .and_then(|attr| attr.binding)?;
        self.element_binding_table(element)?.bool_current(binding)
    }

    /// 文本输入当前的编辑器配置。
    ///
    /// 配置来自已提交的数据与语义属性；值阶段每次刷新后重新读取，绑定驱动
    /// 的 `multiline`、`read-only` 与 `max-length` 因此在下一帧生效。非文本
    /// 输入返回默认配置，调用方只对文本输入使用它。
    pub(crate) fn editor_config(&self, element: usize) -> EditorConfig {
        let read_only = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.key == Some(AttrKey::ReadOnly))
            .and_then(|attr| attr.binding)
            .and_then(|binding| self.element_binding_table(element)?.bool_current(binding))
            .unwrap_or(false);
        EditorConfig {
            multiline: self
                .element_attr_bool(element, "multiline")
                .unwrap_or(false),
            max_length: self
                .element_attr_text(element, "max-length")
                .and_then(|text| text.parse().ok()),
            read_only,
        }
    }

    /// 元素所属树的绑定表；元素已释放时返回 `None`。
    pub(crate) fn element_binding_table(&self, element: usize) -> Option<&BindingTable> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.binding_table(self.nodes.tree_of(node)?)
    }

    /// 元素所属的 arena 树键。
    pub(crate) fn element_tree(&self, element: usize) -> Option<TreeKey> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.tree_of(node)
    }

    /// 引用关系目标，仅在同一棵树内发布。
    ///
    /// 关系语义属于一个已提交界面；跨窗口/跨树的引用不发布，避免消费者在
    /// 自己的快照里找不到目标。
    pub(crate) fn relation_target_in_tree(
        &self,
        reference: zenui_view::ElementRefId,
        element: usize,
    ) -> Option<NodeId> {
        let target = self.resolve_element_ref_node(reference)?;
        let target_element = self.element_slot(target)?;
        (self.element_tree(element) == self.element_tree(target_element)).then_some(target)
    }
}
