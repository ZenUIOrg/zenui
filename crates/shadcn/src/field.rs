//! shadcn `--base ui-sdk`（nova 风格）的 `Field` 表单字段结构家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/field.tsx` 与 `style-nova.css`（`.cn-field*`）：
//! - 提供完整 10 部件组合：[`FieldSet`]、[`FieldLegend`]、[`FieldGroup`]、[`Field`]、
//!   [`FieldContent`]、[`FieldLabel`]、[`FieldTitle`]、[`FieldDescription`]、[`FieldSeparator`]
//!   与 [`FieldError`]；
//! - [`FieldGroup`] 声明 `@container/field-group`，驱动 [`FieldOrientation::Responsive`] 在
//!   `@md/field-group`（448px）断点自动切换纵向/横向排布；
//! - [`FieldLabel`] 支持普通标签与包裹子 [`Field`] 的整卡选择态（悬停、聚焦环与选中底色）；
//! - [`FieldError`] 自动过滤空白并按首次出现顺序去重：0 条有效错误时以 `aria-hidden="true"` 与
//!   `data-hidden:hidden` 隐藏单根节点（不占布局与无障碍树，同时确保 `id`/`ref`/`aria:*` 透传
//!   属性与自定义 `render`/`class` 始终可安全挂载）；1 条直接输出文本，2+ 条以 `role="list"` +
//!   `role="listitem"` 列表呈现。

use std::collections::HashSet;

use zenui_macro::{component, recipe, view};
use zenui_runtime::{Memo, Once, Read, Signal, memo, once};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_ui::BoolProp;
use zenui_view::{
    Children, ChildrenFactory, ClassInput, PartContext, PartRenderer, attr, semantic_role,
    semantic_state, show,
};

use crate::label::{Label, label_recipe};
use crate::separator::Separator;

/// [`FieldLegend`] 的字号变体（镜像 `data-variant="legend" | "label"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FieldLegendVariant {
    /// 区块标题样式（`text-base`，默认）。
    #[default]
    Legend,
    /// 标签字号样式（`text-sm`）。
    Label,
}

impl FieldLegendVariant {
    /// 全部 2 种变体。
    pub const ALL: [Self; 2] = [Self::Legend, Self::Label];

    /// 写入 `data-variant` 的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Legend => "legend",
            Self::Label => "label",
        }
    }
}

/// [`Field`] 的排列方向（镜像 `data-orientation="vertical" | "horizontal" | "responsive"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FieldOrientation {
    /// 纵向排列（默认）。
    #[default]
    Vertical,
    /// 横向排列（控件与标签/内容同行对齐）。
    Horizontal,
    /// 响应式排列：窄于 `@md/field-group`（448px）纵向，宽于等于断点横向。
    Responsive,
}

impl FieldOrientation {
    /// 全部 3 种排列方向。
    pub const ALL: [Self; 3] = [Self::Vertical, Self::Horizontal, Self::Responsive];

    /// 写入 `data-orientation` 的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
            Self::Responsive => "responsive",
        }
    }
}

/// [`FieldError`] 的错误消息来源：静态消息列表或响应式 `Signal`/`Memo`/`Read`。
#[derive(Clone, Debug)]
pub struct FieldErrors(Read<Vec<String>>);

impl Default for FieldErrors {
    fn default() -> Self {
        Self(Read::Static(Vec::new()))
    }
}

impl FieldErrors {
    fn into_read(self) -> Read<Vec<String>> {
        self.0
    }
}

impl From<Vec<String>> for FieldErrors {
    fn from(errors: Vec<String>) -> Self {
        Self(Read::Static(errors))
    }
}

impl From<Vec<&str>> for FieldErrors {
    fn from(errors: Vec<&str>) -> Self {
        Self(Read::Static(
            errors.into_iter().map(str::to_owned).collect(),
        ))
    }
}

impl From<String> for FieldErrors {
    fn from(error: String) -> Self {
        Self(Read::Static(vec![error]))
    }
}

impl From<&str> for FieldErrors {
    fn from(error: &str) -> Self {
        Self(Read::Static(vec![error.to_owned()]))
    }
}

impl From<Once<Vec<String>>> for FieldErrors {
    fn from(errors: Once<Vec<String>>) -> Self {
        Self(Read::Static(errors.into_inner()))
    }
}

