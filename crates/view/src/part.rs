//! 部件上下文：部件把属性、样式表、内联样式与引用交给调用方渲染的元素。
//!
//! 部件不拥有元素。root 部件创建显式的类型化上下文，部件组件把它作为参数
//! 接收，再把算好的属性、配方表、动态 class、CSS 自定义属性、引用与处理函数
//! 交给调用方；调用方渲染自己的元素或子组件，用 [`PartContext::apply_to`]、
//! [`PartContext::apply_to_plan`] 或 `view!` 中的 `part={part}` 合并。
//! 多个部件上下文可通过 [`PartContext::merge`] 叠加组合（例如
//! `DialogTrigger` + `TooltipTrigger` + `Button`）。

use zenui_style::cascade::{ComposeInput, InlineDecl, Sheet, SheetRef};
use zenui_style::vocabulary::AttrKey;

use crate::event::chain_events;
use crate::{
    Attr, ClassInput, ClassList, ComponentPlan, CssInlineStyle, ElementRefId, IntoClass,
    IntoCssValue, IntoElementRef, MountError, MountPlan, MountResult, PlanNode,
};

/// 一个部件交给调用方的渲染上下文。
///
/// 合并规则（全通道保持一致的「部件默认、调用方优先」）：
///
/// - **非事件属性**：同一 `PartContext` 内或 `merge` 时后写覆盖先写；合并进元素时
///   部件属性是默认值，元素已经声明同名数据属性或同键语义时保留调用方的。
/// - **事件**：同种事件链式合并，先运行调用方处理器；若调用方返回错误、或调用了
///   `prevent_default()` / `consume()`，则跳过部件默认处理器。
/// - **配方表（`sheet` / `sheets`）**：进入目标元素的 `components` 原点，低于调用方
///   `utilities` 与 `inline`。
/// - **class（`class_input` / `class`）**：部件 class 位于调用方 class 之前，调用方后胜。
/// - **内联声明（`inline_decl` / `css_style`）**：位于调用方内联声明之前，调用方后胜。
/// - **引用**：部件与调用方的引用全部绑定到同一个元素。
#[derive(Default)]
pub struct PartContext {
    attrs: Vec<Attr>,
    class: ClassList,
    sheets: Vec<SheetRef>,
    caller_classes: Vec<ClassInput>,
    inline_decls: Vec<InlineDecl>,
    css_styles: Vec<CssInlineStyle>,
    refs: Vec<ElementRefId>,
}

impl PartContext {
    /// 空上下文；调用方仍然要渲染自己的元素。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一条部件属性。
    ///
    /// - 同名非事件属性采用后写覆盖（last-write-wins），使上层部件或后续配置可以
    ///   替换下层默认值；
    /// - 同种事件处理器链式合并（后追加的作为外层先运行，尊重 `prevent_default()` / `consume()`）。
    #[must_use]
    pub fn attr(mut self, attr: Attr) -> Self {
        push_part_attr(&mut self.attrs, attr);
        self
    }

    /// 追加过渡期旧 `ClassList`；调用方 class 在合并后位于其后。
    #[must_use]
    pub fn class(mut self, class: impl Into<ClassList>) -> Self {
        self.class.extend(class.into());
        self
    }

    /// 追加统一 [`ClassInput`]（支持 `&'static Sheet`、动态 `Read<String>`、`Signal<String>` 等）；
    /// 合并后位于目标元素调用方 class 之前。
    #[must_use]
    pub fn class_input(mut self, class: impl IntoClass) -> Self {
        let input = class.into_class();
        if !matches!(input, ClassInput::Empty) {
            self.caller_classes.push(input);
        }
        self
    }

    /// 追加单张部件级联配方表；合并后落入目标元素的 `components` 原点，低于调用方 `utilities`。
    #[must_use]
    pub fn sheet(mut self, sheet: &'static Sheet) -> Self {
        self.sheets.push(SheetRef::new(sheet));
        self
    }

