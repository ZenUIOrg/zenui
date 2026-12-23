//! `Pagination`：当前页、总页数、兄弟页数与边界夹取。
//!
//! 页面模型是纯函数：当前页先夹到 `1..=max(1, total_pages)`，槽位窗口只
//! 由兄弟页数决定，首页、末页与当前页始终可见，中间页以省略号折叠。零页
//! 等价于一页空页；`total_pages` 在挂载时固定。
//!
//! 四个方向控件与页码按钮都经 C02 可按下行为激活：指针按下聚焦、抬起在
//! 目标外取消，Enter/Space 激活一次，禁用控件拒绝全部路径。当前页按钮
//! 声明 `selected`，分页根因此暴露 Selection 容器与 SelectionItem；页码与
//! 首末页在边界处禁用。`compact()` 只保留首/上/摘要/下/末，省略页码按钮
//! 与 Selection 语义。

mod adapter;
mod math;
mod styles;

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read, Signal};

use crate::control::BoolProp;

/// 当前页的来源。
///
/// 裸 `usize` 构造非受控值（组件提交边界夹取后的页码）；`Signal<usize>`
/// 构造受控值（父级是唯一权威，组件只经 `on_change` 提案）。越界值按
/// `1..=max(1, total_pages)` 夹取后显示与导航。
#[derive(Clone)]
pub struct PaginationCurrent {
    source: PaginationCurrentSource,
}

#[derive(Clone)]
enum PaginationCurrentSource {
    Uncontrolled(usize),
    Controlled(Signal<usize>),
}

impl PaginationCurrent {
    fn source(&self) -> PaginationCurrentSource {
        self.source.clone()
    }
}

impl From<usize> for PaginationCurrent {
    fn from(page: usize) -> Self {
        Self {
            source: PaginationCurrentSource::Uncontrolled(page),
        }
    }
}

impl From<Signal<usize>> for PaginationCurrent {
    fn from(signal: Signal<usize>) -> Self {
        Self {
            source: PaginationCurrentSource::Controlled(signal),
        }
    }
}

/// 页码变化回调：每次边界内导航收到一次目标页码（1 基）与这次变化的详情。
///
/// 回调先于非受控值的提交：`details.cancel()` 保留当前页。受控模式只回调
/// 提案，由父级决定是否写入 signal；取消只撤回这一次提案，同一请求可以
/// 再次提出。点击当前页、在边界继续前进或后退都不产生回调。
///
/// `details.reason()` 是 UI SDK `PaginationPageChangeReason` 的子集：页码按钮
/// 是 `ItemPress`，首/上/下/末控件分别是 `FirstPress`、`PreviousPress`、
/// `NextPress`、`LastPress`。参考实现的 `imperative` 只由控制器产生；ZenUI
/// 分页没有控制器，因此没有产生者。`details.source()` 由内核的
/// `resolve_source` 从路由输入事实推出。
#[derive(Clone)]
pub struct PaginationHandler(Rc<RefCell<dyn FnMut(usize, ChangeDetails)>>);

impl PaginationHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(usize, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, page: usize, details: ChangeDetails) {
        (self.0.borrow_mut())(page, details);
    }
}

impl<F: FnMut(usize, ChangeDetails) + 'static> From<F> for PaginationHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for PaginationHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PaginationHandler")
    }
}

/// 分页配置。
///
/// 默认两侧各一个兄弟页、完整页码模式、启用。
#[derive(Clone, Debug)]
pub struct PaginationOptions {
    siblings: usize,
    compact: bool,
    disabled: BoolProp,
}

impl PaginationOptions {
    /// 兄弟页数 1、完整模式、启用。
    pub fn new() -> Self {
        Self {
            siblings: 1,
            compact: false,
            disabled: BoolProp::default(),
        }
    }

    /// 设置当前页两侧保留的兄弟页数；槽位预算为 `2 * siblings + 5`。
    #[must_use]
    pub fn siblings(mut self, siblings: usize) -> Self {
        self.siblings = siblings;
        self
    }

    /// 只显示首/上/摘要/下/末；省略页码按钮与 Selection 语义。
    #[must_use]
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// 禁用全部分页控件；指针、键盘与辅助技术都不产生页码变化。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    pub(crate) fn siblings_value(&self) -> usize {
        self.siblings
    }

    pub(crate) fn compact_value(&self) -> bool {
        self.compact
    }

    pub(crate) fn disabled_source(&self) -> BoolProp {
        self.disabled.clone()
    }
}

impl Default for PaginationOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 页码导航。
///
/// `total_pages` 为零时按一页空页处理；当前页越界按边界夹取。首/上/下/末
/// 控件在边界处禁用且不可聚焦。当前页按钮声明 `selected` 并提供 UIA
/// SelectionItem；分页根是 `role=group`，名称来自 `label`。`on_change`
/// 接收目标页与 [`ChangeDetails`]，先于非受控值的提交运行。
///
/// ```rust,ignore
/// let page = signal(1_usize);
/// view! {
///     <Pagination
///         current={page}
///         total-pages={12}
///         label="Results"
///         on_change={move |next: usize, _details: ChangeDetails| page.set(next)}
///         options={PaginationOptions::new()}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Pagination(
    current: impl Into<PaginationCurrent>,
    total_pages: usize,
    label: impl Into<Read<String>>,
    on_change: impl Into<PaginationHandler>,
    options: PaginationOptions,
) -> MountResult<MountPlan> {
    adapter::mount_pagination(
        current.into().source(),
        total_pages,
        label.into(),
        on_change.into(),
        options,
    )
}

#[cfg(test)]
mod tests;
