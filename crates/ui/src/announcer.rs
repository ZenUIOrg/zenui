//! 共享实时区域播报宿主：把 [`Announcer<RuntimeClock>`] 挂载为 polite/assertive 一对视觉隐藏实时区域。
//!
//! 挂载时向 runtime 注册 [`DeadlineSource`]，调用 [`Announcer::prepare`] 提前建区，
//! 并通过 [`AnnouncementSink`] 将 `Clear`/`Write` 经安全缓冲与调度同步到两个响应式
//! `Signal<String>`（允许在 runtime turn 内外调用 `Announcer::announce` 而不触发
//! 线程状态借用冲突）。宿主卸载时自动清理 sink 并解除截止登记。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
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
use zenui_style::Opacity;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{PlanNode, semantic_role, semantic_state, semantic_text};

type AnnouncerEntry = (u64, Announcer<RuntimeClock>);
type AnnouncerRegistry = HashMap<u32, Vec<AnnouncerEntry>>;

thread_local! {
    /// 按 `runtime_id` 索引当前活跃挂载的 [`AnnouncerHost`] 实例，让同 runtime 内的
    /// 原语（如 `Button` 的 1 秒 pending 播报）无需逐层手传 announcer prop 即可礼貌播报；
    /// 登记由 [`ActiveAnnouncerGuard`] 的 RAII `Drop` 管理，宿主卸载、staging 回滚、
    /// setup 失败或 `Runtime` 直接 drop 时均会精确移除并清理 sink，零泄漏且跨 runtime 隔离。
    static ACTIVE_ANNOUNCERS: RefCell<AnnouncerRegistry> =
        RefCell::new(HashMap::new());
    static NEXT_ANNOUNCER_TOKEN: Cell<u64> = const { Cell::new(1) };
}

struct ActiveAnnouncerGuard {
    runtime_id: u32,
    token: u64,
    announcer: Announcer<RuntimeClock>,
}

impl Drop for ActiveAnnouncerGuard {
    fn drop(&mut self) {
        let _ = ACTIVE_ANNOUNCERS.try_with(|map| {
            if let Ok(mut map) = map.try_borrow_mut()
                && let Some(entries) = map.get_mut(&self.runtime_id)
            {
                entries.retain(|(entry_token, _)| *entry_token != self.token);
                if entries.is_empty() {
                    map.remove(&self.runtime_id);
                }
            }
        });
        self.announcer.clear_sink();
    }
}

fn register_active_announcer(
    runtime_id: u32,
    announcer: Announcer<RuntimeClock>,
) -> ActiveAnnouncerGuard {
    let token = NEXT_ANNOUNCER_TOKEN.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1));
        id
    });
    ACTIVE_ANNOUNCERS.with(|map| {
        map.borrow_mut()
            .entry(runtime_id)
            .or_default()
            .push((token, announcer.clone()));
    });
    ActiveAnnouncerGuard {
        runtime_id,
        token,
        announcer,
    }
}

/// 向指定 `runtime_id` 内最近挂载的 [`AnnouncerHost`] 发起一次 polite 播报。
///
/// 未挂载 [`AnnouncerHost`] 时静默返回 `false`，不强制要求调用方外包宿主。
pub(crate) fn announce_polite_in(runtime_id: u32, text: &str) -> bool {
    let announcer = ACTIVE_ANNOUNCERS.with(|map| {
        map.borrow()
            .get(&runtime_id)
            .and_then(|entries| entries.last().map(|(_, announcer)| announcer.clone()))
    });
    announcer.is_some_and(|announcer| announcer.announce_polite(text))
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
    let active_guard = register_active_announcer(runtime_id, announcer);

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
        *LIVE_REGION_STYLES,
        vec![zenui_view::style_css(
            "opacity",
            Read::Static(Opacity::percent(0)),
        )],
        vec![crate::ui_element(
            "text",
            Vec::new(),
            *LIVE_TEXT_STYLES,
            Vec::new(),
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
        *LIVE_REGION_STYLES,
        vec![zenui_view::style_css(
            "opacity",
            Read::Static(Opacity::percent(0)),
        )],
        vec![crate::ui_element(
            "text",
            Vec::new(),
            *LIVE_TEXT_STYLES,
            Vec::new(),
            vec![PlanNode::Text(assertive.into())],
        )],
    );
    Ok(MountPlan::new(vec![polite_node, assertive_node]))
}

static LIVE_REGION_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!("absolute w-px h-px overflow-hidden pointer-events-none")
    });
static LIVE_TEXT_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm"));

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
            super::ACTIVE_ANNOUNCERS.with(|map| map.borrow().contains_key(&runtime_id)),
            "mounted AnnouncerHost must register its runtime_id"
        );

        // 直接 drop Runtime 而不调用 quit()：RAII drop guard 必须移除登记，不能泄漏。
        drop(runtime);

        assert!(
            !super::ACTIVE_ANNOUNCERS.with(|map| map.borrow().contains_key(&runtime_id)),
            "dropping Runtime without quit() must remove its ACTIVE_ANNOUNCERS entry"
        );
        assert!(
            !super::announce_polite_in(runtime_id, "Late message"),
            "announcements targeted at a dropped Runtime must be ignored"
        );
    }
}
