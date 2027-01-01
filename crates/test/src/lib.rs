//! ZenUI 公共测试宿主（Tier 2）。
//!
//! `zenui-test` 用同一个 [`zenui::Runtime`] 驱动应用：注入输入、结算窗口与
//! 会话请求、读取已提交呈现的结构投影。它不创建原生窗口、不加载 COM，也不
//! 初始化 GPU；真实平台 E2E 属于独立的验证 crate。
//!
//! 除结构投影外，它还提供 framework-free 的部件挂载、浏览器级按键序列、
//! 输入结算与读屏播报观测，以及按 WAI-ARIA APG 的 pattern 校验（[`apg`]）。
//!
//! 正常依赖只有公共 facade、`zenui-render` 与 `zenui-host`。测试不应为了
//! 断言而打开 runtime 的私有钩子；需要私有状态时使用仓库内的
//! `zenui-test-support`，而不是本 crate。
//!
//! ```
//! use zenui_test::TestApp;
//!
//! let mut app = TestApp::new();
//! app.mount_headless(|| zenui::view! { <text>"hello"</text> })
//!     .expect("mount");
//! let mut root = app.root();
//! assert_eq!(root.tree().expect("tree").roots[0].text, "hello");
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod app;
mod error;
mod host;
mod scene_summary;
mod tree;
mod window;

pub mod apg;

pub use app::{Announcement, SettleReport, Settled, TestApp};
pub use error::{LookupError, TestError};
pub use host::{MemoryClipboard, TestHost};
pub use scene_summary::{SceneSummary, TestRect, TestSceneBand, TestSceneNode, TestSize};
pub use tree::{TestBand, TestEdit, TestNode, TestTree};
pub use window::TestWindow;
pub use zenui::view::{PartContext, PartRenderer};
#[cfg(feature = "standard")]
pub use zenui_render::BuiltinIcon;
pub use zenui_render::{
    AccessibilitySnapshot, AccessibleNode, ControlType, Direction, HoverOscillationDiagnostic,
    IconCommand, IconPath, IconPoint, IconRegistry, IconShape, ImageAlphaMode, ImageAsset,
    ImageInfo, ImageRegistry, LiveRegion, ScrollOffset,
};
