use super::*;
use zenui_presentation::PresentationKey;

#[test]
fn fixed_layouts_match_the_arena_contract() {
    assert_eq!(std::mem::size_of::<NodeSlot>(), 64);
    assert!(std::mem::size_of::<ElementData>() <= 96);
    assert_eq!(
        std::mem::size_of::<crate::reactive::consumer_arena::ConsumerLink>(),
        32
    );
    assert_eq!(
        std::mem::size_of::<crate::reactive::link_arena::Link32>(),
        32
    );
    assert_eq!(
        std::mem::size_of::<crate::reactive::compact_dep::CompactDep>(),
        4
    );
    assert_eq!(std::mem::size_of::<Option<NodeRef>>(), 8);
    assert_eq!(std::mem::size_of::<PresentationKey>(), 8);
    assert_eq!(std::mem::size_of::<crate::reactive::graph::MemoHot16>(), 16);
    assert_eq!(
        std::mem::size_of::<crate::reactive::graph::MemoValueSlot>(),
        32
    );
    assert_eq!(
        std::mem::size_of::<crate::reactive::graph::SignalHot16>(),
        16
    );
    assert_eq!(
        std::mem::size_of::<crate::reactive::graph::SignalCold>(),
        32
    );
}

/// 与 [`BindingSlot`] 相同的字段，去掉跳过求值的源代数。
// 字段只用于布局对照，测试不读取它们。
#[allow(dead_code)]
#[derive(Clone)]
struct SlotWithoutEpoch<T> {
    source: ReadSlot,
    current: Option<T>,
    fault: Option<ReadFault>,
    generation: u32,
}

#[test]
fn binding_slots_record_the_accepted_skip_evaluation_budget() {
    // `Generation(NonZeroU32)` 为 `Option<RowId>` 提供 niche 优化，`FieldKey` 缩减至 20 B（4 B 对齐），
    // `ReadSlot` 降为 4 B 对齐且 `BindingSlot<()>` 维持在 56 B；
    // `source_epoch: u64` 对零/1B 载荷槽位引入 4 B 对齐填充（总增幅 12 B），
    // 对 4B/8B 载荷（`f32`/`String`）为 8 B。
    fn delta<T>() -> usize {
        std::mem::size_of::<BindingSlot<T>>() - std::mem::size_of::<SlotWithoutEpoch<T>>()
    }
    assert_eq!(std::mem::size_of::<zenui_view::FieldKey>(), 20);
    assert_eq!(std::mem::align_of::<zenui_view::FieldKey>(), 4);
    assert_eq!(std::mem::size_of::<BindingSlot<()>>(), 56);
    assert_eq!(delta::<()>(), 12);
    assert_eq!(delta::<bool>(), 12);
    assert_eq!(delta::<f32>(), 8);
    assert_eq!(delta::<String>(), 8);
}

#[test]
fn binding_refs_round_trip_and_reject_stale_generations() {
    let reference = BindingRef::new(TEXT_TABLE, 7, 3).expect("encodable");
    assert_eq!(reference.table(), TEXT_TABLE);
    assert_eq!(reference.slot(), 7);
    assert_eq!(reference.generation(), 3);
    assert_eq!(BindingRef::from_raw(reference.raw()), reference);
    assert!(BindingRef::new(TEXT_TABLE, 7, 0).is_none());
    assert!(BindingRef::new(TEXT_TABLE, 1 << 24, 1).is_none());
    assert_eq!(std::mem::size_of::<(PartId, BindingRef)>(), 16);
}

