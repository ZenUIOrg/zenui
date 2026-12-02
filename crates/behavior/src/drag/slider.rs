//! 滑块行为：拖拽值映射、单/范围端点与键盘调整。

use zenui_style::Direction;
use zenui_view::{Key, Point};

use crate::kernel::{Behavior, Command, TimerCommand, Transition};

use super::auto_scroll::DragAxis;
use super::event::{DragCancelReason, DragEvent, SliderEvent};
use super::session::{DragBehavior, DragPhase, DragSettings, DragState};
use super::value::{SliderThumb, SliderValues, TrackGeometry, ValueRange};

/// 滑块值形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SliderMode {
    /// 单个值。
    Single,
    /// 两个不可交叉的端点。
    Range,
}

/// 滑块的键盘与拖拽配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SliderConfig {
    axis: DragAxis,
    direction: Direction,
    page_steps: u32,
}

impl SliderConfig {
    /// 用轴与界面方向构造；PageUp/PageDown 默认移动 10 个步长。
    pub const fn new(axis: DragAxis, direction: Direction) -> Self {
        Self {
            axis,
            direction,
            page_steps: 10,
        }
    }

    /// 设置 PageUp/PageDown 的步数；0 让 Page 键不改变值。
    #[must_use]
    pub const fn with_page_steps(mut self, page_steps: u32) -> Self {
        self.page_steps = page_steps;
        self
    }

    /// 键盘轴。
    pub const fn axis(self) -> DragAxis {
        self.axis
    }

    /// 水平方向；RTL 时左右方向键的增减互换。
    pub const fn direction(self) -> Direction {
        self.direction
    }

    /// PageUp/PageDown 的步数。
    pub const fn page_steps(self) -> u32 {
        self.page_steps
    }
}

impl Default for SliderConfig {
    fn default() -> Self {
        Self::new(DragAxis::Horizontal, Direction::Ltr)
    }
}

/// 滑块的公开状态。
///
/// 除值本身外，状态保留活动 thumb、轨道几何、只读标记与完整拖拽会话；
/// 适配器在一次过渡后比较 [`values`](Self::values) 决定是否触发变更回调，
/// 用 [`drag`](Self::drag) 读取捕获、预览与 auto-scroll。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderState {
    drag: DragState,
    values: SliderValues,
    active_thumb: SliderThumb,
    track: Option<TrackGeometry>,
    read_only: bool,
}

impl SliderState {
    /// 已提交值。
    pub const fn values(self) -> SliderValues {
        self.values
    }

    /// 单值；范围滑块返回 `None`。
    pub const fn single_value(self) -> Option<f64> {
        self.values.single_value()
    }

    /// 较低端点；单值返回该值。
    pub const fn lower(self) -> f64 {
        self.values.lower()
    }

    /// 较高端点；单值返回该值。
    pub const fn upper(self) -> f64 {
        self.values.upper()
    }

    /// 键盘与指针当前作用的 thumb。
    pub const fn active_thumb(self) -> SliderThumb {
        self.active_thumb
    }

    /// 最近一次设置的轨道几何。
    pub const fn track(self) -> Option<TrackGeometry> {
        self.track
    }

    /// 是否只读。
    pub const fn is_read_only(self) -> bool {
        self.read_only
    }

    /// 完整拖拽会话。
    pub const fn drag(self) -> DragState {
        self.drag
    }

    /// 是否接受交互。
    pub const fn is_enabled(self) -> bool {
        self.drag.is_enabled()
    }

    /// 是否抑制 click 激活；见 [`DragState::suppresses_click`]。
    pub const fn suppresses_click(self) -> bool {
        self.drag.suppresses_click()
    }
}

/// 滑块行为。
///
/// 指针输入与 [`DragBehavior`] 共享同一套按下、捕获、移动、提交与取消
/// 语义；差别是按下与移动还会按轨道几何量化值。指针在按下时选择离它最近
/// 的范围 thumb，移动只调整该 thumb，越过另一个端点时停在端点上。
///
/// 滑块默认阈值为 0：按下即映射值，移动连续跟随指针；阈值是点击与拖拽
/// 的仲裁，而滑块没有“点击激活”动作。键盘方向键、Home/End 与
/// PageUp/PageDown 只修改活动 thumb；Home/End 移到该 thumb 允许的最近
/// 端点。受控值同步与辅助技术的范围写入经 [`SliderEvent::SetValues`] 进入
/// 同一状态；它同样量化、夹取并保持端点顺序，但不建立或取消指针会话。
#[derive(Clone, Debug)]
pub struct SliderBehavior<T> {
    drag: DragBehavior<T>,
    range: ValueRange,
    mode: SliderMode,
    values: SliderValues,
    config: SliderConfig,
    read_only: bool,
}

