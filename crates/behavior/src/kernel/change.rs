//! change 的原因与来源词表，以及把两者合成一次变化详情的纯函数。
//!
//! 行为只知道**为什么**变化（[`ChangeReason`]）；**怎么引起的**（[`ChangeSource`]）
//! 由 [`resolve_source`] 从三样事实推出：原因本身、解释这次变化的输入事件来源、
//! 以及引起它的那次变化的来源。适配器不猜测来源，只提供它确实握着的事实。
//!
//! 词表对齐 `vercel-labs/ui` 的 `foundation/kernel/details.ts`；每个变体的文档
//! 写出对应的 UI SDK reason 名称，没有对应项的写明是 ZenUI 独有。

use std::cell::Cell;
use std::rc::Rc;

use zenui_view::{EventSource, FocusOrigin, PointerType};

/// 一次变化是怎么被引起的。
///
/// 来源只用于分析与焦点选择，不参与行为判定。`Virtual` 是没有指针也没有按键
/// 在后面的激活，可能是辅助技术；`Programmatic` 是没有输入解释的变化；
/// `Agent` 只由显式的来源作用域产生。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ChangeSource {
    /// 鼠标或触控板。
    Mouse,
    /// 手指。
    Touch,
    /// 手写笔。
    Pen,
    /// 键盘。
    Keyboard,
    /// 没有指针也没有按键在后面的激活：辅助技术、菜单命令、托盘动作。
    Virtual,
    /// 没有输入解释的变化：控制器调用、计时器到期、组件卸载等。
    Programmatic,
    /// 代理（AI agent）的调用，以及它引起的变化。
    ///
    /// 由显式来源（例如 [`ChangeOptions::with_source`](crate::kernel::ChangeOptions::with_source)
    /// 或 [`ActionDetails::new`](crate::kernel::ActionDetails::new)）
    /// 传入，并在 [`resolve_source`] 中优先于具体输入事件沿整条因果链传递。
    Agent,
}

impl ChangeSource {
    /// 从路由输入事实读出来源。
    ///
    /// 指针来源的点击由宿主声明指针种类。指针来源但没有声明种类的点击没有
    /// 指针序列也没有按键在后面，按 `Virtual` 处理；键盘与辅助技术不经过
    /// 指针，所以不需要种类。
    pub const fn of_input(source: EventSource, pointer: Option<PointerType>) -> Self {
        match source {
            EventSource::Keyboard => Self::Keyboard,
            EventSource::Pointer => match pointer {
                Some(PointerType::Mouse) => Self::Mouse,
                Some(PointerType::Touch) => Self::Touch,
                Some(PointerType::Pen) => Self::Pen,
                // 指针来源但没有声明种类：没有指针序列也没有按键在后面。
                None => Self::Virtual,
            },
            EventSource::Accessibility
            | EventSource::Menu
            | EventSource::Tray
            | EventSource::Window => Self::Virtual,
        }
    }

    /// 从焦点事件的输入来源读出变化来源。
    pub const fn of_focus_origin(origin: FocusOrigin) -> Self {
        match origin {
            FocusOrigin::Programmatic => Self::Programmatic,
            FocusOrigin::Keyboard => Self::Keyboard,
            FocusOrigin::Pointer(Some(PointerType::Mouse)) => Self::Mouse,
            FocusOrigin::Pointer(Some(PointerType::Touch)) => Self::Touch,
            FocusOrigin::Pointer(Some(PointerType::Pen)) => Self::Pen,
            FocusOrigin::Pointer(None) | FocusOrigin::Accessibility => Self::Virtual,
        }
    }

    /// 稳定的小写名称；用于日志与断言。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mouse => "mouse",
            Self::Touch => "touch",
            Self::Pen => "pen",
            Self::Keyboard => "keyboard",
            Self::Virtual => "virtual",
            Self::Programmatic => "programmatic",
            Self::Agent => "agent",
        }
    }
}

