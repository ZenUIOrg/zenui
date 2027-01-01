// 框架内置默认样式表与内建回退 `@keyframes` 的唯一 CSS 源文本。
//
// 本文件同时被 `crates/render/build.rs`（以 `CapabilityMatrix::CURRENT` 编译并生成
// `$OUT_DIR/*.rs` `StaticSheet`（`ZCT1`）静态表，供运行期零解析水合）与单元测试（核对预编译表与现场解析等价）包含，
// 保证零离线漂移且运行期不链接 `zenui-css-parse`。

/// `Origin::Base`：UA 默认与 Tailwind preflight 子集（ADR-0075）。
pub(crate) const PREFLIGHT_BASE_CSS: &str = "\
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

/// `Origin::Components`：内建控件的最小无样式几何基底（ADR-0075），与 `layout/mod.rs` 单源对齐，
/// 不注入隐式背景、边框或内边距，全部视觉皮肤由作者/配方层 CSS 与 Tailwind 声明。
pub(crate) const INTRINSIC_COMPONENTS_CSS: &str = "\
button {\
  display: flex;\
  flex-direction: row;\
  align-items: center;\
  justify-content: center;\
  flex-shrink: 0;\
}\
text-input {\
  min-width: 80px;\
  min-height: 24px;\
  flex-grow: 1;\
  flex-basis: auto;\
  white-space-collapse: preserve;\
}\
checkbox {\
  display: flex;\
  align-items: center;\
  justify-content: center;\
  width: 16px;\
  height: 16px;\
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

/// 框架内置 10 组标准 `@keyframes` 回退定义（严格在 `CapabilityMatrix::CURRENT` 下编译）。
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
pub(crate) const BUILTIN_FALLBACK_KEYFRAMES_CSS: &str = "\
@keyframes spin { to { transform: rotate(360deg); } } \
@keyframes ping { 75%, 100% { transform: scale(2); opacity: 0; } } \
@keyframes pulse { 50% { opacity: 0.5; } } \
@keyframes bounce { \
  0%, 100% { transform: translateY(-25%); animation-timing-function: cubic-bezier(0.8, 0, 1, 1); } \
  50% { transform: none; animation-timing-function: cubic-bezier(0, 0, 0.2, 1); } \
} \
@keyframes enter { \
  from { opacity: var(--tw-enter-opacity, 1); transform: translate(var(--tw-enter-translate-x, 0px), var(--tw-enter-translate-y, 0px)) scale(var(--tw-enter-scale, 1)) rotate(var(--tw-enter-rotate, 0deg)); } \
} \
@keyframes exit { \
  to { opacity: var(--tw-exit-opacity, 1); transform: translate(var(--tw-exit-translate-x, 0px), var(--tw-exit-translate-y, 0px)) scale(var(--tw-exit-scale, 1)) rotate(var(--tw-exit-rotate, 0deg)); } \
} \
@keyframes accordion-down { from { height: 0px; } to { height: var(--accordion-panel-height, auto); } } \
@keyframes accordion-up { from { height: var(--accordion-panel-height, auto); } to { height: 0px; } } \
@keyframes caret-blink { 0%, 70%, 100% { opacity: 1; } 20%, 50% { opacity: 0; } } \
@keyframes tw-shimmer { from { background-position: 100% 0; } to { background-position: 0 0; } }";
