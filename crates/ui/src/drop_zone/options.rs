//! 拖放区域的公开选项、过滤策略与结果。
//!
//! 过滤只看路径本身：扩展名比较不区分 ASCII 大小写，目录（没有扩展名）
//! 在扩展名策略下被拒绝。接受与拒绝都保留源顺序与重复项；策略不读取文件
//! 系统，也不展开目录。

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;

use crate::field::FieldFlag;

/// 拖放区域的接受策略。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DropZoneAccept {
    /// 接受宿主给出的全部路径，包括目录。
    #[default]
    Any,
    /// 只接受带指定扩展名的文件；扩展名不含前导点，比较不区分 ASCII
    /// 大小写。目录与没有扩展名的路径被拒绝。
    Extensions(Vec<String>),
}

impl DropZoneAccept {
    /// 接受全部路径。
    pub const fn any() -> Self {
        Self::Any
    }

    /// 只接受这些扩展名；前导点与空白被去掉，空值被忽略。
    ///
    /// 没有剩下任何扩展名时等价于拒绝所有路径，而不是意外接受全部。
    pub fn extensions(extensions: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let extensions = extensions
            .into_iter()
            .map(Into::into)
            .map(|extension| extension.trim().trim_start_matches('.').to_owned())
            .filter(|extension| !extension.is_empty())
            .collect();
        Self::Extensions(extensions)
    }

    /// 是否接受全部路径。
    pub const fn is_any(&self) -> bool {
        matches!(self, Self::Any)
    }

    /// 设置的扩展名；`Any` 时为空。
    pub fn extensions_list(&self) -> &[String] {
        match self {
            Self::Any => &[],
            Self::Extensions(extensions) => extensions,
        }
    }

    /// 这条路径是否被策略接受。
    pub fn accepts(&self, path: &Path) -> bool {
        match self {
            Self::Any => true,
            Self::Extensions(extensions) => {
                path.extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|extension| {
                        extensions
                            .iter()
                            .any(|allowed| allowed.eq_ignore_ascii_case(extension))
                    })
            }
        }
    }
}

/// 一次拖放的接受/拒绝分区；两侧都保持源顺序与重复项。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropZoneReport {
    accepted: Vec<PathBuf>,
    rejected: Vec<PathBuf>,
}

impl DropZoneReport {
    /// 按策略分区；源顺序在两侧都保留。
    pub fn partition(paths: &[PathBuf], accept: &DropZoneAccept) -> Self {
        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        for path in paths {
            if accept.accepts(path) {
                accepted.push(path.clone());
            } else {
                rejected.push(path.clone());
            }
        }
        Self { accepted, rejected }
    }

    /// 全部路径按拒绝报告；禁用区域用它返回而不产生状态或回调。
    pub fn all_rejected(paths: &[PathBuf]) -> Self {
        Self {
            accepted: Vec::new(),
            rejected: paths.to_vec(),
        }
    }

    /// 被接受的路径，按源顺序。
    pub fn accepted(&self) -> &[PathBuf] {
        &self.accepted
    }

    /// 被拒绝的路径，按源顺序。
    pub fn rejected(&self) -> &[PathBuf] {
        &self.rejected
    }

    /// 两侧都为空。
    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty() && self.rejected.is_empty()
    }

    /// 状态区的可读文本；没有结果时为空。
    pub fn message(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        if self.rejected.is_empty() {
            return format!("Accepted {}.", files(self.accepted.len()));
        }
        if self.accepted.is_empty() {
            return format!("Rejected {}.", files(self.rejected.len()));
        }
        format!(
            "Accepted {}; rejected {}.",
            files(self.accepted.len()),
            files(self.rejected.len())
        )
    }
}

fn files(count: usize) -> String {
    if count == 1 {
        String::from("1 file")
    } else {
        format!("{count} files")
    }
}

/// 一次被接受的拖放结果回调；接受与拒绝分区一起交给应用。
#[derive(Clone)]
pub struct DropZoneHandler(Rc<dyn Fn(&DropZoneReport)>);

impl DropZoneHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&DropZoneReport) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 用本次分区调用一次。
    pub fn call(&self, report: &DropZoneReport) {
        (self.0)(report);
    }
}

impl<F: Fn(&DropZoneReport) + 'static> From<F> for DropZoneHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DropZoneHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DropZoneHandler")
    }
}

/// 拖放区域的配置。
///
/// 默认接受全部路径、启用、没有回调；回调只在区域启用时调用，无论本次
/// 分区是否全部被拒绝。区域通过 [`DropZoneController::bind`] 把窗口的
/// `on_drop` 处理器接到自己身上；没有绑定时只渲染，不接收宿主拖放。
///
/// [`DropZoneController::bind`]: super::DropZoneController::bind
#[derive(Clone)]
pub struct DropZoneOptions {
    accept: DropZoneAccept,
    disabled: FieldFlag,
    on_drop: Option<DropZoneHandler>,
}

impl Default for DropZoneOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl DropZoneOptions {
    /// 接受全部路径、启用、无回调的选项。
    pub fn new() -> Self {
        Self {
            accept: DropZoneAccept::Any,
            disabled: FieldFlag::Static(false),
            on_drop: None,
        }
    }

    /// 替换接受策略。
    #[must_use]
    pub fn accept(mut self, accept: DropZoneAccept) -> Self {
        self.accept = accept;
        self
    }

    /// 只接受这些扩展名；规则见 [`DropZoneAccept::extensions`]。
    #[must_use]
    pub fn accept_extensions(
        mut self,
        extensions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.accept = DropZoneAccept::extensions(extensions);
        self
    }

    /// 设置禁用事实；禁用时窗口拖放被完全忽略，不写状态也不调用回调。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置拖放结果回调；每次启用的拖放调用一次，含全部被拒绝的情况。
    #[must_use]
    pub fn on_drop(mut self, handler: impl Into<DropZoneHandler>) -> Self {
        self.on_drop = Some(handler.into());
        self
    }

    /// 当前接受策略。
    pub fn accept_policy(&self) -> &DropZoneAccept {
        &self.accept
    }

    pub(crate) fn disabled_flag(&self) -> &FieldFlag {
        &self.disabled
    }

    pub(crate) fn drop_handler(&self) -> Option<&DropZoneHandler> {
        self.on_drop.as_ref()
    }
}

impl fmt::Debug for DropZoneOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DropZoneOptions")
            .field("accept", &self.accept)
            .field("disabled", &self.disabled)
            .field("on_drop", &self.on_drop.is_some())
            .finish()
    }
}
