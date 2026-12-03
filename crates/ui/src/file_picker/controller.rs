//! 文件选择器控制器：请求状态机与结果交付。
//!
//! 控制器不展示对话框：`open` 把只读选项交给注入的 presenter，等待任务
//! 结果或立即失败。请求在事件阶段发起，结果在交付阶段写回状态 signal；
//! 状态同时驱动触发器禁用、状态文本与终态回调。同一时间最多一个未完成
//! 请求：打开期间再次激活被忽略。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_runtime::{Memo, MountResult, Read, Signal, mount_cx};

use super::options::{
    FilePickerError, FilePickerOptions, FilePickerPresenter, FilePickerResult, FilePickerStatus,
};

struct FilePickerCore {
    options: FilePickerOptions,
    presenter: FilePickerPresenter,
    status: Signal<FilePickerStatus>,
    /// 与 `status` 同步的只读镜像；公开读取不要求调用方处于运行时处理器。
    observed: Rc<RefCell<FilePickerStatus>>,
    blocked: Memo<bool>,
    message: Memo<String>,
    visible: Memo<bool>,
}

/// 一个文件选择器实例的共享控制器。
///
/// `Clone` 共享同一份状态与 presenter；控制器必须在挂载期创建。`open`
/// 可以在事件或交付处理器里调用，但同一时间只保留一个未完成请求。
pub struct FilePickerController {
    core: Rc<RefCell<FilePickerCore>>,
}

impl FilePickerController {
    /// 创建控制器；必须在挂载期调用。
    ///
    /// # Errors
    ///
    /// 没有挂载上下文或创建本地 signal/memo 被拒绝时返回挂载错误。
    pub fn new(options: FilePickerOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let status = cx.signal(FilePickerStatus::Idle)?;
        let busy = cx.memo(move || matches!(status.get(), FilePickerStatus::Opening))?;
        let disabled = {
            let flag = options.disabled_flag().clone();
            cx.memo(move || flag.value_or(true))?
        };
        let blocked = cx.memo(move || busy.get() || disabled.get())?;
        let message = cx.memo(move || status.get().message())?;
        let visible = cx.memo(move || !matches!(status.get(), FilePickerStatus::Idle))?;
        let presenter = options.resolve_presenter();
        Ok(Self {
            core: Rc::new(RefCell::new(FilePickerCore {
                options,
                presenter,
                status,
                observed: Rc::new(RefCell::new(FilePickerStatus::Idle)),
                blocked,
                message,
                visible,
            })),
        })
    }

    /// 发起一次选择请求。
    ///
    /// 禁用、已经打开或 presenter 立即失败时不会留下未完成状态：立即失败
    /// 写入终态并调用结果回调。请求成功时状态进入 `Opening`，任务结果在
    /// 交付阶段写回。
    pub fn open(&self) {
        let (presenter, dialog, status, blocked) = {
            let core = self.core.borrow();
            (
                Rc::clone(&core.presenter),
                core.options.dialog_options().clone(),
                core.status,
                core.blocked.get(),
            )
        };
        if blocked || matches!(status.get(), FilePickerStatus::Opening) {
            return;
        }
        match presenter(dialog) {
            Ok(task) => {
                status.set(FilePickerStatus::Opening);
                observed_set(&self.core, FilePickerStatus::Opening);
                let core = Rc::clone(&self.core);
                let registered = task.on_done(move |outcome| {
                    settle(&core, FilePickerResult::from_outcome(outcome));
                    Ok(())
                });
                if let Err(error) = registered {
                    settle(
                        &self.core,
                        FilePickerResult::Failed(FilePickerError::Task(error)),
                    );
                }
            }
            Err(error) => settle(&self.core, FilePickerResult::Failed(error)),
        }
    }

    /// 当前状态。
    pub fn status(&self) -> FilePickerStatus {
        self.core.borrow().observed.borrow().clone()
    }

    /// 是否有未完成的请求。
    pub fn is_opening(&self) -> bool {
        matches!(self.status(), FilePickerStatus::Opening)
    }

    /// 当前状态的可读文本。
    pub fn message(&self) -> String {
        self.status().message()
    }

    /// 当前选项快照。
    pub fn options(&self) -> FilePickerOptions {
        self.core.borrow().options.clone()
    }

    pub(crate) fn blocked_memo(&self) -> Memo<bool> {
        self.core.borrow().blocked
    }

    pub(crate) fn visible_read(&self) -> Read<bool> {
        Read::from(self.core.borrow().visible)
    }

    pub(crate) fn message_read(&self) -> Read<String> {
        Read::from(self.core.borrow().message)
    }
}

impl Clone for FilePickerController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl fmt::Debug for FilePickerController {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FilePickerController")
            .field("status", &self.status())
            .finish()
    }
}

fn settle(core: &Rc<RefCell<FilePickerCore>>, result: FilePickerResult) {
    let (status, handler) = {
        let core = core.borrow();
        (core.status, core.options.result_handler().cloned())
    };
    let settled = FilePickerStatus::Settled(result.clone());
    status.set(settled.clone());
    observed_set(core, settled);
    if let Some(handler) = handler {
        handler.call(&result);
    }
}

fn observed_set(core: &Rc<RefCell<FilePickerCore>>, status: FilePickerStatus) {
    let observed = Rc::clone(&core.borrow().observed);
    *observed.borrow_mut() = status;
}
