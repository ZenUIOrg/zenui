//! 部件上下文：部件把属性、样式表、内联样式与引用交给调用方渲染的元素。
//!
//! 部件不拥有元素。root 部件创建显式的类型化上下文，部件组件把它作为参数
//! 接收，再把算好的属性、配方表、动态 class、CSS 自定义属性、引用与处理函数
//! 交给调用方；调用方渲染自己的元素或子组件，用 [`PartContext::apply_to`]、
//! [`PartContext::apply_to_plan`] 或 `view!` 中的 `part={part}` 合并。
//! 多个部件上下文可通过 [`PartContext::merge`] 叠加组合（例如
//! `DialogTrigger` + `TooltipTrigger` + `Button`）。

use zenui_style::cascade::{InlineDecl, Sheet, SheetParseError, SheetRef};
use zenui_style::vocabulary::AttrKey;

use crate::event::chain_events;
use crate::{
    Attr, Children, ClassInput, ComponentPlan, CssInlineStyle, DynamicClassSource, ElementRefId,
    IntoClass, IntoCssValue, IntoElementRef, MountError, MountPlan, MountResult, PartInline,
    PlanNode,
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
    sheets: Vec<SheetRef>,
    caller_classes: Vec<ClassInput>,
    inlines: Vec<PartInline>,
    inline_style_error: Option<SheetParseError>,
    refs: Vec<ElementRefId>,
    children: Option<Children>,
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

    /// 追加统一 [`ClassInput`]（支持 `&'static Sheet`、`SheetRef`、动态 `Read<SheetRef>`、`Read<String>`、`Signal<String>` 等）；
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
        self.inlines.push(PartInline::Decl(decl));
        self
    }

    /// 追加一条静态或响应式 CSS 属性 / 自定义属性（如 `--anchor-width`、`width`），位于元素自身内联声明之前。
    #[must_use]
    pub fn css_style(mut self, property: &'static str, value: impl IntoCssValue) -> Self {
        self.inlines.push(PartInline::Css(CssInlineStyle {
            property,
            value: value.into_css_value(),
        }));
        self
    }

    /// 追加经 `InlineDecl::from_static_decls_cached` 懒水合的 `style="..."` 声明结果；
    /// 失败时暂存错误由 runtime 在挂载期统一报告为 `MountError::Style`。
    #[doc(hidden)]
    #[must_use]
    pub fn inline_decls_result(
        mut self,
        decls: Result<&'static [InlineDecl], SheetParseError>,
    ) -> Self {
        match decls {
            Ok(slice) => {
                for &decl in slice {
                    self.inlines.push(PartInline::Decl(decl));
                }
            }
            Err(err) => {
                if self.inline_style_error.is_none() {
                    self.inline_style_error = Some(err);
                }
            }
        }
        self
    }

    /// 绑定一个引用到调用方渲染的元素。
    #[must_use]
    pub fn bind(mut self, reference: impl IntoElementRef) -> Self {
        self.refs.push(reference.into_element_ref());
        self
    }

    /// 挂载由组件携带的默认子节点，供 `render={|part| view! { <text part={part} role="link" /> }}`
    /// 在渲染元素未显式声明子节点时自动注入（或由高级自定义渲染器通过 [`Self::take_children`] 取出放置）。
    #[must_use]
    pub fn children(mut self, children: Children) -> Self {
        self.children = Some(children);
        self
    }

    /// 取出组件携带的子节点，供自定义 `render` 放到任意内部包装位置；取出后不再自动注入根元素。
    pub fn take_children(&mut self) -> Option<Children> {
        self.children.take()
    }

    /// 是否携带待注入的默认子节点。
    pub fn has_children(&self) -> bool {
        self.children.is_some()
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
        self.sheets.extend(other.sheets);
        self.caller_classes.extend(other.caller_classes);
        self.inlines.extend(other.inlines);
        if self.inline_style_error.is_none() {
            self.inline_style_error = other.inline_style_error;
        }
        self.refs.extend(other.refs);
        if other.children.is_some() {
            self.children = other.children;
        }
        self
    }

    /// 部件属性，按追加顺序。
    pub fn attrs(&self) -> &[Attr] {
        &self.attrs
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
                // 前置部件配方表，同时保留元素已有的 `base`、`scope`、`recipe`、`caller` 与 `inline`。
                if !self.sheets.is_empty() {
                    element.compose_mut().prepend_recipes(self.sheets);
                }

                // 部件 `caller_classes` 位于元素自身调用方 class 之前（元素调用方后胜），
                // 完整保留静态与动态 class 交错顺序，不覆盖或丢弃任何动态源。
                if !self.caller_classes.is_empty() {
                    let mut pre_sheets = Vec::new();
                    let mut pre_dynamics = Vec::new();
                    for ci in self.caller_classes {
                        match ci {
                            ClassInput::Empty => {}
                            ClassInput::Sheet(sheet) => pre_sheets.push(SheetRef::new(sheet)),
                            ClassInput::DynamicSheet(read) => {
                                pre_dynamics
                                    .push((DynamicClassSource::Sheet(read), pre_sheets.len()));
                            }
                            ClassInput::Dynamic(read) => {
                                pre_dynamics
                                    .push((DynamicClassSource::Text(read), pre_sheets.len()));
                            }
                        }
                    }
                    let shift = pre_sheets.len();
                    if shift > 0 {
                        element.compose_mut().prepend_callers(pre_sheets);
                        if let Some(existing_dyn) = element.dynamic_classes.as_deref_mut() {
                            for (_, idx) in existing_dyn.iter_mut() {
                                *idx += shift;
                            }
                        }
                    }
                    if !pre_dynamics.is_empty() {
                        let existing = element.take_dynamic_classes();
                        pre_dynamics.extend(existing);
                        element.dynamic_classes = Some(Box::new(pre_dynamics));
                    }
                }

                // 部件内联声明（静态 `InlineDecl` 与静态/响应式 `CssInlineStyle`）按原序前置，
                // 严格排在元素自身 `style="..."` 与 `style:<prop>` 之前（元素调用方后胜）。
                if !self.inlines.is_empty() {
                    let mut merged_inlines = self.inlines;
                    merged_inlines.extend(element.take_part_inlines());
                    element.part_inlines = Some(Box::new(merged_inlines));
                }
                if element.inline_style_error.is_none() {
                    element.inline_style_error = self.inline_style_error;
                }

                let mut refs = self.refs;
                refs.extend(element.element_refs.iter().copied());
                element.element_refs = refs;

                if element.children.is_empty()
                    && let Some(children) = self.children
                {
                    element.children.push(PlanNode::Children(children));
                }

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

    /// 把调用点覆写上下文合并进一个单根 [`MountPlan`] 的根元素或根组件。
    ///
    /// 与 [`Self::apply_to_plan`] 相反，本方法表示组件调用点声明的外层属性（例如
    /// `<Button aria:label="Close" style:min-width="120px" ref={r} on:click={...} />`）：
    /// - 同名非事件属性由调用方覆盖组件默认；
    /// - 同种事件由调用方先运行（可 `prevent_default()` / `consume()` 取消组件默认）；
    /// - 内联样式追加在元素自身 `style="..."` 与 `style:*` 之后（调用方后胜）；
    /// - 配方表、调用方 class 与引用全部后置合并到同一元素。
    ///
    /// # Errors
    ///
    /// 计划不是恰好包含一个根节点，或根节点无法接收属性覆写时返回 [`MountError::PartApply`]。
    pub fn apply_overrides_to_plan(self, plan: MountPlan) -> Result<MountPlan, MountError> {
        let mut nodes = plan.into_nodes();
        if nodes.len() != 1 {
            return Err(MountError::PartApply(
                "apply_overrides_to_plan requires a MountPlan with exactly one root node",
            ));
        }
        let root = nodes.pop().expect("checked len == 1");
        let merged = self.apply_overrides_to(root)?;
        Ok(MountPlan::new(vec![merged]))
    }

    /// 把调用点声明的属性、样式、事件与引用以「调用方胜出」规则合并进目标节点。
    ///
    /// 支持 [`PlanNode::Element`] 与 [`PlanNode::Component`]（延后应用到组件产出的单根元素）。
    ///
    /// # Errors
    ///
    /// 节点不是元素或组件时返回 [`MountError::PartApply`]。
    pub fn apply_overrides_to(self, node: PlanNode) -> Result<PlanNode, MountError> {
        match node {
            PlanNode::Element(mut element) => {
                if !self.sheets.is_empty() {
                    let compose = element.compose_mut();
                    for sheet in self.sheets {
                        compose.push_recipe(sheet);
                    }
                }

                if !self.caller_classes.is_empty() {
                    for ci in self.caller_classes {
                        match ci {
                            ClassInput::Empty => {}
                            ClassInput::Sheet(sheet) => {
                                element.compose_mut().push_caller(SheetRef::new(sheet));
                            }
                            ClassInput::DynamicSheet(read) => {
                                let insert_idx = element
                                    .compose
                                    .as_deref()
                                    .map_or(0, |compose| compose.callers().len());
                                element.push_dynamic_class_source(
                                    DynamicClassSource::Sheet(read),
                                    insert_idx,
                                );
                            }
                            ClassInput::Dynamic(read) => {
                                let insert_idx = element
                                    .compose
                                    .as_deref()
                                    .map_or(0, |compose| compose.callers().len());
                                element.push_dynamic_class(read, insert_idx);
                            }
                        }
                    }
                }

                // 调用点内联声明严格追加在组件内部 `part_inlines`、`compose.inline` 与 `css_styles` 之后。
                if !self.inlines.is_empty() {
                    let mut existing = element.take_override_inlines();
                    existing.extend(self.inlines);
                    element.override_inlines = Some(Box::new(existing));
                }
                if element.inline_style_error.is_none() {
                    element.inline_style_error = self.inline_style_error;
                }

                element.element_refs.extend(self.refs);

                if element.children.is_empty()
                    && let Some(children) = self.children
                {
                    element.children.push(PlanNode::Children(children));
                }

                let mut slots: Vec<Option<Attr>> = element.attrs.into_iter().map(Some).collect();
                for override_attr in self.attrs {
                    match override_attr {
                        Attr::Event(override_event) => {
                            let mut pending = Some(override_event);
                            for slot in slots.iter_mut() {
                                if !matches!(slot, Some(Attr::Event(_))) {
                                    continue;
                                }
                                let Some(Attr::Event(existing)) = slot.take() else {
                                    continue;
                                };
                                let outer = pending
                                    .take()
                                    .expect("pending event is taken once per slot");
                                // 调用点事件作为外层先运行，未 prevent_default/consume 时再运行组件内部处理器。
                                match chain_events(outer, existing) {
                                    Ok(merged) => {
                                        *slot = Some(Attr::Event(merged));
                                        break;
                                    }
                                    Err((outer, existing)) => {
                                        *slot = Some(Attr::Event(existing));
                                        pending = Some(outer);
                                    }
                                }
                            }
                            if let Some(event) = pending {
                                slots.push(Some(Attr::Event(event)));
                            }
                        }
                        other => {
                            if let Some(name) = attr_name(&other)
                                && let Some(slot) = slots
                                    .iter_mut()
                                    .find(|slot| slot.as_ref().and_then(attr_name) == Some(name))
                            {
                                *slot = Some(other);
                            } else {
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
                    self.apply_overrides_to_plan(plan)
                }),
            })),
            _ => Err(MountError::PartApply(
                "apply_overrides_to merges into an element or component node",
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

/// 属性的规范声明名（语义别名按 `AttrKey` 归一化）；事件没有名字。
fn attr_name(attr: &Attr) -> Option<&'static str> {
    match attr {
        Attr::Value { name, key, .. } => Some(key.map(AttrKey::name).unwrap_or(name)),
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
        ClickEvent, EventSource, Modifiers, MouseButton, attr, component, element as raw_element,
        on_click, semantic_label,
    };
    use zenui_presentation::{NodeId, NodeRef};

    static PART_SHEET: Sheet = Sheet::scope(&["part"]);
    static CALLER_SHEET: Sheet = Sheet::scope(&["caller"]);

    fn reference(slot: u32) -> ElementRefId {
        ElementRefId {
            runtime: 1,
            slot,
            generation: 1,
        }
    }

    fn element(attrs: Vec<Attr>, refs: Vec<ElementRefId>) -> PlanNode {
        let node = raw_element("button", attrs, Vec::new());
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
        let caller = element(vec![semantic_label("caller label")], Vec::new());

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
    fn part_sheet_and_caller_sheet_keep_origin_separation() {
        let part = PartContext::new().sheet(&PART_SHEET);
        let caller = element(Vec::new(), Vec::new()).with_caller_sheet(&CALLER_SHEET);

        let merged = part.apply_to(caller).expect("element node");
        let PlanNode::Element(element) = merged else {
            panic!("expected an element");
        };
        let compose = element.compose.expect("compose present");
        assert_eq!(compose.recipes(), &[SheetRef::new(&PART_SHEET)]);
        assert_eq!(compose.callers(), &[SheetRef::new(&CALLER_SHEET)]);
    }

    #[test]
    fn part_and_caller_references_all_bind_to_the_element() {
        let part = PartContext::new().bind(reference(1));
        let caller = element(Vec::new(), vec![reference(2)]);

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
    fn part_apply_preserves_base_sheets_multiple_dynamic_classes_and_inline_order() {
        use zenui_style::cascade::{CapabilityMatrix, InlineDecl};

        static BASE_SHEET: Sheet = Sheet::scope(&[]);
        static S1: Sheet = Sheet::scope(&[]);
        static S2: Sheet = Sheet::scope(&[]);

        let d1 = crate::Read::Static(String::from("p-1"));
        let d2 = crate::Read::Static(String::from("p-2"));
        let d3 = crate::Read::Static(String::from("p-3"));

        let part1 = PartContext::new()
            .sheet(&PART_SHEET)
            .class_input(&S1)
            .class_input(d1)
            .css_style("color", "red");
        let part2 = PartContext::new()
            .class_input(d2)
            .class_input(&S2)
            .inline_decl(
                InlineDecl::parse_css("opacity: 0.5", CapabilityMatrix::CURRENT).expect("decl")[0],
            );

        let mut caller = element(Vec::new(), Vec::new())
            .with_caller_sheet(&CALLER_SHEET)
            .with_dynamic_class(d3)
            .with_inline_decls(
                InlineDecl::parse_css("color: blue", CapabilityMatrix::CURRENT).expect("decl"),
            );
        if let PlanNode::Element(ref mut el) = caller {
            el.compose_mut().push_base(SheetRef::new(&BASE_SHEET));
        }

        let merged = part1.merge(part2).apply_to(caller).expect("merged");
        let PlanNode::Element(el) = merged else {
            panic!("expected element");
        };
        let compose = el.compose.as_deref().expect("compose");
        assert_eq!(compose.bases(), &[SheetRef::new(&BASE_SHEET)]);
        assert_eq!(compose.recipes(), &[SheetRef::new(&PART_SHEET)]);
        assert_eq!(
            compose.callers(),
            &[
                SheetRef::new(&S1),
                SheetRef::new(&S2),
                SheetRef::new(&CALLER_SHEET)
            ]
        );
        // 动态 class 保留全部三条及其相对静态 callers 的精确槽位：[S1, d1, d2, S2, CALLER_SHEET, d3]。
        let dyn_classes = el.dynamic_classes.as_deref().expect("dynamic_classes");
        assert_eq!(dyn_classes.len(), 3);
        assert_eq!(dyn_classes[0].1, 1);
        assert_eq!(dyn_classes[1].1, 1);
        assert_eq!(dyn_classes[2].1, 3);
        // part_inlines 严格位于元素自身 compose.inline 之前。
        assert_eq!(el.part_inlines.as_deref().map(Vec::len), Some(2));
        assert_eq!(compose.inline().len(), 1);
    }

    #[test]
    fn part_overrides_overwrite_attrs_append_override_inlines_and_chain_events_outer_first() {
        use zenui_style::cascade::{CapabilityMatrix, InlineDecl};

        let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
        let log_inner = Rc::clone(&log);
        let log_outer = Rc::clone(&log);

        let inner = element(
            vec![
                attr("data-slot", "button"),
                semantic_label("inner label"),
                on_click(move |_e| {
                    log_inner.borrow_mut().push("inner");
                }),
            ],
            vec![reference(1)],
        )
        .with_css_style("padding-top", "4px");

        let overrides = PartContext::new()
            .attr(semantic_label("caller label"))
            .attr(attr("data-testid", "save"))
            .attr(on_click(move |_e| {
                log_outer.borrow_mut().push("caller");
            }))
            .inline_decl(
                InlineDecl::parse_css("padding: 12px", CapabilityMatrix::CURRENT).expect("decl")[0],
            )
            .bind(reference(2));

        let merged = overrides.apply_overrides_to(inner).expect("merged");
        let PlanNode::Element(mut el) = merged else {
            panic!("expected element");
        };
        assert_eq!(el.element_refs, vec![reference(1), reference(2)]);
        assert_eq!(el.override_inlines.as_deref().map(Vec::len), Some(1));
        assert_eq!(el.css_styles.as_deref().map(Vec::len), Some(1));
        assert!(el.has_attr("data-slot"));
        assert!(el.has_attr("data-testid"));
        let label = el.attrs.iter().find_map(|a| match a {
            Attr::Semantics {
                key: AttrKey::Label,
                value: crate::SemanticsValue::Text(crate::Read::Static(s)),
            } => Some(s.as_str()),
            _ => None,
        });
        assert_eq!(label, Some("caller label"));

        let Some(Attr::Event(crate::Event::Click(mut handler))) = el
            .attrs
            .drain(..)
            .find(|a| matches!(a, Attr::Event(crate::Event::Click(_))))
        else {
            panic!("expected chained click event");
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
        let _ = handler(&mut ev);
        assert_eq!(*log.borrow(), vec!["caller", "inner"]);
    }

    #[test]
    fn part_children_auto_inject_into_empty_rendered_element_and_respect_explicit_children() {
        let ch1 = Children::from(|| {
            Ok(MountPlan::new(vec![PlanNode::Text(crate::Read::Static(
                String::from("Injected"),
            ))]))
        });
        let part_empty = PartContext::new().children(ch1);
        let target_empty = element(Vec::new(), Vec::new());
        let PlanNode::Element(el) = part_empty.apply_to(target_empty).expect("apply") else {
            panic!("expected element");
        };
        assert_eq!(el.children.len(), 1);
        assert!(matches!(el.children[0], PlanNode::Children(_)));

        let ch2 = Children::from(|| {
            Ok(MountPlan::new(vec![PlanNode::Text(crate::Read::Static(
                String::from("Ignored"),
            ))]))
        });
        let part_explicit = PartContext::new().children(ch2);
        let target_with_child = raw_element(
            "text",
            Vec::new(),
            vec![PlanNode::Text(crate::Read::Static(String::from(
                "Explicit",
            )))],
        );
        let PlanNode::Element(el2) = part_explicit.apply_to(target_with_child).expect("apply")
        else {
            panic!("expected element");
        };
        assert_eq!(el2.children.len(), 1);
        assert!(matches!(el2.children[0], PlanNode::Text(_)));
    }

    #[test]
    fn map_root_element_unwraps_nested_component_and_reads_static_role() {
        use zenui_style::vocabulary::Role;

        let comp = component("Outer", || {
            Ok(MountPlan::new(vec![component("Inner", || {
                Ok(MountPlan::new(vec![raw_element(
                    "text",
                    vec![crate::semantic_role(Role::Link)],
                    Vec::new(),
                )]))
            })]))
        });
        let seen_tag = Rc::new(RefCell::new(None::<(&'static str, Option<Role>)>));
        let seen_tag_cb = Rc::clone(&seen_tag);
        let mapped = comp
            .map_root_element(move |el| {
                *seen_tag_cb.borrow_mut() = Some((el.tag, el.static_role()));
                el.attrs.push(attr("data-inspected", "yes"));
                Ok(())
            })
            .expect("map_root_element");
        let PlanNode::Component(outer) = mapped else {
            panic!("expected wrapped outer component");
        };
        let outer_plan = (outer.mount)().expect("mount outer");
        let PlanNode::Component(inner) = outer_plan.into_nodes().pop().unwrap() else {
            panic!("expected wrapped inner component");
        };
        let inner_plan = (inner.mount)().expect("mount inner");
        let PlanNode::Element(el) = inner_plan.into_nodes().pop().unwrap() else {
            panic!("expected root element");
        };
        assert_eq!(*seen_tag.borrow(), Some(("text", Some(Role::Link))));
        assert!(el.has_attr("data-inspected"));
    }
}
