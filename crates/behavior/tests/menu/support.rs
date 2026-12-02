//! menu 集成测试的共享构造器、菜单树与一步过渡结果。

use std::time::Duration;

use zenui_behavior::kernel::{Behavior, Command};
use zenui_behavior::menu::{MenuBehavior, MenuConfig, MenuEvent, MenuItem, MenuState};

pub type TestBehavior = MenuBehavior<&'static str>;
pub type TestState = MenuState<&'static str>;
pub type TestCommand = Command<&'static str>;

/// 根菜单目标与焦点还原目标固定为 `"menu"` / `"trigger"`。
pub fn start(config: MenuConfig, items: Vec<MenuItem<&'static str>>) -> (TestBehavior, TestState) {
    let behavior = MenuBehavior::new("menu", items)
        .trigger("trigger")
        .with_config(config);
    let state = behavior.initial();
    (behavior, state)
}

/// 不带 trigger 的行为，用来验证关闭时不发还焦点命令。
pub fn start_without_trigger(
    config: MenuConfig,
    items: Vec<MenuItem<&'static str>>,
) -> (TestBehavior, TestState) {
    let behavior = MenuBehavior::new("menu", items).with_config(config);
    let state = behavior.initial();
    (behavior, state)
}

/// 两层菜单：File -> (New, Open, Export -> (PDF, SVG)) 与 Help。
pub fn nested() -> Vec<MenuItem<&'static str>> {
    vec![
        MenuItem::submenu(
            "file",
            "file-sub",
            "File",
            vec![
                MenuItem::action("new", "New"),
                MenuItem::action("open", "Open"),
                MenuItem::submenu(
                    "export",
                    "export-sub",
                    "Export",
                    vec![
                        MenuItem::action("pdf", "PDF"),
                        MenuItem::action("svg", "SVG"),
                    ],
                ),
            ],
        ),
        MenuItem::action("help", "Help"),
    ]
}

/// 勾选矩阵：复选框、两个单选组与动作项。
pub fn checkable() -> Vec<MenuItem<&'static str>> {
    use zenui_behavior::menu::RadioGroup;

    vec![
        MenuItem::checkbox("dark", "Dark", false),
        MenuItem::radio("small", "Small", RadioGroup::new(1), true),
        MenuItem::radio("large", "Large", RadioGroup::new(1), false),
        MenuItem::radio("fast", "Fast", RadioGroup::new(2), false),
        MenuItem::action("apply", "Apply"),
    ]
}

/// 派发前的 typeahead 文本事件；`at_ms` 是注入时钟读数。
pub fn text(text: &str, at_ms: u64) -> MenuEvent<&'static str> {
    MenuEvent::Text {
        text: text.to_owned(),
        now: Duration::from_millis(at_ms),
    }
}

/// 一步过渡后的状态、命令与是否替换了状态。
pub struct Outcome {
    pub state: TestState,
    pub commands: Vec<TestCommand>,
    pub changed: bool,
}

/// 在给定状态上应用一个事件。
pub fn apply(
    behavior: &TestBehavior,
    state: &TestState,
    event: MenuEvent<&'static str>,
) -> Outcome {
    let transition = behavior.transition(state, event);
    let changed = transition.next_state().is_some();
    let state = transition
        .next_state()
        .cloned()
        .unwrap_or_else(|| state.clone());
    Outcome {
        state,
        commands: transition.commands().to_vec(),
        changed,
    }
}

/// 打开根菜单并把焦点放到第一项。
pub fn opened(behavior: &TestBehavior, state: &TestState) -> Outcome {
    let out = apply(behavior, state, MenuEvent::Open);
    assert!(out.state.is_open());
    out
}
