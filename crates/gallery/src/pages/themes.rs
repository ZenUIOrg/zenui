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
    let muted_foreground = Color::Token(ColorToken::MutedForeground);
    let border = Color::Token(ColorToken::Border);
    let primary = Color::Token(ColorToken::Primary);
    let primary_foreground = Color::Token(ColorToken::PrimaryForeground);
    let destructive = Color::Token(ColorToken::Destructive);
    let ring = Color::Token(ColorToken::Ring);
    let success = Color::Token(ColorToken::Success);
    let warning = Color::Token(ColorToken::Warning);
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Themes"</text>
            <text class="text-sm text-muted">
                "Every cell is rendered under light, dark and the fixed high-contrast sample theme."
            </text>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Color tokens"</text>
                <view class="flex-row flex-wrap gap-3">
                    <Swatch label="Background" color={background} />
                    <Swatch label="Surface" color={surface} />
                    <Swatch label="Foreground" color={foreground} />
                    <Swatch label="Muted" color={muted} />
                    <Swatch label="Muted foreground" color={muted_foreground} />
                    <Swatch label="Border" color={border} />
                    <Swatch label="Primary" color={primary} />
                    <Swatch label="Primary foreground" color={primary_foreground} />
                    <Swatch label="Destructive" color={destructive} />
                    <Swatch label="Ring" color={ring} />
                    <Swatch label="Success" color={success} />
                    <Swatch label="Warning" color={warning} />
                </view>
            </view>
            <view class="flex-row gap-6">
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(280.0))}>
                    <text class="text-xs text-muted">"Text roles"</text>
                    <text class="text-base">"Default foreground"</text>
                    <text class="text-base text-muted">"Muted foreground"</text>
                    <text class="text-base text-disabled">"Disabled foreground"</text>
                    <view class="p-2 bg-accent rounded-sm">
                        <text class="text-sm text-inverse">"Inverse on accent"</text>
                    </view>
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(320.0))}>
                    <text class="text-xs text-muted">"Palette controls"</text>
                    <view class="flex-row gap-2 items-center">
                        <button class="bg-accent text-inverse rounded-md px-3 py-1" label="Primary sample">"Primary"</button>
                        <button class="bg-control rounded-md px-3 py-1" label="Control sample">"Control"</button>
                        <button class="bg-danger text-inverse rounded-md px-3 py-1" label="Danger sample">"Danger"</button>
                    </view>
                    <view class="flex-row gap-2 items-center">
                        <checkbox label="Checked sample" checked={true} />
                        <checkbox label="Unchecked sample" checked={false} />
                        <text-input label="Input sample" placeholder="Input" />
                    </view>
                </view>
            </view>
            <view class="flex-row gap-3 items-center">
                <text class="text-sm">"Theme mode and palette come from the same scene environment."</text>
                <view class="px-2 py-1 bg-control rounded-full ring">
                    <text class="text-xs">"ring token"</text>
                </view>
            </view>
        </view>
    }
}

/// 一个 token 颜色样本：色块与名称。
#[component]
fn Swatch(label: &'static str, color: Color) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-1" style:width={once(px(96.0))}>
            <view class="h-8 rounded-md border" style:background={once(color)} />
            <text class="text-xs text-muted">{label}</text>
        </view>
    }
}
