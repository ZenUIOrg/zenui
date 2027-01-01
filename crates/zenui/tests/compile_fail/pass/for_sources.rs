use zenui::prelude::*;

#[derive(Clone)]
struct Item {
    id: u64,
}

impl Row for Item {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

fn with_memo(store: RowStore<Item>, rows: Memo<RowSet>) -> MountResult<MountPlan> {
    view! {
        <For each={rows} store={store} key={|row: &Item| row.id}>
            {|_row: RowView<Item>| view! { <text>"row"</text> }}
        </For>
    }
}

fn with_rowset(store: RowStore<Item>, set: RowSet) -> MountResult<MountPlan> {
    view! {
        <For each={set} store={store} key={|row: &Item| row.id}>
            {|_row: RowView<Item>| view! { <text>"row"</text> }}
        </For>
    }
}

fn with_once(store: RowStore<Item>, set: Once<RowSet>) -> MountResult<MountPlan> {
    view! {
        <For each={set} store={store} key={|row: &Item| row.id}>
            {|_row: RowView<Item>| view! { <text>"row"</text> }}
        </For>
    }
}

fn main() {}
