//! 不推进快照 revision 的 live 通道（[`LiveProp`]、[`LiveBinding`] 与 [`LiveTarget`]）。
//!
//! ZenUI 采用单向不可变呈现快照模型（`Signal`/`Read` -> `PresentationSnapshot` ->
//! `Scene` -> 表面），没有可原地修改的宿主 DOM。凡是经由 `Signal` 绑定的呈现属性，
//! 写入时都会按增量提交推进 `PresentationSnapshot::revision()`。
//!
//! 当行为或组件只需要高频暂态（例如当前高亮键、实时拖拽位移、瞬时悬停坐标或
//! 辅助通道属性）并按需读取、向已绑定目标同步，而不希望触发快照重渲染时，使用
//! [`LiveProp`]：
//! - 写入只更新实例本地单元并推进通道自身的 `version`，绝不接触 runtime `Signal`，
//!   因此绝不推进 `PresentationSnapshot::revision()`；
//! - 值可随时通过 [`LiveProp::get`] / [`LiveProp::with`] 按需读取；
//! - 生命周期随挂载 owner（[`LiveProp::mount`] / [`LiveProp::bind_owner`]）：owner
//!   卸载时自动释放全部绑定并执行清理，之后写入一律忽略；
//! - 单个 [`LiveBinding`] 解除绑定或释放后立即停止接收后续写入，并执行释放回调。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use zenui_runtime::{MountCx, MountResult};

type WriteFn<T> = Rc<dyn Fn(&T)>;
type ReleaseFn = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

struct BindingEntry<T> {
    id: u64,
    active: Rc<Cell<bool>>,
    write: WriteFn<T>,
    release: Option<ReleaseFn>,
}

struct LivePropInner<T> {
    value: Rc<T>,
    version: u64,
    alive: bool,
    next_binding_id: u64,
    bindings: Vec<BindingEntry<T>>,
}

/// 解除单个 live 目标绑定的守卫；释放或调用 [`unbind`](Self::unbind) 后停止接收写入并运行清理。
#[must_use = "dropping a LiveBinding immediately unbinds the target and runs its release hook"]
pub struct LiveBinding {
    active: Rc<Cell<bool>>,
    unbind: Option<Box<dyn FnOnce()>>,
}

impl LiveBinding {
    fn inactive() -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
            unbind: None,
        }
    }

    /// 该绑定当前是否仍处于活动状态。
    pub fn is_active(&self) -> bool {
        self.unbind.is_some() && self.active.get()
    }

    /// 显式解除绑定并执行释放回调（若有）；之后源通道的写入不再投递到该目标。
    pub fn unbind(mut self) {
        if let Some(unbind) = self.unbind.take() {
            unbind();
        }
    }
}

impl Drop for LiveBinding {
    fn drop(&mut self) {
        if let Some(unbind) = self.unbind.take() {
            unbind();
        }
    }
}

impl fmt::Debug for LiveBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveBinding")
            .field("active", &self.is_active())
            .finish()
    }
}

/// 不触发呈现快照重渲染的实例级 live 状态通道。
///
/// `Clone` 共享同一份通道状态；在通知绑定目标期间不持有内部可变借用，绑定回调
/// 可以安全地按需调用 [`get`](Self::get)、[`with`](Self::with) 或 [`version`](Self::version)。
pub struct LiveProp<T> {
    inner: Rc<RefCell<LivePropInner<T>>>,
}

impl<T> Clone for LiveProp<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for LiveProp<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        let active_bindings = inner.bindings.iter().filter(|e| e.active.get()).count();
        f.debug_struct("LiveProp")
            .field("value", &inner.value)
            .field("version", &inner.version)
            .field("alive", &inner.alive)
            .field("bindings", &active_bindings)
            .finish()
    }
}

