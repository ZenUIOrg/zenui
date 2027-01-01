//! 浮层外壳：根节点、事实槽与面板槽。
//!
//! 组件只描述自己的触发器、面板内容与策略；本模块统一生成 `overlay` 根与
//! 面板根，确保锚点/窗口/进出场事实槽在每次迁移后都由同一处声明。策略
//! 状态机（`PopupStack`、`TooltipBehavior`）、模态焦点作用域与菜单层级仍
//! 归各自组件，外壳不复制它们。
//!
//! 面板根默认使用 `view`；`SurfacePanel::with_ref` 让 listbox 等需要元素引用
//! 的组件继续绑定同一身份。箭头是面板内容的第一个子节点，组件仍负责选择
//! 带箭头的面板样式。

#![allow(dead_code)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_behavior::popup::PopupEvent;
use zenui_runtime::{ElementRef, Read};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, CollisionPolicy, PlacementAlign, PlacementSide};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, Attr, CssInlineStyle, EnterFinishedEvent,
    ExitFinishedEvent, PlanNode, WindowClosedEvent, WindowHiddenEvent, keyed_attr, on_anchor_lost,
    on_anchor_visibility, on_enter_finished, on_exit_finished, on_window_closed, on_window_hidden,
    semantic_relation,
};

#[cfg(feature = "_overlay-arrow")]
use crate::overlay_arrow::arrow_node;

/// 弹层 `on_open_change` 回调的防重入与后发取代门。
///
/// 对齐 UI SDK `foundation/kernel/change.ts` 的 `askedInside` 与同值去重语义：
/// - 回调内以相同目标开关值再次发起请求时直接去重，不递归调用回调；
/// - 回调内发起相反目标开关值（例如 `open()` 回调里调用 `close()`）时推进
///   `ask` 代际，外层回调返回后检测到 [`OpenChangeScope::is_superseded`] 即放弃
///   过期提交，确保内层请求优胜。
#[derive(Clone, Default)]
pub(crate) struct OpenChangeGate {
    ask: Rc<Cell<u64>>,
    changing: Rc<Cell<Option<bool>>>,
}

pub(crate) struct OpenChangeScope {
    ask: Rc<Cell<u64>>,
    changing: Rc<Cell<Option<bool>>>,
    my_ask: u64,
    prev_changing: Option<bool>,
}

impl OpenChangeScope {
    /// 回调执行期间是否出现了更新的内层请求（含与外层目标相反的无变化早退请求）。
    pub(crate) fn is_superseded(&self) -> bool {
        self.ask.get() != self.my_ask
    }
}

impl Drop for OpenChangeScope {
    fn drop(&mut self) {
        self.changing.set(self.prev_changing);
    }
}

impl OpenChangeGate {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 返回当前请求代际；用于跨同步订阅者通知校验是否已有更新的显式开合请求抢占。
    pub(crate) fn generation(&self) -> u64 {
        self.ask.get()
    }

    /// 当一条请求因当前状态已是目标值而提前返回时，若此时正处于相反目标的外层回调内，
    /// 推进 `ask` 使外层过期而不覆盖内层意图。
    pub(crate) fn note_noop_target(&self, target_open: bool) {
        if self.changing.get() == Some(!target_open) {
            self.ask.set(self.ask.get().wrapping_add(1));
        }
    }

    /// 供 `preview_change` 返回 `None` 的路径调用：识别事件的开关目标并在处于
    /// 相反目标的外层回调内时推进 `ask`。
    pub(crate) fn note_noop_event(&self, event: PopupEvent) {
        let target = match event {
            PopupEvent::RequestOpen { .. } => Some(true),
            PopupEvent::RequestClose { .. }
            | PopupEvent::RequestDismiss { .. }
            | PopupEvent::Escape
            | PopupEvent::OutsidePress { .. }
            | PopupEvent::FocusChanged { to: None }
            | PopupEvent::Back
            | PopupEvent::Swipe { .. }
            | PopupEvent::WindowBlur => Some(false),
            PopupEvent::SetOpen { open, .. } | PopupEvent::SyncOpen { open, .. } => Some(open),
            _ => None,
        };
        if let Some(target) = target {
            self.note_noop_target(target);
        }
    }

