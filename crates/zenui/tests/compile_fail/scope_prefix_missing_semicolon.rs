use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        scope = SHEET
        <text>"x"</text>
    };
}
