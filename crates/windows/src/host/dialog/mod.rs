//! 文件对话框与 OLE 套间。
//!
//! 一次只服务一个请求；presenter 在弹窗期间离开宿主，shell 的模态循环可以
//! 重入窗口过程。结果按请求 kind 校验路径数量后才交回运行时；OLE 初始化失败
//! 被缓存为稳定错误。

use super::*;

use crate::host_id::to_anchor;

impl Host {
    /// 安装测试或嵌入方的文件选择器；未安装时可见宿主使用原生对话框。
    ///
    /// 注入的 presenter 会收到打开、保存与选择文件夹请求；它必须按
    /// [`FileDialogOptions::kind`] 返回合法路径数量。原生弹窗期间拒绝替换。
    /// 隐藏宿主没有注入 presenter 时，请求以 `Unsupported` 完成，不会打开
    /// 真实对话框。
    ///
    /// # Errors
    ///
    /// 弹窗进行中时返回 [`HostError::Window`]。
    pub fn set_file_dialog_presenter(
        &mut self,
        presenter: impl FileDialogPresenter + 'static,
    ) -> Result<(), HostError> {
        if self.file_dialog_active {
            return Err(HostError::Window(String::from(
                "cannot replace the file dialog presenter while a dialog is active",
            )));
        }
        self.file_dialog_presenter = Some(Box::new(presenter));
        Ok(())
    }

    /// 第一次需要 OLE 时初始化 UI 线程的 STA；失败原因被缓存。
    ///
    /// 文件对话框与后续剪贴板/拖放共用这一个套间；注入 presenter 的隐藏
    /// 宿主不会走到这里。
    pub(super) fn ensure_ole(&mut self) -> Result<(), OleError> {
        if self.ole.is_some() {
            return Ok(());
        }
        if let Some(error) = &self.ole_error {
            return Err(error.clone());
        }
        match OleApartment::initialize() {
            Ok(ole) => {
                self.ole = Some(ole);
                Ok(())
            }
            Err(error) => {
                self.ole_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// 校验锚点并取出 presenter；失败时不改变 Host 的 presenter 槽。
    pub(super) fn file_dialog_work(
        &mut self,
        request: &FileDialogRequest,
    ) -> Result<FileDialogWork, FileDialogError> {
        let anchor = request.anchor();
        let Some(window) = self.windows.get(anchor.key()) else {
            return Err(FileDialogError::AnchorClosed);
        };
        if window.ctx != anchor || !self.runtime.window_accepts_input(anchor) {
            return Err(FileDialogError::AnchorClosed);
        }
        let anchor = to_anchor(window.hwnd());
        let options = request.options().clone();
        let (presenter, restore) = match self.file_dialog_presenter.take() {
            Some(presenter) => (presenter, true),
            None if self.show_windows => {
                self.ensure_ole().map_err(file_dialog_ole_error)?;
                (
                    Box::new(NativeFileDialog) as Box<dyn FileDialogPresenter>,
                    false,
                )
            }
            None => return Err(FileDialogError::Unsupported),
        };
        self.file_dialog_active = true;
        Ok(FileDialogWork {
            presenter,
            restore,
            anchor,
            options,
        })
    }

    /// 保存宿主结果并结算它引起的交付、窗口与重绘变化。
    pub(super) fn finish_file_dialog(
        &mut self,
        request: FileDialogRequest,
        outcome: FileDialogOutcome,
        presenter: Option<Box<dyn FileDialogPresenter>>,
    ) -> Result<(), HostError> {
        if let Some(presenter) = presenter {
            self.file_dialog_presenter = Some(presenter);
        }
        self.file_dialog_active = false;
        let anchor = request.anchor().key();
        let outcome = validated_file_dialog_outcome(request.options(), outcome);
        match self.runtime.complete_file_dialog_request(request, outcome) {
            Ok(()) | Err(FileDialogRequestError::Stale) => {}
            Err(error) => {
                self.drain_runtime_diagnostics(Some(anchor));
                return Err(HostError::FileDialog(error));
            }
        }
        self.drain_runtime_diagnostics(Some(anchor));
        // 宿主任务完成后的 continuation 同样可能排队关闭/隐藏；结算解除
        // epoch 时用同一条重驱动路径。
        self.drive_and_settle()?;
        self.sync_windows()?;
        if std::mem::take(&mut self.focus_after_sync) {
            self.focus_native_focused_window()?;
        }
        self.repaint_changed_windows()?;
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        Ok(())
    }
}

/// 从 Host 取出的一次弹窗工作；presenter 在调用期间不持有 Host 引用。
pub(super) struct FileDialogWork {
    presenter: Box<dyn FileDialogPresenter>,
    /// presenter 来自 Host 的注入槽，调用后需要放回。
    restore: bool,
    anchor: HostWindowId,
    options: FileDialogOptions,
}

/// 文件对话框把宿主 OLE 失败映射为它的公开错误。
pub(super) fn file_dialog_ole_error(error: OleError) -> FileDialogError {
    match error {
        OleError::ChangedMode => FileDialogError::Unsupported,
        OleError::Failed(message) => FileDialogError::DialogFailed(message),
    }
}

/// Presenter 可能返回与请求 kind 不匹配的路径数量；宿主不能把无效的
/// `Picked` 交给应用。单路径 kind 必须恰好一个，打开多个至少一个。
pub(super) fn validated_file_dialog_outcome(
    options: &FileDialogOptions,
    outcome: FileDialogOutcome,
) -> FileDialogOutcome {
    if let FileDialogOutcome::Picked(paths) = &outcome {
        let valid = if options.allows_multiple() {
            !paths.is_empty()
        } else {
            paths.len() == 1
        };
        if !valid {
            let expected = if options.allows_multiple() {
                "at least one path"
            } else {
                "exactly one path"
            };
            return FileDialogOutcome::Failed(FileDialogError::DialogFailed(format!(
                "the file dialog returned {} paths; {expected} is required for {:?}",
                paths.len(),
                options.kind()
            )));
        }
    }
    outcome
}

/// 在顶层消息回合之外服务文件选择请求。
///
/// 一次只弹一个对话框，调用 presenter 期间不持有任何 `&mut Host`；shell 的
/// 模态循环可以正常把消息派发回窗口过程。每个结果随后走任务交付、窗口同步
/// 与重绘，continuation 新排队的请求在同一循环里继续处理。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；调用方不持有它的引用。
pub(super) unsafe fn service_file_dialogs(host: *mut Host) -> Result<bool, HostError> {
    let mut serviced = false;
    loop {
        let requests = unsafe { (&mut *host).runtime.take_file_dialog_requests() };
        if requests.is_empty() {
            return Ok(serviced);
        }
        serviced = true;
        for request in requests {
            let work = unsafe { (&mut *host).file_dialog_work(&request) };
            let (outcome, presenter) = match work {
                Ok(work) => {
                    let FileDialogWork {
                        mut presenter,
                        restore,
                        anchor,
                        options,
                    } = work;
                    let outcome =
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            presenter.present(anchor, &options)
                        })) {
                            Ok(outcome) => outcome,
                            Err(_) => FileDialogOutcome::Failed(FileDialogError::DialogFailed(
                                String::from("the file dialog presenter panicked"),
                            )),
                        };
                    (outcome, restore.then_some(presenter))
                }
                Err(error) => (FileDialogOutcome::Failed(error), None),
            };
            unsafe { (&mut *host).finish_file_dialog(request, outcome, presenter)? };
        }
    }
}
