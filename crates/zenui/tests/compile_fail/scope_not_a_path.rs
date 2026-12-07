use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        scope = 123;
        <text>"x"</text>
    };
}
