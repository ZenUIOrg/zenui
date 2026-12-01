use zenui::prelude::*;

fn build(pressed: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view role="tree" aria:label="tree">
            <view
                role="treeitem"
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
        </view>
    }
}

fn main() {
    let _ = build;
}