/// 一次变化的原因。
///
/// 词表是封闭的：新增变体是一次显式的 API 变更，因此匹配可以穷尽，测试矩阵
/// 不会因为新变体落到通配分支而静默失真。行为只报告自己确实能产生的子集。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ChangeReason {
    /// 打开、关闭或切换的 trigger 被按下：click、tap、Enter、Space，以及打开
    /// 菜单或子菜单的方向键。UI SDK `trigger-press`。
    TriggerPress,
    /// 指针停在 trigger 上或离开它，hover 打开或关闭。UI SDK `trigger-hover`。
    TriggerHover,
    /// 键盘焦点到达 trigger，focus 打开。UI SDK `trigger-focus`。
    TriggerFocus,
    /// 集合成员被选中：菜单项、选项卡、单选项、复选项。UI SDK `item-press`。
    ItemPress,
    /// 指针移到项上，项被高亮。UI SDK `item-hover`。
    ItemHover,
    /// Close 部件被按下。UI SDK `close-press`。
    ClosePress,
    /// 单元素控件被按下：复选框、开关、切换按钮。UI SDK `press`。
    Press,
    /// 分页或轮播的 Previous 部件被按下。UI SDK `previous-press`。
    PreviousPress,
    /// 分页或轮播的 Next 部件被按下。UI SDK `next-press`。
    NextPress,
    /// 分页的 First 部件被按下。UI SDK `first-press`。
    FirstPress,
    /// 分页的 Last 部件被按下。UI SDK `last-press`。
    LastPress,
    /// 方向键、Home 或 End 移动了选择，typeahead 选中一项，或列表/下拉控件中带修饰键的全选
    ///（表格/树/数据网格的 `Ctrl+A` 与行选中沿用 [`Self::ItemPress`]）。
    /// UI SDK `list-navigation`。
    ListNavigation,
    /// 按在层之外。UI SDK `outside-press`。
    OutsidePress,
    /// Escape，或子菜单的关闭键。UI SDK `escape-key`。
    EscapeKey,
    /// 焦点离开了层，或 Tab 把它移了出去。UI SDK `focus-out`。
    FocusOut,
    /// 键盘焦点移入组件。UI SDK `focus-in`。
    FocusIn,
    /// 窗口失去焦点。UI SDK `window-blur`。
    WindowBlur,
    /// 同一菜单的另一个子菜单，或同一菜单栏的另一个菜单接管。UI SDK
    /// `submenu-switch`。
    SubmenuSwitch,
    /// 父层关闭。UI SDK `parent-close`。
    ParentClose,
    /// 浮层所靠的元素停止渲染。UI SDK `anchor-hidden`。
    AnchorHidden,
    /// 返回：系统返回手势或返回键。UI SDK `back`。
    Back,
    /// 滑动手势。UI SDK `swipe`。
    Swipe,
    /// 控制器或 `api` 调用。UI SDK `imperative`。
    Imperative,
    /// 键盘快捷键。UI SDK `shortcut`。
    Shortcut,
    /// 时长耗尽。UI SDK `timeout`。
    Timeout,
    /// Close 部件的 action 完成。UI SDK `action`。
    Action,
    /// 组件在打开状态离开页面。UI SDK `unmount`。
    Unmount,
    /// 表单重置。UI SDK `reset`。
    Reset,
    /// 滑块滑柄、resize 手柄或列表项被拖拽。UI SDK `drag`。
    Drag,
    /// 按在滑块轨道或区域表面上。UI SDK `track-press`。
    TrackPress,
    /// 方向键、Page Up/Down、Home 或 End 步进。UI SDK `step-key`。
    StepKey,
    /// Space 或 Enter 放下被键盘移动的项。UI SDK `move-key`。
    MoveKey,
    /// 输入、粘贴或拖放改变了文本值。UI SDK `input-change`。
    InputChange,
    /// Enter 或离开输入框时提交了已输入的内容。UI SDK `input-commit`。
    InputCommit,
    /// 表单被提交。UI SDK `form-submit`。
    FormSubmit,
    /// 屏幕阅读器的调整手势。UI SDK `accessibility-adjust`。
    AccessibilityAdjust,
    /// 页面被隐藏。UI SDK `page-hide`。
    PageHide,
    /// 导航菜单内的链接被按下并触发关闭。UI SDK `link-press`。
    LinkPress,
    /// 按住打开的浮层在层外释放指针。UI SDK `trigger-release`。
    TriggerRelease,
    /// 当前选中项从动态集合中移除，组件据此切换或清空选择。UI SDK `item-removed`。
    ItemRemoved,
    /// 用户通过滚轮、触控板、滚动条或显露操作滚动内容。UI SDK `scroll`。
    Scroll,
    /// 抽屉手柄被按下以切换到下一停靠点。UI SDK `handle-press`。
    HandlePress,
    /// 抽屉手柄上的方向键、Home 或 End 切换停靠点。UI SDK `handle-key`。
    HandleKey,
    /// 内容或视口尺寸变化导致抽屉停靠点或轮播页失效并回落到最近有效位置。
    /// UI SDK `content-resize`。
    ContentResize,
    /// 清空部件被按下，或清空快捷键清除当前值/选择。UI SDK `clear-press`。
    ClearPress,
    /// 单个标签、选项芯片或附件的移除部件被按下，或 Backspace/Delete 移除条目。
    /// UI SDK `remove-press`。
    RemovePress,
    /// 分栏手柄上的 Enter 或双击折叠/恢复相邻面板。UI SDK `collapse`。
    Collapse,
    /// 分栏容器尺寸变化导致固定像素面板重新夹紧到可用边界。UI SDK `resize`。
    Resize,
    /// 数字输入的递增按钮被按下或按住。UI SDK `increment-press`。
    IncrementPress,
    /// 数字输入的递减按钮被按下或按住。UI SDK `decrement-press`。
    DecrementPress,
    /// 聚焦的数字输入收到鼠标滚轮步进。UI SDK `wheel`。
    Wheel,
    /// 在数字输入的拖拽区沿指针拖动数值。UI SDK `scrub`。
    Scrub,
    /// 文件、文本或令牌被拖放到目标区域。UI SDK `drop`。
    Drop,
    /// 从剪贴板粘贴文件、文本或令牌。UI SDK `paste`。
    Paste,
    /// 从系统文件选择器选中文件。UI SDK `picker`。
    Picker,
    /// 从输入或令牌集合中剪切选区。UI SDK `cut`。
    Cut,
    /// 经键盘、菜单或控制器执行撤销。UI SDK `undo`。
    Undo,
    /// 经键盘、菜单或控制器执行重做。UI SDK `redo`。
    Redo,
    /// 图像加载完成。UI SDK `image-load`。
    ImageLoad,
    /// 图像加载失败或缺少有效源。UI SDK `image-error`。
    ImageError,
    /// 图像源变更、清空或离开页面，加载状态重新开始。UI SDK `src-change`。
    SrcChange,
    /// 切换部件被按下（例如密码显隐开关或轮播自动播放开关）。UI SDK `toggle-press`。
    TogglePress,
    /// 锚点身份失效：关系不再发布或目标元素已卸载。ZenUI 独有。
    AnchorLost,
    /// 窗口被隐藏。ZenUI 独有。
    WindowHidden,
    /// 窗口被关闭。ZenUI 独有。
    WindowClosed,
    /// trigger 卸载。ZenUI 独有。
    TriggerUnmounted,
    /// 可见名额驱逐：更强的条目替换了最弱的可见项。ZenUI 独有。
    Overflow,
}

