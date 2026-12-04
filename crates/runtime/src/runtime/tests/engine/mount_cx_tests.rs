use crate::FakeClock;
use crate::runtime::*;

/// 两个入口各自的既有覆盖：本模块的
/// `mount_cx_requires_a_mount_phase_with_a_live_owner` 只经过
/// `Runtime::mount_cx`，`tests/creation_guard.rs` 的
/// `mount_cx_in_a_binding_factory_creates_and_releases_branch_resources`
/// 只经过自由函数 `mount_cx`。下面的测试同时调用两者，任一入口把
/// `Phase::Binding` 移出合法集合都会失败。
#[test]
fn binding_is_a_mount_phase_for_both_entry_points() {
    let app = Runtime::with_clock(FakeClock::new());
    {
        let mut state = app.state.borrow_mut();
        state.current_owner = Some(0);
        state.phase = Phase::Binding;
        state.disposing = 0;
    }
    let state = app.state.clone();
    let (runtime_cx, free_cx) =
        crate::context::install(&state, || (app.mount_cx(), crate::owner::mount_cx()));
    let runtime_owner = runtime_cx
        .expect("Runtime::mount_cx accepts Binding with a live owner")
        .owner();
    let free_owner = free_cx
        .expect("the free mount_cx accepts Binding with a live owner")
        .owner();
    assert_eq!(runtime_owner.slot(), 0);
    assert_eq!(free_owner.slot(), 0);
    assert_eq!(
        runtime_owner, free_owner,
        "both entry points resolve the same current owner"
    );
}

#[test]
fn mount_cx_requires_a_mount_phase_with_a_live_owner() {
    let app = Runtime::with_clock(FakeClock::new());
    assert_eq!(
        app.mount_cx().err(),
        Some(CreationError::NoOwner { phase: Phase::Idle }),
        "idle outside a mount scope has no current owner"
    );

    {
        let mut state = app.state.borrow_mut();
        state.current_owner = Some(0);
        state.phase = Phase::Memo;
    }
    assert_eq!(
        app.mount_cx().err(),
        Some(CreationError::ForbiddenPhase { phase: Phase::Memo }),
        "an owner in scope does not make the Memo phase a mount phase"
    );

    {
        let mut state = app.state.borrow_mut();
        state.phase = Phase::Setup;
    }
    let cx = app
        .mount_cx()
        .expect("Setup with a live owner yields a mount context");
    assert_eq!(cx.owner().slot(), 0);

    {
        let mut state = app.state.borrow_mut();
        state.phase = Phase::Binding;
        state.disposing = 0;
    }
    let cx = app
        .mount_cx()
        .expect("Binding with a live owner yields a mount context");
    assert_eq!(
        cx.owner().slot(),
        0,
        "a structure refresh belongs to the current owner, not a fresh slot"
    );

    {
        let mut state = app.state.borrow_mut();
        state.phase = Phase::Binding;
        state.disposing = 1;
    }
    assert_eq!(
        app.mount_cx().err(),
        Some(CreationError::Cleanup),
        "cleanup rejects the mount context even in a mount phase"
    );
}
