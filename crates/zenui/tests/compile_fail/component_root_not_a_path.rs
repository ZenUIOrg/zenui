use zenui::prelude::*;

#[component(root = "zenui")]
fn Broken() -> MountResult<MountPlan> {
    view! { <text>"x"</text> }
}

fn main() {
    let _ = Broken::builder().mount();
}
