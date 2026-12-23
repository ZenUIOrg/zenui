//! 可按下行为：指针按压瞬态、键盘激活与可切换语义。
//!
//! 一个 [`Pressable`] 状态机服务按钮、链接、切换按钮和自定义可点击表面。
//! 它是纯过渡：按压瞬态、启用门与 `aria-pressed` 都按实例保存在
//! [`PressableState`]；激活是一次 [`Command::Activate`] 命令，由组件适配器
//! 落到业务回调或 click 路由。行为不派发事件、不读时钟、不写 signal。
//!
//! 指针激活沿用运行时 click/tap 路由：按下开始瞬态，抬起结束瞬态，真正的
//! 激活来自路由已合成的 click 或 tap 事件（[`ActivationMode::Owned`]）。
//! 行为自己不在按下/抬起时合成激活，因此一次交互不会同时因为指针抬起和
//! click 各激活一次；运行时保证一次交互最多产生 click 或 tap 中的一个，
//! 适配器把哪一个喂给行为都不重复。
//!
//! 键盘激活只识别 Enter 与 Space：Enter 在 keydown（非重复）立即激活；Space 在
//! keydown（非重复）进入按压态并由适配器阻止默认滚动，在 keyup 激活（中途失焦、
//! Escape 或禁用则取消按压且不激活），与 HTML `<button>` / Win32 / `@ui-sdk` 语义一致。
//! 禁用或进入 inert 的目标由适配器投影成 [`PressableEvent::SetEnabled`]：
//! 它立即结束未完成的按压，并拒绝之后的激活，直到重新启用。
//!
//! 焦点与指针捕获是行为的显式命令：按下按配置产生
//! [`Command::Focus`] 与 [`Command::CapturePointer`]，离开按压态产生
//! [`Command::ReleasePointer`]。捕获丢失、窗口失焦或隐藏由宿主补发的
//! pointercancel 与 [`PressableEvent::Blur`] 收束，不会把瞬态留在按下态。

use zenui_view::Key;

use crate::kernel::{Behavior, ChangeReason, Command, Transition};

/// 按压瞬态。
///
/// 激活不是停留相位：一次激活是过渡输出的命令，随后状态回到 `Idle`；
/// 可切换的持久值放在 [`PressableState::aria_pressed`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PressPhase {
    /// 没有正在进行的按压。
    Idle,
    /// 指针已按下，尚未抬起或取消。
    Pressed,
}

/// 可以激活可按下表面的键。
///
/// 封闭枚举让适配器先把 [`Key`] 过滤成激活键，行为不需要再区分字母键或
/// 组合键。[`ActivationKey::from_key`] 与 [`ActivationKey::key`] 是两者之间
/// 的唯一映射。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivationKey {
    /// Enter/Return；按下立即激活。
    Enter,
    /// 空格；按下进入按压态，抬起时激活（失焦或禁用取消）。
    Space,
}

impl ActivationKey {
    /// 从逻辑键取激活键；其他键返回 `None`。
    pub const fn from_key(key: Key) -> Option<Self> {
        match key {
            Key::Enter => Some(Self::Enter),
            Key::Space => Some(Self::Space),
            _ => None,
        }
    }

    /// 对应的逻辑键。
    pub const fn key(self) -> Key {
        match self {
            Self::Enter => Key::Enter,
            Self::Space => Key::Space,
        }
    }
}

/// 激活的归属。
///
/// 两种模式都跟踪按压瞬态、焦点与指针捕获；差别只在谁产生
/// [`Command::Activate`]，避免同一次交互被两处各激活一次。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActivationMode {
    /// 行为拥有激活：[`PressableEvent::Click`]、[`PressableEvent::Tap`] 与
    /// Enter/Space 都产生一条 `Activate` 命令。
    ///
    /// 适配器把运行时 click/tap 路由当作触发来源喂给行为，不得在同一个
    /// `on:click` 里再直接调用业务回调；`Activate` 的落地就是唯一回调入口。
    #[default]
    Owned,
    /// 激活属于运行时路由：click/tap 与原生控件的键盘默认直接完成业务
    /// 动作，行为只跟踪瞬态、焦点、捕获与启用门，从不产生 `Activate`。
    ///
    /// 自定义表面没有原生键盘默认；需要 Enter/Space 激活时使用
    /// [`ActivationMode::Owned`]。
    Routed,
}

