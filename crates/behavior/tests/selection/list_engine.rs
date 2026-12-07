//! 共享列表引擎（`ListEngine`）测试：过滤、排序、固定项、已知标签缓存、
//! 禁用/阻塞策略、高亮导航与注入时钟 typeahead。

use std::time::Duration;

use zenui_behavior::roving::CollectionStep;
use zenui_behavior::selection::{
    ListEngine, ListEngineConfig, ListEngineItem, ListFilterMode, SelectionEvent, SelectionMode,
    SelectionMove, SelectionOutcome, SelectionOwnership,
};
use zenui_view::Modifiers;

#[test]
fn list_engine_filters_ranks_preserves_pinned_and_retains_known_labels_across_pages() {
    let config = ListEngineConfig::default()
        .mode(SelectionMode::Multiple)
        .filter(ListFilterMode::Contains)
        .rank_matches(true)
        .loop_navigation(true);

    let mut engine = ListEngine::new(
        config,
        vec![
            ListEngineItem::new("pro", "Pro Plan").keywords(["team", "paid"]),
            ListEngineItem::new("free", "Free Tier"),
            ListEngineItem::new("team-admin", "Team Admin"),
            ListEngineItem::new("enterprise", "Enterprise").disabled(true),
            ListEngineItem::new("create", "Create new plan…").pinned(true),
        ],
    );

    // 选中 "pro" 与 "free"。
    let _ = engine.apply_selection(SelectionEvent::Toggle("pro"));
    let _ = engine.apply_selection(SelectionEvent::Toggle("free"));
    assert_eq!(engine.selected(), &["pro", "free"]);

    // 输入 "team"：标签前缀 "Team Admin" > 关键词匹配 "Pro Plan"，固定项 "create" 始终保留在末尾。
    engine.set_query("team");
    let visible_keys: Vec<&str> = engine.visible_items().iter().map(|i| i.key).collect();
    assert_eq!(visible_keys, vec!["team-admin", "pro", "create"]);
    // 已选但被过滤隐藏的 "free" 留在 stale_selected，不被静默清除。
    assert_eq!(engine.selected(), &["pro", "free"]);
    assert_eq!(engine.stale_selected(), vec!["free"]);

    // 换页（替换整份数据列表）后，"pro" 虽已不在新页中，known_label 仍记得 "Pro Plan"。
    engine.set_query("");
    engine.set_items(vec![ListEngineItem::new("page2-a", "Page 2 Alpha")]);
    assert_eq!(engine.known_label(&"pro"), Some("Pro Plan"));
    assert_eq!(engine.known_label(&"page2-a"), Some("Page 2 Alpha"));
    assert_eq!(engine.selected(), &["pro", "free"]);
}

