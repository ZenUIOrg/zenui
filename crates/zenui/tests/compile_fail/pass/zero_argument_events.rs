//! 零参数事件处理器在所有已登记事件槽上编译：宏按槽位的 payload 类型
//! 包装为 typed handler，包装后的闭包不接收 payload，也不能控制 flow。
//! 方案 §16.3/§16.5 的“零参数或一参数”契约由本用例在公开 facade 上固定。

use zenui::prelude::*;

fn click_handlers() -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                on:click={|| {}}
                on:click_capture={|| {}}
                on:click_bubble={|| {}}
                on:dblclick={|| {}}
            >"Click"</button>
        </view>
    }
}

fn keyboard_and_input_handlers(draft: Signal<String>) -> MountResult<MountPlan> {
    view! {
        <view>
            <checkbox on:change={|| {}} />
            <text-input
                value={draft}
                on:input={|| {}}
                on:keydown={|| {}}
                on:keydown_capture={|| {}}
                on:keydown_bubble={|| {}}
                on:focus={|| {}}
                on:blur={|| {}}
                on:compositionstart={|| {}}
                on:compositionupdate={|| {}}
                on:compositionend={|| {}}
                on:compositioncancel={|| {}}
            />
        </view>
    }
}

fn submit_handler() -> MountResult<MountPlan> {
    view! {
        <form on:submit={|| {}}>
            <button type="submit">"Submit"</button>
        </form>
    }
}

fn main() {
    let _ = (click_handlers, keyboard_and_input_handlers, submit_handler);
}