/// 可按下行为的输入事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PressableEvent {
    /// 指针按下。
    ///
    /// `primary` 表示主指针上的主键（触控/笔没有按键，只看主触点）；适配器
    /// 从指针载荷与指针类型派生。非主键、非主指针不开始按压；已有按压时
    /// 重复按下或第二根指针按下都不改变状态。
    PointerDown {
        /// 宿主分配的指针身份。
        pointer_id: u32,
        /// 是否为主指针上的主键（触控/笔为主触点）。
        primary: bool,
    },
    /// 指针抬起；结束对应指针的按压瞬态，不产生激活。
    PointerUp {
        /// 宿主分配的指针身份。
        pointer_id: u32,
    },
    /// 指针序列取消（pointercancel、捕获丢失、窗口失焦或隐藏）。
    PointerCancel {
        /// 宿主分配的指针身份。
        pointer_id: u32,
    },
    /// 键盘按下；Enter 立即激活，Space 进入按压态并在 `KeyUp` 时激活。
    KeyDown {
        /// 已过滤的激活键。
        key: ActivationKey,
        /// 是否为按住产生的自动重复。
        repeat: bool,
    },
    /// 键盘抬起；若之前由 Space 开始了键盘按压且未失焦/取消，则在此激活。
    KeyUp {
        /// 已过滤的激活键。
        key: ActivationKey,
    },
    /// 键盘按压取消（如按住 Space 期间按下 Escape）；结束键盘按压瞬态且不激活。
    CancelKeyboard,
    /// 运行时已路由的 click。
    ///
    /// 一次指针交互只在按下与抬起命中同一激活目标时合成 click；行为把它
    /// 当作指针激活的触发来源，而不是自己从抬起事件合成。
    Click,
    /// 运行时已路由的 tap。
    ///
    /// 运行时保证同一次交互 click 与 tap 二选一；行为只需处理收到的那一个。
    Tap,
    /// 焦点离开；结束未完成的按压，不激活。
    Blur,
    /// 可交互性变化。
    ///
    /// 适配器把 `disabled` 与模态背景 inert 都投影到这里；`false` 立即
    /// 结束按压并拒绝后续激活，`true` 恢复。
    SetEnabled(bool),
}

/// 可按下行为的公开状态。
///
/// 状态按实例保存在行为 host 中；两个实例互不共享。`aria_pressed` 只在
/// 配置了 [`Pressable::toggle`] 且激活归属行为时翻转，用于投影类型化的
/// `pressed` 语义；普通动作按钮始终为 `false`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PressableState {
    phase: PressPhase,
    pointer: Option<u32>,
    keyboard_space: bool,
    enabled: bool,
    aria_pressed: bool,
}

impl PressableState {
    /// 当前按压瞬态。
    pub const fn phase(self) -> PressPhase {
        self.phase
    }

    /// 是否处于按压瞬态。
    pub const fn is_pressed(self) -> bool {
        matches!(self.phase, PressPhase::Pressed)
    }

    /// 正在按压的指针身份；空闲时为 `None`。
    pub const fn pointer_id(self) -> Option<u32> {
        self.pointer
    }

    /// 是否接受交互。
    pub const fn is_enabled(self) -> bool {
        self.enabled
    }

    /// 可切换语义的当前值（类型化 `pressed` / `aria-pressed`）。
    pub const fn aria_pressed(self) -> bool {
        self.aria_pressed
    }
}