impl ChangeReason {
    /// 词表的全部变体；供矩阵测试与诊断枚举使用。
    ///
    /// 新增变体时 `label` 与 `variant_index` 的穷尽匹配会编译失败，强制
    /// 同时更新它们；本表必须手工同步，
    /// `the_all_table_entries_are_distinct_and_match_the_exhaustive_index`
    /// 只检查它的条目互不相同且与 `variant_index` 一一对应，不检查它是否
    /// 漏掉新变体。
    pub const ALL: [Self; 67] = [
        Self::TriggerPress,
        Self::TriggerHover,
        Self::TriggerFocus,
        Self::ItemPress,
        Self::ItemHover,
        Self::ClosePress,
        Self::Press,
        Self::PreviousPress,
        Self::NextPress,
        Self::FirstPress,
        Self::LastPress,
        Self::ListNavigation,
        Self::OutsidePress,
        Self::EscapeKey,
        Self::FocusOut,
        Self::FocusIn,
        Self::WindowBlur,
        Self::SubmenuSwitch,
        Self::ParentClose,
        Self::AnchorHidden,
        Self::Back,
        Self::Swipe,
        Self::Imperative,
        Self::Shortcut,
        Self::Timeout,
        Self::Action,
        Self::Unmount,
        Self::Reset,
        Self::Drag,
        Self::TrackPress,
        Self::StepKey,
        Self::MoveKey,
        Self::InputChange,
        Self::InputCommit,
        Self::FormSubmit,
        Self::AccessibilityAdjust,
        Self::PageHide,
        Self::LinkPress,
        Self::TriggerRelease,
        Self::ItemRemoved,
        Self::Scroll,
        Self::HandlePress,
        Self::HandleKey,
        Self::ContentResize,
        Self::ClearPress,
        Self::RemovePress,
        Self::Collapse,
        Self::Resize,
        Self::IncrementPress,
        Self::DecrementPress,
        Self::Wheel,
        Self::Scrub,
        Self::Drop,
        Self::Paste,
        Self::Picker,
        Self::Cut,
        Self::Undo,
        Self::Redo,
        Self::ImageLoad,
        Self::ImageError,
        Self::SrcChange,
        Self::TogglePress,
        Self::AnchorLost,
        Self::WindowHidden,
        Self::WindowClosed,
        Self::TriggerUnmounted,
        Self::Overflow,
    ];

