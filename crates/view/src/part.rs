//! 部件上下文：部件把属性、class 与引用交给调用方渲染的元素。
//!
//! 部件不拥有元素。root 部件创建显式的类型化上下文，部件组件把它作为参数
//! 接收，再把算好的属性、class、引用与处理函数交给调用方；调用方渲染自己的
//! 元素，用 [`PartContext::apply_to`] 合并。存在性仍由 root 用 children 或
//! `Show` 表达，退出动画属于 renderer 的 presence，不在这里。

use zenui_style::cascade::{Sheet, SheetRef};
use zenui_style::vocabulary::AttrKey;

use crate::event::chain_events;
use crate::{
    Attr, ClassList, ElementRefId, IntoElementRef, MountError, MountPlan, MountResult, PlanNode,
};

/// 一个部件交给调用方的渲染上下文。
///
/// 合并规则：
///
/// - **属性**：部件属性是默认值；元素已经声明同名数据属性或同键语义时保留调用方的。
/// - **事件**：同种事件链式合并，先运行调用方处理器，失败时停止，再运行部件处理器。
/// - **class / sheet**：部件通过 [`PartContext::sheet`] 注入的样式表进入 `StyleSet` 的 `components` 原点，由调用方 `utilities` 与 `inline` 按 CSS 级联原点优先序覆盖；并存期的旧 `ClassList` 仍按部件在前、调用方在后合并。
/// - **引用**：部件与调用方的引用全部绑定到同一个元素。
#[derive(Default)]
pub struct PartContext {
    attrs: Vec<Attr>,
    class: ClassList,
    sheets: Vec<SheetRef>,
    refs: Vec<ElementRefId>,
}

impl PartContext {
    /// 空上下文；调用方仍然要渲染自己的元素。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一条部件属性；它是默认值，调用方同名属性优先。
    #[must_use]
    pub fn attr(mut self, attr: Attr) -> Self {
        self.attrs.push(attr);
        self
    }

    /// 追加部件 class；调用方 class 在合并后位于其后。
    #[must_use]
    pub fn class(mut self, class: impl Into<ClassList>) -> Self {
        self.class.extend(class.into());
        self
    }

    /// 追加部件级联配方表；合并后落入目标元素的 `components` 原点，低于调用方 `utilities`。
    #[must_use]
    pub fn sheet(mut self, sheet: &'static Sheet) -> Self {
        self.sheets.push(SheetRef::new(sheet));
        self
    }

    /// 绑定一个引用到调用方渲染的元素。
    #[must_use]
    pub fn bind(mut self, reference: impl IntoElementRef) -> Self {
        self.refs.push(reference.into_element_ref());
        self
    }

    /// 部件属性，按追加顺序。
    pub fn attrs(&self) -> &[Attr] {
        &self.attrs
    }

    /// 部件 class。
    pub fn class_styles(&self) -> &ClassList {
        &self.class
    }

    /// 部件级联配方表，按追加顺序。
    pub fn sheets(&self) -> &[SheetRef] {
        &self.sheets
    }

    /// 部件绑定的引用。
    pub fn refs(&self) -> &[ElementRefId] {
        &self.refs
    }

    /// 把部件的属性、class、引用与处理函数合并进调用方构建的元素节点。
    ///
    /// # Errors
    ///
    /// 节点不是元素时返回 [`MountError::PartApply`]；部件上下文只描述元素，
    /// 组件与结构槽由调用方自己组合。
    pub fn apply_to(self, node: PlanNode) -> Result<PlanNode, MountError> {
        let PlanNode::Element(mut element) = node else {
            return Err(MountError::PartApply(
                "apply_to merges into an element node",
            ));
        };

        let mut class = self.class;
        class.extend(element.class_styles);
        element.class_styles = class;

        if !self.sheets.is_empty() {
            let compose = element.compose_mut();
            for sheet in self.sheets {
                compose.push_recipe(sheet);
            }
        }

        let mut refs = self.refs;
        refs.extend(element.element_refs.iter().copied());
        element.element_refs = refs;

        let mut slots: Vec<Option<Attr>> = element.attrs.into_iter().map(Some).collect();
        for part_attr in self.attrs {
            match part_attr {
                Attr::Event(part_event) => {
                    let mut pending = Some(part_event);
                    for slot in slots.iter_mut() {
                        if !matches!(slot, Some(Attr::Event(_))) {
                            continue;
                        }
                        let Some(Attr::Event(existing)) = slot.take() else {
                            continue;
                        };
                        let part = pending
                            .take()
                            .expect("pending event is taken once per slot");
                        match chain_events(existing, part) {
                            Ok(merged) => {
                                *slot = Some(Attr::Event(merged));
                                break;
                            }
                            Err((existing, part)) => {
                                *slot = Some(Attr::Event(existing));
                                pending = Some(part);
                            }
                        }
                    }
                    if let Some(event) = pending {
                        slots.push(Some(Attr::Event(event)));
                    }
                }
                other => {
                    let declared = attr_name(&other).is_some_and(|name| {
                        slots
                            .iter()
                            .flatten()
                            .any(|attr| attr_name(attr) == Some(name))
                    });
                    if !declared {
                        slots.push(Some(other));
                    }
                }
            }
        }
        element.attrs = slots.into_iter().flatten().collect();
        Ok(PlanNode::Element(element))
    }
}