impl From<Signal<Vec<String>>> for FieldErrors {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self(Read::from(signal))
    }
}

impl From<Memo<Vec<String>>> for FieldErrors {
    fn from(memo: Memo<Vec<String>>) -> Self {
        Self(Read::from(memo))
    }
}

impl From<Read<Vec<String>>> for FieldErrors {
    fn from(read: Read<Vec<String>>) -> Self {
        Self(read)
    }
}

/// 过滤空白并按首次出现顺序去重错误消息。
pub(crate) fn dedupe_field_errors(errors: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for raw in errors {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            unique.push(trimmed.to_owned());
        }
    }
    unique
}

/// `FieldSet` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_set_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex flex-col gap-4 has-[>[data-slot=checkbox-group]]:gap-3 has-[>[data-slot=radio-group]]:gap-3"
    )
}

/// `FieldLegend` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_legend_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "mb-1.5 font-medium text-foreground data-[variant=label]:text-sm data-[variant=legend]:text-base"
    )
}

/// `FieldGroup` 的编译期 nova 配方表（声明 `@container/field-group`）。
#[must_use]
pub fn field_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/field-group @container/field-group flex w-full flex-col gap-5 data-[slot=checkbox-group]:gap-3 *:data-[slot=field-group]:gap-4"
    )
}

fn field_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/field flex w-full gap-2 data-[invalid=true]:text-destructive data-[invalid=]:text-destructive"
    )
}

fn field_orientation_sheet(orientation: FieldOrientation) -> &'static Sheet {
    match orientation {
        FieldOrientation::Vertical => recipe!(
            root = ::zenui_runtime;
            "flex-col *:not-[overlay,[popover]]:w-full [&>.sr-only]:w-auto"
        ),
        FieldOrientation::Horizontal => recipe!(
            root = ::zenui_runtime;
            "flex-row items-center has-[>[data-slot=field-content]]:items-start *:data-[slot=field-label]:flex-auto has-[>[data-slot=field-content]]:[&>[role=checkbox]]:mt-px has-[>[data-slot=field-content]]:[&>[role=radio]]:mt-px"
        ),
        FieldOrientation::Responsive => recipe!(
            root = ::zenui_runtime;
            "flex-col *:not-[overlay,[popover]]:w-full @md/field-group:flex-row @md/field-group:items-center @md/field-group:*:not-[overlay,[popover]]:w-auto @md/field-group:has-[>[data-slot=field-content]]:items-start @md/field-group:*:data-[slot=field-label]:flex-auto [&>.sr-only]:w-auto @md/field-group:has-[>[data-slot=field-content]]:[&>[role=checkbox]]:mt-px @md/field-group:has-[>[data-slot=field-content]]:[&>[role=radio]]:mt-px"
        ),
    }
}

/// 返回 `Field` 的两张有序编译期 nova 配方表 `[base, orientation]`。
#[must_use]
pub fn field_variants(orientation: FieldOrientation) -> [&'static Sheet; 2] {
    [field_base_sheet(), field_orientation_sheet(orientation)]
}

/// `FieldContent` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/field-content flex flex-1 flex-col gap-0.5 leading-snug"
    )
}

/// `FieldLabel` 的编译期 nova 配方表（在 `Label` 之上扩展整卡选择与焦点环语义）。
#[must_use]
pub fn field_label_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/field-label peer/field-label flex w-fit gap-2 leading-snug border-border group-data-[disabled=true]/field:opacity-50 group-data-[disabled=]/field:opacity-50 has-[>[data-slot=field]]:w-full has-[>[data-slot=field]]:flex-col has-[>[data-slot=field]]:rounded-lg has-[>[data-slot=field]]:border has-[>[data-slot=field]]:not-has-disabled:not-has-data-disabled:hover:bg-muted/50 has-[>[data-slot=field]]:has-[:focus-visible]:border-ring has-[>[data-slot=field]]:has-[:focus-visible]:ring-focus has-[>[data-slot=field]]:has-[:focus-visible]:ring-ring/50 has-data-checked:bg-primary/5 has-data-checked:border-primary/30 dark:has-data-checked:bg-primary/10 dark:has-data-checked:border-primary/20 has-data-selected:bg-primary/5 has-data-selected:border-primary/30 dark:has-data-selected:bg-primary/10 dark:has-data-selected:border-primary/20 *:data-[slot=field]:p-2.5"
    )
}

