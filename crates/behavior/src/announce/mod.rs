//! 共享实时区域播报器：polite 与 assertive 一对通道、清空后延迟写入与可替换投递 seam。
//!
//! 解决没有自带实时区域的组件（如异步动作等待提示、拖放到达、按钮切换反馈）向
//! 辅助技术播报状态变化的问题：
//! - 维护 `Polite`（`role="status"`、`aria-live="polite"`）与 `Assertive`
//!   （`role="alert"`、`aria-live="assertive"`）一对按实例持有的原子区域；
//! - [`Announcer::prepare`] 提前建好两个区域，防止读屏软件忽略首次变更；
//! - [`Announcer::announce`] 忽略空文本，非空文本先清空对应区域并取消同优先级尚未
//!   写入的旧定时，在注入时钟推进默认 100 ms 后写入新文本：
//!   - 同优先级不排队，新文本顶掉尚未写入的旧文本；
//!   - 同一文本连续两次调用仍会经历“清空 -> 延迟写入”，因此读屏软件会读两次；
//!   - `Polite` 与 `Assertive` 各自独立，互不覆盖对方的待写入定时与文本；
//! - 通过 [`Announcer::set_sink`] 观测区域事件，或通过 [`Announcer::set_override`]
//!   替换整条投递路径以便测试与宿主接入。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_runtime::{MountCx, MountResult};
use zenui_style::vocabulary::Role;

use crate::kernel::Clock;

/// 区域清空后等待写入的默认延迟，与 UI SDK `announce.ts` 一致。
pub const DEFAULT_ANNOUNCE_DELAY: Duration = Duration::from_millis(100);

/// 屏幕阅读器播报的礼貌级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnnouncePriority {
    /// 等待读屏软件空闲后播报（`role="status"`、`aria-live="polite"`）。
    Polite,
    /// 立即打断当前朗读并播报（`role="alert"`、`aria-live="assertive"`）。
    Assertive,
}

impl AnnouncePriority {
    /// 该礼貌级别对应的语义角色。
    pub const fn role(self) -> Role {
        match self {
            Self::Polite => Role::Status,
            Self::Assertive => Role::Alert,
        }
    }

    /// 该礼貌级别对应的 `aria-live` 属性文本。
    pub const fn aria_live(self) -> &'static str {
        match self {
            Self::Polite => "polite",
            Self::Assertive => "assertive",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Polite => 0,
            Self::Assertive => 1,
        }
    }
}

/// 实时区域生命周期与内容变更事件；供宿主渲染层或测试 sink 观测。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnnouncementEvent {
    /// 某礼貌级别的实时区域首次建立（`atomic = true`）。
    Prepare {
        /// 区域礼貌级别。
        priority: AnnouncePriority,
        /// 区域对应的语义角色（`Status` 或 `Alert`）。
        role: Role,
        /// 是否原子播报整个区域内容。
        atomic: bool,
    },
    /// 写入新文本前立即清空该礼貌级别的区域内容。
    Clear(AnnouncePriority),
    /// 延迟窗口到期后向该礼貌级别的区域写入文本。
    Write {
        /// 区域礼貌级别。
        priority: AnnouncePriority,
        /// 写入的播报文本。
        text: String,
    },
}

/// 实时区域事件的投递接口；宿主或测试可实现此 trait 以接管或记录区域更新。
pub trait AnnouncementSink {
    /// 收到一条实时区域事件。
    fn on_event(&self, event: AnnouncementEvent);
}

impl<F: Fn(AnnouncementEvent)> AnnouncementSink for F {
    fn on_event(&self, event: AnnouncementEvent) {
        self(event);
    }
}

/// 供测试使用的默认记录型 [`AnnouncementSink`]。
#[derive(Clone, Default, Debug)]
pub struct RecordingAnnouncementSink {
    events: Rc<RefCell<Vec<AnnouncementEvent>>>,
}

impl RecordingAnnouncementSink {
    /// 创建一个空的记录型接收器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 读取迄今记录的全部事件克隆。
    pub fn events(&self) -> Vec<AnnouncementEvent> {
        self.events.borrow().clone()
    }

    /// 取出并清空迄今记录的全部事件。
    pub fn take_events(&self) -> Vec<AnnouncementEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}

impl AnnouncementSink for RecordingAnnouncementSink {
    fn on_event(&self, event: AnnouncementEvent) {
        self.events.borrow_mut().push(event);
    }
}

