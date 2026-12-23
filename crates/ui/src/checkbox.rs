//! 复选框组件：三态勾选、标签、禁用/只读与辅助技术切换。

use std::cell::Cell;
use std::rc::Rc;

use zenui_behavior::kernel::{Behavior, ChangeDetails, ChangeSource, resolve_source};
use zenui_behavior::toggle::{
    ToggleBehavior, ToggleConfig as BehaviorToggleConfig, ToggleEvent, ToggleOwnership,
    ToggleState, ToggleValue,
};
use zenui_macro::{component, view};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, FocusEvent, Key, KeyEvent, Read, Signal, element_ref,
    memo, signal,
};
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use crate::control::{BoolChange, ToggleControlConfig, access_key_text};

/// 复选框的值来源。
///
/// [`From<bool>`](Self) 与 [`From<Signal<bool>>`](Self) 分别构造非受控初值
/// 与受控值；部分选中用 [`mixed`](Self::mixed) 或
/// [`controlled_mixed`](Self::controlled_mixed) 表达。三态中的 `Mixed` 只
/// 作为程序化值出现：用户激活总是把它变成开启。
#[derive(Clone)]
pub struct CheckboxValue {
    source: CheckboxSource,
}

#[derive(Clone)]
enum CheckboxSource {
    Uncontrolled {
        checked: bool,
        indeterminate: bool,
    },
    Controlled {
        checked: Signal<bool>,
        indeterminate: Option<Signal<bool>>,
    },
}

impl CheckboxValue {
    /// 非受控的部分选中初值。
    pub fn mixed() -> Self {
        Self {
            source: CheckboxSource::Uncontrolled {
                checked: false,
                indeterminate: true,
            },
        }
    }

    /// 受控的布尔值；没有部分选中。
    pub fn controlled(checked: Signal<bool>) -> Self {
        Self {
            source: CheckboxSource::Controlled {
                checked,
                indeterminate: None,
            },
        }
    }

    /// 受控的布尔值与部分选中状态。
    pub fn controlled_mixed(checked: Signal<bool>, indeterminate: Signal<bool>) -> Self {
        Self {
            source: CheckboxSource::Controlled {
                checked,
                indeterminate: Some(indeterminate),
            },
        }
    }

    fn is_controlled(&self) -> bool {
        matches!(self.source, CheckboxSource::Controlled { .. })
    }

    fn initial_value(&self) -> ToggleValue {
        match &self.source {
            CheckboxSource::Uncontrolled {
                checked,
                indeterminate,
            } => {
                if *indeterminate {
                    ToggleValue::Mixed
                } else {
                    ToggleValue::from_checked(*checked)
                }
            }
            CheckboxSource::Controlled {
                checked,
                indeterminate,
            } => {
                if indeterminate.is_some_and(|signal| signal.get()) {
                    ToggleValue::Mixed
                } else {
                    ToggleValue::from_checked(checked.get())
                }
            }
        }
    }
}

impl From<bool> for CheckboxValue {
    fn from(checked: bool) -> Self {
        Self {
            source: CheckboxSource::Uncontrolled {
                checked,
                indeterminate: false,
            },
        }
    }
}

impl From<Signal<bool>> for CheckboxValue {
    fn from(checked: Signal<bool>) -> Self {
        Self::controlled(checked)
    }
}

