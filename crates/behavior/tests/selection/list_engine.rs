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

#[test]
fn list_engine_unanchored_shift_extend_additive_and_blocked_select_all_clear_preserve_active() {
    let mut engine = ListEngine::new(
        ListEngineConfig::default()
            .mode(SelectionMode::Multiple)
            .skip_disabled(false),
        vec![
            ListEngineItem::new("apple", "Apple"),
            ListEngineItem::new("avocado", "Avocado"),
            ListEngineItem::new("banana", "Banana"),
            ListEngineItem::new("cherry", "Cherry"),
        ],
    );

    // 1. 无锚点（anchor == None）时从 active="apple" 按 Shift+ArrowDown：
    //    必须以旧 active="apple" 为锚点，选中 ["apple", "avocado"]，而不是只选 ["avocado"]。
    assert!(engine.set_active(&"apple"));
    assert_eq!(engine.anchor(), None);
    let shift = Modifiers::new(true, false, false, false);
    let extend = engine.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: shift,
    });
    assert!(extend.selection_changed());
    assert_eq!(engine.selected(), &["apple", "avocado"]);
    assert_eq!(engine.anchor().copied(), Some("apple"));
    assert_eq!(engine.active().copied(), Some("avocado"));

    // 2. Ctrl+Shift+ArrowDown（additive=true）在不丢失已有离散选区的前提下合并范围。
    let _ = engine.apply_selection(SelectionEvent::Clear);
    let _ = engine.apply_selection(SelectionEvent::Toggle("cherry"));
    assert!(engine.set_active(&"apple"));
    // 重置 anchor 模拟新起点：通过 set_items 去掉原 anchor 并重新放入，这里直接用新建引擎验证无锚点 additive。
    let mut additive_engine = ListEngine::new(
        ListEngineConfig::default()
            .mode(SelectionMode::Multiple)
            .skip_disabled(false),
        vec![
            ListEngineItem::new("apple", "Apple"),
            ListEngineItem::new("avocado", "Avocado"),
            ListEngineItem::new("banana", "Banana").disabled(true),
            ListEngineItem::new("cherry", "Cherry"),
        ],
    );
    let _ = additive_engine.sync_selected(["cherry"]);
    assert!(additive_engine.set_active(&"apple"));
    assert_eq!(additive_engine.anchor(), None);
    let ctrl_shift = Modifiers::new(true, true, false, false);
    let u1 = additive_engine.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: ctrl_shift,
    });
    assert!(u1.selection_changed());
    assert_eq!(additive_engine.selected(), &["cherry", "apple", "avocado"]);
    assert_eq!(additive_engine.anchor().copied(), Some("apple"));
    assert_eq!(additive_engine.active().copied(), Some("avocado"));

    // 继续 Ctrl+Shift+ArrowDown 落到禁用项 "banana"：保留已有选区并保持 anchor="apple"，集合相等时不误报变更。
    let u2 = additive_engine.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: ctrl_shift,
    });
    assert!(!u2.selection_changed());
    assert_eq!(u2.outcome(), SelectionOutcome::Applied);
    assert_eq!(additive_engine.active().copied(), Some("banana"));
    assert_eq!(additive_engine.selected(), &["cherry", "apple", "avocado"]);

    // 3. 当 active 停留在“被阻塞且未选中”的项上时，SelectAll 与 Clear 绝不改写 active。
    engine.set_blocked(|key| *key == "banana");
    let _ = engine.apply_selection(SelectionEvent::Clear);
    assert!(engine.set_active(&"banana"));
    let all = engine.apply_selection(SelectionEvent::SelectAll);
    assert!(all.selection_changed());
    assert_eq!(engine.selected(), &["apple", "avocado", "cherry"]);
    assert_eq!(
        engine.active().copied(),
        Some("banana"),
        "SelectAll with blocked active must preserve active"
    );
    let cleared = engine.apply_selection(SelectionEvent::Clear);
    assert!(cleared.selection_changed());
    assert!(engine.selected().is_empty());
    assert_eq!(
        engine.active().copied(),
        Some("banana"),
        "Clear with blocked active must preserve active"
    );
}

