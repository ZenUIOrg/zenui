//! 分页选项与值来源的单元契约；交互矩阵经 facade 的 ui harness 覆盖。

use zenui_behavior::kernel::{ChangeDetails, ChangeReason};
use zenui_macro::view;
use zenui_runtime::{Intent, Runtime};

use super::{Pagination, PaginationCurrent, PaginationCurrentSource, PaginationOptions};

#[test]
fn options_default_to_one_sibling_and_full_mode() {
    let options = PaginationOptions::new();
    assert_eq!(options.siblings_value(), 1);
    assert!(!options.compact_value());
    assert!(!options.disabled_source().current_or(true));
    assert!(options.clone().compact(true).compact_value());
    assert_eq!(options.clone().siblings(3).siblings_value(), 3);
    assert!(options.disabled(true).disabled_source().current_or(true));
}

#[test]
fn current_normalizes_an_uncontrolled_page() {
    let current = PaginationCurrent::from(4_usize);
    assert!(matches!(
        current.source(),
        PaginationCurrentSource::Uncontrolled(4)
    ));
}

/// 适配器给每个分页部件配置的激活原因；经 `test_seam` 观察落地的
/// `Command::Activate`，不涉及公开回调。
fn mount_pager() -> Runtime {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                root = ::zenui_runtime;
                <Pagination
                    current={3_usize}
                    total_pages={5_usize}
                    label="Results"
                    on_change={|_page: usize, _details: ChangeDetails| {}}
                    options={PaginationOptions::new()}
                />
            }
        })
        .expect("mount the pagination");
    runtime
}

fn click(runtime: &mut Runtime, label: &str) {
    let node = runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id();
    runtime
        .dispatch_intent(Intent::click(node))
        .expect("activate the control");
}

#[test]
fn each_pagination_part_activates_with_its_own_reason() {
    for (label, reason) in [
        ("3", ChangeReason::ItemPress),
        ("Previous page", ChangeReason::PreviousPress),
        ("Next page", ChangeReason::NextPress),
        ("First page", ChangeReason::FirstPress),
        ("Last page", ChangeReason::LastPress),
    ] {
        let mut runtime = mount_pager();
        crate::test_seam::take_activations();
        click(&mut runtime, label);
        assert_eq!(
            crate::test_seam::take_activations(),
            [reason],
            "part `{label}` must activate with its own reason"
        );
    }
}

#[test]
fn a_page_button_never_activates_with_the_generic_press_reason() {
    let mut runtime = mount_pager();
    crate::test_seam::take_activations();
    click(&mut runtime, "3");
    assert!(
        !crate::test_seam::saw_activation(ChangeReason::Press),
        "a page button is a collection member, not a single-element control"
    );
}
