//! 单棵树上的测试视图。
//!
//! `TestWindow` 借用 `TestApp`，不拥有窗口或树状态；读操作总从当前已提交
//! 快照取值，注入操作完成后结算窗口与会话请求。

use zenui::presentation::{NodeId, PresentationSnapshot};
use zenui::view::Key;
use zenui::{CommandSource, Intent, Modifiers, RowWindow, TurnReport, WindowCtx};
use zenui_host::{ClipboardProvider, single_line_text};
use zenui_render::{Point, Scene};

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

    /// 在逻辑坐标处命中并派发 press + click；返回 click turn 的报告。
    pub fn click_at(&mut self, x: f32, y: f32) -> Result<TurnReport, TestError> {
        let node = {
            let scene = self.app.scene_for(self.window_ctx())?;
            scene.hit_test(Point::new(x, y))
        };
        let Some(node) = node else {
            return Err(TestError::NoHit { x, y });
        };
        self.app
            .runtime_mut()
            .dispatch_intent(Intent::press(node, None))?;
        let report = self.app.runtime_mut().activate_node(node)?;
        self.app.settle()?;
        Ok(report)
    }

    /// 当前宿主持有的滚动偏移；`scroll_into_view` 结算后由测试宿主更新。
    pub fn scroll_offset(&self) -> i32 {
        let id = match self.target {
            TreeTarget::Root => crate::host::TreeId::root(),
            TreeTarget::Window(window) => crate::host::TreeId::window(window),
        };
        self.app.host().tree(id).map_or(0, |state| state.scroll)
    }

    /// 设置滚动偏移并按新场景批量更新行窗口；返回结构 turn 的报告。
    pub fn scroll_to(&mut self, offset: i32) -> Result<TurnReport, TestError> {
        let max = {
            let scene = self.app.scene_for(self.window_ctx())?;
            scene.max_scroll_offset()
        };
        let offset = offset.clamp(0, max);
        self.app.set_scroll(self.window_ctx(), offset);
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
        self.app.settle()?;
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
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().activate_node(node);
        self.finish(report)
    }

    /// 向文本输入插入一段文本；每次调用恰好一次 `on:input`。
    pub fn type_text(&mut self, label: &str, text: &str) -> Result<TurnReport, TestError> {
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().type_text_node(node, text);
        self.finish(report)
    }

    /// 聚焦一个元素。
    pub fn focus(&mut self, label: &str) -> Result<TurnReport, TestError> {
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().focus_node(node);
        self.finish(report)
    }

    /// 设置文本输入的 selection；偏移按字符夹取，不派发 `on:input`。
    pub fn select(
        &mut self,
        label: &str,
        start: usize,
        end: usize,
    ) -> Result<TurnReport, TestError> {
        let node = self.find_node(label)?;
        let report = self.app.runtime_mut().set_selection_node(node, start, end);
        self.finish(report)
    }

    /// 把聚焦文本输入的已提交选区写入内存剪贴板。
    ///
    /// 折叠选区或没有焦点时是无操作。写失败原样返回，不修改编辑状态。
    pub fn copy(&mut self) -> Result<(), TestError> {
        let Some(text) = self.selected_text()? else {
            return Ok(());
        };
        self.app.host_mut().clipboard_mut().write_text(&text)?;
        Ok(())
    }

    /// 剪切已提交选区：只有剪贴板写入成功后才删除选区。
    pub fn cut(&mut self) -> Result<TurnReport, TestError> {
        let Some((node, text)) = self.selected_text_with_node()? else {
            return Ok(TurnReport::default());
        };
        self.app.host_mut().clipboard_mut().write_text(&text)?;
        let report = self.app.runtime_mut().backspace_node(node);
        self.finish(report)
    }

    /// 粘贴内存剪贴板文本；过滤控制字符，空文本是无操作。
    pub fn paste(&mut self) -> Result<TurnReport, TestError> {
        let text = self
            .app
            .host_mut()
            .clipboard_mut()
            .read_text()?
            .unwrap_or_default();
        let filtered = single_line_text(&text);
        if filtered.is_empty() {
            return Ok(TurnReport::default());
        }
        let Some(node) = self.snapshot()?.focus() else {
            return Ok(TurnReport::default());
        };
        let report = self.app.runtime_mut().type_text_node(node, &filtered);
        self.finish(report)
    }

    /// 派发一条菜单、托盘或应用命令，并结算窗口/会话请求。
    pub fn command(
        &mut self,
        id: &'static str,
        source: CommandSource,
    ) -> Result<TurnReport, TestError> {
        let window = self.require_window()?;
        let report = if source == CommandSource::Tray {
            self.app
                .runtime_mut()
                .dispatch_app_command(id, source, Some(window))
        } else {
            self.app.runtime_mut().dispatch_command(window, id, source)
        };
        let report = report?;
        self.app.settle()?;
        Ok(report)
    }

    /// 请求关闭当前窗口，并结算关闭确认与会话请求。
    pub fn request_close(&mut self) -> Result<(), TestError> {
        let window = self.require_window()?;
        self.app.runtime_mut().request_close(window)?;
        self.app.settle()
    }

    /// 直接关闭当前窗口（不经过关闭确认），并结算窗口/会话请求。
    pub fn close_now(&mut self) -> Result<(), TestError> {
        let window = self.require_window()?;
        self.app.runtime_mut().close_window(window)?;
        self.app.settle()
    }

    /// 向当前焦点节点派发 keydown；没有焦点时窗口目标回退到窗口根。
    pub fn key(&mut self, key: Key, modifiers: Modifiers) -> Result<TurnReport, TestError> {
        let snapshot = self.snapshot()?;
        let intent = match (self.target, snapshot.focus()) {
            (_, Some(node)) => Intent::keydown(node, key, modifiers),
            (TreeTarget::Window(window), None) => Intent::keydown_window(window, key, modifiers),
            (TreeTarget::Root, None) => return Err(TestError::NoFocus),
        };
        let report = self.app.runtime_mut().dispatch_intent(intent);
        self.finish(report)
    }

    fn selected_text(&self) -> Result<Option<String>, TestError> {
        Ok(self.selected_text_with_node()?.map(|(_, text)| text))
    }

    fn selected_text_with_node(&self) -> Result<Option<(NodeId, String)>, TestError> {
        let snapshot = self.snapshot()?;
        let Some(node) = snapshot.focus() else {
            return Ok(None);
        };
        let Some(element) = snapshot.node(node) else {
            return Ok(None);
        };
        Ok(element.selected_text().map(|text| (node, text)))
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
        self.app.settle()?;
        Ok(report)
    }
}
