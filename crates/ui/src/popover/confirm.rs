//! `Popconfirm`：popover 与确认/取消动作的组合。
//!
//! 结构复用 [`mount_popover`](super::mount::mount_popover)：触发器、dismiss
//! 层、锚定与 Escape 顺序都来自同一个控制器。面板发布 `alertdialog` 角色，
//! 打开时聚焦默认动作（破坏性操作聚焦取消），确认或取消关闭后焦点回到
//! 触发器。危险变体只改变确认按钮的主题颜色 token。

use std::fmt;
use std::rc::Rc;
use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{ChildrenFactory, ClickEvent, MountPlan, MountResult, Read, element_ref};
use zenui_style::vocabulary::Role;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, on_click, semantic_label, styled_element, styled_element_with_ref};

use super::PopoverController;
use super::mount::{PopoverSpec, mount_popover};

const MESSAGE_CLASSES: &str = "text-sm text-default";
const ACTIONS_CLASSES: &str = "flex flex-row justify-between gap-2";
const CANCEL_CLASSES: &str = "px-2 py-1 rounded-sm bg-control text-default border-0 hover:bg-control-hover focus-visible:ring";
const CONFIRM_CLASSES: &str =
    "px-2 py-1 rounded-sm bg-accent text-inverse border-0 hover:bg-accent-hover focus-visible:ring";
const CONFIRM_DANGER_CLASSES: &str =
    "px-2 py-1 rounded-sm bg-danger text-inverse border-0 hover:bg-danger-hover focus-visible:ring";

static MESSAGE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(MESSAGE_CLASSES));
static ACTIONS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ACTIONS_CLASSES));
static CANCEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CANCEL_CLASSES));
static CONFIRM_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CONFIRM_CLASSES));
static CONFIRM_DANGER_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(CONFIRM_DANGER_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal popconfirm class literal {classes:?}: {errors:?}")
    })
}

/// 确认动作回调；确认按钮激活时调用一次。
#[derive(Clone)]
pub struct PopconfirmHandler(Rc<dyn Fn()>);

impl PopconfirmHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for PopconfirmHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for PopconfirmHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PopconfirmHandler")
    }
}

/// 确认浮层的动作文案、视觉与焦点选项。
///
/// 默认非危险变体与 `Confirm`/`Cancel` 文案；打开时聚焦确认按钮。危险变体
/// 使用 `danger` 主题颜色，打开时聚焦取消按钮。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopconfirmOptions {
    danger: bool,
    confirm_label: String,
    cancel_label: String,
}

impl Default for PopconfirmOptions {
    fn default() -> Self {
        Self {
            danger: false,
            confirm_label: String::from("Confirm"),
            cancel_label: String::from("Cancel"),
        }
    }
}

impl PopconfirmOptions {
    /// 使用危险变体：确认按钮使用破坏性颜色，默认聚焦取消。
    #[must_use]
    pub const fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// 设置确认按钮文案。
    #[must_use]
    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.confirm_label = label.into();
        self
    }

    /// 设置取消按钮文案。
    #[must_use]
    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = label.into();
        self
    }

    /// 是否危险变体。
    pub const fn is_danger(&self) -> bool {
        self.danger
    }

    /// 确认按钮文案。
    pub fn confirm_label_value(&self) -> &str {
        &self.confirm_label
    }

    /// 取消按钮文案。
    pub fn cancel_label_value(&self) -> &str {
        &self.cancel_label
    }
}

/// 带确认与取消动作的锚定浮层。
///
/// `on_confirm` 只在确认按钮激活时调用；两个动作随后都关闭浮层并把焦点
/// 还给触发器。Escape 与外部指针按下等价于取消，不调用 `on_confirm`。
#[component(root = ::zenui_runtime)]
pub fn Popconfirm(
    label: impl Into<String>,
    trigger_label: impl Into<String>,
    message: impl Into<String>,
    on_confirm: PopconfirmHandler,
    controller: PopoverController,
    trigger: impl Into<ChildrenFactory>,
    options: PopconfirmOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    let trigger_label = trigger_label.into();
    let message = message.into();
    let confirm_label = options.confirm_label_value().to_owned();
    let cancel_label = options.cancel_label_value().to_owned();
    if label.trim().is_empty()
        || trigger_label.trim().is_empty()
        || message.trim().is_empty()
        || confirm_label.trim().is_empty()
        || cancel_label.trim().is_empty()
    {
        return Err(zenui_runtime::MountError::Component("Popconfirm"));
    }
    let confirm_ref = element_ref();
    let cancel_ref = element_ref();
    let message_ref = element_ref();
    let initial_focus = if options.is_danger() {
        cancel_ref
    } else {
        confirm_ref
    };
    let children = {
        let controller = controller.clone();
        let on_confirm = on_confirm.clone();
        let confirm_styles = if options.is_danger() {
            CONFIRM_DANGER_STYLES.as_slice()
        } else {
            CONFIRM_STYLES.as_slice()
        };
        zenui_runtime::Children::from(move || {
            let close = controller.clone();
            let confirm_click = {
                let controller = controller.clone();
                let on_confirm = on_confirm.clone();
                move |event: &mut ClickEvent| {
                    let source = ChangeSource::of_input(event.source(), event.pointer_type());
                    on_confirm.call();
                    controller.close_pressed_with_source(Some(source));
                }
            };
            let cancel_click = {
                let controller = close;
                move |event: &mut ClickEvent| {
                    let source = ChangeSource::of_input(event.source(), event.pointer_type());
                    controller.close_pressed_with_source(Some(source));
                }
            };
            let confirm = styled_element_with_ref(
                "button",
                confirm_ref,
                vec![
                    semantic_label(Read::Static(confirm_label.clone())),
                    on_click(confirm_click),
                ],
                confirm_styles,
                Vec::new(),
                vec![PlanNode::Text(Read::Static(confirm_label.clone()))],
            );
            let cancel = styled_element_with_ref(
                "button",
                cancel_ref,
                vec![
                    semantic_label(Read::Static(cancel_label.clone())),
                    on_click(cancel_click),
                ],
                CANCEL_STYLES.as_slice(),
                Vec::new(),
                vec![PlanNode::Text(Read::Static(cancel_label.clone()))],
            );
            Ok(MountPlan::new(vec![
                styled_element_with_ref(
                    "text",
                    message_ref,
                    Vec::new(),
                    MESSAGE_STYLES.as_slice(),
                    Vec::new(),
                    vec![PlanNode::Text(Read::Static(message.clone()))],
                ),
                styled_element(
                    "view",
                    Vec::new(),
                    ACTIONS_STYLES.as_slice(),
                    Vec::new(),
                    vec![cancel, confirm],
                ),
            ]))
        })
    };
    mount_popover(
        &controller,
        PopoverSpec {
            label,
            trigger_label,
            trigger: trigger.into(),
            children,
            role: Some(Role::AlertDialog),
            initial_focus: Some(initial_focus),
            description: Some(message_ref),
        },
    )
}
