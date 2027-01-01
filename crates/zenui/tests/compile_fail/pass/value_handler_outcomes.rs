use zenui::model::StoreError;
use zenui::prelude::*;

#[component]
fn ValueHandlerHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                on:focus={|_event: FocusEvent| {}}
                on:blur={|_event: BlurEvent| ()}
            >"Unit"</button>
            <button
                on:focus={|_event: FocusEvent| -> Result<(), StoreError> { Ok(()) }}
                on:blur={|_event: BlurEvent| HandlerOutcome::Ok}
            >"Write"</button>
        </view>
    }
}

fn main() {
    let _ = ValueHandlerHost;
}
