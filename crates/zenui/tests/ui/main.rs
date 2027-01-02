//! 组件层公共入口 harness：只经 `zenui::ui` 与 facade 宏挂载组件。
//!
//! 组件实现留在内部 `zenui-ui` crate；它的公共规范路径只有 facade 的
//! `zenui::ui`，因此组件 API 测试放在 facade crate，避免
//! `ui -> zenui-test -> facade -> ui` 的 dev 依赖环。

#![allow(unused_braces)]

mod action;
mod calendar;
mod class_merge;
mod combobox_autocomplete;
mod command_palette;
mod data_attributes;
mod data_grid;
mod date_range;
mod dialog;
mod drag_reorder;
mod feedback;
mod file_form;
mod form_inputs_batch3b;
mod menu;
mod navigation;
mod overlay_host;
mod parts;
mod popover_toast;
mod resizable_split;
mod scroll;
mod search_input;
mod select_listbox;
mod selection_controls;
mod shadcn_skin;
mod sheet;
mod slider;
mod style_scope;
mod table;
mod text_fields;
mod textarea;
mod time_picker;
mod tooltip_hover;
mod tree;
mod tree_advanced;

pub(crate) mod cascade_probe {
    use std::sync::Arc;

    use zenui::presentation::SnapshotElement;
    use zenui::style::Length;
    use zenui::style::cascade::{
        BuiltinAnimationVal, CascadeDirection, ComputedStyle, Environment, Facts, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, SizeValue, ThemeGeneration,
        Transform2dOp,
    };
    use zenui::style::theme::Theme;
    use zenui::style::token::ColorToken;

    pub(crate) fn resolve(element: &SnapshotElement) -> ComputedStyle {
        resolve_in_dir(element, CascadeDirection::Ltr)
    }

    pub(crate) fn resolve_in_dir(
        element: &SnapshotElement,
        direction: CascadeDirection,
    ) -> ComputedStyle {
        let set = element.style_set();
        let mut facts = set.with_parts(|parts| {
            let mut facts = NodeFacts::new(element.tag());
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                for &tok in sheet.sheet().tokens().unwrap_or(&[]) {
                    facts = facts.with_class(tok);
                }
            }
            facts
        });
        for a in element.attrs() {
            if let Some(text) = a.as_text() {
                facts = facts.with_attr(a.name(), text);
            } else if a.as_bool() == Some(true) {
                facts = facts.with_attr(a.name(), "");
            }
        }
        element.for_each_projected_css_attr(|k, v| {
            if !facts.attrs.contains_key(k) {
                facts.attrs.insert(k.to_owned(), v.to_owned());
            }
        });
        if element.disabled() {
            facts.states = facts
                .states
                .union(zenui::style::cascade::PseudoStateFlags::DISABLED);
        }
        facts.direction = Some(direction);
        let facts = Facts::standalone(facts);
        let mut env = Environment::new();
        env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());
        let mut inherited = Inherited::root(&env);
        inherited.direction = direction;
        Resolve::run_with_extra_inline_and_deps(
            ResolveInput::new(set, &facts, &inherited, &env, ThemeGeneration::INITIAL),
            element.inline_decls(),
            None,
        )
        .expect("resolve snapshot element")
        .style
    }

    pub(crate) fn token_rgba(token: ColorToken) -> [u8; 4] {
        Theme::light().color(token).expect("light theme color")
    }

    pub(crate) fn mirrors_rtl(element: &SnapshotElement) -> bool {
        let auto_mirror = element.tag() == "icon"
            && element
                .attr("glyph")
                .and_then(|a| a.as_icon())
                .is_some_and(|glyph| glyph.is_rtl_mirror())
            && element.attr("mirror").and_then(|a| a.as_bool()) != Some(false);
        let ltr = resolve_in_dir(element, CascadeDirection::Ltr);
        let rtl = resolve_in_dir(element, CascadeDirection::Rtl);
        let flips = |style: &ComputedStyle| {
            let Some(effects) = style.effects.as_deref() else {
                return false;
            };
            if let Some((sx, _)) = effects.scale
                && sx.to_f32() < 0.0
            {
                return true;
            }
            effects.transform_ops.as_deref().is_some_and(|ops| {
                ops.iter()
                    .any(|op| matches!(op, Transform2dOp::Scale(x, _) if x.to_f32() < 0.0))
            })
        };
        auto_mirror || (!flips(&ltr) && flips(&rtl))
    }

    pub(crate) fn size_length(v: SizeValue) -> Option<Length> {
        match v {
            SizeValue::Length(LengthPercentage::Px(px)) => Some(zenui::style::px(px.to_f32_px())),
            SizeValue::Length(LengthPercentage::Percent(p)) => {
                Some(Length::percent(p.to_f64_percent() as f32))
            }
            _ => None,
        }
    }

    pub(crate) fn transition_ms(element: &SnapshotElement) -> u32 {
        let style = resolve(element);
        let Some(effects) = style.effects.as_deref() else {
            return 0;
        };
        if effects.transition_property.as_deref() == Some("none") {
            return 0;
        }
        effects.transition_duration.millis().max(0) as u32
    }

    pub(crate) fn loop_animation(element: &SnapshotElement) -> BuiltinAnimationVal {
        resolve(element)
            .effects
            .as_deref()
            .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation)
    }
}

