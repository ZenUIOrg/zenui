//! `DragReorder` 的挂载：行槽、落点指示、语义与行为适配器。
//!
//! 行按固定槽位挂载，槽位内容从权威顺序的 memo 派生：重排只重绑标签与
//! 状态，节点身份不随顺序变化。拖拽预览在权威顺序上叠加，落点由零高度
//! 指示条表达；指示条始终存在，只在当前落点展开为 2 逻辑点。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;

use zenui_behavior::drag::{DragBehavior, DragSettings};
use zenui_behavior::kernel::BehaviorHost;
use zenui_runtime::{
    MountError, MountPlan, MountResult, Read, element_ref, memo, mount_cx, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Length, Property, StyleDeclaration, parse_class_literal};
use zenui_view::{
    InlineStyle, PlanNode, keyed_attr, on_blur, on_click, on_focus, on_keydown, on_pointer_cancel,
    on_pointer_down, on_pointer_move, on_pointer_up, semantic_label, semantic_role, semantic_state,
    style_height, style_max_height, styled_element, styled_element_with_ref,
};

use super::adapter::{
    ReorderAdapter, blur_handler, click_handler, focus_handler, key_handler,
    pointer_cancel_handler, pointer_down_handler, pointer_move_handler, pointer_up_handler,
};
use super::model::{ReorderModel, with_preview};
use super::props::{
    DragReorderOptions, ReorderHandler, ReorderItem, ReorderOrder, ReorderSelection,
    ReorderSelectionHandler,
};

/// 落点指示条展开时的高度（逻辑点）。
const DROP_INDICATOR_HEIGHT: f32 = 2.0;

/// 挂载一张可重排列表。
pub(super) fn mount_reorder(
    items: Vec<ReorderItem>,
    order: ReorderOrder,
    selected: ReorderSelection,
    label: String,
    on_reorder: ReorderHandler,
    on_select: ReorderSelectionHandler,
    options: DragReorderOptions,
) -> MountResult<MountPlan> {
    options.validate()?;
    validate_items(&items)?;
    let row_height = options.get_row_height();
    let handle = options.get_handle();
    let disabled = options.get_disabled().clone();
    let max_height = options.get_max_height();
    let viewport_height = max_height
        .map(|height| height.resolve(0.0))
        .filter(|height| height.is_finite() && *height > 0.0);
    let auto_scroll = options.get_auto_scroll() && viewport_height.is_some();

    let model = ReorderModel::new(items, order, selected);
    let count = model.len();
    let initial_order = model.order();
    let initial_active = initial_order
        .iter()
        .find(|key| model.item(key).is_some_and(|item| !item.is_disabled()))
        .cloned();

    let root = element_ref();
    let rows: Vec<_> = (0..count).map(|_| element_ref()).collect();
    let preview = signal(None);
    let drop = signal(None);
    let active = signal(initial_active);

    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let mut behavior = DragBehavior::new(root).enabled(!disabled.current());
    if auto_scroll && options.get_edge_zone() > 0.0 && options.get_max_scroll_step() > 0.0 {
        behavior = behavior.with_settings(
            DragSettings::default()
                .with_auto_scroll(options.get_edge_zone(), options.get_max_scroll_step()),
        );
    }
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("reorder behavior host is stopped or exhausted"))?;

    let display = {
        let model = model.clone();
        memo(move || {
            let base = model.order();
            let overlay = preview.get();
            with_preview(base, overlay.as_ref())
        })
    };

    let adapter = Rc::new(RefCell::new(ReorderAdapter::new(
        host,
        key,
        model.clone(),
        root,
        rows.clone(),
        disabled.clone(),
        handle,
        row_height,
        viewport_height,
        auto_scroll,
        preview,
        drop,
        active,
        on_reorder,
        on_select,
        options.get_typeahead_timeout(),
    )));

    let mut children = Vec::with_capacity(count * 2 + 1);
    for (slot, row_ref) in rows.iter().enumerate() {
        children.push(indicator(drop, slot));
        children.push(row(
            &model, &adapter, row_ref, slot, display, preview, active, &disabled, row_height,
            handle,
        ));
    }
    children.push(indicator(drop, count));

    let mut root_attrs = vec![
        semantic_role(Role::List),
        semantic_label(Read::Static(label)),
        semantic_state(AttrKey::MultiSelectable, Read::Static(false)),
        on_pointer_move(pointer_move_handler(Rc::clone(&adapter))),
        on_pointer_up(pointer_up_handler(Rc::clone(&adapter))),
        on_pointer_cancel(pointer_cancel_handler(Rc::clone(&adapter))),
    ];
    root_attrs.shrink_to_fit();

    let mut inline = Vec::new();
    if let Some(height) = max_height {
        inline.push(style_max_height(Read::Static(height)));
    }
    let classes = if max_height.is_some() {
        SCROLLABLE_ROOT.as_slice()
    } else {
        ROOT.as_slice()
    };
    let root_node = styled_element_with_ref("view", root, root_attrs, classes, inline, children);
    Ok(MountPlan::new(vec![root_node]))
}

