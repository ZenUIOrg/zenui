//! 窗口批量取消任务的调度修订号：取消发生后才需要重排唤醒。

#![allow(unused_braces)]

use std::time::Duration;

use crate::prelude::*;
use crate::runtime::*;

#[test]
fn cancelling_a_window_task_batch_advances_the_schedule_revision_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <view /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    let task = app
        .spawn_task_after(main.task_scope(), Duration::from_secs(30), |_| {})
        .expect("schedule a window task");

    let before = app.schedule_revision();
    {
        let mut state = app.state.borrow_mut();
        state.cancel_window_tasks(main.key, main.activation);
    }
    assert!(
        app.schedule_revision() > before,
        "cancelling a scheduled window task changes the deadline plan"
    );
    assert_eq!(app.task_status(task), Some(TaskStatus::Cancelled));

    let after = app.schedule_revision();
    {
        let mut state = app.state.borrow_mut();
        state.cancel_window_tasks(main.key, main.activation);
    }
    assert_eq!(
        app.schedule_revision(),
        after,
        "an empty cancellation does not fabricate a schedule change"
    );
}
