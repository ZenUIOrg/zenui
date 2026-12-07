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

#[test]
fn announcer_sink_replacement_replays_prepare_and_reentrant_announce_during_prepare_stays_ordered()
{
    use std::cell::Cell;
    use zenui_behavior::announce::{AnnouncementEvent, AnnouncementSink};

    // 1. 先 `prepare()` 再安装第一个 sink，以及替换已有 sink：新 sink 必须收到 `Prepare`，
    //    且后续 `announce()` 不重复发 `Prepare`。
    let clock = FakeClock::new();
    let announcer = Announcer::new(clock.clone());
    announcer.prepare();

    let sink_a = RecordingAnnouncementSink::new();
    announcer.set_sink(sink_a.clone());
    let events_a = sink_a.take_events();
    assert_eq!(events_a.len(), 2);
    assert!(matches!(
        events_a[0],
        AnnouncementEvent::Prepare {
            priority: AnnouncePriority::Polite,
            ..
        }
    ));
    assert!(matches!(
        events_a[1],
        AnnouncementEvent::Prepare {
            priority: AnnouncePriority::Assertive,
            ..
        }
    ));

    let sink_b = RecordingAnnouncementSink::new();
    announcer.set_sink(sink_b.clone());
    let events_b = sink_b.take_events();
    assert_eq!(events_b.len(), 2);
    assert!(matches!(
        events_b[0],
        AnnouncementEvent::Prepare {
            priority: AnnouncePriority::Polite,
            ..
        }
    ));
    assert!(matches!(
        events_b[1],
        AnnouncementEvent::Prepare {
            priority: AnnouncePriority::Assertive,
            ..
        }
    ));

    assert!(announcer.announce_polite("After replace"));
    assert_eq!(
        sink_b.take_events(),
        vec![AnnouncementEvent::Clear(AnnouncePriority::Polite)],
        "announce after replayed Prepare must emit Clear directly without duplicate Prepare"
    );

    // 2. `announce()` 的 `Prepare` 回调内重入 `announce("New")` + 推进时钟 + `poll()`：
    //    必须保持 `Prepare -> Clear -> Write("New")`，外层不得在 Write 之后补发过期 `Clear`。
    struct PrepareReenterAnnounce {
        announcer: Announcer<FakeClock>,
        clock: FakeClock,
        events: Rc<RefCell<Vec<AnnouncementEvent>>>,
        triggered: Cell<bool>,
    }
    impl AnnouncementSink for PrepareReenterAnnounce {
        fn on_event(&self, event: AnnouncementEvent) {
            let is_prepare = matches!(
                event,
                AnnouncementEvent::Prepare {
                    priority: AnnouncePriority::Polite,
                    ..
                }
            );
            self.events.borrow_mut().push(event);
            if is_prepare && !self.triggered.replace(true) {
                assert!(self.announcer.announce_polite("Inner New"));
                self.clock.advance(DEFAULT_ANNOUNCE_DELAY);
                let _ = self.announcer.poll();
            }
        }
    }

    let clock2 = FakeClock::new();
    let announcer2 = Announcer::new(clock2.clone());
    let events2 = Rc::new(RefCell::new(Vec::<AnnouncementEvent>::new()));
    announcer2.set_sink(PrepareReenterAnnounce {
        announcer: announcer2.clone(),
        clock: clock2.clone(),
        events: Rc::clone(&events2),
        triggered: Cell::new(false),
    });

    let _ = announcer2.announce_polite("Outer Old");
    assert_eq!(announcer2.text(AnnouncePriority::Polite), "Inner New");
    assert_eq!(
        *events2.borrow(),
        vec![
            AnnouncementEvent::Prepare {
                priority: AnnouncePriority::Polite,
                role: zenui_style::vocabulary::Role::Status,
                atomic: true,
            },
            AnnouncementEvent::Clear(AnnouncePriority::Polite),
            AnnouncementEvent::Write {
                priority: AnnouncePriority::Polite,
                text: "Inner New".to_owned(),
            },
        ],
        "outer announce must not emit stale Clear after inner Prepare->Clear->Write"
    );

    // 3. `Prepare` 回调内 `dispose()`：外层不得发出任何过期 `Clear`。
    struct PrepareDisposeSink {
        announcer: Announcer<FakeClock>,
        events: Rc<RefCell<Vec<AnnouncementEvent>>>,
    }
    impl AnnouncementSink for PrepareDisposeSink {
        fn on_event(&self, event: AnnouncementEvent) {
            let is_prepare = matches!(event, AnnouncementEvent::Prepare { .. });
            self.events.borrow_mut().push(event);
            if is_prepare {
                self.announcer.dispose();
            }
        }
    }

    let announcer3 = Announcer::new(FakeClock::new());
    let events3 = Rc::new(RefCell::new(Vec::<AnnouncementEvent>::new()));
    announcer3.set_sink(PrepareDisposeSink {
        announcer: announcer3.clone(),
        events: Rc::clone(&events3),
    });
    assert!(!announcer3.announce_polite("Disposed during prepare"));
    assert_eq!(events3.borrow().len(), 1);
    assert!(matches!(
        events3.borrow()[0],
        AnnouncementEvent::Prepare { .. }
    ));
}

#[test]
fn announcer_reentrant_clock_does_not_borrow_conflict() {
    use std::cell::Cell;
    use zenui_behavior::kernel::Clock;

    #[derive(Clone)]
    struct ReentrantAnnounceClock {
        inner: FakeClock,
        announcer: Rc<RefCell<Option<Announcer<ReentrantAnnounceClock>>>>,
        reads: Rc<Cell<usize>>,
    }
    impl Clock for ReentrantAnnounceClock {
        fn now(&self) -> Duration {
            if let Some(announcer) = self.announcer.borrow().as_ref() {
                let _ = announcer.text(AnnouncePriority::Polite);
                let _ = announcer.is_prepared(AnnouncePriority::Polite);
                self.reads.set(self.reads.get() + 1);
            }
            self.inner.now()
        }
    }

    let inner = FakeClock::new();
    let reads = Rc::new(Cell::new(0usize));
    let slot: Rc<RefCell<Option<Announcer<ReentrantAnnounceClock>>>> = Rc::new(RefCell::new(None));
    let clock = ReentrantAnnounceClock {
        inner: inner.clone(),
        announcer: Rc::clone(&slot),
        reads: Rc::clone(&reads),
    };
    let announcer = Announcer::new(clock);
    *slot.borrow_mut() = Some(announcer.clone());

    assert!(announcer.announce_polite("Clock reentry safe"));
    assert_eq!(announcer.next_timeout(), Some(DEFAULT_ANNOUNCE_DELAY));
    inner.advance(DEFAULT_ANNOUNCE_DELAY);
    assert_eq!(
        announcer.poll(),
        vec![(AnnouncePriority::Polite, "Clock reentry safe".to_owned())]
    );
    assert!(reads.get() >= 3);
    *slot.borrow_mut() = None;
}
