//! 展示页面：排版、颜色、卡片、图标、图像、边框、阴影与绘制变换。

use zenui::prelude::*;
use zenui::style::ObjectFit;
use zenui::style::token::ColorToken;
use zenui::ui::{
    Avatar, AvatarImageState, AvatarOptions, AvatarSize, Image, ImageOptions, ImageRadius, Label,
};

/// 排版、颜色、卡片、图标、图像、边框、阴影与绘制变换。
#[component]
pub(crate) fn DisplayPage() -> MountResult<MountPlan> {
    let primary = Color::Token(ColorToken::Primary);
    let surface = Color::Token(ColorToken::Surface);
    let muted = Color::Token(ColorToken::Muted);
    let success = Color::Token(ColorToken::Success);
    let warning = Color::Token(ColorToken::Warning);
    let info = Color::Token(ColorToken::Info);
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Display"</text>
            <text class="text-sm text-muted">
                "Typography, token colors, elevation, vector icons, images, borders and paint transforms."
            </text>
            <view class="flex-col gap-1 p-3 bg-surface border rounded-md">
                <text class="text-xs text-muted">"Component layer"</text>
                <Label text="Label component from zenui::ui" />
                <view class="flex-row gap-2 items-center">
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
            <view class="flex-row gap-6">
                <view class="flex-col gap-1">
                    <text class="text-xs text-muted">"Typography"</text>
                    <text class="text-xl font-bold">"Extra large bold"</text>
                    <text class="text-lg font-semibold">"Large semibold"</text>
                    <text class="text-base">"Base regular text"</text>
                    <text class="text-sm text-muted">"Small muted text"</text>
                    <text class="text-xs text-muted">"Extra small muted text"</text>
                </view>
                <view class="flex-col gap-2">
                    <text class="text-xs text-muted">"Token colors"</text>
                    <view class="flex-row gap-2">
                        <Swatch label="Primary" color={primary} />
                        <Swatch label="Surface" color={surface} />
                        <Swatch label="Muted" color={muted} />
                        <Swatch label="Success" color={success} />
                        <Swatch label="Warning" color={warning} />
                        <Swatch label="Info" color={info} />
                    </view>
                </view>
            </view>
            <view class="flex-row gap-4">
                <view class="flex-col gap-1 p-4 bg-surface border rounded-md shadow-sm" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Small shadow"</text>
                    <text class="text-xs text-muted">"shadow-sm rounded-md border"</text>
                </view>
                <view class="flex-col gap-1 p-4 bg-surface rounded-md shadow-md" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Medium shadow"</text>
                    <text class="text-xs text-muted">"shadow-md rounded-md"</text>
                </view>
                <view class="flex-col gap-1 p-4 bg-surface rounded-full shadow-lg" style:width={once(px(220.0))}>
                    <text class="text-sm font-semibold">"Full radius"</text>
                    <text class="text-xs text-muted">"shadow-lg rounded-full"</text>
                </view>
            </view>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Vector icons"</text>
                <view class="grid grid-cols-4 gap-2">
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="check" class="w-6 h-6" />
                        <text class="text-xs">"check"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="chevron-down" class="w-6 h-6" />
                        <text class="text-xs">"chevron-down"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="x" class="w-6 h-6" />
                        <text class="text-xs">"x"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="search" class="w-6 h-6" />
                        <text class="text-xs">"search"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="calendar" class="w-6 h-6" />
                        <text class="text-xs">"calendar"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="star" class="w-6 h-6" />
                        <text class="text-xs">"star"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="eye" class="w-6 h-6" />
                        <text class="text-xs">"eye"</text>
                    </view>
                    <view class="flex-row gap-2 items-center p-2 bg-surface border rounded-md">
                        <icon name="drag-handle" class="w-6 h-6" />
                        <text class="text-xs">"drag-handle"</text>
                    </view>
                </view>
            </view>
            <view class="flex-row gap-4 items-center">
                <view class="flex-col gap-1 items-center">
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
                <view class="flex-col gap-1 items-center">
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
                <view class="flex-col gap-1 items-center">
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
                <view class="flex-col gap-1 items-center">
                    <text class="text-xs text-muted">"loading"</text>
                    <Image
                        source=""
                        alt="Checkerboard loading"
                        options={ImageOptions::default()
                            .width(px(72.0))
                            .height(px(40.0))}
                    />
                </view>
                <view class="flex-col gap-1 items-center">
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
            <view class="flex-row gap-4 items-center">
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
            </view>
            <view class="flex-row gap-6 items-center" style:height={once(px(120.0))}>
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

/// 一个 token 颜色样本：色块与名称。
#[component]
fn Swatch(label: &'static str, color: Color) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-1" style:width={once(px(72.0))}>
            <view class="h-8 rounded-md border" style:background={once(color)} />
            <text class="text-xs text-muted">{label}</text>
        </view>
    }
}
