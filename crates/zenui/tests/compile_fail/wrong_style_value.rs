use zenui::prelude::*;

fn main() {
    let color = Color::Token(zenui::style::token::ColorToken::Primary);
    let _: MountResult<MountPlan> = view! { <view style:width={color}>"Add"</view> };
}
