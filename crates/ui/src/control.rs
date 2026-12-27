//! 交互原语共享的响应式属性与变化回调契约。
//!
//! 组件宏只接受具体 props 类型；本模块提供零开销包装类型，把字面量、`Once`、
//! `Signal`、`Memo`、`Read` 与闭包归一为组件内部使用的响应式读源和可取消变化回调。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{
    DeadlineRegistration, Memo, Once, OpenObservation, Read, Signal, memo, signal,
};
use zenui_style::Direction;

/// 布尔 prop 读源：统一承载静态字面量、`Once<bool>`、`Signal<bool>`、`Memo<bool>` 与 `Read<bool>`。
///
/// 裸值与 `Once` 在构造时归一为静态值；`Signal` 与 `Memo` 保留类型化响应式身份，
/// 在属性绑定、派生态与事件门控间共享同一份响应式来源。
#[derive(Clone, Debug)]
pub struct BoolProp(BoolPropInner);

#[derive(Clone, Debug)]
enum BoolPropInner {
    Static(bool),
    Signal(Signal<bool>),
    Memo(Memo<bool>),
    Read(Read<bool>),
}

impl BoolProp {
    /// 响应式追踪读取当前布尔值；源故障时按 `false` 处理（仅用于 `loading`/`pending` 等非安全门控）。
    pub(crate) fn current(&self) -> bool {
        self.current_or(false)
    }

    /// 响应式追踪读取当前布尔值；在 `memo` 中向 `Signal`/`Memo`/`Read` 注册依赖，
    /// 读取故障（包括 owner 已释放、行缺失或上游 `Memo` 毒化）时回退到 `fallback` 而不 panic
    /// （`disabled`/`read_only` 门控传 `true` 以 fail-closed，`pending` 传 `false`）。
    pub(crate) fn current_or(&self, fallback: bool) -> bool {
        match &self.0 {
            BoolPropInner::Static(value) => *value,
            BoolPropInner::Signal(signal) => signal.try_get().unwrap_or(fallback),
            BoolPropInner::Memo(memo) => memo.try_get_strict().unwrap_or(fallback),
            BoolPropInner::Read(read) => read.clone().read_tracked_strict().unwrap_or(fallback),
        }
    }

    /// 非追踪一次性读取（用于组件 setup 与事件门控）；读取故障（含上游 `Memo` 毒化）时
    /// 安全回退到 `fallback` 而不 panic。
    pub(crate) fn read_once_or(&self, fallback: bool) -> bool {
        match &self.0 {
            BoolPropInner::Static(value) => *value,
            BoolPropInner::Signal(signal) => signal.try_get_once().unwrap_or(fallback),
            BoolPropInner::Memo(memo) => memo.try_get_once_strict().unwrap_or(fallback),
            BoolPropInner::Read(read) => read.clone().read_once_strict().unwrap_or(fallback),
        }
    }

    /// 当前是否为静态常量（无后续响应式变化）。
    pub(crate) const fn is_static(&self) -> bool {
        matches!(self.0, BoolPropInner::Static(_))
    }

    /// 当前是否为静态 `false`；用于跳过零成本的默认语义属性与观察登记。
    pub(crate) const fn is_static_false(&self) -> bool {
        matches!(self.0, BoolPropInner::Static(false))
    }

    /// 视图绑定与提交观察使用的原始读源（用于非安全门控如 `required`、`pending`）。
    pub(crate) fn as_read(&self) -> Read<bool> {
        match &self.0 {
            BoolPropInner::Static(value) => Read::Static(*value),
            BoolPropInner::Signal(signal) => Read::from(*signal),
            BoolPropInner::Memo(memo) => Read::from(*memo),
            BoolPropInner::Read(read) => read.clone(),
        }
    }

    /// 安全门控（`disabled`/`read_only`）属性与语义绑定使用的 fail-closed 读源。
    ///
    /// 静态常量零开销透传；动态读源经 `memo` 包装，源 owner 释放或读取故障时
    /// 稳定投影为 `true`，确保已发布语义/UIA 与事件门控一致保持 fail-closed。
    pub(crate) fn as_fail_closed_read(&self) -> Read<bool> {
        match &self.0 {
            BoolPropInner::Static(value) => Read::Static(*value),
            _ => {
                let prop = self.clone();
                Read::from(memo(move || prop.current_or(true)))
            }
        }
    }
}

/// 文本方向读源：统一承载静态 [`Direction`]、`Once<Direction>`、`Signal<Direction>`、
/// `Memo<Direction>` 与 `Read<Direction>`。
///
/// 供单选组、切换组与滑块共享，支持运行期热切换 LTR/RTL 并同步更新方向键映射、
/// 指针轨道方向与 `dir` 属性。
#[derive(Clone, Debug)]
pub struct DirectionProp(DirectionPropInner);

#[derive(Clone, Debug)]
enum DirectionPropInner {
    Static(Direction),
    Signal(Signal<Direction>),
    Memo(Memo<Direction>),
    Read(Read<Direction>),
}

