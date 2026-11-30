use zenui::prelude::*;

fn main() {
    let _ = view! {
        <button aria:label="probe" on:focus={|_event: FocusEvent| 1_u8}>"Probe"</button>
    };
}