    /// 进入 `on_open_change(target_open, ...)` 回调；若已在同值回调内则返回 `None`（去重）。
    pub(crate) fn enter(&self, target_open: bool) -> Option<OpenChangeScope> {
        if self.changing.get() == Some(target_open) {
            return None;
        }
        let my_ask = self.ask.get().wrapping_add(1);
        self.ask.set(my_ask);
        let prev_changing = self.changing.replace(Some(target_open));
        Some(OpenChangeScope {
            ask: Rc::clone(&self.ask),
            changing: Rc::clone(&self.changing),
            my_ask,
            prev_changing,
        })
    }
}

/// 锚定浮层需要的控制器能力。
///
/// 内建组件与自定义适配器都只通过这组方法接收事实；默认的进出场完成是
/// 无操作，未声明动画的组件不必实现。
pub(crate) trait AnchoredFacts: Clone + 'static {
    /// 已提交场景的锚点可见性。
    fn anchor_visible(&self, visible: bool);
    /// 已绑定锚点关系失效。
    fn anchor_lost(&self);
    /// overlay 进入动画完成；未声明动画的组件可以忽略。
    fn enter_finished(&self) {}
    /// overlay 退出动画完成；未声明动画的组件可以忽略。
    fn exit_finished(&self) {}
}

/// 窗口框架浮层需要的控制器能力。
pub(crate) trait WindowFacts: Clone + 'static {
    /// 窗口隐藏事实。
    fn window_hidden(&self);
    /// 窗口最终关闭事实。
    fn window_closed(&self);
    /// overlay 进入动画完成。
    fn enter_finished(&self) {}
    /// overlay 退出动画完成。
    fn exit_finished(&self) {}
}

/// 一条锚定 `overlay` 根。
pub(crate) struct AnchoredSurface<F: AnchoredFacts> {
    facts: F,
    anchor: ElementRef,
    open: Read<bool>,
    side: PlacementSide,
    align: PlacementAlign,
    offset: Read<String>,
    collision: Option<CollisionPolicy>,
    styles: &'static Sheet,
}

