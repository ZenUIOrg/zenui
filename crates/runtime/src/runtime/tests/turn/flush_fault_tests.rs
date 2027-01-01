use crate::FakeClock;
use crate::runtime::*;

fn pending_mounts(state: &State) -> Vec<MountError> {
    state
        .turn
        .pending_errors
        .iter()
        .map(|pending| match &pending.result {
            PendingResult::Mount(error) => error.clone(),
            PendingResult::HandlerFailed(error) => {
                panic!("unexpected handler failure: {error:?}")
            }
            PendingResult::HandlerPanicked(panic) => {
                panic!("unexpected handler panic: {panic:?}")
            }
        })
        .collect()
}

/// `take_flush_faults` 的入口错误按 **StructureWriteRejected → Context →
/// Write → Creation** 选择；其余三类都已取走，并按同一优先级暂存到
/// 本轮记录。
///
/// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
/// 消费或经 turn 收尾报告；值阶段能运行的用户代码（memo compute）处于
/// `Phase::Memo`，字段 accessor 又无法回调 runtime，因此 turn 级
/// `structure_write` 没有稳定的公开入口场景。这里直接种入 State，固定
/// flush 起点的阶梯行为与“取走后不阻塞下一轮”。
#[test]
fn structure_write_wins_and_the_rest_are_deferred_in_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    {
        let mut state = app.state.borrow_mut();
        state.structure_write = Some("Signal::set");
        state.fault = Some(crate::context::ContextFault {
            operation: "Signal::set",
            phase: Phase::Memo,
        });
        state.write_error = Some(WriteError::Context {
            operation: "RowStore::insert",
            phase: Phase::Memo,
        });
        state.creation_error = Some(CreationError::NoOwner { phase: Phase::Memo });
    }
    let error = app
        .take_flush_faults()
        .expect_err("the structure write is the entry error");
    assert_eq!(
        error,
        MountError::StructureWriteRejected {
            operation: "Signal::set"
        }
    );
    {
        let state = app.state.borrow();
        assert!(state.structure_write.is_none(), "the entry error is taken");
        assert!(state.fault.is_none(), "the context fault is consumed");
        assert!(state.write_error.is_none(), "the write error is consumed");
        assert!(
            state.creation_error.is_none(),
            "the creation rejection is consumed"
        );
        assert_eq!(
            pending_mounts(&state),
            [
                MountError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                },
                MountError::Write(WriteError::Context {
                    operation: "RowStore::insert",
                    phase: Phase::Memo,
                }),
                MountError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
            ],
            "the deferred errors keep the documented Context -> Write -> Creation order"
        );
        assert!(
            state
                .turn
                .pending_errors
                .iter()
                .all(|pending| pending.epoch == 0),
            "a flush outside a turn defers with epoch 0"
        );
    }
    // 取走的四类错误都不再阻塞下一次 flush。
    assert!(
        app.take_flush_faults().is_ok(),
        "the taken channels do not leak into the next flush"
    );
}