impl<T> SliderBehavior<T> {
    /// 构造单值滑块；初始值按范围量化并夹取。
    pub fn single(target: T, range: ValueRange, value: f64) -> Self {
        Self::build(
            target,
            range,
            SliderMode::Single,
            SliderValues::Single(value),
        )
    }

    /// 构造范围滑块；两个端点按范围量化，倒序输入会被排序。
    pub fn range(target: T, range: ValueRange, lower: f64, upper: f64) -> Self {
        Self::build(
            target,
            range,
            SliderMode::Range,
            SliderValues::Range { lower, upper },
        )
    }

    fn build(target: T, range: ValueRange, mode: SliderMode, values: SliderValues) -> Self {
        Self {
            drag: DragBehavior::new(target).with_settings(DragSettings::new(0.0)),
            range,
            mode,
            values: normalize_values(range, mode, values),
            config: SliderConfig::default(),
            read_only: false,
        }
    }

    /// 设置键盘轴、方向与分页步数。
    #[must_use]
    pub fn with_config(mut self, config: SliderConfig) -> Self {
        self.config = config;
        self
    }

    /// 初始只读；运行中经 [`SliderEvent::SetReadOnly`] 改变。
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// 初始可交互性；运行中经 [`DragEvent::SetEnabled`] 改变。
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.drag = self.drag.enabled(enabled);
        self
    }

    /// 值形态。
    pub const fn mode(&self) -> SliderMode {
        self.mode
    }

    /// 值范围。
    pub const fn value_range(&self) -> ValueRange {
        self.range
    }

    /// 当前配置。
    pub const fn config(&self) -> SliderConfig {
        self.config
    }

    /// 初始值（已量化）。
    pub const fn initial_values(&self) -> SliderValues {
        self.values
    }
}

impl<T: Clone + 'static> Behavior for SliderBehavior<T> {
    type State = SliderState;
    type Event = SliderEvent;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        SliderState {
            drag: self.drag.initial(),
            values: self.values,
            active_thumb: SliderThumb::Lower,
            track: None,
            read_only: self.read_only,
        }
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        match event {
            SliderEvent::Drag(event) => self.drag_event(state, event),
            SliderEvent::Key(key) => self.key(state, key),
            SliderEvent::SetActiveThumb(thumb) => self.set_active_thumb(state, thumb),
            SliderEvent::SetValues(values) => {
                let values = normalize_values(self.range, self.mode, values);
                if values == state.values {
                    Transition::stay()
                } else {
                    Transition::to(SliderState { values, ..*state })
                }
            }
            SliderEvent::SetReadOnly(read_only) => self.set_read_only(state, read_only),
            SliderEvent::SetTrack(track) => {
                if state.track == Some(track) {
                    Transition::stay()
                } else {
                    Transition::to(SliderState {
                        track: Some(track),
                        ..*state
                    })
                }
            }
        }
    }
}

