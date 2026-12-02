//! 场景的确定性几何投影。
//!
//! 投影把逻辑像素量化为四分之一像素整数，并去掉字体度量、颜色与字形；
//! 黄金断言比较 `to_text()`，结构化断言直接读字段。

use std::collections::HashSet;

use zenui::presentation::{NodeId, PresentationSnapshot};
use zenui_render::{DecorationKind, Rect, Scene};

use crate::tree::node_paths;

/// 四分之一逻辑像素的整数矩形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestRect {
    /// 左边。
    pub x: i32,
    /// 上边。
    pub y: i32,
    /// 宽度。
    pub width: i32,
    /// 高度。
    pub height: i32,
}

impl TestRect {
    /// 构造一个已经量化的矩形。
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn quantize(rect: Rect) -> Self {
        Self {
            x: quantize(rect.x),
            y: quantize(rect.y),
            width: quantize(rect.width),
            height: quantize(rect.height),
        }
    }
}

fn quantize(value: f32) -> i32 {
    (value * 4.0).round() as i32
}

/// 量化后的场景尺寸。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestSize {
    /// 宽度。
    pub width: i32,
    /// 高度。
    pub height: i32,
}

/// 场景中一个元素的几何与状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestSceneNode {
    /// 结构路径；快照中有对应元素时存在。
    pub path: Option<String>,
    /// intrinsic 标签。
    pub tag: &'static str,
    /// 绝对逻辑矩形。
    pub rect: TestRect,
    /// 是否与视口相交。
    pub visible: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否持有快照焦点。
    pub focused: bool,
}

/// 场景中的行带几何。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestSceneBand {
    /// 行带键。
    pub key: u64,
    /// 行带顶端内容的未平移内容坐标（四分之一像素）。
    pub top: i32,
    /// 场景解析出的所属滚动容器结构路径；窗口根为 `None`。
    pub container: Option<String>,
    /// 统一行高（四分之一像素）。
    pub row_height: i32,
    /// 当前挂载起始行。
    pub first_row: usize,
    /// 完整行数。
    pub total_rows: usize,
}

/// 一次场景构建的确定性投影。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneSummary {
    /// 视口尺寸。
    pub viewport: TestSize,
    /// 内容范围。
    pub content: TestRect,
    /// 已应用滚动偏移。
    pub scroll: i32,
    /// 最大滚动偏移。
    pub max_scroll: i32,
    /// 行带几何。
    pub bands: Vec<TestSceneBand>,
    /// 全部场景元素，按绘制顺序。
    pub nodes: Vec<TestSceneNode>,
    /// 滚动条轨道。
    pub scrollbar: Option<TestRect>,
    /// 滚动条 thumb。
    pub scrollbar_thumb: Option<TestRect>,
    /// 焦点 caret。
    pub caret: Option<TestRect>,
    /// selection 装饰。
    pub selection: Vec<TestRect>,
}

impl SceneSummary {
    /// 从场景与对应快照构建投影。
    pub fn from_scene(scene: &Scene, snapshot: &PresentationSnapshot) -> Self {
        let paths = node_paths(snapshot);
        let visible: HashSet<NodeId> = scene
            .visible_elements()
            .map(|element| element.id())
            .collect();
        let focus = snapshot.focus();
        let nodes = scene
            .elements()
            .iter()
            .map(|element| TestSceneNode {
                path: paths.get(&element.id()).cloned(),
                tag: element.tag(),
                rect: TestRect::quantize(element.rect()),
                visible: visible.contains(&element.id()),
                disabled: element.disabled(),
                focused: element.focused(),
            })
            .collect();
        let scrollbar = scene.scrollbar();
        let selection = scene
            .decorations()
            .iter()
            .filter(|decoration| decoration.kind() == DecorationKind::Selection)
            .map(|decoration| TestRect::quantize(decoration.rect()))
            .collect();
        Self {
            viewport: TestSize {
                width: quantize(scene.viewport().width()),
                height: quantize(scene.viewport().height()),
            },
            content: TestRect::quantize(scene.content_extent()),
            scroll: scene.scroll_offset(),
            max_scroll: scene.max_scroll_offset(),
            bands: scene
                .row_bands()
                .iter()
                .map(|band| TestSceneBand {
                    key: band.key(),
                    top: quantize(band.top()),
                    container: band
                        .container()
                        .and_then(|container| paths.get(&container).cloned()),
                    row_height: quantize(band.row_height()),
                    first_row: band.first_row(),
                    total_rows: band.total_rows(),
                })
                .collect(),
            nodes,
            scrollbar: scrollbar.map(|bar| TestRect::quantize(bar.track())),
            scrollbar_thumb: scrollbar.map(|bar| TestRect::quantize(bar.thumb())),
            caret: focus
                .and_then(|node| scene.caret(node))
                .map(TestRect::quantize),
            selection,
        }
    }

    /// 确定性的行文本；不包含浮点、`NodeId` 或字体度量。
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "viewport {}x{}\n",
            self.viewport.width, self.viewport.height
        ));
        out.push_str(&format!(
            "content {} scroll {} max {}\n",
            rect_text(self.content),
            self.scroll,
            self.max_scroll
        ));
        for band in &self.bands {
            out.push_str(&format!(
                "band key={} top={} height={} rows={} first={}\n",
                band.key, band.top, band.row_height, band.total_rows, band.first_row
            ));
        }
        for node in &self.nodes {
            out.push_str(&format!(
                "node {} tag={} rect={} visible={} disabled={} focused={}\n",
                node.path.as_deref().unwrap_or("-"),
                node.tag,
                rect_text(node.rect),
                node.visible,
                node.disabled,
                node.focused
            ));
        }
        if let Some(rect) = self.scrollbar {
            out.push_str(&format!("scrollbar {}\n", rect_text(rect)));
        }
        if let Some(rect) = self.caret {
            out.push_str(&format!("caret {}\n", rect_text(rect)));
        }
        for rect in &self.selection {
            out.push_str(&format!("selection {}\n", rect_text(*rect)));
        }
        out
    }
}

fn rect_text(rect: TestRect) -> String {
    format!("{},{},{},{}", rect.x, rect.y, rect.width, rect.height)
}