#[test]
fn list_engine_navigation_typeahead_and_blocked_gate_work_with_injected_clock() {
    let config = ListEngineConfig::default()
        .mode(SelectionMode::Multiple)
        .ownership(SelectionOwnership::Uncontrolled)
        .loop_navigation(true)
        .typeahead_timeout(Duration::from_millis(500));

    let mut engine = ListEngine::new(
        config,
        vec![
            ListEngineItem::new("apple", "Apple"),
            ListEngineItem::new("apricot", "Apricot").disabled(true),
            ListEngineItem::new("avocado", "Avocado"),
            ListEngineItem::new("banana", "Banana"),
        ],
    );

    // 禁用项 apricot 被移动与 typeahead 跳过，循环回到 apple。
    assert_eq!(
        engine.move_active(CollectionStep::First).copied(),
        Some("apple")
    );
    assert_eq!(
        engine.move_active(CollectionStep::Delta(1)).copied(),
        Some("avocado")
    );
    assert_eq!(
        engine.move_active(CollectionStep::Delta(1)).copied(),
        Some("banana")
    );
    assert!(engine.is_last_visible(&"banana"));
    assert_eq!(
        engine.move_active(CollectionStep::Delta(1)).copied(),
        Some("apple")
    );

    // 注入时钟驱动 typeahead：首次 "a" 命中首个匹配 apple，重复 "a" 循环到 avocado 再回到 apple；超时后重新累积。
    assert_eq!(
        engine.typeahead("a", Duration::from_millis(100)).copied(),
        Some("apple")
    );
    assert_eq!(
        engine.typeahead("a", Duration::from_millis(200)).copied(),
        Some("avocado")
    );
    assert_eq!(
        engine.typeahead("a", Duration::from_millis(300)).copied(),
        Some("apple")
    );
    assert_eq!(
        engine.typeahead("b", Duration::from_millis(900)).copied(),
        Some("banana")
    );

    // 外部 blocked 谓词保留高亮与键盘/typeahead 可达性，仅阻止新增选择，同时允许取消已选中的受阻项。
    let _ = engine.apply_selection(SelectionEvent::Toggle("apple"));
    engine.set_blocked(|key| *key == "banana");
    assert!(engine.set_active(&"banana"));
    assert_eq!(engine.active().copied(), Some("banana"));
    assert_eq!(
        engine.typeahead("b", Duration::from_millis(2000)).copied(),
        Some("banana")
    );
    let blocked_toggle = engine.apply_selection(SelectionEvent::Toggle("banana"));
    assert_eq!(blocked_toggle.outcome(), SelectionOutcome::Ignored);
    let blocked_replace = engine.apply_selection(SelectionEvent::Replace("banana"));
    assert_eq!(blocked_replace.outcome(), SelectionOutcome::Ignored);
    let blocked_pointer = engine.apply_selection(SelectionEvent::Pointer {
        key: "banana",
        modifiers: Modifiers::default(),
    });
    assert_eq!(blocked_pointer.outcome(), SelectionOutcome::Ignored);
    let blocked_extend = engine.apply_selection(SelectionEvent::Extend {
        key: "banana",
        additive: false,
    });
    assert_eq!(blocked_extend.outcome(), SelectionOutcome::Ignored);
    let blocked_all = engine.apply_selection(SelectionEvent::SelectAll);
    assert_eq!(blocked_all.outcome(), SelectionOutcome::Applied);
    assert_eq!(
        engine.selected(),
        &["apple", "avocado"],
        "SelectAll selects eligible items while excluding blocked banana"
    );
    let blocked_all_again = engine.apply_selection(SelectionEvent::SelectAll);
    assert_eq!(blocked_all_again.outcome(), SelectionOutcome::Unchanged);
    assert_eq!(engine.selected(), &["apple", "avocado"]);

    // 清除后再从 apple 用 Shift+MoveActive(Last) 扩选到 banana：banana 可高亮但绝不进入已选集合。
    let _ = engine.apply_selection(SelectionEvent::Clear);
    let _ = engine.apply_selection(SelectionEvent::Replace("apple"));
    let blocked_shift_move = engine.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Last,
        modifiers: Modifiers::new(true, false, false, false),
    });
    assert_eq!(blocked_shift_move.outcome(), SelectionOutcome::Applied);
    assert_eq!(engine.active().copied(), Some("banana"));
    assert_eq!(engine.selected(), &["apple", "avocado"]);

    // 已被选中而后变为 blocked 的项仍可取消选择。
    engine.set_blocked(|key| *key == "apple");
    let unselect_blocked = engine.apply_selection(SelectionEvent::Toggle("apple"));
    assert_eq!(unselect_blocked.outcome(), SelectionOutcome::Applied);
    assert_eq!(engine.selected(), &["avocado"]);
}

#[test]
fn list_engine_skip_disabled_false_navigates_disabled_without_selecting_and_pinned_skips_typeahead()
{
    let config = ListEngineConfig::default()
        .mode(SelectionMode::Single)
        .skip_disabled(false)
        .loop_navigation(true);

    let mut engine = ListEngine::new(
        config,
        vec![
            ListEngineItem::new("a", "Alpha"),
            ListEngineItem::new("b", "Beta").disabled(true),
            ListEngineItem::new("c", "Gamma"),
            ListEngineItem::new("create", "Create Beta").pinned(true),
        ],
    );

    // `skip_disabled(false)` 允许高亮停在禁用项并继续前进，且不选中禁用项。
    assert_eq!(
        engine.move_active(CollectionStep::First).copied(),
        Some("a")
    );
    assert_eq!(
        engine.move_active(CollectionStep::Delta(1)).copied(),
        Some("b")
    );
    assert_eq!(engine.active().copied(), Some("b"));
    assert_eq!(
        engine
            .apply_selection(SelectionEvent::Toggle("b"))
            .outcome(),
        SelectionOutcome::Ignored
    );
    assert_eq!(
        engine.move_active(CollectionStep::Delta(1)).copied(),
        Some("c")
    );

    // `pinned` 固定操作项不参与 typeahead 匹配。
    assert_eq!(
        engine.typeahead("c", Duration::from_millis(100)),
        None,
        "pinned items must be excluded from typeahead"
    );
}
