//! 工具栏选项的默认值与成员构造契约；输入矩阵经 facade 的 ui harness 覆盖。

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::Typeahead;

use super::{
    ToolbarButton, ToolbarFocus, ToolbarGroup, ToolbarIconButton, ToolbarItem, ToolbarOptions,
    ToolbarToggleButton,
};

#[test]
fn options_default_to_roving_with_behavior_timeout() {
    let options = ToolbarOptions::new();
    assert_eq!(options.focus, ToolbarFocus::Roving);
    assert_eq!(options.direction, RovingDirection::Ltr);
    assert!(options.wrap);
    assert_eq!(options.typeahead_timeout, Typeahead::DEFAULT_TIMEOUT);
    let sequential = options.sequential();
    assert_eq!(sequential.focus, ToolbarFocus::Sequential);
}

#[test]
fn item_builders_keep_their_labels_and_disabled_flags() {
    let button: ToolbarItem = ToolbarButton::new("Bold", || {}).disabled(true).into();
    let icon: ToolbarItem = ToolbarIconButton::new("Close", zenui_icons_lucide::X, || {}).into();
    let toggle: ToolbarItem =
        ToolbarToggleButton::new("Pin", false, |_: bool, _: ChangeDetails| {}).into();
    match button {
        ToolbarItem::Button(item) => {
            assert_eq!(item.label, "Bold");
            assert!(item.disabled);
        }
        _ => panic!("expected a button item"),
    }
    match icon {
        ToolbarItem::IconButton(item) => {
            assert_eq!(item.label, "Close");
            assert_eq!(item.icon, zenui_icons_lucide::X);
            assert!(!item.disabled);
        }
        _ => panic!("expected an icon item"),
    }
    match toggle {
        ToolbarItem::ToggleButton(item) => assert_eq!(item.label, "Pin"),
        _ => panic!("expected a toggle item"),
    }
    let group = ToolbarGroup::labeled("Format", [ToolbarButton::new("Bold", || {})]);
    assert_eq!(group.label.as_deref(), Some("Format"));
    assert_eq!(group.items.len(), 1);
}
