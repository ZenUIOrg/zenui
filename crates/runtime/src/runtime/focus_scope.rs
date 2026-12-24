//! runtime `focus_scope` 子模块。
//!
//! 焦点作用域：模态根的已提交投影、topmost 作用域内的 Tab 顺序、背景 inert、
//! 打开/关闭时的焦点保存与恢复，以及动态 active descendant。
//!
//! 作用域由类型化语义声明：`role="dialog"`/`role="alertdialog"` 加
//! `modal={true}`。运行时只读已提交语义，不从标签或字符串推断。

use super::*;

impl State {
    /// 一棵树里活动的模态作用域根，按前序排列；最后一个是 topmost。
    ///
    /// 缓存以树的已提交 revision 为键。`revision` 只在该树的可见呈现
    /// （结构、属性、语义或焦点）变化时推进；`take_tree` 在刷新期间移除
    /// 缓存，槽位复用不会让旧根命中新元素。
    pub(super) fn modal_roots(&self, key: TreeSlot) -> Vec<(usize, NodeId, ModalMode)> {
        if self.modal_elements.is_empty() {
            return Vec::new();
        }
        let Some(revision) = self.tree(key).map(|tree| tree.revision) else {
            return Vec::new();
        };
        if let Some(cached) = self.modal_cache.borrow().get(&key)
            && cached.revision == revision
        {
            return cached.roots.clone();
        }
        let has_in_tree = self
            .modal_elements
            .iter()
            .any(|slot| self.tree_for_element(*slot) == Some(key));
        let roots = if has_in_tree {
            self.compute_modal_roots(key)
        } else {
            Vec::new()
        };
        self.modal_cache.borrow_mut().insert(
            key,
            ModalRootCache {
                revision,
                roots: roots.clone(),
            },
        );
        roots
    }

    fn compute_modal_roots(&self, key: TreeSlot) -> Vec<(usize, NodeId, ModalMode)> {
        let Some(tree) = self.tree(key) else {
            return Vec::new();
        };
        let mut roots = Vec::new();
        collect_modal_roots(self, &tree.nodes, &mut roots);
        roots
    }

    /// 当前 topmost 焦点模态作用域根（`Full` 或 `TrapFocus`）；没有活动作用域时为 `None`。
    pub(super) fn topmost_focus_modal_root(&self, key: TreeSlot) -> Option<(usize, NodeId)> {
        self.modal_roots(key)
            .into_iter()
            .rev()
            .find(|(_, _, mode)| matches!(mode, ModalMode::Full | ModalMode::TrapFocus))
            .map(|(slot, id, _)| (slot, id))
    }

    /// 当前 topmost 指针模态作用域根（`Full` 或 `Pointer`）；没有活动作用域时为 `None`。
    pub(super) fn topmost_pointer_modal_root(&self, key: TreeSlot) -> Option<(usize, NodeId)> {
        self.modal_roots(key)
            .into_iter()
            .rev()
            .find(|(_, _, mode)| matches!(mode, ModalMode::Full | ModalMode::Pointer))
            .map(|(slot, id, _)| (slot, id))
    }

    /// 当前 topmost 模态作用域根（含 `Full`/`TrapFocus`/`Pointer`）；兼容现有查询入口。
    pub(super) fn topmost_modal_root(&self, key: TreeSlot) -> Option<(usize, NodeId)> {
        self.modal_roots(key)
            .last()
            .map(|(slot, id, _)| (*slot, *id))
    }

    /// 元素自身或任一祖先声明了通用 `inert` 属性（沿父链零堆分配直走）。
    pub(super) fn element_has_inert_ancestor(&self, element: usize) -> bool {
        self.element_or_ancestor_has_bool_attr(element, "inert")
    }

    /// 元素自身或任一祖先声明了 `persistent` 属性（豁免模态背景惰性，如 Toast 层）。
    pub(super) fn element_has_persistent_ancestor(&self, element: usize) -> bool {
        self.element_or_ancestor_has_bool_attr(element, "persistent")
    }