/// 属性的声明名；事件没有名字。
fn attr_name(attr: &Attr) -> Option<&'static str> {
    match attr {
        Attr::Value { name, .. } => Some(name),
        Attr::Semantics { key, .. } => Some(AttrKey::name(*key)),
        Attr::Event(_) => None,
    }
}

/// 部件的渲染入口：调用方用部件上下文构建自己的元素。
///
/// 部件组件把它作为参数接收，算好上下文后调用 [`PartRenderer::render`]；
/// 调用方渲染元素并用 [`PartContext::apply_to`] 合并。
pub struct PartRenderer(Box<dyn FnOnce(PartContext) -> MountResult<MountPlan>>);

impl PartRenderer {
    /// 运行渲染闭包，返回调用方构建的界面。
    pub fn render(self, context: PartContext) -> MountResult<MountPlan> {
        (self.0)(context)
    }
}

impl<F> From<F> for PartRenderer
where
    F: FnOnce(PartContext) -> MountResult<MountPlan> + 'static,
{
    fn from(render: F) -> Self {
        Self(Box::new(render))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{attr, semantic_label, styled_element};
    use zenui_style::{Condition, Property, StyleValue, parse_class_literal};

    fn styles(text: &'static str) -> ClassList {
        ClassList::from_vec(parse_class_literal(text).expect("registered class tokens"))
    }

    fn reference(slot: u32) -> ElementRefId {
        ElementRefId {
            runtime: 1,
            slot,
            generation: 1,
        }
    }

    fn element(attrs: Vec<Attr>, class: ClassList, refs: Vec<ElementRefId>) -> PlanNode {
        let node = styled_element("button", attrs, class, Vec::new(), Vec::new());
        match node {
            PlanNode::Element(mut element) => {
                element.element_refs = refs;
                PlanNode::Element(element)
            }
            other => other,
        }
    }

    fn attrs_of(node: &PlanNode) -> &[Attr] {
        match node {
            PlanNode::Element(element) => &element.attrs,
            _ => panic!("expected an element node"),
        }
    }

    #[test]
    fn part_attributes_are_defaults_and_caller_declarations_win() {
        let part = PartContext::new()
            .attr(attr("data-slot", "trigger"))
            .attr(semantic_label("part label"));
        let caller = element(
            vec![semantic_label("caller label")],
            ClassList::empty(),
            Vec::new(),
        );

        let merged = part.apply_to(caller).expect("element node");
        let attrs = attrs_of(&merged);
        assert_eq!(attrs.len(), 2, "部件只补调用方没有声明的属性");
        assert!(attrs.iter().any(|attr| matches!(
            attr,
            Attr::Value { name, .. } if *name == "data-slot"
        )));
        assert!(attrs.iter().any(|attr| matches!(
            attr,
            Attr::Semantics { key, .. } if key.name() == "label"
        )));
    }

    #[test]
    fn part_class_precedes_the_caller_class() {
        let part = PartContext::new().class(styles("bg-accent p-2"));
        let caller = element(Vec::new(), styles("bg-surface"), Vec::new());

        let merged = part.apply_to(caller).expect("element node");
        let PlanNode::Element(element) = merged else {
            panic!("expected an element");
        };
        let declarations = element.class_styles.as_slice();
        assert_eq!(declarations[0].property(), Property::Background);
        assert_eq!(
            declarations.last().map(|declaration| declaration.value()),
            Some(StyleValue::Token(zenui_style::token::TokenId::Color(
                zenui_style::token::ColorToken::Surface
            ))),
            "调用方 class 在后，同属性同条件按后来者胜"
        );
    }

    #[test]
    fn part_and_caller_references_all_bind_to_the_element() {
        let part = PartContext::new().bind(reference(1));
        let caller = element(Vec::new(), ClassList::empty(), vec![reference(2)]);

        let merged = part.apply_to(caller).expect("element node");
        let PlanNode::Element(element) = merged else {
            panic!("expected an element");
        };
        assert_eq!(element.element_refs, vec![reference(1), reference(2)]);
    }

    #[test]
    fn applying_to_a_non_element_node_is_rejected() {
        let part = PartContext::new();
        let node = PlanNode::Text(crate::Read::Static(String::from("text")));
        let error = match part.apply_to(node) {
            Ok(_) => panic!("text nodes cannot take a part context"),
            Err(error) => error,
        };
        assert!(matches!(error, MountError::PartApply(_)), "{error:?}");
    }

    #[test]
    fn conditions_survive_the_class_merge() {
        let part = PartContext::new().class(styles("hover:bg-accent"));
        let caller = element(Vec::new(), ClassList::empty(), Vec::new());

        let merged = part.apply_to(caller).expect("element node");
        let PlanNode::Element(element) = merged else {
            panic!("expected an element");
        };
        assert_eq!(element.class_styles[0].condition(), Condition::HOVER);
    }
}
