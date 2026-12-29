//! Batch 3B（`ui::Input`、`shadcn::Input`、`shadcn::Textarea`、`shadcn::InputGroup`、
//! `shadcn::Field`、`ui::NativeSelect`、`shadcn::NativeSelect`）全量行为、状态机、键盘、
//! 控制器、去重与受控/非受控契约回归。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui::model::{FilterId, FilterSpec, SchemaBuilder};
use zenui::prelude::*;
use zenui::presentation::{SnapshotAttr, SnapshotState};
use zenui::shadcn::{
    Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel, FieldLegend,
    FieldOrientation, FieldSeparator, FieldSet, Input as ShadcnInput, InputGroup, InputGroupAddon,
    InputGroupAddonAlign, InputGroupButton, InputGroupButtonSize, InputGroupInput, InputGroupText,
    InputGroupTextarea, NativeSelect, NativeSelectOptGroup, NativeSelectOption, NativeSelectSize,
    Textarea as ShadcnTextarea,
};
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    Input as UiInput, InputController, NativeSelectContext, NativeSelectController,
    NativeSelectOpen, NativeSelectOpenChange, TextareaSubmitShortcut,
};

fn focused_label(app: &Runtime) -> Option<String> {
    app.focused().and_then(|info| info.label)
}

#[test]
fn input_uncontrolled_controlled_cancel_memo_bridge_and_controller() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let controller = InputController::new();
    let cancel_next = Rc::new(RefCell::new(false));
    let recorded: Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let ctrl_log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let ctrl_sig_probe: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let probe_val: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let probe_bool: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let ctrl_for_mount = controller.clone();
    let cancel_for_mount = Rc::clone(&cancel_next);
    let recorded_for_mount = Rc::clone(&recorded);
    let ctrl_log_for_mount = Rc::clone(&ctrl_log);
    let ctrl_sig_probe_for_mount = Rc::clone(&ctrl_sig_probe);
    let probe_val_for_mount = Rc::clone(&probe_val);
    let probe_bool_for_mount = Rc::clone(&probe_bool);

    app.mount(move || {
        let ctrl_signal = signal(String::from("init"));
        let memo_source = signal(String::from("alpha"));
        let mounted = signal(true);
        let derived = memo(move || memo_source.get());

        let cancel_flag = Rc::clone(&cancel_for_mount);
        let recorded_cb = Rc::clone(&recorded_for_mount);
        let ctrl_inner = ctrl_for_mount.clone();
        let make_uncontrolled = move || {
            let cancel_flag = Rc::clone(&cancel_flag);
            let recorded_cb = Rc::clone(&recorded_cb);
            let ctrl_inner = ctrl_inner.clone();
            view! {
                <ShadcnInput
                    aria:label="Uncontrolled"
                    value="hello"
                    controller={ctrl_inner}
                    on_value_change={move |next: String, details: ChangeDetails| {
                        recorded_cb.borrow_mut().push((
                            next,
                            details.reason(),
                            details.source(),
                        ));
                        if *cancel_flag.borrow() {
                            details.cancel();
                        }
                    }}
                />
            }
        };
        let uncontrolled_branch = Children::from(move || {
            Ok(MountPlan::new(vec![zenui::view::show(
                mounted,
                make_uncontrolled,
                None,
            )]))
        });

        let c_set = ctrl_for_mount.clone();
        let c_clear = ctrl_for_mount.clone();
        let c_read = ctrl_for_mount.clone();
        let c_after = ctrl_for_mount.clone();
        let p_val = Rc::clone(&probe_val_for_mount);
        let p_bool_set = Rc::clone(&probe_bool_for_mount);
        let p_bool_clr = Rc::clone(&probe_bool_for_mount);
        let p_bool_after = Rc::clone(&probe_bool_for_mount);
        let c_log = Rc::clone(&ctrl_log_for_mount);
        let p_ctrl_sig = Rc::clone(&ctrl_sig_probe_for_mount);

        view! {
            <view>
                {uncontrolled_branch}
                <ShadcnInput
                    aria:label="ControlledSignal"
                    value={ctrl_signal}
                    on_value_change={move |next: String, _| {
                        if next.len() <= 6 {
                            ctrl_signal.set(next.clone());
                            c_log.borrow_mut().push(next);
                        }
                    }}
                />
                <UiInput
                    aria:label="ControlledMemo"
                    value={derived}
                    on_value_change={move |_: String, details: ChangeDetails| {
                        details.cancel();
                    }}
                />
                <button aria:label="DrvReadCtrlSig" on:click={move |_| {
                    *p_ctrl_sig.borrow_mut() = ctrl_signal.get();
                }}>"cs"</button>
                <button aria:label="DrvRead" on:click={move |_| {
                    *p_val.borrow_mut() = c_read.value();
                }}>"r"</button>
                <button aria:label="DrvSetProg" on:click={move |_| {
                    *p_bool_set.borrow_mut() = c_set.set_value("programmatic");
                }}>"s"</button>
                <button aria:label="DrvClear" on:click={move |_| {
                    *p_bool_clr.borrow_mut() = c_clear.clear();
                }}>"c"</button>
                <button aria:label="DrvMemoBeta" on:click={move |_| {
                    memo_source.set(String::from("beta"));
                }}>"b"</button>
                <button aria:label="DrvMemoAlpha" on:click={move |_| {
                    memo_source.set(String::from("alpha"));
                }}>"a"</button>
                <button aria:label="DrvUnmount" on:click={move |_| {
                    mounted.set(false);
                }}>"u"</button>
                <button aria:label="DrvAfterUnmount" on:click={move |_| {
                    *p_bool_after.borrow_mut() = c_after.set_value("after") || c_after.focus().is_ok();
                }}>"z"</button>
            </view>
        }
    })
    .expect("mount inputs");

    // 1. 零 MemoValueBinding 诊断：受控 Memo 通过镜像信号无诊断同步。
    assert!(
        app.take_diagnostics().is_empty(),
        "ControlledRead Input must emit zero RuntimeDiagnostic::MemoValueBinding"
    );
    assert!(controller.is_attached());
    app.click_label("DrvRead").expect("read");
    assert_eq!(probe_val.borrow().as_deref(), Some("hello"));

    // 2. 非受控输入正常结算并记录 InputChange 原因。
    app.input("Uncontrolled", "world").expect("input world");
    app.click_label("DrvRead").expect("read world");
    assert_eq!(probe_val.borrow().as_deref(), Some("world"));
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Uncontrolled")
            .expect("el")
            .text_value(),
        Some("world")
    );
    assert_eq!(
        recorded.borrow().last().unwrap().1,
        ChangeReason::InputChange
    );

    // 3. 非受控回调调用 details.cancel() 必须同 turn 回退文本。
    *cancel_next.borrow_mut() = true;
    app.input("Uncontrolled", "rejected")
        .expect("canceled input");
    app.click_label("DrvRead").expect("read canceled");
    assert_eq!(probe_val.borrow().as_deref(), Some("world"));
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Uncontrolled")
            .expect("el")
            .text_value(),
        Some("world"),
        "canceling uncontrolled on_value_change must snap editor text back in the same turn"
    );
    *cancel_next.borrow_mut() = false;

    // 4. 控制器 set_value / clear 语义与 Programmatic 来源。
    app.click_label("DrvSetProg").expect("set prog");
    assert!(*probe_bool.borrow());
    app.click_label("DrvRead").expect("read prog");
    assert_eq!(probe_val.borrow().as_deref(), Some("programmatic"));
    assert_eq!(
        recorded.borrow().last().unwrap().1,
        ChangeReason::Imperative
    );
    assert_eq!(
        recorded.borrow().last().unwrap().2,
        ChangeSource::Programmatic
    );
    app.click_label("DrvClear").expect("clear");
    assert!(*probe_bool.borrow());
    app.click_label("DrvRead").expect("read empty");
    assert_eq!(probe_val.borrow().as_deref(), Some(""));
    app.click_label("DrvClear").expect("clear again");
    assert!(
        !*probe_bool.borrow(),
        "clearing already-empty input returns false"
    );

    // 5. 受控 Signal 仅接受满足长度规则的新值；父级拒绝时不改写父级信号。
    app.input("ControlledSignal", "ok123").expect("accept");
    assert_eq!(ctrl_log.borrow().as_slice(), &["ok123"]);
    app.click_label("DrvReadCtrlSig").expect("read ctrl sig");
    assert_eq!(ctrl_sig_probe.borrow().as_str(), "ok123");
    app.input("ControlledSignal", "too_long_value")
        .expect("reject");
    assert_eq!(ctrl_log.borrow().as_slice(), &["ok123"]);
    app.click_label("DrvReadCtrlSig")
        .expect("read ctrl sig after reject");
    assert_eq!(
        ctrl_sig_probe.borrow().as_str(),
        "ok123",
        "rejected controlled input must not mutate parent Signal"
    );

    // 6. 受控 Memo 往返更新 "alpha" -> "beta" -> "alpha" 不被端点去重吞掉。
    app.click_label("DrvMemoBeta").expect("memo beta");
    let report = app.settle_observations().expect("obs beta");
    assert!(report.errors().is_empty());
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ControlledMemo")
            .expect("memo el")
            .text_value(),
        Some("beta")
    );
    app.click_label("DrvMemoAlpha").expect("memo alpha");
    let report = app.settle_observations().expect("obs alpha");
    assert!(report.errors().is_empty());
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ControlledMemo")
            .expect("memo el")
            .text_value(),
        Some("alpha")
    );
    // ControlledRead (Memo) input canceled in on_value_change snaps back in the same turn.
    app.input("ControlledMemo", "rejected-memo")
        .expect("canceled memo input");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ControlledMemo")
            .expect("memo el after cancel")
            .text_value(),
        Some("alpha"),
        "canceling on_value_change on ControlledRead Input must snap editor back to Memo value"
    );

    // 7. 卸载后控制器安全解绑，所有操作无 panic。
    app.click_label("DrvUnmount").expect("unmount");
    assert!(!controller.is_attached());
    app.click_label("DrvRead").expect("read after unmount");
    assert_eq!(*probe_val.borrow(), None);
    app.click_label("DrvAfterUnmount").expect("after unmount");
    assert!(!*probe_bool.borrow());
}