    /// UI SDK 的 reason 名称；ZenUI 独有的变体给出自己的 kebab 名称。
    pub const fn label(self) -> &'static str {
        match self {
            Self::TriggerPress => "trigger-press",
            Self::TriggerHover => "trigger-hover",
            Self::TriggerFocus => "trigger-focus",
            Self::ItemPress => "item-press",
            Self::ItemHover => "item-hover",
            Self::ClosePress => "close-press",
            Self::Press => "press",
            Self::PreviousPress => "previous-press",
            Self::NextPress => "next-press",
            Self::FirstPress => "first-press",
            Self::LastPress => "last-press",
            Self::ListNavigation => "list-navigation",
            Self::OutsidePress => "outside-press",
            Self::EscapeKey => "escape-key",
            Self::FocusOut => "focus-out",
            Self::FocusIn => "focus-in",
            Self::WindowBlur => "window-blur",
            Self::SubmenuSwitch => "submenu-switch",
            Self::ParentClose => "parent-close",
            Self::AnchorHidden => "anchor-hidden",
            Self::Back => "back",
            Self::Swipe => "swipe",
            Self::Imperative => "imperative",
            Self::Shortcut => "shortcut",
            Self::Timeout => "timeout",
            Self::Action => "action",
            Self::Unmount => "unmount",
            Self::Reset => "reset",
            Self::Drag => "drag",
            Self::TrackPress => "track-press",
            Self::StepKey => "step-key",
            Self::MoveKey => "move-key",
            Self::InputChange => "input-change",
            Self::InputCommit => "input-commit",
            Self::FormSubmit => "form-submit",
            Self::AccessibilityAdjust => "accessibility-adjust",
            Self::PageHide => "page-hide",
            Self::LinkPress => "link-press",
            Self::TriggerRelease => "trigger-release",
            Self::ItemRemoved => "item-removed",
            Self::Scroll => "scroll",
            Self::HandlePress => "handle-press",
            Self::HandleKey => "handle-key",
            Self::ContentResize => "content-resize",
            Self::ClearPress => "clear-press",
            Self::RemovePress => "remove-press",
            Self::Collapse => "collapse",
            Self::Resize => "resize",
            Self::IncrementPress => "increment-press",
            Self::DecrementPress => "decrement-press",
            Self::Wheel => "wheel",
            Self::Scrub => "scrub",
            Self::Drop => "drop",
            Self::Paste => "paste",
            Self::Picker => "picker",
            Self::Cut => "cut",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::ImageLoad => "image-load",
            Self::ImageError => "image-error",
            Self::SrcChange => "src-change",
            Self::TogglePress => "toggle-press",
            Self::AnchorLost => "anchor-lost",
            Self::WindowHidden => "window-hidden",
            Self::WindowClosed => "window-closed",
            Self::TriggerUnmounted => "trigger-unmounted",
            Self::Overflow => "overflow",
        }
    }

    /// 原因本身是否已经说明没有输入在后面。
    ///
    /// 这类原因不读事件来源：即使有人传了输入来源，结果也是 `Programmatic`。
    /// 用户动作（Escape、外点、拖拽、按键）都不在其中，它们仍要读事件。
    pub const fn is_programmatic(self) -> bool {
        matches!(
            self,
            Self::Imperative
                | Self::Unmount
                | Self::Reset
                | Self::Timeout
                | Self::PageHide
                | Self::ItemRemoved
                | Self::Resize
                | Self::ImageLoad
                | Self::ImageError
                | Self::Overflow
                | Self::AnchorLost
                | Self::TriggerUnmounted
                | Self::WindowHidden
                | Self::WindowClosed
        )
    }

    /// 原因是否表示用户关掉了这一层，而不是在其中选了什么。
    pub const fn is_dismissal(self) -> bool {
        matches!(
            self,
            Self::EscapeKey
                | Self::OutsidePress
                | Self::FocusOut
                | Self::WindowBlur
                | Self::Back
                | Self::Swipe
        )
    }

    /// 原因是否是用户有意做出的关闭尝试。
    ///
    /// 焦点离开与窗口失焦不是有意的尝试：`dismissible` 拒绝它们时不通知。
    pub const fn is_dismiss_attempt(self) -> bool {
        matches!(
            self,
            Self::EscapeKey | Self::OutsidePress | Self::Back | Self::Swipe
        )
    }
}