#[test]
fn selector_acyclic_diamond_converges_without_spurious_graph_cycle() {
    use crate::{bitset_selector, key_selector, memo, signal};
    use zenui_view::{MountPlan, child, element, on_click, semantic_label};

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let s = signal(0u32);
        let m_src = memo(move || Some(s.get()));
        let sel = key_selector(m_src);
        let hit = sel.watch(1);
        // 合法无环菱形：同时依赖源信号 `s` 与经过选择器的 `hit` 信号，并级联第二个选择器。
        let derived = memo(move || format!("{}:{}", s.get(), hit.get()));
        let chained_src = memo(move || Some(derived.get()));
        let chained_sel = key_selector(chained_src);
        let chained_hit = chained_sel.watch(String::from("1:true"));
        let chained_label = memo(move || {
            if chained_hit.get() {
                "converged".to_owned()
            } else {
                "pending".to_owned()
            }
        });
        let bits_src = memo(move || vec![if s.get() == 1 { 1u64 } else { 0u64 }]);
        let bits = bitset_selector(bits_src, 1, |w| w.as_slice());
        let bit0 = bits.signal(0);
        let combined = memo(move || format!("{}|{}", derived.get(), bit0.get()));
        Ok(MountPlan::new(vec![element(
            "view",
            vec![],
            vec![
                element(
                    "button",
                    vec![semantic_label("bump"), on_click(move |_| s.set(1))],
                    vec![],
                ),
                element(
                    "text",
                    vec![semantic_label("derived")],
                    vec![child(combined)],
                ),
                element(
                    "text",
                    vec![semantic_label("chained")],
                    vec![child(chained_label)],
                ),
            ],
        )]))
    })
    .expect("mount");

    let report = app.click_label("bump").expect("bump click");
    assert!(
        report.errors().is_empty(),
        "acyclic diamond through selectors must not report GraphCycle: {:?}",
        report.errors()
    );
    let snap = app.presentation().expect("snapshot");
    let derived_text = snap
        .find_label("derived")
        .expect("derived")
        .children()
        .filter_map(|c| c.as_text())
        .collect::<String>();
    assert_eq!(derived_text, "1:true|true");
    let chained_text = snap
        .find_label("chained")
        .expect("chained")
        .children()
        .filter_map(|c| c.as_text())
        .collect::<String>();
    assert_eq!(chained_text, "converged");
}

#[test]
fn dirty_memos_does_not_accumulate_duplicates_on_repeated_panic_retry() {
    use crate::{memo, signal};
    use zenui_view::{MountPlan, child, element, on_click, semantic_label};

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let count = signal(0u32);
        let panicking = memo(move || {
            let v = count.get();
            assert!(v == 0, "boom {v}");
            v.to_string()
        });
        Ok(MountPlan::new(vec![element(
            "view",
            vec![],
            vec![
                element(
                    "button",
                    vec![
                        semantic_label("step"),
                        on_click(move |_| count.set(count.get() + 1)),
                    ],
                    vec![],
                ),
                element("text", vec![semantic_label("out")], vec![child(panicking)]),
            ],
        )]))
    })
    .expect("mount");

    for _ in 0..8 {
        let _ = app.click_label("step");
    }
    let state = app.state.borrow();
    assert!(
        state.reactive.stack.is_empty(),
        "reactive evaluation stack must drain cleanly after repeated panics"
    );
    assert!(
        state.reactive.memos_hot.iter().all(|hot| {
            hot.disposed() || hot.state() == crate::reactive::graph::MemoState::Clean
        }),
        "panicking memo must settle cleanly to Clean(Panicked) without leaving active or dirty slots"
    );
}

#[test]
fn key_selector_watch_rejects_cross_runtime_access() {
    use crate::{key_selector, memo, signal};
    use std::cell::RefCell;
    use std::rc::Rc;
    use zenui_view::{MountPlan, element};

    let mut app_a = Runtime::with_clock(FakeClock::new());
    let exported = Rc::new(RefCell::new(None));
    let exported_a = Rc::clone(&exported);
    app_a
        .mount(move || {
            let s = signal(Some(1u32));
            let m = memo(move || s.get());
            *exported_a.borrow_mut() = Some(key_selector(m));
            Ok(MountPlan::new(vec![element("view", vec![], vec![])]))
        })
        .expect("mount a");

    let mut app_b = Runtime::with_clock(FakeClock::new());
    let exported_b = Rc::clone(&exported);
    let err = app_b
        .mount(move || {
            let sel = exported_b.borrow().clone().expect("selector from rt a");
            let _ = sel.watch(1u32);
            Ok(MountPlan::new(vec![element("view", vec![], vec![])]))
        })
        .expect_err("watching a selector from another Runtime must fail");
    match err {
        MountError::Panic(info) => {
            assert!(
                info.message()
                    .contains("a handle from another ZenUI Runtime must not access this one"),
                "unexpected panic message: {}",
                info.message()
            );
        }
        other => panic!("expected MountError::Panic for cross-runtime watch, got {other:?}"),
    }
}