    fn element_or_ancestor_has_bool_attr(&self, element: usize, attr: &'static str) -> bool {
        let Some(held) = self.elements.get(element) else {
            return false;
        };
        let mut node = held.id.node();
        loop {
            let Ok(slot) = self.nodes.get(node) else {
                return false;
            };
            if slot.kind == Some(NodeKindTag::Element) {
                let elem_slot = slot.payload as usize;
                if self
                    .elements
                    .get(elem_slot)
                    .is_some_and(|e| e.id.node() == node)
                    && self.element_attr_bool(elem_slot, attr) == Some(true)
                {
                    return true;
                }
            }
            let Some(parent) = slot.parent else {
                return false;
            };
            node = parent;
        }
    }

    /// 元素是否处于惰性状态（通用 `inert` 或位于 `Full` 模态作用域之外且非 `persistent`）。
    ///
    /// - 显式 `inert` 子树对所有交互（焦点、键盘、指针、UIA）一概阻断；
    /// - `persistent` 子树（如持久提示层）豁免模态遮蔽；
    /// - `modal="trap-focus"` 只锁焦点遍历，不阻断外部指针点击；
    /// - `modal="pointer"` 只阻断外部指针/滚轮，由 [`Self::element_is_inert_for_pointer`] 执行。
    pub(super) fn element_is_inert(&self, element: usize) -> bool {
        if self.element_has_inert_ancestor(element) {
            return true;
        }
        if self.element_has_persistent_ancestor(element) {
            return false;
        }
        let Some(key) = self.tree_for_element(element) else {
            return false;
        };
        let roots = self.modal_roots(key);
        let Some(full_idx) = roots
            .iter()
            .rposition(|(_, _, mode)| *mode == ModalMode::Full)
        else {
            return false;
        };
        // 元素位于 topmost `Full` 模态根或其之上的更高层模态浮层（例如弹在 `Full` 对话框
        // 之上的 `Pointer`/`TrapFocus` portal）内部时保持活跃，其余背景一律视为 inert。
        !roots[full_idx..]
            .iter()
            .any(|(root, _, _)| self.element_is_in_subtree(element, *root))
    }

    /// 元素是否对指针与滚轮输入惰性（通用 `inert` 或位于 `Full` / `Pointer` 模态之外且非 `persistent`）。
    pub(super) fn element_is_inert_for_pointer(&self, element: usize) -> bool {
        if self.element_has_inert_ancestor(element) {
            return true;
        }
        if self.element_has_persistent_ancestor(element) {
            return false;
        }
        let Some(key) = self.tree_for_element(element) else {
            return false;
        };
        let roots = self.modal_roots(key);
        let Some(ptr_idx) = roots
            .iter()
            .rposition(|(_, _, mode)| matches!(mode, ModalMode::Full | ModalMode::Pointer))
        else {
            return false;
        };
        // 与 `element_is_inert` 对称：位于 topmost `Full`/`Pointer` 模态或其之上的更高层模态浮层
        // （例如弹在 `Full`/`Pointer` 之上的 `TrapFocus` portal）内部时保持可交互。
        !roots[ptr_idx..]
            .iter()
            .any(|(root, _, _)| self.element_is_in_subtree(element, *root))
    }

    /// `element` 是否等于 `root` 或在它的子树里；两者必须都已挂载。
    pub(super) fn element_is_in_subtree(&self, element: usize, root: usize) -> bool {
        let mut node = self.elements[element].id.node();
        loop {
            let Ok(slot) = self.nodes.get(node) else {
                return false;
            };
            if slot.kind == Some(NodeKindTag::Element) {
                // 同一个槽位可能已被复用；只有身份仍匹配的祖先才算路径。
                if slot.payload as usize == root
                    && self
                        .elements
                        .get(root)
                        .is_some_and(|held| held.id.node() == node)
                {
                    return true;
                }
            }
            let Some(parent) = slot.parent else {
                return false;
            };
            node = parent;
        }
    }