/// `FieldTitle` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_title_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-fit items-center gap-2 text-sm leading-snug font-medium text-foreground group-data-[disabled=true]/field:opacity-50 group-data-[disabled=]/field:opacity-50"
    )
}

/// `FieldDescription` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_description_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground text-start text-sm leading-normal font-normal group-data-[orientation=horizontal]/field:text-balance last:mt-0 nth-last-2:-mt-1 [[data-variant=legend]+&]:-mt-1.5 [&>[role=link]]:underline [&>[role=link]]:underline-offset-4 [&>[role=link]]:hover:text-primary"
    )
}

/// `FieldSeparator` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_separator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative -my-2 h-5 text-sm group-data-[variant=outline]/field-group:-mb-2"
    )
}

/// `FieldSeparator` 居中标签文本槽的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_separator_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative mx-auto block w-fit bg-background px-2 text-muted-foreground"
    )
}

/// `FieldError` 校验错误提示的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn field_error_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-destructive text-sm font-normal"
    )
}

/// shadcn nova 皮肤的 `FieldSet` 分组字段集容器。
#[component(root = ::zenui_runtime)]
pub fn FieldSet(
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(attr("data-slot", "field-set"))
        .sheet(field_set_recipe())
        .class_input(class);
    if !disabled.is_static_false() {
        part = part.attr(attr("data-disabled", disabled.as_fail_closed_read()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldLegend` 字段集标题。
#[component(root = ::zenui_runtime)]
pub fn FieldLegend(
    #[optional] variant: FieldLegendVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "field-legend"))
        .attr(attr("data-variant", variant.as_str()))
        .sheet(field_legend_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldGroup` 响应式容器（发布 `@container/field-group`）。
#[component(root = ::zenui_runtime)]
pub fn FieldGroup(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "field-group"))
        .sheet(field_group_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `Field` 字段根容器（支持 `Vertical` / `Horizontal` / `Responsive`）。
#[component(root = ::zenui_runtime)]
pub fn Field(
    #[optional] orientation: FieldOrientation,
    #[optional] invalid: BoolProp,
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let [base, orient_sheet] = field_variants(orientation);
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(attr("data-slot", "field"))
        .attr(attr("data-orientation", orientation.as_str()))
        .sheet(base)
        .sheet(orient_sheet)
        .class_input(class);
    if !invalid.is_static_false() {
        part = part.attr(attr("data-invalid", invalid.as_read()));
    }
    if !disabled.is_static_false() {
        part = part.attr(attr("data-disabled", disabled.as_fail_closed_read()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldContent` 字段文本堆叠容器。
#[component(root = ::zenui_runtime)]
pub fn FieldContent(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "field-content"))
        .sheet(field_content_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldLabel` 字段标签（复用 [`Label`] 配方并支持整卡选择态）。
#[component(root = ::zenui_runtime)]
pub fn FieldLabel(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let field_part = PartContext::new()
        .attr(attr("data-slot", "field-label"))
        .sheet(field_label_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(base_part.merge(field_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = base_part.merge(field_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        }),
    };
    view! {
        root = ::zenui_runtime;
        <Label render={composed_render} children={children} />
    }
}

/// shadcn nova 皮肤的 `FieldTitle` 卡片内标题部件。
#[component(root = ::zenui_runtime)]
pub fn FieldTitle(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "field-label"))
        .sheet(field_title_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldDescription` 字段辅助描述文本。
#[component(root = ::zenui_runtime)]
pub fn FieldDescription(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "field-description"))
        .sheet(field_description_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldSeparator` 字段分隔线（可选居中文本内容）。
#[component(root = ::zenui_runtime)]
pub fn FieldSeparator(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let has_content = children.is_some();
    let content_part = PartContext::new()
        .attr(attr("data-slot", "field-separator-content"))
        .sheet(field_separator_content_recipe());
    let body = Children::from(move || {
        let sep_plan: MountResult<MountPlan> = view! {
            root = ::zenui_runtime;
            <Separator class="absolute inset-x-0 top-1/2" />
        };
        let mut nodes = sep_plan?.into_nodes();
        if let Some(children) = children {
            let content_part = content_part.children(children);
            let content_plan: MountResult<MountPlan> =
                view! { root = ::zenui_runtime; <view part={content_part} /> };
            nodes.extend(content_plan?.into_nodes());
        }
        Ok(MountPlan::new(nodes))
    });
    let part = PartContext::new()
        .attr(attr("data-slot", "field-separator"))
        .attr(attr(
            "data-content",
            if has_content { "true" } else { "false" },
        ))
        .sheet(field_separator_recipe())
        .class_input(class)
        .children(body);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `FieldError` 字段错误提示（`role="alert"`，自动去重与单/多条自适应）。
#[component(root = ::zenui_runtime)]
pub fn FieldError(
    #[optional] errors: Option<FieldErrors>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    if let Some(children) = children {
        let part = PartContext::new()
            .attr(semantic_role(Role::Alert))
            .attr(attr("data-slot", "field-error"))
            .sheet(field_error_recipe())
            .class_input(class)
            .children(children);
        if let Some(render) = render {
            return render.render(part);
        }
        return view! { root = ::zenui_runtime; <view part={part} /> };
    }

    let Some(errors) = errors else {
        return render_static_field_errors(&[], class, render);
    };
    let read = errors.into_read();
    match read {
        Read::Static(list) => render_static_field_errors(&list, class, render),
        Read::Once(list) => render_static_field_errors(&list.into_inner(), class, render),
        dynamic @ Read::Dynamic(_) => {
            let unique_memo = memo(move || {
                let raw = dynamic.clone().read_tracked().unwrap_or_default();
                dedupe_field_errors(&raw)
            });
            let no_errors = Read::from(memo(move || unique_memo.get().is_empty()));
            let is_single = memo(move || unique_memo.get().len() == 1);
            let is_multi = memo(move || unique_memo.get().len() > 1);
            let single_text =
                memo(move || unique_memo.get().into_iter().next().unwrap_or_default());
            // 多条错误内容变化时经奇偶分支翻转重挂载列表，保证增删/替换条目实时刷新且无须重消费 FnOnce class/render。
            let parity_cell = std::rc::Rc::new(std::cell::Cell::new(false));
            let multi_parity = memo(move || {
                let _ = unique_memo.get();
                let next = !parity_cell.get();
                parity_cell.set(next);
                next
            });
            let render_multi = move || -> MountResult<MountPlan> {
                let items = unique_memo.try_get_once().unwrap_or_default();
                render_multi_error_list(items)
            };
            let single_node = show(
                is_single,
                move || view! { root = ::zenui_runtime; <text>{single_text}</text> },
                None,
            );
            let multi_node = show(
                is_multi,
                move || {
                    let swapped = show(
                        multi_parity,
                        render_multi,
                        Some(ChildrenFactory::from(render_multi)),
                    );
                    Ok(MountPlan::new(vec![swapped]))
                },
                None,
            );
            let body = Children::from(move || Ok(MountPlan::new(vec![single_node, multi_node])));
            let part = PartContext::new()
                .attr(semantic_role(Role::Alert))
                .attr(attr("data-slot", "field-error"))
                .attr(semantic_state(AttrKey::AriaHidden, no_errors.clone()))
                .attr(attr("data-hidden", no_errors))
                .sheet(field_error_recipe())
                .sheet(recipe!(root = ::zenui_runtime; "data-hidden:hidden"))
                .class_input(class)
                .children(body);
            if let Some(render) = render {
                return render.render(part);
            }
            view! { root = ::zenui_runtime; <view part={part} /> }
        }
    }
}

fn render_multi_error_list(items: Vec<String>) -> MountResult<MountPlan> {
    let mut item_nodes = Vec::with_capacity(items.len());
    for msg in items {
        let item_plan: MountResult<MountPlan> = view! {
            root = ::zenui_runtime;
            <view role="listitem" class="flex items-start gap-1.5">
                <text aria:hidden={true}>{"•"}</text>
                <text>{once(msg)}</text>
            </view>
        };
        item_nodes.extend(item_plan?.into_nodes());
    }
    let list_part = PartContext::new()
        .attr(semantic_role(Role::List))
        .sheet(recipe!(root = ::zenui_runtime; "ms-2 flex flex-col gap-1"))
        .children(Children::from(move || Ok(MountPlan::new(item_nodes))));
    view! { root = ::zenui_runtime; <view part={list_part} /> }
}

fn render_static_field_errors(
    raw: &[String],
    class: ClassInput,
    render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let unique = dedupe_field_errors(raw);
    if unique.is_empty() {
        let part = PartContext::new()
            .attr(semantic_role(Role::Alert))
            .attr(attr("data-slot", "field-error"))
            .attr(semantic_state(AttrKey::AriaHidden, Read::Static(true)))
            .attr(attr("data-hidden", Read::Static(true)))
            .sheet(field_error_recipe())
            .sheet(recipe!(root = ::zenui_runtime; "data-hidden:hidden"))
            .class_input(class);
        if let Some(render) = render {
            return render.render(part);
        }
        return view! { root = ::zenui_runtime; <view part={part} /> };
    }
    let body = if unique.len() == 1 {
        let msg = unique.into_iter().next().unwrap_or_default();
        Children::from(move || view! { root = ::zenui_runtime; <text>{once(msg)}</text> })
    } else {
        Children::from(move || render_multi_error_list(unique))
    };
    let part = PartContext::new()
        .attr(semantic_role(Role::Alert))
        .attr(attr("data-slot", "field-error"))
        .sheet(field_error_recipe())
        .class_input(class)
        .children(body);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

// 供测试校验 FieldLabel 叠加 Label 基础配方时的级联优先级。
#[allow(dead_code)]
fn field_label_combined_sheets() -> [&'static Sheet; 2] {
    [label_recipe(), field_label_recipe()]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, ColorSchemePref, Compose, ComposeInput, ElementTree, Environment, Facts,
        FlexDirectionVal, Inherited, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet,
        TextAlignVal, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        FieldOrientation, dedupe_field_errors, field_content_recipe, field_description_recipe,
        field_error_recipe, field_group_recipe, field_label_combined_sheets, field_label_recipe,
        field_legend_recipe, field_separator_content_recipe, field_separator_recipe,
        field_set_recipe, field_title_recipe, field_variants,
    };

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn field_recipes_compile_and_resolve_orientations_invalid_and_selectable_card_label() {
        for sheet in [
            field_set_recipe(),
            field_legend_recipe(),
            field_group_recipe(),
            field_content_recipe(),
            field_label_recipe(),
            field_title_recipe(),
            field_description_recipe(),
            field_separator_recipe(),
            field_separator_content_recipe(),
            field_error_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }
        for orient in FieldOrientation::ALL {
            for sheet in field_variants(orient) {
                assert!(sheet.is_compiled());
            }
        }

        let theme = Theme::light();
        let env = themed_env(theme.clone());
        let destructive = theme.color(ColorToken::Destructive).expect("destructive");
        let ring = theme.color(ColorToken::Ring).expect("ring");

        // 1. Vertical / Horizontal orientation & invalid color.
        let [base, vert] = field_variants(FieldOrientation::Vertical);
        let vert_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(vert)).unwrap();
        let inv_field = Resolve::run_with_written(ResolveInput::new(
            vert_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view")
                        .with_attr("role", "group")
                        .with_attr("data-slot", "field")
                        .with_attr("data-invalid", "true"),
                    base,
                ),
                vert,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid vertical field")
        .style;
        assert_eq!(inv_field.layout.flex_direction, FlexDirectionVal::Column);
        assert_eq!(inv_field.text.color.0, destructive);

        let [base, horiz] = field_variants(FieldOrientation::Horizontal);
        let horiz_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(horiz)).unwrap();
        let horiz_field = Resolve::run_with_written(ResolveInput::new(
            horiz_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view")
                        .with_attr("role", "group")
                        .with_attr("data-slot", "field")
                        .with_attr("data-orientation", "horizontal"),
                    base,
                ),
                horiz,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("horizontal field")
        .style;
        assert_eq!(horiz_field.layout.flex_direction, FlexDirectionVal::Row);

        // 2. FieldLabel selectable card: border + ring on inner focus-visible + hover blocked when disabled.
        let [lbl_base, lbl_field] = field_label_combined_sheets();
        let lbl_set = Compose::run(
            ComposeInput::new()
                .with_recipe(lbl_base)
                .with_recipe(lbl_field),
        )
        .unwrap();

        let make_card = |target_env: &Environment,
                         hover: bool,
                         focused: bool,
                         disabled: bool,
                         checked: bool,
                         selected: bool| {
            let mut tree = ElementTree::new();
            let mut lbl_facts = attach(
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "field-label"),
                    lbl_base,
                ),
                lbl_field,
            );
            if hover {
                lbl_facts = lbl_facts.with_states(PseudoStateFlags::HOVER);
            }
            let lbl_id = tree.add_node(None, lbl_facts).unwrap();
            let inner_field = tree
                .add_node(
                    Some(lbl_id),
                    NodeFacts::new("view").with_attr("data-slot", "field"),
                )
                .unwrap();
            let mut ctrl = NodeFacts::new("view").with_attr("role", "checkbox");
            if focused {
                ctrl = ctrl.with_states(PseudoStateFlags::FOCUS_VISIBLE);
            }
            if disabled {
                ctrl = ctrl
                    .with_states(PseudoStateFlags::DISABLED)
                    .with_attr("data-disabled", "");
            }
            if checked {
                ctrl = ctrl.with_attr("data-checked", "");
            }
            if selected {
                ctrl = ctrl.with_attr("data-selected", "");
            }
            tree.add_node(Some(inner_field), ctrl).unwrap();
            Resolve::run_with_written(ResolveInput::new(
                lbl_set,
                &Facts::in_tree(Arc::new(tree), lbl_id),
                &Inherited::root(target_env),
                target_env,
                ThemeGeneration::INITIAL,
            ))
            .expect("card label")
            .style
        };

        // Plain non-card FieldLabel must keep 0px border width.
        let plain_label = Resolve::run_with_written(ResolveInput::new(
            lbl_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "field-label"),
                    lbl_base,
                ),
                lbl_field,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("plain label")
        .style;
        assert!((plain_label.layout.border_width.top.to_f64_px() - 0.0).abs() < 0.05);

        let dark_theme = Theme::dark();
        let dark_ring = dark_theme.color(ColorToken::Ring).expect("dark ring");
        let dark_tokens_light_scheme = themed_env(dark_theme.clone());
        let mut dark_env = themed_env(dark_theme);
        dark_env.color_scheme = ColorSchemePref::Dark;

        for (mode, target_env, expected_ring) in
            [("light", &env, ring), ("dark", &dark_env, dark_ring)]
        {
            let card_idle = make_card(target_env, false, false, false, false, false);
            let card_hover = make_card(target_env, true, false, false, false, false);
            let card_disabled_hover = make_card(target_env, true, false, true, false, false);
            let card_focused = make_card(target_env, false, true, false, false, false);
            let card_checked = make_card(target_env, false, false, false, true, false);
            let card_selected = make_card(target_env, false, false, false, false, true);
            let card_checked_focused = make_card(target_env, false, true, false, true, false);

            assert!((card_idle.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05);
            assert_ne!(
                card_hover.paint.background_color, card_idle.paint.background_color,
                "{mode}: enabled selectable FieldLabel must tint on hover"
            );
            assert_eq!(
                card_disabled_hover.paint.background_color, card_idle.paint.background_color,
                "{mode}: disabled selectable FieldLabel must NOT tint on hover"
            );
            assert_eq!(card_focused.paint.border_color.top.0, expected_ring);
            assert!(
                !card_focused
                    .paint
                    .box_shadow
                    .as_deref()
                    .unwrap_or(&[])
                    .is_empty(),
                "{mode}: selectable FieldLabel must show 3px ring when inner control has focus-visible"
            );
            assert_ne!(
                card_checked.paint.background_color, card_idle.paint.background_color,
                "{mode}: checked selectable FieldLabel must apply primary tint"
            );
            assert_ne!(
                card_checked.paint.border_color.top.0, card_idle.paint.border_color.top.0,
                "{mode}: checked selectable FieldLabel must override default border-border with primary border"
            );
            assert_ne!(
                card_selected.paint.border_color.top.0, card_idle.paint.border_color.top.0,
                "{mode}: selected selectable FieldLabel must override default border-border with primary border"
            );
            assert_eq!(
                card_checked_focused.paint.border_color.top.0, expected_ring,
                "{mode}: focus-visible border-ring must still beat checked border tint"
            );
            if mode == "dark" {
                let light_scheme_checked =
                    make_card(&dark_tokens_light_scheme, false, false, false, true, false);
                let light_scheme_selected =
                    make_card(&dark_tokens_light_scheme, false, false, false, false, true);
                assert_ne!(
                    card_checked.paint.background_color,
                    light_scheme_checked.paint.background_color,
                    "dark:has-data-checked:bg-primary/10 must override light bg-primary/5 under ColorSchemePref::Dark"
                );
                assert_ne!(
                    card_checked.paint.border_color.top,
                    light_scheme_checked.paint.border_color.top,
                    "dark:has-data-checked:border-primary/20 must override light border-primary/30 under ColorSchemePref::Dark"
                );
                assert_ne!(
                    card_selected.paint.background_color,
                    light_scheme_selected.paint.background_color,
                    "dark:has-data-selected:bg-primary/10 must override light bg-primary/5 under ColorSchemePref::Dark"
                );
                assert_ne!(
                    card_selected.paint.border_color.top,
                    light_scheme_selected.paint.border_color.top,
                    "dark:has-data-selected:border-primary/20 must override light border-primary/30 under ColorSchemePref::Dark"
                );
            }
        }

        // 3. FieldDescription uses logical text-start.
        let desc_set =
            Compose::run(ComposeInput::new().with_recipe(field_description_recipe())).unwrap();
        let mut rtl_env = env;
        rtl_env.direction = CascadeDirection::Rtl;
        let desc_style = Resolve::run_with_written(ResolveInput::new(
            desc_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "field-description"),
                field_description_recipe(),
            )),
            &Inherited::root(&rtl_env),
            &rtl_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("desc")
        .style;
        assert_eq!(desc_style.text.text_align, TextAlignVal::Start);
    }

    #[test]
    fn dedupe_field_errors_filters_blank_and_preserves_first_seen_order() {
        let raw = vec![
            String::from("  "),
            String::from("Required"),
            String::from("Too short"),
            String::from("Required"),
            String::from(""),
            String::from("  Too short  "),
        ];
        assert_eq!(
            dedupe_field_errors(&raw),
            vec![String::from("Required"), String::from("Too short")]
        );
        assert!(dedupe_field_errors(&[String::from("   ")]).is_empty());
    }

    #[test]
    fn selectable_field_label_suppresses_inner_control_focus_ring_without_breaking_standalone() {
        let env = themed_env(Theme::light());
        let [lbl_base, lbl_field] = field_label_combined_sheets();
        let controls = [
            ("checkbox", crate::checkbox::checkbox_recipe()),
            ("radio", crate::radio_group::radio_group_item_recipe()),
            ("switch", crate::switch::switch_recipe()),
        ];

        for (role, recipe) in controls {
            let set = Compose::run(ComposeInput::new().with_recipe(recipe)).unwrap();
            let standalone = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::standalone(attach(
                    NodeFacts::new("view")
                        .with_attr("role", role)
                        .with_states(PseudoStateFlags::FOCUS_VISIBLE),
                    recipe,
                )),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("standalone focused control")
            .style;
            assert!(
                !standalone
                    .paint
                    .box_shadow
                    .as_deref()
                    .unwrap_or(&[])
                    .is_empty(),
                "standalone {role} must keep its focus-visible ring"
            );

            let mut tree = ElementTree::new();
            let lbl_id = tree
                .add_node(
                    None,
                    attach(
                        attach(
                            NodeFacts::new("view").with_attr("data-slot", "field-label"),
                            lbl_base,
                        ),
                        lbl_field,
                    ),
                )
                .unwrap();
            let field_id = tree
                .add_node(
                    Some(lbl_id),
                    NodeFacts::new("view").with_attr("data-slot", "field"),
                )
                .unwrap();
            let ctrl_id = tree
                .add_node(
                    Some(field_id),
                    attach(
                        NodeFacts::new("view")
                            .with_attr("role", role)
                            .with_states(PseudoStateFlags::FOCUS_VISIBLE),
                        recipe,
                    ),
                )
                .unwrap();
            let inside_card = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::in_tree(Arc::new(tree), ctrl_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("card focused control")
            .style;
            assert!(
                inside_card
                    .paint
                    .box_shadow
                    .as_deref()
                    .unwrap_or(&[])
                    .is_empty(),
                "{role} inside selectable FieldLabel > Field must suppress its inner focus ring"
            );
        }
    }
}
