use zenui::prelude::*;
use zenui::style::vocabulary::Role;

fn build(pressed: Signal<bool>, role: Signal<Role>) -> MountResult<MountPlan> {
    let target = element_ref();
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
                value-step="0.5"
                multi-selectable={false}
                labelled-by={target}
                controls={target}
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