#[test]
fn memo_try_ready_mode_maintains_in_dirty_queue_dedup_on_two_hop_chain() {
    use crate::{memo, signal};
    use zenui_view::{MountPlan, child, element, on_click, semantic_label};

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let s1 = signal(0u32);
        let s2 = signal(0u32);
        let mid = memo(move || s1.get());
        let leaf = memo(move || {
            let av = mid.get();
            let sv = s2.get();
            assert!(av == 0 && sv == 0, "boom {av}:{sv}");
            format!("{av}:{sv}")
        });
        Ok(MountPlan::new(vec![element(
            "view",
            vec![],
            vec![
                element(
                    "button",
                    vec![
                        semantic_label("trigger"),
                        on_click(move |_| {
                            // 构造未结算两跳读取后再触发第二依赖失效：
                            // 结算后不得残留活跃帧或未收敛脏槽。
                            s1.set(s1.get() + 1);
                            let _ = leaf.try_get();
                            s2.set(s2.get() + 1);
                        }),
                    ],
                    vec![],
                ),
                element("text", vec![semantic_label("out")], vec![child(leaf)]),
            ],
        )]))
    })
    .expect("mount");

    for _ in 0..4 {
        let _ = app.click_label("trigger");
    }
    let state = app.state.borrow();
    assert!(
        state.reactive.stack.is_empty(),
        "reactive evaluation stack must drain cleanly after two-hop chain panics"
    );
    assert!(
        state.reactive.memos_hot.iter().all(|hot| {
            hot.disposed() || hot.state() == crate::reactive::graph::MemoState::Clean
        }),
        "all memos on two-hop chain must settle cleanly without lingering dirty state"
    );
}

#[test]
#[allow(unused_braces)]
fn surviving_quarantined_for_row_updates_selectors_in_same_turn_without_running_removed_row() {
    use crate::prelude::*;
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoId, TodoRow, TodoStore};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    let row_evals: Rc<RefCell<HashMap<TodoId, usize>>> = Rc::new(RefCell::new(HashMap::new()));
    let row_evals_mount = Rc::clone(&row_evals);
    let ids: Rc<RefCell<Vec<TodoId>>> = Rc::new(RefCell::new(Vec::new()));
    let ids_mount = Rc::clone(&ids);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::Active))
        };
        let selected_sig = signal(None::<TodoId>);
        let selected_memo = memo(move || selected_sig.get());
        let badge_sig = signal(None::<u32>);
        let ids_seed = Rc::clone(&ids_mount);
        let ids_mutate = Rc::clone(&ids_mount);
        let evals_factory = Rc::clone(&row_evals_mount);
        let seed_store = store.clone();
        let mutate_store = store.clone();
        let row_store = store.clone();

        view! {
            root = crate;
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    seed_store.insert_batch(["row-1".to_owned(), "row-2".to_owned()])?;
                    *ids_seed.borrow_mut() = seed_store.keys(TodoFilter::All);
                    Ok(())
                }}>"seed"</button>
                <button aria:label="mutate" on:click={move || -> Result<(), WriteError> {
                    let list = ids_mutate.borrow().clone();
                    let (r1, r2) = (list[0], list[1]);
                    // 同一 turn 内移除 r2（使过滤后的 <For> 隔离当前行），同时更新 r1 内的外部与行内选择器。
                    let r2_row = mutate_store.row_id(r2).expect("r2 row id");
                    mutate_store.set_completed(r2_row, true)?;
                    selected_sig.set(Some(r1));
                    badge_sig.set(Some(7));
                    Ok(())
                }}>"mutate"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        let row_id = row_store.key_of(row.id()).expect("todo key");
                        // 情形 A：行内 KeySelector 监听外部 Memo。
                        let ext_sel = key_selector(selected_memo);
                        let is_selected = ext_sel.watch(row_id);
                        // 情形 B：行内 Memo -> 行内 KeySelector（绑定仅消费 selector 信号）。
                        let evals_cb = Rc::clone(&evals_factory);
                        let local_memo = memo(move || {
                            *evals_cb.borrow_mut().entry(row_id).or_insert(0) += 1;
                            badge_sig.get()
                        });
                        let local_sel = key_selector(local_memo);
                        let has_badge = local_sel.watch(7u32);
                        view! {
                            root = crate;
                            <view>
                                <Show when={is_selected}>
                                    <text>"selected-badge"</text>
                                </Show>
                                <text>{move || format!("sel={}:badge={}", is_selected.get(), has_badge.get())}</text>
                            </view>
                        }
                    }}
                </For>
            </view>
        }
    })
    .expect("mount");

    app.click_label("seed").expect("seed rows");
    let list = ids.borrow().clone();
    let (r1, r2) = (list[0], list[1]);
    assert_eq!(app.for_items().len(), 2);
    let r2_evals_before = *row_evals.borrow().get(&r2).unwrap_or(&0);

    app.click_label("mutate").expect("mutate turn");
    assert_eq!(
        app.for_items().len(),
        1,
        "r2 must be removed by Active filter"
    );
    let texts = app.texts();
    assert!(
        texts.iter().any(|t| t == "selected-badge"),
        "surviving quarantined row's <Show> driven by external-memo KeySelector must update in same turn: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "sel=true:badge=true"),
        "surviving quarantined row's external and row-owned KeySelectors must both update in same turn: {texts:?}"
    );
    let r1_evals_after = *row_evals.borrow().get(&r1).unwrap_or(&0);
    let r2_evals_after = *row_evals.borrow().get(&r2).unwrap_or(&0);
    assert!(
        r1_evals_after >= 2,
        "surviving row's local_memo must re-evaluate after structural settle"
    );
    assert_eq!(
        r2_evals_after, r2_evals_before,
        "removed row's local_memo must never run during post-quarantine selector settle"
    );
}

