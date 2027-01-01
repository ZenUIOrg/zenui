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

fn bad(rows: Memo<RowSet>) -> MountResult<MountPlan> {
    view! {
        <For each={rows} key={|row: &Item| row.id}>
            {|_row: RowView<Item>| view! { <text>"row"</text> }}
        </For>
    }
}

fn main() {}
