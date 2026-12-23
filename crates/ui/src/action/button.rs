//! `Button`：纯无样式、面向未来的按钮行为原语（镜像 `@ui-sdk` `button` 规范）。
//!
//! 职责边界：
//! - **零默认视觉样式**：不携带任何颜色、内边距、圆角或字号配方；视觉皮肤由调用方
//!   或 `zenui::shadcn::Button` 通过 `render` / `PartContext` / `class` 叠加。
//! - **零双桥接**：原生 `<button>` 与多态元素（`<view role="button">`、`<text role="link">`）
//!   全部直接依赖 `zenui-runtime` 内建的 `aria-disabled` 阻断、`Enter` keydown / `Space`
//!   keydown `:active` → keyup 激活与 `Blur`/`Escape` 取消机制，不再叠加旧版 `Pressable`
//!   状态机或合成第二套 click。
//! - **智能原生与多态区分**：检查最终根元素标签（经 [`MountPlan::map_root_element`]）：
//!   - 原生 `<button>`：写入默认 `type`（`"button"` / `"submit"` / `"reset"`），硬禁用写原生
//!     `disabled`，软禁用（`focusable_when_disabled` 或 `pending`）只写 `aria-disabled` 以保持焦点；
//!   - 非 `<button>`（如 `<view>` 或 `<text role="link">`）：不写 HTML `type`，未显式声明 `role`
//!     时补 `role="button"`（保留显式 `role="link"` 等语义），统一用 `aria-disabled` 阻断激活，
//!     未显式声明 `tab-index` 时按 `!(disabled && !focusable_when_disabled)` 管理 Tab 可达性
//!     （`0` 保留在 Tab 序，`-1` 移出 Tab 序但仍允许程序聚焦）。
//! - **1 秒延迟 `pending` 读屏播报**：按钮进入 `pending` 持续满 1 秒时经注入的 [`RuntimeClock`]
//!   向同 runtime 已挂载的 [`AnnouncerHost`](crate::AnnouncerHost) 礼貌播报 `pending_announcement`
//!   （默认 `"Loading"`，空串禁用）；在 1 秒前结束 `pending` 或按钮卸载时立即取消，不残留定时任务。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_macro::component;
use zenui_runtime::{
    DeadlineSource, DeadlineSourceError, PreparedDeadlines, Read, RuntimeClock, memo, mount_cx,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, attr, element, keyed_attr, semantic_role, semantic_state,
};

use crate::control::BoolProp;

/// 按钮持续 `pending` 达到该时长后触发一次礼貌读屏播报。
pub const PENDING_ANNOUNCEMENT_DELAY: Duration = Duration::from_secs(1);

/// `pending_announcement` 未指定时的默认播报文本。
pub const DEFAULT_PENDING_ANNOUNCEMENT: &str = "Loading";

/// 原生 `<button>` 元素的表单提交行为；默认 [`ButtonType::Button`]，避免表单内普通按钮意外提交。
///
/// 按钮通过 `render` 渲染为非 `<button>` 元素时，该属性不会发射到元素上。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonType {
    /// 普通动作按钮（`type="button"`，默认）。
    #[default]
    Button,
    /// 表单提交按钮（`type="submit"`）。
    Submit,
    /// 表单重置按钮（`type="reset"`）。
    Reset,
}

impl ButtonType {
    /// 写入原生 `<button>` `type` 属性的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Submit => "submit",
            Self::Reset => "reset",
        }
    }
}

struct PendingAnnounceState {
    is_pending: bool,
    active_since: Option<Duration>,
    announced: bool,
    due_pending: bool,
}

struct PendingAnnounceDeadline {
    state: Rc<RefCell<PendingAnnounceState>>,
    clock: RuntimeClock,
    runtime_id: u32,
    message: String,
}

