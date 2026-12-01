use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="pt-2 pr-3 pb-1 pl-4 min-w-10 max-h-12 self-center rounded-full leading-loose text-center border-t-2 border-none selected:bg-accent open:bg-danger invalid:border-accent placeholder:text-muted read-only:text-disabled indeterminate:bg-accent drag-over:bg-accent-pressed highlighted:bg-control hover:bg-control-hover">
            "Extended"
        </view>
    };
}
