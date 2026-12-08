//! 自动完成：自由文本输入与建议列表。
//!
//! [`Autocomplete`] 与[`Combobox`](crate::combobox::Combobox)共享编辑器、
//! 过滤视图、C03 roving 与 C05 弹层栈，但语义不同：文本始终是自由文本，
//! 建议只是候选；Enter 采纳 active 建议并把文本替换为建议标签，Escape、
//! 外点与 Tab 只关闭列表，从不回退文本。没有独立的已提交选择值，也不发布
//! 选项选中语义。
//!
//! 提交策略：建议列表打开时 Enter 由组件消费——有 active 建议则采纳，没有
//! 则只关闭；弹层关闭时 Enter 走运行时表单提交路径。IME 组合只在提交后
//! 过滤，preedit 不打开列表。
//!
//! ```rust,ignore
//! let query = signal(String::new());
//! view! {
//!     <Autocomplete
//!         label="Search"
//!         value={query}
//!         items={vec![
//!             ListEntry::option(ListOption::new("rust", "Rust")),
//!             ListEntry::option(ListOption::new("ruby", "Ruby")),
//!         ]}
//!         on_input={move |next: String| query.set(next)}
//!         on_select={|key: String, _details: ChangeDetails| { let _ = key; }}
//!         options={AutocompleteOptions::new().placeholder("Search languages")}
//!         handle={AutocompleteHandle::new()}
//!     />
//! }
//! ```

mod options;

pub use options::{AutocompleteHandle, AutocompleteOptions, AutocompleteSelectHandler};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

use crate::combobox::controller::{CommitPolicy, mount};
use crate::combobox::render;
use crate::combobox::{ComboboxInputHandler, ComboboxSelectHandler, ComboboxText};
use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label};
use crate::listbox::{ListEntry, ListSelection};

/// 一个自由文本自动完成。
///
/// `value` 是输入文本来源；建议来自 `items` 与 [`AutocompleteOptions`] 的
/// 过滤配置。`on_input` 收到每次文本变化；`on_select` 只在用户采纳建议时
/// 收到稳定项键。`handle` 路由宿主拥有的外点、焦点离开、锚点可见性与窗口
/// 生命周期。
#[component(root = ::zenui_runtime)]
pub fn Autocomplete(
    label: impl Into<String>,
    value: ComboboxText,
    items: Vec<ListEntry>,
    on_input: impl Into<ComboboxInputHandler>,
    on_select: impl Into<AutocompleteSelectHandler>,
    options: AutocompleteOptions,
    handle: AutocompleteHandle,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Autocomplete")?;
    let on_input = on_input.into();
    let on_select = on_select.into();
    let (text, text_controlled) = match value {
        ComboboxText::Controlled(signal) => (signal, true),
        ComboboxText::Uncontrolled(initial) => (zenui_runtime::signal(initial), false),
    };
    let core = options.core;
    let placeholder = core.placeholder_text().to_owned();
    let filled = zenui_runtime::memo(move || !text.get().is_empty());
    let spec = FieldSpec::new("Autocomplete", label.clone(), core.field_options())
        .with_filled(FieldFlag::Memo(filled));
    let label_read = Read::Static(label);
    mount_field(spec, move |context| {
        let select = {
            let handler = on_select.clone();
            ComboboxSelectHandler::new(
                move |key: Option<String>, details: zenui_behavior::kernel::ChangeDetails| {
                    if let Some(key) = key {
                        handler.call(key, details);
                    }
                },
            )
        };
        let inner = mount(
            items,
            text,
            text_controlled,
            ListSelection::from(Vec::<String>::new()),
            on_input,
            select,
            core,
            CommitPolicy::Text,
            label_read,
            &context,
            &handle.slot,
        )?;
        Ok(MountPlan::new(vec![render::root(
            &inner,
            &context,
            &placeholder,
        )]))
    })
}
