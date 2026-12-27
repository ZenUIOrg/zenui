//! 纯无样式 `@ui-sdk` 滑块 6 部件原语：[`Slider`]、[`SliderControl`]、[`SliderTrack`]、
//! [`SliderIndicator`]、[`SliderThumb`] 与 [`SliderValue`]。
//!
//! 几何定位由类型化 CSS 百分比内联属性（`CssStyleValue::Length(Read<Length>)`）驱动：
//! - 零硬编码 `track_length` 像素假设，自动响应任意容器宽度、窗口缩放、DPI、RTL 与垂直模式；
//! - `SliderIndicator` 与默认 `SliderThumbAlignment::Center` 的位置更新只走类型化 `Length::percent`，
//!   几何路径零 CSS 字符串分配与解析（`SliderThumbAlignment::Edge` 另行发射响应式 `translate`
//!   声明，ARIA 数值属性按规范发射数字字符串）；
//! - 指针坐标优先通过 `HitLevel::scene_to_local` 逆变换投影到轨道本地尺寸，2D 旋转/缩放完全不变。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::ChangeSource;
use zenui_macro::{component, view};
use zenui_runtime::model::{FilterId, FilterSpec, Row, RowId, SchemaBuilder, Store as RowStore};
use zenui_runtime::{
    BlurEvent, DeadlineRegistration, DeadlineSource, DeadlineSourceError, FocusEvent, InputEvent,
    KeyEvent, MountError, PointerEvent, PointerEventKind, PreparedDeadlines, Read, RowView, Signal,
    element_ref, memo, mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::Length;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, PlanNode, attr, for_each, keyed_attr, on_blur, on_focus,
    on_input, on_keydown, on_lost_pointer_capture, on_pointer_cancel, on_pointer_down,
    on_pointer_move, on_pointer_up, semantic_role, semantic_state, semantic_text, show,
};

use super::context::{SliderContext, SliderCore};
use super::model::normalize_zero;
use super::types::{SliderController, SliderThumbAlignment};

fn apply_shared_data_attrs(core: &Rc<SliderCore>, mut part: PartContext) -> PartContext {
    let orient_str = core.orientation.as_str();
    let orient_flag = if core.orientation.is_vertical() {
        "data-vertical"
    } else {
        "data-horizontal"
    };
    let dragging = {
        let core = Rc::clone(core);
        Read::from(memo(move || core.dragging_thumb_tracked().is_some()))
    };
    part = part
        .attr(attr("data-orientation", orient_str))
        .attr(attr(orient_flag, Read::Static(true)))
        .attr(attr("data-dragging", dragging));
    if !core.disabled.is_static_false() {
        part = part.attr(attr("data-disabled", core.disabled_read.clone()));
    }
    if !core.read_only.is_static_false() {
        part = part.attr(attr("data-readonly", core.read_only_read.clone()));
    }
    if !core.required.is_static_false() {
        part = part.attr(attr("data-required", core.required.as_read()));
    }
    part
}

fn format_num(v: f64) -> String {
    format!("{}", normalize_zero(v))
}

