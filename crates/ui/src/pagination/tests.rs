//! 分页选项与值来源的单元契约；交互矩阵经 facade 的 ui harness 覆盖。

use super::{PaginationCurrent, PaginationCurrentSource, PaginationOptions};

#[test]
fn options_default_to_one_sibling_and_full_mode() {
    let options = PaginationOptions::new();
    assert_eq!(options.siblings_value(), 1);
    assert!(!options.compact_value());
    assert!(!options.disabled_source().get());
    assert!(options.clone().compact(true).compact_value());
    assert_eq!(options.clone().siblings(3).siblings_value(), 3);
    assert!(options.disabled(true).disabled_source().get());
}

#[test]
fn current_normalizes_an_uncontrolled_page() {
    let current = PaginationCurrent::from(4_usize);
    assert!(matches!(
        current.source(),
        PaginationCurrentSource::Uncontrolled(4)
    ));
}
