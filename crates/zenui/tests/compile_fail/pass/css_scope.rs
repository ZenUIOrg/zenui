#![allow(unused_braces)]

//! `css!` 作用域表：hook 由同一组件的 `css!` 选择器声明，`group`/`peer` 是
//! 内置标记；子组件的根元素属于父作用域。

use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! {
        .card { --sheen: oklch(1 0 0 / 0.35); }

        [data-slot="row"]:has(:checked) [data-slot="label"] { color: var(--color-brand); }
        .card .label { color: var(--color-brand); }

        [data-slot="rows"] { grid-template-columns: 1fr; }
        @container (width >= 30rem) {
            [data-slot="rows"] { grid-template-columns: repeat(2, minmax(0, 1fr)); }
        }

        [data-slot="progress"]::after {
            content: "";
            position: absolute;
            inset: 0;
            background: linear-gradient(90deg, transparent, var(--sheen), transparent);
            animation: sheen 1.6s linear infinite;
        }
        @media (prefers-reduced-motion: reduce) {
            [data-slot="progress"]::after { animation: none; }
        }
        @keyframes sheen {
            from { translate: -100% 0; }
            to { translate: 100% 0; }
        }
    }
    view! {
        <view class="card group peer/sidebar flex gap-3">
            <text class="label">"label"</text>
            <Probe />
        </view>
    }
}

#[component]
fn Probe() -> MountResult<MountPlan> {
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
