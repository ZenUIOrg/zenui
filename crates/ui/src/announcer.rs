//! 共享实时区域播报宿主：把 [`Announcer<RuntimeClock>`] 挂载为 polite/assertive 一对视觉隐藏实时区域。
//!
//! 挂载时向 runtime 注册 [`DeadlineSource`]，调用 [`Announcer::prepare`] 提前建区，
//! 并通过 [`AnnouncementSink`] 将 `Clear`/`Write` 经安全缓冲与调度同步到两个响应式
//! `Signal<String>`（允许在 runtime turn 内外调用 `Announcer::announce` 而不触发
//! 线程状态借用冲突）。宿主卸载时自动清理 sink 并解除截止登记。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::announce::{AnnouncePriority, AnnouncementEvent, Announcer};
use zenui_behavior::kernel::RuntimeClock;
use zenui_macro::component;
use zenui_runtime::{
    DeadlineSource, DeadlineSourceError, PreparedDeadlines, Read, Signal, mount_cx,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Opacity, px};
use zenui_view::{
    CssInlineStyle, PlanNode, semantic_role, semantic_state, semantic_text, style_css,
};

/// 实时区域容器的内联隐藏样式（零 `ui_recipe!` 展开）。
fn live_region_inline_styles() -> Vec<CssInlineStyle> {
    vec![
        style_css("position", Read::Static(String::from("absolute"))),
        style_css("width", Read::Static(px(1.0))),
        style_css("height", Read::Static(px(1.0))),
        style_css("overflow", Read::Static(String::from("hidden"))),
        style_css("pointer-events", Read::Static(String::from("none"))),
        style_css("opacity", Read::Static(Opacity::percent(0))),
    ]
}

/// 实时区域文本的内联字号样式（零 `ui_recipe!` 展开）。
fn live_text_inline_styles() -> Vec<CssInlineStyle> {
    vec![style_css("font-size", Read::Static(px(14.0)))]
}

#[derive(Default)]
struct PendingLiveText {
    polite: Option<String>,
    assertive: Option<String>,
}

struct AnnouncerDeadlineSource {
    announcer: Announcer<RuntimeClock>,
    polite: Signal<String>,
    assertive: Signal<String>,
    pending: Rc<RefCell<PendingLiveText>>,
    dirty: Rc<Cell<bool>>,
    due_pending: bool,
}

impl AnnouncerDeadlineSource {
    fn flush_signals(&self) -> bool {
        let mut flushed = false;
        let (polite_next, assertive_next) = {
            let mut pending = self.pending.borrow_mut();
            (pending.polite.take(), pending.assertive.take())
        };
        self.dirty.set(false);
        if let Some(text) = polite_next {
            self.polite.set(text);
            flushed = true;
        }
        if let Some(text) = assertive_next {
            self.assertive.set(text);
            flushed = true;
        }
        flushed
    }
}

impl DeadlineSource for AnnouncerDeadlineSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        if self.dirty.get() {
            return Ok(Some(Duration::ZERO));
        }
        Ok(self.announcer.next_timeout())
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        let due = self.dirty.get() || self.announcer.next_timeout() == Some(Duration::ZERO);
        self.due_pending = due;
        Ok(due.then(|| PreparedDeadlines::new(1)))
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if !self.due_pending {
            return Ok(false);
        }
        self.due_pending = false;
        let mut changed = self.flush_signals();
        if self.announcer.next_timeout() == Some(Duration::ZERO) {
            let delivered = self.announcer.poll();
            if !delivered.is_empty() {
                changed = true;
            }
            if self.flush_signals() {
                changed = true;
            }
        }
        Ok(changed)
    }
}

