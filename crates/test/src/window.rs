//! 单棵树上的测试视图。
//!
//! `TestWindow` 借用 `TestApp`，不拥有窗口或树状态；读操作总从当前已提交
//! 快照取值，注入操作完成后结算窗口与会话请求。

use zenui::presentation::{NodeId, PresentationSnapshot};
use zenui::view::{Code, Key};
use zenui::{
    CommandSource, Intent, Modifiers, RowWindow, TextKeyHint, TextPressHint, TurnReport, WindowCtx,
};
use zenui_host::{ClipboardProvider, multiline_text, single_line_text};
use zenui_render::{
    CaretMotion, Direction, HoverOscillationDiagnostic, Point, Scene, ScrollOffset, UserSelectVal,
    Visual,
};

use crate::scene_summary::SceneSummary;
use crate::{LookupError, TestApp, TestError, TestNode, TestTree};

/// 一棵树的测试视图。
///
/// 窗口视图覆盖目录窗口树；根视图覆盖 headless 根树。窗口专属方法在根视图
/// 上返回 [`TestError::NotAWindow`]。
pub struct TestWindow<'a> {
    app: &'a mut TestApp,
    target: TreeTarget,
}

#[derive(Clone, Copy)]
enum TreeTarget {
    Root,
    Window(WindowCtx),
}

impl<'a> TestWindow<'a> {
    pub(crate) fn new(app: &'a mut TestApp, window: WindowCtx) -> Self {
        Self {
            app,
            target: TreeTarget::Window(window),
        }
    }

    pub(crate) fn root(app: &'a mut TestApp) -> Self {
        Self {
            app,
            target: TreeTarget::Root,
        }
    }

    /// 窗口身份；根视图返回 `None`。
    pub fn window(&self) -> Option<WindowCtx> {
        match self.target {
            TreeTarget::Root => None,
            TreeTarget::Window(window) => Some(window),
        }
    }

    /// 推进 runtime 假时钟，不自动结算；随后调用 [`TestWindow::tick`]。
    pub fn advance_time(&mut self, delta: std::time::Duration) -> bool {
        self.app.advance_time(delta)
    }

    /// 把 runtime 假时钟设到 `now`；用于回溯与跨越大间隔的测试。
    pub fn set_time(&mut self, now: std::time::Duration) -> bool {
        self.app.set_time(now)
    }

    /// 驱动一次 runtime tick 并结算测试宿主请求。
    pub fn tick(&mut self) -> Result<TurnReport, TestError> {
        self.app.note_input("tick");
        self.app.tick()
    }

    /// 模拟原生窗口被隐藏：保留 activation、树与本地编辑状态，只停止输入、
    /// 呈现与截止工作。根树没有窗口可见性语义，返回 [`TestError::NotAWindow`]。
    pub fn hide(&mut self) -> Result<(), TestError> {
        match self.target {
            TreeTarget::Root => Err(TestError::NotAWindow),
            TreeTarget::Window(window) => {
                self.app
                    .runtime_mut()
                    .hide(window)
                    .map_err(TestError::Window)?;
                // 与真实宿主一致：隐藏后不再保留 overlay 退出记录与旧场景。
                self.app.clear_tree_visuals(Some(window));
                Ok(())
            }
        }
    }

    /// 模拟隐藏窗口重新显示；已打开的窗口恢复可见且不重跑 factory。
    ///
    /// 根树没有窗口可见性语义，返回 [`TestError::NotAWindow`]。
    pub fn show(&mut self) -> Result<(), TestError> {
        match self.target {
            TreeTarget::Root => Err(TestError::NotAWindow),
            TreeTarget::Window(window) => self
                .app
                .show(window.key())
                .map(|_| ())
                .map_err(TestError::Window),
        }
    }

    /// 当前已提交快照。
    pub fn snapshot(&self) -> Result<PresentationSnapshot, TestError> {
        match self.target {
            TreeTarget::Root => self.app.runtime().presentation().map_err(TestError::Mount),
            TreeTarget::Window(window) => self
                .app
                .runtime()
                .presentation_of(window)
                .map_err(TestError::Window),
        }
    }

    /// 当前已提交呈现的结构投影。
    pub fn tree(&self) -> Result<TestTree, TestError> {
        Ok(TestTree::from_snapshot(&self.snapshot()?))
    }