/// 一个可按下表面的行为定义。
///
/// `T` 是命令目标，生产代码通常是 [`ElementRef`](zenui_runtime::ElementRef)，
/// 测试可以用可比较的标签。定义持有配置与目标；状态由行为 host 按实例
/// 保存，生命周期跟随挂载 owner。
#[derive(Clone, Debug)]
pub struct Pressable<T> {
    target: T,
    activation: ActivationMode,
    activation_reason: ChangeReason,
    toggle: Option<bool>,
    focus_on_press: bool,
    capture_pointer: bool,
    enabled: bool,
}

impl<T> Pressable<T> {
    /// 以默认配置构造：行为拥有激活、不切换、按下聚焦并捕获指针、启用。
    pub fn new(target: T) -> Self {
        Self {
            target,
            activation: ActivationMode::Owned,
            activation_reason: ChangeReason::Press,
            toggle: None,
            focus_on_press: true,
            capture_pointer: true,
            enabled: true,
        }
    }

    /// 设置激活归属；见 [`ActivationMode`]。
    #[must_use]
    pub fn activation(mut self, activation: ActivationMode) -> Self {
        self.activation = activation;
        self
    }

    /// 激活命令携带的原因；默认 [`ChangeReason::Press`]。
    ///
    /// 单元素控件是 `Press`；集合成员与分页部件有自己的原因，由适配器
    /// 按控件角色声明，行为不猜测。
    #[must_use]
    pub fn activation_reason(mut self, reason: ChangeReason) -> Self {
        self.activation_reason = reason;
        self
    }

    /// 启用可切换语义，`initial` 是初始 `aria_pressed` 值。
    ///
    /// 只对 [`ActivationMode::Owned`] 生效：每次激活翻转该值。受控组件可以
    /// 忽略行为状态，用自己的 signal 维护 `pressed`。
    #[must_use]
    pub fn toggle(mut self, initial: bool) -> Self {
        self.toggle = Some(initial);
        self
    }

    /// 按下时是否发出 [`Command::Focus`]；默认开启。
    #[must_use]
    pub fn focus_on_press(mut self, focus: bool) -> Self {
        self.focus_on_press = focus;
        self
    }

    /// 按下时是否发出 [`Command::CapturePointer`] 并在离开按压态释放；
    /// 默认开启。关闭后适配器需要自行用 pointercancel/Blur 收束瞬态。
    #[must_use]
    pub fn capture_pointer(mut self, capture: bool) -> Self {
        self.capture_pointer = capture;
        self
    }

