//! 与运行时 click/tap 路由、ElementRef 焦点与指针捕获的集成用例。
//!
//! 适配器把视图事件喂给行为，把 `Activate` 落到记录器，其余命令经
//! `ElementRef` 能力执行；用例只断言一次交互恰好一次激活。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, FakeClock};
use zenui_behavior::pressable::{ActivationKey, Pressable, PressableEvent};
use zenui_macro::view;
use zenui_runtime::prelude::*;

const RECT: Rect = Rect::new(0.0, 0.0, 120.0, 40.0);

struct Adapter {
    host: BehaviorHost<Command<ElementRef>, FakeClock>,
    key: BehaviorKey<Pressable<ElementRef>>,
    activations: Rc<Cell<u32>>,
    failures: Rc<Cell<u32>>,
}

impl Adapter {
    fn dispatch(&mut self, event: PressableEvent) {
        let commands = self.host.dispatch(&self.key, event).into_commands();
        for command in commands {
            match command {
                Command::Activate { .. } => self.activations.set(self.activations.get() + 1),
                other => {
                    if other.apply().is_err() {
                        self.failures.set(self.failures.get() + 1);
                    }
                }
            }
        }
    }
}

type Slot = Rc<RefCell<Option<Adapter>>>;

fn with_adapter(slot: &Slot, dispatch: impl FnOnce(&mut Adapter)) {
    if let Some(adapter) = slot.borrow_mut().as_mut() {
        dispatch(adapter);
    }
}

fn primary_pointer(event: &PointerEvent) -> bool {
    // 主指针 + 主键（触控/笔没有按键）：第二根触点不开始新的按压。
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

fn pointer_event(event: &PointerEvent) -> Option<PressableEvent> {
    match event.kind() {
        PointerEventKind::Down => Some(PressableEvent::PointerDown {
            pointer_id: event.pointer_id(),
            primary: primary_pointer(event),
        }),
        PointerEventKind::Up => Some(PressableEvent::PointerUp {
            pointer_id: event.pointer_id(),
        }),
        PointerEventKind::Cancel => Some(PressableEvent::PointerCancel {
            pointer_id: event.pointer_id(),
        }),
        PointerEventKind::Move
        | PointerEventKind::Enter
        | PointerEventKind::Leave
        | PointerEventKind::LostCapture => None,
    }
}

fn pointer_handler(slot: Slot) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        if let Some(press) = pointer_event(event) {
            with_adapter(&slot, |adapter| adapter.dispatch(press));
        }
    }
}

fn key_handler(slot: Slot) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        if event.key() == Key::Escape {
            with_adapter(&slot, |adapter| {
                adapter.dispatch(PressableEvent::CancelKeyboard);
            });
            return;
        }
        // 行为拥有键盘激活：消费激活键，运行时原生按钮默认不再激活一次。
        if let Some(key) = ActivationKey::from_key(event.key()) {
            let repeat = event.repeat();
            with_adapter(&slot, |adapter| {
                adapter.dispatch(PressableEvent::KeyDown { key, repeat });
            });
            event.consume();
        }
    }
}

fn keyup_handler(slot: Slot) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        if let Some(key) = ActivationKey::from_key(event.key()) {
            with_adapter(&slot, |adapter| {
                adapter.dispatch(PressableEvent::KeyUp { key });
            });
            event.consume();
        }
    }
}