    /// 推进当前窗口/树场景的确定性动效时钟、执行悬停布局收敛并交付 Presence 进出场完成事实。
    pub fn advance_motion(&mut self, delta: std::time::Duration) -> Result<&Scene, TestError> {
        self.app.advance_motion_for(self.window_ctx(), delta)
    }

    /// 当前场景；按 `(revision, env generation, interaction generation)` 缓存。
    pub fn scene(&mut self) -> Result<&Scene, TestError> {
        self.app.scene_for(self.window_ctx())
    }

    /// 当前平台中立的辅助功能树。
    pub fn a11y(&mut self) -> Result<&zenui_render::AccessibilitySnapshot, TestError> {
        self.app.a11y_for(self.window_ctx())
    }

    /// 当前场景的确定性几何投影。
    pub fn scene_summary(&mut self) -> Result<SceneSummary, TestError> {
        let snapshot = self.snapshot()?;
        let window = self.window_ctx();
        let scene = self.app.scene_for(window)?;
        Ok(SceneSummary::from_scene(scene, &snapshot))
    }

    /// 在逻辑坐标处命中并派发 pointerdown + press + pointerup；返回 click turn 的报告。
    ///
    /// click 由 runtime 在 pointerup 后合成，与真实宿主走同一路径。
    pub fn click_at(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.click_at_with(x, y, Modifiers::default())
    }

    /// 带修饰键的点击；`Shift` 在文本输入已聚焦时扩展 selection。
    ///
    /// 与真实宿主相同：按下时从已提交场景算好 caret、词区间与逻辑段落区间，
    /// 按点击周期（1=单点、2=词、3=段、4=单点）在按下时刻即时应用选区；若抬起
    /// 合成的 `on:click`/`on:dblclick` 消费事件则回滚。修饰键同时进入指针输入与
    /// 合成 click 的 `ClickEvent::modifiers()`，组件可用它实现 Ctrl 切换与
    /// Shift 范围选择。
    pub fn click_at_with(
        &mut self,
        x: f32,
        y: f32,
        modifiers: Modifiers,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input(format!("click at ({x}, {y})"));
        let hit = {
            let scene = self.app.scene_for(self.window_ctx())?;
            let point = Point::new(x, y);
            scene.hit_test(point).and_then(|node| {
                let element = scene.node(node)?;
                let user_select = element.user_select();
                let caret = element.caret_index(point);
                let (word, line) =
                    if matches!(user_select, UserSelectVal::None | UserSelectVal::All) {
                        (None, None)
                    } else {
                        (
                            scene.word_range_at_point(node, point),
                            scene.paragraph_range_at_point(node, point),
                        )
                    };
                Some((
                    node,
                    element.visual(),
                    user_select,
                    TextPressHint::new(caret, word, line),
                ))
            })
        };
        let Some((node, visual, user_select, hint)) = hit else {
            return Err(TestError::NoHit { x, y });
        };
        let path = self.hit_path(x, y)?;
        let mut combined = self.pointer_dispatch(
            zenui::view::PointerEventKind::Down,
            zenui::view::PointerType::Mouse,
            1,
            x,
            y,
            Some(zenui::view::MouseButton::Primary),
            zenui::view::PointerButtons::new(true, false, false),
            path.clone(),
            modifiers,
        )?;
        let press_modifiers = if visual == Visual::TextInput && user_select == UserSelectVal::None {
            Modifiers::new(
                false,
                modifiers.control(),
                modifiers.alt(),
                modifiers.meta(),
            )
        } else {
            modifiers
        };
        let press_report =
            self.app
                .runtime_mut()
                .dispatch_intent(Intent::press_with_pointer_id(
                    node,
                    hint,
                    press_modifiers,
                    Some(zenui::view::PointerType::Mouse),
                    Some(1),
                ))?;
        combined.merge(press_report);
        if visual == Visual::TextInput && user_select == UserSelectVal::All && !modifiers.shift() {
            let select_report = self.app.runtime_mut().select_all_node(node)?;
            combined.merge(select_report);
        }
        let up_report = self.pointer_dispatch(
            zenui::view::PointerEventKind::Up,
            zenui::view::PointerType::Mouse,
            1,
            x,
            y,
            Some(zenui::view::MouseButton::Primary),
            zenui::view::PointerButtons::NONE,
            path,
            modifiers,
        )?;
        combined.merge(up_report);
        Ok(combined)
    }