    /// 焦点结算的有效目标集合：topmost 模态作用域内全部可聚焦元素，
    /// 没有作用域时是整棵树。包含 `tab-index` 为负的元素：它们可被程序化
    /// 聚焦，只是不参与 Tab 遍历。
    pub(super) fn focus_candidates(&self, key: TreeSlot) -> Vec<usize> {
        let mut order = Vec::new();
        match self.topmost_focus_modal_root(key) {
            Some((root, _)) => collect_focusable_from(self, root, &mut order),
            None => {
                if let Some(tree) = self.tree(key) {
                    super::observe::collect_focusable(self, &tree.nodes, &mut order);
                }
            }
        }
        order
    }

    /// Tab/Shift+Tab 的顺序：作用域内可聚焦元素，按 `tab-index` 排序。
    ///
    /// 正数排在自然顺序之前并按数值升序；`0`、缺失或无法解析的值保持
    /// 自然顺序；负数（或布尔 `false`）跳过 Tab，但仍可程序化聚焦。
    pub(super) fn focus_order(&self, key: TreeSlot) -> Vec<usize> {
        let mut entries: Vec<(usize, Option<i32>, usize)> = Vec::new();
        // 关闭 overlay 的子树不在场景、命中或 UIA 里，也不能被 Tab 到达；
        // 但已提交焦点保留在隐藏元素上时，结算不应据此猜测替代目标。
        for (document_index, element) in self
            .focus_candidates(key)
            .into_iter()
            .filter(|element| self.element_is_effectively_open(*element))
            .enumerate()
        {
            match self.element_tab_index(element) {
                Some(value) if value < 0 => {}
                Some(value) if value > 0 => {
                    entries.push((element, Some(value), document_index));
                }
                _ => entries.push((element, None, document_index)),
            }
        }
        entries.sort_by(|left, right| match (left.1, right.1) {
            (Some(left_value), Some(right_value)) => {
                left_value.cmp(&right_value).then(left.2.cmp(&right.2))
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.2.cmp(&right.2),
        });
        entries.into_iter().map(|(element, _, _)| element).collect()
    }

    /// 已提交的 `tab-index`：布尔直接表示是否进入 Tab；文本按整数解析。
    ///
    /// 无声明或无法解析时返回 `None`，表示自然顺序。
    pub(super) fn element_tab_index(&self, element: usize) -> Option<i32> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.key == Some(AttrKey::TabIndex))
            .and_then(|attr| attr.binding)?;
        let table = self.element_binding_table(element)?;
        if table.is_bool(binding) {
            return table
                .bool_current(binding)
                .map(|enabled| if enabled { 0 } else { -1 });
        }
        let text = table.text_current(binding)?;
        text.trim().parse::<i32>().ok()
    }

    /// 元素已提交的类型化语义角色（`role="..."`）。
    pub(super) fn element_role(&self, element: usize) -> Option<zenui_style::vocabulary::Role> {
        let table = self.element_binding_table(element)?;
        let mut role = None;
        for attr in self.element_attrs(element) {
            if attr.key == Some(AttrKey::Role)
                && let Some(binding) = attr.binding
                && table.is_role(binding)
            {
                role = table.role_current(binding);
            }
        }
        role
    }

    /// 原生 `<button>` 或显式 `role="button"`（且未被 `role="link"` 覆写）的按钮类元素。
    pub(super) fn is_button_role(&self, element: usize) -> bool {
        let role = self.element_role(element);
        role != Some(zenui_style::vocabulary::Role::Link)
            && (self.element_tag(element) == "button"
                || role == Some(zenui_style::vocabulary::Role::Button))
    }

    /// 显式 `role="link"` 的链接元素（仅 Enter 激活，Space 留给滚动）。
    pub(super) fn is_link_role(&self, element: usize) -> bool {
        self.element_role(element) == Some(zenui_style::vocabulary::Role::Link)
    }

    /// 元素是否声明了 `aria-disabled="true"`（语义禁用但保留焦点与悬停）。
    pub(super) fn element_is_aria_disabled(&self, element: usize) -> bool {
        let Some(table) = self.element_binding_table(element) else {
            return false;
        };
        let mut active = false;
        for attr in self.element_attrs(element) {
            if attr.key != Some(AttrKey::AriaDisabled) {
                continue;
            }
            let Some(binding) = attr.binding else {
                continue;
            };
            if table.is_bool(binding) {
                active = table.bool_current(binding) == Some(true);
            } else if table.is_text(binding) {
                active = table
                    .text_current(binding)
                    .is_some_and(|text| text.eq_ignore_ascii_case("true"));
            }
        }
        active
    }

    /// 自身或任一祖先原生 `disabled` 或语义 `aria-disabled`：阻断 click/tap/change/助记符/键盘激活，
    /// 但 `aria-disabled` 仍保留可聚焦性、指针 hover/enter/leave 与方向键导航（如 `focusableWhenDisabled`）。
    pub(super) fn element_activation_blocked(&self, element: usize) -> bool {
        let mut node = self.elements[element].id.node();
        loop {
            let Ok(slot) = self.nodes.get(node) else {
                return true;
            };
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self
                    .elements
                    .get(payload)
                    .is_some_and(|held| held.id.node() == node)
                    && (self.element_is_disabled(payload) || self.element_is_aria_disabled(payload))
                {
                    return true;
                }
            }
            let Some(parent) = slot.parent else {
                return false;
            };
            node = parent;
        }
    }

    /// 作用域根子树里的第一个可聚焦元素（根自身优先）。
    pub(super) fn first_focusable_in_scope(&self, root: usize) -> Option<usize> {
        let mut order = Vec::new();
        collect_focusable_from(self, root, &mut order);
        order.into_iter().next()
    }

    /// 动态 active descendant 的已提交覆盖。
    ///
    /// 外层 `None` 表示能力从未接管，静态关系照常发布；`Some(None)` 表示
    /// 动态值存在但目标已失效（或已显式清除），同键静态关系也必须被遮蔽。
    pub(super) fn element_active_descendant_override(
        &self,
        element: usize,
    ) -> Option<Option<NodeId>> {
        let held = self.elements.get(element)?;
        if !held.active_descendant_dynamic {
            return None;
        }
        let Some(target) = held.active_descendant else {
            return Some(None);
        };
        let Some(target_element) = self.element_slot(target) else {
            return Some(None);
        };
        if self.tree_for_element(target_element) == self.tree_for_element(element) {
            Some(Some(target))
        } else {
            Some(None)
        }
    }

    /// 写入动态 active descendant；返回提交的语义是否真的变化。
    pub(super) fn set_active_descendant(&mut self, element: usize, target: Option<NodeId>) -> bool {
        let Some(held) = self.elements.get_mut(element) else {
            return false;
        };
        let changed = !held.active_descendant_dynamic || held.active_descendant != target;
        held.active_descendant = target;
        held.active_descendant_dynamic = true;
        if target.is_some() {
            if !self.active_descendant_owners.contains(&element) {
                self.active_descendant_owners.push(element);
            }
        } else {
            self.active_descendant_owners
                .retain(|&owner| owner != element);
        }
        changed
    }

    /// 按身份解析作用域关闭时的恢复目标；失效时返回 `None` 并留待诊断。
    fn restore_slot(&self, key: TreeSlot, target: NodeId) -> Option<usize> {
        let slot = self.element_slot(target)?;
        (self.tree_for_element(slot) == Some(key)).then_some(slot)
    }

    /// 同步一棵树的焦点作用域栈，并返回需要应用的焦点变化。
    ///
    /// 打开作用域时保存当前焦点；关闭时按保存的身份恢复。恢复目标失效
    /// 只记录 [`RuntimeDiagnostic::FocusRestoreStale`]，不回退到相邻节点；
    /// 还有外层作用域时退回该作用域的 first focusable。
    pub(super) fn scope_settlement(&mut self, key: TreeSlot) -> Option<FocusSettlement> {
        let active: Vec<(usize, NodeId)> = self
            .modal_roots(key)
            .into_iter()
            .filter(|(_, _, mode)| matches!(mode, ModalMode::Full | ModalMode::TrapFocus))
            .map(|(slot, id, _)| (slot, id))
            .collect();
        // `current` 是仍有效的焦点；保存时用原始记录的身份：打开 dialog 的
        // 处理器可能同时卸载了触发元素，失效的身份必须在关闭时显式报告，
        // 而不是静默丢失恢复目标。
        let current = self.focused_in(key);
        let saved_id = self.focused_record(key).map(|(_, id)| id);
        let old_stack = self.tree(key)?.focus_scopes.clone();
        let active_ids: BTreeSet<NodeId> = active.iter().map(|(_, node)| *node).collect();
        let removed: Vec<FocusScopeEntry> = old_stack
            .iter()
            .filter(|entry| !active_ids.contains(&entry.root))
            .cloned()
            .collect();
        // 同一轮中一个模态作用域关闭、同时新模态作用域打开（例如串行确认流）：
        // 旧作用域里的焦点元素已经失效或隐藏，把最外层已移除作用域保存的恢复
        // 目标交接给新作用域，而不是把旧对话框里的按钮记成恢复目标。
        let inherited_focus = removed.first().and_then(|entry| entry.saved_focus);
        let mut handed_off = false;
        let mut next_stack: Vec<FocusScopeEntry> = Vec::with_capacity(active.len());
        for (root_slot, root_id) in &active {
            if let Some(entry) = old_stack.iter().find(|entry| entry.root == *root_id) {
                next_stack.push(entry.clone());
                continue;
            }
            // 同一轮替换模态作用域时优先交接最外层已移除作用域保存的恢复目标（只要该目标
            // 不在新作用域内部），避免新作用域因为焦点已落入自身而丢弃原始触发按钮。
            let inside = current.is_some_and(|slot| self.element_is_in_subtree(slot, *root_slot));
            let saved_focus = if !removed.is_empty() {
                let candidate = inherited_focus.filter(|node| {
                    !self
                        .restore_slot(key, *node)
                        .is_some_and(|slot| self.element_is_in_subtree(slot, *root_slot))
                });
                if !handed_off && candidate.is_some() {
                    handed_off = true;
                    candidate
                } else {
                    None
                }
            } else if inside {
                None
            } else {
                saved_id
            };
            next_stack.push(FocusScopeEntry {
                root: *root_id,
                saved_focus,
            });
        }
        let mut stale: Vec<NodeId> = Vec::new();
        let mut target: Option<Option<usize>> = None;
        if next_stack.is_empty() {
            if !removed.is_empty() {
                let saved = removed.first().and_then(|entry| entry.saved_focus);
                let slot = match saved {
                    Some(saved) => match self.restore_slot(key, saved) {
                        Some(slot) => Some(slot),
                        None => {
                            stale.push(saved);
                            None
                        }
                    },
                    None => None,
                };
                target = Some(slot);
            }
        } else {
            let (top_slot, _) = *active.last().expect("a non-empty scope stack");
            let inside_top = current.is_some_and(|slot| self.element_is_in_subtree(slot, top_slot));
            if !inside_top {
                // 优先回到刚关闭的内层作用域保存的焦点（仍在当前 topmost
                // 内时）；若恢复目标已交接给同轮新打开的作用域，直接落到新
                // 作用域的第一个可聚焦元素，不在交接轮提前报告 stale。
                let saved_slot = if handed_off {
                    None
                } else {
                    removed
                        .last()
                        .and_then(|entry| entry.saved_focus)
                        .and_then(|saved| match self.restore_slot(key, saved) {
                            Some(slot) => Some(slot),
                            None => {
                                stale.push(saved);
                                None
                            }
                        })
                        .filter(|slot| self.element_is_in_subtree(*slot, top_slot))
                };
                target = Some(saved_slot.or_else(|| self.first_focusable_in_scope(top_slot)));
            }
        }
        if let Some(tree) = self.tree_mut(key) {
            tree.focus_scopes = next_stack;
        }
        for node in stale {
            self.push_tree_diagnostic(key, RuntimeDiagnostic::FocusRestoreStale { node });
        }
        let target = target?;
        // 原始焦点记录可能指向已失效的身份；即使有效焦点已经是 `None`，
        // 恢复失败的清除也必须落到记录上，否则普通焦点结算会把旧记录
        // 当成仍有效的焦点并接管到相邻元素。目标相同时按身份比较，槽位
        // 复用不算“已经在目标上”。
        let recorded = self.focused_record(key).map(|(slot, _)| slot);
        let unchanged = match target {
            Some(target) => current == Some(target),
            None => recorded.is_none(),
        };
        if unchanged {
            return None;
        }
        // `current` 已经按节点身份校验过。
        let blur_old = current.is_some();
        Some(FocusSettlement {
            old: current,
            blur_old,
            target,
        })
    }

    /// 记录一条归属到指定树的诊断；窗口树沿用目录键。
    fn push_tree_diagnostic(&mut self, key: TreeSlot, diagnostic: RuntimeDiagnostic) {
        let previous = self.diagnostic_window;
        self.diagnostic_window = match key {
            TreeSlot::Root => None,
            TreeSlot::Window(window) => Some(window),
        };
        self.push_diagnostic(diagnostic);
        self.diagnostic_window = previous;
    }
}

