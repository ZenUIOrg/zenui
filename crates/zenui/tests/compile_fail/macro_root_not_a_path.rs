use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        root = "zenui";
        <text>"x"</text>
    };
}
