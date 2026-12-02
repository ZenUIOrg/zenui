//! 文本输入的编辑器配置属性。
//!
//! 这些键是数据属性，按源码拼写进入快照属性列表；runtime 的编辑器归约与
//! 场景/辅助功能从这里读取同一份已提交配置。方法放在独立模块里，避免
//! 快照数据契约文件继续膨胀。

use crate::{SnapshotAttr, SnapshotElement, SnapshotState};

impl SnapshotElement {
    /// `multiline` 是否为真；缺省属性视为单行。
    ///
    /// 多行编辑器允许换行、拥有内部滚动容器，Enter 插入换行而不是提交表单。
    pub fn multiline(&self) -> bool {
        self.attr("multiline").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// `password` 是否为真；缺省属性视为普通文本。
    ///
    /// 密码模式只影响显示与辅助功能文本，已提交的 `value` 仍是明文。
    pub fn password(&self) -> bool {
        self.attr("password").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// 多行编辑器的可见行数；缺失、非法或零按缺省处理。
    ///
    /// 行数只决定没有显式高度声明时的默认高度；显式 `height` 优先。
    pub fn rows(&self) -> Option<u16> {
        self.attr("rows")
            .and_then(SnapshotAttr::as_text)
            .and_then(|rows| rows.parse::<u16>().ok())
            .filter(|rows| *rows > 0)
    }

    /// 值空时显示的占位文本；空字符串视同没有占位。
    pub fn placeholder(&self) -> Option<&str> {
        self.attr("placeholder")
            .and_then(SnapshotAttr::as_text)
            .filter(|text| !text.is_empty())
    }

    /// 单次编辑允许的最大字符数；缺失或非法时没有上限。
    ///
    /// `0` 是有效上限：本地插入、删除后替换与组合提交都不能让值变长。
    pub fn max_length(&self) -> Option<usize> {
        self.attr("max-length")
            .and_then(SnapshotAttr::as_text)
            .and_then(|length| length.parse::<usize>().ok())
    }

    /// `read-only` 语义状态；缺省为可编辑。
    pub fn read_only(&self) -> bool {
        self.semantics().state(SnapshotState::ReadOnly) == Some(true)
    }
}
