//! `SegmentedControl` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 分段组根：横向排列，窄宽度下换行。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-row flex-wrap gap-1 p-1 bg-muted rounded-md")
}

/// 单个分段：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn segment_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "flex flex-row items-center gap-1 px-3 py-1 text-sm whitespace-nowrap rounded-sm bg-surface text-muted-foreground border-0 cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 data-selected:bg-primary data-selected:text-primary-foreground disabled:opacity-50 disabled:text-disabled-foreground transition duration-150"
    )
}
