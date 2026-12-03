//! 表单组合的内部契约：登记、提交、拒绝、重置、取消与 Enter 策略。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_macro::view;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature types"
)]
use zenui_runtime::{Intent, Key, Modifiers, MountPlan, MountResult, Runtime, Signal, signal};

use super::*;
use crate::{
    TextField, TextFieldOptions, TextFieldValue, Textarea, TextareaOptions, TextareaValue,
};

type Submissions = Rc<RefCell<Vec<Vec<String>>>>;
type Rejections = Rc<RefCell<Vec<Vec<String>>>>;
type Counters = Rc<RefCell<Vec<&'static str>>>;

struct Log {
    submitted: Submissions,
    rejected: Rejections,
    events: Counters,
}

fn log() -> Log {
    Log {
        submitted: Rc::new(RefCell::new(Vec::new())),
        rejected: Rc::new(RefCell::new(Vec::new())),
        events: Rc::new(RefCell::new(Vec::new())),
    }
}

#[component(root = ::zenui_runtime)]
fn AccountForm(
    controller: FormController,
    email: Signal<String>,
    name: Signal<String>,
    notes: Signal<String>,
    note_inputs: Rc<RefCell<Vec<String>>>,
) -> MountResult<MountPlan> {
    let email_field = controller.field("email");
    let name_field = controller.field("name");
    let notes_field = controller.field("notes");
    view! {
        root = ::zenui_runtime;
        <Form label="Account" controller={controller}>
            <TextField
                label="Email"
                value={TextFieldValue::Controlled(email)}
                on_input={move |next: String| email.set(next)}
                options={TextFieldOptions::new()
                    .required(true)
                    .error("Enter an email address")
                    .form_field(email_field)}
            />
            <TextField
                label="Display name"
                value={TextFieldValue::Controlled(name)}
                on_input={move |next: String| name.set(next)}
                options={TextFieldOptions::new()
                    .required(true)
                    .error("Enter a name")
                    .form_field(name_field)}
            />
            <Textarea
                label="Notes"
                value={TextareaValue::Controlled(notes)}
                on_input={move |next: String| {
                    note_inputs.borrow_mut().push(next.clone());
                    notes.set(next);
                }}
                options={TextareaOptions::new().rows(2).form_field(notes_field)}
            />
        </Form>
    }
}

struct Mounted {
    runtime: Runtime,
    log: Log,
    note_inputs: Rc<RefCell<Vec<String>>>,
}

fn mount(options: FormOptions) -> Mounted {
    let log = log();
    let submitted = Rc::clone(&log.submitted);
    let rejected = Rc::clone(&log.rejected);
    let cancels = Rc::clone(&log.events);
    let resets = Rc::clone(&log.events);
    let options = options
        .on_submit(move |fields: &[String]| submitted.borrow_mut().push(fields.to_vec()))
        .on_reject(move |fields: &[String]| rejected.borrow_mut().push(fields.to_vec()))
        .on_cancel(move || cancels.borrow_mut().push("cancel"))
        .on_reset(move || resets.borrow_mut().push("reset"));
    let note_inputs: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::clone(&note_inputs);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = FormController::new(options)?;
            let email = signal(String::new());
            let name = signal(String::new());
            let notes = signal(String::new());
            view! {
                root = ::zenui_runtime;
                <AccountForm
                    controller={controller}
                    email={email}
                    name={name}
                    notes={notes}
                    note_inputs={inputs}
                />
            }
        })
        .expect("mount the account form");
    Mounted {
        runtime,
        log,
        note_inputs,
    }
}

fn texts(runtime: &Runtime) -> Vec<String> {
    runtime.texts()
}

fn has_text(runtime: &Runtime, needle: &str) -> bool {
    texts(runtime).iter().any(|text| text.contains(needle))
}

fn input_nodes(runtime: &Runtime) -> Vec<zenui_presentation::NodeId> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "text-input")
        .map(|element| element.id())
        .collect()
}

fn text_input(runtime: &Runtime, index: usize) -> zenui_presentation::NodeId {
    let inputs = input_nodes(runtime);
    *inputs
        .get(index)
        .unwrap_or_else(|| panic!("text input {index}"))
}

fn type_into(runtime: &mut Runtime, index: usize, text: &str) {
    let node = text_input(runtime, index);
    runtime
        .type_text_node(node, text)
        .expect("type into the field");
}

fn enter(runtime: &mut Runtime, index: usize) {
    let node = text_input(runtime, index);
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Enter, Modifiers::default()))
        .expect("enter turn");
}

