//! 编译期零链接开销矢量图标描述、运行时自定义字形与版本化 [`IconRegistry`]。

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// 图标归一化设计坐标系的主边长（`max(viewbox_w, viewbox_h) == 24.0`）。
pub const ICON_DESIGN_SIZE: f32 = 24.0;

/// Q8.8 定点缩放系数（`1.0 == 256`、`24.0 == 6144`）。
pub const Q256_SCALE: f32 = 256.0;

/// 图标字形静态能力与几何边界标记（显式 `u16` 宽度，零结构体填充）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct IconFlags(pub u16);

impl IconFlags {
    /// 空标记集。
    pub const NONE: Self = Self(0);
    /// 方向性图标：在 `:dir(rtl)` 下自动水平镜像（可由 `<icon mirror={false} />` 显式关闭）。
    pub const RTL_MIRROR: Self = Self(1 << 0);
    /// 双色调（含半透明图层或显式图层不透明度差异）。
    pub const DUOTONE: Self = Self(1 << 1);
    /// 多色（含固定显式 RGB/RGBA 图层色，不仅依赖 `currentColor`）。
    pub const MULTICOLOR: Self = Self(1 << 2);
    /// 包含 `fill-rule="evenodd"` 填充图层。
    pub const EVEN_ODD: Self = Self(1 << 3);
    /// 至少包含一条填充图层。
    pub const HAS_FILL: Self = Self(1 << 4);
    /// 至少包含一条描边图层。
    pub const HAS_STROKE: Self = Self(1 << 5);
    /// 存在多次绘制操作（多图层或同一路径同时填充与描边）。
    pub const MULTI_OP: Self = Self(1 << 6);
    /// 豁免强制颜色（`forced-colors: active`）覆盖。
    pub const FORCED_COLOR_EXEMPT: Self = Self(1 << 7);
    /// 含尖角连接（`stroke-linejoin="miter"`，上限钳位至 `4.0`，瓦片外扩 `4.0 * half`）。
    pub const HAS_MITER: Self = Self(1 << 8);
    /// 含方形线帽（`stroke-linecap="square"`，无尖角连接时瓦片外扩 `1.5 * half >= sqrt(2) * half`）。
    pub const HAS_SQUARE_CAP: Self = Self(1 << 9);

    /// 返回底层位掩码。
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// 合并两个标记集（可用于 `const` 上下文）。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否包含 `other` 中的全部位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 是否没有任何标记位。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 按光栅化器与边界守卫单源一致的描边外扩倍数：
    /// `HAS_MITER` 为 `4.0`，仅 `HAS_SQUARE_CAP` 为 `1.5`，其余为 `1.0`。
    #[must_use]
    pub const fn stroke_pad_factor(self) -> f32 {
        if self.contains(Self::HAS_MITER) {
            4.0
        } else if self.contains(Self::HAS_SQUARE_CAP) {
            1.5
        } else {
            1.0
        }
    }
}

/// 56 B 零填充编译期图标描述符（所有坐标按 `max(vb_w, vb_h) == 24.0` 归一化为 Q8.8 定点）。
///
/// 在图标包与 `icon_svg!`/`icon_file!` 中必须通过 `const` 右值提升构造（而非 `pub static`），
/// 确保未引用的图标在 debug 与 release 构建中均产生 0 B 链接开销。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconGlyphData {
    /// 覆盖全部语义字段、`name` 与字节码的确定性 64 位内容哈希。
    pub content_hash: u64,
    /// Q8.8 定点图层与路径操作码序列。
    pub bytecode: &'static [u8],
    /// 可选 kebab-case 名称，用于 [`IconRegistry`] 全局主题覆盖查找。
    pub name: Option<&'static str>,
    /// 归一化 `viewBox` 宽度（Q8.8，`24.0 => 6144`）。
    pub viewbox_w_q256: u16,
    /// 归一化 `viewBox` 高度（Q8.8，`24.0 => 6144`）。
    pub viewbox_h_q256: u16,
    /// 默认描边宽度（Q8.8，Lucide `2.0 => 512`，纯填充图标为 `0`）。
    pub default_stroke_q256: u16,
    /// 静态能力与边界标记。
    pub flags: IconFlags,
    /// 精确三次贝塞尔极值几何包围盒 `[min_x, min_y, max_x, max_y]`（Q8.8）。
    pub bounds_q256: [i16; 4],
}

