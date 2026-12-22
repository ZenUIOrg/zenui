use zenui::prelude::*;

#[component]
fn ContainedBox() -> MountResult<MountPlan> {
    css! {
        .card {
            will-change: opacity, transform;
            contain: layout paint;
        }
        .reset {
            all: unset;
            display: block;
            cursor: default;
        }
    }
    view! {
        <view class="card will-change-transform contain-layout contain-paint">
            <view class="reset" style="contain: inline-size; will-change: scroll-position" />
        </view>
    }
}

fn main() {
    let _ = ContainedBox;
}
