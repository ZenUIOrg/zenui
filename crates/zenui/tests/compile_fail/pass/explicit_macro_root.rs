use zenui::prelude::*;

#[component(root = ::zenui)]
fn Explicit() -> MountResult<MountPlan> {
    view! {
        root = ::zenui;
        <text>"explicit"</text>
    }
}

fn main() {
    let _: MountResult<MountPlan> = view! {
        root = ::zenui;
        <Explicit />
    };
}
