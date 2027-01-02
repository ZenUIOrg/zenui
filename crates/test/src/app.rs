//! 测试应用：唯一持有 `Runtime` 与宿主替身。

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::Duration;

use zenui::presentation::{Appearance, NodeId, PresentationSnapshot, SnapshotNode};
use zenui::view::{PartContext, PartRenderer};
use zenui::{
    CatalogError, DeliveryReport, FakeClock, FileDialogOutcome, FileDialogRequest, MountError,
    MountPlan, MountResult, Runtime, ScrollRequest, ScrollRequestKind, TurnError, TurnReport,
    WindowCatalog, WindowCtx, WindowError,
};
use zenui_render::accessibility::{self, AccessibilitySnapshot};
use zenui_render::{
    FontAsset, HoverConvergenceKey, HoverOscillationDiagnostic, InteractionPaths, LiveRegion,
    Point, Scene, SceneCache, SceneEnv, SceneKey, ScrollBehaviorVal, ScrollOffset, SnapScrollKind,
    TextAssets,
};

use crate::host::{TreeHostState, TreeId};
use crate::{TestError, TestHost, TestWindow};

/// 随 `zenui-test` 分发的固定字体；测试不依赖系统字体。
fn bundled_assets() -> TextAssets {
    TextAssets::new("Tuffy").with_font(FontAsset::new(include_bytes!("../assets/Tuffy.ttf")))
}

/// 一次输入在结算后的记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    /// 输入名，例如 `key Tab`、`click`、`focus`。
    pub input: String,
    /// 输入自身或结算阶段是否推进了已提交帧。
    pub changed: bool,
    /// 结算的收敛轮数。
    pub rounds: usize,
    /// 结算后的已提交 revision。
    pub revision: u64,
}

/// 一次实时区域播报：读屏在 `status` 与 `alert` 上读到的文本变化。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    /// 播报优先级。
    pub politeness: LiveRegion,
    /// 播报文本。
    pub text: String,
}

/// 交互记录：结算结果与播报，按输入顺序追加。
#[derive(Default)]
struct InteractionLog {
    recording: bool,
    pending: Option<String>,
    settled: Vec<Settled>,
    announced: Vec<Announcement>,
    /// 每个实时区域上一次读到的文本。
    live: HashMap<NodeId, String>,
    /// 上一次结算后的 revision；输入自身的提交发生在结算之前。
    last_revision: Option<u64>,
}

/// 一个单线程的测试应用。
///
/// `TestApp` 拥有 `Runtime`；所有输入注入、窗口请求结算与快照读取都经这里。
/// 它不创建原生窗口、不初始化 GPU，也不启用 runtime 的 `test-support`
/// feature。
pub struct TestApp {
    runtime: Runtime,
    host: TestHost,
    /// 每个树惰性构造自己的 `SceneCache`；资产在这里校验后按树克隆。
    text_assets: TextAssets,
    log: InteractionLog,
}

impl Default for TestApp {
    fn default() -> Self {
        Self::new()
    }
}

/// 一次 [`TestApp::settle`] 的阶段化结果。
///
/// 观察与锚点事实的处理器错误不再被丢弃：每个阶段保留自己的
/// [`TurnReport`]，`changed` 与轮次供收敛断言使用。结算失败不会回退已经
/// 提交的帧；报告只记录停止点与错误。
#[derive(Clone, Debug, Default)]
pub struct SettleReport {
    rounds: usize,
    window_requests: usize,
    session_requests: usize,
    observation_changed: bool,
    anchor_facts_changed: bool,
    observation_turns: Vec<TurnReport>,
    anchor_fact_turns: Vec<TurnReport>,
}

impl SettleReport {
    /// 实际运行的收敛轮数；零表示没有需要结算的观察或事实。
    pub const fn rounds(&self) -> usize {
        self.rounds
    }

    /// 本次结算应用的窗口请求数。
    pub const fn window_requests(&self) -> usize {
        self.window_requests
    }

    /// 本次结算应用的会话请求数。
    pub const fn session_requests(&self) -> usize {
        self.session_requests
    }

    /// 本阶段是否推进了已提交帧。
    pub const fn changed(&self) -> bool {
        self.observation_changed || self.anchor_facts_changed
    }

    /// 受控观察是否产生了提交。
    pub const fn observation_changed(&self) -> bool {
        self.observation_changed
    }

    /// 锚点事实是否产生了提交。
    pub const fn anchor_facts_changed(&self) -> bool {
        self.anchor_facts_changed
    }

    /// 每轮观察交付的原始报告。
    pub fn observation_turns(&self) -> &[TurnReport] {
        &self.observation_turns
    }

    /// 每个事实目标的原始报告。
    pub fn anchor_fact_turns(&self) -> &[TurnReport] {
        &self.anchor_fact_turns
    }

    /// 所有阶段的处理器错误，按交付顺序。
    pub fn errors(&self) -> impl Iterator<Item = &TurnError> {
        self.observation_turns
            .iter()
            .chain(self.anchor_fact_turns.iter())
            .flat_map(TurnReport::errors)
    }

    /// 是否没有处理器错误。
    pub fn is_ok(&self) -> bool {
        self.errors().next().is_none()
    }
}

impl TestApp {
    /// 创建一个空的测试应用。
    pub fn new() -> Self {
        Self {
            runtime: Runtime::with_clock(FakeClock::new()),
            host: TestHost::new(),
            text_assets: bundled_assets(),
            log: InteractionLog::default(),
        }
    }

