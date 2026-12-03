//! 文件选择器的内部契约：对话框矩阵、取消/错误与状态门禁。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use zenui_macro::view;
use zenui_runtime::{
    FileDialogError, FileDialogKind, FileDialogOptions, FileDialogOutcome, Runtime, Task,
    TaskScope, WindowError,
};

use super::*;

type Seen = Rc<RefCell<Vec<FileDialogOptions>>>;
type Results = Rc<RefCell<Vec<FilePickerResult>>>;

struct Mounted {
    runtime: Runtime,
    controller: FilePickerController,
}

fn mount(options: FilePickerOptions) -> Mounted {
    let results: Results = Rc::new(RefCell::new(Vec::new()));
    let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let result_log = Rc::clone(&results);
    let options = options
        .on_result(move |result: &FilePickerResult| result_log.borrow_mut().push(result.clone()));
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = FilePickerController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            view! {
                root = ::zenui_runtime;
                <FilePicker label="Pick files" controller={controller} />
            }
        })
        .expect("mount the file picker");
    let controller = slot.borrow_mut().take().expect("controller");
    Mounted {
        runtime,
        controller,
    }
}

/// 用 worker 任务返回固定结果的 presenter；任务在 `settle_tasks` 时交付。
fn outcome_presenter(
    scope: TaskScope,
    seen: Seen,
    calls: Rc<RefCell<u32>>,
    outcome: Rc<RefCell<FileDialogOutcome>>,
) -> impl Fn(FileDialogOptions) -> Result<Task<FileDialogOutcome>, FilePickerError> + 'static {
    move |dialog| {
        seen.borrow_mut().push(dialog);
        *calls.borrow_mut() += 1;
        let outcome = outcome.borrow().clone();
        scope
            .spawn(move |_| outcome.clone())
            .map_err(FilePickerError::Task)
    }
}

fn assert_message(runtime: &Runtime, needle: &str) {
    assert!(
        runtime.texts().iter().any(|text| text.contains(needle)),
        "missing status text containing {needle:?}: {:?}",
        runtime.texts()
    );
}

#[test]
fn each_dialog_kind_reaches_the_presenter_with_only_its_effective_fields() {
    let expected = [
        (FileDialogKind::OpenFile, false, "", ""),
        (FileDialogKind::OpenFiles, true, "", ""),
        (FileDialogKind::SaveFile, false, "notes", "md"),
        (FileDialogKind::PickFolder, false, "", ""),
    ];
    let constructors: [(fn() -> FilePickerOptions, FileDialogKind); 4] = [
        (FilePickerOptions::open_file, FileDialogKind::OpenFile),
        (FilePickerOptions::open_files, FileDialogKind::OpenFiles),
        (FilePickerOptions::save_file, FileDialogKind::SaveFile),
        (FilePickerOptions::pick_folder, FileDialogKind::PickFolder),
    ];
    for (index, (constructor, kind)) in constructors.into_iter().enumerate() {
        let seen: Seen = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(0));
        let outcome = Rc::new(RefCell::new(FileDialogOutcome::Picked(vec![
            PathBuf::from("a.txt"),
        ])));
        let mut runtime = Runtime::new();
        let scope = runtime.task_scope();
        let options = constructor()
            .titled("Choose")
            .filter("Text", [".txt", "md"])
            .suggested_name("notes")
            .default_extension(".md")
            .request_with(outcome_presenter(
                scope,
                Rc::clone(&seen),
                Rc::clone(&calls),
                outcome,
            ));
        runtime
            .mount(move || {
                let controller = FilePickerController::new(options)?;
                view! {
                    root = ::zenui_runtime;
                    <FilePicker label="Pick files" controller={controller} />
                }
            })
            .expect("mount");
        runtime
            .click_label("Pick files")
            .expect("request the dialog");
        assert_eq!(*calls.borrow(), 1, "the presenter runs once");
        let dialog = seen.borrow().last().expect("dialog options").clone();
        assert_eq!(dialog.kind(), kind, "case {index}");
        assert_eq!(dialog.title(), "Choose");
        assert_eq!(dialog.allows_multiple(), expected[index].1);
        assert_eq!(
            dialog.suggested_name(),
            expected[index].2,
            "save-only fields stay empty for other kinds"
        );
        assert_eq!(dialog.default_extension(), expected[index].3);
        if kind == FileDialogKind::PickFolder {
            assert!(dialog.filters().is_empty(), "folders ignore filters");
        } else {
            assert_eq!(dialog.filters().len(), 1);
            assert_eq!(dialog.filters()[0].name(), "Text");
            assert_eq!(dialog.filters()[0].extensions(), ["txt", "md"]);
        }
    }
}

