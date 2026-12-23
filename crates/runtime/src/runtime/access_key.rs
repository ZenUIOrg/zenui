//! runtime `access_key` 子模块。
//!
//! Alt 助记符解析：在 topmost 模态作用域（没有模态时整棵树）的已提交挂载
//! 树里按前序查找第一个声明该键的可用元素。冲突规则是显式的前序注册顺序：
//! 第一个元素拥有该键；同键的后续声明仍可被 UIA 读取，但不会被激活。
//!
//! 解析只读挂载状态与已提交属性。禁用元素的整棵子树、关闭的 overlay 子树
//! 与模态背景都不参与；助记符不来自标签文本的推导，只来自显式的
//! `access-key` 数据属性。

use super::*;

impl Runtime {
    /// Alt+字符的一层默认：在命中树的活动焦点作用域内解析并激活。
    ///
    /// 返回 `Some(finalized)` 表示命中并已经路由了一次 click；`None` 表示
    /// 没有命中，调用方继续普通 keydown 默认。repeat、Ctrl+Alt 与普通字符
    /// 的拒绝在调用方完成，这里只处理已经确认的助记符。
    pub(super) fn access_key_default(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        character: char,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let tree = hit
            .and_then(|element| with_state(|state| state.tree_for_element(element)))
            .or_else(|| window.map(|window| TreeSlot::Window(window.key)));
        let Some(tree) = tree else {
            return Ok(None);
        };
        let Some(element) = with_state(|state| state.access_key_target(tree, character)) else {
            return Ok(None);
        };
        let (activated, finalized) = self.activate_element(element, EventSource::Keyboard)?;
        report.absorb(activated);
        Ok(Some(finalized))
    }
}

impl State {
    /// `tree` 的活动焦点作用域内第一个声明 `character` 的可用元素。
    ///
    /// topmost 模态作用域存在时只在作用域内查找，背景元素因此不可达；
    /// 没有模态时按整棵树的前序查找。返回值是元素槽位，调用方负责把它
    /// 路由成一次普通的 click 激活。
    pub(super) fn access_key_target(&self, tree: TreeSlot, character: char) -> Option<usize> {
        let mounted = self.tree(tree)?;
        let mut found = None;
        match self.topmost_modal_root(tree) {
            Some((root, _)) => {
                collect_from_element(self, root, character, &mut found);
            }
            None => {
                collect_from_nodes(self, &mounted.nodes, character, &mut found);
            }
        }
        found
    }

    /// 已提交 `access-key` 的规范化值；缺失、未绑定或不是单个字符时为 `None`。
    pub(super) fn element_access_key(&self, element: usize) -> Option<char> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.key == Some(AttrKey::AccessKey))
            .and_then(|attr| attr.binding)?;
        let value = self.element_binding_table(element)?.text_current(binding)?;
        access_key_character(value)
    }
}

/// 从作用域根开始的前序查找；返回是否已经找到。
fn collect_from_element(
    state: &State,
    element: usize,
    character: char,
    found: &mut Option<usize>,
) -> bool {
    // 禁用（含 `aria-disabled`）容器让整棵子树退出助记符激活；关闭的
    // overlay 子树不进入场景，也不参与助记符。
    if state.element_is_disabled(element) || state.element_is_aria_disabled(element) {
        return false;
    }
    if state.element_tag(element) == "overlay"
        && state.element_attr_bool(element, "open") == Some(false)
    {
        return false;
    }
    if state
        .element_access_key(element)
        .is_some_and(|declared| access_key_matches(declared, character))
    {
        *found = Some(element);
        return true;
    }
    collect_from_nodes(state, &state.elements[element].children, character, found)
}

/// 已提交挂载节点序列的前序查找；结构节点透明，活动分支与业务顺序优先。
fn collect_from_nodes(
    state: &State,
    nodes: &[MountedNode],
    character: char,
    found: &mut Option<usize>,
) -> bool {
    for node in nodes {
        let stop =
            match node {
                MountedNode::Text(_) => false,
                MountedNode::Element(id) => collect_from_element(state, *id, character, found),
                MountedNode::Component(id) => {
                    collect_from_nodes(state, &state.components[*id].children, character, found)
                }
                MountedNode::Show(payload) => state
                    .nodes
                    .show(*payload)
                    .active
                    .as_ref()
                    .is_some_and(|branch| {
                        collect_from_nodes(state, &branch.children, character, found)
                    }),
                MountedNode::For(payload) => {
                    let for_node = state.nodes.for_node(*payload);
                    for key in &for_node.order {
                        if let Some(item) = for_node.items.get(key)
                            && collect_from_nodes(state, &item.children, character, found)
                        {
                            return true;
                        }
                    }
                    false
                }
            };
        if stop {
            return true;
        }
    }
    false
}