impl<T: 'static> LiveProp<T> {
    /// 创建一个脱离 runtime owner 的独立 live 通道（适用于纯行为模型与测试）。
    pub fn new(initial: T) -> Self {
        Self {
            inner: Rc::new(RefCell::new(LivePropInner {
                value: Rc::new(initial),
                version: 0,
                alive: true,
                next_binding_id: 1,
                bindings: Vec::new(),
            })),
        }
    }

    /// 创建并绑定到当前组件挂载 owner 的 live 通道；owner 清理时自动调用 [`dispose`](Self::dispose)。
    pub fn mount(cx: &mut MountCx<'_>, initial: T) -> MountResult<Self> {
        let prop = Self::new(initial);
        prop.bind_owner(cx)?;
        Ok(prop)
    }

    /// 把已有通道绑定到指定挂载 owner；owner 卸载时释放所有目标并拒绝后续写入。
    pub fn bind_owner(&self, cx: &mut MountCx<'_>) -> MountResult<()> {
        let prop = self.clone();
        cx.on_cleanup(move || {
            prop.dispose();
        })?;
        Ok(())
    }

    /// 通道是否仍然存活；owner 清理或调用 [`dispose`](Self::dispose) 后为 `false`。
    pub fn is_alive(&self) -> bool {
        self.inner.borrow().alive
    }

    /// 通道本地写入版本号；仅在存活且发生有效写入时单调递增。
    pub fn version(&self) -> u64 {
        self.inner.borrow().version
    }

    /// 当前活动绑定数量。
    pub fn binding_count(&self) -> usize {
        self.inner
            .borrow()
            .bindings
            .iter()
            .filter(|entry| entry.active.get())
            .count()
    }

    /// 按需借用当前值，不建立任何响应式依赖。
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let value = Rc::clone(&self.inner.borrow().value);
        f(&value)
    }

    /// 无条件替换当前值并通知所有活动绑定；通道已释放时静默返回 `false`。
    pub fn set_unchecked(&self, value: T) -> bool {
        let (_old_value, version, value_snapshot, bindings_snapshot) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.alive {
                return false;
            }
            let next = Rc::new(value);
            let old_value = std::mem::replace(&mut inner.value, Rc::clone(&next));
            inner.version = inner.version.saturating_add(1);
            let version = inner.version;
            let bindings = inner
                .bindings
                .iter()
                .filter(|entry| entry.active.get())
                .map(|entry| (entry.id, Rc::clone(&entry.write)))
                .collect::<Vec<_>>();
            (old_value, version, next, bindings)
        };
        // 先完成扇出交付，再释放旧值：即使旧值 `T::Drop` 发生 panic，全部活动绑定也已同步到新值。
        self.deliver_to_bindings(version, &value_snapshot, bindings_snapshot);
        drop(_old_value);
        true
    }

    fn deliver_to_bindings(&self, version: u64, value: &Rc<T>, bindings: Vec<(u64, WriteFn<T>)>) {
        // 投递前释放内部借用，并逐条重验通道版本与绑定存活，确保：
        // 1. 回调可安全重入 `set`/`bind`/`dispose` 或释放自身 `LiveBinding` 而绝不 panic；
        // 2. 若前一条回调重入写入了更新版本，内层扇出已完成投递，外层立即终止而不把旧值回写给后续绑定；
        // 3. 前一条回调解绑了后续绑定时，后续已解绑的目标立即跳过、不再接收写入。
        for (id, write) in bindings {
            let still_active = {
                let inner = self.inner.borrow();
                if !inner.alive || inner.version != version {
                    return;
                }
                inner
                    .bindings
                    .iter()
                    .any(|entry| entry.id == id && entry.active.get())
            };
            if still_active {
                write(value);
            }
        }
    }

    /// 绑定一个目标写入器：立即同步一次当前值，并在后续每次有效写入时同步。
    ///
    /// 返回的 [`LiveBinding`] 释放或解绑后，该目标立即停止接收写入。
    pub fn bind(&self, write: impl Fn(&T) + 'static) -> LiveBinding {
        self.bind_inner(Rc::new(write), None)
    }

    /// 绑定一个目标写入器与释放钩子：立即同步一次当前值，解绑或 owner 卸载时
    /// 恰好执行一次 `on_release`。
    pub fn bind_with_release(
        &self,
        write: impl Fn(&T) + 'static,
        on_release: impl FnOnce() + 'static,
    ) -> LiveBinding {
        let release = Rc::new(RefCell::new(
            Some(Box::new(on_release) as Box<dyn FnOnce()>),
        ));
        self.bind_inner(Rc::new(write), Some(release))
    }

    fn bind_inner(&self, write: WriteFn<T>, release: Option<ReleaseFn>) -> LiveBinding {
        let active = Rc::new(Cell::new(true));
        let (id, initial_value) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.alive {
                drop(inner);
                // 通道已停止：在借用外立即执行一次释放钩子，遵守“恰好执行一次”的清理契约。
                if let Some(slot) = release {
                    let callback = slot.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback();
                    }
                }
                return LiveBinding::inactive();
            }
            let id = inner.next_binding_id;
            inner.next_binding_id = inner.next_binding_id.saturating_add(1);
            inner.bindings.push(BindingEntry {
                id,
                active: Rc::clone(&active),
                write: Rc::clone(&write),
                release: release.clone(),
            });
            (id, Rc::clone(&inner.value))
        };
        // 先构造 `LiveBinding` 守卫再执行首次同步：若首次写入 panic，栈展开会自动
        // 清理已登记的绑定条目，避免泄漏；且此时不持有 `RefCell` 借用，允许重入。
        // 解除绑定时先置 `active = false`，并把整条 `BindingEntry` 移出可变借用后
        // 再执行释放钩子与析构 `write`，防止 `write` 捕获值的 `Drop` 重入触发借用冲突。
        let weak = Rc::downgrade(&self.inner);
        let unbind_active = Rc::clone(&active);
        let fallback_release = release;
        let binding = LiveBinding {
            active,
            unbind: Some(Box::new(move || {
                unbind_active.set(false);
                let removed = if let Some(inner_rc) = weak.upgrade()
                    && let Ok(mut inner) = inner_rc.try_borrow_mut()
                {
                    let mut removed = Vec::new();
                    let mut idx = 0;
                    while idx < inner.bindings.len() {
                        if inner.bindings[idx].id == id || !inner.bindings[idx].active.get() {
                            let entry = inner.bindings.remove(idx);
                            entry.active.set(false);
                            removed.push(entry);
                        } else {
                            idx += 1;
                        }
                    }
                    removed
                } else {
                    Vec::new()
                };
                let mut slots = Vec::with_capacity(removed.len() + 1);
                for entry in &removed {
                    if let Some(slot) = &entry.release {
                        slots.push(Rc::clone(slot));
                    }
                }
                // 即使在通道被外层只读/可变借用期间释放 `LiveBinding`（`try_borrow_mut` 返回 Err），
                // 仍保证本绑定的 `on_release` 恰好执行一次（由 `Option::take` 保证不重复）。
                if let Some(slot) = fallback_release {
                    slots.push(slot);
                }
                run_release_slots(slots);
                drop(removed);
            })),
        };
        write(&initial_value);
        binding
    }

    /// 终止通道、解除全部活动绑定并执行它们的释放钩子；之后的写入一律忽略。
    pub fn dispose(&self) {
        let drained = {
            let mut inner = self.inner.borrow_mut();
            if !inner.alive {
                return;
            }
            inner.alive = false;
            let drained = std::mem::take(&mut inner.bindings);
            for entry in &drained {
                entry.active.set(false);
            }
            drained
        };
        let slots: Vec<ReleaseFn> = drained
            .iter()
            .filter_map(|entry| entry.release.as_ref().map(Rc::clone))
            .collect();
        run_release_slots(slots);
        drop(drained);
    }
}