    /// 初始可交互性；默认启用。禁用状态也可在运行中用
    /// [`PressableEvent::SetEnabled`] 改变。
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl<T: Clone> Pressable<T> {
    /// 结束按压并按需释放指针捕获；调用方保证当前确实处于 `Pressed`。
    fn release(
        &self,
        state: PressableState,
    ) -> Transition<PressableState, Command<T>, PressableEvent> {
        let had_pointer = state.pointer.is_some();
        let mut transition = Transition::to(PressableState {
            phase: PressPhase::Idle,
            pointer: None,
            keyboard_space: false,
            ..state
        });
        if had_pointer && self.capture_pointer {
            transition = transition.with_command(Command::ReleasePointer(self.target.clone()));
        }
        transition
    }

    /// 激活一次并按需翻转可切换值；`activate` 为假时只收束残留瞬态。
    fn activate(
        &self,
        state: PressableState,
        activate: bool,
    ) -> Transition<PressableState, Command<T>, PressableEvent> {
        let was_pressed = matches!(state.phase, PressPhase::Pressed);
        let had_pointer = state.pointer.is_some();
        let aria_pressed = if activate && self.toggle.is_some() {
            !state.aria_pressed
        } else {
            state.aria_pressed
        };
        let changed = was_pressed || state.keyboard_space || aria_pressed != state.aria_pressed;
        let next = PressableState {
            phase: PressPhase::Idle,
            pointer: None,
            keyboard_space: false,
            enabled: state.enabled,
            aria_pressed,
        };
        let mut transition = if changed {
            Transition::to(next)
        } else {
            Transition::stay()
        };
        if was_pressed && had_pointer && self.capture_pointer {
            transition = transition.with_command(Command::ReleasePointer(self.target.clone()));
        }
        if activate {
            transition = transition.with_command(Command::Activate {
                target: self.target.clone(),
                reason: self.activation_reason,
            });
        }
        transition
    }
}

impl<T: Clone + 'static> Behavior for Pressable<T> {
    type State = PressableState;
    type Event = PressableEvent;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        PressableState {
            phase: PressPhase::Idle,
            pointer: None,
            keyboard_space: false,
            enabled: self.enabled,
            aria_pressed: self.toggle.unwrap_or(false),
        }
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        let state = *state;
        match event {
            PressableEvent::PointerDown {
                pointer_id,
                primary,
            } => {
                if !state.enabled || !primary || matches!(state.phase, PressPhase::Pressed) {
                    return Transition::stay();
                }
                let mut transition = Transition::to(PressableState {
                    phase: PressPhase::Pressed,
                    pointer: Some(pointer_id),
                    keyboard_space: false,
                    ..state
                });
                if self.focus_on_press {
                    transition = transition.with_command(Command::Focus(self.target.clone()));
                }
                if self.capture_pointer {
                    transition =
                        transition.with_command(Command::CapturePointer(self.target.clone()));
                }
                transition
            }
            PressableEvent::PointerUp { pointer_id }
            | PressableEvent::PointerCancel { pointer_id } => {
                if matches!(state.phase, PressPhase::Pressed) && state.pointer == Some(pointer_id) {
                    self.release(state)
                } else {
                    Transition::stay()
                }
            }
            PressableEvent::KeyDown { key, repeat } => {
                if !state.enabled || repeat || self.activation == ActivationMode::Routed {
                    return Transition::stay();
                }
                match key {
                    ActivationKey::Enter => self.activate(state, true),
                    ActivationKey::Space => {
                        if matches!(state.phase, PressPhase::Pressed) {
                            return Transition::stay();
                        }
                        Transition::to(PressableState {
                            phase: PressPhase::Pressed,
                            pointer: None,
                            keyboard_space: true,
                            ..state
                        })
                    }
                }
            }
            PressableEvent::KeyUp { key } => match key {
                ActivationKey::Enter => Transition::stay(),
                ActivationKey::Space => {
                    if !state.keyboard_space {
                        return Transition::stay();
                    }
                    let should_activate = state.enabled && self.activation == ActivationMode::Owned;
                    self.activate(state, should_activate)
                }
            },
            PressableEvent::CancelKeyboard => {
                if state.keyboard_space {
                    self.release(state)
                } else {
                    Transition::stay()
                }
            }
            PressableEvent::Click | PressableEvent::Tap => {
                if !state.enabled {
                    return Transition::stay();
                }
                self.activate(state, self.activation == ActivationMode::Owned)
            }
            PressableEvent::Blur => {
                if matches!(state.phase, PressPhase::Pressed) {
                    self.release(state)
                } else {
                    Transition::stay()
                }
            }
            PressableEvent::SetEnabled(enabled) => {
                if enabled == state.enabled {
                    return Transition::stay();
                }
                if enabled {
                    return Transition::to(PressableState {
                        enabled: true,
                        ..state
                    });
                }
                let had_pointer =
                    matches!(state.phase, PressPhase::Pressed) && state.pointer.is_some();
                let mut transition = Transition::to(PressableState {
                    phase: PressPhase::Idle,
                    pointer: None,
                    keyboard_space: false,
                    enabled: false,
                    ..state
                });
                if had_pointer && self.capture_pointer {
                    transition =
                        transition.with_command(Command::ReleasePointer(self.target.clone()));
                }
                transition
            }
        }
    }
}

#[cfg(test)]
mod tests;