const _: () = assert!(std::mem::size_of::<IconGlyphData>() == 56);

impl IconGlyphData {
    /// 归一化 `viewBox` 宽度（设计坐标）。
    #[must_use]
    pub const fn viewbox_width(&self) -> f32 {
        self.viewbox_w_q256 as f32 / Q256_SCALE
    }

    /// 归一化 `viewBox` 高度（设计坐标）。
    #[must_use]
    pub const fn viewbox_height(&self) -> f32 {
        self.viewbox_h_q256 as f32 / Q256_SCALE
    }

    /// 默认描边宽度（设计坐标）。
    #[must_use]
    pub const fn default_stroke(&self) -> f32 {
        self.default_stroke_q256 as f32 / Q256_SCALE
    }

    /// 设计坐标包围盒 `[min_x, min_y, max_x, max_y]`。
    #[must_use]
    pub const fn bounds(&self) -> [f32; 4] {
        [
            self.bounds_q256[0] as f32 / Q256_SCALE,
            self.bounds_q256[1] as f32 / Q256_SCALE,
            self.bounds_q256[2] as f32 / Q256_SCALE,
            self.bounds_q256[3] as f32 / Q256_SCALE,
        ]
    }

    /// 与光栅化器单源对齐的描边外扩倍数。
    #[must_use]
    pub const fn stroke_pad_factor(&self) -> f32 {
        self.flags.stroke_pad_factor()
    }
}

/// 计算图标描述符全部语义字段的确定性 64 位 FNV-1a 内容哈希。
///
/// 哈希包含 `name`，确保带主题覆盖资格的具名图标与匿名图标不会在缓存或集合中发生别名冲突。
#[must_use]
pub const fn compute_icon_content_hash(
    bytecode: &[u8],
    name: Option<&str>,
    viewbox_w_q256: u16,
    viewbox_h_q256: u16,
    default_stroke_q256: u16,
    flags: IconFlags,
    bounds_q256: [i16; 4],
) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    #[inline]
    const fn mix_byte(h: u64, b: u8) -> u64 {
        (h ^ (b as u64)).wrapping_mul(FNV_PRIME)
    }

    #[inline]
    const fn mix_u16(h: u64, v: u16) -> u64 {
        let bytes = v.to_le_bytes();
        let h = mix_byte(h, bytes[0]);
        mix_byte(h, bytes[1])
    }

    #[inline]
    const fn mix_bytes(mut h: u64, bytes: &[u8]) -> u64 {
        let len_bytes = (bytes.len() as u64).to_le_bytes();
        let mut i = 0;
        while i < 8 {
            h = mix_byte(h, len_bytes[i]);
            i += 1;
        }
        let mut j = 0;
        while j < bytes.len() {
            h = mix_byte(h, bytes[j]);
            j += 1;
        }
        h
    }

    let mut h = FNV_OFFSET;
    h = mix_u16(h, viewbox_w_q256);
    h = mix_u16(h, viewbox_h_q256);
    h = mix_u16(h, default_stroke_q256);
    h = mix_u16(h, flags.0);
    h = mix_u16(h, bounds_q256[0] as u16);
    h = mix_u16(h, bounds_q256[1] as u16);
    h = mix_u16(h, bounds_q256[2] as u16);
    h = mix_u16(h, bounds_q256[3] as u16);
    match name {
        Some(n) => {
            h = mix_byte(h, 1);
            h = mix_bytes(h, n.as_bytes());
        }
        None => {
            h = mix_byte(h, 0);
        }
    }
    mix_bytes(h, bytecode)
}

/// 8 B `Copy` 矢量图标句柄，拥有非空指针 niche（`Option<IconGlyph> == 8 B`）。
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct IconGlyph(&'static IconGlyphData);

const _: () = assert!(std::mem::size_of::<IconGlyph>() == 8);
const _: () = assert!(std::mem::size_of::<Option<IconGlyph>>() == 8);

impl IconGlyph {
    /// 由编译期静态描述符构造句柄。
    #[must_use]
    pub const fn new(data: &'static IconGlyphData) -> Self {
        Self(data)
    }

    /// 底层 56 B 静态图标描述符。
    #[must_use]
    pub const fn data(self) -> &'static IconGlyphData {
        self.0
    }

    /// 覆盖全部语义字段的 64 位内容哈希。
    #[must_use]
    pub const fn content_hash(self) -> u64 {
        self.0.content_hash
    }

    /// 可选覆盖名（如 Lucide 的 `"chevron-right"`）。
    #[must_use]
    pub const fn name(self) -> Option<&'static str> {
        self.0.name
    }

    /// 图标能力与边界标记。
    #[must_use]
    pub const fn flags(self) -> IconFlags {
        self.0.flags
    }

    /// 原始 Q8.8 字节码切片。
    #[must_use]
    pub const fn bytecode(self) -> &'static [u8] {
        self.0.bytecode
    }

    /// 是否带方向性自动镜像标记（[`IconFlags::RTL_MIRROR`]）。
    #[must_use]
    pub const fn is_rtl_mirror(self) -> bool {
        self.0.flags.contains(IconFlags::RTL_MIRROR)
    }
}