    /// 用应用提供的字体资产创建测试应用；构造期校验资产。
    pub fn with_text_assets(assets: TextAssets) -> Result<Self, TestError> {
        // 校验一次；每棵树随后按同一资产构造自己的缓存。
        SceneCache::with_text_assets(assets.clone())?;
        Ok(Self {
            runtime: Runtime::with_clock(FakeClock::new()),
            host: TestHost::new(),
            text_assets: assets,
            log: InteractionLog::default(),
        })
    }

    /// 用现有 `Runtime` 创建测试应用；这是应用与测试宿主之间的迁移通道。
    pub fn with_runtime(runtime: Runtime) -> Self {
        Self {
            runtime,
            host: TestHost::new(),
            text_assets: bundled_assets(),
            log: InteractionLog::default(),
        }
    }

    /// 创建一个带宿主替身的空测试应用。
    pub fn with_host(host: TestHost) -> Self {
        Self {
            runtime: Runtime::with_clock(FakeClock::new()),
            host,
            text_assets: bundled_assets(),
            log: InteractionLog::default(),
        }
    }

    /// 用现有 `Runtime` 与宿主替身创建测试应用。
    pub fn with_runtime_and_host(runtime: Runtime, host: TestHost) -> Self {
        Self {
            runtime,
            host,
            text_assets: bundled_assets(),
            log: InteractionLog::default(),
        }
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

    /// 挂载一个只交出 [`PartContext`]、自身不产出元素的部件组件。
    ///
    /// `part` 接收调用方的渲染入口并挂载部件组件（部件组件的 `render` 参数
    /// 就是它）；`element` 用收到的上下文构建调用方自己的元素。合并后的
    /// 最终元素进入 headless 根树，校验读到的就是它。
    pub fn mount_part(
        &mut self,
        part: impl FnOnce(PartRenderer) -> MountResult<MountPlan> + 'static,
        element: impl FnOnce(PartContext) -> MountResult<MountPlan> + 'static,
    ) -> Result<(), MountError> {
        self.mount_headless(move || part(PartRenderer::from(element)))
    }

    /// 注册一个应用级命令处理器；必须在首个窗口或根树启动前调用。
    pub fn on_app_command<R>(
        &mut self,
        id: &'static str,
        handler: impl FnMut(&mut zenui::CommandEvent) -> R + 'static,
    ) -> Result<(), zenui::CommandError>
    where
        R: zenui::view::IntoHandlerOutcome,
    {
        self.runtime.on_app_command(id, handler)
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

    /// 当前 runtime 的假时钟句柄；用生产时钟注入的测试应用返回 `None`。
    pub fn clock(&self) -> Option<FakeClock> {
        self.runtime.fake_clock()
    }

    /// 推进假时钟，不自动结算；随后调用 [`TestApp::tick`]。
    ///
    /// 返回是否推进了 headless 假时钟；生产时钟没有可推进入口。
    pub fn advance_time(&mut self, delta: Duration) -> bool {
        self.runtime.fake_clock().is_some_and(|clock| {
            clock.advance(delta);
            true
        })
    }

    /// 把假时钟设到 `now`；用于回溯与跨越大间隔的测试。
    pub fn set_time(&mut self, now: Duration) -> bool {
        self.runtime.fake_clock().is_some_and(|clock| {
            clock.set(now);
            true
        })
    }

    /// 驱动一次 runtime tick，再结算窗口、会话与滚动请求。
    ///
    /// 这是公共测试宿主的截止结算入口：测试先推进假时钟，再调用它；到期
    /// 的组件计时器与应用延迟任务走真实 runtime 路径，不经过组件私有
    /// `advance`。
    pub fn tick(&mut self) -> Result<TurnReport, TestError> {
        let report = self.runtime.dispatch_tick().map_err(TestError::Dispatch)?;
        self.settle_checked()?;
        Ok(report)
    }

    /// 结算并拒绝处理器错误；成功时不返回报告。
    ///
    /// 内部宿主入口（点击、键事件、关闭）使用本方法，保证观察或事实处理器
    /// 的失败不会在下一次 API 调用前静默丢失。需要读取轮次与原始报告的
    /// 测试直接调用 [`TestApp::settle`]。
    ///
    /// # Errors
    ///
    /// 收敛失败或任一阶段报告处理器错误。
    pub fn settle_checked(&mut self) -> Result<(), TestError> {
        let report = self.settle()?;
        if report.is_ok() {
            Ok(())
        } else {
            Err(TestError::Report {
                phase: "settle",
                errors: report.errors().cloned().collect(),
            })
        }
    }

    /// 结算中段复合输入（如 `key` 的 `keydown` 与 `keyup` 之间）但不向交互轨迹追加独立记录。
    pub(crate) fn settle_checked_quiet(&mut self) -> Result<(), TestError> {
        let report = self.settle_inner()?;
        if report.is_ok() {
            Ok(())
        } else {
            Err(TestError::Report {
                phase: "settle",
                errors: report.errors().cloned().collect(),
            })
        }
    }

    /// 结算本 turn 排队的窗口、会话与滚动请求，并驱动受控观察与锚点事实。
    ///
    /// 顺序固定为窗口请求、会话请求、滚动请求，然后是有界收敛循环：结算
    /// 受控打开来源的提交观察，为每个可见窗口与 headless 根树构建 CPU 场景，
    /// 取样锚点事实并交回 runtime。事实处理器可能提交新的状态，循环因此
    /// 有上限；超限返回显式错误而不是无限重绘。
    ///
    /// 与旧入口不同，观察与锚点事实的 [`TurnReport`] 保留在返回的
    /// [`SettleReport`] 中，处理器错误不会因为只读取 `changed()` 而丢失。
    /// 任务交付与文件对话框保持显式调用，避免测试宿主吞掉待观察的请求。
    ///
    /// # Errors
    ///
    /// 窗口/会话/滚动请求或场景构建失败；收敛超限返回
    /// [`TestError::FactFeedback`]。处理器错误在成功返回的报告里。
    pub fn settle(&mut self) -> Result<SettleReport, TestError> {
        let outcome = self.settle_inner();
        if self.log.recording {
            let revision = self.committed_revision();
            self.log.settled.push(Settled {
                input: self
                    .log
                    .pending
                    .take()
                    .unwrap_or_else(|| "settle".to_owned()),
                changed: self.log.last_revision != Some(revision)
                    || outcome.as_ref().is_ok_and(SettleReport::changed),
                rounds: outcome.as_ref().map_or(0, SettleReport::rounds),
                revision,
            });
            self.log.last_revision = Some(revision);
            self.record_announcements();
        }
        outcome
    }

    fn settle_inner(&mut self) -> Result<SettleReport, TestError> {
        let mut report = SettleReport {
            window_requests: self.runtime.apply_window_requests()?,
            session_requests: self.runtime.apply_session_requests()?,
            ..SettleReport::default()
        };
        self.apply_scroll_requests()?;
        const MAX_FACT_ROUNDS: usize = 8;
        for round in 0..MAX_FACT_ROUNDS {
            report.rounds = round + 1;
            let observations = self
                .runtime
                .settle_observations()
                .map_err(TestError::Mount)?;
            let observation_changed = observations.changed();
            report.observation_changed |= observation_changed;
            report.observation_turns.push(observations);
            let (facts_changed, fact_turns) = self.settle_scene_facts()?;
            report.anchor_facts_changed |= facts_changed;
            report.anchor_fact_turns.extend(fact_turns);
            if !observation_changed && !facts_changed {
                return Ok(report);
            }
        }
        Err(TestError::FactFeedback)
    }

    /// 为可见树构建当前场景并交回锚点事实；返回是否有事实改变已提交帧，
    /// 以及每个目标的原始 turn 报告。
    ///
    /// 读取 `scene`/UIA 不再是事实接线的必要条件：结算本身先构建场景，再
    /// 采样每个已登记接收根。失败场景保留上一次成功证据并返回错误，不在
    /// 失败帧上猜测 `false`。
    fn settle_scene_facts(&mut self) -> Result<(bool, Vec<TurnReport>), TestError> {
        let mut targets: Vec<Option<WindowCtx>> = Vec::new();
        if self.runtime.root_mounted() {
            targets.push(None);
        }
        for info in self.runtime.windows() {
            if self.runtime.window_visible(info.window) {
                targets.push(Some(info.window));
            }
        }
        let mut changed = false;
        let mut turns = Vec::new();
        for target in targets {
            // 场景构建即使没有锚点订阅也执行：结算后的 `scene` 读取与事实
            // 使用同一份已提交几何。
            let scene_sequence = match self.scene_for(target) {
                Ok(scene) => scene.sequence(),
                Err(TestError::NoInterface) => continue,
                Err(error) => return Err(error),
            };
            let subscriptions = self
                .runtime
                .anchor_fact_subscriptions(target)
                .map_err(TestError::Window)?;
            if subscriptions.is_empty() {
                continue;
            }
            let mut facts = Vec::with_capacity(subscriptions.len());
            for subscription in subscriptions {
                let Some(anchor) = subscription.anchor() else {
                    continue;
                };
                let scene = match self.scene_for(target) {
                    Ok(scene) => scene,
                    Err(TestError::NoInterface) => break,
                    Err(error) => return Err(error),
                };
                let visible = scene.anchor_visibility(anchor).is_visible();
                facts.push(zenui::AnchorFact::new(
                    subscription.receiver(),
                    anchor,
                    subscription.relation_revision(),
                    scene_sequence,
                    visible,
                ));
            }
            let report = self
                .runtime
                .dispatch_anchor_facts(target, &facts)
                .map_err(TestError::Window)?;
            changed |= report.changed();
            turns.push(report);
        }
        Ok((changed, turns))
    }

    /// 应用运行时排队的滚动请求；目标在场景里不可见时忽略。
    fn apply_scroll_requests(&mut self) -> Result<(), TestError> {
        for request in self.runtime.take_scroll_requests() {
            self.apply_scroll_request(None, request)?;
        }
        let windows: Vec<WindowCtx> = self
            .runtime
            .windows()
            .into_iter()
            .map(|info| info.window)
            .collect();
        for window in windows {
            if !self.runtime.window_alive(window) {
                continue;
            }
            let requests = self.runtime.take_scroll_requests_of(window)?;
            for request in requests {
                self.apply_scroll_request(Some(window), request)?;
            }
        }
        Ok(())
    }

    /// 按意图应用一条滚动请求：显露走场景计算，偏移命令写宿主容器状态。
    fn apply_scroll_request(
        &mut self,
        target: Option<WindowCtx>,
        request: ScrollRequest,
    ) -> Result<(), TestError> {
        match request.kind() {
            ScrollRequestKind::Reveal => self.reveal(target, request.target()),
            ScrollRequestKind::To { x, y } => {
                self.scroll_container_to_request(target, request.target(), (x, y), None);
                Ok(())
            }
            ScrollRequestKind::By { dx, dy } => {
                self.scroll_container_to_request(target, request.target(), (0, 0), Some((dx, dy)));
                Ok(())
            }
            // 未来意图由新宿主按同一条 seam 扩展；测试宿主静默忽略。
            _ => Ok(()),
        }
    }

    /// 引用滚动命令：按当前场景的容器范围、吸附规则与 `scroll-behavior` 写入或启动平滑过渡。
    fn scroll_container_to_request(
        &mut self,
        target: Option<WindowCtx>,
        node: NodeId,
        destination: (i32, i32),
        delta: Option<(i32, i32)>,
    ) {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let active_target = self
            .host
            .tree(id)
            .and_then(|state| state.smooth_scroll.target_offset(Some(node)));
        let planned = {
            let scene = match self.scene_for(target) {
                Ok(scene) => scene,
                Err(_) => return,
            };
            let Some(container) = scene.scroll_container(Some(node)).copied() else {
                return;
            };
            let current = container.offset();
            let base = active_target
                .map(|off| container.clamp(off))
                .unwrap_or(current);
            let (wanted, kind) = match delta {
                Some((dx, dy)) => (
                    ScrollOffset::new(base.x().saturating_add(dx), base.y().saturating_add(dy)),
                    SnapScrollKind::Directional,
                ),
                None => (
                    ScrollOffset::new(destination.0, destination.1),
                    SnapScrollKind::Endpoint,
                ),
            };
            let dest = scene.snap_offset_for(Some(node), base, wanted, kind);
            (current, dest, container.scroll_behavior())
        };
        self.apply_programmatic_scroll(target, Some(node), planned.0, planned.1, planned.2);
    }

    fn apply_programmatic_scroll(
        &mut self,
        target: Option<WindowCtx>,
        container: Option<NodeId>,
        current: ScrollOffset,
        dest: ScrollOffset,
        behavior: ScrollBehaviorVal,
    ) {
        let reduced_motion = self.host.preferences().reduced_motion();
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        if behavior == ScrollBehaviorVal::Smooth && !reduced_motion {
            let immediate = self
                .host
                .tree_state(id)
                .smooth_scroll
                .start(container, current, dest, false);
            if let Some(final_offset) = immediate {
                self.set_container_scroll(target, container, final_offset);
            }
            return;
        }
        self.set_container_scroll(target, container, dest);
    }

    fn reveal(
        &mut self,
        target: Option<WindowCtx>,
        node: zenui::presentation::NodeId,
    ) -> Result<(), TestError> {
        let snapshot = match target {
            Some(window) => self.runtime.presentation_of(window)?,
            None => self.runtime.presentation()?,
        };
        if snapshot.node(node).is_none() {
            return Ok(());
        }
        // 窗口树以 topmost 模态根为显露上界；headless 根树没有窗口作用域，
        // 与真实宿主的窗口路径共用同一份场景显露计算。
        let boundary =
            target.and_then(|window| self.runtime.topmost_modal_root_in(window).ok().flatten());
        let changes: Vec<(
            Option<NodeId>,
            ScrollOffset,
            ScrollOffset,
            ScrollBehaviorVal,
        )> = {
            let scene = self.scene_for(target)?;
            let allow_smooth = scene.caret(node).is_none();
            scene
                .scroll_offsets_to_reveal_within(node, boundary)
                .into_iter()
                .map(|(container, dest)| {
                    let (current, behavior) = scene.scroll_container(container).map_or(
                        (ScrollOffset::ZERO, ScrollBehaviorVal::Auto),
                        |sc| {
                            let effective = if allow_smooth {
                                sc.scroll_behavior()
                            } else {
                                ScrollBehaviorVal::Auto
                            };
                            (sc.offset(), effective)
                        },
                    );
                    (container, current, dest, behavior)
                })
                .collect()
        };
        for (container, current, dest, behavior) in changes {
            self.apply_programmatic_scroll(target, container, current, dest, behavior);
        }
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
        self.settle_checked()?;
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

    /// 开始记录每次输入的结算结果与实时区域播报。
    ///
    /// 记录开启后每次结算都读一次辅助功能树；不开启时没有额外工作。
    pub fn record_interactions(&mut self) {
        self.log.recording = true;
        self.log.last_revision = Some(self.committed_revision());
    }

    /// 自开始记录以来每次输入的结算结果。
    pub fn settled(&self) -> &[Settled] {
        &self.log.settled
    }

    /// 自开始记录以来读屏会读到的实时区域文本，按出现顺序。
    pub fn announced(&self) -> &[Announcement] {
        &self.log.announced
    }

    /// 标记下一次结算属于哪个输入；只在记录开启时保存。
    pub(crate) fn note_input(&mut self, input: impl Into<String>) {
        if self.log.recording {
            self.log.pending = Some(input.into());
        }
    }

    /// 全部可见树里最大的已提交 revision。
    fn committed_revision(&self) -> u64 {
        let mut revision = 0;
        if self.runtime.root_mounted()
            && let Ok(snapshot) = self.runtime.presentation()
        {
            revision = revision.max(snapshot.revision());
        }
        for info in self.runtime.windows() {
            if self.runtime.window_visible(info.window)
                && let Ok(snapshot) = self.runtime.presentation_of(info.window)
            {
                revision = revision.max(snapshot.revision());
            }
        }
        revision
    }

    /// 读每个实时区域当前的文本；与上一次不同的非空文本是一次播报。
    fn record_announcements(&mut self) {
        let mut targets: Vec<Option<WindowCtx>> = Vec::new();
        if self.runtime.root_mounted() {
            targets.push(None);
        }
        for info in self.runtime.windows() {
            if self.runtime.window_visible(info.window) {
                targets.push(Some(info.window));
            }
        }
        let mut live = Vec::new();
        for target in targets {
            let Ok(tree) = self.a11y_for(target) else {
                continue;
            };
            for node in tree.iter() {
                let (Some(id), Some(politeness)) = (node.node_id(), node.live_region()) else {
                    continue;
                };
                live.push((
                    id,
                    politeness,
                    node.live_text().unwrap_or_default().trim().to_owned(),
                ));
            }
        }
        let seen: HashSet<NodeId> = live.iter().map(|(id, _, _)| *id).collect();
        self.log.live.retain(|id, _| seen.contains(id));
        for (id, politeness, text) in live {
            let previous = self.log.live.insert(id, text.clone());
            if !text.is_empty() && previous.as_deref() != Some(text.as_str()) {
                self.log.announced.push(Announcement { politeness, text });
            }
        }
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

    /// 推进根树场景动效时钟、按当前交互/悬停收敛重建场景并交付 Presence 完成事实。
    pub fn advance_motion(&mut self, delta: std::time::Duration) -> Result<&Scene, TestError> {
        self.advance_motion_for(None, delta)
    }

    pub(crate) fn advance_motion_for(
        &mut self,
        target: Option<WindowCtx>,
        delta: std::time::Duration,
    ) -> Result<&Scene, TestError> {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let (width, height) = match target {
            Some(window) => self
                .runtime
                .windows()
                .into_iter()
                .find(|info| {
                    info.window.key() == window.key()
                        && info.window.activation() == window.activation()
                })
                .map_or((900, 700), |info| info.spec.size()),
            None => (900, 700),
        };
        self.host.ensure_tree(id, width, height);
        let assets = self.text_assets.clone();
        let state = self.host.tree_state(id);
        let cache = state.scene_cache.get_or_insert_with(|| {
            SceneCache::with_text_assets(assets)
                .expect("text assets were validated when the test app was created")
        });
        cache.advance(delta);
        for (container, offset) in state.smooth_scroll.advance(delta) {
            match container {
                None => {
                    if state.scroll != offset.y() {
                        state.scroll = offset.y();
                        state.env_generation += 1;
                    }
                }
                Some(node) => {
                    let moved = state.container_offsets.get(&node).copied() != Some(offset);
                    if moved {
                        state.container_offsets.insert(node, offset);
                        state.env_generation += 1;
                    }
                    let finished = state.smooth_scroll.target_offset(Some(node)).is_none();
                    if moved || finished {
                        queue_test_scroll_event(state, node, moved, finished);
                    }
                }
            }
        }
        state.scene_key = None;
        self.scene_for(target)
    }

    pub(crate) fn scene_for(&mut self, target: Option<WindowCtx>) -> Result<&Scene, TestError> {
        let snapshot = match target {
            Some(window) => self.runtime.presentation_of(window)?,
            None => self.runtime.presentation()?,
        };
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let (width, height) = match target {
            Some(window) => self
                .runtime
                .windows()
                .into_iter()
                .find(|info| {
                    info.window.key() == window.key()
                        && info.window.activation() == window.activation()
                })
                .map_or((900, 700), |info| info.spec.size()),
            None => (900, 700),
        };
        self.host.ensure_tree(id, width, height);
        let preferences = self.host.preferences();
        let direction = self.host.direction();
        let focus_visible = match target {
            Some(window) => self.runtime.focus_visible_in(window).unwrap_or(false),
            None => self.runtime.focus_visible(),
        };
        let keyboard_pressed = self.runtime.keyboard_pressed_node(target);
        let icons_version = self.host.icons().version();
        let images_version = self.host.images().version();
        let (
            viewport,
            scroll,
            container_offsets,
            env_generation,
            pointer,
            hovered,
            pressed,
            paths,
            conv_key,
        ) = {
            let state = self.host.tree_state(id);
            if state.last_focus_visible != focus_visible {
                state.last_focus_visible = focus_visible;
                state.env_generation += 1;
            }
            let conv_key = state.pointer.map(|point| {
                let sig = test_non_pointer_env_sig(
                    state,
                    &snapshot,
                    direction,
                    preferences,
                    keyboard_pressed,
                    icons_version,
                    images_version,
                );
                HoverConvergenceKey::new(point, snapshot.revision(), state.viewport, sig)
            });
            match conv_key {
                Some(ck) => {
                    state.hover_convergence.unlock_if_key_differs(ck);
                    if let Some(locked_hover) = state.hover_convergence.locked_hover_for(ck) {
                        state.hovered = locked_hover;
                    }
                }
                None => {
                    state.hover_convergence.reset();
                }
            }
            refresh_interaction_paths(&snapshot, state, keyboard_pressed);
            (
                state.viewport,
                state.scroll,
                state
                    .container_offsets
                    .iter()
                    .map(|(node, offset)| (*node, *offset))
                    .collect::<Vec<_>>(),
                state.env_generation,
                state.pointer,
                state.hovered,
                state.pressed.or(keyboard_pressed),
                state.interaction.clone(),
                conv_key,
            )
        };
        let key = SceneKey::new(snapshot.revision(), env_generation, paths.generation())
            .with_asset_versions(icons_version, images_version);
        if self.host.tree(id).and_then(|state| state.scene_key) == Some(key) {
            return Ok(self
                .host
                .tree(id)
                .and_then(|state| state.scene.as_ref())
                .expect("matching scene key has a cached scene"));
        }
        // 与真实宿主一致：外观选择内建主题，场景从主题派生绘制调色板。
        let theme = match snapshot.appearance() {
            Appearance::Dark => zenui::style::theme::Theme::dark(),
            Appearance::Light => zenui::style::theme::Theme::light(),
        };
        let base_env = SceneEnv::default()
            .with_hovered(hovered)
            .with_pressed(pressed)
            .with_focus_visible(focus_visible)
            .with_direction(direction)
            .with_icons(self.host.icons().clone())
            .with_images(self.host.images().clone())
            .with_scroll_offset(scroll)
            .with_scroll_offsets(container_offsets)
            .with_text_scale_percent(preferences.text_scale_percent())
            .with_high_contrast(preferences.high_contrast())
            .with_forced_colors(preferences.forced_colors())
            .with_reduced_motion(preferences.reduced_motion())
            .with_env_generation(env_generation)
            .with_theme(theme);
        // 测试宿主也是 presentation 消费者：发布单位携带 delta，保留布局
        // 因此与真实宿主走同一条路径。
        let update = match target {
            Some(window) => self.runtime.presentation_update_of(window)?,
            None => self.runtime.presentation_update()?,
        };
        debug_assert_eq!(update.snapshot().revision(), snapshot.revision());
        let assets = self.text_assets.clone();
        let state = self.host.tree_state(id);
        let mut oscillation_recorded = false;
        let scene = if let (Some(point), Some(ck)) = (pointer, conv_key) {
            let saved_hovered = state.hovered;
            let motion_cp = state
                .scene_cache
                .get_or_insert_with(|| {
                    SceneCache::with_text_assets(assets.clone())
                        .expect("text assets were validated when the test app was created")
                })
                .motion_checkpoint();
            let mut convergence = std::mem::take(&mut state.hover_convergence);
            let result = convergence.resolve_with(
                ck,
                hovered,
                |candidate, first_pass| {
                    state.hovered = candidate;
                    refresh_interaction_paths(update.snapshot(), state, keyboard_pressed);
                    let env = base_env.clone().with_hovered(state.hovered);
                    let cache = state.scene_cache.get_or_insert_with(|| {
                        SceneCache::with_text_assets(assets.clone())
                            .expect("text assets were validated when the test app was created")
                    });
                    if !first_pass {
                        cache.restore_motion_checkpoint(motion_cp.clone());
                    }
                    Scene::build_cached_with_delta(
                        update.snapshot(),
                        first_pass.then(|| update.delta()).flatten(),
                        viewport,
                        &env,
                        &state.interaction,
                        cache,
                    )
                },
                |scene| scene.hit_test(point),
                |scene, node| scene.node(node).is_some(),
            );
            state.hover_convergence = convergence;
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(err) => {
                    state.hovered = saved_hovered;
                    refresh_interaction_paths(update.snapshot(), state, keyboard_pressed);
                    return Err(err.into());
                }
            };
            state.hovered = outcome.hovered;
            refresh_interaction_paths(update.snapshot(), state, keyboard_pressed);
            if let Some(diag) = outcome.oscillation {
                state.hover_diagnostics.push(diag);
                oscillation_recorded = true;
            }
            outcome.scene
        } else {
            state.hover_convergence.reset();
            let cache = state.scene_cache.get_or_insert_with(|| {
                SceneCache::with_text_assets(assets)
                    .expect("text assets were validated when the test app was created")
            });
            Scene::build_cached_with_delta(
                update.snapshot(),
                update.delta(),
                viewport,
                &base_env,
                &paths,
                cache,
            )?
        };
        let final_key = SceneKey::new(
            snapshot.revision(),
            env_generation,
            state.interaction.generation(),
        )
        .with_asset_versions(icons_version, images_version);
        // 与真实宿主一致：采用场景夹取后的每容器偏移，并丢弃已不在场景中
        // 的条目。值变化推进环境代际，让下一次缓存键跟随实际偏移。
        let live: Vec<(NodeId, ScrollOffset)> = scene
            .scroll_containers()
            .iter()
            .filter_map(|container| container.node().map(|node| (node, container.offset())))
            .collect();
        let mut adopted = false;
        let before_offsets = state.container_offsets.len();
        state
            .container_offsets
            .retain(|node, _| live.iter().any(|(candidate, _)| candidate == node));
        if state.container_offsets.len() != before_offsets {
            adopted = true;
        }
        for (node, offset) in live {
            match state.container_offsets.get_mut(&node) {
                Some(previous) if *previous != offset => {
                    *previous = offset;
                    adopted = true;
                }
                None if offset != ScrollOffset::ZERO => {
                    state.container_offsets.insert(node, offset);
                    adopted = true;
                }
                _ => {}
            }
        }
        if adopted {
            state.env_generation += 1;
            if oscillation_recorded && let Some(point) = pointer {
                let sig = test_non_pointer_env_sig(
                    state,
                    &snapshot,
                    direction,
                    preferences,
                    keyboard_pressed,
                    base_env.icons().version(),
                    base_env.images().version(),
                );
                state.hover_convergence.rekey_lock(HoverConvergenceKey::new(
                    point,
                    snapshot.revision(),
                    viewport,
                    sig,
                ));
            }
        }
        state.smooth_scroll.retain_containers(|container| {
            scene
                .scroll_container(container)
                .map(|sc| (sc.offset(), sc.max_offset()))
        });
        state.scene_key = Some(final_key);
        // 场景完成读数与元素布局几何在提交后交给 runtime；处理器提交的新状态只让
        // 下一次构建看到更新，不从场景构建路径递归重建。
        let entered: Vec<NodeId> = scene.entered_overlay_roots().to_vec();
        let exited: Vec<NodeId> = scene.exited_overlay_roots().to_vec();
        let geometries: Vec<(NodeId, zenui::ElementGeometry)> = scene
            .elements()
            .iter()
            .map(|el| {
                let r = el.rect();
                let rect = zenui::view::Rect::new(r.x, r.y, r.width, r.height);
                let cr = el.css_content_rect();
                let content_rect = zenui::view::Rect::new(cr.x, cr.y, cr.width, cr.height);
                let geom = if let Some(sc) = scene.scroll_container(Some(el.id())) {
                    let pb = sc.padding_box();
                    zenui::ElementGeometry {
                        rect,
                        content_rect,
                        scroll_offset: (sc.offset().x() as f32, sc.offset().y() as f32),
                        scroll_size: (sc.content_width(), sc.content_height()),
                        client_size: (pb.width, pb.height),
                    }
                } else {
                    zenui::ElementGeometry {
                        rect,
                        content_rect,
                        scroll_offset: (0.0, 0.0),
                        scroll_size: (r.width, r.height),
                        client_size: (r.width, r.height),
                    }
                };
                (el.id(), geom)
            })
            .collect();
        let pending_scrolls = std::mem::take(&mut state.pending_scroll_events);
        let scroll_metrics: Vec<_> = pending_scrolls
            .into_iter()
            .filter_map(|(node, emit_scroll, emit_scrollend)| {
                let sc = scene.scroll_container(Some(node))?;
                let pb = sc.padding_box();
                Some((
                    node,
                    emit_scroll,
                    emit_scrollend,
                    sc.offset().x() as f32,
                    sc.offset().y() as f32,
                    sc.content_width(),
                    sc.content_height(),
                    pb.width,
                    pb.height,
                ))
            })
            .collect();
        state.scene = Some(scene);
        let _ = self.runtime.sync_element_geometries(geometries);
        for (node, emit_scroll, emit_scrollend, sx, sy, sw, sh, cw, ch) in scroll_metrics {
            if emit_scroll {
                let _ = self
                    .runtime
                    .dispatch_scroll_node(node, sx, sy, sw, sh, cw, ch, false);
            }
            if emit_scrollend {
                let _ = self
                    .runtime
                    .dispatch_scroll_node(node, sx, sy, sw, sh, cw, ch, true);
            }
        }
        if !entered.is_empty() || !exited.is_empty() {
            self.runtime
                .dispatch_overlay_motion(target, &entered, &exited)
                .map_err(TestError::Window)?;
        }
        Ok(self
            .host
            .tree(id)
            .and_then(|state| state.scene.as_ref())
            .expect("the scene was just stored"))
    }

    pub(crate) fn a11y_for(
        &mut self,
        target: Option<WindowCtx>,
    ) -> Result<&AccessibilitySnapshot, TestError> {
        let snapshot = match target {
            Some(window) => self.runtime.presentation_of(window)?,
            None => self.runtime.presentation()?,
        };
        let (id, title, enabled) = match target {
            Some(window) => {
                let info = self.runtime.windows().into_iter().find(|info| {
                    info.window.key() == window.key()
                        && info.window.activation() == window.activation()
                });
                (
                    TreeId::window(window),
                    info.map_or_else(
                        || window.key().to_owned(),
                        |info| info.spec.title().to_owned(),
                    ),
                    self.runtime.window_visible(window),
                )
            }
            None => (TreeId::root(), "ZenUI root".to_owned(), true),
        };
        let key = {
            let scene = self.scene_for(target)?;
            scene.cache_key()
        };
        if self.host.tree(id).and_then(|state| state.a11y_key) == Some(key) {
            return Ok(self
                .host
                .tree(id)
                .and_then(|state| state.a11y.as_ref())
                .expect("matching accessibility key has a cached tree"));
        }
        let scene = self.scene_for(target)?;
        let tree = accessibility::build(&snapshot, scene, &title, enabled);
        let state = self.host.tree_state(id);
        state.a11y_key = Some(key);
        state.a11y = Some(tree);
        Ok(self
            .host
            .tree(id)
            .and_then(|state| state.a11y.as_ref())
            .expect("the accessibility tree was just stored"))
    }

    /// 隐藏后丢弃场景与退出记录；重新显示时按完整根重建，不残留旧画面。
    pub(crate) fn clear_tree_visuals(&mut self, target: Option<WindowCtx>) {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        self.host.clear_tree_visuals(id);
    }

    pub(crate) fn set_scroll(&mut self, target: Option<WindowCtx>, offset: i32) {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let state = self.host.tree_state(id);
        state.smooth_scroll.cancel(None);
        if state.scroll != offset {
            state.scroll = offset;
            state.env_generation += 1;
        }
    }

    /// 写入一个元素滚动容器的呈现偏移；`None` 复用窗口根路径。
    pub(crate) fn set_container_scroll(
        &mut self,
        target: Option<WindowCtx>,
        container: Option<NodeId>,
        offset: ScrollOffset,
    ) {
        let Some(container) = container else {
            self.set_scroll(target, offset.y());
            return;
        };
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let state = self.host.tree_state(id);
        state.smooth_scroll.cancel(Some(container));
        if state.container_offsets.get(&container).copied() != Some(offset) {
            state.container_offsets.insert(container, offset);
            state.env_generation += 1;
            queue_test_scroll_event(state, container, true, true);
        }
    }

    /// 经 `on:cut` 执行剪切，仅在未阻止默认且内存剪贴板写入成功后删除选区。
    pub(crate) fn cut_with_clipboard(
        &mut self,
        node: NodeId,
    ) -> Result<Result<TurnReport, zenui::DispatchError>, zenui_host::ClipboardError> {
        use zenui_host::ClipboardProvider;
        let clipboard = self.host.clipboard_mut();
        let mut write_err = None;
        let dispatched = self
            .runtime
            .dispatch_clipboard_cut_with_writer(node, |text| match clipboard.write_text(text) {
                Ok(()) => true,
                Err(err) => {
                    write_err = Some(err);
                    false
                }
            });
        if let Some(err) = write_err {
            return Err(err);
        }
        Ok(dispatched.map(|(report, _)| report))
    }

    /// 取走指定树自上次读取以来记录的悬停布局振荡诊断。
    pub(crate) fn take_hover_oscillation_diagnostics_for(
        &mut self,
        target: Option<WindowCtx>,
    ) -> Vec<HoverOscillationDiagnostic> {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        std::mem::take(&mut self.host.tree_state(id).hover_diagnostics)
    }

    /// 记录指针事件产生的 hover / press 瞬态（供场景 `InteractionPaths` 与 `:hover`/`:active` 读取）。
    pub(crate) fn update_pointer_interaction(
        &mut self,
        target: Option<WindowCtx>,
        kind: zenui::view::PointerEventKind,
        point: Point,
        hit: Option<NodeId>,
    ) {
        let id = match target {
            Some(window) => TreeId::window(window),
            None => TreeId::root(),
        };
        let state = self.host.tree_state(id);
        match kind {
            zenui::view::PointerEventKind::Move | zenui::view::PointerEventKind::Enter => {
                state.hover_convergence.unlock_if_point_differs(point);
                state.pointer = Some(point);
                state.hovered = hit;
            }
            zenui::view::PointerEventKind::Down => {
                state.hover_convergence.unlock_if_point_differs(point);
                state.pointer = Some(point);
                state.hovered = hit;
                state.pressed = hit;
            }
            zenui::view::PointerEventKind::Up => {
                state.hover_convergence.unlock_if_point_differs(point);
                state.pointer = Some(point);
                state.hovered = hit;
                state.pressed = None;
            }
            zenui::view::PointerEventKind::Cancel => {
                state.pressed = None;
                state.hover_convergence.reset();
            }
            zenui::view::PointerEventKind::Leave => {
                state.pointer = None;
                state.hovered = None;
                state.pressed = None;
                state.hover_convergence.reset();
            }
            zenui::view::PointerEventKind::LostCapture => {}
        }
    }
}

/// 为悬停收敛锁计算确定性的非指针环境签名（刻意排除 `hovered`）。
fn test_non_pointer_env_sig(
    state: &TreeHostState,
    snapshot: &PresentationSnapshot,
    direction: zenui_render::Direction,
    preferences: zenui_host::SystemPreferences,
    keyboard_pressed: Option<NodeId>,
    icons_version: u64,
    images_version: u64,
) -> u64 {
    struct Fnv1a(u64);
    impl Hasher for Fnv1a {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    let mut hasher = Fnv1a(0xcbf2_9ce4_8422_2325);
    state.env_generation.hash(&mut hasher);
    icons_version.hash(&mut hasher);
    images_version.hash(&mut hasher);
    state.scroll.hash(&mut hasher);
    for (node, offset) in &state.container_offsets {
        node.hash(&mut hasher);
        offset.x().hash(&mut hasher);
        offset.y().hash(&mut hasher);
    }
    state.pressed.or(keyboard_pressed).hash(&mut hasher);
    snapshot.focus().hash(&mut hasher);
    (snapshot.appearance() == Appearance::Dark).hash(&mut hasher);
    (direction == zenui_render::Direction::Rtl).hash(&mut hasher);
    preferences.text_scale_percent().hash(&mut hasher);
    preferences.high_contrast().hash(&mut hasher);
    preferences.reduced_motion().hash(&mut hasher);
    hasher.finish()
}

/// 从已提交快照推导最深节点到根的元素路径（与窗口宿主交互路径规则一致）。
fn node_path(snapshot: &PresentationSnapshot, target: Option<NodeId>) -> Vec<NodeId> {
    fn find_node(node: &SnapshotNode, target: NodeId, path: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(element) = node else {
            return false;
        };
        path.push(element.id());
        if element.id() == target
            || element
                .children()
                .any(|child| find_node(child, target, path))
        {
            return true;
        }
        path.pop();
        false
    }

    let Some(target) = target else {
        return Vec::new();
    };
    let mut path = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|node| find_node(node, target, &mut path))
    {
        path.reverse();
        path
    } else {
        Vec::new()
    }
}

/// 用当前快照与指针/键盘按压瞬态刷新交互路径；已卸载的悬停/按下目标自动清空，任一路径变化时推进 `generation`。
fn refresh_interaction_paths(
    snapshot: &PresentationSnapshot,
    state: &mut TreeHostState,
    keyboard_pressed: Option<NodeId>,
) {
    let hover = node_path(snapshot, state.hovered);
    let pointer_press = node_path(snapshot, state.pressed);
    if pointer_press.is_empty() {
        state.pressed = None;
    }
    let press = if pointer_press.is_empty() {
        node_path(snapshot, keyboard_pressed)
    } else {
        pointer_press
    };
    let focus = node_path(snapshot, snapshot.focus());
    if hover.is_empty() {
        state.hovered = None;
    }
    if state.interaction.hover_path() == hover.as_slice()
        && state.interaction.press_path() == press.as_slice()
        && state.interaction.focus_path() == focus.as_slice()
    {
        return;
    }
    let generation = state.interaction.generation().wrapping_add(1);
    state.interaction = InteractionPaths::new(hover, press, focus, generation);
}

/// 按节点合并排队一条元素滚动事件，待 `scene_for` 提交后派发给 runtime。
fn queue_test_scroll_event(
    state: &mut TreeHostState,
    node: NodeId,
    emit_scroll: bool,
    emit_scrollend: bool,
) {
    if !emit_scroll && !emit_scrollend {
        return;
    }
    if let Some(existing) = state
        .pending_scroll_events
        .iter_mut()
        .find(|(existing_node, _, _)| *existing_node == node)
    {
        existing.1 |= emit_scroll;
        existing.2 |= emit_scrollend;
    } else {
        state
            .pending_scroll_events
            .push((node, emit_scroll, emit_scrollend));
    }
}