    /// 在逻辑坐标处派发一次鼠标 pointerdown；返回 turn 报告。
    pub fn pointer_down(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.pointer_down_as(zenui::view::PointerType::Mouse, 1, x, y)
    }

    /// 以指定指针类型与 id 派发 pointerdown；鼠标按主键按下，笔/触控按接触。
    pub fn pointer_down_as(
        &mut self,
        pointer_type: zenui::view::PointerType,
        pointer_id: u32,
        x: f32,
        y: f32,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("pointer down");
        let primary = matches!(pointer_type, zenui::view::PointerType::Mouse);
        let path = self.hit_path(x, y)?;
        self.pointer_dispatch(
            zenui::view::PointerEventKind::Down,
            pointer_type,
            pointer_id,
            x,
            y,
            primary.then_some(zenui::view::MouseButton::Primary),
            if primary {
                zenui::view::PointerButtons::new(true, false, false)
            } else {
                zenui::view::PointerButtons::NONE
            },
            path,
            Modifiers::default(),
        )
    }

    /// 在逻辑坐标处派发一次鼠标 pointermove；无按键。
    pub fn pointer_move(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.pointer_move_as(zenui::view::PointerType::Mouse, 1, x, y)
    }

    /// 以指定指针类型与 id 派发 pointermove；无按键。
    pub fn pointer_move_as(
        &mut self,
        pointer_type: zenui::view::PointerType,
        pointer_id: u32,
        x: f32,
        y: f32,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("pointer move");
        let path = self.hit_path(x, y)?;
        self.pointer_dispatch(
            zenui::view::PointerEventKind::Move,
            pointer_type,
            pointer_id,
            x,
            y,
            None,
            zenui::view::PointerButtons::NONE,
            path,
            Modifiers::default(),
        )
    }

    /// 在逻辑坐标处派发一次鼠标 pointerup；主键释放。
    pub fn pointer_up(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.pointer_up_as(zenui::view::PointerType::Mouse, 1, x, y)
    }

    /// 以指定指针类型与 id 派发 pointerup；鼠标是主键释放，笔/触控是接触结束。
    pub fn pointer_up_as(
        &mut self,
        pointer_type: zenui::view::PointerType,
        pointer_id: u32,
        x: f32,
        y: f32,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("pointer up");
        let primary = matches!(pointer_type, zenui::view::PointerType::Mouse);
        let path = self.hit_path(x, y)?;
        self.pointer_dispatch(
            zenui::view::PointerEventKind::Up,
            pointer_type,
            pointer_id,
            x,
            y,
            primary.then_some(zenui::view::MouseButton::Primary),
            zenui::view::PointerButtons::NONE,
            path,
            Modifiers::default(),
        )
    }

    /// 在逻辑坐标处派发一次 pointercancel；不合成 click。
    pub fn pointer_cancel(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.app.note_input("pointer cancel");
        let path = self.hit_path(x, y)?;
        self.pointer_dispatch(
            zenui::view::PointerEventKind::Cancel,
            zenui::view::PointerType::Mouse,
            1,
            x,
            y,
            None,
            zenui::view::PointerButtons::NONE,
            path,
            Modifiers::default(),
        )
    }

    /// 派发一次指针离开窗口：清除 hover 并派发 leave；不合成 click。
    pub fn pointer_leave(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        self.app.note_input("pointer leave");
        self.pointer_dispatch(
            zenui::view::PointerEventKind::Leave,
            zenui::view::PointerType::Mouse,
            1,
            x,
            y,
            None,
            zenui::view::PointerButtons::NONE,
            None,
            Modifiers::default(),
        )
    }

    /// 在逻辑坐标处派发一次滚轮；`delta_y` 以滚轮齿为单位，正值为向上。
    pub fn wheel(&mut self, x: f32, y: f32, delta_y: f32) -> Result<TurnReport, TestError> {
        self.wheel_delta(x, y, 0.0, delta_y, Modifiers::default())
    }

