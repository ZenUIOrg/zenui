//! 拖放区域控制器：窗口 OLE 拖放适配与接受/拒绝分区。
//!
//! `bind` 在窗口 factory 中把窗口唯一的 `on_drop` 处理器接到区域上；宿主
//! 仍拥有 OLE 注册、启用检查、源顺序与 `Phase::Event` 交付，区域只应用
//! 扩展名策略、保留顺序、写状态并调用应用回调。禁用区域忽略整次拖放。

use std::cell::RefCell;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use zenui_runtime::{Memo, MountResult, Read, Signal, WindowCtx, WindowError, mount_cx};

use super::options::{DropZoneOptions, DropZoneReport};

struct DropZoneCore {
    options: DropZoneOptions,
    last: Signal<Option<DropZoneReport>>,
    /// 与 `last` 同步的只读镜像；公开读取不要求调用方处于运行时处理器。
    observed: Rc<RefCell<Option<DropZoneReport>>>,
    disabled: Memo<bool>,
    message: Memo<String>,
    visible: Memo<bool>,
}

/// 一个拖放区域的共享控制器。
///
/// `Clone` 共享同一份策略与状态；控制器必须在挂载期创建。`bind` 每个窗口
/// activation 只能注册一次窗口拖放处理器，多次绑定返回窗口状态错误。
pub struct DropZoneController {
    core: Rc<RefCell<DropZoneCore>>,
}

impl DropZoneController {
    /// 创建控制器；必须在挂载期调用。
    ///
    /// # Errors
    ///
    /// 没有挂载上下文或创建本地 signal/memo 被拒绝时返回挂载错误。
    pub fn new(options: DropZoneOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let last = cx.signal(None::<DropZoneReport>)?;
        let disabled = {
            let flag = options.disabled_flag().clone();
            cx.memo(move || flag.value_or(true))?
        };
        let message = cx.memo(move || {
            last.get()
                .as_ref()
                .map_or(String::new(), DropZoneReport::message)
        })?;
        let visible = cx.memo(move || last.get().is_some())?;
        Ok(Self {
            core: Rc::new(RefCell::new(DropZoneCore {
                options,
                last,
                observed: Rc::new(RefCell::new(None)),
                disabled,
                message,
                visible,
            })),
        })
    }

    /// 把本区域接到窗口的 OLE 文件拖放处理器。
    ///
    /// 必须在窗口 factory 的 Setup 中调用；每个 activation 只能注册一次。
    /// 处理器在宿主的 `Phase::Event` 中运行，路径保持源顺序、重复项与
    /// Unicode。
    ///
    /// # Errors
    ///
    /// 窗口属于其他运行时、activation 已关闭，或该窗口已经注册过拖放
    /// 处理器时返回 [`WindowError`]。
    pub fn bind(&self, window: WindowCtx) -> Result<(), WindowError> {
        let zone = self.clone();
        window.on_drop(move |event| {
            zone.handle_paths(event.paths());
        })
    }

    /// 应用接受策略并记录一次拖放；返回本次分区。
    ///
    /// 窗口绑定路径保证运行在 `Phase::Event`。禁用区域返回全部拒绝，
    /// 不写状态也不调用回调。启用区域写状态并调用回调一次，即使全部
    /// 路径都被拒绝。
    pub fn handle_paths(&self, paths: &[PathBuf]) -> DropZoneReport {
        let (accept, disabled, last, handler) = {
            let core = self.core.borrow();
            (
                core.options.accept_policy().clone(),
                core.disabled.get(),
                core.last,
                core.options.drop_handler().cloned(),
            )
        };
        if disabled {
            return DropZoneReport::all_rejected(paths);
        }
        let report = DropZoneReport::partition(paths, &accept);
        last.set(Some(report.clone()));
        *self.core.borrow().observed.borrow_mut() = Some(report.clone());
        if let Some(handler) = handler {
            handler.call(&report);
        }
        report
    }

    /// 最近一次启用拖放的分区；还没有拖放时为 `None`。
    pub fn last_report(&self) -> Option<DropZoneReport> {
        self.core.borrow().observed.borrow().clone()
    }

    /// 最近一次拖放的状态文本；还没有拖放时为空。
    pub fn message(&self) -> String {
        self.last_report()
            .as_ref()
            .map_or(String::new(), DropZoneReport::message)
    }

    /// 当前选项快照。
    pub fn options(&self) -> DropZoneOptions {
        self.core.borrow().options.clone()
    }

    pub(crate) fn disabled_read(&self) -> Read<bool> {
        Read::from(self.core.borrow().disabled)
    }

    pub(crate) fn visible_read(&self) -> Read<bool> {
        Read::from(self.core.borrow().visible)
    }

    pub(crate) fn message_read(&self) -> Read<String> {
        Read::from(self.core.borrow().message)
    }
}

impl Clone for DropZoneController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl fmt::Debug for DropZoneController {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DropZoneController")
            .field("last", &self.last_report())
            .finish()
    }
}
