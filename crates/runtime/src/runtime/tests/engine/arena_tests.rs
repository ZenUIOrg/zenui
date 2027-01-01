#![allow(unused_braces)]

use crate::node::NodeError;
use crate::prelude::*;
use crate::runtime::tests::todo_fixture::{TodoFilter, TodoRow, TodoStore};
use crate::runtime::*;

/// 覆盖 For 行：每个行组件拥有元素与文本节点。
#[component]
fn ArenaRow(id: RowId, store: TodoStore) -> MountResult<MountPlan> {
    let title = store.title(id).read_once()?;
    let label = format!("Row {title}");
    view! {
        <view>
            <text>{once(label)}</text>
        </view>
    }
}

/// 覆盖 Show 的活动分支与卸载后的分支释放。
#[component]
fn ArenaShow() -> MountResult<MountPlan> {
    let visible = signal(true);
    let shown = memo(move || visible.get());
    view! {
        <view>
            <Show when={shown}>
                <view aria:label="branch"><text>"shown"</text></view>
            </Show>
            <button
                aria:label="toggle-show"
                on:click={move || visible.set(!visible.get())}
            >"toggle"</button>
        </view>
    }
}

/// 覆盖元素、文本、组件、Show 与 For 五种节点。
#[component]
fn ArenaList(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let seed = move || {
        seed_store
            .insert_batch((0..2).map(|index| format!("r{index}")))
            .expect("seed the rows");
    };
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
            <text>"plain"</text>
            <ArenaShow />
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let store = row_store.clone();
                    view! {
                        <ArenaRow id={row.id()} store={store} />
                    }
                }}
            </For>
        </view>
    }
}

fn fixture() -> (Runtime, WindowCtx) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = store.clone();
            view! { <ArenaList store={store} /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("Seed").expect("seed the rows");
    (app, window)
}

/// 当前由 owner 回收的 arena 节点；覆盖文本与结构节点的登记路径。
fn owned_nodes(state: &State) -> Vec<(NodeRef, NodeKindTag)> {
    let mut nodes = Vec::new();
    for record in state.owners.values() {
        for resource in &record.resources {
            if let Resource::Node(node) = resource
                && let Ok(slot) = state.nodes.get(*node)
            {
                nodes.push((*node, slot.kind.expect("listed nodes are live")));
            }
        }
    }
    nodes
}

fn count_kind(nodes: &[(NodeRef, NodeKindTag)], kind: NodeKindTag) -> usize {
    nodes.iter().filter(|(_, actual)| *actual == kind).count()
}

#[test]
fn every_mounted_kind_is_reachable_through_the_node_arena() {
    let (app, window) = fixture();
    let state = app.state.borrow();
    let tree = state.arena_trees[&TreeSlot::Window(window.key)];
    let nodes = owned_nodes(&state);

    assert!(count_kind(&nodes, NodeKindTag::Element) >= 5);
    let texts = count_kind(&nodes, NodeKindTag::Text);
    assert!(texts >= 3);
    assert!(count_kind(&nodes, NodeKindTag::Component) >= 3);
    assert_eq!(count_kind(&nodes, NodeKindTag::Show), 1);
    assert_eq!(count_kind(&nodes, NodeKindTag::For), 1);
    assert_eq!(
        state.nodes.texts.live(),
        texts,
        "every text node owns one text payload"
    );
    assert_eq!(state.nodes.shows.live(), 1);
    assert_eq!(state.nodes.forces.live(), 1);

    let mut roots = 0;
    let mut elements = 0;
    for (node, kind) in &nodes {
        let slot = state.nodes.get(*node).expect("listed nodes are live");
        assert_eq!(
            slot.tree, tree,
            "every mounted node belongs to the window tree"
        );
        match slot.parent {
            Some(parent) => {
                assert!(
                    state.nodes.get(parent).is_ok(),
                    "the parent link never dangles"
                );
            }
            None => roots += 1,
        }
        match kind {
            NodeKindTag::Element => {
                elements += 1;
                let payload = slot.payload as usize;
                let element = state
                    .elements
                    .get(payload)
                    .expect("the element payload index is live");
                assert_eq!(
                    element.id.node(),
                    *node,
                    "the element resolves back to its node identity"
                );
                assert_eq!(
                    state.tree_for_element(payload),
                    Some(TreeSlot::Window(window.key))
                );
                let aux = state.element_aux(payload);
                for handle in [
                    aux.attrs.raw(),
                    aux.events.raw(),
                    aux.edit.raw(),
                    aux.bindings.raw(),
                    aux.semantics.raw(),
                ] {
                    assert_ne!(handle, u32::MAX, "every element owns auxiliary handles");
                }
            }
            NodeKindTag::Component => {
                let payload = slot.payload as usize;
                assert!(
                    state.components.get(payload).is_some(),
                    "the component payload index is live"
                );
            }
            NodeKindTag::Text | NodeKindTag::Show | NodeKindTag::For => {}
        }
    }
    assert_eq!(roots, 1, "only the window root has no parent");
    assert_eq!(
        state.nodes.aux_live(),
        elements * 5,
        "one auxiliary handle set per live element"
    );
}

