//! 宿主侧测试状态与 fake。
//!
//! 测试宿主只保存呈现环境与宿主能力替身；窗口、树、焦点与编辑状态仍由
//! [`zenui::Runtime`] 唯一拥有。

use zenui_host::{ClipboardError, ClipboardProvider, SystemPreferences};

/// 测试宿主。
///
/// `TestHost` 不持有 `Runtime`，可以单独构造、替换或供真实应用复用。
#[derive(Default)]
pub struct TestHost {
    clipboard: MemoryClipboard,
    preferences: SystemPreferences,
}

impl TestHost {
    /// 创建一个内存剪贴板、默认系统偏好的测试宿主。
    pub fn new() -> Self {
        Self::default()
    }

    /// 内存剪贴板。
    pub fn clipboard(&self) -> &MemoryClipboard {
        &self.clipboard
    }

    /// 可变内存剪贴板；用于预置文本或注入下一次失败。
    pub fn clipboard_mut(&mut self) -> &mut MemoryClipboard {
        &mut self.clipboard
    }

    /// 当前测试偏好。
    pub const fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    /// 替换测试偏好；场景环境读取它，但不推进树 revision。
    pub fn set_preferences(&mut self, preferences: SystemPreferences) {
        self.preferences = preferences;
    }
}

/// 只存在内存中的剪贴板，默认没有文本。
///
/// 读写失败按真实宿主的约定返回错误；`TestWindow` 的复制/剪切/粘贴把错误
/// 原样交给调用方，不修改模型或编辑历史。
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    text: Option<String>,
    fail_read: bool,
    fail_write: bool,
}

impl MemoryClipboard {
    /// 预置剪贴板文本；`None` 表示没有文本。
    pub fn set_text(&mut self, text: Option<&str>) {
        self.text = text.map(ToOwned::to_owned);
    }

    /// 当前内存文本。
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// 让下一次读取返回错误；错误只消费一次。
    pub fn fail_next_read(&mut self) {
        self.fail_read = true;
    }

    /// 让下一次写入返回错误；错误只消费一次，旧文本保留。
    pub fn fail_next_write(&mut self) {
        self.fail_write = true;
    }
}

impl ClipboardProvider for MemoryClipboard {
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
        if std::mem::take(&mut self.fail_read) {
            return Err(ClipboardError::new("injected clipboard read failure"));
        }
        Ok(self.text.clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        if std::mem::take(&mut self.fail_write) {
            return Err(ClipboardError::new("injected clipboard write failure"));
        }
        self.text = Some(text.to_owned());
        Ok(())
    }
}
