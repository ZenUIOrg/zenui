//! `Form`、`FilePicker` 与 `DropZone` 的公共入口矩阵。
//!
//! 这些用例只经 facade 的 `zenui::ui` 挂载组件，用运行时公开的输入、任务
//! 与窗口拖放原语驱动状态，再读取同一份已提交快照。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::ui::{
    DropZone, DropZoneController, DropZoneOptions, FilePicker, FilePickerController,
    FilePickerOptions, FilePickerResult, Form, FormController, FormOptions, TextField,
    TextFieldOptions, TextFieldValue,
};

fn input_nodes(runtime: &Runtime) -> Vec<NodeId> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| element.tag() == "text-input")
        .map(|element| element.id())
        .collect()
}

type DropLog = Rc<RefCell<Vec<(Vec<PathBuf>, Vec<PathBuf>)>>>;

fn has_text(runtime: &Runtime, needle: &str) -> bool {
    runtime.texts().iter().any(|text| text.contains(needle))
}

#[test]
fn form_rejects_an_empty_required_field_then_accepts_a_filled_submit() {
    let submitted: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let rejected: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let submit_log = Rc::clone(&submitted);
    let reject_log = Rc::clone(&rejected);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = FormController::new(
                FormOptions::new()
                    .summary("Fix the highlighted fields")
                    .on_submit(move |fields: &[String]| {
                        submit_log.borrow_mut().push(fields.to_vec());
                    })
                    .on_reject(move |fields: &[String]| {
                        reject_log.borrow_mut().push(fields.to_vec());
                    }),
            )?;
            let email = controller.field("email");
            let email_value = signal(String::new());
            view! {
                <Form label="Account" controller={controller}>
                    <TextField
                        label="Email"
                        value={TextFieldValue::Controlled(email_value)}
                        on_input={move |next: String| email_value.set(next)}
                        options={TextFieldOptions::new()
                            .required(true)
                            .error("Enter an email address")
                            .form_field(email)}
                    />
                </Form>
            }
        })
        .expect("mount the form");
    runtime.click_label("Submit").expect("click submit");
    assert!(submitted.borrow().is_empty());
    assert_eq!(rejected.borrow().as_slice(), [vec![String::from("email")]]);
    assert!(has_text(&runtime, "Enter an email address"));
    assert!(has_text(&runtime, "Fix the highlighted fields: Email"));
    let input = input_nodes(&runtime)[0];
    runtime
        .type_text_node(input, "ada@example.com")
        .expect("fill the email");
    runtime.click_label("Submit").expect("submit again");
    assert_eq!(submitted.borrow().as_slice(), [vec![String::from("email")]]);
}

#[test]
fn file_picker_passes_options_to_the_injected_host_and_reports_picked_paths() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let results: Rc<RefCell<Vec<FilePickerResult>>> = Rc::new(RefCell::new(Vec::new()));
    let result_log = Rc::clone(&results);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let scope = runtime.task_scope();
    runtime
        .mount(move || {
            let controller = FilePickerController::new(
                FilePickerOptions::open_files()
                    .titled("Choose files")
                    .filter("Text files", ["txt", "md"])
                    .request_with(move |dialog| {
                        seen.borrow_mut().push(dialog.clone());
                        let outcome = FileDialogOutcome::Picked(vec![
                            PathBuf::from("a.txt"),
                            PathBuf::from("b.md"),
                        ]);
                        scope
                            .spawn(move |_| outcome.clone())
                            .map_err(zenui::ui::FilePickerError::Task)
                    })
                    .on_result(move |result: &FilePickerResult| {
                        result_log.borrow_mut().push(result.clone());
                    }),
            )?;
            view! { <FilePicker label="Pick files" controller={controller} /> }
        })
        .expect("mount the picker");
    runtime.click_label("Pick files").expect("open the picker");
    assert!(has_text(&runtime, "Opening the file dialog."));
    runtime.settle_tasks().expect("deliver the outcome");
    assert_eq!(
        results.borrow().as_slice(),
        [FilePickerResult::Picked(vec![
            PathBuf::from("a.txt"),
            PathBuf::from("b.md"),
        ])]
    );
    assert!(has_text(&runtime, "Selected 2 files"));
}

#[test]
fn a_bound_drop_zone_receives_ordered_ole_paths() {
    let reports: DropLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let report_log = Rc::clone(&reports);
    runtime
        .declare_windows(move |catalog| {
            let report_log = Rc::clone(&report_log);
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let drop_log = Rc::clone(&report_log);
                let zone = DropZoneController::new(
                    DropZoneOptions::new().accept_extensions(["txt"]).on_drop(
                        move |report: &zenui::ui::DropZoneReport| {
                            drop_log
                                .borrow_mut()
                                .push((report.accepted().to_vec(), report.rejected().to_vec()));
                        },
                    ),
                )?;
                zone.bind(window)
                    .map_err(|_| zenui::MountError::Component("DropZone"))?;
                view! {
                    <DropZone
                        label="Drop notes"
                        description="Text files only."
                        controller={zone}
                    />
                }
            })?;
            Ok(())
        })
        .expect("declare the drop zone window");
    let window = runtime.show("main").expect("show the window");
    runtime
        .drop_files(
            window,
            vec![
                PathBuf::from("a.txt"),
                PathBuf::from("b.png"),
                PathBuf::from("c.txt"),
            ],
        )
        .expect("deliver the drop");
    assert_eq!(
        reports.borrow().as_slice(),
        [(
            vec![PathBuf::from("a.txt"), PathBuf::from("c.txt")],
            vec![PathBuf::from("b.png")]
        )]
    );
    assert!(has_text(&runtime, "Accepted 2 files; rejected 1 file."));
}
