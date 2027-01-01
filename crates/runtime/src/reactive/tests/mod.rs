//! 响应式内核 2.0 白盒静默点 5 大不变量测试（`I-STATE`、`I-TARJAN`、`I-CONSUMER`、`I-LINK`）。

use std::cell::RefCell;
use std::rc::Rc;

use crate::clock::FakeClock;
use crate::reactive::LINK_NONE;
use crate::reactive::compact_dep::CompactDepKind;
use crate::reactive::graph::{MemoOutcome, MemoState};
use crate::runtime::{Runtime, State};
use crate::signal::{Memo, memo, signal};

fn assert_quiescent_invariants(state: &State, ctx: &str) {
    let r = &state.reactive;
    // I-TARJAN：静默点执行栈与临时缓冲必须完全排空。
    assert!(r.stack.is_empty(), "{ctx}: stack non-empty");
    assert!(r.scc_stack.is_empty(), "{ctx}: scc_stack non-empty");
    assert!(
        r.scc_pending_deps.is_empty(),
        "{ctx}: scc_pending_deps non-empty"
    );
    assert!(r.scc_panics.is_empty(), "{ctx}: scc_panics non-empty");
    assert!(r.eval_deps_buf.is_empty(), "{ctx}: eval_deps_buf non-empty");
    assert!(r.scc_deps_buf.is_empty(), "{ctx}: scc_deps_buf non-empty");
    assert_eq!(r.next_dfs_index, 0, "{ctx}: next_dfs_index leaked");
    assert_eq!(
        r.eval_dedup_owner_dfs, 0,
        "{ctx}: eval_dedup_owner_dfs leaked"
    );
    assert!(
        r.pending_field_reclaims.is_empty(),
        "{ctx}: pending_field_reclaims non-empty"
    );
    assert!(
        r.pending_filter_reclaims.is_empty(),
        "{ctx}: pending_filter_reclaims non-empty"
    );
    #[cfg(panic = "unwind")]
    assert!(
        r.pending_panic_lifts.is_empty(),
        "{ctx}: pending_panic_lifts non-empty"
    );
    assert!(
        !r.is_draining_panic_lifts(),
        "{ctx}: draining_panic_lifts leaked"
    );

    // I-STATE + I-LINK：逐个存活 Memo 校验状态、依赖边版本与双向链对称性。
    for (idx, hot) in r.memos_hot.iter().enumerate() {
        if hot.disposed() {
            continue;
        }
        let memo_id = idx as u32;
        assert!(
            !hot.state().is_active(),
            "{ctx}: memo {memo_id} stuck in active state {:?}",
            hot.state()
        );

        let mut cursor = hot.deps_head();
        let mut prev = LINK_NONE;
        while cursor != LINK_NONE {
            let link = r.links.get(cursor);
            assert_eq!(link.sub, memo_id, "{ctx}: Link32.sub mismatch");
            assert_eq!(link.prev_dep, prev, "{ctx}: Link32.prev_dep broken");
            let dep = link.dep.expect("live link has dep");
            if hot.state() == MemoState::Clean {
                assert!(
                    !r.dep_is_disposed(dep),
                    "{ctx}: Clean memo {memo_id} references disposed dep {dep:?}"
                );
                if let CompactDepKind::Memo(dep_memo) = dep.kind() {
                    let dep_hot = r.memos_hot[dep_memo as usize];
                    assert_eq!(
                        dep_hot.state(),
                        MemoState::Clean,
                        "{ctx}: I-STATE violated: Clean memo {memo_id} depends on {:?} memo {dep_memo}",
                        dep_hot.state()
                    );
                }
                assert_eq!(
                    r.dep_version(dep),
                    link.seen_version,
                    "{ctx}: I-STATE violated: Clean memo {memo_id} has stale seen_version for {dep:?}"
                );
            } else if let CompactDepKind::Memo(dep_memo) = dep.kind() {
                let dep_hot = r.memos_hot[dep_memo as usize];
                if !dep_hot.disposed()
                    && matches!(dep_hot.state(), MemoState::Check | MemoState::Dirty)
                    && hot.outcome() == MemoOutcome::Cycle
                {
                    assert_eq!(
                        hot.state(),
                        MemoState::Dirty,
                        "{ctx}: I-STATE(2) violated: Cycle memo {memo_id} must be Dirty when dep {dep_memo} is {:?}",
                        dep_hot.state()
                    );
                }
            }
            prev = cursor;
            cursor = link.next_dep;
        }
    }
}

