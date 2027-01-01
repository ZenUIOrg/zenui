//! ZenUI 的行为层（Tier 3 内部实现 crate）。
//!
//! 行为是显式状态机：输入事件给出新状态与一组类型化命令；行为不依赖
//! renderer、host 或平台类型，时钟由外部注入，生命周期跟随挂载 owner。
//! 公共规范路径只有 facade 的 `zenui::ui::behavior`；本 crate 的直接依赖
//! 不承诺路径稳定。
//!
//! 行为只能用公共 SDK 能力实现：缺少能力时补 runtime/契约 crate，不绕过
//! facade 契约另开内部通道。
//!
//! `locale` 是组件与行为共享的 locale/格式化契约：签入的 locale 表、
//! 显式模式与数字格式、日期/时间/数字的解析与格式化，以及固定偏移下的
//! 瞬时时间换算。它没有状态，也不读取系统 locale 或时区。
//!
//! `announce` 是共享实时区域播报器：按实例维护 polite 与 assertive 一对区域、
//! 清空后延迟写入、同优先级替换而不排队，并提供可替换的投递 seam。
//!
//! `kernel` 是显式状态机内核：行为定义、实例宿主、类型化命令词表、注入
//! 时钟与 owner 作用域生命周期。组件与行为都经它组织交互，不把一次性逻辑
//! 写进事件闭包。
//!
//! `pressable` 是第一个标准行为：指针按压瞬态、Enter/Space 激活、焦点与
//! 指针捕获、禁用/inert 门与可切换语义。指针激活沿用运行时 click/tap 路由，
//! 行为不自行合成第二次激活。
//!
//! `field` 统一字段语义：label/description/error 目标、required/invalid、
//! disabled/read-only 与值状态；无效错误经实时区域契约播报。它的表单合成
//! 模型按稳定字段键处理提交校验、取消/重置与 Enter 策略，没有全局表单状态。
//!
//! `selection` 是 listbox/select/tree/table 共享的选择模型：以稳定项键
//! 保存 selected、active 与 anchor，覆盖单选/多选、范围、全选、禁用跳过与
//! controlled/uncontrolled 值。
//!
//! `roving` 是 tabs/radio group/toolbar/menu/listbox 共享的 roving focus
//! 与 typeahead 行为：组内唯一 tab stop、方向键/Home/End、循环与禁用跳过、
//! 记忆/首选 stop，以及经注入时钟结算的 typeahead 累积与重复字符循环。
//! 它组合 runtime 的确定性 roving 模型与内核命令，不拥有渲染或焦点作用域。
//!
//! `shortcuts` 是应用内分层快捷键注册表：键与修饰键解析、命名 scope、按弹层栈
//! 层序裁决、阻塞层暂停下层快捷键、文本输入焦点门、重复按键门与 Escape 让位。
//!
//! `popup` 是 popover、tooltip、select、dialog、menu 与 toast 共享的
//! overlay 栈：打开/关闭阶段、嵌套关闭顺序、dismiss 原因矩阵、焦点恢复与
//! 受控 open 提案。它只读事件、产出命令，不读取几何或实现第二套焦点作用域。
//!
//! `drag` 是滑块、范围滑块、分栏与拖拽重排共享的指针拖拽会话：捕获、
//! 阈值、提交/取消、拖拽预览、auto-scroll，以及按显式步长量化并夹到
//! `[min, max]` 的单/范围值映射与键盘调整。
//!
//! `disclosure` 是 disclosure/accordion 的展开状态机：单开/多开策略、
//! 禁用门、受控展开值与“先关后开”的命令顺序。
//!
//! `tabs` 组合 roving 导航与 selection 模型，提供 tablist 的自动/手动
//! 激活、RTL 方向、Home/End、禁用跳过与受控选择。
//!
//! `menu` 组合每层 roving 导航，提供菜单根开合、子菜单层级、RTL 左右
//! 语义、typeahead、复选/单选项、Escape 关闭顺序与焦点还原。
//!
//! `toast` 是短时通知的队列与计时行为：入队、可见上限、优先级准入与驱逐、
//! 同键去重、注入时钟驱动的自动消失、悬停/焦点暂停以及窗口生命周期关闭。
//! 关闭原因与弹层共享词表；实时区域角色由礼貌级别投射，行为不写辅助功能树。
//!
//! `toggle` 是复选框与开关共享的勾选状态机：三态值、受控待同步提案、
//! 禁用/只读门与“部分选中激活后变成开启”的语义；每次被接受的激活最多
//! 产生一次状态边沿和一条命令。
//!
//! `radio` 组合 roving 导航与单选模型：方向键移动焦点并自动选择、禁用
//! 跳过、RTL 交换、唯一 tab stop 与受控选择提案；单选选择不会被用户激活
//! 清空。
//!
//! `tooltip` 是悬停提示与 hover card 行为：悬停/焦点打开延迟、跨间隙关闭
//! 宽限、交互内容的悬停意图，以及指针离开、Escape、焦点离开与锚点失效的
//! dismiss 组合。打开/关闭阶段与原因由弹层栈拥有；行为从不夺取焦点。
//!
//! `carousel`、`drawer`、`menubar`、`navigation_menu`、`otp_input` 与
//! `toggle_group` 补齐 UI SDK 行为原语：轮播分页与暂停保时自动播放、多停靠点与
//! 甩动关闭抽屉、顶层菜单栏悬停切换与跨菜单导航、热窗口导航菜单视口切换、
//! 规范化粘贴 OTP 验证码输入，以及单/多选切换按钮组。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

#[cfg(feature = "announce")]
pub mod announce;
#[cfg(feature = "carousel")]
pub mod carousel;
#[cfg(feature = "disclosure")]
pub mod disclosure;
#[cfg(feature = "drag")]
pub mod drag;
#[cfg(feature = "drawer")]
pub mod drawer;
#[cfg(feature = "field")]
pub mod field;
#[cfg(any(
    feature = "kernel",
    feature = "kernel-clock",
    feature = "kernel-change",
    feature = "kernel-controller",
    feature = "kernel-action",
))]
pub mod kernel;
#[cfg(feature = "locale")]
pub mod locale;
#[cfg(feature = "menu")]
pub mod menu;
#[cfg(feature = "menubar")]
pub mod menubar;
#[cfg(feature = "navigation-menu")]
pub mod navigation_menu;
#[cfg(feature = "otp-input")]
pub mod otp_input;
#[cfg(feature = "popup")]
pub mod popup;
#[cfg(feature = "pressable")]
pub mod pressable;
#[cfg(feature = "radio")]
pub mod radio;
#[cfg(feature = "roving")]
pub mod roving;
#[cfg(feature = "selection")]
pub mod selection;
#[cfg(feature = "shortcuts")]
pub mod shortcuts;
#[cfg(feature = "tabs")]
pub mod tabs;
#[cfg(feature = "toast")]
pub mod toast;
#[cfg(feature = "toggle")]
pub mod toggle;
#[cfg(feature = "toggle-group")]
pub mod toggle_group;
#[cfg(feature = "tooltip")]
pub mod tooltip;

#[cfg(test)]
mod tests {
    use zenui_macro::view;
    use zenui_runtime::{MountPlan, MountResult};

    #[test]
    fn the_macro_root_resolves_inside_the_behavior_crate() {
        // 内部 crate 不依赖 facade；显式宏根让同一套 `view!` 生成 runtime
        // 契约路径，而不是 `::zenui` 别名。
        let plan: MountResult<MountPlan> = view! {
            root = ::zenui_runtime;
            <view />
        };
        assert!(plan.is_ok());
    }
}