impl PartialEq for IconGlyph {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
            || (self.0.content_hash == other.0.content_hash && *self.0 == *other.0)
    }
}

impl Eq for IconGlyph {}

impl Hash for IconGlyph {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.content_hash.hash(state);
    }
}

impl fmt::Debug for IconGlyph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.name {
            Some(name) => write!(f, "IconGlyph({name:?})"),
            None => write!(f, "IconGlyph(0x{:016x})", self.0.content_hash),
        }
    }
}

/// 运行时堆拥有的矢量图标字形，采用与 [`IconGlyphData`] 完全一致的 Q8.8 字节码布局。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedIconGlyph {
    content_hash: u64,
    bytecode: Arc<[u8]>,
    name: Option<Arc<str>>,
    viewbox_w_q256: u16,
    viewbox_h_q256: u16,
    default_stroke_q256: u16,
    flags: IconFlags,
    bounds_q256: [i16; 4],
}

impl OwnedIconGlyph {
    /// 由 Q8.8 字节码与几何元数据构造运行时图标字形。
    #[must_use]
    pub fn new(
        bytecode: impl Into<Arc<[u8]>>,
        name: Option<Arc<str>>,
        viewbox_w_q256: u16,
        viewbox_h_q256: u16,
        default_stroke_q256: u16,
        flags: IconFlags,
        bounds_q256: [i16; 4],
    ) -> Self {
        let bytecode: Arc<[u8]> = bytecode.into();
        let content_hash = compute_icon_content_hash(
            &bytecode,
            name.as_deref(),
            viewbox_w_q256,
            viewbox_h_q256,
            default_stroke_q256,
            flags,
            bounds_q256,
        );
        Self {
            content_hash,
            bytecode,
            name,
            viewbox_w_q256,
            viewbox_h_q256,
            default_stroke_q256,
            flags,
            bounds_q256,
        }
    }

    /// 64 位确定性内容哈希。
    #[must_use]
    pub const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// Q8.8 字节码切片。
    #[must_use]
    pub fn bytecode(&self) -> &[u8] {
        &self.bytecode
    }

    /// 可选名称。
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// 归一化 `viewBox` 宽度（Q8.8）。
    #[must_use]
    pub const fn viewbox_w_q256(&self) -> u16 {
        self.viewbox_w_q256
    }

    /// 归一化 `viewBox` 高度（Q8.8）。
    #[must_use]
    pub const fn viewbox_h_q256(&self) -> u16 {
        self.viewbox_h_q256
    }

    /// 默认描边宽度（Q8.8）。
    #[must_use]
    pub const fn default_stroke_q256(&self) -> u16 {
        self.default_stroke_q256
    }

    /// 能力与边界标记。
    #[must_use]
    pub const fn flags(&self) -> IconFlags {
        self.flags
    }

    /// Q8.8 精确几何包围盒。
    #[must_use]
    pub const fn bounds_q256(&self) -> [i16; 4] {
        self.bounds_q256
    }
}

/// 统一表示编译期静态图标（[`IconGlyph`]）与运行时自定义图标（[`OwnedIconGlyph`]）。
#[derive(Clone, Debug)]
pub enum ResolvedIconGlyph {
    /// 编译期 `const` 静态字形（零堆分配）。
    Static(IconGlyph),
    /// 运行时注册的自定义字形（`Arc` 共享）。
    Owned(Arc<OwnedIconGlyph>),
}