fn validate_items(items: &[ReorderItem]) -> MountResult<()> {
    let component = MountError::Component("DragReorder");
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    for item in items {
        if item.key().is_empty() || item.label().trim().is_empty() || !seen.insert(item.key()) {
            return Err(component);
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "the row plan is assembled once at mount from the same shared inputs"
)]
fn row(
    model: &ReorderModel,
    adapter: &Rc<RefCell<ReorderAdapter>>,
    row_ref: &zenui_runtime::ElementRef,
    slot: usize,
    display: zenui_runtime::Memo<Vec<String>>,
    preview: zenui_runtime::Signal<Option<super::model::Preview>>,
    active: zenui_runtime::Signal<Option<String>>,
    disabled: &crate::control::BoolProp,
    row_height: f32,
    handle: bool,
) -> PlanNode {
    let slot_key = memo(move || display.get().get(slot).cloned().unwrap_or_default());
    let slot_item = {
        let model = model.clone();
        memo(move || {
            model
                .item(&slot_key.get())
                .map(|item| (item.label().to_owned(), item.is_disabled()))
        })
    };
    let label = memo(move || slot_item.get().map(|(label, _)| label).unwrap_or_default());
    let selected_read = {
        let model = model.clone();
        memo(move || model.selected() == Some(slot_key.get()))
    };
    let disabled_read = {
        let disabled = disabled.clone();
        memo(move || disabled.current() || slot_item.get().is_some_and(|(_, disabled)| disabled))
    };
    let tab_stop = memo(move || active.get() == Some(slot_key.get()));
    let highlighted = memo(move || {
        preview
            .get()
            .is_some_and(|preview| preview.key == slot_key.get())
    });

    let mut attrs = vec![
        semantic_role(Role::ListItem),
        semantic_label(Read::from(label)),
        semantic_state(AttrKey::Selected, Read::from(selected_read)),
        semantic_state(AttrKey::Highlighted, Read::from(highlighted)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::from(tab_stop)),
        keyed_attr("disabled", AttrKey::Disabled, Read::from(disabled_read)),
        on_click(click_handler(slot, Rc::clone(adapter))),
        on_focus(focus_handler(slot, Rc::clone(adapter))),
        on_blur(blur_handler(Rc::clone(adapter))),
        on_keydown(key_handler(slot, Rc::clone(adapter))),
    ];
    let mut children = Vec::with_capacity(2);
    if handle {
        children.push(grip(slot, Rc::clone(adapter)));
    } else {
        attrs.push(on_pointer_down(pointer_down_handler(
            slot,
            Rc::clone(adapter),
        )));
    }
    children.push(PlanNode::Text(Read::from(label)));

    let inline = vec![style_height(Read::Static(Length::px(row_height)))];
    styled_element_with_ref("view", *row_ref, attrs, ROW.as_slice(), inline, children)
}

fn grip(slot: usize, adapter: Rc<RefCell<ReorderAdapter>>) -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            on_pointer_down(pointer_down_handler(slot, adapter)),
        ],
        GRIP.as_slice(),
        Vec::new(),
        Vec::new(),
    )
}

fn indicator(drop: zenui_runtime::Signal<Option<usize>>, slot: usize) -> PlanNode {
    let height = memo(move || {
        if drop.get() == Some(slot) {
            Length::px(DROP_INDICATOR_HEIGHT)
        } else {
            Length::px(0.0)
        }
    });
    let inline = vec![InlineStyle {
        property: Property::Height,
        slot: zenui_view::StyleSlot::Length(Read::from(height)),
    }];
    styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        INDICATOR.as_slice(),
        inline,
        Vec::new(),
    )
}

fn parsed(literal: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(literal).unwrap_or_else(|errors| {
        panic!("invalid internal DragReorder class literal {literal:?}: {errors:?}")
    })
}

static ROOT: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("flex flex-col w-full"));
static SCROLLABLE_ROOT: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("flex flex-col w-full overflow-y-auto"));
static ROW: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "flex flex-row items-center gap-2 px-2 rounded-sm text-sm text-default bg-surface \
         hover:bg-control focus:bg-control selected:bg-accent selected:text-inverse \
         highlighted:bg-control-hover disabled:opacity-50 disabled:text-disabled shrink-0",
    )
});
static GRIP: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("w-1 h-4 rounded-full bg-control-pressed shrink-0 cursor-grab"));
static INDICATOR: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("w-full bg-accent rounded-full shrink-0"));