/// 逐一取出并执行释放钩子，隔离单条 panic 以确保剩余清理钩子全部运行，
/// 非栈展开上下文下在收尾后恢复首个 panic。
fn run_release_slots(slots: impl IntoIterator<Item = ReleaseFn>) {
    let mut first_panic = None;
    for slot in slots {
        // 先取出回调并释放 `RefMut`，防止 `on_release` 重入 drop 同一 `LiveBinding` 触发借用冲突。
        let callback = slot.borrow_mut().take();
        if let Some(callback) = callback
            && let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback))
            && first_panic.is_none()
        {
            first_panic = Some(payload);
        }
    }
    if let Some(payload) = first_panic
        && !std::thread::panicking()
    {
        std::panic::resume_unwind(payload);
    }
}

impl<T: Clone + 'static> LiveProp<T> {
    /// 按需克隆当前值，不建立响应式依赖。
    pub fn get(&self) -> T {
        let current = Rc::clone(&self.inner.borrow().value);
        (*current).clone()
    }

    /// 原地修改当前值；只有闭包返回 `true` 时才推进本地版本并通知活动绑定。
    ///
    /// 修改在借用外的暂存副本上执行：若闭包 panic、重入写入更新版本或释放通道，
    /// 不会污染已提交值与绑定视图的一致性。
    pub fn update(&self, f: impl FnOnce(&mut T) -> bool) -> bool {
        let (before_version, current) = {
            let inner = self.inner.borrow();
            if !inner.alive {
                return false;
            }
            (inner.version, Rc::clone(&inner.value))
        };
        let mut candidate = (*current).clone();
        drop(current);
        if !f(&mut candidate) {
            return false;
        }
        let (old_value, version, value_snapshot, bindings_snapshot) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.alive || inner.version != before_version {
                return false;
            }
            let next = Rc::new(candidate);
            let old_value = std::mem::replace(&mut inner.value, Rc::clone(&next));
            inner.version = inner.version.saturating_add(1);
            let version = inner.version;
            let bindings = inner
                .bindings
                .iter()
                .filter(|entry| entry.active.get())
                .map(|entry| (entry.id, Rc::clone(&entry.write)))
                .collect::<Vec<_>>();
            (old_value, version, next, bindings)
        };
        self.deliver_to_bindings(version, &value_snapshot, bindings_snapshot);
        drop(old_value);
        true
    }
}