impl ResolvedIconGlyph {
    /// 64 位确定性内容哈希。
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        match self {
            Self::Static(g) => g.content_hash(),
            Self::Owned(o) => o.content_hash(),
        }
    }

    /// Q8.8 字节码切片。
    #[must_use]
    pub fn bytecode(&self) -> &[u8] {
        match self {
            Self::Static(g) => g.bytecode(),
            Self::Owned(o) => o.bytecode(),
        }
    }

    /// 可选名称。
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Static(g) => g.name(),
            Self::Owned(o) => o.name(),
        }
    }

    /// 归一化 `viewBox` 宽度（Q8.8）。
    #[must_use]
    pub fn viewbox_w_q256(&self) -> u16 {
        match self {
            Self::Static(g) => g.data().viewbox_w_q256,
            Self::Owned(o) => o.viewbox_w_q256(),
        }
    }

    /// 归一化 `viewBox` 高度（Q8.8）。
    #[must_use]
    pub fn viewbox_h_q256(&self) -> u16 {
        match self {
            Self::Static(g) => g.data().viewbox_h_q256,
            Self::Owned(o) => o.viewbox_h_q256(),
        }
    }

    /// 归一化 `viewBox` 宽度（设计坐标）。
    #[must_use]
    pub fn viewbox_width(&self) -> f32 {
        self.viewbox_w_q256() as f32 / Q256_SCALE
    }

    /// 归一化 `viewBox` 高度（设计坐标）。
    #[must_use]
    pub fn viewbox_height(&self) -> f32 {
        self.viewbox_h_q256() as f32 / Q256_SCALE
    }

    /// 默认描边宽度（Q8.8）。
    #[must_use]
    pub fn default_stroke_q256(&self) -> u16 {
        match self {
            Self::Static(g) => g.data().default_stroke_q256,
            Self::Owned(o) => o.default_stroke_q256(),
        }
    }

    /// 默认描边宽度（设计坐标）。
    #[must_use]
    pub fn default_stroke(&self) -> f32 {
        self.default_stroke_q256() as f32 / Q256_SCALE
    }

    /// 图标标记。
    #[must_use]
    pub fn flags(&self) -> IconFlags {
        match self {
            Self::Static(g) => g.flags(),
            Self::Owned(o) => o.flags(),
        }
    }

    /// Q8.8 几何包围盒 `[min_x, min_y, max_x, max_y]`。
    #[must_use]
    pub fn bounds_q256(&self) -> [i16; 4] {
        match self {
            Self::Static(g) => g.data().bounds_q256,
            Self::Owned(o) => o.bounds_q256(),
        }
    }

    /// 设计坐标包围盒 `[min_x, min_y, max_x, max_y]`。
    #[must_use]
    pub fn bounds(&self) -> [f32; 4] {
        let b = self.bounds_q256();
        [
            b[0] as f32 / Q256_SCALE,
            b[1] as f32 / Q256_SCALE,
            b[2] as f32 / Q256_SCALE,
            b[3] as f32 / Q256_SCALE,
        ]
    }

    /// 描边外扩倍数。
    #[must_use]
    pub fn stroke_pad_factor(&self) -> f32 {
        self.flags().stroke_pad_factor()
    }

    /// 字节码是否为空（空字形合法但不绘制）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytecode().is_empty()
    }
}

impl PartialEq for ResolvedIconGlyph {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Static(a), Self::Static(b)) => a == b,
            (Self::Owned(a), Self::Owned(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => {
                self.content_hash() == other.content_hash()
                    && self.viewbox_w_q256() == other.viewbox_w_q256()
                    && self.viewbox_h_q256() == other.viewbox_h_q256()
                    && self.default_stroke_q256() == other.default_stroke_q256()
                    && self.flags() == other.flags()
                    && self.bounds_q256() == other.bounds_q256()
                    && self.name() == other.name()
                    && self.bytecode() == other.bytecode()
            }
        }
    }
}

impl Eq for ResolvedIconGlyph {}

impl Hash for ResolvedIconGlyph {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.content_hash().hash(state);
    }
}

impl From<IconGlyph> for ResolvedIconGlyph {
    fn from(glyph: IconGlyph) -> Self {
        Self::Static(glyph)
    }
}

impl From<OwnedIconGlyph> for ResolvedIconGlyph {
    fn from(glyph: OwnedIconGlyph) -> Self {
        Self::Owned(Arc::new(glyph))
    }
}

impl From<Arc<OwnedIconGlyph>> for ResolvedIconGlyph {
    fn from(glyph: Arc<OwnedIconGlyph>) -> Self {
        Self::Owned(glyph)
    }
}