#[test]
#[allow(unused_braces)]
fn selector_reconcile_panic_preserves_state_and_rolls_back_flips() {
    use crate::prelude::*;
    use std::cell::Cell;
    use std::hash::{Hash, Hasher};
    use std::rc::Rc;

    #[derive(Debug)]
    struct FlakyKey {
        id: u32,
        panic_on_clone: Rc<Cell<bool>>,
    }

    impl PartialEq for FlakyKey {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl Eq for FlakyKey {}

    impl Hash for FlakyKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.id.hash(state);
        }
    }

    impl Clone for FlakyKey {
        fn clone(&self) -> Self {
            assert!(!self.panic_on_clone.get(), "flaky clone boom");
            Self {
                id: self.id,
                panic_on_clone: Rc::clone(&self.panic_on_clone),
            }
        }
    }

    let panic_flag = Rc::new(Cell::new(false));
    let flag_mount = Rc::clone(&panic_flag);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let step = signal(0u32);
        let flag_memo = Rc::clone(&flag_mount);
        let src = memo(move || {
            Some(FlakyKey {
                id: step.get(),
                panic_on_clone: Rc::clone(&flag_memo),
            })
        });
        let sel = key_selector(src);
        let w0 = sel.watch(FlakyKey {
            id: 0,
            panic_on_clone: Rc::new(Cell::new(false)),
        });
        let w2 = sel.watch(FlakyKey {
            id: 2,
            panic_on_clone: Rc::new(Cell::new(false)),
        });
        view! {
            root = crate;
            <view>
                <button aria:label="step" on:click={move || step.set(step.get() + 1)}>"step"</button>
                <text>{move || format!("w0={}:w2={}", w0.get(), w2.get())}</text>
            </view>
        }
    })
    .expect("mount");

    assert!(app.texts().iter().any(|t| t == "w0=true:w2=false"));

    // 触发 Clone panic：w0 不得被错误翻为 false，`current` 必须保持旧值 0。
    panic_flag.set(true);
    let _ = app.click_label("step");
    assert!(
        app.texts().iter().any(|t| t == "w0=true:w2=false"),
        "panicking KeySelector reconcile must preserve previous current and not flip w0: {:?}",
        app.texts()
    );

    // 恢复正常克隆并切到 2：旧键 0 正确翻为 false，新键 2 正确翻为 true。
    panic_flag.set(false);
    app.click_label("step").expect("step to 2");
    assert!(
        app.texts().iter().any(|t| t == "w0=false:w2=true"),
        "subsequent valid reconcile must cleanly transition 0 -> 2: {:?}",
        app.texts()
    );
}