fn mount(runtime: &mut Runtime, disabled: bool) -> (Slot, Rc<Cell<u32>>) {
    let slot: Slot = Rc::new(RefCell::new(None));
    let activations = Rc::new(Cell::new(0));
    let slot_in = Rc::clone(&slot);
    let activations_in = Rc::clone(&activations);
    runtime
        .mount(move || {
            let target = element_ref();
            let mut host = BehaviorHost::new(FakeClock::new());
            let key = host
                .start(Pressable::new(target))
                .map_err(|_| MountError::Setup("pressable start"))?;
            *slot_in.borrow_mut() = Some(Adapter {
                host,
                key,
                activations: Rc::clone(&activations_in),
                failures: Rc::new(Cell::new(0)),
            });

            let down = pointer_handler(Rc::clone(&slot_in));
            let up = pointer_handler(Rc::clone(&slot_in));
            let cancel = pointer_handler(Rc::clone(&slot_in));
            let keys = key_handler(Rc::clone(&slot_in));
            let keyups = keyup_handler(Rc::clone(&slot_in));
            let clicked = {
                let slot = Rc::clone(&slot_in);
                move |_event: &mut ClickEvent| {
                    with_adapter(&slot, |adapter| adapter.dispatch(PressableEvent::Click));
                }
            };
            let tapped = {
                let slot = Rc::clone(&slot_in);
                move |_event: &mut GestureEvent| {
                    with_adapter(&slot, |adapter| adapter.dispatch(PressableEvent::Tap));
                }
            };
            let blurred = {
                let slot = Rc::clone(&slot_in);
                move |_event: &mut BlurEvent| {
                    with_adapter(&slot, |adapter| adapter.dispatch(PressableEvent::Blur));
                }
            };
            view! {
                root = ::zenui_runtime;
                <button
                    aria:label="surface"
                    ref={target}
                    disabled={move || disabled}
                    on:pointerdown={down}
                    on:pointerup={up}
                    on:pointercancel={cancel}
                    on:keydown={keys}
                    on:keyup={keyups}
                    on:click={clicked}
                    on:tap={tapped}
                    on:blur={blurred}
                >"Surface"</button>
            }
        })
        .expect("mount");
    (slot, activations)
}

fn labelled(runtime: &Runtime) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label("surface")
        .expect("surface")
        .id()
}

fn hit(node: NodeId) -> HitPath {
    HitPath::new(vec![HitLevel::new(node, RECT)])
}

fn input(
    kind: PointerEventKind,
    pointer_type: PointerType,
    id: u32,
    _time: u64,
    path: Option<HitPath>,
) -> PointerInput {
    let mut input =
        PointerInput::new(kind, id, pointer_type, Point::new(10.0, 10.0)).with_hit_path(path);
    if pointer_type == PointerType::Mouse {
        let changing = matches!(kind, PointerEventKind::Down | PointerEventKind::Up);
        input = input
            .with_button(changing.then_some(MouseButton::Primary))
            .with_buttons(if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            });
    }
    input
}

fn state(slot: &Slot) -> zenui_behavior::pressable::PressableState {
    let slot = slot.borrow();
    let adapter = slot.as_ref().expect("adapter");
    *adapter.host.state(&adapter.key).expect("pressable state")
}

fn failures(slot: &Slot) -> u32 {
    slot.borrow().as_ref().expect("adapter").failures.get()
}

fn mouse(runtime: &mut Runtime, kind: PointerEventKind, path: Option<HitPath>, time: u64) {
    if let Some(clock) = runtime.fake_clock() {
        clock.set(Duration::from_millis(time));
    }
    let pointer = input(kind, PointerType::Mouse, 1, time, path);
    runtime.dispatch_pointer(pointer).expect("pointer");
}

#[test]
fn pointer_down_focuses_and_up_click_activates_exactly_once() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    assert!(state(&slot).is_pressed());
    assert_eq!(state(&slot).pointer_id(), Some(1));
    assert_eq!(activations.get(), 0, "the press alone never activates");
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("button"),
        "pressing focuses the pressable"
    );

    mouse(&mut runtime, PointerEventKind::Up, Some(hit(node)), 100);
    assert!(!state(&slot).is_pressed());
    assert_eq!(activations.get(), 1, "one click is one activation");

    // 第二次交互同样只激活一次。
    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 200);
    mouse(&mut runtime, PointerEventKind::Up, Some(hit(node)), 300);
    assert_eq!(activations.get(), 2);
    assert_eq!(failures(&slot), 0, "focus and capture commands land");
}

