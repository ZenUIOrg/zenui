//! 字体资产字节容器与自动断词连字符提供器契约（纯 `std`，不引入 `parley`/`icu_*`）。

use std::sync::Arc;

/// 随应用分发的一份字体字节（`Arc<[u8]>` 共享，克隆零拷贝）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontAsset {
    bytes: Arc<[u8]>,
}

impl FontAsset {
    /// 从字体文件字节切片构造资产。
    #[must_use]
    pub fn new(data: impl AsRef<[u8]>) -> Self {
        Self {
            bytes: Arc::from(data.as_ref()),
        }
    }

    /// 零拷贝接管已分配的字体字节缓冲，避免大字体文件启动时二次复制。
    #[must_use]
    pub fn from_vec(data: Vec<u8>) -> Self {
        Self {
            bytes: Arc::from(data),
        }
    }

    /// 零拷贝复用已有的 `Arc<[u8]>` 字节共享切片。
    #[must_use]
    pub const fn from_arc(bytes: Arc<[u8]>) -> Self {
        Self { bytes }
    }

    /// 字体原始字节切片。
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// 底层共享 `Arc<[u8]>`，供渲染器直接零拷贝构造成字体引擎缓冲。
    #[must_use]
    pub const fn as_arc(&self) -> &Arc<[u8]> {
        &self.bytes
    }

    /// 字体字节长度。
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// 字体字节是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl AsRef<[u8]> for FontAsset {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// 应用可插拔的自动断词连字符（`hyphens: auto`）断点提供器。
///
/// 给定单个不含空白的词切片，返回允许插入连字符的合法 UTF-8 字节偏移（严格位于 `0..word.len()`
/// 且落在字符边界上）。返回空列表表示该词不自动断词，按 CSS Text 3 规则退化为仅响应手动软连字符。
pub trait HyphenationProvider: Send + Sync {
    /// 返回 `word` 内所有合法的自动断词 UTF-8 字节偏移（升序、去重）。
    fn hyphen_points(&self, word: &str) -> Vec<usize>;
}
