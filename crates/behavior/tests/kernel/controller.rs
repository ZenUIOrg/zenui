//! 统一控制器内核测试：attach/detach、代际 stale、未挂载诊断、跨实例监听与 `ChangeOptions`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_behavior::kernel::{
    ChangeOptions, ChangeReason, ChangeSource, Controller, ControllerDiagnostic,
    ControllerDiagnosticKind, resolve_source,
};

struct Widget {
    id: u32,
    open: Cell<bool>,
    events: RefCell<Vec<(bool, ChangeReason, ChangeSource)>>,
}

impl Widget {
    fn new(id: u32) -> Rc<Self> {
        Rc::new(Self {
            id,
            open: Cell::new(false),
            events: RefCell::new(Vec::new()),
        })
    }

    fn set_open(&self, open: bool, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.open.set(open);
        self.events.borrow_mut().push((open, reason, source));
    }
}

#[test]
fn detached_writes_record_diagnostics_and_reads_stay_silent() {
    let ctrl = Controller::<Widget>::new("TestController");
    let sink_log = Rc::new(RefCell::new(Vec::<ControllerDiagnostic>::new()));
    ctrl.set_diagnostic_sink(Some({
        let sink_log = Rc::clone(&sink_log);
        Rc::new(move |diag| sink_log.borrow_mut().push(diag))
    }));

    assert!(!ctrl.is_attached());
    assert_eq!(ctrl.generation(), 0);

    // 读方法未挂载时静默返回 None，不产生任何诊断。
    assert_eq!(ctrl.read(|widget| widget.open.get()), None);
    assert!(ctrl.diagnostics().is_empty());
    assert!(sink_log.borrow().is_empty());

    // 写方法未挂载时无副作用并记录 BeforeAttach。
    assert_eq!(
        ctrl.write("open", |widget| widget.set_open(true, ChangeOptions::new())),
        None
    );
    let expected_before = ControllerDiagnostic {
        controller: "TestController",
        method: "open",
        kind: ControllerDiagnosticKind::BeforeAttach,
    };
    assert_eq!(ctrl.take_diagnostics(), vec![expected_before.clone()]);
    assert_eq!(*sink_log.borrow(), vec![expected_before]);

    // 挂载后读写生效。
    let widget = Widget::new(1);
    let token = ctrl.attach(&widget);
    assert!(ctrl.is_attached());
    assert_eq!(ctrl.generation(), 1);
    assert!(
        ctrl.write("open", |w| w.set_open(true, ChangeOptions::new()))
            .is_some()
    );
    assert_eq!(ctrl.read(|w| w.open.get()), Some(true));
    assert!(ctrl.diagnostics().is_empty());

    // 卸载后写入无副作用并记录 AfterDetach，读取仍静默。
    assert!(ctrl.detach(token));
    assert!(!ctrl.is_attached());
    assert_eq!(ctrl.read(|w| w.open.get()), None);
    assert!(ctrl.diagnostics().is_empty());
    assert_eq!(
        ctrl.write("close", |w| w.set_open(false, ChangeOptions::new())),
        None
    );
    assert!(
        widget.open.get(),
        "detached write must not touch old instance"
    );
    assert_eq!(
        ctrl.take_diagnostics(),
        vec![ControllerDiagnostic {
            controller: "TestController",
            method: "close",
            kind: ControllerDiagnosticKind::AfterDetach,
        }]
    );
}

#[test]
fn stale_detach_token_and_dropped_target_are_handled_explicitly() {
    let ctrl = Controller::<Widget>::new("StaleController");

    let first = Widget::new(1);
    let token1 = ctrl.attach(&first);
    let second = Widget::new(2);
    let token2 = ctrl.attach(&second);
    assert!(token2 > token1);

    // 旧实例的晚到 detach 必须被拒绝，不能拆掉新挂载的实例。
    assert!(!ctrl.detach(token1));
    assert!(ctrl.is_attached());
    assert_eq!(ctrl.read(|w| w.id), Some(2));

    // 不显式 detach 而直接释放目标实例：弱引用失效后表现为 StaleTarget。
    drop(second);
    assert!(!ctrl.is_attached());
    assert_eq!(ctrl.read(|w| w.id), None);
    assert!(ctrl.diagnostics().is_empty(), "stale read stays silent");

    assert_eq!(
        ctrl.write("open", |w| w.set_open(true, ChangeOptions::new())),
        None
    );
    assert_eq!(
        ctrl.take_diagnostics(),
        vec![ControllerDiagnostic {
            controller: "StaleController",
            method: "open",
            kind: ControllerDiagnosticKind::StaleTarget,
        }]
    );

    // 之后旧令牌仍不能误触发。
    assert!(!ctrl.detach(token2));
}

