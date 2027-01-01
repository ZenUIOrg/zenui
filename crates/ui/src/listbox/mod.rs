//! 可复用的 listbox 列表组件。
//!
//! [`Listbox`] 把 C04 选择模型、C03 roving/typeahead 与滚动显露组合成一张
//! 内联列表：单选/多选、active 与 selected 分离、范围与全选、禁用跳过、
//! 分组标签与分隔线都来自同一份已提交状态。选项以稳定键保存，选择值在
//! 项重排或过滤后仍按原键保留；受控值以父级 signal 为权威。
//!
//! 列表元素是 UIA List 与唯一 Selection 容器，选项是它的直接子级
//! ListItem；`selected`、`multi-selectable` 与每个选项的 `selected` 状态
//! 由同一份选择模型投影。键盘矩阵：方向键/Home/End/PageUp/PageDown 移动
//! active（Shift 在多选下扩展范围），Space/Enter 激活，Ctrl+A 全选，
//! 可打印字符 typeahead；禁用项被所有移动、typeahead 与手势跳过。
//!
//! ```rust,ignore
//! let tags = signal(vec!["rust".to_owned()]);
//! view! {
//!     <Listbox
//!         items={vec![
//!             ListEntry::option(ListOption::new("rust", "Rust")),
//!             ListEntry::separator(),
//!             ListEntry::option(ListOption::new("go", "Go").disabled(true)),
//!         ]}
//!         selected={tags}
//!         label="Languages"
//!         options={ListboxOptions::new().multiple(true)}
//!         on_change={move |keys: Vec<String>, _details: ChangeDetails| tags.set(keys)}
//!     />
//! }
//! ```

pub(crate) mod controller;
mod entry;
mod options;
mod render;

pub use entry::{ListEntry, ListGroup, ListOption};
pub use options::{ListSelection, ListSelectionChange, ListboxOptions};

#[allow(unused_imports)]
pub(crate) use controller::{Hooks, ListboxInner};
#[allow(unused_imports)]
pub(crate) use render::{
    content, group_label_node, list_attrs, max_height, panel_styles, row_styles, separator_node,
    status_styles,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

/// 一张内联 listbox。
///
/// `label` 是列表的辅助技术名称；`selected` 同时接受非受控初值与
/// `Signal<Vec<String>>` 受控值。单选模式下初值至多一个键，空列表显示
/// [`ListboxOptions::empty_text`]。`options.max_height` 让列表元素自身成为
/// 滚动容器；选中项移动时列表请求把它显露到视口内。
#[component(root = ::zenui_runtime)]
pub fn Listbox(
    items: Vec<ListEntry>,
    selected: impl Into<ListSelection>,
    label: impl Into<Read<String>>,
    options: ListboxOptions,
    on_change: impl Into<ListSelectionChange>,
) -> MountResult<MountPlan> {
    let selected = selected.into();
    let label = label.into();
    let on_change = on_change.into();
    let inner = controller::mount(items, selected, label, options, on_change)?;
    Ok(MountPlan::new(vec![render::standalone(&inner)]))
}
