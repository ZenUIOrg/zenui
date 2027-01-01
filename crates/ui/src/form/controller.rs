//! 表单控制器：字段登记、提交校验与错误摘要。
//!
//! 每个表单实例拥有自己的字段登记表；字段在挂载时把 C07 的派生摘要、提交
//! 尝试入口与控件引用登记进来，卸载时按 token 注销。提交时控制器按登记顺序
//! 构造 [`FormModel`] 快照并应用 `Submit`：通过时调用应用回调，拒绝时让每个
//! 无效字段进入提交尝试、聚焦第一个无效控件，并把字段标签写进错误摘要。
//!
//! 控制器不保存第二份必填、无效、值或焦点状态：摘要闭包每次读取字段自己的
//! `Memo<FieldProjection>`。错误摘要文本在提交/拒绝/重置/取消时更新，不在
//! 每次字段编辑后重算；字段自己的错误实时区域仍随状态实时更新。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::field::{FormEvent, FormModel, FormOutcome};
use zenui_runtime::{ElementRef, Memo, MountResult, Read, Signal, SubmitEvent, mount_cx};

use super::options::FormOptions;
pub use crate::form_bridge::FormField;
use crate::form_bridge::{FormFieldRegistration, FormFieldRegistry};

struct FormCore {
    options: FormOptions,
    registry: Rc<RefCell<FormFieldRegistry>>,
    summary: Signal<String>,
    rejected: Signal<bool>,
    /// 与摘要同步的只读镜像；公开读取不要求调用方处于运行时处理器。
    observed_summary: Rc<RefCell<String>>,
    observed_rejected: Rc<RefCell<bool>>,
    disabled: Memo<bool>,
    blocked: Memo<bool>,
}

/// 一个表单实例的共享控制器。
///
/// `Clone` 共享同一份字段登记、摘要与回调；组件与事件处理器持有同一个
/// 控制器。控制器必须在挂载期创建（组件 setup 或窗口 factory），之后可以
/// 在事件与交付处理器里使用。
pub struct FormController {
    core: Rc<RefCell<FormCore>>,
}

impl FormController {
    /// 创建控制器；必须在挂载期调用。
    ///
    /// # Errors
    ///
    /// 没有挂载上下文或创建本地 signal/memo 被拒绝时返回挂载错误。
    pub fn new(options: FormOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let summary = cx.signal(String::new())?;
        let rejected = cx.signal(false)?;
        let disabled = {
            let flag = options.disabled_flag().clone();
            cx.memo(move || flag.value_or(true))?
        };
        let blocked = {
            let disabled = options.disabled_flag().clone();
            let loading = options.loading_flag().clone();
            cx.memo(move || disabled.value_or(true) || loading.value_or(true))?
        };
        Ok(Self {
            core: Rc::new(RefCell::new(FormCore {
                options,
                registry: Rc::new(RefCell::new(FormFieldRegistry::new())),
                summary,
                rejected,
                observed_summary: Rc::new(RefCell::new(String::new())),
                observed_rejected: Rc::new(RefCell::new(false)),
                disabled,
                blocked,
            })),
        })
    }

    /// 为一个稳定键创建字段登记句柄。
    ///
    /// 句柄可以克隆并交给字段选项；键在表单内唯一，重复登记在字段挂载期
    /// 被拒绝。
    pub fn field(&self, key: impl Into<String>) -> FormField {
        FormField::new(Rc::clone(&self.core.borrow().registry), key.into())
    }

    /// 当前选项快照；回调与标签都在这里。
    pub fn options(&self) -> FormOptions {
        self.core.borrow().options.clone()
    }

    /// 当前错误摘要文本；没有拒绝或已清除时为空。
    pub fn summary(&self) -> String {
        self.core.borrow().observed_summary.borrow().clone()
    }

    /// 错误摘要是否可见（最近一次提交被拒绝且尚未清除）。
    pub fn is_rejected(&self) -> bool {
        *self.core.borrow().observed_rejected.borrow()
    }

    pub(crate) fn disabled_memo(&self) -> Memo<bool> {
        self.core.borrow().disabled
    }

    pub(crate) fn blocked_memo(&self) -> Memo<bool> {
        self.core.borrow().blocked
    }

    pub(crate) fn disabled_read(&self) -> Read<bool> {
        Read::from(self.core.borrow().disabled)
    }

    pub(crate) fn summary_read(&self) -> Read<String> {
        Read::from(self.core.borrow().summary)
    }

    pub(crate) fn rejected_read(&self) -> Read<bool> {
        Read::from(self.core.borrow().rejected)
    }

    /// `<form>` 的提交入口；禁用与加载都在这里一次性门禁。
    pub(crate) fn submit_from_event(&self, event: &mut SubmitEvent) {
        if self.core.borrow().blocked.get() {
            // 加载或禁用时 Enter 仍会到达最近的 form；这里阻止默认并保持
            // 模型不变，避免加载期间产生第二次提交。
            event.prevent_default();
            return;
        }
        self.submit();
    }