impl DirectionProp {
    /// 响应式追踪读取当前方向；读取故障时回退到 [`Direction::Ltr`]。
    pub(crate) fn current(&self) -> Direction {
        match &self.0 {
            DirectionPropInner::Static(value) => *value,
            DirectionPropInner::Signal(signal) => signal.try_get().unwrap_or(Direction::Ltr),
            DirectionPropInner::Memo(memo) => memo.try_get().unwrap_or(Direction::Ltr),
            DirectionPropInner::Read(read) => read.clone().read_tracked().unwrap_or(Direction::Ltr),
        }
    }

    /// 非追踪一次性读取当前方向（用于键盘与指针事件处理）。
    pub(crate) fn read_once(&self) -> Direction {
        match &self.0 {
            DirectionPropInner::Static(value) => *value,
            DirectionPropInner::Signal(signal) => signal.try_get_once().unwrap_or(Direction::Ltr),
            DirectionPropInner::Memo(memo) => memo.try_get_once().unwrap_or(Direction::Ltr),
            DirectionPropInner::Read(read) => read.clone().read_once().unwrap_or(Direction::Ltr),
        }
    }

    /// 响应式判断当前是否为 RTL。
    pub(crate) fn is_rtl_tracked(&self) -> bool {
        self.current().is_rtl()
    }

    /// 非追踪判断当前是否为 RTL。
    pub(crate) fn is_rtl_once(&self) -> bool {
        self.read_once().is_rtl()
    }

    /// 当前是否为默认静态 LTR（无需额外发射 `dir` 属性覆盖祖先方向）。
    pub(crate) const fn is_static_ltr(&self) -> bool {
        matches!(self.0, DirectionPropInner::Static(Direction::Ltr))
    }

    /// 绑定到元素 `dir` 属性的读源（`"ltr"` / `"rtl"`）。
    pub(crate) fn as_dir_attr_read(&self) -> Read<String> {
        match &self.0 {
            DirectionPropInner::Static(Direction::Rtl) => Read::Static(String::from("rtl")),
            DirectionPropInner::Static(Direction::Ltr) => Read::Static(String::from("ltr")),
            _ => {
                let prop = self.clone();
                Read::from(memo(move || {
                    if prop.is_rtl_tracked() {
                        String::from("rtl")
                    } else {
                        String::from("ltr")
                    }
                }))
            }
        }
    }
}

impl Default for DirectionProp {
    fn default() -> Self {
        Self(DirectionPropInner::Static(Direction::Ltr))
    }
}

impl From<Direction> for DirectionProp {
    fn from(value: Direction) -> Self {
        Self(DirectionPropInner::Static(value))
    }
}

impl From<Once<Direction>> for DirectionProp {
    fn from(value: Once<Direction>) -> Self {
        Self(DirectionPropInner::Static(value.into_inner()))
    }
}

impl From<Signal<Direction>> for DirectionProp {
    fn from(signal: Signal<Direction>) -> Self {
        Self(DirectionPropInner::Signal(signal))
    }
}

impl From<Memo<Direction>> for DirectionProp {
    fn from(memo: Memo<Direction>) -> Self {
        Self(DirectionPropInner::Memo(memo))
    }
}

impl From<Read<Direction>> for DirectionProp {
    fn from(read: Read<Direction>) -> Self {
        match read {
            Read::Static(value) => Self(DirectionPropInner::Static(value)),
            Read::Once(once) => Self(DirectionPropInner::Static(once.into_inner())),
            other @ Read::Dynamic(_) => Self(DirectionPropInner::Read(other)),
        }
    }
}

impl Default for BoolProp {
    fn default() -> Self {
        Self(BoolPropInner::Static(false))
    }
}

impl From<bool> for BoolProp {
    fn from(value: bool) -> Self {
        Self(BoolPropInner::Static(value))
    }
}

impl From<Once<bool>> for BoolProp {
    fn from(value: Once<bool>) -> Self {
        Self(BoolPropInner::Static(value.into_inner()))
    }
}

impl From<Signal<bool>> for BoolProp {
    fn from(signal: Signal<bool>) -> Self {
        Self(BoolPropInner::Signal(signal))
    }
}

impl From<Memo<bool>> for BoolProp {
    fn from(memo: Memo<bool>) -> Self {
        Self(BoolPropInner::Memo(memo))
    }
}

impl From<Read<bool>> for BoolProp {
    fn from(read: Read<bool>) -> Self {
        match read {
            Read::Static(value) => Self(BoolPropInner::Static(value)),
            Read::Once(once) => Self(BoolPropInner::Static(once.into_inner())),
            other @ Read::Dynamic(_) => Self(BoolPropInner::Read(other)),
        }
    }
}

/// 布尔状态变化回调（复选框、开关与切换按钮共用）。
///
/// 在非受控提交或受控提案登记前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[derive(Clone)]
pub struct BoolChange(Rc<RefCell<dyn FnMut(bool, ChangeDetails)>>);

impl BoolChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[must_use]
    pub(crate) fn emit(&self, value: bool, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(value, details);
            true
        } else {
            false
        }
    }
}

impl<F: FnMut(bool, ChangeDetails) + 'static> From<F> for BoolChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for BoolChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BoolChange")
    }
}

