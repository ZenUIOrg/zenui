use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="pt-2 pr-3 pb-1 pl-4 min-w-10 max-h-12 self-center rounded-full leading-loose text-start text-end text-center mirror-rtl border-t-2 border-none relative absolute static inset-1 inset-x-2 inset-y-3 top-2 right-3 bottom-4 left-6 h-full aspect-square aspect-video selected:bg-accent open:bg-danger invalid:border-accent placeholder:text-muted read-only:text-disabled indeterminate:bg-accent drag-over:bg-accent-pressed highlighted:bg-control hover:bg-control-hover overflow-hidden overflow-x-auto overflow-y-scroll overflow-visible scrollbar-auto scrollbar-thin scrollbar-none">
            "Extended"
        </view>
        <view class="cursor-default cursor-text cursor-pointer cursor-grab cursor-grabbing cursor-col-resize cursor-row-resize cursor-not-allowed">
            "Cursors"
        </view>
    };
}