    /// 批量追加多张部件级联配方表（按顺序落入 `components` 原点，后表同权重胜出）。
    #[must_use]
    pub fn with_sheets(mut self, sheets: impl IntoIterator<Item = &'static Sheet>) -> Self {
        for sheet in sheets {
            self.sheets.push(SheetRef::new(sheet));
        }
        self
    }

    /// 追加一条静态 CSS 内联声明（进入 `inline` 原点，位于元素自身内联声明之前）。
    #[must_use]
    pub fn inline_decl(mut self, decl: InlineDecl) -> Self {
        self.inline_decls.push(decl);
        self
    }

    /// 追加一条静态或响应式 CSS 属性 / 自定义属性（如 `--anchor-width`、`width`），位于元素自身内联声明之前。
    #[must_use]
    pub fn css_style(mut self, property: &'static str, value: impl IntoCssValue) -> Self {
        self.css_styles.push(CssInlineStyle {
            property,
            value: value.into_css_value(),
        });
        self
    }

    /// 绑定一个引用到调用方渲染的元素。
    #[must_use]
    pub fn bind(mut self, reference: impl IntoElementRef) -> Self {
        self.refs.push(reference.into_element_ref());
        self
    }

    /// 把另一个部件上下文叠加到当前上下文之上（用于多层原语组合，如
    /// `dialog_trigger_part.merge(tooltip_trigger_part)`）。
    ///
    /// `other` 处于外层：
    /// - 同名非事件属性由 `other` 覆盖 `self`；
    /// - 同种事件由 `other` 先运行，未 `prevent_default()`/`consume()` 时再运行 `self`；
    /// - `sheets`、`caller_classes`、`inline_decls`、`css_styles` 与 `refs` 按 `self` 在前、
    ///   `other` 在后拼接（同权重下 `other` 后胜）。
    #[must_use]
    pub fn merge(mut self, other: Self) -> Self {
        for attr in other.attrs {
            push_part_attr(&mut self.attrs, attr);
        }
        self.class.extend(other.class);
        self.sheets.extend(other.sheets);
        self.caller_classes.extend(other.caller_classes);
        self.inline_decls.extend(other.inline_decls);
        self.css_styles.extend(other.css_styles);
        self.refs.extend(other.refs);
        self
    }

    /// 部件属性，按追加顺序。
    pub fn attrs(&self) -> &[Attr] {
        &self.attrs
    }

    /// 部件旧 class。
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

    /// 把部件上下文合并进一个单根 [`MountPlan`] 的根元素或根组件。
    ///
    /// # Errors
    ///
    /// 计划不是恰好包含一个根节点，或根节点无法接收部件上下文时返回 [`MountError::PartApply`]。
    pub fn apply_to_plan(self, plan: MountPlan) -> Result<MountPlan, MountError> {
        let mut nodes = plan.into_nodes();
        if nodes.len() != 1 {
            return Err(MountError::PartApply(
                "apply_to_plan requires a MountPlan with exactly one root node",
            ));
        }
        let root = nodes.pop().expect("checked len == 1");
        let merged = self.apply_to(root)?;
        Ok(MountPlan::new(vec![merged]))
    }

