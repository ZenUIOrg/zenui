//! ADR-0075 框架内置默认样式表：`Origin::Base` preflight 与 `Origin::Components` 控件固有基底。
//!
//! 两张表在首次级联求值时通过 [`OnceLock`] 以 [`CapabilityMatrix::CURRENT`] 编译一次并长期驻留，
//! 帧路径零字符串解析；所有规则处于 `Base` / `Components` 底部，可被任意作者 `css!`、工具类或内联声明按标准级联覆盖。

use std::sync::OnceLock;

use zenui_style::cascade::{CapabilityMatrix, CompiledSheet};

/// `Origin::Base`：UA 默认与 Tailwind preflight 子集（ADR-0075）。
///
/// - 全局 `box-sizing: border-box; margin: 0; padding: 0; border-width: 0; border-style: solid`
/// - `:root` 默认 `16px` 根字号（可由 `--font-size-root` 覆盖）、`1.5` 行高、`tab-size: 4` 与 `white-space-collapse: collapse`
/// - 块级容器默认 `display: block`；`image` 默认 `display: block; max-width: 100%`
/// - `button` 与 `text-input` 继承排版属性、默认圆角 `0`
const PREFLIGHT_BASE_CSS: &str = "\
*, ::before, ::after {\
  box-sizing: border-box;\
  margin: 0;\
  padding: 0;\
  border-width: 0;\
  border-style: solid;\
}\
:root {\
  font-size: var(--font-size-root, 16px);\
  line-height: 1.5;\
  tab-size: 4;\
  white-space-collapse: collapse;\
}\
view, form, text, overlay, button, text-input, checkbox, icon {\
  display: block;\
}\
image {\
  display: block;\
  max-width: 100%;\
}\
button, text-input {\
  font-family: inherit;\
  font-size: inherit;\
  font-weight: inherit;\
  line-height: inherit;\
  letter-spacing: inherit;\
  border-radius: 0;\
}";

/// `Origin::Components`：内建控件的固有几何基底（ADR-0075），与 `layout/mod.rs` 单源对齐，可被作者规则覆盖。
const INTRINSIC_COMPONENTS_CSS: &str = "\
button {\
  display: flex;\
  flex-direction: row;\
  align-items: center;\
  justify-content: center;\
  padding: 4px 12px;\
  border-width: 1px;\
  min-height: 24px;\
  flex-shrink: 0;\
}\
text-input {\
  min-width: 80px;\
  min-height: 24px;\
  padding: 4px 6px;\
  border-width: 1px;\
  flex-grow: 1;\
  flex-basis: auto;\
  white-space-collapse: preserve;\
}\
checkbox {\
  width: 16px;\
  height: 16px;\
  border-width: 1px;\
  flex-shrink: 0;\
}\
icon {\
  width: 16px;\
  height: 16px;\
  flex-shrink: 0;\
}\
image {\
  flex-shrink: 0;\
}";

/// 返回内置 `Origin::Base` preflight 已编译样式表。
pub(super) fn preflight_base_sheet() -> &'static CompiledSheet {
    static SHEET: OnceLock<CompiledSheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        CompiledSheet::parse_css(PREFLIGHT_BASE_CSS, CapabilityMatrix::CURRENT)
            .expect("built-in preflight base sheet must compile under CapabilityMatrix::CURRENT")
    })
}

/// 返回内置 `Origin::Components` 控件固有基底已编译样式表。
pub(super) fn intrinsic_components_sheet() -> &'static CompiledSheet {
    static SHEET: OnceLock<CompiledSheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        CompiledSheet::parse_css(INTRINSIC_COMPONENTS_CSS, CapabilityMatrix::CURRENT).expect(
            "built-in intrinsic components sheet must compile under CapabilityMatrix::CURRENT",
        )
    })
}
