use zenui::prelude::*;

#[component]
fn ValueHandlerHost() -> MountResult<MountPlan> {
    let store = Store::new();
    view! {
        <view>
            <button
                on:focus={|_event: FocusEvent| {}}
                on:blur={|_event: BlurEvent| ()}
            >"Unit"</button>
            <button on:focus={move |_event: FocusEvent| store.insert("row")}>"Write"</button>
        </view>
    }
}

fn main() {
    let _ = ValueHandlerHost;
}