impl<F: AnchoredFacts> AnchoredSurface<F> {
    /// 每个参数都是根上的一项独立事实或放置策略；分组只会增加调用噪音。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        facts: F,
        anchor: ElementRef,
        open: Read<bool>,
        side: PlacementSide,
        align: PlacementAlign,
        offset: Read<String>,
        collision: Option<CollisionPolicy>,
        styles: &'static Sheet,
    ) -> Self {
        Self {
            facts,
            anchor,
            open,
            side,
            align,
            offset,
            collision,
            styles,
        }
    }

    /// 生成带面板子节点的 `overlay` 根。
    pub(crate) fn overlay(self, panel: SurfacePanel) -> PlanNode {
        self.overlay_node(panel.into_node())
    }

    /// 生成带组件自建面板子节点的 `overlay` 根。
    ///
    /// 菜单根面板在裸 `Menu` 与下拉菜单两种挂载里共用同一份构造，因此由
    /// 组件传入完整子树；根上的事实槽仍只由本模块声明。
    pub(crate) fn overlay_node(self, panel: PlanNode) -> PlanNode {
        let styles = self.styles;
        let mut attrs = self.root_attrs();
        attrs.shrink_to_fit();
        crate::ui_element("overlay", attrs, styles, Vec::new(), vec![panel])
    }

    /// 生成“根即面板”的 `overlay` 根。
    ///
    /// listbox 一类的扁平结构把面板样式、元素引用直接挂在 `overlay` 上，
    /// 不额外插入 `view` 包装；事实槽仍由本方法统一声明。
    pub(crate) fn overlay_flat(
        self,
        reference: Option<ElementRef>,
        extra_attrs: Vec<Attr>,
        styles: &'static Sheet,
        inline_styles: Vec<CssInlineStyle>,
        children: Vec<PlanNode>,
    ) -> PlanNode {
        let mut attrs = self.root_attrs();
        attrs.extend(extra_attrs);
        attrs.shrink_to_fit();
        match reference {
            Some(reference) => crate::ui_element_with_ref(
                "overlay",
                reference,
                attrs,
                styles,
                inline_styles,
                children,
            ),
            None => crate::ui_element("overlay", attrs, styles, inline_styles, children),
        }
    }

    fn root_attrs(&self) -> Vec<Attr> {
        let mut attrs = vec![
            keyed_attr("open", AttrKey::Open, self.open.clone()),
            keyed_attr("side", AttrKey::Side, self.side.name()),
            keyed_attr("align", AttrKey::Align, self.align.name()),
            keyed_attr("offset", AttrKey::Offset, self.offset.clone()),
            semantic_relation(AttrKey::Anchor, self.anchor),
            on_anchor_visibility({
                let facts = self.facts.clone();
                move |event: &mut AnchorVisibilityEvent| facts.anchor_visible(event.visible())
            }),
            on_anchor_lost({
                let facts = self.facts.clone();
                move |_event: &mut AnchorLostEvent| facts.anchor_lost()
            }),
            on_enter_finished({
                let facts = self.facts.clone();
                move |_event: &mut EnterFinishedEvent| facts.enter_finished()
            }),
            on_exit_finished({
                let facts = self.facts.clone();
                move |_event: &mut ExitFinishedEvent| facts.exit_finished()
            }),
        ];
        if let Some(collision) = self.collision {
            attrs.push(keyed_attr(
                "collision",
                AttrKey::Collision,
                collision.name(),
            ));
        }
        attrs
    }
}

/// 一条窗口框架 `overlay` 根。
pub(crate) struct WindowSurface<F: WindowFacts> {
    facts: F,
    open: Read<bool>,
    attrs: Vec<Attr>,
    styles: &'static Sheet,
    children: Vec<PlanNode>,
}

impl<F: WindowFacts> WindowSurface<F> {
    pub(crate) fn new(facts: F, open: Read<bool>, styles: &'static Sheet) -> Self {
        Self {
            facts,
            open,
            attrs: Vec::new(),
            styles,
            children: Vec::new(),
        }
    }

    /// 追加组件自己的根属性（角色、模态、命名关系、键盘处理等）。
    pub(crate) fn attr(mut self, attr: Attr) -> Self {
        self.attrs.push(attr);
        self
    }

    pub(crate) fn children(mut self, children: impl IntoIterator<Item = PlanNode>) -> Self {
        self.children.extend(children);
        self
    }

    pub(crate) fn into_node(self) -> PlanNode {
        let mut attrs = vec![
            keyed_attr("open", AttrKey::Open, self.open),
            keyed_attr("frame", AttrKey::Frame, "window"),
            on_window_hidden({
                let facts = self.facts.clone();
                move |_event: &mut WindowHiddenEvent| facts.window_hidden()
            }),
            on_window_closed({
                let facts = self.facts.clone();
                move |_event: &mut WindowClosedEvent| facts.window_closed()
            }),
            on_enter_finished({
                let facts = self.facts.clone();
                move |_event: &mut EnterFinishedEvent| facts.enter_finished()
            }),
            on_exit_finished({
                let facts = self.facts;
                move |_event: &mut ExitFinishedEvent| facts.exit_finished()
            }),
        ];
        attrs.extend(self.attrs);
        attrs.shrink_to_fit();
        crate::ui_element("overlay", attrs, self.styles, Vec::new(), self.children)
    }
}

