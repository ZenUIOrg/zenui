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

    /// 更新已挂载元素的样式集句柄（供动态 `class={expr}` 刷新使用）。
    pub(crate) fn set_element_style_set(
        &mut self,
        element: usize,
        style_set: zenui_style::cascade::StyleSet,
    ) {
        if let Some(payload) = self.element_payload(element)
            && let Some(data) = self.nodes.element_data_mut(payload)
        {
            data.aux.style_set = style_set;
        }
    }

    /// 读取元素的动态 `class={expr}` 挂载状态（稀疏存储，静态元素返回 `None`）。
    pub(crate) fn element_dynamic_class(
        &self,
        element: usize,
    ) -> Option<&style_mount::DynamicClassState> {
        self.dynamic_classes.get(&element)
    }

    /// 登记元素的动态 `class={expr}` 挂载状态。
    pub(crate) fn set_element_dynamic_class(
        &mut self,
        element: usize,
        state: style_mount::DynamicClassState,
    ) {
        self.dynamic_classes.insert(element, state);
    }

    pub(crate) fn element_dynamic_css_styles(
        &self,
        element: usize,
    ) -> &[style_mount::MountedCssStyle] {
        self.dynamic_css_styles
            .get(&element)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn set_element_dynamic_css_styles(
        &mut self,
        element: usize,
        styles: Vec<style_mount::MountedCssStyle>,
    ) {
        if styles.is_empty() {
            self.dynamic_css_styles.remove(&element);
        } else {
            self.dynamic_css_styles.insert(element, styles);
        }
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

impl AuxArenas {
    pub(super) const fn new() -> Self {
        Self {
            attrs: Pool::new(),
            class_styles: Pool::new(),
            inline_styles: Pool::new(),
            events: Pool::new(),
            edits: Pool::new(),
            binding_lists: Pool::new(),
            semantics: Pool::new(),
        }
    }

    pub(super) fn reserve(&mut self, seed: AuxSeed) -> AuxHandles {
        AuxHandles {
            attrs: AttrListId::from_raw(self.attrs.reserve(seed.attrs)),
            class_styles: StyleListId::from_raw(
                self.class_styles
                    .reserve(seed.class_styles.into_style_list()),
            ),
            inline_styles: StyleListId::from_raw(self.inline_styles.reserve(seed.inline_styles)),
            style_set: seed.style_set,
            events: EventListId::from_raw(self.events.reserve(seed.events)),
            edit: EditStateId::from_raw(self.edits.reserve(seed.edit)),
            bindings: BindingListId::from_raw(self.binding_lists.reserve(BindingList::default())),
            semantics: SemanticsId::from_raw(self.semantics.reserve(seed.semantics)),
        }
    }

    pub(super) fn release(&mut self, handles: AuxHandles) {
        self.attrs.release(handles.attrs.raw());
        self.class_styles.release(handles.class_styles.raw());
        self.inline_styles.release(handles.inline_styles.raw());
        self.events.release(handles.events.raw());
        self.edits.release(handles.edit.raw());
        self.binding_lists.release(handles.bindings.raw());
        self.semantics.release(handles.semantics.raw());
    }

    pub(super) fn live(&self) -> usize {
        self.attrs.live()
            + self.class_styles.live()
            + self.inline_styles.live()
            + self.events.live()
            + self.edits.live()
            + self.binding_lists.live()
            + self.semantics.live()
    }

    /// live 辅助列表的堆字节；class 样式切片是进程级静态数据，只计句柄。
    pub(super) fn memory_bytes(&self) -> usize {
        let attrs: usize = self
            .attrs
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedAttr>>()
                    + list.capacity() * std::mem::size_of::<MountedAttr>()
            })
            .sum();
        let class_styles = self.class_styles.live()
            * std::mem::size_of::<&'static [zenui_style::StyleDeclaration]>();
        let inline_styles: usize = self
            .inline_styles
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedInlineStyle>>()
                    + list.capacity() * std::mem::size_of::<MountedInlineStyle>()
            })
            .sum();
        let events: usize = self
            .events
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<usize>>() + list.capacity() * std::mem::size_of::<usize>()
            })
            .sum();
        let edits: usize = self
            .edits
            .live_values()
            .map(|local| {
                std::mem::size_of::<LocalState>()
                    + match local {
                        LocalState::TextInput(editor) => {
                            editor.value.capacity()
                                + editor.history.undo_bytes
                                + editor.history.redo_bytes
                        }
                        LocalState::None | LocalState::Checkbox { .. } => 0,
                    }
            })
            .sum();
        let binding_lists: usize = self
            .binding_lists
            .live_values()
            .map(crate::node::BindingList::heap_bytes)
            .sum();
        let semantics = self.semantics.live() * std::mem::size_of::<SnapshotSemantics>();
        attrs + class_styles + inline_styles + events + edits + binding_lists + semantics
    }

    pub(super) fn storage_slots(&self) -> usize {
        self.attrs.storage_len()
            + self.class_styles.storage_len()
            + self.inline_styles.storage_len()
            + self.events.storage_len()
            + self.edits.storage_len()
            + self.binding_lists.storage_len()
            + self.semantics.storage_len()
    }
}