#[test]
fn input_and_textarea_reject_zero_rows_and_handle_submit_shortcuts_password_and_readonly() {
    let mut bad = Runtime::new();
    let err = bad.mount(|| view! { <ShadcnTextarea rows={0u16} /> });
    assert!(err.is_err(), "rows=0 must be rejected at mount time");

    let mut app = Runtime::new();
    let submitted: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let s1 = Rc::clone(&submitted);
    let s2 = Rc::clone(&submitted);
    let s3 = Rc::clone(&submitted);
    let ro_write_res: Rc<RefCell<bool>> = Rc::new(RefCell::new(true));
    let dis_write_res: Rc<RefCell<bool>> = Rc::new(RefCell::new(true));
    let ro_res_cb = Rc::clone(&ro_write_res);
    let dis_res_cb = Rc::clone(&dis_write_res);

    app.mount(move || {
        let masked = signal(true);
        let ro_ctrl = InputController::new();
        let dis_ctrl = InputController::new();
        let ro_mount = ro_ctrl.clone();
        let dis_mount = dis_ctrl.clone();
        let s1 = Rc::clone(&s1);
        let s2 = Rc::clone(&s2);
        let s3 = Rc::clone(&s3);
        let ro_res_cb = Rc::clone(&ro_res_cb);
        let dis_res_cb = Rc::clone(&dis_res_cb);
        view! {
            <view>
                <ShadcnInput
                    aria:label="SingleSubmit"
                    value="ping"
                    password={masked}
                    on_submit={move |val: String, _| s1.borrow_mut().push(format!("single:{val}"))}
                />
                <ShadcnTextarea
                    aria:label="ModEnterArea"
                    value="line1"
                    rows={3u16}
                    submit_shortcut={TextareaSubmitShortcut::ModEnter}
                    on_submit={move |val: String, _| s2.borrow_mut().push(format!("mod:{val}"))}
                />
                <ShadcnTextarea
                    aria:label="PlainEnterArea"
                    value="chat"
                    rows={2u16}
                    submit_shortcut={TextareaSubmitShortcut::EnterWithoutShift}
                    on_submit={move |val: String, _| s3.borrow_mut().push(format!("enter:{val}"))}
                />
                <ShadcnInput aria:label="ReadOnlyIn" value="fixed" read_only={true} controller={ro_mount} />
                <ShadcnInput aria:label="DisabledIn" value="locked" disabled={true} controller={dis_mount} />
                <button aria:label="DrvUnmask" on:click={move |_| masked.set(false)}>"u"</button>
                <button aria:label="DrvTryWriteLocked" on:click={move |_| {
                    *ro_res_cb.borrow_mut() = ro_ctrl.set_value("hack");
                    *dis_res_cb.borrow_mut() = dis_ctrl.set_value("hack");
                }}>"w"</button>
            </view>
        }
    })
    .expect("mount submit inputs");

    // 1. 响应式 password 属性切换。
    let snap = app.presentation().expect("snap");
    assert_eq!(
        snap.find_label("SingleSubmit")
            .expect("single")
            .attr("password")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    app.click_label("DrvUnmask").expect("unmask");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("SingleSubmit")
            .expect("single")
            .attr("password")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    // 2. 单行 Enter 触发 on_submit。
    let single_id = app
        .presentation()
        .expect("snap")
        .find_label("SingleSubmit")
        .expect("single")
        .id();
    app.focus_node(single_id).expect("focus single");
    app.keydown_node(single_id, Key::Enter).expect("enter");
    assert_eq!(submitted.borrow().as_slice(), &["single:ping"]);

    // 3. ModEnter：普通 Enter 插入换行不提交；Ctrl+Enter 提交且不追加换行。
    let mod_id = app
        .presentation()
        .expect("snap")
        .find_label("ModEnterArea")
        .expect("mod")
        .id();
    app.focus_node(mod_id).expect("focus mod");
    app.set_caret_node(mod_id, usize::MAX).expect("caret end");
    app.dispatch_intent(Intent::keydown(mod_id, Key::Enter, Modifiers::default()))
        .expect("newline enter");
    assert_eq!(submitted.borrow().len(), 1);
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ModEnterArea")
            .expect("mod")
            .text_value(),
        Some("line1\n")
    );
    app.dispatch_intent(Intent::keydown(
        mod_id,
        Key::Enter,
        Modifiers::new(false, true, false, false),
    ))
    .expect("ctrl+enter");
    assert_eq!(submitted.borrow().len(), 2);
    assert_eq!(submitted.borrow()[1], "mod:line1\n");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ModEnterArea")
            .expect("mod")
            .text_value(),
        Some("line1\n"),
        "Ctrl+Enter submit must consume Enter without inserting a second newline"
    );

    // 4. EnterWithoutShift：普通 Enter 提交；Shift+Enter 插入换行。
    let plain_id = app
        .presentation()
        .expect("snap")
        .find_label("PlainEnterArea")
        .expect("plain")
        .id();
    app.focus_node(plain_id).expect("focus plain");
    app.set_caret_node(plain_id, usize::MAX)
        .expect("caret plain end");
    app.dispatch_intent(Intent::keydown(plain_id, Key::Enter, Modifiers::default()))
        .expect("plain enter submit");
    assert_eq!(submitted.borrow().len(), 3);
    assert_eq!(submitted.borrow()[2], "enter:chat");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("PlainEnterArea")
            .expect("plain")
            .text_value(),
        Some("chat"),
        "EnterWithoutShift submit must consume Enter without inserting a newline"
    );
    app.dispatch_intent(Intent::keydown_with(
        plain_id,
        Key::Enter,
        Code::Other(0),
        Modifiers::default(),
        true,
    ))
    .expect("repeated Enter under EnterWithoutShift");
    assert_eq!(
        submitted.borrow().len(),
        3,
        "repeated Enter must not fire duplicate on_submit"
    );
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("PlainEnterArea")
            .expect("plain after repeat")
            .text_value(),
        Some("chat"),
        "repeated Enter under EnterWithoutShift must still be consumed without inserting a newline"
    );
    app.dispatch_intent(Intent::keydown(
        plain_id,
        Key::Enter,
        Modifiers::new(true, false, false, false),
    ))
    .expect("shift+enter newline");
    assert_eq!(submitted.borrow().len(), 3);
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("PlainEnterArea")
            .expect("plain")
            .text_value(),
        Some("chat\n")
    );

    // 5. read_only 与 disabled 阻止控制器写入。
    app.click_label("DrvTryWriteLocked").expect("try write");
    assert!(!*ro_write_res.borrow());
    assert!(!*dis_write_res.borrow());
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ReadOnlyIn")
            .expect("ro")
            .text_value(),
        Some("fixed")
    );
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("DisabledIn")
            .expect("dis")
            .text_value(),
        Some("locked")
    );
}