#[derive(Default)]
struct RegionSlot {
    prepared: bool,
    /// 最近一次已交付 `Prepare` 的接收器代际，替换接收器或先 `prepare()` 后安装接收器时自动补发。
    sink_prepared_version: Option<u64>,
    /// 本槽位被新播报/覆盖/卸载推进的代际，防止 `Prepare` 重入后外层发射过期 `Clear`。
    generation: u64,
    text: String,
    pending: Option<PendingWrite>,
}

struct PendingWrite {
    deadline: Duration,
    sequence: u64,
    text: String,
}

type OverrideFn = Rc<dyn Fn(&str, AnnouncePriority)>;

struct AnnouncerInner {
    delay: Duration,
    next_sequence: u64,
    sink_version: u64,
    disposed: bool,
    slots: [RegionSlot; 2],
    sink: Option<Rc<dyn AnnouncementSink>>,
    override_fn: Option<OverrideFn>,
}

impl AnnouncerInner {
    fn ensure_prepared(&mut self, priority: AnnouncePriority) -> Option<AnnouncementEvent> {
        let slot = &mut self.slots[priority.index()];
        let sink_needs_prepare =
            self.sink.is_some() && slot.sink_prepared_version != Some(self.sink_version);
        if slot.prepared && !sink_needs_prepare {
            return None;
        }
        slot.prepared = true;
        if self.sink.is_some() {
            slot.sink_prepared_version = Some(self.sink_version);
        }
        Some(AnnouncementEvent::Prepare {
            priority,
            role: priority.role(),
            atomic: true,
        })
    }
}

/// 按实例持有的共享实时区域播报器，时间全部来自注入时钟 `Clk`。
///
/// `Clone` 共享同一份播报器实例；没有进程级全局状态。
pub struct Announcer<Clk> {
    clock: Rc<Clk>,
    inner: Rc<RefCell<AnnouncerInner>>,
}

impl<Clk> Clone for Announcer<Clk> {
    fn clone(&self) -> Self {
        Self {
            clock: Rc::clone(&self.clock),
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<Clk> fmt::Debug for Announcer<Clk> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("Announcer")
            .field("delay", &inner.delay)
            .field("disposed", &inner.disposed)
            .field("polite_prepared", &inner.slots[0].prepared)
            .field("polite_text", &inner.slots[0].text)
            .field("polite_pending", &inner.slots[0].pending.is_some())
            .field("assertive_prepared", &inner.slots[1].prepared)
            .field("assertive_text", &inner.slots[1].text)
            .field("assertive_pending", &inner.slots[1].pending.is_some())
            .finish()
    }
}

impl<Clk: Clock + 'static> Announcer<Clk> {
    /// 以默认延迟（[`DEFAULT_ANNOUNCE_DELAY`] = 100 ms）创建播报器。
    pub fn new(clock: Clk) -> Self {
        Self::with_delay(clock, DEFAULT_ANNOUNCE_DELAY)
    }

    /// 以显式清空后写入延迟创建播报器。
    pub fn with_delay(clock: Clk, delay: Duration) -> Self {
        Self {
            clock: Rc::new(clock),
            inner: Rc::new(RefCell::new(AnnouncerInner {
                delay,
                next_sequence: 1,
                sink_version: 0,
                disposed: false,
                slots: [RegionSlot::default(), RegionSlot::default()],
                sink: None,
                override_fn: None,
            })),
        }
    }

    /// 绑定到组件挂载 owner；卸载时丢弃待写入定时并拒绝后续播报。
    pub fn bind_owner(&self, cx: &mut MountCx<'_>) -> MountResult<()> {
        let announcer = self.clone();
        cx.on_cleanup(move || {
            announcer.dispose();
        })?;
        Ok(())
    }

    /// 停止播报器并取消两个礼貌级别上尚未写入的定时。
    pub fn dispose(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.disposed = true;
        for slot in &mut inner.slots {
            slot.pending = None;
            slot.generation = slot.generation.wrapping_add(1);
        }
    }

