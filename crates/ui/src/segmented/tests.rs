//! 分段控件选项、值来源与成员构造的单元契约；交互矩阵经 facade 的 ui
//! harness 覆盖。

use zenui_behavior::roving::RovingDirection;
use zenui_runtime::Typeahead;

use super::{SegmentEntry, SegmentedOptions, SegmentedSelection};

#[test]
fn options_default_to_single_selection_and_behavior_defaults() {
    let options = SegmentedOptions::new();
    assert!(!options.multiple);
    assert_eq!(options.direction, RovingDirection::Ltr);
    assert!(options.wrap);
    assert_eq!(options.typeahead_timeout, Typeahead::DEFAULT_TIMEOUT);
    assert!(options.multiple(true).multiple);
    assert!(!options.wrap(false).wrap);
}

#[test]
fn selection_sources_normalize_to_stable_keys() {
    assert_eq!(SegmentedSelection::single("day").initial(), ["day"]);
    assert_eq!(
        SegmentedSelection::from(vec!["a".to_owned(), "b".to_owned()]).initial(),
        ["a", "b"]
    );
    assert_eq!(SegmentedSelection::from(["a", "b"]).initial(), ["a", "b"]);
    assert!(SegmentedSelection::none().initial().is_empty());
    assert!(SegmentedSelection::from("only").controlled().is_none());
}

#[test]
fn entries_keep_keys_labels_and_flags() {
    let entry = SegmentEntry::new("day", "Day")
        .icon(zenui_icons_lucide::CALENDAR)
        .disabled(true)
        .access_key('d');
    assert_eq!(entry.key, "day");
    assert_eq!(entry.label, "Day");
    assert_eq!(entry.icon, Some(zenui_icons_lucide::CALENDAR));
    assert!(entry.disabled);
    assert_eq!(entry.access_key, Some('d'));
}