#[test]
fn picked_paths_keep_order_and_drive_the_status_region() {
    let mounted = mount(FilePickerOptions::open_files());
    let outcome = Rc::new(RefCell::new(FileDialogOutcome::Picked(vec![
        PathBuf::from("C:/data/一.txt"),
        PathBuf::from("C:/data/b.txt"),
        PathBuf::from("C:/data/b.txt"),
    ])));
    // 重新挂载并注入结果 presenter：上面 mount 没有 presenter，因此这里
    // 用独立实例，避免把默认 presenter 的状态混进断言。
    drop(mounted.runtime);
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let results: Results = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::new(RefCell::new(0));
    let mut runtime = Runtime::new();
    let scope = runtime.task_scope();
    let result_log = Rc::clone(&results);
    let options = FilePickerOptions::open_files()
        .request_with(outcome_presenter(
            scope,
            Rc::clone(&seen),
            Rc::clone(&calls),
            outcome,
        ))
        .on_result(move |result: &FilePickerResult| result_log.borrow_mut().push(result.clone()));
    let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    runtime
        .mount(move || {
            let controller = FilePickerController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            view! {
                root = ::zenui_runtime;
                <FilePicker label="Pick files" controller={controller} />
            }
        })
        .expect("mount");
    runtime
        .click_label("Pick files")
        .expect("request the dialog");
    assert!(matches!(
        slot.borrow().as_ref().expect("controller").status(),
        FilePickerStatus::Opening
    ));
    assert_message(&runtime, "Opening the file dialog.");
    runtime.settle_tasks().expect("deliver the dialog outcome");
    let status = slot.borrow().as_ref().expect("controller").status();
    match &status {
        FilePickerStatus::Settled(FilePickerResult::Picked(paths)) => assert_eq!(
            paths,
            &[
                PathBuf::from("C:/data/一.txt"),
                PathBuf::from("C:/data/b.txt"),
                PathBuf::from("C:/data/b.txt")
            ],
            "paths keep source order and duplicates"
        ),
        other => panic!("unexpected status: {other:?}"),
    }
    assert_eq!(
        results.borrow().as_slice(),
        [FilePickerResult::Picked(vec![
            PathBuf::from("C:/data/一.txt"),
            PathBuf::from("C:/data/b.txt"),
            PathBuf::from("C:/data/b.txt"),
        ])]
    );
    assert_message(&runtime, "Selected 3 files");
}

#[test]
fn cancel_and_dialog_failure_are_distinct_terminal_results() {
    for (outcome, needle) in [
        (FileDialogOutcome::Cancelled, "Selection cancelled."),
        (
            FileDialogOutcome::Failed(FileDialogError::DialogFailed(String::from("boom"))),
            "boom",
        ),
    ] {
        let seen: Seen = Rc::new(RefCell::new(Vec::new()));
        let results: Results = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(0));
        let mut runtime = Runtime::new();
        let scope = runtime.task_scope();
        let result_log = Rc::clone(&results);
        let options = FilePickerOptions::open_file()
            .request_with(outcome_presenter(
                scope,
                Rc::clone(&seen),
                Rc::clone(&calls),
                Rc::new(RefCell::new(outcome)),
            ))
            .on_result(move |result: &FilePickerResult| {
                result_log.borrow_mut().push(result.clone())
            });
        let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
        let capture = Rc::clone(&slot);
        runtime
            .mount(move || {
                let controller = FilePickerController::new(options)?;
                *capture.borrow_mut() = Some(controller.clone());
                view! {
                    root = ::zenui_runtime;
                    <FilePicker label="Pick files" controller={controller} />
                }
            })
            .expect("mount");
        runtime
            .click_label("Pick files")
            .expect("request the dialog");
        runtime.settle_tasks().expect("deliver the dialog outcome");
        assert_message(&runtime, needle);
        assert_eq!(results.borrow().len(), 1, "one terminal callback");
        assert!(
            !format!("{:?}", slot.borrow().as_ref().expect("controller").status())
                .contains("Opening"),
            "the terminal state replaces Opening"
        );
    }
}

