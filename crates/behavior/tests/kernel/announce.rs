//! 共享实时区域播报器（`Announcer`）测试。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::announce::{
    AnnouncePriority, AnnouncementEvent, Announcer, DEFAULT_ANNOUNCE_DELAY,
    RecordingAnnouncementSink,
};
use zenui_behavior::kernel::FakeClock;
use zenui_macro::view;
use zenui_runtime::{Runtime, mount_cx};
use zenui_style::vocabulary::Role;

#[test]
fn same_priority_replaces_pending_without_queuing_while_other_priority_stays_independent() {
    let clock = FakeClock::new();
    let sink = RecordingAnnouncementSink::new();
    let announcer = Announcer::new(clock.clone());
    announcer.set_sink(sink.clone());

    // 空文本无操作，也不建立区域。
    assert!(!announcer.announce_polite(""));
    assert!(!announcer.is_prepared(AnnouncePriority::Polite));
    assert!(sink.take_events().is_empty());

    // 首次 polite 播报：建区 + 清空 + 安排 100ms 延迟。
    assert!(announcer.announce_polite("First"));
    assert_eq!(announcer.text(AnnouncePriority::Polite), "");
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));
    assert_eq!(
        sink.take_events(),
        vec![
            AnnouncementEvent::Prepare {
                priority: AnnouncePriority::Polite,
                role: Role::Status,
                atomic: true,
            },
            AnnouncementEvent::Clear(AnnouncePriority::Polite),
        ]
    );

    // 60ms 后同优先级新文本顶掉未写入的 "First"，并刷新 100ms 计时；同时安排 assertive。
    clock.advance(Duration::from_millis(60));
    assert!(announcer.announce_polite("Second"));
    assert!(announcer.announce_assertive("Urgent"));
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));

    // 再推进 50ms（距 "First" 已 110ms，但距 "Second" 只有 50ms）：什么都不写入。
    clock.advance(Duration::from_millis(50));
    assert!(announcer.poll().is_empty());
    assert_eq!(announcer.text(AnnouncePriority::Polite), "");
    assert_eq!(announcer.text(AnnouncePriority::Assertive), "");

    // 再推进 50ms："Second" 与 "Urgent" 按安排顺序一次写入，"First" 永远不会出现。
    clock.advance(Duration::from_millis(50));
    let delivered = announcer.poll();
    assert_eq!(
        delivered,
        vec![
            (AnnouncePriority::Polite, "Second".to_owned()),
            (AnnouncePriority::Assertive, "Urgent".to_owned()),
        ]
    );
    assert_eq!(announcer.text(AnnouncePriority::Polite), "Second");
    assert_eq!(announcer.text(AnnouncePriority::Assertive), "Urgent");
    assert_eq!(announcer.next_timeout(), None);

    let events = sink.take_events();
    assert!(events.contains(&AnnouncementEvent::Write {
        priority: AnnouncePriority::Polite,
        text: "Second".to_owned(),
    }));
    assert!(events.contains(&AnnouncementEvent::Write {
        priority: AnnouncePriority::Assertive,
        text: "Urgent".to_owned(),
    }));
    assert!(
        !events.iter().any(|e| matches!(
            e,
            AnnouncementEvent::Write { text, .. } if text == "First"
        )),
        "older same-priority text must be replaced, never queued"
    );
}