    /// 以完整增量与修饰键派发滚轮事件。
    ///
    /// 水平滚轮（`delta_x`）与 Shift+滚轮使用这个入口；`wheel` 是
    /// `wheel_delta(x, y, 0.0, delta_y, Modifiers::default())` 的简写。
    pub fn wheel_delta(
        &mut self,
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: Modifiers,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("wheel");
        let path = self.hit_path(x, y)?;
        let mut input = zenui::view::WheelInput::new(
            zenui::view::WheelDelta::new(delta_x, delta_y),
            zenui::view::Point::new(x, y),
        )
        .with_modifiers(modifiers);
        if let Some(path) = path {
            input = input.with_hit_path(Some(path));
        }
        if let Some(window) = self.window_ctx() {
            input = input.with_window(zenui::WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            ));
        }
        let report = self.app.runtime_mut().dispatch_wheel(input)?;
        self.app.settle_checked()?;
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    fn pointer_dispatch(
        &mut self,
        kind: zenui::view::PointerEventKind,
        pointer_type: zenui::view::PointerType,
        pointer_id: u32,
        x: f32,
        y: f32,
        button: Option<zenui::view::MouseButton>,
        buttons: zenui::view::PointerButtons,
        path: Option<zenui::view::HitPath>,
        modifiers: Modifiers,
    ) -> Result<TurnReport, TestError> {
        let mut input = zenui::view::PointerInput::new(
            kind,
            pointer_id,
            pointer_type,
            zenui::view::Point::new(x, y),
        )
        .with_button(button)
        .with_buttons(buttons)
        .with_modifiers(modifiers)
        .with_pressure(if buttons.is_empty() { 0.0 } else { 1.0 });
        let hit = path.as_ref().and_then(zenui::view::HitPath::target);
        if let Some(path) = path {
            input = input.with_hit_path(Some(path));
        }
        if let Some(window) = self.window_ctx() {
            input = input.with_window(zenui::WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            ));
        }
        self.app
            .update_pointer_interaction(self.window_ctx(), kind, Point::new(x, y), hit);
        let report = self.app.runtime_mut().dispatch_pointer(input)?;
        self.app.settle_checked()?;
        Ok(report)
    }

    /// 场景命中链换算成输入契约的 `HitPath`；没有命中时返回 `None`。
    fn hit_path(&mut self, x: f32, y: f32) -> Result<Option<zenui::view::HitPath>, TestError> {
        let scene = self.app.scene_for(self.window_ctx())?;
        let chain = scene.hit_chain(Point::new(x, y));
        Ok(chain.map(|chain| {
            zenui::view::HitPath::new(
                chain
                    .levels()
                    .iter()
                    .map(|level| {
                        let rect = view_rect(level.rect());
                        let clip = level.clip().map(view_rect);
                        let (local_w, local_h) = level.local_size();
                        zenui::view::HitLevel::new(level.node(), rect)
                            .with_local_size(local_w, local_h)
                            .with_inv_world_transform(level.inv_world_transform())
                            .with_clip(clip)
                            .with_scroll_offset(level.scroll_offset())
                            .with_scroll_x_offset(level.scroll_x_offset())
                    })
                    .collect(),
            )
        }))
    }

    /// 取走本树自上次读取以来记录的悬停布局振荡诊断。
    pub fn take_hover_oscillation_diagnostics(&mut self) -> Vec<HoverOscillationDiagnostic> {
        self.app
            .take_hover_oscillation_diagnostics_for(self.window_ctx())
    }

    /// 当前宿主持有的滚动偏移；`scroll_into_view` 结算后由测试宿主更新。
    pub fn scroll_offset(&self) -> i32 {
        let id = match self.target {
            TreeTarget::Root => crate::host::TreeId::root(),
            TreeTarget::Window(window) => crate::host::TreeId::window(window),
        };
        self.app.host().tree(id).map_or(0, |state| state.scroll)
    }

    /// 设置窗口根滚动偏移并按新场景批量更新行窗口；返回结构 turn 的报告。
    pub fn scroll_to(&mut self, offset: i32) -> Result<TurnReport, TestError> {
        self.app.note_input("scroll");
        let max = {
            let scene = self.app.scene_for(self.window_ctx())?;
            scene.max_scroll_offset()
        };
        let offset = offset.clamp(0, max);
        self.app.set_scroll(self.window_ctx(), offset);
        self.sync_row_windows()
    }

    /// 把当前窗口里的一个元素滚动容器移到给定呈现偏移。
    ///
    /// 偏移按当前场景的容器内容范围逐轴夹取，与真实宿主的显式滚动路径
    /// 一致；写入后按新场景批量更新行窗口并结算窗口/会话/滚动请求。偏移
    /// 是宿主状态，不进入快照。`node` 不是场景中的滚动容器时返回
    /// [`TestError::NotScrollContainer`]。
    pub fn scroll_container_to(
        &mut self,
        node: NodeId,
        offset: ScrollOffset,
    ) -> Result<TurnReport, TestError> {
        let clamped = {
            let scene = self.app.scene_for(self.window_ctx())?;
            let container = scene
                .scroll_container(Some(node))
                .ok_or(TestError::NotScrollContainer(node))?;
            let max = container.max_offset();
            ScrollOffset::new(offset.x().clamp(0, max.x()), offset.y().clamp(0, max.y()))
        };
        self.app
            .set_container_scroll(self.window_ctx(), Some(node), clamped);
        self.sync_row_windows()
    }

    /// 用当前场景的行带窗口刷新运行时挂载窗口；没有行带时是空操作。
    fn sync_row_windows(&mut self) -> Result<TurnReport, TestError> {
        let bands = {
            let scene = self.app.scene_for(self.window_ctx())?;
            scene
                .row_bands()
                .iter()
                .filter_map(|band| {
                    scene
                        .row_window_for(*band)
                        .map(|(first, count)| (band.key(), RowWindow::new(first, count)))
                })
                .collect::<Vec<_>>()
        };
        let report = match self.window_ctx() {
            Some(window) if !bands.is_empty() => {
                self.app.runtime_mut().set_row_windows(window, &bands)?
            }
            _ => TurnReport::default(),
        };
        self.app.settle_checked()?;
        Ok(report)
    }

    /// 按 `label`（旧名 `aria:label`）查找唯一节点。
    pub fn node(&self, label: &str) -> Result<TestNode, TestError> {
        let tree = self.tree()?;
        let nodes = tree.nodes(label);
        match nodes.len() {
            0 => Err(LookupError::NotFound(label.to_owned()).into()),
            1 => Ok(nodes[0].clone()),
            count => Err(LookupError::Ambiguous {
                label: label.to_owned(),
                count,
            }
            .into()),
        }
    }

    /// 按 `label`（旧名 `aria:label`）收集全部节点。
    pub fn nodes(&self, label: &str) -> Result<Vec<TestNode>, TestError> {
        let tree = self.tree()?;
        let nodes: Vec<TestNode> = tree.nodes(label).into_iter().cloned().collect();
        if nodes.is_empty() {
            return Err(LookupError::NotFound(label.to_owned()).into());
        }
        Ok(nodes)
    }

    /// 节点的直接可见文本；标签不存在时拒绝。
    pub fn text(&self, label: &str) -> Result<String, TestError> {
        Ok(self.node(label)?.text)
    }

    /// 文本输入的已提交 `value`；不是文本输入时返回 `None`。
    pub fn value(&self, label: &str) -> Result<Option<String>, TestError> {
        Ok(self.node(label)?.value)
    }

    /// 路由一次指针点击（closest-wins），然后结算窗口/会话请求。
    pub fn click(&mut self, label: &str) -> Result<TurnReport, TestError> {
        self.app.note_input("click");
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().activate_node(node);
        self.finish(report)
    }

    /// 向文本输入插入一段文本；每次调用恰好一次 `on:input`。
    pub fn type_text(&mut self, label: &str, text: &str) -> Result<TurnReport, TestError> {
        self.app.note_input("type text");
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().type_text_node(node, text);
        self.finish(report)
    }

    /// 聚焦一个元素。
    pub fn focus(&mut self, label: &str) -> Result<TurnReport, TestError> {
        self.app.note_input("focus");
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().focus_node(node);
        self.finish(report)
    }

    /// 聚焦一个已提交节点；节点不可聚焦时由 runtime 拒绝。
    pub fn focus_node(&mut self, node: NodeId) -> Result<TurnReport, TestError> {
        self.app.note_input("focus");
        let report = self.app.runtime_mut().focus_node(node);
        self.finish(report)
    }

    /// 当前测试宿主使用的界面方向。
    pub fn direction(&self) -> Direction {
        self.app.host().direction()
    }

    /// 依次按下按键名，像浏览器里的按键序列：`Tab`、`Shift+Tab`、`Space`、
    /// `Enter`、`Escape`、四个方向键、`Home`、`End`、`PageUp`、`PageDown`，
    /// 或单个字符。
    ///
    /// # Errors
    ///
    /// 名称不是这些写法时返回 [`TestError::UnknownKey`]；按键派发失败按
    /// [`TestWindow::key`] 的错误原样返回。
    pub fn keys(&mut self, keys: &[&str]) -> Result<(), TestError> {
        for name in keys {
            let (key, modifiers) = parse_key(name)?;
            self.key(key, modifiers)?;
        }
        Ok(())
    }

    /// 设置文本输入的 selection；偏移按字符夹取，不派发 `on:input`。
    pub fn select(
        &mut self,
        label: &str,
        start: usize,
        end: usize,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("select");
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().set_selection_node(node, start, end);
        self.finish(report)
    }

    /// 把聚焦文本输入的已提交选区经 `on:copy` 写入内存剪贴板。
    ///
    /// 密码输入、折叠选区或没有焦点时是无操作。写失败原样返回，不修改编辑状态。
    pub fn copy(&mut self) -> Result<(), TestError> {
        let snapshot = self.snapshot()?;
        let Some(node) = snapshot.focus() else {
            return Ok(());
        };
        if snapshot.node(node).is_none_or(|el| el.password()) {
            return Ok(());
        }
        let (report, final_text) = self.app.runtime_mut().dispatch_clipboard_node(
            node,
            zenui::ClipboardAction::Copy,
            None,
        )?;
        let allow_write =
            report.is_ok() && !report.outcome().prevent_default() && !report.outcome().consumed();
        if allow_write
            && let Some(text) = final_text.as_deref()
            && !text.is_empty()
        {
            self.app.host_mut().clipboard_mut().write_text(text)?;
        }
        self.app.settle_checked()?;
        Ok(())
    }

    /// 经 `on:cut` 剪切已提交选区：只有未阻止默认且剪贴板写入成功后才删除选区。
    pub fn cut(&mut self) -> Result<TurnReport, TestError> {
        self.app.note_input("cut");
        let snapshot = self.snapshot()?;
        let Some(node) = snapshot.focus() else {
            return Ok(TurnReport::default());
        };
        if snapshot.node(node).is_none_or(|el| el.password()) {
            return Ok(TurnReport::default());
        }
        let report = self.app.cut_with_clipboard(node)?;
        self.finish(report)
    }

    /// 经 `on:paste` 粘贴内存剪贴板文本；单行输入丢弃控制字符，多行输入保留换行。
    pub fn paste(&mut self) -> Result<TurnReport, TestError> {
        self.app.note_input("paste");
        let text = self
            .app
            .host_mut()
            .clipboard_mut()
            .read_text()?
            .unwrap_or_default();
        let snapshot = self.snapshot()?;
        let Some(node) = snapshot.focus() else {
            return Ok(TurnReport::default());
        };
        let multiline = snapshot
            .node(node)
            .is_some_and(|element| element.multiline());
        let filtered = if multiline {
            multiline_text(&text)
        } else {
            single_line_text(&text)
        };
        if filtered.is_empty() {
            return Ok(TurnReport::default());
        }
        let report = self
            .app
            .runtime_mut()
            .dispatch_clipboard_node(node, zenui::ClipboardAction::Paste, Some(&filtered))
            .map(|(report, _)| report);
        self.finish(report)
    }

    /// 派发一条菜单、托盘或应用命令，并结算窗口/会话请求。
    pub fn command(
        &mut self,
        id: &'static str,
        source: CommandSource,
    ) -> Result<TurnReport, TestError> {
        self.app.note_input("command");
        let window = self.require_window()?;
        let report = if source == CommandSource::Tray {
            self.app
                .runtime_mut()
                .dispatch_app_command(id, source, Some(window))
        } else {
            self.app.runtime_mut().dispatch_command(window, id, source)
        };
        let report = report?;
        self.app.settle_checked()?;
        Ok(report)
    }

    /// 请求关闭当前窗口，并结算关闭确认与会话请求。
    pub fn request_close(&mut self) -> Result<(), TestError> {
        self.app.note_input("request close");
        let window = self.require_window()?;
        self.app.runtime_mut().request_close(window)?;
        self.app.settle_checked()
    }

    /// 直接关闭当前窗口（不经过关闭确认），并结算窗口/会话请求。
    pub fn close_now(&mut self) -> Result<(), TestError> {
        self.app.note_input("close");
        let window = self.require_window()?;
        self.app.runtime_mut().close_window(window)?;
        self.app.settle_checked()
    }

    /// 向当前焦点节点派发一次完整按键（`keydown` 后跟 `keyup`）；没有焦点时窗口目标回退到窗口根。
    ///
    /// 多行输入的 Home/End、Up/Down 与 PageUp/PageDown 与真实宿主相同：
    /// 测试宿主按场景 caret 几何算出视觉行目标，随 keydown 提示带回运行时。
    /// `Ctrl+Left/Right` 与 `Ctrl+Backspace/Delete` 的词边界同样来自当前场景
    /// 的分词语料。
    pub fn key(&mut self, key: Key, modifiers: Modifiers) -> Result<TurnReport, TestError> {
        self.app.note_input(format!("key {key:?}"));
        let mut report = self.dispatch_key_down(key, modifiers)?;
        // 与真实键盘交互一致：先安静结算 keydown 产生的窗口/观察副作用，再派发
        // 同键 `keyup` 完成完整按键生命周期（如 Space 抬起激活），最终只记一条
        // `key <Key>` 结算轨迹。
        self.app.settle_checked_quiet()?;
        let can_keyup = match self.target {
            TreeTarget::Window(window) => self.app.runtime().window_alive(window),
            TreeTarget::Root => self.snapshot().ok().and_then(|s| s.focus()).is_some(),
        };
        if can_keyup {
            let up_report = self.dispatch_key_up(key, modifiers)?;
            report.merge(up_report);
        }
        self.app.settle_checked()?;
        Ok(report)
    }

    /// 仅向当前焦点节点派发 `keydown`（不派发 `keyup`），供测试按住 Space 等中段按压态。
    pub fn key_down(&mut self, key: Key, modifiers: Modifiers) -> Result<TurnReport, TestError> {
        self.app.note_input(format!("key_down {key:?}"));
        let report = self.dispatch_key_down(key, modifiers)?;
        self.app.settle_checked()?;
        Ok(report)
    }

    /// 仅向当前焦点节点派发 `keyup`，与 [`Self::key_down`] 配对测试 Space 抬起激活与取消路径。
    pub fn key_up(&mut self, key: Key, modifiers: Modifiers) -> Result<TurnReport, TestError> {
        self.app.note_input(format!("key_up {key:?}"));
        let report = self.dispatch_key_up(key, modifiers)?;
        self.app.settle_checked()?;
        Ok(report)
    }

    fn dispatch_key_down(
        &mut self,
        key: Key,
        modifiers: Modifiers,
    ) -> Result<TurnReport, TestError> {
        let snapshot = self.snapshot()?;
        let effective_modifiers = if modifiers.shift()
            && is_nav_key(key)
            && let Some(node) = snapshot.focus()
            && self
                .app
                .scene_for(self.window_ctx())
                .ok()
                .and_then(|scene| scene.node(node))
                .is_some_and(|element| element.user_select() == UserSelectVal::None)
        {
            Modifiers::new(
                false,
                modifiers.control(),
                modifiers.alt(),
                modifiers.meta(),
            )
        } else {
            modifiers
        };
        if effective_modifiers.control()
            && let Some(node) = snapshot.focus()
            && let Some(caret) = snapshot
                .node(node)
                .and_then(|element| element.edit())
                .map(|edit| edit.caret())
        {
            let hint = {
                let scene = self.app.scene_for(self.window_ctx())?;
                match key {
                    Key::ArrowLeft => scene
                        .word_before(node, caret)
                        .map(|target| TextKeyHint::new(Some(target), None)),
                    Key::ArrowRight => scene
                        .word_after(node, caret)
                        .map(|target| TextKeyHint::new(Some(target), None)),
                    Key::Backspace => scene
                        .word_before(node, caret)
                        .map(|start| TextKeyHint::new(None, Some((start, caret)))),
                    Key::Delete => scene
                        .word_after(node, caret)
                        .map(|end| TextKeyHint::new(None, Some((caret, end)))),
                    _ => None,
                }
            };
            if let Some(hint) = hint {
                let intent = Intent::keydown_with_hint(
                    node,
                    key,
                    Code::Other(0),
                    effective_modifiers,
                    false,
                    hint,
                );
                return Ok(self.app.runtime_mut().dispatch_intent(intent)?);
            }
        }
        if !effective_modifiers.control()
            && let Some(node) = snapshot.focus()
            && let Some(element) = snapshot.node(node)
            && element.multiline()
            && !element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
            && let Some(motion) = caret_motion(key)
        {
            let caret = element.edit().map(|edit| edit.caret());
            let target = caret.and_then(|caret| {
                let scene = self.app.scene_for(self.window_ctx()).ok()?;
                scene.caret_motion(node, caret, motion)
            });
            let intent = Intent::keydown_with_caret(
                node,
                key,
                Code::Other(0),
                effective_modifiers,
                false,
                target,
            );
            return Ok(self.app.runtime_mut().dispatch_intent(intent)?);
        }
        let intent = match (self.target, snapshot.focus()) {
            (_, Some(node)) => Intent::keydown(node, key, effective_modifiers),
            (TreeTarget::Window(window), None) => {
                Intent::keydown_window(window, key, effective_modifiers)
            }
            (TreeTarget::Root, None) => return Err(TestError::NoFocus),
        };
        Ok(self.app.runtime_mut().dispatch_intent(intent)?)
    }

    fn dispatch_key_up(&mut self, key: Key, modifiers: Modifiers) -> Result<TurnReport, TestError> {
        let snapshot = self.snapshot()?;
        let intent = match (self.target, snapshot.focus()) {
            (_, Some(node)) => Intent::keyup_with(node, key, Code::Other(0), modifiers),
            (TreeTarget::Window(window), None) => {
                Intent::keyup_window_with(window, key, Code::Other(0), modifiers)
            }
            (TreeTarget::Root, None) => return Err(TestError::NoFocus),
        };
        Ok(self.app.runtime_mut().dispatch_intent(intent)?)
    }

    fn window_ctx(&self) -> Option<WindowCtx> {
        match self.target {
            TreeTarget::Root => None,
            TreeTarget::Window(window) => Some(window),
        }
    }

    fn require_window(&self) -> Result<WindowCtx, TestError> {
        match self.target {
            TreeTarget::Root => Err(TestError::NotAWindow),
            TreeTarget::Window(window) => Ok(window),
        }
    }

    fn find_node(&self, label: &str) -> Result<NodeId, TestError> {
        let snapshot = self.snapshot()?;
        let mut matches = snapshot
            .elements()
            .filter(|element| element.label() == Some(label));
        let first = matches.next();
        let second = matches.next();
        match (first, second) {
            (None, _) => Err(LookupError::NotFound(label.to_owned()).into()),
            (Some(element), None) => Ok(element.id()),
            (Some(_), Some(_)) => {
                let count = snapshot
                    .elements()
                    .filter(|element| element.label() == Some(label))
                    .count();
                Err(LookupError::Ambiguous {
                    label: label.to_owned(),
                    count,
                }
                .into())
            }
        }
    }

    fn finish(
        &mut self,
        report: Result<TurnReport, zenui::DispatchError>,
    ) -> Result<TurnReport, TestError> {
        let report = report?;
        self.app.settle_checked()?;
        Ok(report)
    }
}