/// 原因是否表示用户关掉了这一层。
///
/// 与 [`ChangeReason::is_dismissal`] 相同，作为自由函数供只导入词表的
/// 调用方使用。
pub const fn is_dismissal(reason: ChangeReason) -> bool {
    reason.is_dismissal()
}

/// 原因是否是用户有意做出的关闭尝试。
///
/// 与 [`ChangeReason::is_dismiss_attempt`] 相同。
pub const fn is_dismiss_attempt(reason: ChangeReason) -> bool {
    reason.is_dismiss_attempt()
}

/// 推出一次变化的来源。
///
/// 规则按 UI SDK 的 `resolveSource`：代理引起的变化一律报告代理；原因本身
/// 已经说明没有输入时报告 `Programmatic`；否则读解释这次变化的事件来源，
/// 事件来源是 `Programmatic` 且存在引起它的变化时沿用那次变化的来源；都没有
/// 时报告 `Programmatic`。
pub const fn resolve_source(
    reason: ChangeReason,
    event: Option<ChangeSource>,
    cause: Option<ChangeSource>,
) -> ChangeSource {
    if let Some(ChangeSource::Agent) = cause {
        return ChangeSource::Agent;
    }
    if reason.is_programmatic() {
        return ChangeSource::Programmatic;
    }
    if let Some(source) = event {
        return match (source, cause) {
            (ChangeSource::Programmatic, Some(cause)) => cause,
            _ => source,
        };
    }
    match cause {
        Some(cause) => cause,
        None => ChangeSource::Programmatic,
    }
}

/// 一次变化的详情：原因、来源与取消。
///
/// `cancel()` 让这次变化不生效：非受控组件不提交新值；受控组件撤回提案，
/// 下一次相同请求可以再次提出。取消状态由所有克隆共享，适配器在回调返回后
/// 读取 [`is_canceled`](Self::is_canceled)。
#[derive(Clone, Debug)]
pub struct ChangeDetails {
    reason: ChangeReason,
    source: ChangeSource,
    canceled: Rc<Cell<bool>>,
}

impl ChangeDetails {
    /// 以原因与已解析的来源构造详情。
    pub fn new(reason: ChangeReason, source: ChangeSource) -> Self {
        Self {
            reason,
            source,
            canceled: Rc::new(Cell::new(false)),
        }
    }

    /// 变化的原因。
    pub const fn reason(&self) -> ChangeReason {
        self.reason
    }

    /// 变化的来源。
    pub const fn source(&self) -> ChangeSource {
        self.source
    }

    /// 取消这次变化。
    pub fn cancel(&self) {
        self.canceled.set(true);
    }

    /// 是否已被取消。
    pub fn is_canceled(&self) -> bool {
        self.canceled.get()
    }
}

impl PartialEq for ChangeDetails {
    fn eq(&self, other: &Self) -> bool {
        self.reason == other.reason
            && self.source == other.source
            && self.is_canceled() == other.is_canceled()
    }
}

/// 一次提交的详情：原因与来源。提交不能取消。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CommitDetails {
    reason: ChangeReason,
    source: ChangeSource,
}

impl CommitDetails {
    /// 以原因与已解析的来源构造提交详情。
    pub const fn new(reason: ChangeReason, source: ChangeSource) -> Self {
        Self { reason, source }
    }

    /// 提交的原因。
    pub const fn reason(self) -> ChangeReason {
        self.reason
    }

