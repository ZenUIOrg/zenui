//! `Tabs` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 组件根：标签页与其面板纵向排列。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-col gap-2")
}

/// 标签条：横向排列，并带一条主题色分隔线。
pub(crate) fn tablist_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-row flex-wrap gap-1 border-b border-border")
}

/// 单个标签：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn tab_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "px-3 py-2 text-sm whitespace-nowrap rounded-sm bg-surface text-muted-foreground border-0 cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 data-selected:bg-muted data-selected:text-foreground disabled:opacity-50 disabled:text-disabled-foreground transition duration-150"
    )
}

/// 标签面板。
pub(crate) fn panel_styles() -> &'static Sheet {
    crate::ui_recipe!("p-3 bg-surface rounded-sm transition duration-150")
}