#[test]
fn identical_consecutive_text_is_cleared_and_written_twice() {
    let clock = FakeClock::new();
    let sink = RecordingAnnouncementSink::new();
    let announcer = Announcer::new(clock.clone());
    announcer.set_sink(sink.clone());

    // 提前建区应幂等地建立 polite 与 assertive 一对区域。
    announcer.prepare();
    announcer.prepare();
    assert!(announcer.is_prepared(AnnouncePriority::Polite));
    assert!(announcer.is_prepared(AnnouncePriority::Assertive));
    assert_eq!(
        sink.take_events(),
        vec![
            AnnouncementEvent::Prepare {
                priority: AnnouncePriority::Polite,
                role: Role::Status,
                atomic: true,
            },
            AnnouncementEvent::Prepare {
                priority: AnnouncePriority::Assertive,
                role: Role::Alert,
                atomic: true,
            },
        ]
    );

    // 第一次写入 "Saved"。
    assert!(announcer.announce_polite("Saved"));
    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Polite, "Saved".to_owned())]
    );
    assert_eq!(announcer.text(AnnouncePriority::Polite), "Saved");

    // 第二次写入完全相同的 "Saved"：必须先清空，再在 100ms 后重新写入，使读屏读两次。
    assert!(announcer.announce_polite("Saved"));
    assert_eq!(announcer.text(AnnouncePriority::Polite), "");
    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Polite, "Saved".to_owned())]
    );

    assert_eq!(
        sink.take_events(),
        vec![
            AnnouncementEvent::Clear(AnnouncePriority::Polite),
            AnnouncementEvent::Write {
                priority: AnnouncePriority::Polite,
                text: "Saved".to_owned(),
            },
            AnnouncementEvent::Clear(AnnouncePriority::Polite),
            AnnouncementEvent::Write {
                priority: AnnouncePriority::Polite,
                text: "Saved".to_owned(),
            },
        ]
    );
}

#[test]
fn replaceable_delivery_override_and_owner_cleanup_work_deterministically() {
    let clock = FakeClock::new();
    let announcer = Announcer::new(clock.clone());
    let intercepted = Rc::new(RefCell::new(Vec::<(String, AnnouncePriority)>::new()));
    announcer.set_override({
        let intercepted = Rc::clone(&intercepted);
        move |text, priority| intercepted.borrow_mut().push((text.to_owned(), priority))
    });

    // 安装覆盖后 prepare 不建区，announce 立即走覆盖通道。
    announcer.prepare();
    assert!(!announcer.is_prepared(AnnouncePriority::Polite));
    assert!(announcer.announce("Copied", AnnouncePriority::Polite));
    assert!(announcer.announce("Error", AnnouncePriority::Assertive));
    assert_eq!(
        *intercepted.borrow(),
        vec![
            ("Copied".to_owned(), AnnouncePriority::Polite),
            ("Error".to_owned(), AnnouncePriority::Assertive),
        ]
    );
    assert_eq!(announcer.next_timeout(), None);

    // 清除覆盖后回到注入时钟驱动的实时区域，并在 owner 卸载时取消未到期的待写入。
    announcer.clear_override();
    let mut runtime = Runtime::new();
    runtime
        .mount({
            let announcer = announcer.clone();
            move || {
                let mut cx = mount_cx()?;
                announcer.bind_owner(&mut cx)?;
                assert!(announcer.announce_polite("Pending"));
                view! {
                    root = ::zenui_runtime;
                    <text>"announcer"</text>
                }
            }
        })
        .expect("mount");
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));

    runtime.quit().expect("quit");
    clock.advance(DEFAULT_ANNOUNCE_DELAY * 2);
    assert_eq!(announcer.next_timeout(), None);
    assert!(announcer.poll().is_empty());
    assert!(!announcer.announce_polite("After unmount"));
}

#[test]
fn installing_override_cancels_previously_scheduled_region_writes() {
    let clock = FakeClock::new();
    let sink = RecordingAnnouncementSink::new();
    let announcer = Announcer::new(clock.clone());
    announcer.set_sink(sink.clone());

    assert!(announcer.announce_polite("Stale polite"));
    assert!(announcer.announce_assertive("Stale assertive"));
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));
    let _ = sink.take_events();

    let intercepted = Rc::new(RefCell::new(Vec::<String>::new()));
    announcer.set_override({
        let intercepted = Rc::clone(&intercepted);
        move |text, _| intercepted.borrow_mut().push(text.to_owned())
    });
    assert_eq!(announcer.next_timeout(), None);

    // 推进时钟后旧的待写入不得再写入区域或穿透到 sink。
    clock.advance(DEFAULT_ANNOUNCE_DELAY * 2);
    assert!(announcer.poll().is_empty());
    assert!(sink.take_events().is_empty());
    assert_eq!(announcer.text(AnnouncePriority::Polite), "");
    assert_eq!(announcer.text(AnnouncePriority::Assertive), "");
}

