//! `SearchInput`：带搜索语义、清除动作与 Enter 提交的单行字段。
//!
//! 值绑定、caret/selection、IME、撤销历史、字段标签/描述/错误与表单提交
//! 全部复用 `TextField` 的编辑器与 C07 字段组合；本组件只增加三件事：
//!
//! - 搜索语义：文本输入声明 `searchbox` 角色与 `type="search"` 数据位，
//!   UIA 归入 Edit 控制类型，值来自同一个编辑器。
//! - 清除动作：值非空且字段可编辑时显示闭着眼睛的图标按钮；一次点击只
//!   产生一次值为空串的 `on_input`。非受控模式同时结算组件自己的文本，
//!   受控模式只提案，绝不写外部 signal。
//! - 提交入口：`on_search` 转发到字段的提交表单，聚焦输入时按 Enter 走
//!   运行时唯一的表单提交路径；清除按钮不提交。
//!
//! Alt 助记符来自字段选项：标签承载助记符并聚焦输入，与 `TextField`
//! 完全相同。组件没有自己的状态机、定时器或第二份文本权威。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, memo, signal};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{ClickEvent, PlanNode, keyed_attr, on_click, semantic_label, semantic_role, show};

use crate::action::icon_node;
use crate::field::{FieldContext, FieldFlag, FieldOptions};
use crate::text_field::{
    ControlDecorator, TextFieldHandler, TextFieldOptions, TextFieldValue, TextInputMode,
    TextInputSpec, mount_text_input,
};

/// `SearchInput` 的字段选项与清除按钮文本。
///
/// 字段关系、状态、助记符与提交选项与 [`TextFieldOptions`] 相同，这里逐项
/// 转发；`clear_label` 是清除按钮的辅助技术名称，默认 `Clear search`。
#[derive(Clone)]
pub struct SearchInputOptions {
    field: TextFieldOptions,
    clear_label: String,
}

impl Default for SearchInputOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchInputOptions {
    /// 没有占位文本与长度上限的选项。
    pub fn new() -> Self {
        Self {
            field: TextFieldOptions::new(),
            clear_label: String::from("Clear search"),
        }
    }

    /// 设置值空时显示的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.field = self.field.placeholder(placeholder);
        self
    }

    /// 设置单次本地编辑的最大字符数。
    #[must_use]
    pub fn max_length(mut self, max_length: usize) -> Self {
        self.field = self.field.max_length(max_length);
        self
    }

    /// 设置可见描述与 `described-by` 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.field = self.field.description(description);
        self
    }

    /// 设置无效时显示的错误文本。
    #[must_use]
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.field = self.field.error(error);
        self
    }

    /// 设置必填事实。
    #[must_use]
    pub fn required(mut self, required: impl Into<FieldFlag>) -> Self {
        self.field = self.field.required(required);
        self
    }

    /// 设置应用校验结果。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.field = self.field.invalid(invalid);
        self
    }

    /// 设置只读事实；只读时清除按钮不显示。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.field = self.field.read_only(read_only);
        self
    }

    /// 设置禁用事实；禁用时清除按钮不显示。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.field = self.field.disabled(disabled);
        self
    }

    /// 声明 Alt 助记符；标签文本承载助记符并聚焦搜索框。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.field = self.field.access_key(key);
        self
    }

    /// 设置错误实时区域的播报优先级。
    #[must_use]
    pub fn error_politeness(mut self, politeness: zenui_behavior::field::FieldPoliteness) -> Self {
        self.field = self.field.error_politeness(politeness);
        self
    }

    /// 设置 Enter 提交回调；设置后组件创建 `form`。
    #[must_use]
    pub fn on_search(mut self, handler: impl Fn() + 'static) -> Self {
        self.field = self.field.on_submit(handler);
        self
    }

    /// 清除按钮的辅助技术名称。
    #[must_use]
    pub fn clear_label(mut self, label: impl Into<String>) -> Self {
        self.clear_label = label.into();
        self
    }

    fn field_options(&self) -> &FieldOptions {
        self.field.field_options()
    }
}

impl std::fmt::Debug for SearchInputOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SearchInputOptions")
            .field("field", &self.field)
            .field("clear_label", &self.clear_label)
            .finish()
    }
}

/// 搜索字段。
///
/// `value` 与 `on_input` 的语义与 [`TextField`](crate::TextField) 相同：
/// 裸文本是组件持有的初始值，`Signal<String>` 是受控权威。清除按钮只在
/// 文本非空且字段未禁用/未只读时挂载；激活只调用一次 `on_input(String::new())`，
/// 受控模式不写外部 signal。Enter 在设置 `on_search` 后提交字段表单，
/// 必填但为空时沿用字段组合的拒绝路径。
#[component(root = ::zenui_runtime)]
pub fn SearchInput(
    label: impl Into<String>,
    value: TextFieldValue,
    on_input: TextFieldHandler,
    options: SearchInputOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    if options.clear_label.trim().is_empty() {
        return Err(MountError::Component("SearchInput"));
    }
    let (text, controlled) = match value {
        TextFieldValue::Uncontrolled(text) => (signal(text), false),
        TextFieldValue::Controlled(signal) => (signal, true),
    };
    let has_text = memo(move || !text.get().is_empty());
    let decorator = {
        let handler = on_input.clone();
        let clear_label = options.clear_label.clone();
        Box::new(move |input: PlanNode, context: FieldContext| {
            let disabled = {
                let disabled = context.disabled_memo();
                let read_only = context.read_only_memo();
                memo(move || disabled.get() || read_only.get())
            };
            let visible = memo(move || has_text.get() && !disabled.get());
            let control = context.control();
            let clear = show(
                visible,
                {
                    let handler = handler.clone();
                    let clear_label = clear_label.clone();
                    move || {
                        let handler = handler.clone();
                        let label = clear_label.clone();
                        let clear_button = crate::ui_element(
                            "button",
                            vec![
                                keyed_attr("type", AttrKey::Type, "button"),
                                semantic_label(Read::Static(label)),
                                on_click(move |_event: &mut ClickEvent| {
                                    if !controlled {
                                        text.set(String::new());
                                    }
                                    handler.call(String::new());
                                    let _ = control.focus();
                                }),
                            ],
                            *CLEAR_STYLES,
                            Vec::new(),
                            vec![icon_node("x")],
                        );
                        Ok(MountPlan::new(vec![clear_button]))
                    }
                },
                None,
            );
            Ok(crate::ui_element(
                "view",
                Vec::new(),
                *ROW_STYLES,
                Vec::new(),
                vec![input, clear],
            ))
        }) as ControlDecorator
    };
    mount_text_input(
        TextInputSpec {
            name: "SearchInput",
            label,
            text,
            controlled,
            field_options: options.field_options().clone(),
            placeholder: options.field.placeholder_text().to_owned(),
            max_length: options.field.max_length_value(),
            mode: TextInputMode::SingleLine,
            extra_attrs: vec![
                semantic_role(Role::SearchBox),
                keyed_attr("type", AttrKey::Type, "search"),
            ],
            decorate: Some(decorator),
        },
        move |next| on_input.call(next),
    )
}

static ROW_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row gap-1"));
static CLEAR_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "p-1 min-w-6 min-h-6 gap-2 rounded-sm bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
        )
    });