#[test]
fn listeners_survive_remount_and_support_reentrant_reads_and_unsubscribe() {
    let ctrl = Controller::<Widget>::new("ListenerController");
    let observed = Rc::new(RefCell::new(Vec::<Option<u32>>::new()));

    let sub = ctrl.subscribe({
        let ctrl = ctrl.clone();
        let observed = Rc::clone(&observed);
        move || {
            // 监听器在回调里重入读取控制器状态不得借用冲突。
            observed.borrow_mut().push(ctrl.read(|w| w.id));
        }
    });

    let first = Widget::new(10);
    let token1 = ctrl.attach(&first);
    ctrl.notify();
    assert!(ctrl.detach(token1));

    // 重挂载新实例后，早先登记的监听器仍持续收到通知。
    let second = Widget::new(20);
    let token2 = ctrl.attach(&second);
    ctrl.notify();

    assert_eq!(
        *observed.borrow(),
        vec![Some(10), Some(10), None, Some(20), Some(20)]
    );

    // 取消订阅后不再收到通知。
    sub.unsubscribe();
    assert!(ctrl.detach(token2));
    assert_eq!(observed.borrow().len(), 5);

    // 监听器 A 在通知批内退订监听器 B，B 本轮不得再运行。
    let sub_b: Rc<RefCell<Option<zenui_behavior::kernel::ControllerSubscription>>> =
        Rc::new(RefCell::new(None));
    let b_hits = Rc::new(Cell::new(0usize));
    let _sub_a = ctrl.subscribe({
        let sub_b = Rc::clone(&sub_b);
        move || {
            if let Some(b) = sub_b.borrow_mut().take() {
                b.unsubscribe();
            }
        }
    });
    *sub_b.borrow_mut() = Some(ctrl.subscribe({
        let b_hits = Rc::clone(&b_hits);
        move || b_hits.set(b_hits.get() + 1)
    }));
    ctrl.notify();
    assert_eq!(b_hits.get(), 0);
}

#[test]
fn change_options_resolve_matches_event_path_rules() {
    // 默认：Imperative -> Programmatic。
    assert_eq!(
        ChangeOptions::new().resolve(ChangeReason::Imperative),
        (ChangeReason::Imperative, ChangeSource::Programmatic)
    );

    // 代理来源优先，即使默认原因属于程序化。
    assert_eq!(
        ChangeOptions::new()
            .with_source(ChangeSource::Agent)
            .resolve(ChangeReason::Imperative),
        (ChangeReason::Imperative, ChangeSource::Agent)
    );

    // 显式非程序化原因保留传入来源，与 `resolve_source` 一致。
    assert_eq!(
        ChangeOptions::new()
            .with_reason(ChangeReason::Shortcut)
            .with_source(ChangeSource::Keyboard)
            .resolve(ChangeReason::Imperative),
        (
            ChangeReason::Shortcut,
            resolve_source(ChangeReason::Shortcut, Some(ChangeSource::Keyboard), None)
        )
    );

    // 程序化原因不采纳普通输入来源，与 `resolve_source` 一致。
    assert_eq!(
        ChangeOptions::new()
            .with_reason(ChangeReason::Imperative)
            .with_source(ChangeSource::Mouse)
            .resolve(ChangeReason::Imperative),
        (
            ChangeReason::Imperative,
            resolve_source(ChangeReason::Imperative, Some(ChangeSource::Mouse), None)
        )
    );

    // 写入端到端携带解析后的 reason 与 source。
    let ctrl = Controller::<Widget>::new("OptionsController");
    let widget = Widget::new(7);
    let _token = ctrl.attach(&widget);
    let opts = ChangeOptions::new()
        .with_reason(ChangeReason::TriggerPress)
        .with_source(ChangeSource::Touch);
    ctrl.write("open", |w| w.set_open(true, opts));
    assert_eq!(
        *widget.events.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Touch)]
    );
}

#[test]
fn controller_unsubscribe_drops_listener_outside_borrow() {
    struct NestedUnsub {
        ctrl: Controller<Widget>,
        other: Rc<RefCell<Option<zenui_behavior::kernel::ControllerSubscription>>>,
        checked_attached: Rc<Cell<bool>>,
    }
    impl Drop for NestedUnsub {
        fn drop(&mut self) {
            let _ = self.ctrl.is_attached();
            self.checked_attached.set(true);
            if let Some(sub) = self.other.borrow_mut().take() {
                sub.unsubscribe();
            }
        }
    }

    let ctrl = Controller::<Widget>::new("DropOrderController");
    let other_slot: Rc<RefCell<Option<zenui_behavior::kernel::ControllerSubscription>>> =
        Rc::new(RefCell::new(None));
    let checked = Rc::new(Cell::new(false));
    let other_hits = Rc::new(Cell::new(0usize));

    *other_slot.borrow_mut() = Some(ctrl.subscribe({
        let hits = Rc::clone(&other_hits);
        move || hits.set(hits.get() + 1)
    }));
    let guard = NestedUnsub {
        ctrl: ctrl.clone(),
        other: Rc::clone(&other_slot),
        checked_attached: Rc::clone(&checked),
    };
    let sub_a = ctrl.subscribe(move || {
        let _keep = &guard;
    });

    sub_a.unsubscribe();
    assert!(checked.get());
    ctrl.notify();
    assert_eq!(other_hits.get(), 0);
}

#[test]
fn controller_attach_panic_rolls_back_binding() {
    let ctrl = Controller::<Widget>::new("PanicAttachController");
    let first = Widget::new(1);
    let first_token = ctrl.attach(&first);
    assert!(ctrl.is_attached());

    let sub = ctrl.subscribe(|| {
        panic!("attach listener panic");
    });
    let second = Widget::new(2);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = ctrl.attach(&second);
    }));
    assert!(panicked.is_err());
    sub.unsubscribe();

    // 失败的第二次 attach 必须回滚到之前的绑定，不泄漏无法释放的令牌。
    assert_eq!(ctrl.read(|w| w.id), Some(1));
    assert!(ctrl.detach(first_token));
    assert!(!ctrl.is_attached());
}