impl<T: Clone + 'static> SliderBehavior<T> {
    fn drag_event(
        &self,
        state: &SliderState,
        event: DragEvent,
    ) -> Transition<SliderState, Command<T>, SliderEvent> {
        // 只读滑块不建立捕获；进行中的会话由 SetReadOnly 取消。
        if state.read_only && matches!(event, DragEvent::PointerDown { .. }) {
            return Transition::stay();
        }
        let transition = Behavior::transition(&self.drag, &state.drag, event);
        let (next_drag, commands, timers) = transition.into_parts();
        let mut next = *state;
        if let Some(drag) = next_drag {
            next.drag = drag;
        }
        if let Some(mapped) = self.map_pointer(state, &next, event) {
            next.values = mapped.values;
            next.active_thumb = mapped.thumb;
        }
        finish(state, next, commands, timers)
    }

    /// 把一次被拖拽行为接受的按下或移动映射成新值。
    fn map_pointer(
        &self,
        state: &SliderState,
        next: &SliderState,
        event: DragEvent,
    ) -> Option<PointerMap> {
        let track = next.track?;
        match event {
            DragEvent::PointerDown {
                pointer_id,
                position,
                ..
            } => {
                let accepted = state.drag.pointer_id() != Some(pointer_id)
                    && next.drag.pointer_id() == Some(pointer_id)
                    && next.drag.phase() == DragPhase::Pending;
                if !accepted {
                    return None;
                }
                let fraction = track.fraction_at(position)?;
                let thumb = self.pick_thumb(state.values, track, position);
                Some(PointerMap {
                    values: self.map_value(state.values, thumb, fraction),
                    thumb,
                })
            }
            DragEvent::PointerMove {
                pointer_id,
                position,
            } => {
                let accepted = state.drag.pointer_id() == Some(pointer_id)
                    && next.drag.pointer_id() == Some(pointer_id)
                    && next.drag.is_active();
                if !accepted {
                    return None;
                }
                let fraction = track.fraction_at(position)?;
                let thumb = effective_thumb(self.mode, state.active_thumb);
                Some(PointerMap {
                    values: self.map_value(state.values, thumb, fraction),
                    thumb,
                })
            }
            _ => None,
        }
    }

    /// 按下时选择离指针最近的范围 thumb；等距时按指针位于两 thumb 的哪
    /// 一侧决定，完全重合时选 lower。
    fn pick_thumb(
        &self,
        values: SliderValues,
        track: TrackGeometry,
        position: Point,
    ) -> SliderThumb {
        if self.mode == SliderMode::Single {
            return SliderThumb::Lower;
        }
        let coordinate = match track.axis() {
            DragAxis::Horizontal => position.x(),
            DragAxis::Vertical => position.y(),
        };
        let lower = track.position_of(self.range.fraction(values.lower()));
        let upper = track.position_of(self.range.fraction(values.upper()));
        let lower_distance = (coordinate - lower).abs();
        let upper_distance = (coordinate - upper).abs();
        if lower_distance < upper_distance {
            SliderThumb::Lower
        } else if upper_distance < lower_distance || coordinate > lower {
            SliderThumb::Upper
        } else {
            SliderThumb::Lower
        }
    }

    fn map_value(&self, values: SliderValues, thumb: SliderThumb, fraction: f64) -> SliderValues {
        let value = self.range.at_fraction(fraction);
        match (self.mode, values) {
            (SliderMode::Single, _) => SliderValues::Single(value),
            (SliderMode::Range, SliderValues::Range { lower, upper }) => match thumb {
                SliderThumb::Lower => SliderValues::Range {
                    lower: value.min(upper),
                    upper,
                },
                SliderThumb::Upper => SliderValues::Range {
                    lower,
                    upper: value.max(lower),
                },
            },
            // 状态由本行为构造，范围模式不会持有单值；保留显式分支而不是
            // panic，让手写状态在适配器测试里仍有确定结果。
            (SliderMode::Range, SliderValues::Single(current)) => match thumb {
                SliderThumb::Lower => SliderValues::Range {
                    lower: value.min(current),
                    upper: current,
                },
                SliderThumb::Upper => SliderValues::Range {
                    lower: current,
                    upper: value.max(current),
                },
            },
        }
    }

    fn key(
        &self,
        state: &SliderState,
        key: Key,
    ) -> Transition<SliderState, Command<T>, SliderEvent> {
        if !state.drag.is_enabled() || state.read_only {
            return Transition::stay();
        }
        let Some(action) = self.key_action(key) else {
            return Transition::stay();
        };
        let thumb = effective_thumb(self.mode, state.active_thumb);
        let current = state.values.thumb_value(thumb);
        let target = match action {
            KeyAction::Step(steps) => self.range.shift(current, steps),
            KeyAction::Home => match (self.mode, thumb) {
                (SliderMode::Range, SliderThumb::Upper) => state.values.lower(),
                _ => self.range.min(),
            },
            KeyAction::End => match (self.mode, thumb) {
                (SliderMode::Range, SliderThumb::Lower) => state.values.upper(),
                _ => self.range.max(),
            },
        };
        let values = self.with_thumb(state.values, thumb, target);
        if values == state.values {
            return Transition::stay();
        }
        Transition::to(SliderState {
            values,
            active_thumb: thumb,
            ..*state
        })
    }

    fn key_action(&self, key: Key) -> Option<KeyAction> {
        let page = i64::from(self.config.page_steps);
        let rtl = self.config.direction.is_rtl();
        match self.config.axis {
            DragAxis::Horizontal => match key {
                Key::ArrowLeft => Some(KeyAction::Step(if rtl { 1 } else { -1 })),
                Key::ArrowRight => Some(KeyAction::Step(if rtl { -1 } else { 1 })),
                Key::ArrowUp => Some(KeyAction::Step(1)),
                Key::ArrowDown => Some(KeyAction::Step(-1)),
                Key::PageUp => Some(KeyAction::Step(page)),
                Key::PageDown => Some(KeyAction::Step(-page)),
                Key::Home => Some(KeyAction::Home),
                Key::End => Some(KeyAction::End),
                _ => None,
            },
            DragAxis::Vertical => match key {
                Key::ArrowUp => Some(KeyAction::Step(1)),
                Key::ArrowDown => Some(KeyAction::Step(-1)),
                Key::PageUp => Some(KeyAction::Step(page)),
                Key::PageDown => Some(KeyAction::Step(-page)),
                Key::Home => Some(KeyAction::Home),
                Key::End => Some(KeyAction::End),
                _ => None,
            },
        }
    }

    fn with_thumb(&self, values: SliderValues, thumb: SliderThumb, target: f64) -> SliderValues {
        match (values, thumb) {
            (SliderValues::Single(_), _) => SliderValues::Single(target),
            (SliderValues::Range { lower: _, upper }, SliderThumb::Lower) => SliderValues::Range {
                lower: target.min(upper),
                upper,
            },
            (SliderValues::Range { lower, upper: _ }, SliderThumb::Upper) => SliderValues::Range {
                lower,
                upper: target.max(lower),
            },
        }
    }

    fn set_active_thumb(
        &self,
        state: &SliderState,
        thumb: SliderThumb,
    ) -> Transition<SliderState, Command<T>, SliderEvent> {
        if self.mode == SliderMode::Single || state.active_thumb == thumb {
            Transition::stay()
        } else {
            Transition::to(SliderState {
                active_thumb: thumb,
                ..*state
            })
        }
    }

    fn set_read_only(
        &self,
        state: &SliderState,
        read_only: bool,
    ) -> Transition<SliderState, Command<T>, SliderEvent> {
        if state.read_only == read_only {
            return Transition::stay();
        }
        let mut next = SliderState {
            read_only,
            ..*state
        };
        if read_only && state.drag.is_active() {
            let transition = Behavior::transition(
                &self.drag,
                &state.drag,
                DragEvent::Cancel(DragCancelReason::ReadOnly),
            );
            let (next_drag, commands, timers) = transition.into_parts();
            if let Some(drag) = next_drag {
                next.drag = drag;
            }
            return finish(state, next, commands, timers);
        }
        Transition::to(next)
    }
}