/// 纯无样式滑块根容器（`role="group"`，共享 [`SliderContext`]）。
#[component(root = ::zenui_runtime)]
pub fn Slider(
    context: SliderContext,
    #[optional] controller: Option<SliderController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("Slider"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("Slider"));
    }
    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || ctrl.detach(token))?;
    }
    let mut part =
        apply_shared_data_attrs(&core, PartContext::new().attr(semantic_role(Role::Group)));
    if !core.direction.is_static_ltr() {
        part = part.attr(keyed_attr(
            "dir",
            AttrKey::Dir,
            core.direction.as_dir_attr_read(),
        ));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块交互控制区（承接指针按下、捕获、拖拽与焦点代理）。
#[component(root = ::zenui_runtime)]
pub fn SliderControl(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .core()
        .ok_or(MountError::Component("SliderControl"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("SliderControl"));
    }
    let mut cx = mount_cx()?;
    let alive_sig = signal(true);
    let control_id = core.register_control(alive_sig);
    let cleanup_core = Rc::downgrade(&core);
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.clear_drag_on_cleanup(control_id);
        }
    })?;
    if !core.disabled.is_static_false() || !core.read_only.is_static_false() {
        let dis = core.disabled.clone();
        let ro = core.read_only.clone();
        let blocked = Read::from(memo(move || dis.current_or(true) || ro.current_or(true)));
        let obs_core = Rc::downgrade(&core);
        let _ = cx.observe_open(blocked, move |is_blocked| {
            if is_blocked && let Some(core) = obs_core.upgrade() {
                core.cancel_active_drag();
            }
        })?;
    }
    let core_down = Rc::clone(&core);
    let core_move = Rc::clone(&core);
    let core_up = Rc::clone(&core);
    let core_cancel = Rc::clone(&core);
    let core_lost = Rc::clone(&core);
    let core_focus = Rc::clone(&core);
    let core_blur = Rc::clone(&core);

    // 拖拽期间若禁用或只读变真，立即标记活动会话作废（兼容未触发 observe_open 的同步刷新路径）；
    // 空闲时禁用才落到控制区，拖拽中保持可承接取消/失捕事件。
    let control_disabled = {
        let dis = core.disabled.clone();
        let ro = core.read_only.clone();
        let gate_core = Rc::clone(&core);
        Read::from(memo(move || {
            let is_dis = dis.current_or(true);
            let is_ro = ro.current_or(true);
            if is_dis || is_ro {
                gate_core.note_gate_blocked_in_memo();
            }
            is_dis && gate_core.dragging_thumb_tracked().is_none()
        }))
    };

    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .bind(core.control_ref)
            .attr(keyed_attr("disabled", AttrKey::Disabled, control_disabled))
            .attr(keyed_attr(
                "tab-index",
                AttrKey::TabIndex,
                Read::Static(false),
            ))
            .css_style("position", "relative")
            .attr(on_pointer_down(move |event: &mut PointerEvent| {
                if core_down.on_pointer(control_id, event) {
                    event.consume();
                }
            }))
            .attr(on_pointer_move(move |event: &mut PointerEvent| {
                if !matches!(
                    event.kind(),
                    PointerEventKind::Enter | PointerEventKind::Leave
                ) && core_move.on_pointer(control_id, event)
                {
                    event.consume();
                }
            }))
            .attr(on_pointer_up(move |event: &mut PointerEvent| {
                if core_up.on_pointer(control_id, event) {
                    event.consume();
                }
            }))
            .attr(on_pointer_cancel(move |event: &mut PointerEvent| {
                if core_cancel.on_pointer(control_id, event) {
                    event.consume();
                }
            }))
            .attr(on_lost_pointer_capture(move |event: &mut PointerEvent| {
                if core_lost.on_pointer(control_id, event) {
                    event.consume();
                }
            }))
            .attr(on_focus(move |event: &mut FocusEvent| {
                core_focus.on_control_focus_proxy(event);
            }))
            .attr(on_blur(move |event: &mut BlurEvent| {
                core_blur.on_blur(Some(control_id), event);
            })),
    );
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块轨道部件（百分比参照框 `position: relative`）。
#[component(root = ::zenui_runtime)]
pub fn SliderTrack(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderTrack"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("SliderTrack"));
    }
    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .bind(core.track_ref)
            .attr(semantic_role(Role::Presentation))
            .css_style("position", "relative"),
    );
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块已选区间填充条（全类型化百分比定位，240Hz 零字符串分配）。
#[component(root = ::zenui_runtime)]
pub fn SliderIndicator(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .core()
        .ok_or(MountError::Component("SliderIndicator"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("SliderIndicator"));
    }
    let vertical = core.orientation.is_vertical();
    let start_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (start, _) = core.indicator_percents_tracked();
            Length::percent(start)
        }))
    };
    let size_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (_, size) = core.indicator_percents_tracked();
            Length::percent(size)
        }))
    };

    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .attr(semantic_role(Role::Presentation))
            .css_style("position", "absolute"),
    );
    if vertical {
        part = part
            .css_style("bottom", start_len)
            .css_style("height", size_len)
            .css_style("left", Length::px(0.0))
            .css_style("right", Length::px(0.0));
    } else {
        part = part
            .css_style("inset-inline-start", start_len)
            .css_style("width", size_len)
            .css_style("top", Length::px(0.0))
            .css_style("bottom", Length::px(0.0));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块拖动柄原语（`role="slider"`、邻居有界 UIA `RangeValue` 与零分配百分比定位）。
#[component(root = ::zenui_runtime)]
pub fn SliderThumb(
    context: SliderContext,
    #[optional] index: usize,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderThumb"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("SliderThumb"));
    }
    let el_ref = element_ref();
    let thumb_alive = signal(true);
    let mut cx = mount_cx()?;
    let thumb_id = core.register_thumb(index, el_ref, cx.owner(), thumb_alive)?;
    let cleanup_core = Rc::downgrade(&core);
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.unregister_thumb(thumb_id);
        }
    })?;

    let vertical = core.orientation.is_vertical();
    let range = core.range;
    let value_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let vals = core.values_tracked();
            let v = SliderCore::thumb_value_for(&vals, index, range.min);
            format_num(v)
        }))
    };
    let value_min_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (lo, _) = core.thumb_bounds_tracked(index);
            format_num(lo)
        }))
    };
    let value_max_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (_, hi) = core.thumb_bounds_tracked(index);
            format_num(hi)
        }))
    };
    let value_text_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let vals = core.values_tracked();
            let v = SliderCore::thumb_value_for(&vals, index, range.min);
            core.format_one(v)
        }))
    };
    let pct_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            Length::percent(core.thumb_percent_tracked(index))
        }))
    };
    let thumb_dragging = {
        let core = Rc::clone(&core);
        Read::from(memo(move || core.dragging_thumb_tracked() == Some(index)))
    };
    let thumb_last_active = {
        let last = core.last_active_thumb;
        Read::from(memo(move || last.try_get().ok().flatten() == Some(index)))
    };
    let tab_index = {
        let dis = core.disabled.clone();
        Read::from(memo(move || !dis.current_or(true)))
    };

    let key_core = Rc::clone(&core);
    let input_core = Rc::clone(&core);
    let focus_core = Rc::clone(&core);
    let blur_core = Rc::clone(&core);

    let mut part = PartContext::new()
        .bind(el_ref)
        .attr(semantic_role(Role::Slider))
        .attr(semantic_text(
            AttrKey::Orientation,
            core.orientation.as_str(),
        ))
        .attr(keyed_attr("value", AttrKey::Value, value_str))
        .attr(semantic_text(AttrKey::ValueMin, value_min_str))
        .attr(semantic_text(AttrKey::ValueMax, value_max_str))
        .attr(semantic_text(
            AttrKey::ValueStep,
            Read::Static(format_num(range.step)),
        ))
        .attr(semantic_text(AttrKey::ValueText, value_text_str))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            core.disabled_read.clone(),
        ))
        .attr(keyed_attr("tab-index", AttrKey::TabIndex, tab_index))
        .attr(attr("data-index", index))
        .attr(attr("data-dragging", thumb_dragging))
        .attr(attr("data-last-active", thumb_last_active))
        .css_style("position", "absolute")
        .attr(on_keydown(move |event: &mut KeyEvent| {
            let modifiers = event.modifiers();
            if modifiers.control() || modifiers.alt() || modifiers.meta() {
                return;
            }
            if key_core.on_key(index, event.key(), modifiers.shift()) {
                event.consume();
            }
        }))
        .attr(on_input(move |event: &mut InputEvent| {
            let Ok(v) = event.value().trim().parse::<f64>() else {
                return;
            };
            let source = Some(ChangeSource::of_input(event.source(), None));
            if input_core.on_a11y_input(index, v, source) {
                event.consume();
            }
        }))
        .attr(on_focus(move |event: &mut FocusEvent| {
            focus_core.on_thumb_focus(index, event);
        }))
        .attr(on_blur(move |event: &mut BlurEvent| {
            blur_core.on_blur(None, event);
        }));

    if !core.read_only.is_static_false() {
        part = part.attr(semantic_state(
            AttrKey::ReadOnly,
            core.read_only_read.clone(),
        ));
    }

    // 结构定位几何：纯定位与堆叠层级，不含任何视觉样式（对齐 @ui-sdk thumbStyle）。
    if vertical {
        part = part
            .css_style("bottom", pct_len)
            .css_style("left", Length::percent(50.0));
        match core.thumb_alignment {
            SliderThumbAlignment::Center => {
                part = part.sheet(crate::ui_recipe!(
                    "-translate-x-1/2 translate-y-1/2 data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
            SliderThumbAlignment::Edge => {
                let core = Rc::clone(&core);
                let tr = Read::from(memo(move || {
                    let pct = core.thumb_percent_tracked(index);
                    format!("-50% {pct}%")
                }));
                part = part.css_style("translate", tr).sheet(crate::ui_recipe!(
                    "data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
        }
    } else {
        part = part
            .css_style("inset-inline-start", pct_len)
            .css_style("top", Length::percent(50.0));
        match core.thumb_alignment {
            SliderThumbAlignment::Center => {
                part = part.sheet(crate::ui_recipe!(
                    "ltr:-translate-x-1/2 rtl:translate-x-1/2 -translate-y-1/2 data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
            SliderThumbAlignment::Edge => {
                let core = Rc::clone(&core);
                let tr = Read::from(memo(move || {
                    let pct = core.thumb_percent_tracked(index);
                    if core.direction.is_rtl_tracked() {
                        format!("{pct}% -50%")
                    } else {
                        format!("-{pct}% -50%")
                    }
                }));
                part = part.css_style("translate", tr).sheet(crate::ui_recipe!(
                    "data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
        }
    }

    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块格式化值展示部件（默认 `aria-hidden="true"` 避免与 `RangeValue` 重复朗读）。
#[component(root = ::zenui_runtime)]
pub fn SliderValue(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderValue"))?;
    if !core.is_mount_valid() {
        return Err(MountError::Component("SliderValue"));
    }
    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new().attr(semantic_state(AttrKey::AriaHidden, Read::Static(true))),
    );
    let resolved_children = children.unwrap_or_else(|| {
        let core = Rc::clone(&core);
        let formatted = Read::from(memo(move || core.format_all(&core.values_tracked())));
        Children::from(move || Ok(MountPlan::new(vec![PlanNode::Text(formatted)])))
    });
    part = part.children(resolved_children);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <text part={part} /> }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThumbRow {
    index: usize,
}

impl Row for ThumbRow {
    type Key = usize;

    fn key(&self) -> usize {
        self.index
    }
}

const ALL_THUMBS_FILTER: FilterId = FilterId::new(0);

struct AllThumbsFilter;

impl FilterSpec<ThumbRow> for AllThumbsFilter {
    fn id(&self) -> FilterId {
        ALL_THUMBS_FILTER
    }

    fn watched_fields(&self) -> &'static [zenui_runtime::model::FieldId] {
        &[]
    }

    fn matches(&self, _row: &ThumbRow) -> bool {
        true
    }
}

fn sync_extra_thumb_rows(
    store: &RowStore<ThumbRow>,
    row_ids: &RefCell<Vec<RowId>>,
    synced_extra: Signal<usize>,
    base_count: usize,
    total_target: usize,
) {
    let extra_target = total_target.max(1).saturating_sub(base_count);
    let new_len = {
        let mut ids = row_ids.borrow_mut();
        while ids.len() < extra_target {
            let idx = base_count + ids.len();
            if let Ok((id, _)) = store.insert(ThumbRow { index: idx }) {
                ids.push(id);
            } else {
                break;
            }
        }
        while ids.len() > extra_target {
            if let Some(id) = ids.pop() {
                let _ = store.remove(id);
            }
        }
        ids.len()
    };
    synced_extra.set(new_len);
}

struct ThumbCountSyncSource {
    core: Weak<SliderCore>,
    store: RowStore<ThumbRow>,
    row_ids: Rc<RefCell<Vec<RowId>>>,
    latest_count: Rc<Cell<usize>>,
    synced_extra: Signal<usize>,
    base_count: usize,
    due: bool,
}

impl DeadlineSource for ThumbCountSyncSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        if self.core.upgrade().is_none() {
            return Ok(None);
        }
        // Query/Prepare 阶段未安装 runtime 上下文，只能读取纯本地 `latest_count` Cell。
        let extra_target = self.latest_count.get().saturating_sub(self.base_count);
        if self.row_ids.borrow().len() != extra_target {
            Ok(Some(Duration::ZERO))
        } else {
            Ok(None)
        }
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        if self.core.upgrade().is_none() {
            self.due = false;
            return Ok(None);
        }
        let extra_target = self.latest_count.get().saturating_sub(self.base_count);
        if self.row_ids.borrow().len() != extra_target {
            self.due = true;
            Ok(Some(PreparedDeadlines::new(1)))
        } else {
            self.due = false;
            Ok(None)
        }
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if self.due {
            self.due = false;
            if let Some(core) = self.core.upgrade() {
                let len = core.current_values().len().max(1);
                self.latest_count.set(len);
                sync_extra_thumb_rows(
                    &self.store,
                    &self.row_ids,
                    self.synced_extra,
                    self.base_count,
                    len,
                );
            }
        }
        Ok(false)
    }
}

impl SliderContext {
    /// 按当前滑块值的长度响应地渲染并按键协调全部 thumb（供 `zenui::shadcn::Slider` 及自定义多 thumb 组合使用）。
    ///
    /// - 静态/定长单值与范围来源零 `RowStore` 开销直接展开；
    /// - 受控 `Vec<f64>` 来源挂载期零存储写入（兼容 `<Show>` 动态分支），初段 `0..initial` 由
    ///   `<Show>` 即时收缩，超额增长项经按键 `<For>` 在合法事件 turn 内增量协调，既有 thumb
    ///   身份与焦点保持稳定；拖动数值但数量不变时零观察交付、零行表写入。
    pub fn for_each_thumb(
        self,
        factory: impl Fn(usize) -> MountResult<MountPlan> + 'static,
    ) -> MountResult<MountPlan> {
        let core = self.core().ok_or(MountError::Component("Slider"))?;
        let initial_count = core.current_values().len().max(1);
        if !core.is_dynamic_thumb_count() {
            let mut nodes = Vec::with_capacity(initial_count);
            for index in 0..initial_count {
                nodes.extend(factory(index)?.into_nodes());
            }
            return Ok(MountPlan::new(nodes));
        }

        let factory: Rc<dyn Fn(usize) -> MountResult<MountPlan>> = Rc::new(factory);
        let latest_count = Rc::new(Cell::new(initial_count));

        // 附加行存储初始为空，避免在 `<Show>` 结构 staging 期间写入存储触发 StructureWriteRejected。
        let schema = SchemaBuilder::new()
            .filter(AllThumbsFilter)
            .build()
            .map_err(|_| MountError::Component("Slider"))?;
        let store = RowStore::new(schema);
        let row_ids: Rc<RefCell<Vec<RowId>>> = Rc::new(RefCell::new(Vec::new()));
        // 唯一真实来源：记录已同步到 `RowStore` 的附加行数，由 `observe_open` 与 `ThumbCountSyncSource`
        // 共同更新，彻底消除双轨影子状态与 `dispatch_tick`/`settle_observations` 交错漂移。
        let synced_extra = signal(0usize);

        let mut cx = mount_cx()?;
        let deadline_reg: Rc<RefCell<Option<DeadlineRegistration>>> = Rc::new(RefCell::new(None));
        let reg = cx.register_deadline_source(ThumbCountSyncSource {
            core: Rc::downgrade(&core),
            store: store.clone(),
            row_ids: Rc::clone(&row_ids),
            latest_count: Rc::clone(&latest_count),
            synced_extra,
            base_count: initial_count,
            due: false,
        })?;
        *deadline_reg.borrow_mut() = Some(reg);
        let cleanup_reg = Rc::clone(&deadline_reg);
        cx.on_cleanup(move || {
            if let Some(reg) = cleanup_reg.borrow_mut().take() {
                reg.unregister();
            }
        })?;

        let mut nodes = Vec::with_capacity(initial_count + 1);
        for index in 0..initial_count {
            let vis_core = Rc::clone(&core);
            let count_hook =
                (index == 0).then(|| (Rc::clone(&latest_count), Rc::clone(&deadline_reg)));
            let visible = Read::from(memo(move || {
                let len = vis_core.values_tracked().len().max(1);
                if let Some((cell, reg_slot)) = &count_hook
                    && cell.replace(len) != len
                    && let Some(reg) = reg_slot.borrow().as_ref()
                {
                    let _ = reg.note_schedule_changed();
                }
                len > index
            }));
            let f = Rc::clone(&factory);
            nodes.push(show(visible, move || f(index), None));
        }

        let count_core = Rc::clone(&core);
        let needs_sync = Read::from(memo(move || {
            let extra_target = count_core
                .values_tracked()
                .len()
                .max(1)
                .saturating_sub(initial_count);
            extra_target != synced_extra.try_get().unwrap_or(0)
        }));
        let obs_core = Rc::downgrade(&core);
        let obs_store = store.clone();
        let obs_ids = Rc::clone(&row_ids);
        let obs_latest = Rc::clone(&latest_count);
        let _ = cx.observe_open(needs_sync, move |pending| {
            if pending && let Some(core) = obs_core.upgrade() {
                let len = core.current_values().len().max(1);
                obs_latest.set(len);
                sync_extra_thumb_rows(&obs_store, &obs_ids, synced_extra, initial_count, len);
            }
        })?;

        let rows = store.rows(AllThumbsFilter).map_err(MountError::Store)?;
        let f_extra = Rc::clone(&factory);
        nodes.push(for_each(
            rows,
            |row: &ThumbRow| row.index,
            move |row_view: RowView<ThumbRow>| f_extra(row_view.key()),
        ));
        Ok(MountPlan::new(nodes))
    }
}