#[test]
fn release_outside_the_target_clears_the_press_without_activating() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    assert!(state(&slot).is_pressed());
    // 空命中路径：抬起落在目标之外；指针捕获仍把 up 交给目标。
    mouse(&mut runtime, PointerEventKind::Up, None, 100);
    assert!(!state(&slot).is_pressed(), "captured up ends the press");
    assert_eq!(activations.get(), 0, "click is only synthesized on target");
}

#[test]
fn pointer_cancel_clears_the_press_without_activating() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    mouse(&mut runtime, PointerEventKind::Cancel, Some(hit(node)), 50);
    assert!(!state(&slot).is_pressed());
    assert_eq!(activations.get(), 0);
}

#[test]
fn keyboard_enter_and_space_activate_once_and_repeats_do_not() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    runtime.keydown_node(node, Key::Enter).expect("enter");
    assert_eq!(activations.get(), 1);

    let repeat = Intent::keydown_with(
        node,
        Key::Enter,
        Code::Other(0),
        Modifiers::new(false, false, false, false),
        true,
    );
    runtime.dispatch_intent(repeat).expect("repeat");
    assert_eq!(activations.get(), 1, "key repeat is not a new activation");

    runtime.keydown_node(node, Key::Space).expect("space down");
    assert!(
        state(&slot).is_pressed(),
        "space keydown enters press state"
    );
    assert_eq!(
        activations.get(),
        1,
        "space activates on keyup, not keydown"
    );
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert!(!state(&slot).is_pressed());
    assert_eq!(activations.get(), 2);

    // Space 按住期间按 Escape 取消按压，后续 Space keyup 不激活。
    runtime
        .keydown_node(node, Key::Space)
        .expect("space down 2");
    assert!(state(&slot).is_pressed());
    runtime.keydown_node(node, Key::Escape).expect("escape");
    assert!(!state(&slot).is_pressed(), "escape cancels space press");
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("space up 2");
    assert_eq!(
        activations.get(),
        2,
        "canceled space keyup must not activate"
    );
    assert_eq!(failures(&slot), 0);
}

#[test]
fn touch_tap_and_mouse_click_each_activate_once() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (_slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    for (pointer_type, id) in [(PointerType::Touch, 7), (PointerType::Pen, 8)] {
        for (kind, time) in [(PointerEventKind::Down, 0), (PointerEventKind::Up, 100)] {
            let pointer = input(kind, pointer_type, id, time, Some(hit(node)));
            runtime.dispatch_pointer(pointer).expect("tap pointer");
        }
    }
    assert_eq!(
        activations.get(),
        2,
        "tap activates once per touch/pen; click is suppressed for the same interaction"
    );

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 400);
    mouse(&mut runtime, PointerEventKind::Up, Some(hit(node)), 500);
    assert_eq!(activations.get(), 3, "mouse keeps the click path");
}

#[test]
fn disabled_elements_receive_no_pointer_or_keyboard_activation() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, true);
    let node = labelled(&runtime);

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    mouse(&mut runtime, PointerEventKind::Up, Some(hit(node)), 100);
    runtime.keydown_node(node, Key::Enter).expect("enter");

    assert_eq!(activations.get(), 0);
    assert!(!state(&slot).is_pressed());
    assert_eq!(runtime.focused(), None);
}

#[test]
fn blur_clears_an_in_flight_press() {
    let mut runtime = Runtime::with_clock(zenui_runtime::FakeClock::new());
    let (slot, activations) = mount(&mut runtime, false);
    let node = labelled(&runtime);

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    assert!(state(&slot).is_pressed());
    // 按下已把焦点移到目标；清除焦点会派发 on:blur。
    runtime.blur_node(node).expect("blur");
    assert!(!state(&slot).is_pressed());
    assert_eq!(activations.get(), 0);
}