/// 三态复选框。
///
/// 根元素是 `role="checkbox"` 的 `view`：指针点击、Space、access key 与
/// 辅助技术切换都走同一套激活语义。根元素声明 `checked`、`indeterminate`、
/// `disabled` 与 `read-only`，因此视觉状态、UIA ToggleState 与行为状态来自
/// 同一份已提交值；图标与标签只是同一状态的投影。
///
/// 受控值只在用户激活时通过 `on_change` 通知一次，组件不写父级 signal；
/// 非受控值由组件本地提交并通知。禁用与只读拒绝用户激活，`on_change`
/// 不会触发。
///
/// ```rust,ignore
/// let remember = signal(true);
/// view! {
///     <Checkbox
///         checked={remember}
///         label="Remember me"
///         config={ToggleControlConfig::default().access_key('r')}
///         on_change={move |value: bool, _details: ChangeDetails| remember.set(value)}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Checkbox(
    checked: impl Into<CheckboxValue>,
    label: impl Into<Read<String>>,
    config: impl Into<ToggleControlConfig>,
    on_change: impl Into<BoolChange>,
) -> MountResult<MountPlan> {
    let checked = checked.into();
    let label = label.into();
    let config = config.into();
    let on_change = on_change.into();
    let controlled = checked.is_controlled();
    let initial_value = checked.initial_value();
    let controlled_value = match &checked.source {
        CheckboxSource::Controlled {
            checked,
            indeterminate,
        } => Some(ControlledValue {
            checked: *checked,
            indeterminate: *indeterminate,
            observed: Cell::new(initial_value),
        }),
        CheckboxSource::Uncontrolled { .. } => None,
    };
    let behavior = Rc::new(ToggleBehavior::with_value(
        BehaviorToggleConfig::checkbox().ownership(if controlled {
            ToggleOwnership::Controlled
        } else {
            ToggleOwnership::Uncontrolled
        }),
        (),
        initial_value,
    ));
    let state = signal(behavior.initial());
    let root = element_ref();
    let control = Rc::new(ToggleControl {
        behavior,
        state,
        controlled_value,
        config: config.clone(),
        on_change,
        root,
    });

    let (checked_read, indeterminate_read, show_check) = match &checked.source {
        CheckboxSource::Uncontrolled { .. } => {
            let checked = memo(move || state.get().value().is_on());
            let indeterminate = memo(move || state.get().value().is_mixed());
            (
                Read::from(checked),
                Read::from(indeterminate),
                Read::from(checked),
            )
        }
        CheckboxSource::Controlled {
            checked,
            indeterminate,
        } => {
            let checked_signal = *checked;
            let indeterminate_signal = *indeterminate;
            let show = memo(move || {
                checked_signal.get() && !indeterminate_signal.is_some_and(|signal| signal.get())
            });
            (
                Read::from(checked_signal),
                indeterminate_signal.map_or(Read::Static(false), Read::from),
                Read::from(show),
            )
        }
    };

    let access_key = access_key_text(config.access_key);
    let disabled = config.disabled.as_read();
    let indicator_disabled = disabled.clone();
    let text_disabled = disabled.clone();
    let read_only = config.read_only.as_read();
    let label_text = label.clone();

    let click_control = Rc::clone(&control);
    let key_control = Rc::clone(&control);
    let change_control = Rc::clone(&control);

    view! {
        root = ::zenui_runtime;
        <view
            ref={root}
            role="checkbox"
            class="flex flex-row items-center gap-2 rounded-sm px-1 py-1 focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
            aria:label={label}
            checked={checked_read.clone()}
            indeterminate={indeterminate_read.clone()}
            disabled={disabled}
            read-only={read_only}
            access-key={access_key}
            on:click={move |event: &mut ClickEvent| {
                event.consume();
                let source = ChangeSource::of_input(event.source(), event.pointer_type());
                click_control.activate(None, Some(source));
                let _ = click_control.root.focus();
            }}
            on:keydown={move |event: &mut KeyEvent| {
                if event.key() == Key::Space {
                    event.consume();
                    if !event.repeat() {
                        key_control.activate(None, Some(ChangeSource::Keyboard));
                    }
                }
            }}
            on:change={move |event: &mut ChangeEvent| {
                event.consume();
                let source = ChangeSource::of_input(event.source(), None);
                change_control.activate(Some(event.proposed()), Some(source));
            }}
            on:focus={move |_: &mut FocusEvent| {}}
        >
            <view
                role="presentation"
                class="w-4 h-4 flex items-center justify-center border border-border rounded-sm checked:bg-primary checked:border-primary indeterminate:bg-primary indeterminate:border-primary disabled:opacity-50"
                checked={checked_read}
                indeterminate={indeterminate_read.clone()}
                disabled={indicator_disabled}
            >
                <Show when={show_check}>
                    <icon name="check" class="w-4 h-4 text-primary-foreground" />
                </Show>
                <Show when={indeterminate_read}>
                    <icon name="minus" class="w-4 h-4 text-primary-foreground" />
                </Show>
            </view>
            <text class="disabled:text-disabled-foreground" disabled={text_disabled}>{label_text}</text>
        </view>
    }
}