struct PointerMap {
    values: SliderValues,
    thumb: SliderThumb,
}

enum KeyAction {
    Step(i64),
    Home,
    End,
}

fn effective_thumb(mode: SliderMode, thumb: SliderThumb) -> SliderThumb {
    if mode == SliderMode::Single {
        SliderThumb::Lower
    } else {
        thumb
    }
}

fn normalize_values(range: ValueRange, mode: SliderMode, values: SliderValues) -> SliderValues {
    match mode {
        SliderMode::Single => SliderValues::Single(range.snap(values.lower())),
        SliderMode::Range => {
            let lower = range.snap(values.lower());
            let upper = range.snap(values.upper());
            if lower <= upper {
                SliderValues::Range { lower, upper }
            } else {
                SliderValues::Range {
                    lower: upper,
                    upper: lower,
                }
            }
        }
    }
}

fn finish<T>(
    state: &SliderState,
    next: SliderState,
    commands: Vec<Command<T>>,
    timers: Vec<TimerCommand<DragEvent>>,
) -> Transition<SliderState, Command<T>, SliderEvent> {
    if next == *state && commands.is_empty() && timers.is_empty() {
        return Transition::stay();
    }
    let mut transition = Transition::to(next).with_commands(commands);
    for timer in timers {
        transition = transition.with_timer(match timer {
            TimerCommand::Set { id, after, event } => TimerCommand::Set {
                id,
                after,
                event: SliderEvent::Drag(event),
            },
            TimerCommand::Cancel { id } => TimerCommand::Cancel { id },
        });
    }
    transition
}