#[test]
fn input_group_addon_focuses_control_while_button_click_does_not_bubble() {
    let mut app = Runtime::new();
    let btn_clicks: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));
    let clicks_cb = Rc::clone(&btn_clicks);

    app.mount(move || {
        let inp_ref = element_ref();
        let clicks_cb = Rc::clone(&clicks_cb);
        view! {
            <InputGroup>
                <InputGroupAddon
                    aria:label="PrefixAddon"
                    align={InputGroupAddonAlign::InlineStart}
                    target={inp_ref}
                >
                    <InputGroupText>"https://"</InputGroupText>
                </InputGroupAddon>
                <InputGroupInput
                    ref={inp_ref}
                    aria:label="GroupControl"
                    value="zenui"
                />
                <InputGroupAddon
                    aria:label="ActionAddon"
                    align={InputGroupAddonAlign::InlineEnd}
                    target={inp_ref}
                >
                    <InputGroupButton
                        aria:label="ActionBtn"
                        size={InputGroupButtonSize::Xs}
                        on:click={move || {
                            *clicks_cb.borrow_mut() += 1;
                        }}
                    >
                        "Go"
                    </InputGroupButton>
                </InputGroupAddon>
                <InputGroupTextarea aria:label="GroupArea" rows={2u16} />
            </InputGroup>
        }
    })
    .expect("mount input group");

    let snap = app.presentation().expect("snap");
    let ctrl_el = snap.find_label("GroupControl").expect("control");
    assert_eq!(
        ctrl_el.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("input-group-control")
    );
    let area_el = snap.find_label("GroupArea").expect("area");
    assert_eq!(
        area_el.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("input-group-control")
    );

    // 点击文本附着槽将焦点移至关联输入。
    app.click_label("PrefixAddon").expect("click addon");
    assert_eq!(focused_label(&app).as_deref(), Some("GroupControl"));

    // 失焦后点击按钮：触发按钮回调，但不冒泡回 InputGroupAddon 偷走焦点到输入框。
    let btn_id = snap.find_label("ActionBtn").expect("btn").id();
    app.focus_node(btn_id).expect("focus btn");
    app.click_label("ActionBtn").expect("click btn");
    assert_eq!(*btn_clicks.borrow(), 1);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("ActionBtn"),
        "clicking InputGroupButton must not bubble to InputGroupAddon and steal focus to input"
    );
}