    /// 提交并校验全部已登记字段。
    ///
    /// 通过时调用 `on_submit`，拒绝时向无效字段派发提交尝试、聚焦第一个
    /// 无效控件、显示错误摘要并调用 `on_reject`。
    pub(crate) fn submit(&self) {
        struct Rejection {
            invalid: Vec<String>,
            attempts: Vec<Rc<dyn Fn()>>,
            focus: Option<ElementRef>,
            summary: String,
        }
        let (submitted, rejection, submit_handler, reject_handler) = {
            let core = self.core.borrow();
            if core.blocked.get() {
                return;
            }
            let registry = core.registry.borrow();
            let mut model = FormModel::new();
            for (_, registration) in &registry.fields {
                model.set_field((registration.entry)());
            }
            match model.apply(FormEvent::Submit) {
                FormOutcome::Submitted { fields } => (
                    Some(fields),
                    None,
                    core.options.submit_handler().cloned(),
                    None,
                ),
                FormOutcome::Rejected { invalid } => {
                    let mut attempts = Vec::with_capacity(invalid.len());
                    let mut labels = Vec::with_capacity(invalid.len());
                    let mut focus = None;
                    for key in &invalid {
                        let Some(registration) = registry.find(key) else {
                            continue;
                        };
                        attempts.push(Rc::clone(&registration.attempt));
                        labels.push(field_label(registration));
                        focus.get_or_insert(registration.focus);
                    }
                    let prefix = core.options.summary_text().trim();
                    let joined = labels.join(", ");
                    let summary = if prefix.is_empty() {
                        joined
                    } else {
                        format!("{prefix}: {joined}")
                    };
                    (
                        None,
                        Some(Rejection {
                            invalid,
                            attempts,
                            focus,
                            summary,
                        }),
                        None,
                        core.options.reject_handler().cloned(),
                    )
                }
                _ => (None, None, None, None),
            }
        };
        let Some(rejection) = rejection else {
            let core = self.core.borrow();
            core.summary.set(String::new());
            core.rejected.set(false);
            *core.observed_summary.borrow_mut() = String::new();
            *core.observed_rejected.borrow_mut() = false;
            drop(core);
            if let Some(fields) = submitted
                && let Some(handler) = submit_handler.as_ref()
            {
                handler.call(&fields);
            }
            return;
        };
        let Rejection {
            invalid,
            attempts,
            focus,
            summary,
        } = rejection;
        // 效果在借用之外运行：回调可以再次读取控制器，focus 只排队能力命令。
        for attempt in attempts {
            attempt();
        }
        if let Some(focus) = focus {
            let _ = focus.focus();
        }
        let core = self.core.borrow();
        core.summary.set(summary.clone());
        core.rejected.set(true);
        *core.observed_summary.borrow_mut() = summary;
        *core.observed_rejected.borrow_mut() = true;
        drop(core);
        if let Some(handler) = reject_handler.as_ref() {
            handler.call(&invalid);
        }
    }

    /// 重置：每个字段清除提交尝试，摘要清除，再调用应用回调。
    pub(crate) fn reset(&self) {
        let (resets, handler, summary, rejected) = {
            let core = self.core.borrow();
            let resets: Vec<Rc<dyn Fn()>> = core
                .registry
                .borrow()
                .fields
                .iter()
                .map(|(_, registration)| Rc::clone(&registration.reset))
                .collect();
            (
                resets,
                core.options.reset_handler().cloned(),
                core.summary,
                core.rejected,
            )
        };
        for reset in resets {
            reset();
        }
        summary.set(String::new());
        rejected.set(false);
        let core = self.core.borrow();
        *core.observed_summary.borrow_mut() = String::new();
        *core.observed_rejected.borrow_mut() = false;
        drop(core);
        if let Some(handler) = handler {
            handler.call();
        }
    }

    /// 取消：清除摘要与拒绝标记，再调用应用回调；不改字段值。
    pub(crate) fn cancel(&self) {
        let (handler, summary, rejected) = {
            let core = self.core.borrow();
            (
                core.options.cancel_handler().cloned(),
                core.summary,
                core.rejected,
            )
        };
        summary.set(String::new());
        rejected.set(false);
        let core = self.core.borrow();
        *core.observed_summary.borrow_mut() = String::new();
        *core.observed_rejected.borrow_mut() = false;
        drop(core);
        if let Some(handler) = handler {
            handler.call();
        }
    }
}

impl Clone for FormController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl fmt::Debug for FormController {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FormController")
            .field("fields", &self.core.borrow().registry.borrow().fields.len())
            .finish()
    }
}

fn field_label(registration: &FormFieldRegistration) -> String {
    let label = registration.label.trim();
    if label.is_empty() {
        registration.key.clone()
    } else {
        label.to_owned()
    }
}