impl Runtime {
    /// 当前接收输入的树是否有活动模态作用域。
    ///
    /// 宿主用它停掉窗口级滚动默认动作；没有可提交界面时返回 `false`。
    pub fn has_modal_scope(&self) -> bool {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .is_some_and(|key| state.topmost_modal_root(key).is_some())
    }

    /// 指定窗口是否有活动模态作用域。
    ///
    /// # Errors
    ///
    /// 窗口属于另一个 runtime 或 activation 已失效时返回对应
    /// [`WindowError`]；隐藏窗口仍返回 `Ok(false)`。
    pub fn has_modal_scope_in(&self, window: WindowCtx) -> Result<bool, WindowError> {
        Ok(self.topmost_modal_root_in(window)?.is_some())
    }

    /// 指定窗口的 topmost 模态作用域根；没有活动作用域时返回 `None`。
    ///
    /// 模态可以嵌套，返回的是最后一个打开的作用域根。宿主显露把它作为
    /// 容器链的上界，背景目标因此不会滚动页面容器。
    ///
    /// # Errors
    ///
    /// 窗口属于另一个 runtime 或 activation 已失效时返回对应
    /// [`WindowError`]。
    pub fn topmost_modal_root_in(&self, window: WindowCtx) -> Result<Option<NodeId>, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        Ok(state
            .topmost_modal_root(TreeSlot::Window(window.key))
            .map(|(_, id)| id))
    }

    /// keydown 默认是否应阻止宿主的窗口级滚动。
    ///
    /// 命中元素、窗口或当前输入树任一存在活动模态作用域时阻止；没有
    /// 已提交树时放行。
    pub(super) fn modal_scope_blocks_scroll(
        &self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
    ) -> bool {
        let state = self.state.borrow();
        let key = hit
            .and_then(|element| state.tree_for_element(element))
            .or_else(|| window.map(|window| TreeSlot::Window(window.key())))
            .or_else(|| state.active_tree_key());
        key.is_some_and(|key| state.topmost_modal_root(key).is_some())
    }

    /// 设置或清除一个元素的动态 active descendant。
    ///
    /// `target` 必须与 `node` 位于同一棵树；跨树目标被显式拒绝。变化的
    /// 关系投影进同一份已提交语义，UIA 与读屏读取同一个字段。
    ///
    /// # Errors
    ///
    /// 目标未知、已卸载、隐藏/挂起窗口或被模态背景 inert 时返回
    /// [`DispatchError`]；重入调用返回 [`DispatchError::Reentrant`]。
    pub fn set_active_descendant_node(
        &mut self,
        node: NodeId,
        target: Option<NodeId>,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let key = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            if let Some(target) = target {
                let target_element = with_state(|state| state.element_for_node(target))?;
                if with_state(|state| state.tree_for_element(target_element)) != Some(key) {
                    return Err(DispatchError::Rejected {
                        node: target,
                        operation: NodeOperation::SetActiveDescendant,
                        reason: "the active descendant must be in the same tree",
                    });
                }
            }
            let changed = with_state(|state| state.set_active_descendant(element, target));
            let mut report = TurnReport::default();
            if changed {
                with_state(|state| state.mark_element_changed(element));
                if with_state(|state| state.commit_tree_revision(key)) {
                    report.mark_changed();
                }
            }
            Ok(report)
        })
    }
}

