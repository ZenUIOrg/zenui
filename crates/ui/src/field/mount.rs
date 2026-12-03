//! 字段组合的挂载：目标引用、C07 状态派生、错误实时区域与可选表单。
//!
//! 字段行为仍然是有效性的唯一来源：每次读取投影时用 C07 的过渡函数从当前
//! 事实派生 [`FieldState`]，组件不复制“必填且空”规则。关系目标、状态属性
//! 与错误区域都从同一份引用和投影生成，因此标签、描述、无效语义与实时
//! 区域不会互相漂移。
//!
//! 只有配置了提交回调时组件才创建 `form`：Enter 仍走运行时唯一的表单提交
//! 路径，组件不叠加第二条 Enter→提交。拒绝时把状态改成“已提交尝试”，让
//! 必填空值进入无效并显露错误；接受时调用应用回调。

use zenui_behavior::field::{
    EnterPolicy, Field as FieldBehavior, FieldEvent, FieldPoliteness, FieldState, FieldTargets,
    FieldValueState, FormEntry, FormEvent, FormModel, FormOutcome,
};
use zenui_behavior::kernel::Behavior;
use zenui_runtime::{
    ElementRef, Memo, MountError, MountPlan, MountResult, Read, Signal, element_ref, memo,
    mount_cx, signal,
};
use zenui_style::Color;
use zenui_style::token::ColorToken;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Attr, ClickEvent, PlanNode, SubmitEvent, keyed_attr, on_click, semantic_relation,
    semantic_role, semantic_state, show, style_border_color, style_color, styled_element,
    styled_element_with_ref,
};

use super::options::{FieldContext, FieldFlag, FieldSubmitHandler};
pub(crate) use super::styles::CONTROL_CLASSES;
use super::styles::{control_styles, description_styles, error_styles, label_styles, root_styles};
use crate::form::{FormField, FormFieldRegistration};

/// 字段组合的挂载输入；由组件从公开选项构造。
pub(crate) struct FieldSpec {
    /// 组件名；挂载错误的标签。
    pub(crate) name: &'static str,
    /// 可见标签；空字符串表示没有标签。
    pub(crate) label: String,
    /// 可见描述；空字符串表示没有描述。
    pub(crate) description: String,
    /// 无效时的错误文本；空字符串表示没有实时区域。
    pub(crate) error: String,
    /// 助记符字符。
    pub(crate) access_key: Option<char>,
    /// 错误实时区域的播报优先级。
    pub(crate) politeness: FieldPoliteness,
    /// 必填事实。
    pub(crate) required: FieldFlag,
    /// 应用报告的校验失败。
    pub(crate) invalid: FieldFlag,
    /// 只读事实。
    pub(crate) read_only: FieldFlag,
    /// 禁用事实。
    pub(crate) disabled: FieldFlag,
    /// 值是否已填写。
    pub(crate) filled: FieldFlag,
    /// 单字段提交入口。
    pub(crate) on_submit: Option<FieldSubmitHandler>,
    /// 父表单的字段登记句柄；没有登记时为 `None`。
    pub(crate) form_field: Option<FormField>,
    /// 该字段在父表单里的 Enter 策略。
    pub(crate) enter: EnterPolicy,
}

impl FieldSpec {
    pub(crate) fn new(
        name: &'static str,
        label: String,
        options: &super::options::FieldOptions,
    ) -> Self {
        Self {
            name,
            label,
            description: options.description_text().to_owned(),
            error: options.error_text().to_owned(),
            access_key: options.access_key_value(),
            politeness: options.politeness(),
            required: options.required_flag().clone(),
            invalid: options.invalid_flag().clone(),
            read_only: options.read_only_flag().clone(),
            disabled: options.disabled_flag().clone(),
            filled: options.filled_flag().clone(),
            on_submit: options.submit_handler().cloned(),
            form_field: options.form_field_handle().cloned(),
            enter: EnterPolicy::Submit,
        }
    }

    /// 用控件自己的“值是否已填写”事实替换选项默认值。
    pub(crate) fn with_filled(mut self, filled: FieldFlag) -> Self {
        self.filled = filled;
        self
    }

    /// 设置字段在父表单里的 Enter 策略；多行编辑器使用 `Ignore`。
    pub(crate) fn with_enter_policy(mut self, enter: EnterPolicy) -> Self {
        self.enter = enter;
        self
    }

    /// 用控件自己派生的无效事实替换选项默认值。
    pub(crate) fn with_invalid(mut self, invalid: FieldFlag) -> Self {
        self.invalid = invalid;
        self
    }

    /// 应用没有配置错误文本时使用控件自己的默认文本。
    pub(crate) fn with_error_fallback(mut self, error: String) -> Self {
        if self.error.is_empty() {
            self.error = error;
        }
        self
    }
}

/// 一次派生得到的字段投影；状态本身由 C07 行为给出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FieldProjection {
    state: FieldState,
}

impl FieldProjection {
    pub(crate) const fn state(self) -> FieldState {
        self.state
    }
}

