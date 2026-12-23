//! `Accordion` 与 `Collapsible` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 组件根：标题与面板纵向排列。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-col gap-1")
}

/// 展开标题：按按钮语义呈现，展开态来自 `open:` 状态变体。
pub(crate) fn header_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "flex flex-row items-center gap-2 w-full px-3 py-2 text-sm bg-surface text-foreground rounded-sm border-0 cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 data-open:bg-muted disabled:opacity-50 disabled:text-disabled-foreground transition duration-150"
    )
}

/// 展开指示图标：装饰叶，不进入辅助功能树。
pub(crate) fn icon_styles() -> &'static Sheet {
    crate::ui_recipe!("w-4 h-4 text-muted-foreground")
}

/// 展开面板。
pub(crate) fn panel_styles() -> &'static Sheet {
    crate::ui_recipe!("p-3 bg-surface rounded-sm transition duration-150")
}