use zenui::prelude::*;
use zenui::shadcn::Label;
use zenui::ui::Button;
use zenui::ui::behavior::kernel::ChangeReason;

#[test]
fn ui_and_shadcn_mount_through_public_facade_paths() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Label>"shadcn"</Label>
                    <Button>"ui"</Button>
                </view>
            }
        })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["shadcn", "ui"]);
}

#[test]
fn the_behavior_layer_stays_below_the_component_path() {
    // 行为层没有独立公共入口；路径只经 `zenui::ui::behavior` 暴露。
    use zenui::ui::behavior as _;

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Label>"nested"</Label> })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["nested"]);
}

#[test]
fn behavior_kernel_is_reachable_through_the_component_path() {
    use std::time::Duration;

    use zenui::ui::behavior::kernel::{
        Behavior, BehaviorHost, Command, FakeClock, TimerId, Transition,
    };

    struct Armed;
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Event {
        Arm,
        Fire,
    }
    impl Behavior for Armed {
        type State = bool;
        type Event = Event;
        type Command = Command<&'static str>;

        fn initial(&self) -> Self::State {
            false
        }

        fn transition(
            &self,
            _state: &Self::State,
            event: Self::Event,
        ) -> Transition<Self::State, Self::Command, Self::Event> {
            match event {
                Event::Arm => Transition::to(true).set_timer(
                    TimerId::new(1),
                    Duration::from_millis(5),
                    Event::Fire,
                ),
                Event::Fire => Transition::to(false).with_command(Command::Focus("timer")),
            }
        }
    }

    let clock = FakeClock::new();
    let mut host = BehaviorHost::new(clock.clone());
    let key = host.start(Armed).expect("start");
    host.dispatch(&key, Event::Arm);
    clock.advance(Duration::from_millis(5));
    let report = host.poll_timers().expect("poll");
    assert_eq!(report.fired(), 1);
    assert_eq!(report.commands(), &[Command::Focus("timer")]);
    assert_eq!(host.state(&key), Some(&false));
}

#[test]
fn selection_model_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::selection::{
        SelectionEvent, SelectionItem, SelectionMode, SelectionModel,
    };

    let mut model = SelectionModel::with_items(
        SelectionMode::Multiple,
        [SelectionItem::new("a"), SelectionItem::new("b")],
    );
    model.apply(SelectionEvent::Pointer {
        key: "b",
        modifiers: Modifiers::new(false, false, false, false),
    });
    assert!(model.is_selected(&"b"));
    assert_eq!(model.active(), Some(&"b"));
}

