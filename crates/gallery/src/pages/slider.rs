//! `Slider` 交互工作台：单值、双端范围（最小间距约束）、垂直轨道与 240Hz 响应式零分配百分比布局。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    Slider,
};
use zenui::ui::{DirectionProp, SliderChange, SliderContext, SliderOrientation};

/// `zenui::shadcn::Slider` 交互工作台页面。
#[component]
pub fn SliderPage(#[optional] direction: DirectionProp) -> MountResult<MountPlan> {
    let volume = signal(60.0_f64);
    let price_range = signal((25.0_f64, 75.0_f64));
    let gain = signal(40.0_f64);

    let summary = memo(move || {
        let (lo, hi) = price_range.get();
        format!(
            "Vol {:.0}% · Range ${:.0}–${:.0} · Gain {:.0}",
            volume.get(),
            lo,
            hi,
            gain.get()
        )
    });

    let volume_ctx = SliderContext::builder(volume)
        .min(0.0)
        .max(100.0)
        .step(1.0)
        .direction(direction.clone())
        .format(|v| format!("{v:.0}%"))
        .on_value_change(SliderChange::single(move |v, _| volume.set(v)))
        .build();

    let range_ctx = SliderContext::builder(price_range)
        .min(0.0)
        .max(100.0)
        .step(5.0)
        .min_steps_between_thumbs(2)
        .direction(direction.clone())
        .format(|v| format!("${v:.0}"))
        .on_value_change(SliderChange::range(move |lo, hi, _| {
            price_range.set((lo, hi));
        }))
        .build();

    let vertical_ctx = SliderContext::builder(gain)
        .min(0.0)
        .max(100.0)
        .step(5.0)
        .orientation(SliderOrientation::Vertical)
        .on_value_change(SliderChange::single(move |v, _| gain.set(v)))
        .build();

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Single & Multi-Thumb Range Sliders"</CardTitle>
                    <CardDescription>
                        "Pure CSS percentage layout (responsive to any width/DPI/RTL) with zero track_length hack and neighbor-bounded UIA RangeValue."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{summary}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-6">
                    <view class="flex flex-col gap-2 bg-transparent max-w-md">
                        <view class="flex flex-row items-center justify-between bg-transparent">
                            <text class="text-sm font-medium">"Master Volume"</text>
                            <text class="text-xs text-muted-foreground tabular-nums">{move || format!("{:.0}%", volume.get())}</text>
                        </view>
                        <Slider
                            context={volume_ctx}
                            thumb_labels={vec![String::from("Master Volume")]}
                        />
                    </view>

                    <view class="flex flex-col gap-2 bg-transparent max-w-md">
                        <view class="flex flex-row items-center justify-between bg-transparent">
                            <text class="text-sm font-medium">"Price Range (min gap = 10)"</text>
                            <text class="text-xs text-muted-foreground tabular-nums">{move || {
                                let (lo, hi) = price_range.get();
                                format!("${lo:.0} – ${hi:.0}")
                            }}</text>
                        </view>
                        <Slider
                            context={range_ctx}
                            thumb_labels={vec![String::from("Minimum price"), String::from("Maximum price")]}
                        />
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Vertical & Disabled Sliders"</CardTitle>
                    <CardDescription>"Vertical tracks grow upward; disabled sliders remain non-interactive."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-row items-center gap-12 py-2">
                    <view class="flex flex-col items-center gap-3 bg-transparent">
                        <view class="h-44 flex items-center justify-center bg-transparent">
                            <Slider
                                context={vertical_ctx}
                                thumb_labels={vec![String::from("Channel Gain")]}
                            />
                        </view>
                        <text class="text-xs text-muted-foreground tabular-nums">{move || format!("{:.0} dB", gain.get())}</text>
                    </view>

                    <view class="flex-1 max-w-xs flex flex-col gap-2 bg-transparent">
                        <text class="text-xs font-medium text-muted-foreground">"Disabled (35%)"</text>
                        <Slider
                            value={35.0}
                            direction={direction}
                            disabled={true}
                            thumb_labels={vec![String::from("Locked level")]}
                        />
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