fn collect_modal_roots(
    state: &State,
    nodes: &[MountedNode],
    roots: &mut Vec<(usize, NodeId, ModalMode)>,
) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if let Some(mode) = state.element_modal_root_mode(*id) {
                    roots.push((*id, state.elements[*id].id, mode));
                }
                // 嵌套模态 dialog 是祖先 dialog 的后代；继续下降。
                collect_modal_roots(state, &state.elements[*id].children, roots);
            }
            MountedNode::Component(id) => {
                collect_modal_roots(state, &state.components[*id].children, roots);
            }
            MountedNode::Show(payload) => {
                if let Some(branch) = &state.nodes.show(*payload).active {
                    collect_modal_roots(state, &branch.children, roots);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_modal_roots(state, &item.children, roots);
                    }
                }
            }
        }
    }
}

fn collect_focusable_from(state: &State, element: usize, order: &mut Vec<usize>) {
    if state.is_focusable(element) {
        order.push(element);
    }
    // 禁用或 `inert` 元素的子树整体退出焦点顺序，不能只跳过元素本身。
    if !state.element_is_disabled(element)
        && state.element_attr_bool(element, "inert") != Some(true)
    {
        super::observe::collect_focusable(state, &state.elements[element].children, order);
    }
}

impl State {
    /// 元素是否是当前活动的模态根：返回已解析的 [`ModalMode`]。
    ///
    /// `modal={true}` 需配对 `role="dialog"` / `role="alertdialog"`；
    /// `modal="trap-focus"` 与 `modal="pointer"` 支持在 dialog/alertdialog 或 `<overlay>` 上声明。
    fn element_modal_root_mode(&self, element: usize) -> Option<ModalMode> {
        let (role, modal) = self.element_committed_role_and_modal(element);
        let mode = modal?;
        let is_dialog = matches!(role, Some(Role::Dialog | Role::AlertDialog));
        let is_overlay = self.element_tag(element) == "overlay";
        if !is_dialog && !(is_overlay && mode != ModalMode::Full) {
            return None;
        }
        if !self.element_is_effectively_open(element) {
            return None;
        }
        Some(mode)
    }