static NEXT_ICON_REGISTRY_VERSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
struct IconRegistryInner {
    version: u64,
    entries: Vec<(String, ResolvedIconGlyph)>,
}

/// 版本化图标覆盖与自定义图标登记表（`Arc` 共享，O(1) 克隆，每次写操作单调递增 [`Self::version`]）。
///
/// 当 `<icon glyph={icons::CHECK} />` 携带具名 `IconGlyph` 时，场景先以 `glyph.name()`
/// 查询本表；命中时整体替换为已登记的自定义字形，未命中时直接使用静态 `glyph`。
/// 同样支持通过 `<icon name="app-mark" />` 解析仅在登记表中注册的自定义图标。
#[derive(Clone, Debug, Default)]
pub struct IconRegistry {
    inner: Option<Arc<IconRegistryInner>>,
}

impl PartialEq for IconRegistry {
    fn eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b) || (a.version == b.version) || (a.entries == b.entries)
            }
            (Some(a), None) => a.entries.is_empty(),
            (None, Some(b)) => b.entries.is_empty(),
        }
    }
}

impl Eq for IconRegistry {}

impl IconRegistry {
    /// 空登记表（零堆分配，`version() == 0`）。
    #[must_use]
    pub const fn new() -> Self {
        Self { inner: None }
    }

    /// 每次写入单调递增的变更代际号，供场景缓存与保留树做 O(1) 增量判定。
    #[must_use]
    pub fn version(&self) -> u64 {
        self.inner.as_ref().map_or(0, |inner| inner.version)
    }

    /// 链式登记或覆盖一个具名图标字形。
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, icon: impl Into<ResolvedIconGlyph>) -> Self {
        self.register(name, icon);
        self
    }

    /// 登记或原地替换一个具名图标字形，并推进 [`Self::version`]。
    pub fn register(&mut self, name: impl Into<String>, icon: impl Into<ResolvedIconGlyph>) {
        let name = name.into();
        let icon = icon.into();
        let version = NEXT_ICON_REGISTRY_VERSION.fetch_add(1, Ordering::Relaxed);
        let inner = self.inner.get_or_insert_with(|| {
            Arc::new(IconRegistryInner {
                version,
                entries: Vec::new(),
            })
        });
        let mutable = Arc::make_mut(inner);
        mutable.version = version;
        if let Some(entry) = mutable.entries.iter_mut().find(|entry| entry.0 == name) {
            entry.1 = icon;
        } else {
            mutable.entries.push((name, icon));
        }
    }

    /// 移除指定名称的覆盖项；命中时推进 [`Self::version`] 并返回被移除的字形。
    pub fn remove(&mut self, name: &str) -> Option<ResolvedIconGlyph> {
        let pos = self
            .inner
            .as_ref()?
            .entries
            .iter()
            .position(|entry| entry.0 == name)?;
        let version = NEXT_ICON_REGISTRY_VERSION.fetch_add(1, Ordering::Relaxed);
        let mutable = Arc::make_mut(self.inner.as_mut()?);
        mutable.version = version;
        Some(mutable.entries.remove(pos).1)
    }

    /// 按名称查找已登记的自定义图标或覆盖项。
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ResolvedIconGlyph> {
        self.inner
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.0 == name)
            .map(|entry| &entry.1)
    }

    /// 解析一个静态 [`IconGlyph`]：若带名称且本表登记了同名覆盖项，则返回覆盖字形；否则返回原字形。
    #[must_use]
    pub fn resolve_glyph(&self, glyph: IconGlyph) -> ResolvedIconGlyph {
        if let Some(name) = glyph.name()
            && let Some(overridden) = self.get(name)
        {
            return overridden.clone();
        }
        ResolvedIconGlyph::Static(glyph)
    }

    /// 按名称解析本表登记的自定义图标（不含静态内建全集，避免强引用整个图标包）。
    #[must_use]
    pub fn resolve(&self, name: &str) -> Option<ResolvedIconGlyph> {
        self.get(name).cloned()
    }

    /// 已登记的自定义图标名称（按登记顺序）。
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.inner
            .as_deref()
            .map(|inner| inner.entries.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|entry| entry.0.as_str())
    }

    /// 已登记的条目数量。
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.as_ref().map_or(0, |inner| inner.entries.len())
    }

    /// 是否没有登记任何自定义图标。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