/// 面板槽：引用、通用属性与内容。
pub(crate) struct SurfacePanel {
    reference: Option<ElementRef>,
    attrs: Vec<Attr>,
    styles: &'static Sheet,
    inline_styles: Vec<CssInlineStyle>,
    children: Vec<PlanNode>,
}

impl SurfacePanel {
    pub(crate) fn new(styles: &'static Sheet) -> Self {
        Self {
            reference: None,
            attrs: Vec::new(),
            styles,
            inline_styles: Vec::new(),
            children: Vec::new(),
        }
    }

    /// 把面板根绑定到调用方的元素引用。
    pub(crate) fn with_ref(mut self, reference: ElementRef) -> Self {
        self.reference = Some(reference);
        self
    }

    pub(crate) fn attr(mut self, attr: Attr) -> Self {
        self.attrs.push(attr);
        self
    }

    pub(crate) fn attrs(mut self, attrs: impl IntoIterator<Item = Attr>) -> Self {
        self.attrs.extend(attrs);
        self
    }

    /// 面板根可程序化聚焦，但不进入 Tab 顺序。
    pub(crate) fn focus_root(mut self) -> Self {
        self.attrs
            .push(keyed_attr("tab-index", AttrKey::TabIndex, -1_i32));
        self
    }

    /// 在内容前插入方向箭头；面板样式需由组件按箭头预留空间选择。
    #[cfg(feature = "_overlay-arrow")]
    pub(crate) fn arrow(mut self, side: PlacementSide) -> Self {
        self.children.insert(0, arrow_node(side));
        self
    }

    pub(crate) fn child(mut self, child: PlanNode) -> Self {
        self.children.push(child);
        self
    }

    pub(crate) fn children(mut self, children: impl IntoIterator<Item = PlanNode>) -> Self {
        self.children.extend(children);
        self
    }

