//! `field` 与 `form` 共享的叶子字段登记桥。
//!
//! 抽离为独立叶子模块以彻底打破 `field <-> form` 双向循环依赖：
//! - `field` 仅依赖本模块完成挂载登记/注销，不拉入 `form` 渲染与控制器；
//! - `form` 持有 [`FormFieldRegistry`] 并在公开面重导出 [`FormField`]，外部路径保持不变。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::field::FormEntry;
use zenui_runtime::{ElementRef, MountError};

/// 一个表单字段的登记项；由字段组合在挂载期构造。
#[allow(dead_code)]
pub(crate) struct FormFieldRegistration {
    /// 稳定字段键；同一表单内唯一。
    pub(crate) key: String,
    /// 字段标签；错误摘要使用。没有可见标签时为空。
    pub(crate) label: String,
    /// 读取当前字段摘要的闭包；读取字段自己的投影，不复制状态。
    pub(crate) entry: Rc<dyn Fn() -> FormEntry<String>>,
    /// 让字段进入“已提交尝试”的入口；拒绝时调用。
    pub(crate) attempt: Rc<dyn Fn()>,
    /// 清除“已提交尝试”的入口；重置时调用。
    pub(crate) reset: Rc<dyn Fn()>,
    /// 控件引用；拒绝时聚焦第一个无效字段。
    pub(crate) focus: ElementRef,
}

/// 字段登记句柄的卸载注销令牌。
#[allow(dead_code)]
pub(crate) struct FormFieldToken(u64);

/// 表单实例内部共享的字段登记表。
#[allow(dead_code)]
pub(crate) struct FormFieldRegistry {
    pub(crate) fields: Vec<(u64, FormFieldRegistration)>,
    next_token: u64,
}

#[allow(dead_code)]
impl FormFieldRegistry {
    pub(crate) fn new() -> Self {
        Self {
            fields: Vec::new(),
            next_token: 1,
        }
    }

    pub(crate) fn find(&self, key: &str) -> Option<&FormFieldRegistration> {
        self.fields
            .iter()
            .find(|(_, registration)| registration.key == key)
            .map(|(_, registration)| registration)
    }
}

/// 一个字段在表单里的登记句柄。
///
/// 由 `FormController::field` 创建，交给字段选项的 `form_field` setter；
/// 字段挂载时写入自己的摘要与控件引用，卸载时按 token 注销。同一表单内
/// 两个同时挂载的字段不能使用相同键。
#[derive(Clone)]
pub struct FormField {
    registry: Rc<RefCell<FormFieldRegistry>>,
    key: String,
}

impl FormField {
    #[allow(dead_code)]
    pub(crate) fn new(registry: Rc<RefCell<FormFieldRegistry>>, key: String) -> Self {
        Self { registry, key }
    }

    /// 稳定字段键。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 登记一个字段；键重复时拒绝，而不是让两个字段争同一份摘要。
    #[allow(dead_code)]
    pub(crate) fn attach(
        &self,
        registration: FormFieldRegistration,
    ) -> Result<FormFieldToken, MountError> {
        let mut registry = self.registry.borrow_mut();
        if registry.find(&self.key).is_some() {
            return Err(MountError::Component("Form"));
        }
        let token = registry.next_token;
        registry.next_token = registry.next_token.wrapping_add(1);
        registry.fields.push((token, registration));
        Ok(FormFieldToken(token))
    }

    /// 按 token 注销字段；组件卸载时调用。
    #[allow(dead_code)]
    pub(crate) fn detach(&self, token: &FormFieldToken) {
        let mut registry = self.registry.borrow_mut();
        registry.fields.retain(|(held, _)| *held != token.0);
    }
}

impl fmt::Debug for FormField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FormField")
            .field("key", &self.key)
            .finish()
    }
}