#[test]
fn hiding_a_show_branch_releases_nodes_and_aux_handles() {
    let (mut app, _window) = fixture();
    let branch = app
        .presentation()
        .expect("snapshot")
        .find_label("branch")
        .expect("the active branch")
        .id();
    assert_eq!(
        branch.presentation_key().raw(),
        branch.node().raw(),
        "NodeId and PresentationKey share one encoding"
    );

    let before = {
        let state = app.state.borrow();
        (state.nodes.live(), state.nodes.storage_len())
    };
    let (aux_before, texts_before, shows_before, forces_before) = {
        let state = app.state.borrow();
        (
            state.nodes.aux_live(),
            state.nodes.texts.live(),
            state.nodes.shows.live(),
            state.nodes.forces.live(),
        )
    };
    assert_eq!(aux_before % 5, 0);

    app.click_label("toggle-show").expect("hide the branch");
    assert!(!app.texts().iter().any(|text| text == "shown"));
    assert_eq!(
        app.node_status(branch),
        NodeStatus::Stale,
        "the hide retires the old element identity"
    );
    {
        let state = app.state.borrow();
        assert_eq!(
            state.nodes.live(),
            before.0 - 3,
            "the branch view, its text element and raw text node were released"
        );
        assert_eq!(
            state.nodes.storage_len(),
            before.1,
            "release keeps slots for reuse"
        );
        assert_eq!(
            state.nodes.aux_live(),
            aux_before - 10,
            "both retired elements return their auxiliary handles"
        );
        assert_eq!(
            state.nodes.texts.live(),
            texts_before - 1,
            "the branch text payload is released"
        );
        assert_eq!(state.nodes.shows.live(), shows_before);
        assert_eq!(state.nodes.forces.live(), forces_before);
        assert!(
            matches!(
                state.nodes.get(branch.node()),
                Err(NodeError::Vacant { .. } | NodeError::StaleGeneration { .. })
            ),
            "the arena rejects the retired identity"
        );
    }

    app.click_label("toggle-show")
        .expect("show the branch again");
    let fresh = app
        .presentation()
        .expect("snapshot")
        .find_label("branch")
        .expect("the remounted branch")
        .id();
    assert_ne!(fresh, branch, "a reused arena slot gets a new generation");
    assert_eq!(app.node_status(fresh), NodeStatus::Live);
    let state = app.state.borrow();
    assert_eq!(state.nodes.live(), before.0, "the live set is restored");
    assert_eq!(
        state.nodes.storage_len(),
        before.1,
        "the remount reuses arena slots"
    );
    assert_eq!(
        state.nodes.aux_live(),
        aux_before,
        "the remount reserves a fresh handle set"
    );
    assert_eq!(state.nodes.texts.live(), texts_before);
    assert_eq!(state.nodes.shows.live(), shows_before);
    assert_eq!(state.nodes.forces.live(), forces_before);
}