#[test]
fn list_engine_blocked_unanchored_extend_replace_pinned_select_all_and_is_last_visible() {
    // 1. active 停在被阻塞未选中项 "c" 且 anchor == None 时，Extend("a") 必须以 "c" 为锚点
    //    只选 ["a", "b"]，绝不能因内部重定位把 "d" 误选进来。
    let mut engine = ListEngine::new(
        ListEngineConfig::default().mode(SelectionMode::Multiple),
        vec![
            ListEngineItem::new("a", "Alpha"),
            ListEngineItem::new("b", "Beta"),
            ListEngineItem::new("c", "Gamma"),
            ListEngineItem::new("d", "Delta"),
        ],
    );
    engine.set_blocked(|key| *key == "c");
    assert!(engine.set_active(&"c"));
    assert_eq!(engine.anchor(), None);
    let ext = engine.apply_selection(SelectionEvent::Extend {
        key: "a",
        additive: false,
    });
    assert_eq!(ext.outcome(), SelectionOutcome::Applied);
    assert_eq!(engine.selected(), &["a", "b"]);
    assert_eq!(engine.anchor().copied(), Some("c"));
    assert_eq!(engine.active().copied(), Some("a"));

    // 2. active 停在被阻塞未选中项 "c" 而 selected = ["a"] 时，Replace("a") 把 active 从 "c"
    //    移回 "a"，outcome 必须报告 Applied 而不是 Unchanged。
    let _ = engine.apply_selection(SelectionEvent::Replace("a"));
    assert!(engine.set_active(&"c"));
    let rep = engine.apply_selection(SelectionEvent::Replace("a"));
    assert_eq!(rep.outcome(), SelectionOutcome::Applied);
    assert_eq!(engine.active().copied(), Some("a"));

    // 3. SelectAll 必须排除 `pinned` 固定动作项，同时保留当前高亮与末尾可达判定。
    let mut pinned_engine = ListEngine::new(
        ListEngineConfig::default()
            .mode(SelectionMode::Multiple)
            .skip_disabled(true),
        vec![
            ListEngineItem::new("a", "Alpha"),
            ListEngineItem::new("create", "Create new").pinned(true),
            ListEngineItem::new("tail_disabled", "Disabled tail").disabled(true),
        ],
    );
    let all = pinned_engine.apply_selection(SelectionEvent::SelectAll);
    assert!(all.selection_changed());
    assert_eq!(
        pinned_engine.selected(),
        &["a"],
        "SelectAll must exclude pinned action items"
    );

    // 4. `is_last_visible` 在 skip_disabled(true) 下跳过末尾禁用项，识别最后可达项 "create"。
    assert!(pinned_engine.is_last_visible(&"create"));
    assert!(!pinned_engine.is_last_visible(&"tail_disabled"));
}

#[test]
fn list_engine_shift_move_onto_blocked_or_disabled_target_after_filtered_anchor() {
    let shift = Modifiers::new(true, false, false, false);

    // 1. 过滤后旧 anchor 不再可见、剩余可见项均为禁用时，Shift+Move 必须回退到 previous_active
    //    并更新 anchor，不得停留在陈旧不可见 anchor。
    let mut disabled_only = ListEngine::new(
        ListEngineConfig::default()
            .mode(SelectionMode::Multiple)
            .skip_disabled(false)
            .filter(ListFilterMode::Contains),
        vec![
            ListEngineItem::new("alpha", "Alpha"),
            ListEngineItem::new("disabled_one", "HiddenDisabledOne").disabled(true),
            ListEngineItem::new("disabled_two", "HiddenDisabledTwo").disabled(true),
        ],
    );
    let _ = disabled_only.apply_selection(SelectionEvent::Replace("alpha"));
    assert_eq!(disabled_only.anchor().copied(), Some("alpha"));
    disabled_only.set_query("hiddendisabled");
    assert!(disabled_only.set_active(&"disabled_one"));
    let move_disabled = disabled_only.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: shift,
    });
    assert_eq!(move_disabled.outcome(), SelectionOutcome::Applied);
    assert_eq!(disabled_only.active().copied(), Some("disabled_two"));
    assert_eq!(disabled_only.anchor().copied(), Some("disabled_one"));
    assert_eq!(
        disabled_only.selected(),
        &["alpha"],
        "Shift+Move across disabled-only visible range must preserve existing hidden selection"
    );

    // 2. 过滤隐藏旧 anchor 后，Shift+Move 落到外部 blocked 目标项时，必须选中范围内非阻塞项。
    let mut blocked_target = ListEngine::new(
        ListEngineConfig::default()
            .mode(SelectionMode::Multiple)
            .skip_disabled(false)
            .filter(ListFilterMode::Contains),
        vec![
            ListEngineItem::new("alpha", "Alpha"),
            ListEngineItem::new("beta_open", "Beta Open"),
            ListEngineItem::new("beta_blocked", "Beta Blocked"),
        ],
    );
    blocked_target.set_blocked(|key| *key == "beta_blocked");
    let _ = blocked_target.apply_selection(SelectionEvent::Replace("alpha"));
    assert_eq!(blocked_target.anchor().copied(), Some("alpha"));
    blocked_target.set_query("beta");
    assert!(blocked_target.set_active(&"beta_open"));
    let move_blocked = blocked_target.apply_selection(SelectionEvent::MoveActive {
        motion: SelectionMove::Next,
        modifiers: shift,
    });
    assert_eq!(move_blocked.outcome(), SelectionOutcome::Applied);
    assert!(move_blocked.selection_changed());
    assert_eq!(blocked_target.active().copied(), Some("beta_blocked"));
    assert_eq!(blocked_target.anchor().copied(), Some("beta_open"));
    assert_eq!(blocked_target.selected(), &["beta_open"]);
}
