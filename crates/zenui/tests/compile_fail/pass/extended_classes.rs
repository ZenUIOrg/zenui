use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="pt-2 pr-3 pb-1 pl-4 min-w-10 max-h-12 self-center rounded-full leading-loose text-start text-end text-center rtl:-scale-x-100 border-t-2 border-none relative absolute static inset-1 inset-x-2 inset-y-3 top-2 right-3 bottom-4 left-6 h-full aspect-square aspect-video data-selected:bg-primary data-open:bg-destructive data-invalid:border-primary placeholder:text-muted-foreground read-only:text-disabled-foreground indeterminate:bg-primary data-drag-over:bg-primary-pressed data-highlighted:bg-muted hover:bg-muted-hover overflow-hidden overflow-x-auto overflow-y-scroll overflow-visible">
            "Extended"
        </view>
        <view class="cursor-default cursor-text cursor-pointer cursor-grab cursor-grabbing cursor-col-resize cursor-row-resize cursor-not-allowed">
            "Cursors"
        </view>
        <view class="shadow-none shadow-sm shadow-md shadow-lg transition-none duration-150 transition duration-300 translate-x-1 translate-y-2 scale-95 scale-100 scale-105 rotate-90 rotate-180 rotate-270 hover:shadow-lg hover:translate-y-2 hover:scale-105">
            "Effects"
        </view>
    };
}
