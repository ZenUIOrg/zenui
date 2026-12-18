//! RTL 页面：逻辑对齐、行序、组件逻辑边与方向性图标。
//!
//! 页面本身不读取方向；矩阵在 LTR 与 RTL 两种环境下挂载同一棵树。

use zenui::prelude::*;
use zenui::ui::{Button, ButtonOptions, TabEntry, Tabs, TabsOptions};

/// 逻辑对齐、行序、组件逻辑边与方向性图标。
#[component]
pub(crate) fn RtlPage() -> MountResult<MountPlan> {
    let tab = signal(Some(0_usize));
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"RTL and logical alignment"</text>
            <text class="text-sm text-muted">
                "The same tree is rendered in LTR and RTL cells; flex order, alignment, directional icons and tab strips flip."
            </text>
            <view class="flex flex-row justify-between items-center p-3 bg-control rounded-md">
                <text class="text-sm">"Inline start"</text>
                <text class="text-sm">"Center"</text>
                <text class="text-sm">"Inline end"</text>
            </view>
            <view class="flex flex-row gap-3 items-center">
                <icon name="chevron-right" class="mirror-rtl w-4 h-4" />
                <text class="text-sm">"mirror-rtl chevron-right"</text>
                <icon name="chevron-left" class="w-4 h-4" />
                <text class="text-sm">"unmirrored chevron-left"</text>
                <Button
                    label="Continue"
                    on_click={|| {}}
                    options={ButtonOptions::default().icon("chevron-right")}
                />
            </view>
            <view class="flex flex-col gap-1 p-3 bg-surface border rounded-md" style:width={once(px(360.0))}>
                <text class="text-sm text-start">"text-start follows the inline start."</text>
                <text class="text-sm text-center">"text-center stays centered."</text>
                <text class="text-sm text-end">"text-end follows the inline end."</text>
            </view>
            <Tabs
                tabs={vec![
                    TabEntry::new("First").content(|| -> MountResult<MountPlan> {
                        view! { <text class="text-sm">"The selected tab controls this panel."</text> }
                    }),
                    TabEntry::new("Second").content(|| -> MountResult<MountPlan> {
                        view! { <text class="text-sm">"Tab order follows the logical sequence."</text> }
                    }),
                ]}
                selected={tab}
                on_change={move |index: usize, _| tab.set(Some(index))}
                options={TabsOptions::default()}
            />
            <view class="flex flex-row gap-2 items-center p-3 bg-control rounded-md">
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"First"</text>
                </view>
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"Second"</text>
                </view>
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"Third"</text>
                </view>
            </view>
        </view>
    }
}