impl DeadlineSource for PendingAnnounceDeadline {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        let state = self.state.borrow();
        if !state.is_pending || state.announced {
            return Ok(None);
        }
        let Some(since) = state.active_since else {
            return Ok(None);
        };
        let elapsed = self.clock.now().saturating_sub(since);
        Ok(Some(PENDING_ANNOUNCEMENT_DELAY.saturating_sub(elapsed)))
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        let due = self.next_timeout()? == Some(Duration::ZERO);
        self.state.borrow_mut().due_pending = due;
        Ok(due.then(|| PreparedDeadlines::new(1)))
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        let should_fire = {
            let mut state = self.state.borrow_mut();
            if !state.due_pending {
                return Ok(false);
            }
            state.due_pending = false;
            if state.is_pending && state.active_since.is_some() && !state.announced {
                state.announced = true;
                state.active_since = None;
                true
            } else {
                false
            }
        };
        if should_fire {
            let _ = crate::announcer::announce_polite_in(self.runtime_id, &self.message);
        }
        Ok(false)
    }
}

/// 纯无样式按钮行为原语。
///
/// - `disabled`：禁用交互。默认使用原生 `disabled` 移出焦点序；配合 `focusable_when_disabled`
///   时改用 `aria-disabled`，保持焦点与 tooltip 悬停可达。
/// - `focusable_when_disabled`：禁用时是否保持可聚焦与 Tab 可达（`aria-disabled` 模式）。
/// - `pending`：异步进行中态；发布 `aria-busy`、`data-pending` 并用 `aria-disabled` 阻断重复激活，
///   同时保持焦点不丢失。持续满 1 秒时向同 runtime 的 [`AnnouncerHost`](crate::AnnouncerHost)
///   礼貌播报 `pending_announcement`。
/// - `pending_announcement`：长耗时 `pending` 的读屏播报文本；默认 `"Loading"`，空串 `""` 关闭播报。
/// - `button_type`：原生 `<button>` 的表单类型（默认 [`ButtonType::Button`]）；非 `<button>` 元素忽略。
/// - `render`：可选多态渲染器（如渲染为 `<view>`、`<text role="link">` 或叠加皮肤 `PartContext`）。
/// - `children`：按钮内容子树；调用方亦可直接通过 `view!` 组件属性转发传入 `aria:*`、`data:*`、
///   `on:*`、`style`/`style:*`、`ref`、`tab-index`、`access-key` 与 ARIA 关系键。
#[component(root = ::zenui_runtime)]
pub fn Button(
    #[optional] disabled: BoolProp,
    #[optional] focusable_when_disabled: BoolProp,
    #[optional] pending: BoolProp,
    #[optional] pending_announcement: Option<String>,
    #[optional] button_type: ButtonType,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let message = pending_announcement.unwrap_or_else(|| DEFAULT_PENDING_ANNOUNCEMENT.to_owned());
    if !pending.is_static_false() && !message.is_empty() {
        let cx = mount_cx()?;
        let clock = cx.clock()?;
        let runtime_id = cx.owner().runtime_id();
        let initial_pending = pending.read_once_or(false);
        let state = Rc::new(RefCell::new(PendingAnnounceState {
            is_pending: initial_pending,
            active_since: initial_pending.then(|| clock.now()),
            announced: false,
            due_pending: false,
        }));
        let registration = cx.register_deadline_source(PendingAnnounceDeadline {
            state: Rc::clone(&state),
            clock: clock.clone(),
            runtime_id,
            message,
        })?;
        if !pending.is_static() {
            let observe_state = Rc::clone(&state);
            let observe_clock = clock;
            let observe_reg = registration;
            let _ = cx.observe_open(pending.as_read(), move |is_pending| {
                let schedule_changed = {
                    let mut guard = observe_state.borrow_mut();
                    guard.is_pending = is_pending;
                    if is_pending {
                        if guard.active_since.is_none() && !guard.announced {
                            guard.active_since = Some(observe_clock.now());
                            true
                        } else {
                            false
                        }
                    } else if guard.active_since.is_some() || guard.announced || guard.due_pending {
                        guard.active_since = None;
                        guard.announced = false;
                        guard.due_pending = false;
                        true
                    } else {
                        false
                    }
                };
                if schedule_changed {
                    observe_reg.note_schedule_changed();
                }
            })?;
        }
    }

    let base_part = match children {
        Some(children) => PartContext::new().children(children),
        None => PartContext::new(),
    };
    let plan = if let Some(render) = render {
        render.render(base_part)?
    } else {
        let root = base_part.apply_to(element("button", Vec::new(), Vec::new()))?;
        MountPlan::new(vec![root])
    };

    plan.map_root_element(move |el| {
        let is_native = el.tag == "button";
        let all_static =
            disabled.is_static() && focusable_when_disabled.is_static() && pending.is_static();

        if is_native {
            if !el.has_attr("type") {
                el.attrs
                    .push(keyed_attr("type", AttrKey::Type, button_type.as_str()));
            }
            if all_static {
                let d = disabled.current_or(true);
                let f = focusable_when_disabled.current_or(false);
                let p = pending.current_or(false);
                let native_disabled = d && !f;
                let soft_disabled = ((d && f) || p) && !native_disabled;
                if native_disabled {
                    el.attrs.push(keyed_attr(
                        "disabled",
                        AttrKey::Disabled,
                        Read::Static(true),
                    ));
                }
                if soft_disabled {
                    el.attrs
                        .push(semantic_state(AttrKey::AriaDisabled, Read::Static(true)));
                }
            } else if disabled.is_static_false() {
                // `disabled` 为静态 false 时原生禁用恒为假，直接复用 `pending` 读源零开销驱动 `aria-disabled`。
                el.attrs
                    .push(semantic_state(AttrKey::AriaDisabled, pending.as_read()));
            } else {
                let d_native = disabled.clone();
                let f_native = focusable_when_disabled.clone();
                let native_disabled =
                    memo(move || d_native.current_or(true) && !f_native.current_or(false));
                let d_soft = disabled.clone();
                let f_soft = focusable_when_disabled.clone();
                let p_soft = pending.clone();
                let soft_disabled = memo(move || {
                    let d = d_soft.current_or(true);
                    let f = f_soft.current_or(false);
                    let p = p_soft.current_or(false);
                    let hard = d && !f;
                    ((d && f) || p) && !hard
                });
                el.attrs.push(keyed_attr(
                    "disabled",
                    AttrKey::Disabled,
                    Read::from(native_disabled),
                ));
                el.attrs.push(semantic_state(
                    AttrKey::AriaDisabled,
                    Read::from(soft_disabled),
                ));
            }
        } else {
            if !el.has_attr("role") {
                el.attrs.push(semantic_role(Role::Button));
            }
            if all_static {
                let d = disabled.current_or(true);
                let f = focusable_when_disabled.current_or(false);
                let p = pending.current_or(false);
                if d || p {
                    el.attrs
                        .push(semantic_state(AttrKey::AriaDisabled, Read::Static(true)));
                }
                if !el.has_attr("tab-index") {
                    let in_tab_order = !(d && !f);
                    el.attrs.push(keyed_attr(
                        "tab-index",
                        AttrKey::TabIndex,
                        Read::Static(in_tab_order),
                    ));
                }
            } else {
                let aria_disabled = if disabled.is_static_false() {
                    pending.as_read()
                } else if pending.is_static_false() {
                    disabled.as_read()
                } else {
                    let d_aria = disabled.clone();
                    let p_aria = pending.clone();
                    Read::from(memo(move || {
                        d_aria.current_or(true) || p_aria.current_or(false)
                    }))
                };
                el.attrs
                    .push(semantic_state(AttrKey::AriaDisabled, aria_disabled));
                if !el.has_attr("tab-index") {
                    let in_tab_order = if disabled.is_static_false() {
                        Read::Static(true)
                    } else {
                        let d_tab = disabled.clone();
                        let f_tab = focusable_when_disabled.clone();
                        Read::from(memo(move || {
                            !(d_tab.current_or(true) && !f_tab.current_or(false))
                        }))
                    };
                    el.attrs
                        .push(keyed_attr("tab-index", AttrKey::TabIndex, in_tab_order));
                }
            }
        }

        if !pending.is_static_false() {
            el.attrs
                .push(semantic_state(AttrKey::Busy, pending.as_read()));
            el.attrs.push(attr("data-pending", pending.as_read()));
        }
        if !disabled.is_static_false() {
            el.attrs.push(attr("data-disabled", disabled.as_read()));
        }
        Ok(())
    })
}