#[test]
fn pressable_behavior_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::pressable::{ActivationKey, Pressable, PressableEvent};

    let mut host = BehaviorHost::new(FakeClock::new());
    let action = host.start(Pressable::new("button")).expect("start");
    let report = host.dispatch(
        &action,
        PressableEvent::KeyDown {
            key: ActivationKey::Enter,
            repeat: false,
        },
    );
    assert_eq!(
        report.commands(),
        &[Command::Activate {
            target: "button",
            reason: ChangeReason::Press,
        }]
    );

    let toggle = host
        .start(Pressable::new("toggle").toggle(false))
        .expect("start");
    host.dispatch(&toggle, PressableEvent::Click);
    assert!(
        host.state(&toggle)
            .is_some_and(|state| state.aria_pressed()),
        "toggle activation flips the pressed semantics"
    );
}

#[test]
fn roving_behavior_is_reachable_through_the_component_path() {
    use std::time::Duration;

    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::roving::{RovingBehavior, RovingConfig, RovingEvent, RovingItem};
    use zenui::view::Key;

    let clock = FakeClock::new();
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(clock);
    let behavior = RovingBehavior::new(
        RovingConfig::horizontal(),
        [
            RovingItem::new("tab-a", "Alpha"),
            RovingItem::new("tab-b", "Beta"),
        ],
    );
    let key = host.start(behavior).expect("start");
    host.dispatch(&key, RovingEvent::Focus(0));
    let report = host.dispatch(&key, RovingEvent::Key(Key::ArrowRight));
    assert_eq!(report.commands(), &[Command::Focus("tab-b")]);

    let report = host.dispatch(
        &key,
        RovingEvent::Text {
            text: "a".to_owned(),
            now: Duration::ZERO,
        },
    );
    assert_eq!(report.commands(), &[Command::Focus("tab-a")]);
    assert_eq!(host.state(&key).and_then(|state| state.tab_stop()), Some(0));
}

#[test]
fn popup_behavior_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::kernel::Command;
    use zenui::ui::behavior::popup::{
        FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupStack,
    };

    let mut stack = PopupStack::<&'static str>::new();
    let panel = stack
        .register(
            PopupConfig::new("panel")
                .with_trigger("trigger")
                .with_focus_restore(FocusRestore::Trigger),
        )
        .expect("register");
    let opened = stack.apply(PopupEvent::RequestOpen {
        id: panel,
        reason: ChangeReason::TriggerPress,
    });
    assert_eq!(
        opened.commands(),
        &[Command::Open {
            target: "panel",
            reason: ChangeReason::TriggerPress,
        }]
    );

    let closed = stack.apply(PopupEvent::Escape);
    assert_eq!(
        closed.commands(),
        &[
            Command::Close {
                target: "panel",
                reason: ChangeReason::EscapeKey,
            },
            Command::Focus("trigger")
        ]
    );
    assert_eq!(
        closed.changes(),
        &[PopupChange::Closed {
            id: panel,
            reason: ChangeReason::EscapeKey,
        }]
    );
}

#[test]
fn field_and_form_semantics_are_reachable_through_the_component_path() {
    use zenui::ui::behavior::field::{
        EnterPolicy, Field, FieldCommand, FieldEvent, FieldPoliteness, FieldTargets, FormEntry,
        FormEvent, FormModel, FormOutcome,
    };
    use zenui::ui::behavior::kernel::{BehaviorHost, FakeClock};

    let field = Field::new(
        "control",
        FieldTargets::new()
            .label("label")
            .description("description")
            .error("error"),
    )
    .expect("distinct targets")
    .required(true);
    let entry =
        FormEntry::from_field("control", &field.initial_state()).enter_policy(EnterPolicy::Submit);
    let form = FormModel::with_entries([entry]);
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Rejected {
            invalid: vec!["control"]
        }
    );

    let mut host = BehaviorHost::new(FakeClock::new());
    let key = host.start(field).expect("start field");
    host.dispatch(&key, FieldEvent::SubmitAttempt);
    let report = host.dispatch(&key, FieldEvent::SetInvalid(true));
    assert!(report.commands().is_empty(), "the error is already visible");
    assert_eq!(host.state(&key).map(|state| state.is_invalid()), Some(true));
    assert_eq!(
        FieldCommand::Announce {
            target: "error",
            politeness: FieldPoliteness::Assertive,
        }
        .target(),
        &"error"
    );
}