#[test]
#[allow(unused_braces)]
fn key_selector_hash_eq_and_drop_panics_preserve_single_active_key_invariant() {
    use crate::prelude::*;
    use std::cell::Cell;
    use std::hash::{Hash, Hasher};
    use std::rc::Rc;

    #[derive(Debug)]
    struct FaultyKey {
        id: u32,
        panic_on_hash: Rc<Cell<bool>>,
        panic_on_drop: Rc<Cell<bool>>,
    }

    impl Clone for FaultyKey {
        fn clone(&self) -> Self {
            Self {
                id: self.id,
                panic_on_hash: Rc::clone(&self.panic_on_hash),
                panic_on_drop: Rc::clone(&self.panic_on_drop),
            }
        }
    }

    impl PartialEq for FaultyKey {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl Eq for FaultyKey {}

    impl Hash for FaultyKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            assert!(!self.panic_on_hash.get(), "hash boom on {}", self.id);
            self.id.hash(state);
        }
    }

    impl Drop for FaultyKey {
        fn drop(&mut self) {
            if self.panic_on_drop.get() && self.id == 0 {
                panic!("drop boom on 0");
            }
        }
    }

    let hash_panic = Rc::new(Cell::new(false));
    let drop_panic = Rc::new(Cell::new(false));
    let hash_mount = Rc::clone(&hash_panic);
    let drop_mount = Rc::clone(&drop_panic);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let step = signal(Some(0u32));
        let hp = Rc::clone(&hash_mount);
        let dp = Rc::clone(&drop_mount);
        let src = memo(move || {
            step.get().map(|id| FaultyKey {
                id,
                panic_on_hash: Rc::clone(&hp),
                panic_on_drop: Rc::clone(&dp),
            })
        });
        let sel = key_selector(src);
        let mk = |id: u32| FaultyKey {
            id,
            panic_on_hash: Rc::new(Cell::new(false)),
            panic_on_drop: Rc::new(Cell::new(false)),
        };
        let w0 = sel.watch(mk(0));
        let w2 = sel.watch(mk(2));
        view! {
            root = crate;
            <view>
                <button aria:label="to_1" on:click={move || step.set(Some(1))}>"1"</button>
                <button aria:label="to_2" on:click={move || step.set(Some(2))}>"2"</button>
                <button aria:label="to_none" on:click={move || step.set(None)}>"none"</button>
                <text>{move || format!("w0={}:w2={}", w0.get(), w2.get())}</text>
            </view>
        }
    })
    .expect("mount");

    assert!(app.texts().iter().any(|t| t == "w0=true:w2=false"));

    // 1. K::hash 在 emit_key_watchers 中 panic：`inner.current` 必须保留原键 0 且 flips 回滚。
    hash_panic.set(true);
    let _ = app.click_label("to_1");
    assert!(
        app.texts().iter().any(|t| t == "w0=true:w2=false"),
        "hash panic must keep w0=true and rollback flips: {:?}",
        app.texts()
    );

    // 2. 解除 hash panic 并开启旧键 0 的 Drop panic，切到 2：
    //    `w0 -> false` 与 `w2 -> true` 必须成对生效，绝不能同时选中两个键。
    hash_panic.set(false);
    drop_panic.set(true);
    let _ = app.click_label("to_2");
    drop_panic.set(false);
    assert!(
        app.texts().iter().any(|t| t == "w0=false:w2=true"),
        "transition after hash panic and across Drop panic must preserve single-active-key invariant: {:?}",
        app.texts()
    );

    // 3. 切到 None：w2 必须正确清除。
    app.click_label("to_none").expect("to_none");
    assert!(
        app.texts().iter().any(|t| t == "w0=false:w2=false"),
        "transition to None must clear w2: {:?}",
        app.texts()
    );
}

