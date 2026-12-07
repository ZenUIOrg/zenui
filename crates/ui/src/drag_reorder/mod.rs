//! 拖拽重排列表组件。
//!
//! `DragReorder` 把 C06 的共享指针拖拽行为组合成一张可重排的单选列表：
//! 手柄（或整行）按下即捕获指针，位移按显式行高换算成目标下标，拖拽期间
//! 以“实时重排预览 + 零高度落点指示”表达结果；抬起只提交一次完整键序列，
//! 取消只丢弃预览。键盘用方向键移动焦点、Ctrl+方向键移动焦点项、Home/End
//! 跳到首尾、Space/Enter 选择，覆盖指针的每一种操作。
//!
//! ```rust,ignore
//! let order = signal(vec!["draft".to_owned(), "review".to_owned(), "done".to_owned()]);
//! let selected = signal(None::<String>);
//! view! {
//!     <DragReorder
//!         items={vec![
//!             ReorderItem::new("draft", "Draft"),
//!             ReorderItem::new("review", "In review"),
//!             ReorderItem::new("done", "Done"),
//!         ]}
//!         order={order}
//!         selected={selected}
//!         label="Workflow steps"
//!         on_reorder={move |next: Vec<String>, _details| order.set(next)}
//!         on_select={move |key: Option<String>, _details| selected.set(key)}
//!         options={DragReorderOptions::new().max_height(px(240.0))}
//!     />
//! }
//! ```

mod adapter;
mod model;
mod mount;
mod props;

#[cfg(test)]
mod tests;

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use mount::mount_reorder;

pub use props::{
    DragReorderOptions, ReorderHandler, ReorderItem, ReorderOrder, ReorderSelection,
    ReorderSelectionHandler,
};

/// 可拖拽重排的单选列表。
///
/// `items` 声明稳定键、显示标签与禁用标记；键在整张列表里唯一，是顺序、
/// 选择与回调使用的业务身份。`order` 是键序列：传 `Vec<String>`（或
/// `Vec<&str>`、`[&str; N]`）时组件持有本地顺序，传 `Signal<Vec<String>>`
/// 或 `Memo<Vec<String>>` 时外部读源是唯一权威。未知键被忽略、缺少的项按
/// `items` 顺序补到末尾，因此受控值总能收敛到合法排列。
///
/// 列表是 UIA List，行是 ListItem 并发布选中、禁用与拖拽高亮状态；当前
/// provider 没有 UIA DragPattern 或拖拽光标属性，拖拽与键盘移动是组件的
/// 输入契约，辅助技术通过顺序变化与 `on_reorder` 观察结果。禁用项不能被
/// 抓取、聚焦或选中，其它项可以越过它移动。
///
/// 指针拖拽默认从渲染出的手柄开始；`DragReorderOptions::handle(false)` 让
/// 整行成为拖拽目标，此时未达阈值的按下仍是点击候选。拖拽期间显示实时
/// 重排预览与落点指示条，不绘制跟随指针的浮层幽灵：组件层没有像素定位原语。
///
/// # Errors
///
/// 空 `label`、空键/标签、重复键或非法几何选项返回
/// [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn DragReorder(
    items: Vec<ReorderItem>,
    order: ReorderOrder,
    selected: ReorderSelection,
    label: impl Into<String>,
    on_reorder: ReorderHandler,
    on_select: ReorderSelectionHandler,
    options: DragReorderOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("DragReorder"));
    }
    mount_reorder(
        items, order, selected, label, on_reorder, on_select, options,
    )
}