    /// 安装或替换底层实时区域事件接收器。
    ///
    /// 若此前已有槽位完成准备（例如先调用 `prepare()` 再安装接收器，或替换已有接收器），
    /// 且当前未停止、未安装直接投递覆盖，会向新接收器逐一补发对应槽位的 `Prepare` 事件。
    pub fn set_sink(&self, sink: impl AnnouncementSink + 'static) {
        // 先把旧接收器移出借用再释放，防止其 `Drop` 重入同一 `RefCell`。
        let (sink_version, old_sink) = {
            let mut inner = self.inner.borrow_mut();
            inner.sink_version = inner.sink_version.wrapping_add(1).max(1);
            let old = inner.sink.replace(Rc::new(sink));
            (inner.sink_version, old)
        };
        drop(old_sink);

        for priority in [AnnouncePriority::Polite, AnnouncePriority::Assertive] {
            let delivery = {
                let mut inner = self.inner.borrow_mut();
                if inner.disposed
                    || inner.override_fn.is_some()
                    || inner.sink_version != sink_version
                {
                    return;
                }
                let slot = &mut inner.slots[priority.index()];
                if slot.prepared && slot.sink_prepared_version != Some(sink_version) {
                    slot.sink_prepared_version = Some(sink_version);
                    inner.sink.clone().map(|s| {
                        (
                            AnnouncementEvent::Prepare {
                                priority,
                                role: priority.role(),
                                atomic: true,
                            },
                            s,
                        )
                    })
                } else {
                    None
                }
            };
            if let Some((event, sink)) = delivery {
                sink.on_event(event);
            }
        }
    }

    /// 移除自定义区域事件接收器。
    pub fn clear_sink(&self) {
        let old_sink = {
            let mut inner = self.inner.borrow_mut();
            inner.sink_version = inner.sink_version.wrapping_add(1).max(1);
            inner.sink.take()
        };
        drop(old_sink);
    }

    /// 安装直接投递覆盖（对应 UI SDK `setAnnouncer(fn)`）；安装后播报直接交给
    /// 该闭包，同时取消两个区域上尚未写入的旧定时。
    pub fn set_override(&self, handler: impl Fn(&str, AnnouncePriority) + 'static) {
        let _old = {
            let mut inner = self.inner.borrow_mut();
            for slot in &mut inner.slots {
                slot.pending = None;
                slot.generation = slot.generation.wrapping_add(1);
            }
            inner.override_fn.replace(Rc::new(handler))
        };
    }

    /// 取消直接投递覆盖，恢复由实时区域与延迟定时驱动的默认路径。
    pub fn clear_override(&self) {
        let _old = self.inner.borrow_mut().override_fn.take();
    }

    /// 提前建立 `Polite` 与 `Assertive` 两个实时区域（幂等）。
    ///
    /// 若已安装直接投递覆盖或实例已停止，则静默无操作。
    pub fn prepare(&self) {
        // 逐槽位检查并交付：若重入的 sink 回调触发了另一槽位的 `announce` / `dispose` / `set_override`，
        // 后续槽位在重新借用时会看到最新状态，避免重复发送同一礼貌级别的 `Prepare`。
        for priority in [AnnouncePriority::Polite, AnnouncePriority::Assertive] {
            let delivery = {
                let mut inner = self.inner.borrow_mut();
                if inner.disposed || inner.override_fn.is_some() {
                    return;
                }
                inner
                    .ensure_prepared(priority)
                    .map(|event| (event, inner.sink.clone()))
            };
            if let Some((event, Some(sink))) = delivery {
                sink.on_event(event);
            }
        }
    }

    /// 指定礼貌级别的实时区域是否已建立。
    pub fn is_prepared(&self, priority: AnnouncePriority) -> bool {
        self.inner.borrow().slots[priority.index()].prepared
    }

    /// 读取指定礼貌级别区域当前已写入的文本；刚清空等待写入时为空字符串。
    pub fn text(&self, priority: AnnouncePriority) -> String {
        self.inner.borrow().slots[priority.index()].text.clone()
    }

    /// 发起一次播报；空文本或实例已停止时返回 `false` 并无操作。
    ///
    /// 同优先级上若存在尚未写入的旧文本，会被新文本立即顶掉而不是排队。
    pub fn announce(&self, text: impl Into<String>, priority: AnnouncePriority) -> bool {
        let text = text.into();
        if text.is_empty() {
            return false;
        }
        // 先单独交付 `Prepare`（若本槽位或当前接收器尚未准备），再重新借用检查停止/覆盖/重入代际
        // 并写入待投递队列与发出 `Clear`，避免 `Prepare` 回调重入 `announce`/`poll`/`dispose`/`set_override`
        // 后外层补发过期 `Clear` 清空已写入的新文本。
        let (before_gen, prepare_delivery) = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed {
                return false;
            }
            if let Some(handler) = inner.override_fn.clone() {
                drop(inner);
                handler(&text, priority);
                return true;
            }
            let before_gen = inner.slots[priority.index()].generation;
            let prepare = inner
                .ensure_prepared(priority)
                .and_then(|event| inner.sink.clone().map(|sink| (event, sink)));
            (before_gen, prepare)
        };
        if let Some((event, sink)) = prepare_delivery {
            sink.on_event(event);
        }
        // 在内部借用外读取注入时钟，防止自定义 `Clock::now` 重入 `Announcer` 触发借用冲突。
        let now = self.clock.now();

