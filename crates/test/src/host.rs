//! 宿主侧测试状态与 fake。
//!
//! 测试宿主只保存呈现环境与宿主能力替身；窗口、树、焦点与编辑状态仍由
//! [`zenui::Runtime`] 唯一拥有。

/// 测试宿主。
///
/// 当前切片保存宿主能力替身；场景环境与视口状态在场景测试切片加入。
/// `TestHost` 不持有 `Runtime`，可以单独构造、替换或供真实应用复用。
#[derive(Default)]
pub struct TestHost {}

impl TestHost {
    /// 创建一个没有注入任何宿主能力的测试宿主。
    pub fn new() -> Self {
        Self::default()
    }
}