#[test]
fn toast_behavior_is_reachable_through_the_component_path() {
    use std::time::Duration;

    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::toast::{ToastBehavior, ToastConfig, ToastEvent, ToastQueueConfig};

    let clock = FakeClock::new();
    let mut host = BehaviorHost::<Command<&'static str>, FakeClock>::new(clock.clone());
    let key = host
        .start(ToastBehavior::<&'static str>::new(ToastQueueConfig::new(2)))
        .expect("start");
    let shown = host.dispatch(
        &key,
        ToastEvent::Enqueue {
            toast: ToastConfig::new("saved").with_dedupe("save"),
            now: clock.now(),
        },
    );
    assert_eq!(
        shown.commands(),
        &[Command::Open {
            target: "saved",
            reason: ChangeReason::Imperative,
        }]
    );

    clock.advance(Duration::from_secs(5));
    let expired = host.poll_timers().expect("poll");
    assert_eq!(
        expired.commands(),
        &[Command::Close {
            target: "saved",
            reason: ChangeReason::Timeout,
        }]
    );
    assert_eq!(
        host.state(&key).map(|state| state.closed()[0].reason()),
        Some(ChangeReason::Timeout)
    );
}

#[test]
fn locale_provider_is_reachable_through_the_component_path() {
    // 组件与测试共用同一个 provider；这里经 facade 的规范路径构造。
    use zenui::ui::behavior::locale::{CivilDate, Locale, LocaleProvider};

    let provider = LocaleProvider::new(Locale::ZhCn);
    let date = CivilDate::from_ymd(2026, 3, 8).expect("date");
    assert_eq!(provider.format_date(date), "2026/3/8");
    assert_eq!(provider.parse_date("2026/3/8"), Ok(date));
    assert_eq!(
        provider.format_number(1_234_567.5).expect("finite"),
        "1,234,567.5"
    );
    assert_eq!(
        provider.parse_number("1,234,567.5").expect("number"),
        1_234_567.5
    );
}

#[test]
fn drag_and_slider_behaviors_are_reachable_through_the_component_path() {
    use zenui::ui::behavior::drag::{
        DragAxis, DragBehavior, DragEvent, SliderBehavior, SliderEvent, TrackGeometry, ValueRange,
    };
    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};

    let mut host: BehaviorHost<Command<&'static str>, FakeClock> =
        BehaviorHost::new(FakeClock::new());
    let drag = host.start(DragBehavior::new("drag")).expect("drag");
    host.dispatch(
        &drag,
        DragEvent::PointerDown {
            pointer_id: 1,
            primary: true,
            position: Point::new(0.0, 0.0),
        },
    );
    assert_eq!(host.state(&drag).expect("drag state").pointer_id(), Some(1));

    let slider = host
        .start(SliderBehavior::single(
            "slider",
            ValueRange::new(0.0, 10.0, 1.0).expect("range"),
            0.0,
        ))
        .expect("slider");
    host.dispatch(
        &slider,
        SliderEvent::SetTrack(TrackGeometry::new(DragAxis::Horizontal, 0.0, 100.0)),
    );
    host.dispatch(&slider, SliderEvent::Key(Key::ArrowRight));
    assert_eq!(host.state(&slider).expect("slider state").lower(), 1.0);
}

#[test]
fn disclosure_behavior_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::disclosure::{
        DisclosureBehavior, DisclosureConfig, DisclosureEvent, DisclosureItem,
    };
    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};

    let mut host = BehaviorHost::new(FakeClock::new());
    let key = host
        .start(DisclosureBehavior::new(
            DisclosureConfig::single(),
            [DisclosureItem::new("panel")],
        ))
        .expect("start");
    let report = host.dispatch(&key, DisclosureEvent::Toggle(0));
    assert_eq!(
        report.commands(),
        &[Command::Open {
            target: "panel",
            reason: ChangeReason::TriggerPress,
        }]
    );
    assert!(host.state(&key).expect("state").is_open(0));
}

