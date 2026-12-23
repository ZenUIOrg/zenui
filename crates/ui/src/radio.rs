//! 单选组组件：roving 焦点、单选、禁用项与辅助功能选择语义。

use std::rc::Rc;

use zenui_behavior::kernel::{Behavior, Command};
use zenui_behavior::radio::{
    RadioBehavior, RadioConfig, RadioEvent, RadioItem as BehaviorRadioItem, RadioState,
};
use zenui_behavior::roving::{RovingAxis, RovingDirection};
use zenui_behavior::selection::SelectionOwnership;
use zenui_macro::{component, view};
use zenui_runtime::{
    ChangeEvent, Children, ClickEvent, ElementRef, FocusEvent, Key, KeyEvent, MountPlan,
    MountResult, Read, Signal, element_ref, memo, once, signal, view as plan,
};

use crate::control::{BoolProp, IndexChange, access_key_text};

/// 单选组中的一个成员。
///
/// 成员顺序就是逻辑顺序；下标是选择值与 `on_change` 使用的稳定身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadioItem {
    label: String,
    disabled: bool,
    access_key: Option<char>,
}

impl RadioItem {
    /// 创建一个启用成员。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
            access_key: None,
        }
    }

    /// 设置禁用状态；禁用成员被方向移动、Tab 与选择跳过。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明成员的 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 单选组的值来源。
///
/// [`From<usize>`](Self) 与 [`From<Option<usize>>`](Self) 构造非受控初值；
/// [`From<Signal<Option<usize>>>`](Self) 构造受控值。`None` 表示没有选中项。
#[derive(Clone)]
pub struct RadioSelection {
    source: RadioSelectionSource,
}

#[derive(Clone)]
enum RadioSelectionSource {
    Uncontrolled(Option<usize>),
    Controlled(Signal<Option<usize>>),
}

impl RadioSelection {
    fn controlled(&self) -> Option<Signal<Option<usize>>> {
        match self.source {
            RadioSelectionSource::Controlled(signal) => Some(signal),
            RadioSelectionSource::Uncontrolled(_) => None,
        }
    }

    fn initial(&self) -> Option<usize> {
        match &self.source {
            RadioSelectionSource::Uncontrolled(index) => *index,
            RadioSelectionSource::Controlled(signal) => signal.get(),
        }
    }
}

impl From<usize> for RadioSelection {
    fn from(index: usize) -> Self {
        Self {
            source: RadioSelectionSource::Uncontrolled(Some(index)),
        }
    }
}

impl From<Option<usize>> for RadioSelection {
    fn from(index: Option<usize>) -> Self {
        Self {
            source: RadioSelectionSource::Uncontrolled(index),
        }
    }
}

impl From<Signal<Option<usize>>> for RadioSelection {
    fn from(signal: Signal<Option<usize>>) -> Self {
        Self {
            source: RadioSelectionSource::Controlled(signal),
        }
    }
}

/// 单选组的配置。
///
/// 默认水平、LTR、首尾循环、启用且可写。`description` 渲染为组下方的说明
/// 文本，并通过 `described-by` 关系成为 UIA HelpText。
#[derive(Clone, Debug)]
pub struct RadioGroupConfig {
    axis: RovingAxis,
    direction: RovingDirection,
    wrap: bool,
    disabled: BoolProp,
    read_only: BoolProp,
    description: Read<String>,
}

impl RadioGroupConfig {
    /// 水平、LTR、循环、启用且可写的配置。
    pub fn horizontal() -> Self {
        Self::default()
    }

    /// 垂直组：只接受上下方向键。
    pub fn vertical() -> Self {
        Self {
            axis: RovingAxis::Vertical,
            ..Self::default()
        }
    }

    /// 双轴组：四个方向键沿同一逻辑顺序移动。
    pub fn both() -> Self {
        Self {
            axis: RovingAxis::Both,
            ..Self::default()
        }
    }

    /// 替换导航方向；RTL 交换左右方向键。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 替换首尾循环策略。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换组禁用状态；动态值必须是 signal。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 替换组只读状态；只读移动焦点但不改变选择。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 替换说明文本。
    #[must_use]
    pub fn description(mut self, description: impl Into<Read<String>>) -> Self {
        self.description = description.into();
        self
    }
}

