//! 字段组合的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 字段根：标签、描述、控件与错误纵向排列，留足 8px 垂直间距避免焦点环侵占相邻文本。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-col gap-2")
}

/// 可见标签文本。
pub(crate) fn label_styles() -> &'static Sheet {
    crate::ui_recipe!("text-sm text-foreground font-medium disabled:opacity-50")
}

/// 描述文本。
pub(crate) fn description_styles() -> &'static Sheet {
    crate::ui_recipe!("text-sm text-muted-foreground")
}

/// 错误文本；颜色经 inline CSS token 表达。
pub(crate) fn error_styles() -> &'static Sheet {
    crate::ui_recipe!("text-sm")
}

/// 输入控件：占满字段宽度，保留边框、背景、3px 焦点环与禁用外观，避免外扩轮廓与描述重叠。
#[allow(dead_code)]
pub(crate) fn control_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "w-full px-3 py-2 rounded-sm border border-border bg-background text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50"
    )
}