#[test]
fn a_rejected_submit_marks_invalid_fields_and_shows_the_summary() {
    let mut mounted = mount(FormOptions::new());
    mounted
        .runtime
        .click_label("Submit")
        .expect("click the submit button");
    assert!(
        mounted.log.submitted.borrow().is_empty(),
        "a rejected form does not call the submit callback"
    );
    assert_eq!(
        mounted.log.rejected.borrow().as_slice(),
        [vec![String::from("email"), String::from("name")]],
        "invalid fields are reported in registration order"
    );
    assert!(has_text(&mounted.runtime, "Enter an email address"));
    assert!(has_text(&mounted.runtime, "Enter a name"));
    assert!(has_text(
        &mounted.runtime,
        "Fix the highlighted fields: Email, Display name"
    ));
    let snapshot = mounted.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(text_input(&mounted.runtime, 0)),
        "the first invalid field receives focus"
    );
}

#[test]
fn filling_required_fields_submits_enabled_fields_in_registration_order() {
    let mut mounted = mount(FormOptions::new());
    type_into(&mut mounted.runtime, 0, "ada@example.com");
    type_into(&mut mounted.runtime, 1, "Ada");
    mounted
        .runtime
        .click_label("Submit")
        .expect("click the submit button");
    assert_eq!(
        mounted.log.submitted.borrow().as_slice(),
        [vec![
            String::from("email"),
            String::from("name"),
            String::from("notes"),
        ]],
        "enabled fields submit in registration order"
    );
    assert!(mounted.log.rejected.borrow().is_empty());
    assert!(
        !has_text(&mounted.runtime, "Fix the highlighted fields"),
        "a successful submit clears the summary"
    );
}

#[test]
fn reset_clears_attempt_state_and_the_summary() {
    let mut mounted = mount(FormOptions::new());
    mounted
        .runtime
        .click_label("Submit")
        .expect("reject the first submit");
    assert!(has_text(&mounted.runtime, "Fix the highlighted fields"));
    mounted.runtime.click_label("Reset").expect("click reset");
    assert!(!has_text(&mounted.runtime, "Enter an email address"));
    assert!(!has_text(&mounted.runtime, "Fix the highlighted fields"));
    assert_eq!(mounted.log.events.borrow().as_slice(), ["reset"]);
}

#[test]
fn cancel_clears_the_summary_without_touching_values() {
    let mut mounted = mount(FormOptions::new());
    type_into(&mut mounted.runtime, 0, "ada@example.com");
    mounted
        .runtime
        .click_label("Submit")
        .expect("reject the incomplete form");
    mounted.runtime.click_label("Cancel").expect("click cancel");
    assert!(!has_text(&mounted.runtime, "Fix the highlighted fields"));
    assert_eq!(mounted.log.events.borrow().as_slice(), ["cancel"]);
    assert!(mounted.log.submitted.borrow().is_empty());
}

#[test]
fn enter_submits_from_single_line_fields_and_never_from_multiline_fields() {
    let mut mounted = mount(FormOptions::new());
    enter(&mut mounted.runtime, 0);
    assert_eq!(
        mounted.log.rejected.borrow().len(),
        1,
        "Enter in a single-line field submits the form"
    );
    enter(&mut mounted.runtime, 2);
    assert_eq!(
        mounted.log.rejected.borrow().len(),
        1,
        "Enter in a multiline field inserts a newline and does not submit"
    );
    assert!(
        mounted
            .note_inputs
            .borrow()
            .last()
            .is_some_and(|text| text.ends_with('\n')),
        "the multiline editor received the newline as an edit"
    );
}

#[test]
fn loading_gates_submit_but_not_the_fields() {
    let mut mounted = mount(FormOptions::new().loading(true));
    mounted
        .runtime
        .click_label("Submit")
        .expect("the submit button is disabled while loading");
    enter(&mut mounted.runtime, 0);
    assert!(
        mounted.log.rejected.borrow().is_empty(),
        "loading blocks both pointer and Enter submission"
    );
}

#[test]
fn a_disabled_form_inherits_disabled_semantics_to_actions() {
    let mut mounted = mount(FormOptions::new().disabled(true));
    let _ = mounted.runtime.click_label("Submit");
    enter(&mut mounted.runtime, 0);
    assert!(mounted.log.rejected.borrow().is_empty());
    let snapshot = mounted.runtime.presentation().expect("snapshot");
    let form = snapshot
        .elements()
        .find(|element| element.tag() == "form")
        .expect("form element");
    assert_eq!(
        form.attr("disabled").and_then(|attr| attr.as_bool()),
        Some(true)
    );
}

#[test]
fn duplicate_field_keys_are_rejected_at_mount() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(|| {
        let controller = FormController::new(FormOptions::new())?;
        let first = controller.field("email");
        let second = first.clone();
        view! {
            root = ::zenui_runtime;
            <Form label="Account" controller={controller}>
                <TextField
                    label="Email"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new().form_field(first)}
                />
                <TextField
                    label="Duplicate"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new().form_field(second)}
                />
            </Form>
        }
    });
    assert!(
        matches!(result, Err(zenui_runtime::MountError::Component("Form"))),
        "a duplicate key must not overwrite the first field: {result:?}"
    );
}