#[test]
fn field_error_deduplicates_and_transitions_cleanly_across_reactive_cycles() {
    let mut app = Runtime::new();

    app.mount(move || {
        let errors_sig = signal(Vec::<String>::new());
        view! {
            <FieldSet>
                <FieldLegend>"Account"</FieldLegend>
                <FieldGroup>
                    <Field orientation={FieldOrientation::Vertical}>
                        <FieldLabel>"Email"</FieldLabel>
                        <FieldContent>
                            <FieldDescription>"We never spam."</FieldDescription>
                        </FieldContent>
                        <FieldError aria:label="ReactiveErr" errors={errors_sig} />
                    </Field>
                    <FieldSeparator>"or"</FieldSeparator>
                    <FieldError aria:label="StaticEmpty" errors={vec!["   ", ""]} />
                    <FieldError aria:label="StaticDup" errors={vec!["Taken", "Taken"]} />
                    <FieldError aria:label="StaticMulti" errors={vec!["One", "Two", "One"]} />
                    <button aria:label="Set1" on:click={move |_| errors_sig.set(vec![String::from("First"), String::from("First")])}>"1"</button>
                    <button aria:label="Set2" on:click={move |_| errors_sig.set(vec![String::from("Alpha"), String::from("Beta")])}>"2"</button>
                    <button aria:label="Set3" on:click={move |_| errors_sig.set(vec![String::from("E1"), String::from("E2"), String::from("E3")])}>"3"</button>
                    <button aria:label="Set0" on:click={move |_| errors_sig.set(Vec::new())}>"0"</button>
                    <button aria:label="SetRec" on:click={move |_| errors_sig.set(vec![String::from("Recovered")])}>"r"</button>
                </FieldGroup>
            </FieldSet>
        }
    })
    .expect("mount field");

    let snap = app.presentation().expect("initial snap");
    // 静态空错误隐藏单根节点（支持 aria:label / id / ref 透传且不占布局与无障碍树）。
    let static_empty = snap.find_label("StaticEmpty").expect("static empty root");
    assert_eq!(
        static_empty
            .attr("data-hidden")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(
        static_empty.semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(static_empty.text(), "");
    // 静态重复两条去重后直接单行渲染，不生成 role="list"。
    let static_dup = snap.find_label("StaticDup").expect("static dup");
    let dup_children: Vec<_> = static_dup
        .children()
        .filter_map(|n| n.as_element())
        .collect();
    assert_eq!(dup_children.len(), 1);
    assert_eq!(dup_children[0].text(), "Taken");
    assert_ne!(dup_children[0].semantics().role(), Some(Role::List));
    // 静态两条唯一错误渲染 2 个 role="listitem"。
    let static_multi = snap.find_label("StaticMulti").expect("static multi");
    let multi_items: Vec<_> = static_multi
        .children()
        .filter_map(|n| n.as_element())
        .flat_map(|list| list.children())
        .filter_map(|n| n.as_element())
        .filter(|el| el.semantics().role() == Some(Role::ListItem))
        .collect();
    assert_eq!(multi_items.len(), 2);

    // 响应式 0 -> 1 -> 2 -> 3 -> 0 -> 1 全周期验证。
    let reactive = snap.find_label("ReactiveErr").expect("reactive err");
    assert_eq!(
        reactive.attr("data-hidden").and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    app.click_label("Set1").expect("1 err");
    let snap = app.presentation().expect("1 err snap");
    let r = snap.find_label("ReactiveErr").expect("reactive err");
    assert_ne!(
        r.attr("data-hidden").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert!(app.texts().iter().any(|t| t == "First"));

    app.click_label("Set2").expect("2 errs");
    assert!(app.texts().iter().any(|t| t == "Alpha"));
    assert!(app.texts().iter().any(|t| t == "Beta"));

    // 2 -> 3（保持 is_multi == true 但内容变化）：奇偶分支翻转必须刷新全部 3 条。
    app.click_label("Set3").expect("3 errs");
    let texts = app.texts();
    assert!(texts.iter().any(|t| t == "E1"));
    assert!(texts.iter().any(|t| t == "E2"));
    assert!(texts.iter().any(|t| t == "E3"));
    assert!(!texts.iter().any(|t| t == "Alpha"));

    // 3 -> 0 -> 1 完整复现不丢失节点属性。
    app.click_label("Set0").expect("clear errs");
    assert_eq!(
        app.presentation()
            .expect("cleared")
            .find_label("ReactiveErr")
            .expect("reactive")
            .attr("data-hidden")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    app.click_label("SetRec").expect("recover err");
    assert!(app.texts().iter().any(|t| t == "Recovered"));
}

#[test]
fn native_select_keyboard_roving_typeahead_escape_uia_and_cancel_invariants() {
    let clock = FakeClock::new();
    let mut app = Runtime::with_clock(clock.clone());
    let controller = NativeSelectController::new();
    let cancel_val = Rc::new(RefCell::new(false));
    let cancel_val_cb = Rc::clone(&cancel_val);
    let reasons: Rc<RefCell<Vec<(String, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let reasons_cb = Rc::clone(&reasons);
    let open_events: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let open_cb = Rc::clone(&open_events);
    let probe_val: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let probe_set_ok: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let ctrl_mount = controller.clone();
    let probe_val_cb = Rc::clone(&probe_val);
    let probe_set_cb = Rc::clone(&probe_set_ok);
    app.mount(move || {
        let cancel_val_cb = Rc::clone(&cancel_val_cb);
        let reasons_cb = Rc::clone(&reasons_cb);
        let open_cb = Rc::clone(&open_cb);
        let ctx = NativeSelectContext::builder("todo")
            .placeholder("Select status")
            .aria_label("Status")
            .on_value_change(move |next: String, details: ChangeDetails| {
                reasons_cb.borrow_mut().push((next, details.reason()));
                if *cancel_val_cb.borrow() {
                    details.cancel();
                }
            })
            .on_open_change(move |open: bool, details: ChangeDetails| {
                open_cb.borrow_mut().push((open, details.reason()));
            })
            .build();
        let ro_ctx = NativeSelectContext::builder("alpha")
            .aria_label("ReadOnlySel")
            .read_only(true)
            .build();
        let dis_ctx = NativeSelectContext::builder("locked")
            .aria_label("DisabledSel")
            .disabled(true)
            .build();

        let c_read = ctrl_mount.clone();
        let c_set_arch = ctrl_mount.clone();
        let c_set_done = ctrl_mount.clone();
        let c_open = ctrl_mount.clone();
        let c_out = ctrl_mount.clone();
        let p_val = Rc::clone(&probe_val_cb);
        let p_arch = Rc::clone(&probe_set_cb);
        let p_done = Rc::clone(&probe_set_cb);

        view! {
            <view>
                <NativeSelect context={ctx} controller={ctrl_mount.clone()} size={NativeSelectSize::Default}>
                    <NativeSelectOption context={ctx} value="todo" label="Todo" />
                    <NativeSelectOption context={ctx} value="blocked" label="Blocked" disabled={true} />
                    <NativeSelectOptGroup label="Archive" disabled={true}>
                        <NativeSelectOption context={ctx} value="archived" label="Archived" />
                    </NativeSelectOptGroup>
                    <NativeSelectOptGroup label="Active">
                        <NativeSelectOption context={ctx} value="doing" label="Doing" />
                        <NativeSelectOption context={ctx} value="done" label="Done" />
                    </NativeSelectOptGroup>
                </NativeSelect>
                <NativeSelect context={ro_ctx} size={NativeSelectSize::Sm}>
                    <NativeSelectOption context={ro_ctx} value="alpha" label="Alpha" />
                    <NativeSelectOption context={ro_ctx} value="beta" label="Beta" />
                </NativeSelect>
                <NativeSelect context={dis_ctx}>
                    <NativeSelectOption context={dis_ctx} value="locked" label="Locked" />
                </NativeSelect>
                <button aria:label="DrvSelRead" on:click={move |_| *p_val.borrow_mut() = c_read.value()}>"r"</button>
                <button aria:label="DrvSelSetArchived" on:click={move |_| *p_arch.borrow_mut() = c_set_arch.set_value("archived")}>"a"</button>
                <button aria:label="DrvSelSetDone" on:click={move |_| *p_done.borrow_mut() = c_set_done.set_value("done")}>"d"</button>
                <button aria:label="DrvSelOpen" on:click={move |_| c_open.open()}>"o"</button>
                <button aria:label="DrvSelOutside" on:click={move |_| c_out.outside_press()}>"x"</button>
            </view>
        }
    })
    .expect("mount native select");

    assert!(controller.is_attached());
    assert!(!controller.is_open());
    app.click_label("DrvSelRead").expect("read sel");
    assert_eq!(probe_val.borrow().as_deref(), Some("todo"));

    let trigger_id = app
        .presentation()
        .expect("snap")
        .find_label("Status")
        .expect("trigger")
        .id();
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Status")
            .expect("trigger")
            .text_value(),
        Some("Todo")
    );

    // 1. ArrowDown 打开弹层并把焦点移到选中项 "Todo"。
    app.focus_node(trigger_id).expect("focus trigger");
    app.keydown_node(trigger_id, Key::ArrowDown)
        .expect("open via ArrowDown");
    assert!(controller.is_open());
    let snap = app.presentation().expect("open snap");
    assert_eq!(
        snap.find_label("Status")
            .expect("trigger")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true)
    );
    let todo_opt = snap.find_label("Todo").expect("todo opt").id();
    let doing_opt = snap.find_label("Doing").expect("doing opt").id();
    let done_opt = snap.find_label("Done").expect("done opt").id();
    assert_eq!(focused_label(&app).as_deref(), Some("Todo"));
    // 禁用 OptGroup 下的选项自动继承 disabled，无法被点击或控制器选中且被方向键跳过。
    assert!(
        snap.find_label("Archived")
            .expect("archived opt")
            .disabled(),
        "option inside disabled NativeSelectOptGroup must inherit disabled"
    );
    app.click_label("DrvSelSetArchived").expect("try archived");
    assert!(!*probe_set_ok.borrow());

    // 2. ArrowDown 跳过禁用的 "Blocked" 与禁用分组下的 "Archived"，直接落到 "Doing"，Enter 选中并关闭回焦触发器。
    app.keydown_node(todo_opt, Key::ArrowDown)
        .expect("skip blocked and disabled optgroup");
    assert_eq!(focused_label(&app).as_deref(), Some("Doing"));
    app.keydown_node(doing_opt, Key::Enter)
        .expect("select doing");
    assert!(!controller.is_open());
    assert_eq!(focused_label(&app).as_deref(), Some("Status"));
    app.click_label("DrvSelRead").expect("read doing");
    assert_eq!(probe_val.borrow().as_deref(), Some("doing"));
    // 3. 重新打开后 End 跳到 "Done"，但 Escape 取消不改值并回焦触发器。
    app.focus_node(trigger_id).expect("focus trigger");
    app.keydown_node(trigger_id, Key::Space)
        .expect("open space");
    assert!(controller.is_open());
    assert_eq!(focused_label(&app).as_deref(), Some("Doing"));
    app.keydown_node(doing_opt, Key::End).expect("end");
    assert_eq!(focused_label(&app).as_deref(), Some("Done"));
    app.keydown_node(done_opt, Key::Escape).expect("escape");
    assert!(!controller.is_open());
    assert_eq!(focused_label(&app).as_deref(), Some("Status"));
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Status")
            .expect("trigger")
            .text_value(),
        Some("Doing")
    );
    assert_eq!(
        open_events.borrow().last().unwrap().1,
        ChangeReason::EscapeKey
    );

    // 4. 关闭态首字键入（Typeahead）：超过 500ms 后键入 't' 直接选中 "Todo"；
    //    随后键入 'd' 选中 "Doing"，100ms 内打开弹层时必须重置缓冲，使打开态键入 't' 聚焦 "Todo"（而非拼成 "dt" 失配）。
    clock.advance(Duration::from_millis(600));
    app.keydown_node(trigger_id, Key::Character('t'))
        .expect("typeahead t");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Status")
            .expect("trigger")
            .text_value(),
        Some("Todo")
    );
    assert_eq!(
        reasons.borrow().last().unwrap().1,
        ChangeReason::ListNavigation
    );
    clock.advance(Duration::from_millis(600));
    app.keydown_node(trigger_id, Key::Character('d'))
        .expect("closed typeahead d");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Status")
            .expect("trigger")
            .text_value(),
        Some("Doing")
    );
    clock.advance(Duration::from_millis(100));
    app.keydown_node(trigger_id, Key::ArrowDown)
        .expect("open within 500ms window");
    assert!(controller.is_open());
    assert_eq!(focused_label(&app).as_deref(), Some("Doing"));
    app.keydown_node(doing_opt, Key::Character('t'))
        .expect("open typeahead t after Opened reset");
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("Todo"),
        "PopupChange::Opened must reset typeahead buffer so closed prefix 'd' does not combine with open 't' into 'dt'"
    );
    app.keydown_node(todo_opt, Key::Enter)
        .expect("re-select Todo and close");
    assert!(!controller.is_open());

    // 5. 回调取消阻止值改变。
    *cancel_val.borrow_mut() = true;
    app.click_label("DrvSelSetDone").expect("try canceled done");
    assert!(!*probe_set_ok.borrow());
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("Status")
            .expect("trigger")
            .text_value(),
        Some("Todo")
    );
    *cancel_val.borrow_mut() = false;

    // 6. outside_press 强制关闭。
    app.click_label("DrvSelOpen").expect("open");
    assert!(controller.is_open());
    app.click_label("DrvSelOutside").expect("outside dismiss");
    assert!(!controller.is_open());

    // 7. read_only 允许打开查看但不改变值；disabled 禁止打开。
    let ro_id = app
        .presentation()
        .expect("snap")
        .find_label("ReadOnlySel")
        .expect("ro")
        .id();
    app.focus_node(ro_id).expect("focus ro");
    app.keydown_node(ro_id, Key::ArrowDown).expect("open ro");
    let beta_id = app
        .presentation()
        .expect("snap")
        .find_label("Beta")
        .expect("beta")
        .id();
    app.click_node(beta_id).expect("click beta in readonly");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("ReadOnlySel")
            .expect("ro")
            .text_value(),
        Some("Alpha"),
        "read-only NativeSelect must not mutate value on option click"
    );

    let dis_id = app
        .presentation()
        .expect("snap")
        .find_label("DisabledSel")
        .expect("dis")
        .id();
    app.click_node(dis_id).expect("click disabled");
    assert_eq!(
        app.presentation()
            .expect("snap")
            .find_label("DisabledSel")
            .expect("dis")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(false)
    );

    // 8. 重复选项值在挂载期显式拒绝。
    let mut dup_app = Runtime::new();
    let dup_err = dup_app.mount(|| {
        let dup_ctx = NativeSelectContext::new("a");
        view! {
            <NativeSelect context={dup_ctx} aria_label={Read::Static(String::from("Dup"))}>
                <NativeSelectOption context={dup_ctx} value="a" label="A1" />
                <NativeSelectOption context={dup_ctx} value="a" label="A2" />
            </NativeSelect>
        }
    });
    assert!(
        dup_err.is_err(),
        "duplicate NativeSelectOption values must be rejected at mount time"
    );
}