/// 字符串值变化回调（单选组等字符串键控件使用）。
///
/// 在非受控提交或受控提案生效前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[derive(Clone)]
pub struct StringChange(Rc<RefCell<dyn FnMut(String, ChangeDetails)>>);

impl StringChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(String, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[must_use]
    pub(crate) fn emit(&self, value: String, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(value, details);
            true
        } else {
            false
        }
    }
}

impl<F: FnMut(String, ChangeDetails) + 'static> From<F> for StringChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for StringChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StringChange")
    }
}

type StringsChangeFn = dyn FnMut(Vec<String>, ChangeDetails);

/// 字符串集合变化回调（切换按钮组等多选键控件使用）。
///
/// 在非受控提交或受控提案生效前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[derive(Clone)]
pub struct StringsChange(Rc<RefCell<StringsChangeFn>>);

impl StringsChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[must_use]
    pub(crate) fn emit(&self, values: Vec<String>, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
            true
        } else {
            false
        }
    }
}

impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for StringsChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for StringsChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StringsChange")
    }
}

struct PtrRc<T>(Rc<T>);

impl<T> Clone for PtrRc<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> PartialEq for PtrRc<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// 绑定到当前 owner 的 `Copy` 上下文槽位：让所有显式多部件 Context 句柄像 `Signal`/`ElementRef`
/// 一样天然可按值复制，在 `view!` 兄弟闭包中可直接复用而无需手写 `.clone()`，并随 owner 自动释放。
pub(crate) struct ContextSlot<T: 'static> {
    signal: Signal<PtrRc<T>>,
}

impl<T: 'static> Copy for ContextSlot<T> {}

impl<T: 'static> Clone for ContextSlot<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> ContextSlot<T> {
    pub(crate) fn new(value: T) -> Self {
        Self::from_rc(Rc::new(value))
    }

    pub(crate) fn from_rc(value: Rc<T>) -> Self {
        Self {
            signal: signal(PtrRc(value)),
        }
    }

    pub(crate) fn get(self) -> Option<Rc<T>> {
        self.signal.try_get_once().ok().map(|ptr| ptr.0)
    }
}

struct ControllerSlotInner<T> {
    next_token: u64,
    entries: Vec<(u64, Weak<T>)>,
}

/// 令牌化弱引用控制器槽位：支持 `<Show>` 替换分支先挂后卸与失败拟议回滚，
/// 旧实例或被回滚实例的 `detach(token)` 只移除自己的令牌，绝不覆盖存活的新实例。
pub(crate) struct ControllerSlot<T> {
    inner: Rc<RefCell<ControllerSlotInner<T>>>,
}

impl<T> Clone for ControllerSlot<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T> Default for ControllerSlot<T> {
    fn default() -> Self {
        Self {
            inner: Rc::new(RefCell::new(ControllerSlotInner {
                next_token: 1,
                entries: Vec::new(),
            })),
        }
    }
}

impl<T> ControllerSlot<T> {
    pub(crate) fn attach(&self, core: &Rc<T>) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.entries.retain(|(_, w)| w.strong_count() > 0);
        let token = inner.next_token;
        inner.next_token = token.wrapping_add(1).max(1);
        inner.entries.push((token, Rc::downgrade(core)));
        token
    }

    pub(crate) fn detach(&self, token: u64) {
        let mut inner = self.inner.borrow_mut();
        inner
            .entries
            .retain(|(id, w)| *id != token && w.strong_count() > 0);
    }

    pub(crate) fn get(&self) -> Option<Rc<T>> {
        let inner = self.inner.borrow();
        inner.entries.iter().rev().find_map(|(_, w)| w.upgrade())
    }

    pub(crate) fn is_attached(&self) -> bool {
        self.get().is_some()
    }
}

/// 令牌化组成员同步宿主栈（供 `RadioGroupCore` / `ToggleGroupCore` 复用）：
/// `<Show>` 替换分支或拟议回滚时，旧容器 cleanup 只注销自己的宿主令牌，不破坏新容器的同步通道。
#[derive(Default)]
pub(crate) struct RosterSyncSlot {
    next_token: Cell<u64>,
    entries: RefCell<Vec<(u64, DeadlineRegistration, OpenObservation)>>,
}

impl RosterSyncSlot {
    pub(crate) fn register(&self, reg: DeadlineRegistration, obs: OpenObservation) -> u64 {
        let token = self.next_token.get().wrapping_add(1).max(1);
        self.next_token.set(token);
        self.entries.borrow_mut().push((token, reg, obs));
        token
    }

    pub(crate) fn unregister(&self, token: u64) {
        let removed = {
            let mut entries = self.entries.borrow_mut();
            entries
                .iter()
                .position(|(id, _, _)| *id == token)
                .map(|idx| entries.remove(idx))
        };
        if let Some((_, reg, obs)) = removed {
            reg.unregister();
            drop(obs);
        }
    }

    pub(crate) fn notify(&self) {
        if let Ok(entries) = self.entries.try_borrow()
            && let Some((_, reg, obs)) = entries.last()
        {
            let _ = obs.request();
            let _ = reg.note_schedule_changed();
        }
    }
}
