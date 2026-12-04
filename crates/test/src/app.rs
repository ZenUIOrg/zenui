//! 测试应用：唯一持有 `Runtime` 与宿主替身。

use std::time::Duration;

use zenui::presentation::{Appearance, NodeId, PresentationSnapshot};
use zenui::{
    CatalogError, DeliveryReport, FakeClock, FileDialogOutcome, FileDialogRequest, MountError,
    MountPlan, MountResult, Runtime, ScrollRequest, ScrollRequestKind, TurnReport, WindowCatalog,
    WindowCtx, WindowError,
};
use zenui_render::accessibility::{self, AccessibilitySnapshot};
use zenui_render::{
    FontAsset, InteractionPaths, Scene, SceneCache, SceneEnv, SceneKey, ScrollOffset, TextAssets,
};

use crate::host::TreeId;
use crate::{TestError, TestHost, TestWindow};

/// 随 `zenui-test` 分发的固定字体；测试不依赖系统字体。
fn bundled_assets() -> TextAssets {
    TextAssets::new("Tuffy").with_font(FontAsset::new(include_bytes!("../assets/Tuffy.ttf")))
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
            runtime: Runtime::with_clock(FakeClock::new()),
            host: TestHost::new(),
            text_assets: bundled_assets(),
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
        })
    }

    /// 用现有 `Runtime` 创建测试应用；这是应用与测试宿主之间的迁移通道。
    pub fn with_runtime(runtime: Runtime) -> Self {
        Self {
            runtime,
            host: TestHost::new(),
            text_assets: bundled_assets(),
        }
    }

    /// 创建一个带宿主替身的空测试应用。
    pub fn with_host(host: TestHost) -> Self {
        Self {
            runtime: Runtime::with_clock(FakeClock::new()),
            host,
            text_assets: bundled_assets(),
        }
    }

    /// 用现有 `Runtime` 与宿主替身创建测试应用。
    pub fn with_runtime_and_host(runtime: Runtime, host: TestHost) -> Self {
        Self {
            runtime,
            host,
            text_assets: bundled_assets(),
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
        self.settle()?;
        Ok(report)
    }

    /// 结算本 turn 排队的窗口、会话与滚动请求，并驱动受控观察与锚点事实。
    ///
    /// 顺序固定为窗口请求、会话请求、滚动请求，然后是有界收敛循环：结算
    /// 受控打开来源的提交观察，为每个可见窗口与 headless 根树构建 CPU 场景，
    /// 取样锚点事实并交回 runtime。事实处理器可能提交新的状态，循环因此
    /// 有上限；超限返回显式错误而不是无限重绘。任务交付与文件对话框保持
    /// 显式调用，避免测试宿主吞掉待观察的请求。
    pub fn settle(&mut self) -> Result<(), TestError> {
        self.runtime.apply_window_requests()?;
        self.runtime.apply_session_requests()?;
        self.apply_scroll_requests()?;
        const MAX_FACT_ROUNDS: usize = 8;
        for _ in 0..MAX_FACT_ROUNDS {
            let observations = self
                .runtime
                .settle_observations()
                .map_err(TestError::Mount)?;
            let facts = self.settle_scene_facts()?;
            if !observations.changed() && !facts {
                return Ok(());
            }
        }
        Err(TestError::FactFeedback)
    }

    /// 为可见树构建当前场景并交回锚点事实；返回是否有事实改变已提交帧。
    ///
    /// 读取 `scene`/UIA 不再是事实接线的必要条件：结算本身先构建场景，再
    /// 采样每个已登记接收根。失败场景保留上一次成功证据并返回错误，不在
    /// 失败帧上猜测 `false`。
    fn settle_scene_facts(&mut self) -> Result<bool, TestError> {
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
        }
        Ok(changed)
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

    /// 引用滚动命令：按当前场景的容器范围夹取后写入测试宿主偏移。
    fn scroll_container_to_request(
        &mut self,
        target: Option<WindowCtx>,
        node: NodeId,
        destination: (i32, i32),
        delta: Option<(i32, i32)>,
    ) {
        let Some(container) = ({
            let scene = match self.scene_for(target) {
                Ok(scene) => scene,
                Err(_) => return,
            };
            scene.scroll_container(Some(node)).copied()
        }) else {
            return;
        };
        let current = container.offset();
        let wanted = match delta {
            Some((dx, dy)) => ScrollOffset::new(
                current.x().saturating_add(dx),
                current.y().saturating_add(dy),
            ),
            None => ScrollOffset::new(destination.0, destination.1),
        };
        let max = container.max_offset();
        let offset = ScrollOffset::new(wanted.x().clamp(0, max.x()), wanted.y().clamp(0, max.y()));
        self.set_container_scroll(target, Some(node), offset);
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
        let changes = {
            let scene = self.scene_for(target)?;
            scene.scroll_offsets_to_reveal_within(node, boundary)
        };
        for (container, offset) in changes {
            self.set_container_scroll(target, container, offset);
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
        let (viewport, scroll, container_offsets, env_generation) = {
            let state = self.host.tree(id).expect("tree state was just ensured");
            (
                state.viewport,
                state.scroll,
                state
                    .container_offsets
                    .iter()
                    .map(|(node, offset)| (*node, *offset))
                    .collect::<Vec<_>>(),
                state.env_generation,
            )
        };
        let key = SceneKey::new(snapshot.revision(), env_generation, 0);
        if self.host.tree(id).and_then(|state| state.scene_key) == Some(key) {
            return Ok(self
                .host
                .tree(id)
                .and_then(|state| state.scene.as_ref())
                .expect("matching scene key has a cached scene"));
        }
        let preferences = self.host.preferences();
        // 与真实宿主一致：外观选择内建主题，场景从主题派生绘制调色板。
        let theme = match snapshot.appearance() {
            Appearance::Dark => zenui::style::theme::Theme::dark(),
            Appearance::Light => zenui::style::theme::Theme::light(),
        };
        let env = SceneEnv::default()
            .with_direction(self.host.direction())
            .with_icons(self.host.icons().clone())
            .with_images(self.host.images().clone())
            .with_scroll_offset(scroll)
            .with_scroll_offsets(container_offsets)
            .with_text_scale_percent(preferences.text_scale_percent())
            .with_high_contrast(preferences.high_contrast())
            .with_reduced_motion(preferences.reduced_motion())
            .with_env_generation(env_generation)
            .with_theme(theme);
        let paths = InteractionPaths::default();
        // 测试宿主也是 presentation 消费者：发布单位携带 delta，保留布局
        // 因此与真实宿主走同一条路径。
        let update = match target {
            Some(window) => self.runtime.presentation_update_of(window)?,
            None => self.runtime.presentation_update()?,
        };
        debug_assert_eq!(update.snapshot().revision(), snapshot.revision());
        let assets = self.text_assets.clone();
        let state = self.host.tree_state(id);
        let cache = state.scene_cache.get_or_insert_with(|| {
            SceneCache::with_text_assets(assets)
                .expect("text assets were validated when the test app was created")
        });
        let scene = Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            viewport,
            &env,
            &paths,
            cache,
        )?;
        // 与真实宿主一致：采用场景夹取后的每容器偏移，并丢弃已不在场景中
        // 的条目。值变化推进环境代际，让下一次缓存键跟随实际偏移。
        let live: Vec<(NodeId, ScrollOffset)> = scene
            .scroll_containers()
            .iter()
            .filter_map(|container| container.node().map(|node| (node, container.offset())))
            .collect();
        let mut adopted = false;
        state
            .container_offsets
            .retain(|node, _| live.iter().any(|(candidate, _)| candidate == node));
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
        }
        state.scene_key = Some(key);
        state.scene = Some(scene);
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
        if state.container_offsets.get(&container).copied() != Some(offset) {
            state.container_offsets.insert(container, offset);
            state.env_generation += 1;
        }
    }
}
