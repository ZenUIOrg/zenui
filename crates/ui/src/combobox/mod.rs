//! 可编辑组合框：输入、过滤弹层与已提交选择的组合。
//!
//! [`Combobox`] 把运行时的 `text-input` 编辑器、C04 选择模型、C03 roving
//! 与 C05 弹层栈组合成一个垂直切片：输入文本与已提交选择是两份状态，键入
//! 只过滤候选，Enter/指针选择才提交；Escape、外点与 Tab 取消未提交文本
//! （不允许自定义值时）。选项以稳定键保存，过滤只改变可见项，不按位置
//! 改写选择。
//!
//! 弹层根是唯一的 UIA List 与 Selection 容器，输入框发布 Combobox、
//! ExpandCollapse 与 Value；活动项经动态 active descendant 关联，UIA 与
//! 渲染读取同一份已提交状态。IME 组合文本只在提交后进入过滤，preedit 不会
//! 提前打开弹层或提交选择。
//!
//! ```rust,ignore
//! let text = signal(String::new());
//! let choice = signal(Vec::<String>::new());
//! view! {
//!     <Combobox
//!         label="Fruit"
//!         value={text}
//!         selected={choice}
//!         items={vec![
//!             ListEntry::option(ListOption::new("apple", "Apple")),
//!             ListEntry::option(ListOption::new("apricot", "Apricot")),
//!         ]}
//!         on_input={move |next: String| text.set(next)}
//!         on_select={move |key: Option<String>, _details| choice.set(key.into_iter().collect())}
//!         options={ComboboxOptions::new().placeholder("Pick a fruit")}
//!         handle={ComboboxHandle::new()}
//!     />
//! }
//! ```

// 组件宏展开把每个 prop 变成一个参数；组合框的输入、选择与打开回调属于
// 三个不同的状态域，合并成一个配置对象会掩盖受控来源的区别。
#![allow(clippy::too_many_arguments)]

pub(crate) mod controller;
mod options;
pub(crate) mod render;

#[cfg(test)]
mod tests;

pub use controller::ComboboxHandle;
pub use options::{
    ComboboxExternal, ComboboxFilter, ComboboxInputHandler, ComboboxMatches, ComboboxMatchesSource,
    ComboboxOpen, ComboboxOpenChange, ComboboxOptions, ComboboxSelectHandler, ComboboxText,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label};
use crate::listbox::{ListEntry, ListGroup, ListOption, ListSelection};

/// 一个可编辑组合框。
///
/// `value` 是输入文本来源；`selected` 是已提交选择（单选，至多一个稳定
/// 键），两者独立。键入只更新文本并过滤候选；Enter、指针点击与辅助技术
/// 选择提交选项，选择后文本收敛到选项标签。`on_input` 收到每次文本变化，
/// `on_select` 收到每次选择提交或清空。
///
/// `options` 控制过滤模式、自动打开阈值、自定义文本策略、清空 affordance、
/// 加载/空状态与受控打开值；字段语义（描述、错误、required、invalid、
/// read-only、disabled、提交）来自 [`ComboboxOptions`] 的字段部分。`handle`
/// 把宿主拥有的外点、焦点离开、锚点可见性与窗口生命周期路由到弹层栈。
#[component(root = ::zenui_runtime)]
pub fn Combobox(
    label: impl Into<String>,
    value: ComboboxText,
    selected: impl Into<ListSelection>,
    items: Vec<ListEntry>,
    on_input: impl Into<ComboboxInputHandler>,
    on_select: impl Into<ComboboxSelectHandler>,
    options: ComboboxOptions,
    handle: ComboboxHandle,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Combobox")?;
    let selected = selected.into();
    let on_input = on_input.into();
    let on_select = on_select.into();
    let (text, text_controlled) = resolve_text(value, &selected, &items);
    let placeholder = options.placeholder_text().to_owned();
    let filled = zenui_runtime::memo(move || !text.with(String::is_empty));
    let spec = FieldSpec::new("Combobox", label.clone(), options.field_options())
        .with_filled(FieldFlag::Memo(filled));
    let label_read = Read::Static(label);
    mount_field(spec, move |context| {
        let inner = controller::mount(
            items,
            text,
            text_controlled,
            selected,
            on_input,
            on_select,
            options,
            controller::CommitPolicy::Selection,
            label_read,
            &context,
            handle.slot(),
        )?;
        Ok(MountPlan::new(vec![render::root(
            &inner,
            &context,
            &placeholder,
        )]))
    })
}

/// 解析文本来源；非受控空文本在初始选择有已知标签时从选择派生。
fn resolve_text(
    value: ComboboxText,
    selected: &ListSelection,
    items: &[ListEntry],
) -> (zenui_runtime::Signal<String>, bool) {
    match value {
        ComboboxText::Controlled(signal) => (signal, true),
        ComboboxText::Uncontrolled(mut initial) => {
            if initial.is_empty()
                && let Some(key) = selected.initial().into_iter().next()
                && let Some(label) = entry_label(items, &key)
            {
                initial = label;
            }
            (zenui_runtime::signal(initial), false)
        }
    }
}

/// 在项描述里按稳定键查找标签；分组按同一逻辑顺序展开。
fn entry_label(items: &[ListEntry], key: &str) -> Option<String> {
    fn from_option(option: &ListOption, key: &str) -> Option<String> {
        (option.key() == key).then(|| option.label().to_owned())
    }
    fn from_group(group: &ListGroup, key: &str) -> Option<String> {
        group
            .options()
            .iter()
            .find_map(|option| from_option(option, key))
    }
    items.iter().find_map(|entry| match entry {
        ListEntry::Option(option) => from_option(option, key),
        ListEntry::Group(group) => from_group(group, key),
        ListEntry::Separator => None,
    })
}