impl Default for RadioGroupConfig {
    fn default() -> Self {
        Self {
            axis: RovingAxis::Horizontal,
            direction: RovingDirection::Ltr,
            wrap: true,
            disabled: BoolProp::from(false),
            read_only: BoolProp::from(false),
            description: Read::Static(String::new()),
        }
    }
}

/// 单选组。
///
/// 组件的成员容器是 `role="radiogroup"` 的 `view`，成员是它的直接子级
/// `role="radio"` 元素；可见标签与说明文本在成员容器之外，经 `labelled-by`
/// 与 `described-by` 关系成为组名称与 HelpText。组内唯一的 tab stop、
/// 方向/Home/End 导航、RTL 交换与禁用跳过都由行为层决定；成员声明
/// `selected`、`disabled`、`read-only` 与 `tab-index`，因此
/// Selection/SelectionItem、键盘与视觉来自同一份已提交状态。
///
/// 方向键移动焦点并立即选择（自动激活）；Space/Enter、指针、access key 与
/// 辅助技术 `Select` 都选择目标成员。单选组不会因为重复激活、禁用成员或
/// 只读交互而变成空选择。
///
/// ```rust,ignore
/// let choice = signal(Some(1));
/// view! {
///     <RadioGroup
///         items={vec![RadioItem::new("Small"), RadioItem::new("Large").disabled(true)]}
///         selected={choice}
///         label="Size"
///         config={RadioGroupConfig::vertical()}
///         on_change={move |index: usize| choice.set(Some(index))}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn RadioGroup(
    items: impl Into<Vec<RadioItem>>,
    selected: impl Into<RadioSelection>,
    label: impl Into<Read<String>>,
    config: impl Into<RadioGroupConfig>,
    on_change: impl Into<IndexChange>,
) -> MountResult<MountPlan> {
    let items: Vec<RadioItem> = items.into();
    let selected = selected.into();
    let label = label.into();
    let config = config.into();
    let on_change = on_change.into();
    let controller_selected = selected.controlled();
    let initial_selected = selected.initial();
    let refs: Vec<ElementRef> = items.iter().map(|_| element_ref()).collect();
    let behavior = Rc::new(RadioBehavior::new(
        RadioConfig {
            selection: if controller_selected.is_some() {
                SelectionOwnership::Controlled
            } else {
                SelectionOwnership::Uncontrolled
            },
            axis: config.axis,
            direction: config.direction,
            wrap: config.wrap,
            enabled: !config.disabled.read_once_or(true),
            read_only: config.read_only.read_once_or(true),
        },
        items
            .iter()
            .map(|item| BehaviorRadioItem::with_disabled((), item.label.clone(), item.disabled)),
    ));
    let mut initial = behavior.initial();
    if let Some(index) = initial_selected
        && let Some(next) = transition(&behavior, &initial, RadioEvent::SetSelected(Some(index)))
    {
        initial = next;
    }
    let state = signal(initial);
    let group = Rc::new(RadioGroupInner {
        behavior,
        state,
        refs,
        controlled: controller_selected,
        items,
        disabled: config.disabled.clone(),
        read_only: config.read_only.clone(),
        on_change,
    });
    let orientation: Read<String> = Read::Static(
        match config.axis {
            RovingAxis::Vertical => "vertical",
            _ => "horizontal",
        }
        .to_owned(),
    );
    let label_ref = element_ref();
    let description_ref = element_ref();
    let description = config.description.clone();
    let label_text = label.clone();
    let read_only = config.read_only.as_read();
    let row_read_only = read_only.clone();
    let group_children = build_members(Rc::clone(&group));
    let children = Children::from(group_children);
    let orientation_row = orientation.clone();
    let label_row = label_text.clone();

    // 成员必须是 radiogroup 的直接子级，选择容器才把它们的 `selected` 识别为
    // 容器成员；可见标签与说明留在外层，避免把布局文字混进成员集合。
    if config.axis == RovingAxis::Vertical {
        view! {
            root = ::zenui_runtime;
            <view class="flex flex-col gap-1 rounded-sm px-1 py-1">
                <text ref={label_ref} class="font-medium">{label_text}</text>
                <text ref={description_ref} class="text-sm text-muted">{description}</text>
                <view
                    role="radiogroup"
                    class="flex flex-col gap-1"
                    labelled-by={label_ref}
                    orientation={orientation}
                    described-by={description_ref}
                    read-only={read_only}
                >
                    {children}
                </view>
            </view>
        }
    } else {
        view! {
            root = ::zenui_runtime;
            <view class="flex flex-col gap-1 rounded-sm px-1 py-1">
                <text ref={label_ref} class="font-medium">{label_row}</text>
                <text ref={description_ref} class="text-sm text-muted">{description}</text>
                <view
                    role="radiogroup"
                    class="flex flex-row flex-wrap gap-2"
                    labelled-by={label_ref}
                    orientation={orientation_row}
                    described-by={description_ref}
                    read-only={row_read_only}
                >
                    {children}
                </view>
            </view>
        }
    }
}