/// 一个复选框实例的适配器状态。
///
/// 行为定义与实例状态都在这里：事件处理器读取当前状态、派发门事件与
/// 激活事件，再把结果写回 signal 供视图绑定。每次接受激活最多写一次状态
/// 并通知一次 `on_change`。
struct ToggleControl {
    behavior: Rc<ToggleBehavior<()>>,
    state: Signal<ToggleState<()>>,
    controlled_value: Option<ControlledValue>,
    config: ToggleControlConfig,
    on_change: BoolChange,
    root: ElementRef,
}

/// 受控复选框的当前值与最近一次观察到的值。
///
/// 观测值只在改变时同步：父级尚未响应的提案保持挂起，重复激活不会重复
/// 通知；父级回写后下一次激活先收敛到新值再翻转。
struct ControlledValue {
    checked: Signal<bool>,
    indeterminate: Option<Signal<bool>>,
    observed: Cell<ToggleValue>,
}

impl ControlledValue {
    fn current(&self) -> ToggleValue {
        if self.indeterminate.is_some_and(|signal| signal.get()) {
            ToggleValue::Mixed
        } else {
            ToggleValue::from_checked(self.checked.get())
        }
    }
}

impl ToggleControl {
    fn apply(&self, state: ToggleState<()>, event: ToggleEvent) -> Option<ToggleState<()>> {
        let (next, _, _) = self.behavior.transition(&state, event).into_parts();
        next
    }

    /// 把动态禁用与只读 props 同步进行为状态。
    fn sync(&self, state: ToggleState<()>) -> ToggleState<()> {
        let enabled = !self.config.disabled.current_or(true);
        let read_only = self.config.read_only.current_or(true);
        let mut next = state;
        if next.is_enabled() != enabled {
            next = self
                .apply(next.clone(), ToggleEvent::SetEnabled(enabled))
                .unwrap_or(next);
        }
        if next.is_read_only() != read_only {
            next = self
                .apply(next.clone(), ToggleEvent::SetReadOnly(read_only))
                .unwrap_or(next);
        }
        if let Some(controlled) = &self.controlled_value {
            let current = controlled.current();
            if current != controlled.observed.get() {
                controlled.observed.set(current);
                next = self
                    .apply(next.clone(), ToggleEvent::SetValue(current))
                    .unwrap_or(next);
            }
        }
        if next != self.state.get() {
            self.state.set(next.clone());
        }
        next
    }

    /// 一次激活；`requested` 是辅助技术提出的目标布尔值，`source` 是解释
    /// 这次激活的输入来源。
    ///
    /// 回调先于状态提交运行：`details.cancel()` 让这次变化不生效，非受控
    /// 不提交新值，受控不登记提案，因此下一次相同请求可以再次提出。
    fn activate(&self, requested: Option<bool>, source: Option<ChangeSource>) {
        let current = self.sync(self.state.get());
        let event = requested.map_or(ToggleEvent::Activate, |value| {
            ToggleEvent::Request(ToggleValue::from_checked(value))
        });
        let (next, commands, _) = self.behavior.transition(&current, event).into_parts();
        let Some(next) = next else {
            return;
        };
        let value = if self.controlled_value.is_some() {
            next.pending().map(ToggleValue::is_on)
        } else {
            Some(next.value().is_on())
        };
        let Some(value) = value else {
            self.state.set(next);
            return;
        };
        // 没有变化命令就没有可报告的变化：状态照常提交，但不合成一条
        // 原因不明的回调。
        let Some(reason) = commands
            .iter()
            .find_map(zenui_behavior::kernel::Command::reason)
        else {
            self.state.set(next);
            return;
        };
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_change.emit(value, details.clone());
        if details.is_canceled() {
            return;
        }
        self.state.set(next);
    }
}