impl<T: PartialEq + 'static> LiveProp<T> {
    /// 写入新值；与当前值相等或通道已释放时静默返回 `false`，不通知绑定也不递增版本。
    pub fn set(&self, value: T) -> bool {
        // 在借用外执行 `PartialEq` 比较，防止自定义比较重入 `LiveProp` 引发借用冲突；
        // 若比较期间版本推进，按最新已提交值重试。
        let (old_value, version, value_snapshot, bindings_snapshot) = loop {
            let (before_version, current) = {
                let inner = self.inner.borrow();
                if !inner.alive {
                    return false;
                }
                (inner.version, Rc::clone(&inner.value))
            };
            let unchanged = *current == value;
            drop(current);
            if unchanged {
                let inner = self.inner.borrow();
                if !inner.alive || inner.version == before_version {
                    return false;
                }
                continue;
            }
            let mut inner = self.inner.borrow_mut();
            if !inner.alive {
                return false;
            }
            if inner.version != before_version {
                continue;
            }
            let next = Rc::new(value);
            let old_value = std::mem::replace(&mut inner.value, Rc::clone(&next));
            inner.version = inner.version.saturating_add(1);
            let version = inner.version;
            let bindings = inner
                .bindings
                .iter()
                .filter(|entry| entry.active.get())
                .map(|entry| (entry.id, Rc::clone(&entry.write)))
                .collect::<Vec<_>>();
            break (old_value, version, next, bindings);
        };
        // 先完成扇出交付，再释放旧值：即使旧值 `T::Drop` 发生 panic，全部活动绑定也已同步到新值。
        self.deliver_to_bindings(version, &value_snapshot, bindings_snapshot);
        drop(old_value);
        true
    }
}

/// 单个通道写入 [`LiveTarget`] 的属性映射：`Some(v)` 写入属性，`None` 移除该通道的写入。
pub type LiveAttrMap = BTreeMap<String, Option<String>>;

