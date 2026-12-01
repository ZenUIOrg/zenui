//! 测试应用：唯一持有 `Runtime` 与宿主替身。

use zenui::presentation::{Appearance, PresentationSnapshot};
use zenui::{
    CatalogError, DeliveryReport, FileDialogOutcome, FileDialogRequest, MountError, MountPlan,
    MountResult, Runtime, WindowCatalog, WindowCtx, WindowError,
};

use crate::{TestError, TestHost, TestWindow};

/// 一个单线程的测试应用。
///
/// `TestApp` 拥有 `Runtime`；所有输入注入、窗口请求结算与快照读取都经这里。
/// 它不创建原生窗口、不初始化 GPU，也不启用 runtime 的 `test-support`
/// feature。
pub struct TestApp {
    runtime: Runtime,
    host: TestHost,
}

impl Default for TestApp {
    fn default() -> Self {
        Self::new()
    }
}

impl TestApp {
    /// 创建一个空的测试应用。
    pub fn new() -> Self {
        Self {
            runtime: Runtime::new(),
            host: TestHost::new(),
        }
    }

    /// 用现有 `Runtime` 创建测试应用；这是应用与测试宿主之间的迁移通道。
    pub fn with_runtime(runtime: Runtime) -> Self {
        Self {
            runtime,
            host: TestHost::new(),
        }
    }

    /// 创建一个带宿主替身的空测试应用。
    pub fn with_host(host: TestHost) -> Self {
        Self {
            runtime: Runtime::new(),
            host,
        }
    }

    /// 用现有 `Runtime` 与宿主替身创建测试应用。
    pub fn with_runtime_and_host(runtime: Runtime, host: TestHost) -> Self {
        Self { runtime, host }
    }

    /// 运行应用 setup，返回 setup 的结果。
    pub fn setup<R>(&mut self, setup: impl FnOnce() -> R) -> Result<R, MountError> {
        self.runtime.setup(setup)
    }

    /// 挂载一个 headless 根树。
    pub fn mount_headless(
        &mut self,
        root: impl FnOnce() -> MountResult<MountPlan> + 'static,
    ) -> Result<(), MountError> {
        self.runtime.mount(root)
    }

    /// 声明窗口目录。
    pub fn declare_windows(
        &mut self,
        declare: impl FnOnce(&mut WindowCatalog) -> Result<(), CatalogError>,
    ) -> Result<(), CatalogError> {
        self.runtime.declare_windows(declare)
    }

    /// 显示目录窗口；隐藏窗口恢复同一 activation，不重跑 factory。
    pub fn show(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        self.runtime.show(key)
    }

    /// 取得一个窗口的测试视图；窗口已关闭时拒绝。
    pub fn window(&mut self, window: WindowCtx) -> Result<TestWindow<'_>, TestError> {
        if !self.runtime.window_alive(window) {
            return Err(TestError::Closed(window.key()));
        }
        Ok(TestWindow::new(self, window))
    }

    /// 取得 headless 根树的测试视图。
    pub fn root(&mut self) -> TestWindow<'_> {
        TestWindow::root(self)
    }

    /// 指定窗口的已提交快照。
    pub fn snapshot_of(&self, window: WindowCtx) -> Result<PresentationSnapshot, WindowError> {
        self.runtime.presentation_of(window)
    }

    /// 结算本 turn 排队的窗口与会话请求。
    ///
    /// 顺序固定为窗口请求、会话请求；任务交付与文件对话框保持显式调用，
    /// 避免测试宿主吞掉待观察的请求。失败不回滚已经应用的部分。
    pub fn settle(&mut self) -> Result<(), TestError> {
        self.runtime.apply_window_requests()?;
        self.runtime.apply_session_requests()?;
        Ok(())
    }

    /// 交付 worker 结果；阻塞到当前任务批次完成。
    pub fn settle_tasks(&mut self) -> Result<DeliveryReport, MountError> {
        self.runtime.settle_tasks()
    }

    /// 设置应用外观；进入快照并推进受影响的树 revision。
    pub fn set_appearance(
        &mut self,
        appearance: Appearance,
    ) -> Result<zenui::TurnReport, TestError> {
        let report = self.runtime.set_appearance(appearance)?;
        self.settle()?;
        Ok(report)
    }

    /// 取出宿主文件对话框请求；请求只能由事件或交付处理器发起。
    pub fn take_file_dialog_requests(&mut self) -> Vec<FileDialogRequest> {
        self.runtime.take_file_dialog_requests()
    }

    /// 完成一个文件对话框请求；结果经 `settle_tasks` 交付。
    pub fn complete_file_dialog(
        &mut self,
        request: FileDialogRequest,
        outcome: FileDialogOutcome,
    ) -> Result<(), TestError> {
        self.runtime
            .complete_file_dialog_request(request, outcome)?;
        Ok(())
    }

    /// 宿主替身。
    pub fn host(&self) -> &TestHost {
        &self.host
    }

    /// 可变宿主替身。
    pub fn host_mut(&mut self) -> &mut TestHost {
        &mut self.host
    }

    /// 取回底层 `Runtime`，用于交给真实宿主。
    pub fn into_runtime(self) -> Runtime {
        self.runtime
    }

    pub(crate) fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    pub(crate) fn runtime_mut(&mut self) -> &mut Runtime {
        &mut self.runtime
    }
}