/// 挂载 [`Announcer<RuntimeClock>`] 的 polite（`role="status"`）与 assertive（`role="alert"`）
/// 实时区域宿主。
///
/// 在应用或窗口根挂载一次即可让任意使用同一个 [`Announcer`] 实例的组件或异步动作
/// 经由公共辅助功能树向读屏播报状态变化；区域保持视觉隐藏（1×1 透明裁剪容器），
/// 不参与布局流与键盘焦点顺序。
#[component(root = ::zenui_runtime)]
pub fn AnnouncerHost(announcer: Announcer<RuntimeClock>) -> MountResult<MountPlan> {
    let mut cx = mount_cx()?;
    let polite = cx.signal(announcer.text(AnnouncePriority::Polite))?;
    let assertive = cx.signal(announcer.text(AnnouncePriority::Assertive))?;
    let pending = Rc::new(RefCell::new(PendingLiveText::default()));
    let dirty = Rc::new(Cell::new(false));

    let registration = cx.register_deadline_source(AnnouncerDeadlineSource {
        announcer: announcer.clone(),
        polite,
        assertive,
        pending: Rc::clone(&pending),
        dirty: Rc::clone(&dirty),
        due_pending: false,
    })?;

    announcer.set_sink(move |event: AnnouncementEvent| match event {
        AnnouncementEvent::Prepare { .. } => {}
        AnnouncementEvent::Clear(AnnouncePriority::Polite) => {
            pending.borrow_mut().polite = Some(String::new());
            dirty.set(true);
            registration.note_schedule_changed();
        }
        AnnouncementEvent::Clear(AnnouncePriority::Assertive) => {
            pending.borrow_mut().assertive = Some(String::new());
            dirty.set(true);
            registration.note_schedule_changed();
        }
        AnnouncementEvent::Write {
            priority: AnnouncePriority::Polite,
            text,
        } => {
            pending.borrow_mut().polite = Some(text);
            dirty.set(true);
            registration.note_schedule_changed();
        }
        AnnouncementEvent::Write {
            priority: AnnouncePriority::Assertive,
            text,
        } => {
            pending.borrow_mut().assertive = Some(text);
            dirty.set(true);
            registration.note_schedule_changed();
        }
    });
    announcer.prepare();

    let runtime_id = cx.owner().runtime_id();
    let announce_handle = announcer.clone();
    let drop_handle = announcer;
    let active_guard = crate::announce_sink::register_active_announcer(
        runtime_id,
        move |text| announce_handle.announce_polite(text),
        move || drop_handle.clear_sink(),
    );

    cx.on_cleanup(move || {
        drop(active_guard);
    })?;

    let polite_node = crate::ui_element(
        "view",
        vec![
            semantic_role(Role::Status),
            semantic_text(AttrKey::Live, "polite"),
            semantic_state(AttrKey::Atomic, Read::Static(true)),
        ],
        &Sheet::EMPTY,
        live_region_inline_styles(),
        vec![crate::ui_element(
            "text",
            Vec::new(),
            &Sheet::EMPTY,
            live_text_inline_styles(),
            vec![PlanNode::Text(polite.into())],
        )],
    );
    let assertive_node = crate::ui_element(
        "view",
        vec![
            semantic_role(Role::Alert),
            semantic_text(AttrKey::Live, "assertive"),
            semantic_state(AttrKey::Atomic, Read::Static(true)),
        ],
        &Sheet::EMPTY,
        live_region_inline_styles(),
        vec![crate::ui_element(
            "text",
            Vec::new(),
            &Sheet::EMPTY,
            live_text_inline_styles(),
            vec![PlanNode::Text(assertive.into())],
        )],
    );
    Ok(MountPlan::new(vec![polite_node, assertive_node]))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use zenui_behavior::announce::Announcer;
    use zenui_macro::view;
    use zenui_presentation::SnapshotNode;
    use zenui_runtime::{FakeClock, Runtime, mount_cx};
    use zenui_style::vocabulary::Role;

    use super::AnnouncerHost;

    fn collect_texts(runtime: &Runtime) -> Vec<String> {
        let snapshot = runtime.presentation().expect("snapshot");
        let mut out = Vec::new();
        for element in snapshot.elements() {
            for child in element.children() {
                if let SnapshotNode::Text(text) = child {
                    out.push(text.text().to_owned());
                }
            }
        }
        out
    }

    #[test]
    fn announcer_host_mounts_polite_and_assertive_live_regions_and_delivers_on_clock_tick() {
        let clock = FakeClock::new();
        let mut runtime = Runtime::with_clock(clock.clone());
        let slot = Rc::new(RefCell::new(None));
        let capture = Rc::clone(&slot);

        runtime
            .mount(move || {
                let cx = mount_cx()?;
                let announcer = Announcer::with_delay(cx.clock()?, Duration::from_millis(100));
                *capture.borrow_mut() = Some(announcer.clone());
                view! {
                    root = ::zenui_runtime;
                    <AnnouncerHost announcer={announcer} />
                }
            })
            .expect("mount announcer host");
        let announcer = slot.borrow().clone().expect("captured announcer");

        // 提前建区应立即发布 Status 与 Alert 两个实时区域。
        let snap0 = runtime.presentation().expect("initial snapshot");
        assert!(
            snap0
                .elements()
                .any(|el| el.semantics().role() == Some(Role::Status))
        );
        assert!(
            snap0
                .elements()
                .any(|el| el.semantics().role() == Some(Role::Alert))
        );

        assert!(announcer.announce_polite("Saved"));
        assert!(announcer.announce_assertive("Network lost"));
        // 延迟前尚未写入文本。
        clock.advance(Duration::from_millis(50));
        runtime.dispatch_tick().expect("tick 50ms");
        assert!(!collect_texts(&runtime).iter().any(|t| t == "Saved"));

        // 到期后两条实时区域分别更新。
        clock.advance(Duration::from_millis(50));
        runtime.dispatch_tick().expect("tick 100ms");
        let texts = collect_texts(&runtime);
        assert!(texts.iter().any(|t| t == "Saved"));
        assert!(texts.iter().any(|t| t == "Network lost"));
    }

    #[test]
    fn announcer_host_cleans_up_active_registry_and_sink_when_runtime_drops_without_quit() {
        let clock = FakeClock::new();
        let mut runtime = Runtime::with_clock(clock);
        let runtime_id_slot = Rc::new(std::cell::Cell::new(0u32));
        let capture_id = Rc::clone(&runtime_id_slot);

        runtime
            .mount(move || {
                let cx = mount_cx()?;
                capture_id.set(cx.owner().runtime_id());
                let announcer = Announcer::with_delay(cx.clock()?, Duration::from_millis(100));
                view! {
                    root = ::zenui_runtime;
                    <AnnouncerHost announcer={announcer} />
                }
            })
            .expect("mount announcer host");

        let runtime_id = runtime_id_slot.get();
        assert!(
            crate::announce_sink::has_active_announcer(runtime_id),
            "mounted AnnouncerHost must register its runtime_id"
        );

        // 直接 drop Runtime 而不调用 quit()：RAII drop guard 必须移除登记，不能泄漏。
        drop(runtime);

        assert!(
            !crate::announce_sink::has_active_announcer(runtime_id),
            "dropping Runtime without quit() must remove its ACTIVE_ANNOUNCERS entry"
        );
        assert!(
            !crate::announce_sink::announce_polite_in(runtime_id, "Late message"),
            "announcements targeted at a dropped Runtime must be ignored"
        );
    }
}