#[test]
fn native_select_for_optgroup_disabled_arrow_up_reentry_sources_and_async_close() {
    #[derive(Clone)]
    struct OptRow {
        key: &'static str,
    }
    impl Row for OptRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<OptRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &OptRow) -> bool {
            true
        }
    }

    // 1. `<NativeSelectOptGroup disabled>` + `<For>` (static, dynamically inserted, and reactive),
    //    plus `ArrowUp` opening to last enabled option and listbox accessible name.
    let static_schema = SchemaBuilder::new().filter(AllFilter).build().unwrap();
    let static_store = RowStore::new(static_schema);
    let _ = static_store.insert(OptRow { key: "arch1" });
    let dyn_schema = SchemaBuilder::new().filter(AllFilter).build().unwrap();
    let dyn_store = RowStore::new(dyn_schema);
    let _ = dyn_store.insert(OptRow { key: "dyn1" });

    let for_ctrl = NativeSelectController::new();
    let set_probe = Rc::new(Cell::new(true));
    let mut for_app = Runtime::new();
    {
        let static_store = static_store.clone();
        let dyn_store = dyn_store.clone();
        let for_ctrl_mount = for_ctrl.clone();
        let set_probe = Rc::clone(&set_probe);
        for_app
            .mount(move || {
                let dyn_disabled = signal(false);
                let ctx = NativeSelectContext::builder("todo")
                    .aria_label("ForStatus")
                    .build();
                let static_rows = static_store.rows(AllFilter).expect("static rows");
                let dyn_rows = dyn_store.rows(AllFilter).expect("dyn rows");
                let store_ins = static_store.clone();
                let ctrl_arch1 = for_ctrl_mount.clone();
                let ctrl_arch2 = for_ctrl_mount.clone();
                let ctrl_dyn1 = for_ctrl_mount.clone();
                let p1 = Rc::clone(&set_probe);
                let p2 = Rc::clone(&set_probe);
                let p3 = Rc::clone(&set_probe);
                view! {
                    <view>
                        <NativeSelect context={ctx} controller={for_ctrl_mount}>
                            <NativeSelectOption context={ctx} value="todo" label="Todo" />
                            <NativeSelectOptGroup label="StaticDisabledFor" disabled={true}>
                                <For each={static_rows} key={|r: &OptRow| r.key}>
                                    {move |row: RowView<OptRow>| {
                                        let val = row.key();
                                        let lbl = if val == "arch1" { "ArchOne" } else { "ArchTwo" };
                                        view! { <NativeSelectOption context={ctx} value={val} label={lbl} /> }
                                    }}
                                </For>
                            </NativeSelectOptGroup>
                            <NativeSelectOptGroup label="ReactiveDisabledFor" disabled={dyn_disabled}>
                                <For each={dyn_rows} key={|r: &OptRow| r.key}>
                                    {move |row: RowView<OptRow>| {
                                        let val = row.key();
                                        view! { <NativeSelectOption context={ctx} value={val} label="DynOne" /> }
                                    }}
                                </For>
                            </NativeSelectOptGroup>
                            <NativeSelectOption context={ctx} value="done" label="Done" />
                        </NativeSelect>
                        <button aria:label="InsArch2" on:click={move |_| {
                            let _ = store_ins.insert(OptRow { key: "arch2" });
                        }}>"ins"</button>
                        <button aria:label="DisDyn" on:click={move |_| dyn_disabled.set(true)}>"dis"</button>
                        <button aria:label="EnDyn" on:click={move |_| dyn_disabled.set(false)}>"en"</button>
                        <button aria:label="TryArch1" on:click={move |_| p1.set(ctrl_arch1.set_value("arch1"))}>"1"</button>
                        <button aria:label="TryArch2" on:click={move |_| p2.set(ctrl_arch2.set_value("arch2"))}>"2"</button>
                        <button aria:label="TryDyn1" on:click={move |_| p3.set(ctrl_dyn1.set_value("dyn1"))}>"3"</button>
                    </view>
                }
            })
            .expect("mount For optgroup");
    }

    let snap = for_app.presentation().expect("snap");
    assert_eq!(
        snap.find_label("ForStatus options")
            .expect("listbox accessible name")
            .semantics()
            .role(),
        Some(Role::Listbox)
    );
    assert!(
        snap.find_label("ArchOne").expect("arch1").disabled(),
        "initial <For> option inside disabled NativeSelectOptGroup must inherit disabled"
    );
    assert!(!snap.find_label("DynOne").expect("dyn1").disabled());

    // Dynamically inserted <For> row after mount also inherits disabled.
    for_app.click_label("InsArch2").expect("insert arch2");
    assert!(
        for_app
            .presentation()
            .expect("snap")
            .find_label("ArchTwo")
            .expect("arch2")
            .disabled(),
        "dynamically inserted <For> option inside disabled OptGroup must inherit disabled"
    );
    for_app.click_label("TryArch1").expect("try arch1");
    assert!(!set_probe.get());
    for_app.click_label("TryArch2").expect("try arch2");
    assert!(!set_probe.get());

    // Reactive OptGroup disabled toggle propagates to <For> children.
    for_app.click_label("DisDyn").expect("disable dyn group");
    assert!(
        for_app
            .presentation()
            .expect("snap")
            .find_label("DynOne")
            .expect("dyn1")
            .disabled()
    );
    for_app.click_label("TryDyn1").expect("try disabled dyn1");
    assert!(!set_probe.get());
    for_app.click_label("EnDyn").expect("re-enable dyn group");
    assert!(
        !for_app
            .presentation()
            .expect("snap")
            .find_label("DynOne")
            .expect("dyn1")
            .disabled()
    );

    // ArrowUp on closed trigger when first option "todo" is selected must open and focus LAST enabled ("Done").
    let for_trigger = for_app
        .presentation()
        .expect("snap")
        .find_label("ForStatus")
        .expect("trigger")
        .id();
    for_app.focus_node(for_trigger).expect("focus trigger");
    for_app
        .keydown_node(for_trigger, Key::ArrowUp)
        .expect("ArrowUp open at last");
    assert!(for_ctrl.is_open());
    assert_eq!(
        focused_label(&for_app).as_deref(),
        Some("Done"),
        "ArrowUp on closed NativeSelect with non-last selection must focus last enabled option"
    );
    // ArrowUp skips back over DynOne -> disabled ArchTwo/ArchOne -> Todo.
    for_app.click_label("DisDyn").expect("disable dyn again");
    let done_id = for_app
        .presentation()
        .expect("snap")
        .find_label("Done")
        .expect("done")
        .id();
    for_app.focus_node(done_id).expect("focus done");
    for_app
        .keydown_node(done_id, Key::ArrowUp)
        .expect("skip disabled For optgroups");
    assert_eq!(focused_label(&for_app).as_deref(), Some("Todo"));

    // 2. Reentrant opposite-target `NativeSelectOpenChange` + honest `outside_press_with_source` /
    //    `focus_left_with_source` + controlled async-close preservation across unhandled trigger keys.
    let events: Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let reopen_on_close = Rc::new(Cell::new(false));
    let sync_close_to_sig = Rc::new(Cell::new(true));
    let ctrl = NativeSelectController::new();
    let mut ctrl_app = Runtime::new();
    {
        let events = Rc::clone(&events);
        let reopen_on_close = Rc::clone(&reopen_on_close);
        let sync_close_to_sig = Rc::clone(&sync_close_to_sig);
        let ctrl_mount = ctrl.clone();
        ctrl_app
            .mount(move || {
                let open_sig = signal(true);
                let c_cb = ctrl_mount.clone();
                let ev_cb = Rc::clone(&events);
                let reopen_cb = Rc::clone(&reopen_on_close);
                let sync_cb = Rc::clone(&sync_close_to_sig);
                let handler =
                    NativeSelectOpenChange::new(move |next_open: bool, details: ChangeDetails| {
                        ev_cb
                            .borrow_mut()
                            .push((next_open, details.reason(), details.source()));
                        if !next_open && reopen_cb.get() {
                            reopen_cb.set(false);
                            c_cb.open();
                            return;
                        }
                        if next_open || sync_cb.get() {
                            open_sig.set(next_open);
                        }
                    });
                let ctx = NativeSelectContext::builder("a")
                    .aria_label("CtrlSelect")
                    .open(NativeSelectOpen::Controlled(open_sig))
                    .on_open_change(handler)
                    .build();
                let c_close = ctrl_mount.clone();
                let c_out = ctrl_mount.clone();
                let c_focus = ctrl_mount.clone();
                view! {
                    <view>
                        <NativeSelect context={ctx} controller={ctrl_mount}>
                            <NativeSelectOption context={ctx} value="a" label="Alpha" />
                            <NativeSelectOption context={ctx} value="b" label="Beta" />
                        </NativeSelect>
                        <button aria:label="DrvClose" on:click={move |_| c_close.close()}>"c"</button>
                        <button aria:label="DrvOutPtr" on:click={move |_| {
                            c_out.outside_press_with_source(ChangeSource::Mouse);
                        }}>"p"</button>
                        <button aria:label="DrvFocusKbd" on:click={move |_| {
                            c_focus.focus_left_with_source(ChangeSource::Keyboard);
                        }}>"k"</button>
                        <button aria:label="DrvForceOpen" on:click={move |_| open_sig.set(true)}>"o"</button>
                        <button aria:label="DrvCommitAsyncClose" on:click={move |_| open_sig.set(false)}>"f"</button>
                    </view>
                }
            })
            .expect("mount controlled native select");
    }
    assert!(ctrl.is_open());

    // 2a. Opposite-target reentrant `ctrl.open()` inside `on_open_change(false)` must NOT be dropped
    //     by RefCell borrow conflict and must supersede outer close so popup stays open.
    reopen_on_close.set(true);
    ctrl_app
        .click_label("DrvClose")
        .expect("trigger reentrant close");
    let report = ctrl_app.settle_observations().expect("settle reentry");
    assert!(report.errors().is_empty());
    assert!(
        ctrl.is_open(),
        "reentrant ctrl.open() inside on_open_change(false) must supersede outer close"
    );
    {
        let log = events.borrow();
        assert_eq!(
            log.len(),
            2,
            "both outer false and reentrant true callbacks must fire (no RefCell drop): {log:?}"
        );
        assert!(!log[0].0);
        assert!(log[1].0);
    }

    // 2b. `outside_press_with_source` & `focus_left_with_source` deliver honest ChangeSource.
    events.borrow_mut().clear();
    ctrl_app.click_label("DrvOutPtr").expect("outside pointer");
    let report = ctrl_app.settle_observations().expect("settle out");
    assert!(report.errors().is_empty());
    assert!(!ctrl.is_open());
    assert_eq!(
        events.borrow().last().copied(),
        Some((false, ChangeReason::OutsidePress, ChangeSource::Mouse))
    );

    ctrl_app.click_label("DrvForceOpen").expect("reopen");
    let report = ctrl_app.settle_observations().expect("settle reopen");
    assert!(report.errors().is_empty());
    assert!(ctrl.is_open());
    events.borrow_mut().clear();
    ctrl_app.click_label("DrvFocusKbd").expect("focus left kbd");
    let report = ctrl_app.settle_observations().expect("settle focus");
    assert!(report.errors().is_empty());
    assert!(!ctrl.is_open());
    assert_eq!(
        events.borrow().last().copied(),
        Some((false, ChangeReason::FocusOut, ChangeSource::Keyboard))
    );

    // 2c. Controlled async OutsidePress close followed by unhandled trigger keys must preserve
    //     pending_close_reason (OutsidePress, where close_restores_focus == false) rather than
    //     wiping it via SyncOpen so delayed `open_sig.set(false)` would fall back to Imperative
    //     (close_restores_focus == true) and spuriously steal focus back to the trigger.
    ctrl_app.click_label("DrvForceOpen").expect("reopen async");
    let report = ctrl_app.settle_observations().expect("settle reopen async");
    assert!(report.errors().is_empty());
    assert!(ctrl.is_open());
    let snap = ctrl_app.presentation().expect("snap async");
    let trigger_id = snap.find_label("CtrlSelect").expect("trigger").id();
    let beta_id = snap.find_label("Beta").expect("beta").id();

    sync_close_to_sig.set(false);
    ctrl_app
        .click_label("DrvOutPtr")
        .expect("async OutsidePress");
    // Parent has not written open_sig=false yet -> popup stays open with pending OutsidePress close.
    assert!(ctrl.is_open());
    ctrl_app.focus_node(beta_id).expect("focus beta");
    assert_eq!(focused_label(&ctrl_app).as_deref(), Some("Beta"));
    // Send unhandled keys directly to trigger while awaiting async close.
    ctrl_app
        .keydown_node(trigger_id, Key::PageDown)
        .expect("unhandled PageDown on trigger");
    ctrl_app
        .keydown_node(trigger_id, Key::Character('z'))
        .expect("unhandled char on trigger");
    // Now parent asynchronously commits open_sig=false -> pending OutsidePress does NOT restore
    // focus to trigger (whereas clobbering pending_close_reason would fall back to Imperative and
    // spuriously focus "CtrlSelect").
    ctrl_app
        .click_label("DrvCommitAsyncClose")
        .expect("commit async close");
    let report = ctrl_app.settle_observations().expect("settle async close");
    assert!(report.errors().is_empty());
    assert!(!ctrl.is_open());
    assert_eq!(
        focused_label(&ctrl_app).as_deref(),
        Some("Beta"),
        "unhandled trigger keys during controlled async OutsidePress close must not clobber pending_close_reason into Imperative focus restore"
    );
}

