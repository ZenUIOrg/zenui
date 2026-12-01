use zenui::prelude::*;
use zenui::style::vocabulary::Role;

fn build(pressed: Signal<bool>, role: Signal<Role>) -> MountResult<MountPlan> {
    view! {
        <view role="tree" label="tree">
            <view
                role={role}
                expanded={false}
                selected={true}
                level="2"
                aria:pressed={pressed}
                orientation="vertical"
                value-min="-1"
                value-max="10"
                labelled-by="tree"
                controls="tree"
            >
                <text>"item"</text>
            </view>
            <checkbox checked={true} />
        </view>
    }
}

fn main() {
    let _ = build;
}