    pub(crate) fn into_node(mut self) -> PlanNode {
        self.attrs.shrink_to_fit();
        match self.reference {
            Some(reference) => crate::ui_element_with_ref(
                "view",
                reference,
                self.attrs,
                self.styles,
                self.inline_styles,
                self.children,
            ),
            None => crate::ui_element(
                "view",
                self.attrs,
                self.styles,
                self.inline_styles,
                self.children,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use zenui_runtime::{MountPlan, MountResult, Runtime, element_ref};
    use zenui_style::vocabulary::Role;
    use zenui_view::{
        Attr, AttrValue, ElementPlan, Event, PlanNode, attr, keyed_attr, semantic_role,
    };

    use super::*;

    #[derive(Clone)]
    struct TestAnchoredFacts;

    impl AnchoredFacts for TestAnchoredFacts {
        fn anchor_visible(&self, _visible: bool) {}

        fn anchor_lost(&self) {}
    }

    #[derive(Clone)]
    struct TestWindowFacts;

    impl WindowFacts for TestWindowFacts {
        fn window_hidden(&self) {}

        fn window_closed(&self) {}
    }

    fn element(node: PlanNode) -> ElementPlan {
        match node {
            PlanNode::Element(element) => element,
            _ => panic!("a surface root is an intrinsic element"),
        }
    }

    fn text_attr(element: &ElementPlan, key: AttrKey) -> Option<String> {
        element.attrs.iter().find_map(|attr| match attr {
            Attr::Value {
                key: attr_key,
                value: AttrValue::Text(read),
                ..
            } if *attr_key == Some(key) => read.clone().read_once().ok(),
            _ => None,
        })
    }

    fn bool_attr(element: &ElementPlan, key: AttrKey) -> Option<bool> {
        element.attrs.iter().find_map(|attr| match attr {
            Attr::Value {
                key: attr_key,
                value: AttrValue::Bool(read),
                ..
            } if *attr_key == Some(key) => read.clone().read_once().ok(),
            _ => None,
        })
    }

    fn has_event(element: &ElementPlan, predicate: impl Fn(&Event) -> bool) -> bool {
        element.attrs.iter().any(|attr| match attr {
            Attr::Event(handler) => predicate(handler),
            _ => false,
        })
    }

    #[test]
    fn anchored_surface_declares_root_attributes_and_fact_slots() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| -> MountResult<MountPlan> {
                let root = element(
                    AnchoredSurface::new(
                        TestAnchoredFacts,
                        element_ref(),
                        Read::Static(true),
                        PlacementSide::Bottom,
                        PlacementAlign::Start,
                        Read::Static(String::from("4")),
                        Some(CollisionPolicy::Clamp),
                        &Sheet::EMPTY,
                    )
                    .overlay(SurfacePanel::new(&Sheet::EMPTY)),
                );
                assert_eq!(root.tag, "overlay");
                assert_eq!(bool_attr(&root, AttrKey::Open), Some(true));
                assert_eq!(text_attr(&root, AttrKey::Side).as_deref(), Some("bottom"));
                assert_eq!(text_attr(&root, AttrKey::Align).as_deref(), Some("start"));
                assert_eq!(text_attr(&root, AttrKey::Offset).as_deref(), Some("4"));
                assert_eq!(
                    text_attr(&root, AttrKey::Collision).as_deref(),
                    Some("clamp")
                );
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::AnchorVisibility(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::AnchorLost(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::EnterFinished(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::ExitFinished(_)
                )));
                Ok(MountPlan::new(vec![PlanNode::Element(root)]))
            })
            .expect("mount anchored surface");
    }

    #[test]
    fn flat_anchored_surface_binds_the_panel_reference() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| -> MountResult<MountPlan> {
                let root = element(
                    AnchoredSurface::new(
                        TestAnchoredFacts,
                        element_ref(),
                        Read::Static(false),
                        PlacementSide::Top,
                        PlacementAlign::End,
                        Read::Static(String::from("0")),
                        None,
                        &Sheet::EMPTY,
                    )
                    .overlay_flat(
                        Some(element_ref()),
                        vec![
                            keyed_attr("tab-index", AttrKey::TabIndex, 0_i32),
                            semantic_role(Role::List),
                        ],
                        &Sheet::EMPTY,
                        Vec::new(),
                        Vec::new(),
                    ),
                );
                assert_eq!(root.tag, "overlay");
                assert!(!root.element_refs.is_empty());
                assert!(
                    root.attrs.iter().any(|attr| matches!(
                        attr,
                        Attr::Semantics {
                            key: AttrKey::Role,
                            ..
                        }
                    )),
                    "component attrs stay on the flat root"
                );
                assert!(!root.attrs.iter().any(|attr| matches!(
                    attr,
                    Attr::Value {
                        key: Some(AttrKey::Collision),
                        ..
                    }
                )));
                Ok(MountPlan::new(vec![PlanNode::Element(root)]))
            })
            .expect("mount flat anchored surface");
    }

    #[test]
    fn window_surface_declares_frame_and_window_fact_slots() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| -> MountResult<MountPlan> {
                let root = element(
                    WindowSurface::new(TestWindowFacts, Read::Static(true), &Sheet::EMPTY)
                        .attr(semantic_role(Role::Dialog))
                        .attr(attr("probe", "kept"))
                        .into_node(),
                );
                assert_eq!(root.tag, "overlay");
                assert_eq!(bool_attr(&root, AttrKey::Open), Some(true));
                assert_eq!(text_attr(&root, AttrKey::Frame).as_deref(), Some("window"));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::WindowHidden(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::WindowClosed(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::EnterFinished(_)
                )));
                assert!(has_event(&root, |event| matches!(
                    event,
                    Event::ExitFinished(_)
                )));
                Ok(MountPlan::new(vec![PlanNode::Element(root)]))
            })
            .expect("mount window surface");
    }
}