#[test]
fn a_released_binding_slot_rejects_the_old_reference() {
    let mut table = BindingTable::new();
    let reference = table.insert::<String>(ReadSlot::Static, Some(String::from("first")), None);
    assert_eq!(
        table
            .slot::<String>(reference)
            .and_then(|slot| slot.current.clone()),
        Some(String::from("first"))
    );
    assert!(table.release(reference));
    assert!(table.slot::<String>(reference).is_none());
    assert!(!table.release(reference));

    let reused = table.insert::<String>(ReadSlot::Static, Some(String::from("second")), None);
    assert_eq!(reused.slot(), reference.slot());
    assert_ne!(reused.generation(), reference.generation());
    assert!(table.slot::<String>(reference).is_none());
    assert_eq!(
        table
            .slot::<String>(reused)
            .and_then(|slot| slot.current.clone()),
        Some(String::from("second"))
    );
    assert_eq!(table.live(), 1);
    assert!(table.release(reused));
    assert_eq!(table.live(), 0);
}

#[test]
fn binding_parts_register_once_and_sort_structure_first() {
    let mut table = BindingTable::new();
    let when = table.part_id(BindingPart::ShowWhen);
    let text = table.part_id(BindingPart::Text);
    let attr = table.part_id(BindingPart::Attr("label"));
    assert_eq!(table.part_id(BindingPart::ShowWhen), when);
    assert_eq!(table.part_id(BindingPart::Text), text);
    assert_eq!(table.part(when), Some(BindingPart::ShowWhen));
    assert!(when < text);
    assert!(text < attr);

    let mut list = BindingList::default();
    assert!(
        list.insert(text, BindingRef::new(TEXT_TABLE, 0, 1).expect("ref"))
            .is_none()
    );
    assert!(
        list.insert(when, BindingRef::new(BOOL_TABLE, 0, 1).expect("ref"))
            .is_none()
    );
    let parts: Vec<PartId> = list.iter().map(|(part, _)| part).collect();
    assert_eq!(parts, vec![when, text]);
    assert_eq!(std::mem::size_of::<(PartId, BindingRef)>(), 16);
}

#[test]
fn binding_types_stay_in_their_typed_tables() {
    let mut table = BindingTable::new();
    let text = table.insert::<String>(ReadSlot::Static, None, None);
    let flag = table.insert::<bool>(ReadSlot::Static, Some(true), None);
    assert!(table.slot::<bool>(text).is_none());
    assert!(table.slot::<String>(flag).is_none());
    assert!(table.slot::<bool>(flag).is_some());
    assert!(table.release(text));
    assert!(table.release(flag));
}

#[test]
fn binding_patches_dedupe_by_node_part_and_apply_structure_first() {
    let tree = TreeKey::from_raw(3);
    let node = NodeRef::new(1, 1).expect("node ref");
    let mut log = BindingPatchLog::default();
    log.record(
        tree,
        node,
        BindingPart::Text,
        Some(String::from("a")),
        Some(String::from("b")),
        None,
    );
    log.record(
        tree,
        node,
        BindingPart::ShowWhen,
        Some(false),
        Some(true),
        None,
    );
    assert_eq!(log.len(), 2);
    // 同一 part 的第二次变化只更新最终值，保留首次 old。
    log.record(
        tree,
        node,
        BindingPart::Text,
        Some(String::from("b")),
        Some(String::from("c")),
        None,
    );
    assert_eq!(log.len(), 2);

    let patches = log.take();
    assert!(log.parts().is_empty(), "taking the log empties it");
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].part, BindingPart::ShowWhen);
    assert_eq!(patches[1].part, BindingPart::Text);
    let old = patches[1]
        .old
        .as_ref()
        .and_then(|value| value.downcast_ref::<String>())
        .map(String::as_str);
    let new = patches[1]
        .new
        .as_ref()
        .and_then(|value| value.downcast_ref::<String>())
        .map(String::as_str);
    assert_eq!(old, Some("a"));
    assert_eq!(new, Some("c"));
}

#[test]
fn a_patch_that_returns_to_its_first_value_is_dropped() {
    let tree = TreeKey::from_raw(4);
    let node = NodeRef::new(2, 1).expect("node ref");
    let mut log = BindingPatchLog::default();
    log.record(
        tree,
        node,
        BindingPart::Text,
        Some(String::from("a")),
        Some(String::from("b")),
        None,
    );
    log.record(
        tree,
        node,
        BindingPart::Text,
        Some(String::from("b")),
        Some(String::from("a")),
        None,
    );
    assert_eq!(log.len(), 0, "the net change over the turn is zero");
    assert!(log.take().is_empty());
}