const fn is_nav_key(key: Key) -> bool {
    matches!(
        key,
        Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

/// 逻辑键到视觉行导航；组合键与其它键保持普通 keydown。
const fn caret_motion(key: Key) -> Option<CaretMotion> {
    match key {
        Key::ArrowUp => Some(CaretMotion::Up),
        Key::ArrowDown => Some(CaretMotion::Down),
        Key::PageUp => Some(CaretMotion::PageUp),
        Key::PageDown => Some(CaretMotion::PageDown),
        Key::Home => Some(CaretMotion::LineStart),
        Key::End => Some(CaretMotion::LineEnd),
        _ => None,
    }
}

/// 场景逻辑矩形换算成输入契约的矩形；两侧坐标系相同。
fn view_rect(rect: zenui_render::Rect) -> zenui::view::Rect {
    zenui::view::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// 按键名到逻辑键与修饰键；`Shift+` 前缀只作用于它后面的那个键。
fn parse_key(name: &str) -> Result<(Key, Modifiers), TestError> {
    let (shift, name) = match name.strip_prefix("Shift+") {
        Some(rest) => (true, rest),
        None => (false, name),
    };
    let modifiers = Modifiers::new(shift, false, false, false);
    let key = match name {
        "Escape" => Key::Escape,
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Space" => Key::Space,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Insert" => Key::Insert,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        other => {
            let mut characters = other.chars();
            match (characters.next(), characters.next()) {
                (Some(character), None) => Key::Character(character),
                _ => return Err(TestError::UnknownKey(other.to_owned())),
            }
        }
    };
    Ok((key, modifiers))
}