#[test]
fn whitebox_quiescent_five_invariants_across_256_random_seeds() {
    for seed in 0..256_u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x517C_C1B7_2722_0A95 | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut table = [[(0usize, 0usize); 3]; 5];
        for row in &mut table {
            for cell in row.iter_mut() {
                *cell = ((next() as usize) % 6, (next() as usize) % 5);
            }
        }
        let cmd = Rc::new(RefCell::new((0_u8, 0_u8)));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let cmd = Rc::clone(&cmd);
            move || {
                let mode = signal(0_u8);
                let extra = signal(0_u8);
                let slots: Rc<RefCell<[Option<Memo<i32>>; 5]>> = Rc::new(RefCell::new([None; 5]));
                let mut created = [None; 5];
                for (i, row) in table.iter().copied().enumerate() {
                    let slots = Rc::clone(&slots);
                    created[i] = Some(memo(move || {
                        let peek_m = (mode.try_get_once().unwrap_or(0) as usize) % 3;
                        if row[peek_m].0 == 4 && extra.try_get_once().unwrap_or(0) & 1 == 1 {
                            // 真正的空捕获 panic-before-read，直接覆盖 `clean_frontier_lift`。
                            panic!("wb panic before read");
                        }
                        let m = (mode.get() as usize) % 3;
                        let (kind, target) = row[m];
                        match kind {
                            0 => extra.get() as i32 + i as i32,
                            1 => slots.borrow()[target].expect("t").try_get().unwrap_or(-1),
                            2 => slots.borrow()[target].expect("t").get(),
                            3 => {
                                let _ = slots.borrow()[target].expect("t").try_get_once();
                                extra.get() as i32
                            }
                            4 => slots.borrow()[target].expect("t").try_get().unwrap_or(7),
                            _ => {
                                let _ = extra.get();
                                panic!("wb ordinary panic");
                            }
                        }
                    }));
                }
                *slots.borrow_mut() = created;
                let memos = created.map(|m| m.expect("memo"));
                let txt = memo(move || {
                    let s: i32 = memos
                        .iter()
                        .map(|m| m.try_get().unwrap_or(-9))
                        .fold(0, i32::wrapping_add);
                    format!("s={s}")
                });
                let cmd_btn = Rc::clone(&cmd);
                Ok(zenui_view::MountPlan::new(vec![zenui_view::element(
                    "view",
                    Vec::new(),
                    vec![
                        zenui_view::PlanNode::Text(zenui_view::Read::from(txt)),
                        zenui_view::element(
                            "button",
                            vec![
                                zenui_view::semantic_label(zenui_view::Read::Static(String::from(
                                    "step",
                                ))),
                                zenui_view::on_click(move |_| {
                                    let (m, e) = *cmd_btn.borrow();
                                    mode.set(m);
                                    extra.set(e);
                                }),
                            ],
                            Vec::new(),
                        ),
                    ],
                )]))
            }
        })
        .expect("mount wb");

        assert_quiescent_invariants(&app.state.borrow(), &format!("seed={seed} mount"));
        for step in 0..8 {
            let m = (next() % 3) as u8;
            let e = (next() % 4) as u8;
            *cmd.borrow_mut() = (m, e);
            app.click_label("step").expect("step");
            assert_quiescent_invariants(&app.state.borrow(), &format!("seed={seed} step={step}"));
        }
    }
}

#[test]
fn aborted_transient_eval_reclaims_interned_field_entry_at_quiescent_point() {
    use crate::store::RowStoreField;
    use zenui_core::model::{FieldDef, FieldId, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq)]
    struct Item {
        key: u32,
        name: String,
    }
    impl Row for Item {
        type Key = u32;
        fn key(&self) -> u32 {
            self.key
        }
    }

    const NAME: FieldId = FieldId::new(0);
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(NAME, |r: &Item| &r.name))
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (row, _) = store
        .insert(Item {
            key: 1,
            name: String::from("transient"),
        })
        .expect("insert item");

    let mut app = Runtime::with_clock(FakeClock::new());
    let store_m = store.clone();
    app.mount(move || {
        let field = store_m.field::<String>(row, NAME);
        let outer_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let inner = memo({
            let outer_slot = Rc::clone(&outer_slot);
            move || {
                let _ = field.get();
                let _ = outer_slot.borrow().expect("outer").try_get_once();
                1_i32
            }
        });
        let outer = memo(move || inner.try_get_once().unwrap_or(0));
        *outer_slot.borrow_mut() = Some(outer);

        Ok(zenui_view::MountPlan::new(vec![zenui_view::element(
            "view",
            Vec::new(),
            vec![zenui_view::element(
                "button",
                vec![
                    zenui_view::semantic_label(zenui_view::Read::Static(String::from("trip"))),
                    zenui_view::on_click(move |_| {
                        let _ = outer.try_get_once();
                    }),
                ],
                Vec::new(),
            )],
        )]))
    })
    .expect("mount");

    assert_eq!(app.state.borrow().reactive.fields.live_entries(), 0);
    app.click_label("trip").expect("trip transient abort");
    assert_quiescent_invariants(&app.state.borrow(), "after transient field abort");
    assert_eq!(
        app.state.borrow().reactive.fields.live_entries(),
        0,
        "aborted eval must reclaim newly interned FieldDepEntry once quiescent"
    );
}