#[test]
fn reentrant_announce_during_poll_cancels_stale_pending_write_on_other_slot() {
    use std::cell::Cell;
    use zenui_behavior::announce::{AnnouncementEvent, AnnouncementSink};

    struct ReentrantSink {
        announcer: Announcer<FakeClock>,
        events: Rc<RefCell<Vec<AnnouncementEvent>>>,
        triggered: Cell<bool>,
    }
    impl AnnouncementSink for ReentrantSink {
        fn on_event(&self, event: AnnouncementEvent) {
            let is_polite_write = matches!(
                &event,
                AnnouncementEvent::Write {
                    priority: AnnouncePriority::Polite,
                    text,
                } if text == "Polite old"
            );
            self.events.borrow_mut().push(event);
            if is_polite_write && !self.triggered.replace(true) {
                self.announcer.announce_assertive("Assertive new");
            }
        }
    }

    let clock = FakeClock::new();
    let announcer = Announcer::new(clock.clone());
    let events = Rc::new(RefCell::new(Vec::<AnnouncementEvent>::new()));
    announcer.set_sink(ReentrantSink {
        announcer: announcer.clone(),
        events: Rc::clone(&events),
        triggered: Cell::new(false),
    });

    assert!(announcer.announce_polite("Polite old"));
    assert!(announcer.announce_assertive("Assertive stale"));
    events.borrow_mut().clear();

    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    let delivered = announcer.poll();
    assert_eq!(
        delivered,
        vec![(AnnouncePriority::Polite, "Polite old".to_owned())],
        "superseded assertive write must not be delivered after re-entrant announce"
    );
    assert_eq!(
        *events.borrow(),
        vec![
            AnnouncementEvent::Write {
                priority: AnnouncePriority::Polite,
                text: "Polite old".to_owned(),
            },
            AnnouncementEvent::Clear(AnnouncePriority::Assertive),
        ],
        "stale Assertive Write must never appear after the newer Clear"
    );
    assert_eq!(announcer.text(AnnouncePriority::Assertive), "");

    clock.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Assertive, "Assertive new".to_owned())]
    );
}

#[test]
fn announcer_prepare_reentrant_sink_does_not_duplicate_prepare() {
    use std::cell::Cell;
    use zenui_behavior::announce::{AnnouncementEvent, AnnouncementSink};

    struct PrepareReentrantSink {
        announcer: Announcer<FakeClock>,
        events: Rc<RefCell<Vec<AnnouncementEvent>>>,
        triggered: Cell<bool>,
    }
    impl AnnouncementSink for PrepareReentrantSink {
        fn on_event(&self, event: AnnouncementEvent) {
            let is_polite_prepare = matches!(
                event,
                AnnouncementEvent::Prepare {
                    priority: AnnouncePriority::Polite,
                    ..
                }
            );
            self.events.borrow_mut().push(event);
            if is_polite_prepare && !self.triggered.replace(true) {
                self.announcer.announce_assertive("Urgent");
            }
        }
    }

    let clock = FakeClock::new();
    let announcer = Announcer::new(clock);
    let events = Rc::new(RefCell::new(Vec::<AnnouncementEvent>::new()));
    announcer.set_sink(PrepareReentrantSink {
        announcer: announcer.clone(),
        events: Rc::clone(&events),
        triggered: Cell::new(false),
    });

    announcer.prepare();
    let assertive_prepares = events
        .borrow()
        .iter()
        .filter(|event| {
            matches!(
                event,
                AnnouncementEvent::Prepare {
                    priority: AnnouncePriority::Assertive,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        assertive_prepares,
        1,
        "Assertive Prepare must be emitted exactly once even under re-entrant sink: {:?}",
        events.borrow()
    );
}