    /// 把部件的属性、配方表、class、内联样式、引用与事件处理器合并进调用方构建的节点。
    ///
    /// 支持 [`PlanNode::Element`] 与 [`PlanNode::Component`]（自动延后合并到组件产出的单根节点）。
    ///
    /// # Errors
    ///
    /// 节点不是元素或组件时返回 [`MountError::PartApply`]。
    pub fn apply_to(self, node: PlanNode) -> Result<PlanNode, MountError> {
        match node {
            PlanNode::Element(mut element) => {
                let mut class = self.class;
                class.extend(element.class_styles);
                element.class_styles = class;

                if !self.sheets.is_empty() {
                    let existing_compose = element.compose.take();
                    let mut merged_compose = ComposeInput::new();
                    for sheet in self.sheets {
                        merged_compose.push_recipe(sheet);
                    }
                    if let Some(existing) = existing_compose {
                        let existing = *existing;
                        for s in existing.scopes() {
                            merged_compose.push_scope(*s);
                        }
                        for r in existing.recipes() {
                            merged_compose.push_recipe(*r);
                        }
                        for c in existing.callers() {
                            merged_compose.push_caller(*c);
                        }
                        for d in existing.inline() {
                            merged_compose.push_inline(*d);
                        }
                    }
                    element.compose = Some(Box::new(merged_compose));
                }

                // 部件 `caller_classes` 位于元素自身调用方 class 之前（元素调用方后胜）。
                if !self.caller_classes.is_empty() {
                    let mut pre_sheets = Vec::new();
                    let mut pre_dynamic = None;
                    for ci in self.caller_classes {
                        match ci {
                            ClassInput::Empty => {}
                            ClassInput::Sheet(sheet) => pre_sheets.push(SheetRef::new(sheet)),
                            ClassInput::StaticList(list) => {
                                let mut merged = list;
                                merged.extend(element.class_styles);
                                element.class_styles = merged;
                            }
                            ClassInput::Dynamic(read) => {
                                pre_dynamic = Some(read);
                            }
                        }
                    }
                    if !pre_sheets.is_empty() {
                        let compose = element.compose_mut();
                        let shift = pre_sheets.len();
                        for (idx, sheet) in pre_sheets.into_iter().enumerate() {
                            compose.insert_caller(idx, sheet);
                        }
                        if let Some(dyn_box) = element.dynamic_class.as_deref_mut() {
                            dyn_box.1 += shift;
                        }
                    }
                    if let Some(read) = pre_dynamic
                        && element.dynamic_class.is_none()
                    {
                        element.dynamic_class = Some(Box::new((read, 0)));
                    }
                }

                // 部件内联声明位于元素自身内联声明之前（元素调用方后胜）。
                if !self.inline_decls.is_empty() {
                    let existing_compose = element.compose.take();
                    let mut merged_compose = ComposeInput::new();
                    if let Some(existing) = existing_compose {
                        let existing = *existing;
                        for s in existing.scopes() {
                            merged_compose.push_scope(*s);
                        }
                        for r in existing.recipes() {
                            merged_compose.push_recipe(*r);
                        }
                        for c in existing.callers() {
                            merged_compose.push_caller(*c);
                        }
                        for d in self.inline_decls {
                            merged_compose.push_inline(d);
                        }
                        for d in existing.inline() {
                            merged_compose.push_inline(*d);
                        }
                    } else {
                        for d in self.inline_decls {
                            merged_compose.push_inline(d);
                        }
                    }
                    element.compose = Some(Box::new(merged_compose));
                }

                if !self.css_styles.is_empty() {
                    let mut merged_css = self.css_styles;
                    merged_css.extend(element.take_css_styles());
                    element.css_styles = Some(Box::new(merged_css));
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
            PlanNode::Component(component) => Ok(PlanNode::Component(ComponentPlan {
                label: component.label,
                mount: Box::new(move || {
                    let plan = (component.mount)()?;
                    self.apply_to_plan(plan)
                }),
            })),
            _ => Err(MountError::PartApply(
                "apply_to merges into an element or component node",
            )),
        }
    }
}

/// 向部件属性列表写入属性：非事件同名属性后写覆盖，同种事件链式合并（外层先运行）。
fn push_part_attr(attrs: &mut Vec<Attr>, incoming: Attr) {
    match incoming {
        Attr::Event(incoming_event) => {
            let mut pending = Some(incoming_event);
            for slot in attrs.iter_mut() {
                if !matches!(slot, Attr::Event(_)) {
                    continue;
                }
                let placeholder = Attr::Value {
                    name: "",
                    key: None,
                    value: crate::AttrValue::Text(crate::Read::Static(String::new())),
                };
                let Attr::Event(existing) = std::mem::replace(slot, placeholder) else {
                    unreachable!("checked Attr::Event above");
                };
                let incoming_ev = pending.take().expect("pending event present");
                // 后追加（外层）先运行，若未 prevent_default/consume 再运行先追加（内层）。
                match chain_events(incoming_ev, existing) {
                    Ok(merged) => {
                        *slot = Attr::Event(merged);
                        return;
                    }
                    Err((incoming_ev, existing)) => {
                        *slot = Attr::Event(existing);
                        pending = Some(incoming_ev);
                    }
                }
            }
            if let Some(ev) = pending {
                attrs.push(Attr::Event(ev));
            }
        }
        other => {
            if let Some(name) = attr_name(&other)
                && let Some(pos) = attrs.iter().position(|a| attr_name(a) == Some(name))
            {
                attrs[pos] = other;
                return;
            }
            attrs.push(other);
        }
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
/// 调用方渲染元素并用 [`PartContext::apply_to`] 或 `view!` 中的 `part={part}` 合并。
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
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::{
        ClickEvent, EventSource, Modifiers, MouseButton, attr, component, on_click, semantic_label,
        styled_element,
    };
    use zenui_presentation::{NodeId, NodeRef};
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
    fn part_internal_attr_and_merge_are_last_write_wins() {
        let base = PartContext::new()
            .attr(attr("data-slot", "base"))
            .bind(reference(1));
        let top = PartContext::new()
            .attr(attr("data-slot", "override"))
            .attr(attr("data-state", "open"))
            .bind(reference(2));
        let merged = base.merge(top);
        assert_eq!(merged.refs(), &[reference(1), reference(2)]);
        assert_eq!(merged.attrs().len(), 2);
        let slot_val = merged.attrs().iter().find_map(|a| match a {
            Attr::Value {
                name: "data-slot",
                value: crate::AttrValue::Text(crate::Read::Static(s)),
                ..
            } => Some(s.as_str()),
            _ => None,
        });
        assert_eq!(slot_val, Some("override"));
    }

    #[test]
    fn chained_events_respect_prevent_default_and_consume() {
        let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
        let log_part = Rc::clone(&log);
        let log_caller = Rc::clone(&log);

        let part = PartContext::new().attr(on_click(move |_e| {
            log_part.borrow_mut().push("part");
        }));
        let caller = element(
            vec![on_click(move |e| {
                log_caller.borrow_mut().push("caller");
                e.prevent_default();
            })],
            ClassList::empty(),
            Vec::new(),
        );

        let merged = part.apply_to(caller).expect("element");
        let PlanNode::Element(mut el) = merged else {
            panic!("expected element");
        };
        let Some(Attr::Event(crate::Event::Click(mut handler))) = el.attrs.pop() else {
            panic!("expected click event");
        };
        let mut ev = ClickEvent::new(
            EventSource::Pointer,
            NodeId::mint(1, NodeRef::new(1, 1).expect("node ref")),
            None,
            Some(MouseButton::Primary),
            1,
            None,
            Modifiers::default(),
        );
        let outcome = handler(&mut ev);
        assert!(!outcome.is_err());
        assert_eq!(*log.borrow(), vec!["caller"]);
    }

    #[test]
    fn part_applies_to_component_root_and_mount_plan() {
        let comp = component("Inner", || {
            Ok(MountPlan::new(vec![element(
                Vec::new(),
                ClassList::empty(),
                vec![reference(2)],
            )]))
        });
        let part = PartContext::new()
            .attr(attr("data-slot", "button"))
            .bind(reference(1));
        let wrapped = part.apply_to(comp).expect("component node");
        let PlanNode::Component(plan) = wrapped else {
            panic!("expected wrapped component");
        };
        let mounted = (plan.mount)().expect("mount");
        let nodes = mounted.into_nodes();
        assert_eq!(nodes.len(), 1);
        let PlanNode::Element(el) = &nodes[0] else {
            panic!("expected root element");
        };
        assert_eq!(el.element_refs, vec![reference(1), reference(2)]);
        assert!(el.attrs.iter().any(|a| attr_name(a) == Some("data-slot")));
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