#[test]
fn tabs_behavior_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::roving::RovingItem;
    use zenui::ui::behavior::tabs::{TabsBehavior, TabsConfig, TabsEvent};
    use zenui::view::Key;

    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(TabsBehavior::new(
            TabsConfig::automatic(),
            [RovingItem::new("a", "Alpha"), RovingItem::new("b", "Beta")],
        ))
        .expect("start");
    host.dispatch(&key, TabsEvent::Focus(0));
    let report = host.dispatch(&key, TabsEvent::Key(Key::ArrowRight));
    assert_eq!(
        report.commands(),
        &[
            Command::Focus("b"),
            Command::Select {
                target: "b",
                index: 1,
                reason: ChangeReason::ListNavigation,
            },
        ]
    );
    assert_eq!(host.state(&key).and_then(|state| state.selected()), Some(1));
}

#[test]
fn menu_behavior_is_reachable_through_the_component_path() {
    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::menu::{MenuBehavior, MenuEvent, MenuItem};

    let mut host = BehaviorHost::<Command<&'static str>, _>::new(FakeClock::new());
    let key = host
        .start(MenuBehavior::new("menu", [MenuItem::action("a", "Alpha")]).trigger("trigger"))
        .expect("start");
    let report = host.dispatch(&key, MenuEvent::Open);
    assert_eq!(
        report.commands(),
        &[
            Command::Open {
                target: "menu",
                reason: ChangeReason::TriggerPress,
            },
            Command::Focus("a")
        ]
    );
    let report = host.dispatch(
        &key,
        MenuEvent::Close {
            reason: ChangeReason::EscapeKey,
        },
    );
    assert_eq!(
        report.commands(),
        &[
            Command::Close {
                target: "menu",
                reason: ChangeReason::EscapeKey,
            },
            Command::Focus("trigger")
        ]
    );
}

#[test]
fn tooltip_and_hover_card_behaviors_are_reachable_through_the_component_path() {
    use std::time::Duration;

    use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
    use zenui::ui::behavior::tooltip::{
        HoverCardBehavior, TooltipBehavior, TooltipEvent, TooltipState,
    };

    let clock = FakeClock::new();
    let mut host = BehaviorHost::<Command<&'static str>, _>::new(clock.clone());
    let key = host
        .start(TooltipBehavior::tooltip("tip", "anchor"))
        .expect("start the tooltip");
    host.dispatch(&key, TooltipEvent::PointerEnterAnchor { now: clock.now() });
    clock.advance(Duration::from_millis(500));
    let opened = host.poll_timers().expect("poll the tooltip delay");
    assert_eq!(
        opened.commands(),
        &[Command::Open {
            target: "tip",
            reason: ChangeReason::TriggerHover,
        }]
    );
    assert!(
        !opened
            .commands()
            .iter()
            .any(|command| matches!(command, Command::Focus(_))),
        "a tooltip never steals focus"
    );

    let escaped = host.dispatch(&key, TooltipEvent::Escape);
    assert_eq!(
        escaped.commands(),
        &[Command::Close {
            target: "tip",
            reason: ChangeReason::EscapeKey,
        }]
    );
    assert_eq!(
        host.state(&key).and_then(|state| state.last_close()),
        Some(ChangeReason::EscapeKey)
    );

    // hover card 与 tooltip 是同一个行为：交互内容预设只改变关闭宽限与
    // 指针/焦点保持来源。
    let hover_card = host
        .start(HoverCardBehavior::hover_card("card", "anchor"))
        .expect("start the hover card");
    assert!(
        host.state(&hover_card)
            .is_some_and(TooltipState::is_interactive)
    );
}