/// C07 状态派生的输入事实。
struct StateInputs {
    control: ElementRef,
    targets: FieldTargets<ElementRef>,
    required: FieldFlag,
    invalid: FieldFlag,
    read_only: FieldFlag,
    disabled: FieldFlag,
    filled: FieldFlag,
}

impl StateInputs {
    /// 由当前事实派生字段状态；`attempted` 为真时再应用一次提交尝试。
    fn derive(&self, attempted: bool) -> FieldState {
        // 目标全部是组件自己创建的不同引用，`Field::new` 的重复目标检查
        // 在结构上不可能失败；失败只会在组件改坏目标构造方式时出现。
        let behavior = FieldBehavior::new(self.control, self.targets.clone())
            .expect("field targets are distinct element references")
            .required(self.required.value_or(false))
            .disabled(self.disabled.value_or(true))
            .read_only(self.read_only.value_or(true))
            .value(if self.filled.value_or(true) {
                FieldValueState::Filled
            } else {
                FieldValueState::Empty
            })
            .invalid(self.invalid.value_or(false));
        let state = behavior.initial_state();
        if attempted {
            behavior
                .transition(&state, FieldEvent::SubmitAttempt)
                .next_state()
                .copied()
                .unwrap_or(state)
        } else {
            state
        }
    }
}

/// 挂载一个字段组合。
///
/// `control` 在 setup 中运行一次，必须用 `ref` 绑定 `context.control()`，
/// 并把 context 的关系与状态读源绑定到控件。返回的计划放在标签/描述之后、
/// 错误区域之前。
pub(crate) fn mount_field(
    spec: FieldSpec,
    control: impl FnOnce(FieldContext) -> MountResult<MountPlan>,
) -> MountResult<MountPlan> {
    validate_access_key(spec.access_key, spec.name)?;
    let label_ref = element_ref();
    let description_ref = element_ref();
    let error_ref = element_ref();
    let control_ref = element_ref();
    let attempted = signal(false);
    let state = StateInputs {
        control: control_ref,
        targets: FieldTargets::new()
            .label(label_ref)
            .description(description_ref)
            .error(error_ref),
        required: spec.required.clone(),
        invalid: spec.invalid.clone(),
        read_only: spec.read_only.clone(),
        disabled: spec.disabled.clone(),
        filled: spec.filled.clone(),
    };
    let projection = {
        let state = StateInputs {
            control: state.control,
            targets: state.targets.clone(),
            required: state.required.clone(),
            invalid: state.invalid.clone(),
            read_only: state.read_only.clone(),
            disabled: state.disabled.clone(),
            filled: state.filled.clone(),
        };
        memo(move || FieldProjection {
            state: state.derive(attempted.get()),
        })
    };
    // 父表单登记只保存字段自己的投影读取入口：必填、无效、值与禁用仍在
    // C07 派生里，表单不复制第二份状态。登记在控件挂载之前完成，因此父表单
    // 提交时一定能看到本字段。
    if let Some(field) = spec.form_field.clone() {
        let key = field.key().to_owned();
        let entry_key = key.clone();
        let enter = spec.enter;
        let entry = std::rc::Rc::new(move || {
            FormEntry::from_field(entry_key.clone(), &projection.get().state()).enter_policy(enter)
        });
        let attempt = std::rc::Rc::new(move || attempted.set(true));
        let reset = std::rc::Rc::new(move || attempted.set(false));
        let token = field.attach(FormFieldRegistration {
            key,
            label: spec.label.clone(),
            entry,
            attempt,
            reset,
            focus: control_ref,
        })?;
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || field.detach(&token))?;
    }
    let required = memo(move || projection.get().state.required());
    let invalid = memo(move || projection.get().state.is_invalid());
    let read_only = memo(move || projection.get().state.is_read_only());
    let disabled = memo(move || projection.get().state.is_disabled());
    let has_description = !spec.description.is_empty();
    // 纯空白标签不提供可读名称，按“没有标签”处理；首尾空白在非空标签
    // 中原样保留。
    let has_label = !spec.label.trim().is_empty();
    let has_error = !spec.error.is_empty();
    let error_visible = memo(move || has_error && projection.get().state.is_invalid());
    let context = FieldContext {
        control: control_ref,
        label: label_ref,
        description: description_ref,
        required,
        invalid,
        read_only,
        disabled,
        access_key: spec.access_key,
    };
    let control_plan = control(context)?;
    let mut children = Vec::with_capacity(4);
    if has_label {
        children.push(label_node(
            &spec.label,
            label_ref,
            control_ref,
            spec.access_key,
            disabled,
        ));
    }
    if has_description {
        children.push(description_node(&spec.description, description_ref));
    }
    children.push(PlanNode::Children(zenui_view::Children::from(move || {
        Ok(control_plan)
    })));
    if has_error {
        children.push(error_node(
            spec.error,
            error_ref,
            spec.politeness,
            error_visible,
        ));
    }
    let root = if let Some(submit) = spec.on_submit {
        let handler = submit_handler(projection, attempted, control_ref, submit);
        styled_element(
            "form",
            vec![zenui_view::on_submit(handler)],
            root_styles(),
            Vec::new(),
            children,
        )
    } else {
        styled_element("view", Vec::new(), root_styles(), Vec::new(), children)
    };
    Ok(MountPlan::new(vec![root]))
}

