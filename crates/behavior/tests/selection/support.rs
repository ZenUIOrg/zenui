//! 测试构造器与修饰键快照。

use zenui_behavior::selection::{SelectionItem, SelectionMode, SelectionModel};
use zenui_view::Modifiers;

pub fn items(keys: &[&'static str]) -> Vec<SelectionItem<&'static str>> {
    keys.iter().map(|key| SelectionItem::new(*key)).collect()
}

pub fn model(mode: SelectionMode, keys: &[&'static str]) -> SelectionModel<&'static str> {
    SelectionModel::with_items(mode, items(keys))
}

pub fn plain() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

pub fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

pub fn control() -> Modifiers {
    Modifiers::new(false, true, false, false)
}

pub fn control_shift() -> Modifiers {
    Modifiers::new(true, true, false, false)
}

pub fn meta() -> Modifiers {
    Modifiers::new(false, false, false, true)
}
