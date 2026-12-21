//! 展示页面：排版、颜色、卡片、图标、图像、边框、阴影与绘制变换。

use zenui::prelude::*;
use zenui::style::ObjectFit;
use zenui::ui::{
    Avatar, AvatarImageState, AvatarOptions, AvatarSize, Image, ImageOptions, ImageRadius, Label,
};

/// 排版、颜色、卡片、图标、图像、边框、阴影与绘制变换。
#[component]
pub(crate) fn DisplayPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Display"</text>
            <text class="text-sm text-muted">
                "Typography, elevation, vector icons, images, borders and paint transforms."
            </text>
            <view class="flex flex-col gap-1 p-3 bg-surface border rounded-md">
                <text class="text-xs text-muted">"Component layer"</text>
                <Label text="Label component from zenui::ui" />
                <view class="flex flex-row gap-2 items-center">
                    <Avatar name="Ada Lovelace" options={AvatarOptions::default()} />
                    <Avatar
                        name="Grace Hopper"
                        options={AvatarOptions::default()
                            .image("checker")
                            .size(AvatarSize::Large)}
                    />
                    <Avatar
                        name="Loading Ada"
                        options={AvatarOptions::default()
                            .image("checker")
                            .image_state(AvatarImageState::Loading)}
                    />
                    <Avatar
                        name="Failed Ada"
                        options={AvatarOptions::default()
                            .image("checker")
                            .fallback_icon("eye")
                            .image_state(AvatarImageState::Failed)}
                    />
                </view>
            </view>
            <view class="flex flex-col gap-1">
                <text class="text-xs text-muted">"Typography"</text>
                <text class="text-xl font-bold">"Extra large bold"</text>
                <text class="text-lg font-semibold">"Large semibold"</text>
                <text class="text-base">"Base regular text"</text>
                <text class="text-sm text-muted">"Small muted text"</text>
                <text class="text-xs text-muted">"Extra small muted text"</text>
                <view class="flex flex-row gap-4 pt-2">
                    <text class="text-sm font-semibold text-balance" style:width={once(px(210.0))}>
                        "Balanced heading splits lines evenly across the container width"
                    </text>
                    <text class="text-sm text-pretty" style:width={once(px(210.0))}>
                        "Pretty wrapping avoids leaving a lone trailing orphan word behind"
                    </text>
                    <text class="text-sm text-justify" style:width={once(px(210.0))}>
                        "Justified lines stretch interior word spacing while leaving the last line natural."
                    </text>
                    <view class="flex flex-col gap-1" style:width={once(px(180.0))}>
                        <text class="text-xs uppercase antialiased">"uppercase smoothed"</text>
                        <text class="text-xs whitespace-pre-wrap">"Pre-wrap\n  preserves spaces"</text>
                    </view>
                </view>
            </view>
            <view class="flex flex-row gap-4">
                <view class="flex flex-col gap-1 p-4 bg-surface border rounded-md shadow-sm" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Small shadow"</text>
                    <text class="text-xs text-muted">"shadow-sm rounded-md border"</text>
                </view>
                <view class="flex flex-col gap-1 p-4 bg-surface rounded-md shadow-md" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Medium shadow"</text>
                    <text class="text-xs text-muted">"shadow-md rounded-md"</text>
                </view>
                <view class="flex flex-col gap-1 p-4 bg-surface rounded-full shadow-lg" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Full radius"</text>
                    <text class="text-xs text-muted">"shadow-lg rounded-full"</text>
                </view>
                <view
                    class="flex flex-row items-center gap-[4px] p-[12px] w-[200px] bg-linear-to-r from-[#2563eb] to-[#7c3aed] rounded-tl-[16px] rounded-br-[16px] border-[2px] border-dashed border-t-[#ef4444] border-b-[#22c55e] shadow-[inset_0_2px_4px_rgba(0,0,0,0.25),0_4px_8px_rgba(37,99,235,0.35)] skew-x-3 before:content-['*'] before:text-[#facc15] after:content-['S03'] after:text-[#e0f2fe]"
                >
                    <text class="text-xs text-[#ffffff]">"Gradient & pseudo"</text>
                </view>
            </view>
            <view class="flex flex-col gap-2">
                <text class="text-xs text-muted">"Vector icons"</text>
                <view class="grid grid-cols-9 gap-2">
                    <icon name="check" class="w-6 h-6" />
                    <icon name="chevron-down" class="w-6 h-6" />
                    <icon name="x" class="w-6 h-6" />
                    <icon name="plus" class="w-6 h-6" />
                    <icon name="eye" class="w-6 h-6" />
                    <icon name="calendar" class="w-6 h-6" />
                    <icon name="star" class="w-6 h-6" />
                    <icon name="search" class="w-6 h-6" />
                    <icon name="loader" class="w-6 h-6" />
                </view>
            </view>
            <view class="flex flex-row gap-4 items-center">
                <view class="flex flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"contain"</text>
                    <Image
                        source="checker"
                        alt="Checkerboard contained"
                        options={ImageOptions::default()
                            .fit(ObjectFit::Contain)
                            .radius(ImageRadius::Small)
                            .width(px(96.0))
                            .height(px(64.0))}
                    />
                </view>
                <view class="flex flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"cover"</text>
                    <Image
                        source="checker"
                        alt="Checkerboard cropped"
                        options={ImageOptions::default()
                            .fit(ObjectFit::Cover)
                            .radius(ImageRadius::Full)
                            .width(px(72.0))
                            .height(px(72.0))}
                    />
                </view>
                <view class="flex flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"none"</text>
                    <Image
                        source="checker"
                        alt=""
                        options={ImageOptions::default()
                            .fit(ObjectFit::None)
                            .width(px(40.0))
                            .height(px(40.0))
                            .decorative()}
                    />
                </view>
                <view class="flex flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"loading"</text>
                    <Image
                        source=""
                        alt="Checkerboard loading"
                        options={ImageOptions::default()
                            .width(px(72.0))
                            .height(px(40.0))}
                    />
                </view>
                <view class="flex flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"failed"</text>
                    <Image
                        source="checker"
                        alt="Checkerboard failed"
                        options={ImageOptions::default()
                            .failed(true)
                            .width(px(72.0))
                            .height(px(40.0))}
                    />
                </view>
            </view>
            <view class="flex flex-row gap-4 items-center">
                <view class="p-3 bg-surface border rounded-md" style:width={once(px(160.0))}>
                    <text class="text-sm">"1 px border"</text>
                </view>
                <view class="p-3 bg-surface border-accent rounded-md border" style:width={once(px(160.0))}>
                    <text class="text-sm">"Accent border"</text>
                </view>
                <view class="p-3 bg-surface rounded-md ring" style:width={once(px(160.0))}>
                    <text class="text-sm">"Ring outline"</text>
                </view>
                <view class="p-3 bg-accent text-inverse rounded-md opacity-75" style:width={once(px(160.0))}>
                    <text class="text-sm">"75% opacity"</text>
                </view>
                <view
                    class="p-[12px] w-[160px] bg-[#ffffff] rounded-[8px] border-[3px] border-double border-[#2563eb] outline-[2px] outline-dashed outline-[#ef4444] outline-offset-[2px]"
                >
                    <text class="text-sm">"Double + dashed"</text>
                </view>
            </view>
            <view class="flex flex-row gap-6 items-center" style:height={once(px(120.0))}>
                <view class="p-3 bg-control rounded-md translate-x-2" style:width={once(px(120.0))}>
                    <text class="text-xs">"translate-x-2"</text>
                </view>
                <view class="p-3 bg-control rounded-md scale-95" style:width={once(px(120.0))}>
                    <text class="text-xs">"scale-95"</text>
                </view>
                <view class="p-3 bg-control rounded-md rotate-90" style:width={once(px(80.0))} style:height={once(px(80.0))}>
                    <text class="text-xs">"rotate-90"</text>
                </view>
            </view>
        </view>
    }
}
