//! 文件选择器的公开选项、结果与宿主 seam。
//!
//! 组件只拥有交互状态：请求由应用注入的 presenter 发起，默认 presenter
//! 使用 `WindowCtx::request_file_dialog`，因此原生对话框、任务归属与结果
//! 写回都走运行时的同一条路径。测试注入自己的 presenter，用 worker 任务
//! 或排队的对话框请求返回确定结果，从不阻塞 UI 线程。

use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use zenui_runtime::{
    FileDialogError, FileDialogOptions, FileDialogOutcome, Task, TaskError, WindowCtx, WindowError,
};

use crate::field::FieldFlag;

/// 文件对话框请求的任务归属。
///
/// `Window` 随窗口 activation 关闭取消交付；`Application` 允许用户在窗口
/// 关闭后仍收到选择结果。归属只影响结果交付，不改变对话框本身。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilePickerScope {
    /// 窗口所有权：窗口关闭时结果不再交付。
    #[default]
    Window,
    /// 应用所有权：窗口关闭后结果仍交付给 continuation。
    Application,
}

/// 文件选择失败的原因。
///
/// 用户取消不是失败；它是独立的 [`FilePickerResult::Cancelled`]。错误保留
/// 宿主或对话框的原始原因，调用方不会收到空成功。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePickerError {
    /// 没有可用的宿主 presenter；组件仍渲染，但请求被明确拒绝。
    UnsupportedHost,
    /// 运行时拒绝发起请求：窗口已关闭、隐藏、暂停输入或阶段不合法。
    Request(WindowError),
    /// 返回任务的 continuation 注册被拒绝。
    Task(TaskError),
    /// 系统对话框自身失败。
    Dialog(FileDialogError),
}

impl fmt::Display for FilePickerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedHost => {
                formatter.write_str("no file dialog presenter is configured for this picker")
            }
            Self::Request(error) => {
                write!(formatter, "the file dialog request was rejected: {error}")
            }
            Self::Task(error) => write!(
                formatter,
                "the file dialog result could not be delivered: {error}"
            ),
            Self::Dialog(error) => write!(formatter, "the file dialog failed: {error}"),
        }
    }
}

impl std::error::Error for FilePickerError {}

/// 一次文件选择请求的终态结果。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePickerResult {
    /// 用户确认；路径按平台返回顺序排列，只有打开多个文件会携带多个路径。
    Picked(Vec<PathBuf>),
    /// 用户取消；不是错误。
    Cancelled,
    /// 请求或系统对话框失败。
    Failed(FilePickerError),
}

impl FilePickerResult {
    pub(crate) fn from_outcome(outcome: FileDialogOutcome) -> Self {
        match outcome {
            FileDialogOutcome::Picked(paths) => Self::Picked(paths),
            FileDialogOutcome::Cancelled => Self::Cancelled,
            FileDialogOutcome::Failed(error) => Self::Failed(FilePickerError::Dialog(error)),
        }
    }
}

/// 文件选择触发器的当前状态。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilePickerStatus {
    /// 还没有发起请求。
    Idle,
    /// 系统对话框已请求，等待用户或宿主返回。
    Opening,
    /// 最近一次请求的终态。
    Settled(FilePickerResult),
}

impl FilePickerStatus {
    /// 状态的可读文本；`Idle` 为空字符串。
    ///
    /// 文本进入可见状态区，也作为 UIA 的 status 内容：打开中、取消、所选
    /// 路径与失败原因都能被辅助技术读到。
    pub fn message(&self) -> String {
        match self {
            Self::Idle => String::new(),
            Self::Opening => String::from("Opening the file dialog."),
            Self::Settled(FilePickerResult::Picked(paths)) => match paths.as_slice() {
                [] => String::from("The dialog returned no path."),
                [path] => format!("Selected {}", path.display()),
                paths => {
                    let list = paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("Selected {} files: {list}", paths.len())
                }
            },
            Self::Settled(FilePickerResult::Cancelled) => String::from("Selection cancelled."),
            Self::Settled(FilePickerResult::Failed(error)) => {
                format!("File selection failed: {error}")
            }
        }
    }
}

/// 一次终态结果的回调；取消与失败都会通知。
#[derive(Clone)]
pub struct FilePickerResultHandler(Rc<dyn Fn(&FilePickerResult)>);

impl FilePickerResultHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&FilePickerResult) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 用本次终态调用一次。
    pub fn call(&self, result: &FilePickerResult) {
        (self.0)(result);
    }
}

impl<F: Fn(&FilePickerResult) + 'static> From<F> for FilePickerResultHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FilePickerResultHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FilePickerResultHandler")
    }
}

/// 发起一次对话框请求的宿主 seam。
///
/// 生产实现由 `WindowCtx` 提供；测试注入的 presenter 可以返回 worker
/// 任务，用固定结果完成。presenter 只在事件阶段被调用，不阻塞 UI 线程。
pub type FilePickerPresenter =
    Rc<dyn Fn(FileDialogOptions) -> Result<Task<FileDialogOutcome>, FilePickerError> + 'static>;

#[derive(Clone)]
enum FilePickerHost {
    Unsupported,
    Window(WindowCtx),
    Custom(FilePickerPresenter),
}