#[test]
fn a_rejected_request_settles_as_a_failed_result() {
    let results: Results = Rc::new(RefCell::new(Vec::new()));
    let result_log = Rc::clone(&results);
    let options = FilePickerOptions::open_file()
        .request_with(|_dialog| Err(FilePickerError::Request(WindowError::Hidden)))
        .on_result(move |result: &FilePickerResult| result_log.borrow_mut().push(result.clone()));
    let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = FilePickerController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            view! {
                root = ::zenui_runtime;
                <FilePicker label="Pick files" controller={controller} />
            }
        })
        .expect("mount");
    runtime
        .click_label("Pick files")
        .expect("request the dialog");
    assert_message(&runtime, "the file dialog request was rejected");
    assert!(matches!(
        results.borrow().as_slice(),
        [FilePickerResult::Failed(FilePickerError::Request(
            WindowError::Hidden
        ))]
    ));
}

#[test]
fn the_default_presenter_reports_an_unsupported_host() {
    let mut mounted = mount(FilePickerOptions::open_files());
    mounted
        .runtime
        .click_label("Pick files")
        .expect("activate the picker");
    assert!(matches!(
        mounted.controller.status(),
        FilePickerStatus::Settled(FilePickerResult::Failed(FilePickerError::UnsupportedHost))
    ));
    assert_message(&mounted.runtime, "no file dialog presenter");
}

#[test]
fn opening_blocks_a_second_request_until_the_result_is_delivered() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let results: Results = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::new(RefCell::new(0));
    let mut runtime = Runtime::new();
    let scope = runtime.task_scope();
    let result_log = Rc::clone(&results);
    let options = FilePickerOptions::open_file()
        .request_with(outcome_presenter(
            scope,
            Rc::clone(&seen),
            Rc::clone(&calls),
            Rc::new(RefCell::new(FileDialogOutcome::Picked(vec![
                PathBuf::from("a.txt"),
            ]))),
        ))
        .on_result(move |result: &FilePickerResult| result_log.borrow_mut().push(result.clone()));
    let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    runtime
        .mount(move || {
            let controller = FilePickerController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            view! {
                root = ::zenui_runtime;
                <FilePicker label="Pick files" controller={controller} />
            }
        })
        .expect("mount");
    runtime
        .click_label("Pick files")
        .expect("request the dialog");
    let _ = runtime.click_label("Pick files");
    assert_eq!(
        *calls.borrow(),
        1,
        "the disabled trigger cannot start a second request"
    );
    runtime.settle_tasks().expect("deliver the dialog outcome");
    let _ = runtime.click_label("Pick files");
    assert_eq!(*calls.borrow(), 2, "a settled picker can request again");
    runtime.settle_tasks().expect("deliver the second outcome");
    assert_eq!(results.borrow().len(), 2);
}

#[test]
fn a_disabled_picker_never_requests_the_host() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::new(RefCell::new(0));
    let mut runtime = Runtime::new();
    let scope = runtime.task_scope();
    let options = FilePickerOptions::open_file()
        .disabled(true)
        .request_with(outcome_presenter(
            scope,
            Rc::clone(&seen),
            Rc::clone(&calls),
            Rc::new(RefCell::new(FileDialogOutcome::Cancelled)),
        ));
    let slot: Rc<RefCell<Option<FilePickerController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    runtime
        .mount(move || {
            let controller = FilePickerController::new(options)?;
            *capture.borrow_mut() = Some(controller.clone());
            view! {
                root = ::zenui_runtime;
                <FilePicker label="Pick files" controller={controller} />
            }
        })
        .expect("mount");
    let _ = runtime.click_label("Pick files");
    assert_eq!(*calls.borrow(), 0);
    assert_eq!(
        slot.borrow().as_ref().expect("controller").status(),
        FilePickerStatus::Idle
    );
}
