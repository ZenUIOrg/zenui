//! 按钮式 select 组件：trigger + 锚定 listbox 弹层。
//!
//! [`Select`] 复用 [`Listbox`](crate::listbox::Listbox) 的选择、roving、
//! typeahead 与分组语义，并在外层组合 C05 弹层栈：trigger 上发布
//! `combobox`、展开状态、`controls` 关系与值文本；弹层是 List 选择容器。
//! 打开值可非受控或受控；单选激活后关闭，多选保持打开并显示摘要。
//!
//! Escape 与显式关闭按 `FocusRestore::Trigger` 把焦点还给 trigger；外点、
//! 焦点离开与生命周期原因不恢复。宿主拥有的外点、焦点与锚点可见性经
//! [`SelectHandle`] 送入，组件不读取场景几何。
//!
//! ```rust,ignore
//! let choice = signal(vec!["pro".to_owned()]);
//! view! {
//!     <Select
//!         items={vec![
//!             ListEntry::option(ListOption::new("free", "Free")),
//!             ListEntry::option(ListOption::new("pro", "Pro")),
//!         ]}
//!         selected={choice}
//!         label="Plan"
//!         on_change={move |keys: Vec<String>, _details: ChangeDetails| choice.set(keys)}
//!         options={SelectOptions::new().placeholder("Choose a plan")}
//!         handle={SelectHandle::new()}
//!     />
//! }
//! ```

mod controller;
mod options;
mod render;

pub use controller::SelectHandle;
pub use options::{SelectOpen, SelectOpenChange, SelectOptions};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

use crate::listbox::{ListEntry, ListSelection, ListSelectionChange};

/// 一个按钮式 select。
///
/// `selected` 同时接受非受控初值与 `Signal<Vec<String>>` 受控值；单选模式
/// 下至多一个键。`handle` 把宿主拥有的外点、焦点离开、锚点可见性与窗口
/// 生命周期路由到同一个弹层栈；不接句柄时这些关闭来源不可达，Escape、
/// trigger 与选择激活仍照常工作。
#[component(root = ::zenui_runtime)]
pub fn Select(
    items: Vec<ListEntry>,
    selected: impl Into<ListSelection>,
    label: impl Into<Read<String>>,
    on_change: impl Into<ListSelectionChange>,
    options: SelectOptions,
    handle: SelectHandle,
) -> MountResult<MountPlan> {
    let label = label.into();
    let trigger_label = label.clone();
    let placeholder = options.placeholder.clone();
    let inner = controller::mount(
        items,
        selected.into(),
        label,
        on_change.into(),
        options,
        &handle,
    )?;
    Ok(MountPlan::new(vec![render::root(
        &inner,
        trigger_label,
        placeholder,
    )]))
}
