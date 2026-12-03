//! 重排列表的顺序、选择与拖拽预览模型。
//!
//! 顺序按稳定键保存并规整为项集合的排列：未知键忽略、重复键保留首次出现、
//! 缺少的项按声明顺序补到末尾。预览只在拖拽期间叠加在权威顺序上，取消时
//! 直接丢弃预览即可恢复提交顺序。

use std::collections::HashSet;
use std::rc::Rc;

use zenui_runtime::{Memo, Signal, signal};

use super::props::{ReorderItem, ReorderOrder, ReorderSelection};

/// 拖拽预览：被拖动的键与它当前落到的最终下标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Preview {
    /// 被拖动的稳定键。
    pub key: String,
    /// 最终下标（0 起的行位置）。
    pub target: usize,
}

/// 顺序来源。
#[derive(Clone, Copy, Debug)]
enum OrderSource {
    Local(Signal<Vec<String>>),
    Signal(Signal<Vec<String>>),
    Memo(Memo<Vec<String>>),
}

/// 选择来源。
#[derive(Clone, Copy, Debug)]
enum SelectionSource {
    Local(Signal<Option<String>>),
    Signal(Signal<Option<String>>),
    Memo(Memo<Option<String>>),
}

/// 列表的共享模型：项集合、权威顺序与选择。
#[derive(Clone, Debug)]
pub(super) struct ReorderModel {
    items: Rc<Vec<ReorderItem>>,
    order: OrderSource,
    selection: SelectionSource,
}

impl ReorderModel {
    /// 从挂载 props 构造；初始顺序与选择在这里规整一次。
    pub(super) fn new(
        items: Vec<ReorderItem>,
        order: ReorderOrder,
        selection: ReorderSelection,
    ) -> Self {
        let items = Rc::new(items);
        let initial_order = normalize(&items, &order.initial());
        let initial_selection = selection.initial().filter(|key| known(&items, key));
        let order = match order {
            ReorderOrder::Uncontrolled(_) => OrderSource::Local(signal(initial_order)),
            ReorderOrder::Controlled(signal) => OrderSource::Signal(signal),
            ReorderOrder::Computed(memo) => OrderSource::Memo(memo),
        };
        let selection = match selection {
            ReorderSelection::Uncontrolled(_) => SelectionSource::Local(signal(initial_selection)),
            ReorderSelection::Controlled(signal) => SelectionSource::Signal(signal),
            ReorderSelection::Computed(memo) => SelectionSource::Memo(memo),
        };
        Self {
            items,
            order,
            selection,
        }
    }

    /// 项数量。
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    /// 按稳定键查找项。
    pub(super) fn item(&self, key: &str) -> Option<&ReorderItem> {
        self.items.iter().find(|item| item.key() == key)
    }

    /// 当前权威顺序（已规整）。
    pub(super) fn order(&self) -> Vec<String> {
        let raw = match self.order {
            OrderSource::Local(signal) => signal.get(),
            OrderSource::Signal(signal) => signal.get(),
            OrderSource::Memo(memo) => memo.get(),
        };
        normalize(&self.items, &raw)
    }

    /// 当前选择；未知键视为没有选择。
    pub(super) fn selected(&self) -> Option<String> {
        let raw = match self.selection {
            SelectionSource::Local(signal) => signal.get(),
            SelectionSource::Signal(signal) => signal.get(),
            SelectionSource::Memo(memo) => memo.get(),
        };
        raw.filter(|key| known(&self.items, key))
    }

    /// 非受控模式写入顺序；受控模式是只读。
    pub(super) fn publish_order(&self, order: Vec<String>) {
        if let OrderSource::Local(signal) = self.order {
            signal.set(order);
        }
    }

    /// 非受控模式写入选择；受控模式是只读。
    pub(super) fn publish_selection(&self, selected: Option<String>) {
        if let SelectionSource::Local(signal) = self.selection {
            signal.set(selected);
        }
    }
}

/// 把原始键序列规整为项集合的一个排列。
pub(super) fn normalize(items: &[ReorderItem], raw: &[String]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for key in raw {
        if known(items, key) && seen.insert(key.clone()) {
            out.push(key.clone());
        }
    }
    for item in items {
        if seen.insert(item.key().to_owned()) {
            out.push(item.key().to_owned());
        }
    }
    out
}

/// 把一个键移动到最终下标；未知键或空列表是原样返回。
pub(super) fn move_key(order: Vec<String>, key: &str, target: usize) -> Vec<String> {
    let mut order = order;
    let Some(from) = order.iter().position(|candidate| candidate == key) else {
        return order;
    };
    let key = order.remove(from);
    let target = target.min(order.len());
    order.insert(target, key);
    order
}

/// 在权威顺序上叠加拖拽预览。
pub(super) fn with_preview(order: Vec<String>, preview: Option<&Preview>) -> Vec<String> {
    match preview {
        Some(preview) => move_key(order, &preview.key, preview.target),
        None => order,
    }
}

fn known(items: &[ReorderItem], key: &str) -> bool {
    items.iter().any(|item| item.key() == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str) -> ReorderItem {
        ReorderItem::new(key, key)
    }

    #[test]
    fn normalize_drops_unknown_and_duplicate_keys_and_appends_missing_items() {
        let items = vec![item("a"), item("b"), item("c")];
        let raw = vec![
            String::from("c"),
            String::from("x"),
            String::from("c"),
            String::from("a"),
        ];
        assert_eq!(normalize(&items, &raw), ["c", "a", "b"]);
    }

    #[test]
    fn move_key_inserts_at_the_final_index() {
        let order = vec![String::from("a"), String::from("b"), String::from("c")];
        assert_eq!(move_key(order.clone(), "a", 2), ["b", "c", "a"]);
        assert_eq!(move_key(order, "c", 0), ["c", "a", "b"]);
    }

    #[test]
    fn preview_overlays_but_does_not_mutate_the_authority() {
        let order = vec![String::from("a"), String::from("b"), String::from("c")];
        let preview = Preview {
            key: String::from("b"),
            target: 2,
        };
        assert_eq!(with_preview(order.clone(), Some(&preview)), ["a", "c", "b"]);
        assert_eq!(order, ["a", "b", "c"]);
    }
}