/// 构造成员挂载计划；成员在组元素下直接展开，因此 UIA 选择容器把它们的
/// `selected` 状态识别为直接子级。
fn build_members(group: Rc<RadioGroupInner>) -> impl FnOnce() -> MountResult<MountPlan> + 'static {
    move || {
        let mut nodes = Vec::with_capacity(group.items.len());
        for index in 0..group.items.len() {
            let item = &group.items[index];
            let member = Rc::clone(&group);
            let label = item.label().to_owned();
            let access_key = item.access_key_char();
            let node_ref = group.refs[index];
            nodes.push(plan::component("RadioOption", move || {
                RadioOption::builder()
                    .group(member)
                    .index(index)
                    .label(label)
                    .access_key(access_key)
                    .node_ref(node_ref)
                    .mount()
            }));
        }
        Ok(MountPlan::new(nodes))
    }
}

fn transition(
    behavior: &RadioBehavior<()>,
    state: &RadioState<()>,
    event: RadioEvent<()>,
) -> Option<RadioState<()>> {
    let (next, _, _) = behavior.transition(state, event).into_parts();
    next
}

/// 一个单选组成员的状态与交互。
///
/// 选中、禁用、tab stop 与只读都是组状态的投影；成员本身不保存第二份
/// 选择值。事件处理器先同步组动态门与受控选择，再派发一次行为事件，并在
/// 选择命令产生时通知一次父级。
struct RadioGroupInner {
    behavior: Rc<RadioBehavior<()>>,
    state: Signal<RadioState<()>>,
    refs: Vec<ElementRef>,
    controlled: Option<Signal<Option<usize>>>,
    items: Vec<RadioItem>,
    disabled: BoolProp,
    read_only: BoolProp,
    on_change: IndexChange,
}

impl RadioGroupInner {
    fn selected_index(&self) -> Option<usize> {
        match self.controlled {
            Some(signal) => signal.get(),
            None => self.state.get().selected(),
        }
    }

    fn is_selected(&self, index: usize) -> bool {
        self.selected_index() == Some(index)
    }

    fn item_enabled(&self, index: usize) -> bool {
        !self.disabled.current_or(true)
            && self
                .items
                .get(index)
                .is_some_and(|item| !item.is_disabled())
    }

    /// 组内唯一 tab stop：已选成员、活动成员、第一个启用成员依次回退。
    fn tab_stop(&self) -> Option<usize> {
        self.selected_index()
            .filter(|index| self.item_enabled(*index))
            .or_else(|| {
                self.state
                    .get()
                    .active()
                    .filter(|index| self.item_enabled(*index))
            })
            .or_else(|| (0..self.items.len()).find(|index| self.item_enabled(*index)))
    }

    fn is_tab_stop(&self, index: usize) -> bool {
        self.tab_stop() == Some(index)
    }

    fn sync(&self) -> RadioState<()> {
        let enabled = !self.disabled.current_or(true);
        let read_only = self.read_only.current_or(true);
        let current = self.state.get();
        let mut state = current.clone();
        if state.is_enabled() != enabled
            && let Some(next) = transition(&self.behavior, &state, RadioEvent::SetEnabled(enabled))
        {
            state = next;
        }
        if state.is_read_only() != read_only
            && let Some(next) =
                transition(&self.behavior, &state, RadioEvent::SetReadOnly(read_only))
        {
            state = next;
        }
        if let Some(signal) = self.controlled {
            let desired = signal.get();
            if desired != state.selected()
                && let Some(next) =
                    transition(&self.behavior, &state, RadioEvent::SetSelected(desired))
            {
                state = next;
            }
        }
        if state != current {
            self.state.set(state.clone());
        }
        state
    }