#[derive(Clone, Copy)]
struct PasswordSigSlot(Signal<bool>);

impl PartialEq for PasswordSigSlot {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

#[component]
fn ShortLivedPasswordSignal(slot: Signal<Option<PasswordSigSlot>>) -> MountResult<MountPlan> {
    let local_pw = signal(false);
    view! {
        <button
            aria:label="CapturePwSig"
            on:click={move |_| slot.set(Some(PasswordSigSlot(local_pw)))}
        >"Capture"</button>
    }
}

#[component]
fn StalePasswordInputs(slot: Signal<Option<PasswordSigSlot>>) -> MountResult<MountPlan> {
    let stale_pw = slot.try_get_once().ok().flatten().expect("pw signal").0;
    let poisoned_pw: Memo<bool> = memo(|| panic!("simulated password read fault"));
    view! {
        <view>
            <ShadcnInput
                aria:label="StalePwInput"
                value="s3cret"
                password={Read::from(stale_pw)}
            />
            <UiInput
                aria:label="PoisonedPwInput"
                value="s3cret"
                password={poisoned_pw}
            />
            <ShadcnInput
                aria:label="PlainPwBaseline"
                value="s3cret"
                password={false}
            />
        </view>
    }
}

#[test]
fn input_password_fails_closed_on_disposed_or_poisoned_source() {
    let mut app = Runtime::new();
    app.mount(|| {
        let alive = signal(true);
        let slot: Signal<Option<PasswordSigSlot>> = signal(None);
        let mount_inputs = signal(false);
        view! {
            <view>
                <Show when={move || alive.get()}>
                    <ShortLivedPasswordSignal slot={slot} />
                </Show>
                <button
                    aria:label="DisposePwAndMount"
                    on:click={move |_| {
                        alive.set(false);
                        mount_inputs.set(true);
                    }}
                >"Go"</button>
                <Show when={move || mount_inputs.get()}>
                    <StalePasswordInputs slot={slot} />
                </Show>
            </view>
        }
    })
    .expect("mount");

    app.click_label("CapturePwSig").expect("capture pw signal");
    app.click_label("DisposePwAndMount")
        .expect("dispose signal and mount inputs");

    let snap = app.presentation().expect("snap");
    for name in ["StalePwInput", "PoisonedPwInput"] {
        let el = snap.find_label(name).expect(name);
        assert_eq!(
            el.attr("password").and_then(SnapshotAttr::as_bool),
            Some(true),
            "{name} must fail closed to password=true when dynamic source faults"
        );
        let id = el.id();
        app.focus_node(id).expect("focus");
        app.select_all_node(id).expect("select all");
        let (_, copied) = app
            .dispatch_clipboard_node(id, ClipboardAction::Copy, None)
            .expect("copy");
        assert_eq!(
            copied, None,
            "{name} must block Copy when dynamic password source faults"
        );
        let (_, cut) = app
            .dispatch_clipboard_node(id, ClipboardAction::Cut, None)
            .expect("cut");
        assert_eq!(
            cut, None,
            "{name} must block Cut when dynamic password source faults"
        );
        assert_eq!(
            app.presentation()
                .expect("snap after cut")
                .find_label(name)
                .expect(name)
                .text_value(),
            Some("s3cret")
        );
    }

    // Sanity check: explicit password=false baseline allows Copy of the same value.
    let plain_id = snap
        .find_label("PlainPwBaseline")
        .expect("plain baseline")
        .id();
    app.focus_node(plain_id).expect("focus plain");
    app.select_all_node(plain_id).expect("select plain");
    let (_, plain_copied) = app
        .dispatch_clipboard_node(plain_id, ClipboardAction::Copy, None)
        .expect("copy plain");
    assert_eq!(plain_copied.as_deref(), Some("s3cret"));
}