    /// 只读取作用域判定所需的角色与 `modal` 模式。
    fn element_committed_role_and_modal(
        &self,
        element: usize,
    ) -> (Option<Role>, Option<ModalMode>) {
        let table = self.element_binding_table(element);
        let mut role = None;
        let mut modal = None;
        for attr in self.element_attrs(element) {
            let Some(binding) = attr.binding else {
                continue;
            };
            let Some(table) = table else {
                break;
            };
            match attr.key {
                Some(AttrKey::Role) if table.is_role(binding) => {
                    role = table.role_current(binding);
                }
                Some(AttrKey::Modal) if table.is_bool(binding) => {
                    modal = (table.bool_current(binding) == Some(true)).then_some(ModalMode::Full);
                }
                Some(AttrKey::Modal) if table.is_text(binding) => {
                    modal = table.text_current(binding).and_then(|text| {
                        match zenui_style::vocabulary::ModalMode::parse_attr(text)? {
                            zenui_style::vocabulary::ModalMode::Full => Some(ModalMode::Full),
                            zenui_style::vocabulary::ModalMode::TrapFocus => {
                                Some(ModalMode::TrapFocus)
                            }
                            zenui_style::vocabulary::ModalMode::Pointer => Some(ModalMode::Pointer),
                            zenui_style::vocabulary::ModalMode::None => None,
                        }
                    });
                }
                _ => {}
            }
        }
        (role, modal)
    }

    pub(super) fn element_is_effectively_open(&self, element: usize) -> bool {
        for ancestor in self.element_path(element) {
            if self.element_tag(ancestor) == "overlay"
                && self.element_attr_bool(ancestor, "open") == Some(false)
            {
                return false;
            }
        }
        true
    }
}
