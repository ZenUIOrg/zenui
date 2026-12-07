//! 嵌套 item 自带作用域：嵌套的 `#[component]` 各自收集自己的 `css!`，由 `macro_rules!`
//! 在函数体里拼出来的也一样；外层只给函数体语句与表达式里的 `view!` 注入作用域表。

use zenui::prelude::*;

#[component]
fn Outer() -> MountResult<MountPlan> {
    css! { .outer { color: blue; } }

    #[component]
    fn Inner() -> MountResult<MountPlan> {
        css! { .inner { color: red; } }
        view! { <view class="inner" /> }
    }

    macro_rules! made {
        ($name:ident) => {
            #[component]
            fn $name() -> MountResult<MountPlan> {
                css! { .made { color: red; } }
                view! { <view class="made" /> }
            }
        };
    }
    made!(Made);

    view! { <view class="outer"><Inner /><Made /></view> }
}

fn main() {
    let _ = Outer::builder().mount();
}