#[test]
#[allow(unused_braces)]
fn settle_focus_generic_row_store_delete_unmounts_before_post_quarantine_selectors() {
    use crate::prelude::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use zenui_core::model::{FieldDef, FilterId, FilterSpec, SchemaBuilder};

    const NAME: FieldId = FieldId::new(0);
    const ALL_NOTES: FilterId = FilterId::new(0);

    #[derive(Clone, Debug, PartialEq)]
    struct NoteRow {
        key: u32,
        name: String,
    }

    impl Row for NoteRow {
        type Key = u32;
        fn key(&self) -> u32 {
            self.key
        }
    }

    struct AllNotes;

    impl FilterSpec<NoteRow> for AllNotes {
        fn id(&self) -> FilterId {
            ALL_NOTES
        }
        fn watched_fields(&self) -> &'static [FieldId] {
            &[]
        }
        fn matches(&self, _row: &NoteRow) -> bool {
            true
        }
    }

    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(NAME, |n: &NoteRow| &n.name))
        .filter(AllNotes)
        .build()
        .expect("note schema");
    let store = RowStore::new(schema);
    let (r1_id, _) = store
        .insert(NoteRow {
            key: 1,
            name: String::from("one"),
        })
        .expect("insert r1");
    let (r2_id, _) = store
        .insert(NoteRow {
            key: 2,
            name: String::from("two"),
        })
        .expect("insert r2");

    let eval_counts: Rc<RefCell<HashMap<u32, usize>>> = Rc::new(RefCell::new(HashMap::new()));
    let eval_counts_mount = Rc::clone(&eval_counts);
    let store_mount = store.clone();

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let disable_victim = signal(false);
        let badge_sig = signal(None::<u32>);
        let store_blur = store_mount.clone();
        let rows = store_mount.rows(AllNotes).expect("all notes projection");
        let evals = Rc::clone(&eval_counts_mount);
        let _ = r1_id;

        view! {
            root = crate;
            <view>
                <button
                    aria:label="disable_victim"
                    on:click={move || disable_victim.set(true)}
                >"Disable"</button>
                <button
                    aria:label="victim"
                    disabled={disable_victim}
                    on:blur={move |_| {
                        // 在 settle_focus 引发的 on:blur 中删除通用 RowStore 行 r2，同时更新共享信号。
                        let _ = store_blur.remove(r2_id);
                        badge_sig.set(Some(7));
                    }}
                >"Victim"</button>
                <For each={rows} key={|row: &NoteRow| row.key}>
                    {move |row: RowView<NoteRow>| {
                        let key = row.key();
                        let evals_cb = Rc::clone(&evals);
                        let local_memo = memo(move || {
                            *evals_cb.borrow_mut().entry(key).or_insert(0) += 1;
                            badge_sig.get()
                        });
                        let local_sel = key_selector(local_memo);
                        let hit = local_sel.watch(7u32);
                        view! {
                            root = crate;
                            <view>
                                <Show when={hit}>
                                    <text>{move || format!("hit-{key}")}</text>
                                </Show>
                                <text>{move || format!("row-{key}:{}", hit.get())}</text>
                            </view>
                        }
                    }}
                </For>
            </view>
        }
    })
    .expect("mount");

    app.focus("victim").expect("focus victim");
    let r2_before = *eval_counts.borrow().get(&2).unwrap_or(&0);
    assert_eq!(app.for_items().len(), 2);

    // 禁用 victim -> 进入 settle_focus 触发 on:blur 删除通用 RowStore 的 r2：
    // r2 必须在解除 quarantine 前被卸载，其 memo/selector 绝不可运行；幸存行 r1 必须同 turn 更新！
    app.click_label("disable_victim").expect("disable victim");
    assert_eq!(
        app.for_items().len(),
        1,
        "deleted generic RowStore row r2 must unmount during settle_focus"
    );
    let texts = app.texts();
    assert!(
        texts.iter().any(|t| t == "hit-1") && texts.iter().any(|t| t == "row-1:true"),
        "surviving row r1 must update its selector in same turn: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .all(|t| t != "hit-2" && !t.starts_with("row-2:")),
        "removed row r2 must not mount <Show> or remain visible: {texts:?}"
    );
    assert_eq!(
        *eval_counts.borrow().get(&2).unwrap_or(&0),
        r2_before,
        "removed row r2's local_memo must never execute during settle_focus"
    );
}