        let clear_sink = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed {
                return false;
            }
            if let Some(handler) = inner.override_fn.clone() {
                drop(inner);
                handler(&text, priority);
                return true;
            }
            if inner.slots[priority.index()].generation != before_gen {
                // `Prepare` 回调期间已有更新的播报、覆盖或卸载取代了本次请求，放弃过期写入与 `Clear`。
                return false;
            }
            let deadline = now.saturating_add(inner.delay);
            let seq = inner.next_sequence;
            inner.next_sequence = inner.next_sequence.saturating_add(1);

            let slot = &mut inner.slots[priority.index()];
            slot.generation = slot.generation.wrapping_add(1);
            slot.text.clear();
            slot.pending = Some(PendingWrite {
                deadline,
                sequence: seq,
                text,
            });
            inner.sink.clone()
        };
        if let Some(sink) = clear_sink {
            sink.on_event(AnnouncementEvent::Clear(priority));
        }
        true
    }

    /// 以 [`AnnouncePriority::Polite`] 发起一次播报。
    pub fn announce_polite(&self, text: impl Into<String>) -> bool {
        self.announce(text, AnnouncePriority::Polite)
    }

    /// 以 [`AnnouncePriority::Assertive`] 发起一次播报。
    pub fn announce_assertive(&self, text: impl Into<String>) -> bool {
        self.announce(text, AnnouncePriority::Assertive)
    }

    /// 距下一条待写入播报到期的剩余时间；无待写入或已停止时返回 `None`，已到期返回零。
    pub fn next_timeout(&self) -> Option<Duration> {
        let min_deadline = {
            let inner = self.inner.borrow();
            if inner.disposed {
                return None;
            }
            inner
                .slots
                .iter()
                .filter_map(|slot| slot.pending.as_ref().map(|p| p.deadline))
                .min()?
        };
        Some(min_deadline.saturating_sub(self.clock.now()))
    }

    /// 按注入时钟当前读数逐条结算所有已到期的待写入播报，并按 `(deadline, sequence)` 顺序投递。
    ///
    /// 每条写入前重验最新槽状态与 `cutoff_seq`：若前一条 sink 回调重入发起了新的播报（清空或
    /// 覆盖了另一优先级的待写入项），后续已过时的旧写入不会在新的 `Clear` 之后回放。
    pub fn poll(&self) -> Vec<(AnnouncePriority, String)> {
        let now = self.clock.now();
        let cutoff_seq = {
            let inner = self.inner.borrow();
            if inner.disposed {
                return Vec::new();
            }
            inner.next_sequence
        };
        let mut delivered = Vec::new();
        loop {
            let next =
                {
                    let mut inner = self.inner.borrow_mut();
                    if inner.disposed {
                        break;
                    }
                    let pick =
                        [AnnouncePriority::Polite, AnnouncePriority::Assertive]
                            .into_iter()
                            .filter_map(|priority| {
                                let pending = inner.slots[priority.index()].pending.as_ref()?;
                                (pending.deadline <= now && pending.sequence < cutoff_seq)
                                    .then_some((pending.deadline, pending.sequence, priority))
                            })
                            .min_by_key(|(deadline, seq, _)| (*deadline, *seq));
                    let Some((_, _, priority)) = pick else {
                        break;
                    };
                    let slot = &mut inner.slots[priority.index()];
                    let Some(pending) = slot.pending.take() else {
                        break;
                    };
                    slot.text = pending.text.clone();
                    (priority, pending.text, inner.sink.clone())
                };
            let (priority, text, sink) = next;
            if let Some(sink) = sink {
                sink.on_event(AnnouncementEvent::Write {
                    priority,
                    text: text.clone(),
                });
            }
            delivered.push((priority, text));
        }
        delivered
    }
}
