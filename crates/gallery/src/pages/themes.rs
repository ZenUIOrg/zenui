//! 主题页面：token 颜色、调色板控件与文本角色。

use zenui::prelude::*;
use zenui::style::token::ColorToken;

/// 三种主题都会改变的 token 样本。
#[component]
pub(crate) fn ThemesPage() -> MountResult<MountPlan> {
    let background = Color::Token(ColorToken::Background);
    let surface = Color::Token(ColorToken::Surface);
    let foreground = Color::Token(ColorToken::Foreground);
    let muted = Color::Token(ColorToken::Muted);
    let muted_hover = Color::Token(ColorToken::MutedHover);
    let muted_pressed = Color::Token(ColorToken::MutedPressed);
    let muted_foreground = Color::Token(ColorToken::MutedForeground);
    let disabled_foreground = Color::Token(ColorToken::DisabledForeground);
    let border = Color::Token(ColorToken::Border);
    let input = Color::Token(ColorToken::Input);
    let primary = Color::Token(ColorToken::Primary);
    let primary_hover = Color::Token(ColorToken::PrimaryHover);
    let primary_pressed = Color::Token(ColorToken::PrimaryPressed);
    let primary_foreground = Color::Token(ColorToken::PrimaryForeground);
    let destructive = Color::Token(ColorToken::Destructive);
    let destructive_hover = Color::Token(ColorToken::DestructiveHover);
    let destructive_foreground = Color::Token(ColorToken::DestructiveForeground);
    let ring = Color::Token(ColorToken::Ring);
    let ring_border = Color::Token(ColorToken::RingBorder);
    let overlay = Color::Token(ColorToken::Overlay);
    let shadow = Color::Token(ColorToken::Shadow);
    let success = Color::Token(ColorToken::Success);
    let warning = Color::Token(ColorToken::Warning);
    let info = Color::Token(ColorToken::Info);
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Themes"</text>
            <text class="text-sm text-muted">
                "Every cell is rendered under light, dark and the fixed high-contrast sample theme."
            </text>
            <view class="flex flex-col gap-2">
                <text class="text-xs text-muted">"24 color roles (names follow the strip order)"</text>
                <view class="flex flex-col gap-1">
                    <view class="flex flex-row gap-1">
                        <view class="flex-1 h-6 rounded-sm border" label="Background" style:background={once(background)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Surface" style:background={once(surface)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Foreground" style:background={once(foreground)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Muted" style:background={once(muted)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Muted hover" style:background={once(muted_hover)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Muted pressed" style:background={once(muted_pressed)} />
                    </view>
                    <view class="flex flex-row gap-1">
                        <view class="flex-1 h-6 rounded-sm border" label="Muted foreground" style:background={once(muted_foreground)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Disabled foreground" style:background={once(disabled_foreground)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Border" style:background={once(border)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Input" style:background={once(input)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Primary" style:background={once(primary)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Primary hover" style:background={once(primary_hover)} />
                    </view>
                    <view class="flex flex-row gap-1">
                        <view class="flex-1 h-6 rounded-sm border" label="Primary pressed" style:background={once(primary_pressed)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Primary foreground" style:background={once(primary_foreground)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Destructive" style:background={once(destructive)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Destructive hover" style:background={once(destructive_hover)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Destructive foreground" style:background={once(destructive_foreground)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Ring" style:background={once(ring)} />
                    </view>
                    <view class="flex flex-row gap-1">
                        <view class="flex-1 h-6 rounded-sm border" label="Ring border" style:background={once(ring_border)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Overlay" style:background={once(overlay)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Shadow" style:background={once(shadow)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Success" style:background={once(success)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Warning" style:background={once(warning)} />
                        <view class="flex-1 h-6 rounded-sm border" label="Info" style:background={once(info)} />
                    </view>
                </view>
                <text class="text-xs text-muted">
                    "background · surface · foreground · muted · muted-hover · muted-pressed | muted-foreground · disabled-foreground · border · input · primary · primary-hover | primary-pressed · primary-foreground · destructive · destructive-hover · destructive-foreground · ring | ring-border · overlay · shadow · success · warning · info"
                </text>
            </view>
            <view class="flex flex-row gap-6">
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(280.0))}>
                    <text class="text-xs text-muted">"Text roles"</text>
                    <text class="text-base">"Default foreground"</text>
                    <text class="text-base text-muted">"Muted foreground"</text>
                    <text class="text-base text-disabled">"Disabled foreground"</text>
                    <view class="p-2 bg-accent rounded-sm">
                        <text class="text-sm text-inverse">"Inverse on accent"</text>
                    </view>
                </view>
            </view>
            <view class="flex flex-row gap-3 items-center">
                <text class="text-sm">"Theme mode and palette come from the same scene environment."</text>
                <view class="px-2 py-1 bg-control rounded-full ring">
                    <text class="text-xs">"ring token"</text>
                </view>
            </view>
        </view>
    }
}