/// 控件共享的关系、状态与禁用绑定。
pub(crate) fn control_attrs(context: &FieldContext) -> Vec<Attr> {
    let mut attrs = Vec::with_capacity(8);
    attrs.push(semantic_relation(AttrKey::LabelledBy, context.label()));
    // 描述缺失时目标引用仍未绑定，runtime 按“未挂载目标”跳过关系；
    // 无条件绑定让任意控件不必在编译期区分字段是否带描述。
    attrs.push(semantic_relation(
        AttrKey::DescribedBy,
        context.description(),
    ));
    attrs.push(semantic_state(AttrKey::Required, context.required()));
    attrs.push(semantic_state(AttrKey::Invalid, context.invalid()));
    attrs.push(semantic_state(AttrKey::ReadOnly, context.read_only()));
    attrs.push(keyed_attr(
        "disabled",
        AttrKey::Disabled,
        context.disabled(),
    ));
    attrs
}

/// 无效时把控件边框切换到破坏性颜色 token。
pub(crate) fn control_inline_styles(context: &FieldContext) -> Vec<zenui_view::InlineStyle> {
    let invalid = context.invalid_memo();
    let border = memo(move || {
        if invalid.get() {
            Color::Token(ColorToken::Destructive)
        } else {
            Color::Token(ColorToken::Border)
        }
    });
    vec![style_border_color(border)]
}

/// 带字段关系与状态的文本输入控件计划。
pub(crate) fn text_input_plan(
    context: &FieldContext,
    mut attrs: Vec<Attr>,
    children: Vec<PlanNode>,
) -> PlanNode {
    attrs.extend(control_attrs(context));
    styled_element_with_ref(
        "text-input",
        context.control(),
        attrs,
        control_styles(),
        control_inline_styles(context),
        children,
    )
}

fn label_node(
    text: &str,
    label_ref: ElementRef,
    control_ref: ElementRef,
    access_key: Option<char>,
    disabled: Memo<bool>,
) -> PlanNode {
    let mut attrs = vec![
        keyed_attr("disabled", AttrKey::Disabled, Read::<bool>::from(disabled)),
        on_click(move |_event: &mut ClickEvent| {
            // 标签点击（含 Alt 助记符的 click 激活）把焦点交给控件；控件
            // 禁用时标签自身也被禁用，事件不会到达这里。
            let _ = control_ref.focus();
        }),
    ];
    if let Some(key) = access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::<String>::Static(key.to_string()),
        ));
    }
    styled_element_with_ref(
        "text",
        label_ref,
        attrs,
        label_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(text.to_owned()))],
    )
}

fn description_node(text: &str, description_ref: ElementRef) -> PlanNode {
    styled_element_with_ref(
        "text",
        description_ref,
        Vec::new(),
        description_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(text.to_owned()))],
    )
}

fn error_node(
    text: String,
    error_ref: ElementRef,
    politeness: FieldPoliteness,
    visible: Memo<bool>,
) -> PlanNode {
    let role = match politeness {
        FieldPoliteness::Polite => Role::Status,
        FieldPoliteness::Assertive => Role::Alert,
    };
    show(
        visible,
        move || {
            let text = text.clone();
            let attrs = vec![semantic_role(role)];
            Ok(MountPlan::new(vec![styled_element_with_ref(
                "text",
                error_ref,
                attrs,
                error_styles(),
                vec![style_color(Read::Static(Color::Token(
                    ColorToken::Destructive,
                )))],
                vec![PlanNode::Text(Read::Static(text))],
            )]))
        },
        None,
    )
}

fn submit_handler(
    projection: Memo<FieldProjection>,
    attempted: Signal<bool>,
    control: ElementRef,
    submit: FieldSubmitHandler,
) -> impl FnMut(&mut SubmitEvent) + 'static {
    move |_event: &mut SubmitEvent| {
        // 表单模型只读取当前字段摘要：拒绝时让必填空值在字段上变成可见
        // 错误，并把焦点送回控件；接受时才调用应用回调。
        let state = projection.get().state();
        let entry = FormEntry::from_field((), &state);
        let form = FormModel::with_entries([entry]);
        match form.apply(FormEvent::Submit) {
            FormOutcome::Submitted { .. } => submit.call(),
            FormOutcome::Rejected { .. } => {
                attempted.set(true);
                let _ = control.focus();
            }
            _ => {}
        }
    }
}

/// 校验助记符：单个非空白字符。
pub(crate) fn validate_access_key(key: Option<char>, name: &'static str) -> MountResult<()> {
    match key {
        Some(key) if key.is_whitespace() => Err(MountError::Component(name)),
        _ => Ok(()),
    }
}

/// 校验可见标签：字段组件的可访问名称不能为空。
pub(crate) fn require_label(label: &str, name: &'static str) -> MountResult<()> {
    if label.trim().is_empty() {
        Err(MountError::Component(name))
    } else {
        Ok(())
    }
}