#[test]
#[allow(unused_braces)]
fn surviving_quarantined_for_row_updates_set_and_bitset_selectors_in_same_turn() {
    use crate::prelude::*;
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoId, TodoRow, TodoStore};
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashSet};
    use std::rc::Rc;
    use std::sync::Arc;

    let ids: Rc<RefCell<Vec<TodoId>>> = Rc::new(RefCell::new(Vec::new()));
    let ids_mount = Rc::clone(&ids);

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::Active))
        };
        let btree_sig = signal(Arc::new(BTreeSet::<u32>::new()));
        let hash_sig = signal(Arc::new(HashSet::<u32>::new()));
        let bits_sig = signal(0u64);
        let btree_memo = memo(move || btree_sig.get());
        let ids_seed = Rc::clone(&ids_mount);
        let ids_mutate = Rc::clone(&ids_mount);
        let seed_store = store.clone();
        let mutate_store = store.clone();

        view! {
            root = crate;
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                    *ids_seed.borrow_mut() = seed_store.keys(TodoFilter::All);
                    Ok(())
                }}>"seed"</button>
                <button aria:label="mutate" on:click={move || -> Result<(), WriteError> {
                    let list = ids_mutate.borrow().clone();
                    let row = mutate_store.row_id(list[1]).expect("row id");
                    mutate_store.set_completed(row, true)?;
                    let mut bt = BTreeSet::new();
                    bt.insert(3);
                    btree_sig.set(Arc::new(bt));
                    let mut hs = HashSet::new();
                    hs.insert(5);
                    hash_sig.set(Arc::new(hs));
                    bits_sig.set(1u64 << 2);
                    Ok(())
                }}>"mutate"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| {
                        let s_bt = set_selector(btree_memo);
                        let w_bt = s_bt.watch(3u32);
                        let local_hs = memo(move || hash_sig.get());
                        let s_hs = hash_set_selector(local_hs);
                        let w_hs = s_hs.watch(5u32);
                        let local_bits = memo(move || [bits_sig.get()]);
                        let s_bits = bitset_selector(local_bits, 4, |w: &[u64; 1]| w.as_slice());
                        let w_bit = s_bits.signal(2);
                        view! {
                            root = crate;
                            <text>{move || format!("bt={}:hs={}:bit={}", w_bt.get(), w_hs.get(), w_bit.get())}</text>
                        }
                    }}
                </For>
            </view>
        }
    })
    .expect("mount");

    app.click_label("seed").expect("seed");
    assert_eq!(app.for_items().len(), 2);
    app.click_label("mutate").expect("mutate");
    assert_eq!(app.for_items().len(), 1);
    assert!(
        app.texts().iter().any(|t| t == "bt=true:hs=true:bit=true"),
        "surviving quarantined row must update SetSelector, HashSetSelector, and BitsetSelector in same turn: {:?}",
        app.texts()
    );
}