#[test]
fn removing_a_released_node_drops_its_patches_and_rebuilds_the_index() {
    let tree = TreeKey::from_raw(5);
    let released = NodeRef::new(2, 1).expect("node ref");
    let live = NodeRef::new(3, 1).expect("node ref");
    let mut log = BindingPatchLog::default();
    log.record(
        tree,
        released,
        BindingPart::Text,
        Some(String::from("a")),
        Some(String::from("b")),
        None,
    );
    log.record(
        tree,
        released,
        BindingPart::ShowWhen,
        Some(false),
        Some(true),
        None,
    );
    log.record(
        tree,
        live,
        BindingPart::Text,
        Some(String::from("x")),
        Some(String::from("y")),
        None,
    );

    log.remove_node(tree, released);
    assert_eq!(
        log.parts(),
        vec![(tree, live, BindingPart::Text)],
        "only the live node's patch remains"
    );
    // 索引已重建：再次记录同一节点会新增一条记录，而不是命中旧位置。
    log.record(
        tree,
        released,
        BindingPart::Text,
        None,
        Some(String::from("c")),
        None,
    );
    assert_eq!(log.len(), 2);
}

#[test]
fn a_recycled_slot_rejects_the_old_generation() {
    let mut arena = SlotArena::new();
    let tree = TreeKey::from_raw(0);
    let first = arena
        .insert(NodeKindTag::Text, NO_PAYLOAD, tree, None)
        .expect("insert");
    arena.release(first);
    assert!(matches!(
        arena.get(first),
        Err(NodeError::StaleGeneration { .. })
    ));

    let second = arena
        .insert(NodeKindTag::Text, NO_PAYLOAD, tree, None)
        .expect("insert");
    assert_eq!(first.slot(), second.slot());
    assert_ne!(first.generation(), second.generation());
    assert!(matches!(
        arena.get(first),
        Err(NodeError::StaleGeneration { .. })
    ));
    assert!(arena.get(second).is_ok());
    assert!(arena.require_kind(second, NodeKindTag::Element).is_err());
    assert!(arena.require_kind(second, NodeKindTag::Text).is_ok());
}

#[test]
fn parent_and_sibling_links_are_maintained() {
    let mut arena = SlotArena::new();
    let tree = TreeKey::from_raw(0);
    let parent = arena
        .insert(NodeKindTag::Element, 0, tree, None)
        .expect("parent");
    let first = arena
        .insert(NodeKindTag::Text, NO_PAYLOAD, tree, Some(parent))
        .expect("first");
    let second = arena
        .insert(NodeKindTag::Text, NO_PAYLOAD, tree, Some(parent))
        .expect("second");

    let parent_slot = arena.get(parent).expect("parent");
    assert_eq!(parent_slot.first_child, Some(first));
    assert_eq!(parent_slot.last_child, Some(second));
    assert_eq!(arena.get(first).expect("first").next_sibling, Some(second));
    assert_eq!(arena.get(second).expect("second").prev_sibling, Some(first));

    arena.release(first);
    let parent_slot = arena.get(parent).expect("parent");
    assert_eq!(parent_slot.first_child, Some(second));
    assert_eq!(arena.get(second).expect("second").prev_sibling, None);
}

#[test]
fn payload_pool_recycles_a_slot_without_reusing_a_live_handle() {
    let mut pool = Pool::new();
    let first = pool.reserve(String::from("first"));
    assert_eq!(pool.get(first).map(String::as_str), Some("first"));
    assert_eq!(pool.release(first).as_deref(), Some("first"));
    assert!(pool.get(first).is_none());
    assert_eq!(pool.live(), 0);

    let second = pool.reserve(String::from("second"));
    assert_eq!(first, second, "the payload slot is reused");
    assert_eq!(pool.get(second).map(String::as_str), Some("second"));
    assert_eq!(pool.storage_len(), 1);
}
