//! ZenUI 的行为层（Tier 3 内部实现 crate）。
//!
//! 行为是显式状态机：输入事件给出新状态与一组类型化命令；行为不依赖
//! renderer、host 或平台类型，时钟由外部注入，生命周期跟随挂载 owner。
//! 公共规范路径只有 facade 的 `zenui::ui::behavior`；本 crate 的直接依赖
//! 不承诺路径稳定。
//!
//! 行为只能用公共 SDK 能力实现：缺少能力时补 runtime/契约 crate，不绕过
//! facade 契约另开内部通道。本 crate 当前只建立层入口与依赖边；状态机与
//! 命令 API 不在当前导出面内。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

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