/// 文件选择器的配置。
///
/// 对话框用途、标题、过滤器、建议文件名与默认扩展名直接复用运行时的
/// [`FileDialogOptions`]；字段按 kind 生效。没有配置窗口或自定义 presenter
/// 时组件仍可挂载与渲染，但请求以 [`FilePickerError::UnsupportedHost`] 结束。
#[derive(Clone)]
pub struct FilePickerOptions {
    dialog: FileDialogOptions,
    scope: FilePickerScope,
    host: FilePickerHost,
    disabled: FieldFlag,
    on_result: Option<FilePickerResultHandler>,
}

impl FilePickerOptions {
    /// 打开单个文件；尚未绑定宿主。
    pub fn open_file() -> Self {
        Self::new(FileDialogOptions::open_file())
    }

    /// 打开多个文件；结果可以携带多个路径。
    pub fn open_files() -> Self {
        Self::new(FileDialogOptions::open_files())
    }

    /// 保存文件；使用建议文件名与默认扩展名。
    pub fn save_file() -> Self {
        Self::new(FileDialogOptions::save_file())
    }

    /// 选择文件夹；忽略过滤器与保存专用字段。
    pub fn pick_folder() -> Self {
        Self::new(FileDialogOptions::pick_folder())
    }

    fn new(dialog: FileDialogOptions) -> Self {
        Self {
            dialog,
            scope: FilePickerScope::Window,
            host: FilePickerHost::Unsupported,
            disabled: FieldFlag::Static(false),
            on_result: None,
        }
    }

    /// 替换完整的对话框选项；kind 决定哪些字段生效。
    #[must_use]
    pub fn dialog(mut self, dialog: FileDialogOptions) -> Self {
        self.dialog = dialog;
        self
    }

    /// 设置对话框标题；空标题由平台使用默认标题。
    #[must_use]
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.dialog = self.dialog.titled(title);
        self
    }

    /// 添加扩展名过滤器；扩展名可以带前导点，空扩展名被忽略。
    #[must_use]
    pub fn filter(
        mut self,
        name: impl Into<String>,
        extensions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.dialog = self.dialog.filter(name, extensions);
        self
    }

    /// 设置保存对话框的建议文件名；其他 kind 忽略。
    #[must_use]
    pub fn suggested_name(mut self, name: impl Into<String>) -> Self {
        self.dialog = self.dialog.with_suggested_name(name);
        self
    }

    /// 设置保存对话框的默认扩展名；前导点会被去掉，其他 kind 忽略。
    #[must_use]
    pub fn default_extension(mut self, extension: impl Into<String>) -> Self {
        self.dialog = self.dialog.with_default_extension(extension);
        self
    }

    /// 用应用窗口作为宿主与对话框 owner。
    ///
    /// 请求通过 `WindowCtx::request_file_dialog` 排队，由 Windows 宿主呈现
    /// 原生 shell 对话框；隐藏或已关闭的窗口拒绝请求，错误进入结果状态。
    #[must_use]
    pub fn window(mut self, window: WindowCtx) -> Self {
        self.host = FilePickerHost::Window(window);
        self
    }

    /// 设置请求的任务归属；只影响窗口宿主。
    #[must_use]
    pub const fn scope(mut self, scope: FilePickerScope) -> Self {
        self.scope = scope;
        self
    }

    /// 注入自定义 presenter；测试与嵌入方用它替换原生对话框。
    #[must_use]
    pub fn request_with(
        mut self,
        presenter: impl Fn(FileDialogOptions) -> Result<Task<FileDialogOutcome>, FilePickerError>
        + 'static,
    ) -> Self {
        self.host = FilePickerHost::Custom(Rc::new(presenter));
        self
    }

    /// 设置禁用事实；禁用期间触发器不可激活，也不会发起请求。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置终态结果回调；取消、失败与成功都会通知一次。
    #[must_use]
    pub fn on_result(mut self, handler: impl Into<FilePickerResultHandler>) -> Self {
        self.on_result = Some(handler.into());
        self
    }

    /// 只读的对话框选项。
    pub fn dialog_options(&self) -> &FileDialogOptions {
        &self.dialog
    }

    /// 当前任务归属。
    pub const fn task_ownership(&self) -> FilePickerScope {
        self.scope
    }

    pub(crate) fn disabled_flag(&self) -> &FieldFlag {
        &self.disabled
    }

    pub(crate) fn result_handler(&self) -> Option<&FilePickerResultHandler> {
        self.on_result.as_ref()
    }

    pub(crate) fn resolve_presenter(&self) -> FilePickerPresenter {
        match &self.host {
            FilePickerHost::Unsupported => Rc::new(|_dialog| Err(FilePickerError::UnsupportedHost)),
            FilePickerHost::Custom(presenter) => Rc::clone(presenter),
            FilePickerHost::Window(window) => {
                let window = *window;
                let scope = self.scope;
                Rc::new(move |dialog| {
                    let scope = match scope {
                        FilePickerScope::Window => window.task_scope(),
                        FilePickerScope::Application => window.app_task_scope(),
                    };
                    window
                        .request_file_dialog(dialog, scope)
                        .map_err(FilePickerError::Request)
                })
            }
        }
    }
}

impl fmt::Debug for FilePickerOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FilePickerOptions")
            .field("dialog", &self.dialog)
            .field("scope", &self.scope)
            .field("disabled", &self.disabled)
            .field("on_result", &self.on_result.is_some())
            .finish_non_exhaustive()
    }
}