struct LiveTargetInner {
    base: BTreeMap<String, String>,
    next_channel: u64,
    channels: Vec<(u64, BTreeMap<String, String>)>,
}

impl LiveTargetInner {
    fn effective_attr(&self, name: &str) -> Option<String> {
        // 后附着的通道优先覆盖同名属性；均未写入时回落到作者基准属性。
        for (_, attrs) in self.channels.iter().rev() {
            if let Some(value) = attrs.get(name) {
                return Some(value.clone());
            }
        }
        self.base.get(name).cloned()
    }

    fn effective_all(&self) -> BTreeMap<String, String> {
        let mut merged = self.base.clone();
        for (_, attrs) in &self.channels {
            for (k, v) in attrs {
                merged.insert(k.clone(), v.clone());
            }
        }
        merged
    }
}

/// 按通道隔离 live 属性的目标容器。
///
/// 对应 UI SDK `live.ts` 的按 channel 写入与释放语义：多个部件同时绑定同一目标时，
/// 各自拥有独立通道，互不覆盖对方的所有权；任一通道解绑或随 owner 卸载时，仅清除
/// 该通道写过的属性并自动还原底层作者属性或其余通道的值。
#[derive(Clone, Default)]
pub struct LiveTarget {
    inner: Rc<RefCell<LiveTargetInner>>,
}

impl fmt::Debug for LiveTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("LiveTarget")
            .field("effective", &inner.effective_all())
            .field("channels", &inner.channels.len())
            .finish()
    }
}

impl Default for LiveTargetInner {
    fn default() -> Self {
        Self {
            base: BTreeMap::new(),
            next_channel: 1,
            channels: Vec::new(),
        }
    }
}

impl LiveTarget {
    /// 创建一个空的 live 属性目标。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置由作者渲染提供的基准属性；通道释放时自动还原到此值。
    pub fn set_base_attr(&self, name: impl Into<String>, value: Option<String>) {
        let name = name.into();
        let mut inner = self.inner.borrow_mut();
        match value {
            Some(v) => {
                inner.base.insert(name, v);
            }
            None => {
                inner.base.remove(&name);
            }
        }
    }

    /// 按需读取某属性的当前有效值（先查活动通道，再查基准属性）。
    pub fn attr(&self, name: &str) -> Option<String> {
        self.inner.borrow().effective_attr(name)
    }

    /// 按需导出当前全部有效属性快照。
    pub fn attrs(&self) -> BTreeMap<String, String> {
        self.inner.borrow().effective_all()
    }

    /// 把一个 [`LiveProp<LiveAttrMap>`] 以独立通道附着到本目标。
    ///
    /// 解绑或源通道 owner 清理时自动移除该通道写入的全部属性，不影响其它通道与基准属性。
    pub fn attach(&self, prop: &LiveProp<LiveAttrMap>) -> LiveBinding {
        if !prop.is_alive() {
            return LiveBinding::inactive();
        }
        let channel_id = {
            let mut inner = self.inner.borrow_mut();
            let id = inner.next_channel;
            inner.next_channel = inner.next_channel.saturating_add(1);
            inner.channels.push((id, BTreeMap::new()));
            id
        };
        let write_target = self.clone();
        let release_target = self.clone();
        let binding = prop.bind_with_release(
            move |map| {
                let mut inner = write_target.inner.borrow_mut();
                if let Some((_, attrs)) =
                    inner.channels.iter_mut().find(|(id, _)| *id == channel_id)
                {
                    attrs.clear();
                    for (key, value) in map {
                        if let Some(v) = value {
                            attrs.insert(key.clone(), v.clone());
                        }
                    }
                }
            },
            move || {
                let mut inner = release_target.inner.borrow_mut();
                inner.channels.retain(|(id, _)| *id != channel_id);
            },
        );
        if !binding.is_active() {
            let mut inner = self.inner.borrow_mut();
            inner.channels.retain(|(id, _)| *id != channel_id);
        }
        binding
    }
}
