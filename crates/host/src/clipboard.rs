//! 剪贴板读写能力。

use std::fmt;

/// 剪贴板读写失败。
///
/// 宿主把读写失败当作静默无操作；类型保留失败原因供嵌入方诊断，不进入
/// 用户可见错误路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardError {
    message: String,
}

impl ClipboardError {
    /// 用诊断消息构造错误。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// 失败的诊断消息。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ClipboardError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ClipboardError {}

/// 单行输入接受的剪贴板文本：去掉 NUL、换行与其它控制字符，保留 Unicode。
///
/// 空结果表示粘贴不修改模型。原生宿主与测试宿主共用这条策略，避免各自
/// 过滤后产生不同的编辑语义。
pub fn single_line_text(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .collect()
}

/// 多行输入接受的剪贴板文本：保留换行与制表符，丢弃其它控制字符。
///
/// 换行交给编辑器归约器归一：CRLF 与孤立 CR 都变成 LF。单行输入继续使用
/// [`single_line_text`]，两处过滤规则不同，不能互相替代。
pub fn multiline_text(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control() || matches!(character, '\r' | '\n' | '\t'))
        .collect()
}

/// 宿主剪贴板读写 seam。
///
/// 可见宿主默认安装原生实现；隐藏宿主没有 provider，因此复制、剪切与粘贴
/// 不产生任何系统剪贴板 I/O。测试与嵌入方可以注入自己的实现。方法在 UI
/// 线程调用，panic 由宿主 contain 为无操作。
pub trait ClipboardProvider {
    /// 读取 Unicode 文本；剪贴板没有文本时返回 `Ok(None)`。
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError>;

    /// 用 `text` 替换剪贴板 Unicode 文本；失败返回错误。
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError>;
}