    fn dispatch(&self, event: RadioEvent<()>, move_focus: bool) {
        let before = self.sync();
        let before_active = before.active();
        let (next, commands, _) = self.behavior.transition(&before, event).into_parts();
        let after = next.clone().unwrap_or_else(|| before.clone());
        if let Some(next) = next {
            self.state.set(next);
        }
        // 行为每次事件至多产生一条 Select；它同时是受控提案与非受控提交。
        // 回调只在这里发出，门拒绝的路径没有命令，因此不会通知。
        for command in &commands {
            if let Command::Select { index, .. } = command {
                self.on_change.emit(*index);
            }
        }
        if move_focus
            && after.active() != before_active
            && let Some(index) = after.active()
            && let Some(reference) = self.refs.get(index)
        {
            let _ = reference.focus();
        }
    }

    fn select(&self, index: usize) {
        self.dispatch(RadioEvent::Select(index), false);
    }

    fn focus_member(&self, index: usize) {
        if let Some(reference) = self.refs.get(index) {
            let _ = reference.focus();
        }
    }

    fn navigate(&self, key: Key) {
        self.dispatch(RadioEvent::Key(key), true);
    }

    fn focused(&self, index: usize) {
        self.dispatch(RadioEvent::Focus(index), false);
    }
}

/// 一个单独的单选成员。
///
/// 成员根是可选中的直接子级；标签、圆点指示与选中状态都来自组投影。
#[component(root = ::zenui_runtime)]
fn RadioOption(
    group: Rc<RadioGroupInner>,
    index: usize,
    label: String,
    access_key: Option<char>,
    node_ref: ElementRef,
) -> MountResult<MountPlan> {
    let selected: Read<bool> = Read::from(memo({
        let group = Rc::clone(&group);
        move || group.is_selected(index)
    }));
    let disabled: Read<bool> = Read::from(memo({
        let group = Rc::clone(&group);
        move || !group.item_enabled(index)
    }));
    let tab_stop: Read<bool> = Read::from(memo({
        let group = Rc::clone(&group);
        move || group.is_tab_stop(index)
    }));
    let read_only = group.read_only.as_read();
    let access_key = access_key_text(access_key);
    let label_attr: Read<String> = Read::Static(label.clone());
    let label_text = label;
    let indicator_disabled = disabled.clone();
    let text_disabled = disabled.clone();

    let click_group = Rc::clone(&group);
    let key_group = Rc::clone(&group);
    let change_group = Rc::clone(&group);
    let focus_group = Rc::clone(&group);

    view! {
        root = ::zenui_runtime;
        <view
            ref={node_ref}
            role="radio"
            class="flex flex-row items-center gap-2 rounded-sm px-1 py-1 focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
            aria:label={label_attr}
            selected={selected.clone()}
            disabled={disabled.clone()}
            read-only={read_only}
            tab-index={tab_stop}
            access-key={access_key}
            on:click={move |event: &mut ClickEvent| {
                event.consume();
                click_group.select(index);
                click_group.focus_member(index);
            }}
            on:keydown={move |event: &mut KeyEvent| {
                let modifiers = event.modifiers();
                if modifiers.control() || modifiers.alt() || modifiers.meta() {
                    return;
                }
                let key = event.key();
                match key {
                    Key::Space | Key::Enter => {
                        event.consume();
                        if !event.repeat() {
                            key_group.select(index);
                        }
                    }
                    Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::Home
                    | Key::End => {
                        event.consume();
                        key_group.navigate(key);
                    }
                    _ => {}
                }
            }}
            on:change={move |event: &mut ChangeEvent| {
                event.consume();
                // 单选组从不为空：辅助技术要求取消选择时保持当前值。
                if event.proposed() {
                    change_group.select(index);
                }
            }}
            on:focus={move |_: &mut FocusEvent| {
                focus_group.focused(index);
            }}
        >
            <view
                role="presentation"
                class="w-4 h-4 rounded-full border border-border p-1 disabled:opacity-50"
                disabled={indicator_disabled}
            >
                <Show when={selected}>
                    <view role="presentation" class="w-2 h-2 rounded-full bg-primary" />
                </Show>
            </view>
            <text class="disabled:text-disabled-foreground" disabled={text_disabled}>{once(label_text)}</text>
        </view>
    }
}