    /// 提交的来源。
    pub const fn source(self) -> ChangeSource {
        self.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCES: [ChangeSource; 7] = [
        ChangeSource::Mouse,
        ChangeSource::Touch,
        ChangeSource::Pen,
        ChangeSource::Keyboard,
        ChangeSource::Virtual,
        ChangeSource::Programmatic,
        ChangeSource::Agent,
    ];

    // 穷尽匹配：新增变体时这里编译失败，强制更新本函数与 `label`。
    // `ChangeReason::ALL` 仍需手工同步；本测试只验证它与本函数一一对应。
    fn variant_index(reason: ChangeReason) -> usize {
        match reason {
            ChangeReason::TriggerPress => 0,
            ChangeReason::TriggerHover => 1,
            ChangeReason::TriggerFocus => 2,
            ChangeReason::ItemPress => 3,
            ChangeReason::ItemHover => 4,
            ChangeReason::ClosePress => 5,
            ChangeReason::Press => 6,
            ChangeReason::PreviousPress => 7,
            ChangeReason::NextPress => 8,
            ChangeReason::FirstPress => 9,
            ChangeReason::LastPress => 10,
            ChangeReason::ListNavigation => 11,
            ChangeReason::OutsidePress => 12,
            ChangeReason::EscapeKey => 13,
            ChangeReason::FocusOut => 14,
            ChangeReason::FocusIn => 15,
            ChangeReason::WindowBlur => 16,
            ChangeReason::SubmenuSwitch => 17,
            ChangeReason::ParentClose => 18,
            ChangeReason::AnchorHidden => 19,
            ChangeReason::Back => 20,
            ChangeReason::Swipe => 21,
            ChangeReason::Imperative => 22,
            ChangeReason::Shortcut => 23,
            ChangeReason::Timeout => 24,
            ChangeReason::Action => 25,
            ChangeReason::Unmount => 26,
            ChangeReason::Reset => 27,
            ChangeReason::Drag => 28,
            ChangeReason::TrackPress => 29,
            ChangeReason::StepKey => 30,
            ChangeReason::MoveKey => 31,
            ChangeReason::InputChange => 32,
            ChangeReason::InputCommit => 33,
            ChangeReason::FormSubmit => 34,
            ChangeReason::AccessibilityAdjust => 35,
            ChangeReason::PageHide => 36,
            ChangeReason::LinkPress => 37,
            ChangeReason::TriggerRelease => 38,
            ChangeReason::ItemRemoved => 39,
            ChangeReason::Scroll => 40,
            ChangeReason::HandlePress => 41,
            ChangeReason::HandleKey => 42,
            ChangeReason::ContentResize => 43,
            ChangeReason::ClearPress => 44,
            ChangeReason::RemovePress => 45,
            ChangeReason::Collapse => 46,
            ChangeReason::Resize => 47,
            ChangeReason::IncrementPress => 48,
            ChangeReason::DecrementPress => 49,
            ChangeReason::Wheel => 50,
            ChangeReason::Scrub => 51,
            ChangeReason::Drop => 52,
            ChangeReason::Paste => 53,
            ChangeReason::Picker => 54,
            ChangeReason::Cut => 55,
            ChangeReason::Undo => 56,
            ChangeReason::Redo => 57,
            ChangeReason::ImageLoad => 58,
            ChangeReason::ImageError => 59,
            ChangeReason::SrcChange => 60,
            ChangeReason::TogglePress => 61,
            ChangeReason::AnchorLost => 62,
            ChangeReason::WindowHidden => 63,
            ChangeReason::WindowClosed => 64,
            ChangeReason::TriggerUnmounted => 65,
            ChangeReason::Overflow => 66,
        }
    }

    #[test]
    fn the_all_table_entries_are_distinct_and_match_the_exhaustive_index() {
        let mut seen = std::collections::BTreeSet::new();
        for reason in ChangeReason::ALL {
            assert!(
                seen.insert(variant_index(reason)),
                "{} is listed twice",
                reason.label()
            );
        }
        assert_eq!(seen.len(), 67);
        assert_eq!(ChangeReason::ALL.len(), 67);
    }

    #[test]
    fn programmatic_and_dismissal_sets_match_the_contract() {
        let expected_programmatic = [
            ChangeReason::Imperative,
            ChangeReason::Unmount,
            ChangeReason::Reset,
            ChangeReason::Timeout,
            ChangeReason::PageHide,
            ChangeReason::ItemRemoved,
            ChangeReason::Resize,
            ChangeReason::ImageLoad,
            ChangeReason::ImageError,
            ChangeReason::Overflow,
            ChangeReason::AnchorLost,
            ChangeReason::TriggerUnmounted,
            ChangeReason::WindowHidden,
            ChangeReason::WindowClosed,
        ];
        let expected_dismissals = [
            ChangeReason::EscapeKey,
            ChangeReason::OutsidePress,
            ChangeReason::FocusOut,
            ChangeReason::WindowBlur,
            ChangeReason::Back,
            ChangeReason::Swipe,
        ];
        let expected_attempts = [
            ChangeReason::EscapeKey,
            ChangeReason::OutsidePress,
            ChangeReason::Back,
            ChangeReason::Swipe,
        ];
        for reason in ChangeReason::ALL {
            assert_eq!(
                reason.is_programmatic(),
                expected_programmatic.contains(&reason),
                "is_programmatic mismatch for {}",
                reason.label()
            );
            assert_eq!(
                reason.is_dismissal(),
                expected_dismissals.contains(&reason),
                "is_dismissal mismatch for {}",
                reason.label()
            );
            assert_eq!(
                reason.is_dismiss_attempt(),
                expected_attempts.contains(&reason),
                "is_dismiss_attempt mismatch for {}",
                reason.label()
            );
        }
    }

    #[test]
    fn newly_added_desktop_reasons_match_expected_ui_sdk_labels() {
        let expected = [
            (ChangeReason::LinkPress, "link-press"),
            (ChangeReason::TriggerRelease, "trigger-release"),
            (ChangeReason::ItemRemoved, "item-removed"),
            (ChangeReason::Scroll, "scroll"),
            (ChangeReason::HandlePress, "handle-press"),
            (ChangeReason::HandleKey, "handle-key"),
            (ChangeReason::ContentResize, "content-resize"),
            (ChangeReason::ClearPress, "clear-press"),
            (ChangeReason::RemovePress, "remove-press"),
            (ChangeReason::Collapse, "collapse"),
            (ChangeReason::Resize, "resize"),
            (ChangeReason::IncrementPress, "increment-press"),
            (ChangeReason::DecrementPress, "decrement-press"),
            (ChangeReason::Wheel, "wheel"),
            (ChangeReason::Scrub, "scrub"),
            (ChangeReason::Drop, "drop"),
            (ChangeReason::Paste, "paste"),
            (ChangeReason::Picker, "picker"),
            (ChangeReason::Cut, "cut"),
            (ChangeReason::Undo, "undo"),
            (ChangeReason::Redo, "redo"),
            (ChangeReason::ImageLoad, "image-load"),
            (ChangeReason::ImageError, "image-error"),
            (ChangeReason::SrcChange, "src-change"),
            (ChangeReason::TogglePress, "toggle-press"),
        ];
        assert_eq!(expected.len(), 25);
        for (reason, label) in expected {
            assert_eq!(reason.label(), label);
        }
    }

    #[test]
    fn every_reason_has_a_distinct_label() {
        let mut labels: Vec<&str> = ChangeReason::ALL
            .iter()
            .map(|reason| reason.label())
            .collect();
        labels.sort_unstable();
        let count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), count, "reason labels must be unique");
    }

    #[test]
    fn every_source_has_a_distinct_label() {
        let mut labels: Vec<&str> = SOURCES.iter().map(|source| source.label()).collect();
        labels.sort_unstable();
        let count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), count, "source labels must be unique");
    }

    #[test]
    fn an_agent_cause_wins_over_every_other_fact() {
        for reason in ChangeReason::ALL {
            for event in [
                None,
                Some(ChangeSource::Mouse),
                Some(ChangeSource::Keyboard),
            ] {
                assert_eq!(
                    resolve_source(reason, event, Some(ChangeSource::Agent)),
                    ChangeSource::Agent,
                    "{} must report the agent",
                    reason.label()
                );
            }
        }
    }

    #[test]
    fn a_programmatic_reason_never_reads_the_event() {
        for reason in ChangeReason::ALL
            .iter()
            .copied()
            .filter(|r| r.is_programmatic())
        {
            for event in [
                None,
                Some(ChangeSource::Mouse),
                Some(ChangeSource::Keyboard),
            ] {
                for cause in [None, Some(ChangeSource::Mouse), Some(ChangeSource::Virtual)] {
                    assert_eq!(
                        resolve_source(reason, event, cause),
                        ChangeSource::Programmatic,
                        "{} must report programmatic",
                        reason.label()
                    );
                }
            }
        }
    }

    #[test]
    fn a_user_reason_reads_the_event_when_there_is_one() {
        for reason in ChangeReason::ALL
            .iter()
            .copied()
            .filter(|r| !r.is_programmatic())
        {
            for source in SOURCES {
                assert_eq!(
                    resolve_source(reason, Some(source), None),
                    source,
                    "{} with {}",
                    reason.label(),
                    source.label()
                );
            }
        }
    }

    #[test]
    fn a_programmatic_event_source_falls_back_to_the_cause() {
        for reason in ChangeReason::ALL
            .iter()
            .copied()
            .filter(|r| !r.is_programmatic())
        {
            assert_eq!(
                resolve_source(
                    reason,
                    Some(ChangeSource::Programmatic),
                    Some(ChangeSource::Touch)
                ),
                ChangeSource::Touch
            );
            assert_eq!(
                resolve_source(reason, Some(ChangeSource::Programmatic), None),
                ChangeSource::Programmatic
            );
        }
    }

    #[test]
    fn without_an_event_the_cause_decides_and_otherwise_it_is_programmatic() {
        for reason in ChangeReason::ALL
            .iter()
            .copied()
            .filter(|r| !r.is_programmatic())
        {
            assert_eq!(
                resolve_source(reason, None, Some(ChangeSource::Pen)),
                ChangeSource::Pen
            );
            assert_eq!(
                resolve_source(reason, None, None),
                ChangeSource::Programmatic
            );
        }
    }

    #[test]
    fn dismissals_are_a_strict_subset_of_attempts_plus_focus_and_window() {
        for reason in ChangeReason::ALL {
            if reason.is_dismiss_attempt() {
                assert!(reason.is_dismissal(), "{}", reason.label());
            }
        }
        assert!(ChangeReason::FocusOut.is_dismissal());
        assert!(ChangeReason::WindowBlur.is_dismissal());
        assert!(!ChangeReason::FocusOut.is_dismiss_attempt());
        assert!(!ChangeReason::WindowBlur.is_dismiss_attempt());
        assert!(!ChangeReason::Press.is_dismissal());
    }

    #[test]
    fn no_dismissal_is_a_programmatic_reason() {
        for reason in ChangeReason::ALL
            .iter()
            .copied()
            .filter(|r| r.is_dismissal())
        {
            assert!(!reason.is_programmatic(), "{}", reason.label());
        }
    }

    #[test]
    fn routed_input_maps_to_exactly_one_source() {
        assert_eq!(
            ChangeSource::of_input(EventSource::Keyboard, None),
            ChangeSource::Keyboard
        );
        assert_eq!(
            ChangeSource::of_input(EventSource::Pointer, Some(PointerType::Mouse)),
            ChangeSource::Mouse
        );
        assert_eq!(
            ChangeSource::of_input(EventSource::Pointer, Some(PointerType::Touch)),
            ChangeSource::Touch
        );
        assert_eq!(
            ChangeSource::of_input(EventSource::Pointer, Some(PointerType::Pen)),
            ChangeSource::Pen
        );
        assert_eq!(
            ChangeSource::of_input(EventSource::Pointer, None),
            ChangeSource::Virtual,
            "a pointer-sourced click with no declared kind has no pointer sequence behind it"
        );
        for source in [
            EventSource::Accessibility,
            EventSource::Menu,
            EventSource::Tray,
            EventSource::Window,
        ] {
            assert_eq!(
                ChangeSource::of_input(source, None),
                ChangeSource::Virtual,
                "{source:?}"
            );
        }
    }

    #[test]
    fn a_keyboard_source_ignores_a_declared_pointer_kind() {
        assert_eq!(
            ChangeSource::of_input(EventSource::Keyboard, Some(PointerType::Touch)),
            ChangeSource::Keyboard
        );
    }

    #[test]
    fn cancellation_is_shared_by_every_clone() {
        let details = ChangeDetails::new(ChangeReason::Press, ChangeSource::Mouse);
        let clone = details.clone();
        assert!(!details.is_canceled());
        clone.cancel();
        assert!(details.is_canceled());
        assert!(clone.is_canceled());
    }

    #[test]
    fn cancelling_twice_is_idempotent() {
        let details = ChangeDetails::new(ChangeReason::Press, ChangeSource::Mouse);
        details.cancel();
        details.cancel();
        assert!(details.is_canceled());
    }

    #[test]
    fn details_compare_by_reason_source_and_cancellation() {
        let a = ChangeDetails::new(ChangeReason::Press, ChangeSource::Mouse);
        let b = ChangeDetails::new(ChangeReason::Press, ChangeSource::Mouse);
        assert_eq!(a, b);
        b.cancel();
        assert_ne!(a, b);
        assert_ne!(
            a,
            ChangeDetails::new(ChangeReason::Press, ChangeSource::Touch)
        );
        assert_ne!(
            a,
            ChangeDetails::new(ChangeReason::ItemPress, ChangeSource::Mouse)
        );
    }

    #[test]
    fn commit_details_carry_reason_and_source_and_cannot_cancel() {
        let commit = CommitDetails::new(ChangeReason::Drag, ChangeSource::Pen);
        assert_eq!(commit.reason(), ChangeReason::Drag);
        assert_eq!(commit.source(), ChangeSource::Pen);
    }
}
