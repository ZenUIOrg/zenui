//! 编译期样式表二进制载荷（`ZCS1` / `ZCI1`）共享编码常量、定界读写原语与标签映射表。
//!
//! 编码端（`blob_encode`）与解码端（`blob_decode`）共用本模块的魔数、ABI 指纹与
//! 枚举标签表，杜绝两端编号漂移；全部读写操作均无 `unsafe` 且执行严格边界与深度校验。

#[cfg(feature = "runtime-css")]
use std::sync::Arc;

use zenui_css_value_parse::at_rule::{MediaType, RangeOp};
use zenui_css_value_parse::selector::{
    AttrCaseSensitivity, AttrNamespace, Combinator, TextDirection,
};
use zenui_css_value_parse::value::{
    CalcConst, ColorSpace, CssWideKeyword, HueInterpolationMethod, ListSeparator, SystemColor, Unit,
};

use super::property::StandardProperty;
#[cfg(feature = "runtime-css")]
use super::raw_ast_verify::DecodeByteBudget;
#[cfg(feature = "runtime-css")]
use super::sheet::SheetParseError;
use super::value::{CascadeSystemColor, CascadeWideKeyword, CompactUnit};

/// 已编译样式表二进制载荷魔数（ZenUI Compiled Sheet）。
pub(crate) const MAGIC_SHEET: [u8; 4] = *b"ZCS1";

/// 内联声明切片二进制载荷魔数（ZenUI Compiled Inline）。
pub(crate) const MAGIC_INLINE: [u8; 4] = *b"ZCI1";

/// 载荷格式版本号（与 [`BLOB_ABI_HASH`] 绑定；结构布局变更时递增）。
///
/// v3 在 `ZCS1` / `ZCI1` 头部引入 `required_caps: u32`（[`super::caps::CapabilityFlags`]），
/// 为渲染器可选能力位闭默认握手一次性锁定线协议。
const BLOB_FORMAT_VERSION: u32 = 3;

/// `CURRENT` 严格作者路径选择器逻辑嵌套上限（与 `zenui_css_value_parse::selector::MAX_SELECTOR_DEPTH` 对齐）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_CURRENT_STRICT_SELECTOR_DEPTH: usize =
    zenui_css_value_parse::selector::MAX_SELECTOR_DEPTH;

/// `CURRENT` Tailwind 下沉路径选择器逻辑嵌套上限（为内部 `:is(...)` 包装预留 4 层余量）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_CURRENT_LOWERED_SELECTOR_DEPTH: usize =
    zenui_css_value_parse::selector::MAX_SELECTOR_DEPTH + 4;

/// `FULL_CASCADE` 去糖 CSS Nesting 选择器逻辑嵌套上限（覆盖 `MAX_DESUGARED_SELECTOR_NODES = 2048` 理论最深 682 层）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_FULL_CASCADE_SELECTOR_NESTING_DEPTH: usize = 1_024;

/// 显式迭代选择器解码工作栈帧上限（零调用栈递归）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_SELECTOR_STACK_FRAMES: usize = 4_096;

/// `PseudoElement::Chained` 链式伪元素最大串联深度（与 `zenui-css` 解析器 `MAX_SELECTOR_DEPTH - 1` 严格一致）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_PSEUDO_ELEMENT_CHAIN: usize =
    zenui_css_value_parse::selector::MAX_SELECTOR_DEPTH - 1;

/// 条件查询逻辑嵌套上限（覆盖 `@container` 嵌套 `style()` 双重 `MAX_QUERY_DEPTH`）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_CONDITION_NESTING_DEPTH: usize =
    zenui_css_value_parse::at_rule::MAX_QUERY_DEPTH * 2 + 8;

/// 单个 `CssValue` 语义容器嵌套上限（覆盖 `zenui_css_value_parse::value::MAX_VALUE_DEPTH` 及合成包装帧余量）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_VALUE_NESTING_DEPTH: usize = zenui_css_value_parse::value::MAX_VALUE_DEPTH + 4;

/// 单个连续 `calc()` 表达式允许的最大运算符总数（与 `zenui_css_value_parse::value::MAX_CALC_OPS` 对齐）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_SINGLE_CALC_OPS: usize = zenui_css_value_parse::value::MAX_CALC_OPS;

/// 单个连续 `calc()` 表达式允许的最大 AST 高度（覆盖最深括号 + 满预算链式算子）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_SINGLE_CALC_DEPTH: usize =
    zenui_css_value_parse::value::MAX_VALUE_DEPTH + zenui_css_value_parse::value::MAX_CALC_OPS;

/// `min()` / `max()` / `MathFn` 参数个数上限（与 `zenui-css` 解析器保持一致）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_MATH_FN_ARGS: usize = 64;

/// 显式迭代值/计算式解码栈帧上限（零调用栈递归，覆盖最坏交错嵌套 `var()` + `calc()`）。
#[cfg(feature = "runtime-css")]
pub(crate) const MAX_VALUE_STACK_FRAMES: usize = 4_096;

/// 单次解码允许物化的绝对堆字节上限（覆盖合法字符串表去重紧凑载荷，同时阻断 OOM 炸弹）。
#[cfg(feature = "runtime-css")]
const MAX_DECODED_BYTES_BUDGET: usize = 64 << 20;

/// 编译期 FNV-1a 32 位 ABI 指纹：纳入格式版本（[`BLOB_FORMAT_VERSION`]）与
/// `StandardProperty::ALL` 全量名称与顺序；调整二进制标签布局时必须同步递增格式版本。
pub(crate) const BLOB_ABI_HASH: u32 = compute_blob_abi_hash();

const fn fnv1a_update(mut hash: u32, bytes: &[u8]) -> u32 {
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u32;
        hash = hash.wrapping_mul(0x0100_0193);
        i += 1;
    }
    hash
}

const fn compute_blob_abi_hash() -> u32 {
    let mut hash = 0x811c_9dc5_u32;
    hash = fnv1a_update(hash, &BLOB_FORMAT_VERSION.to_le_bytes());
    let props = StandardProperty::ALL;
    hash = fnv1a_update(hash, &(props.len() as u32).to_le_bytes());
    let mut i = 0;
    while i < props.len() {
        let name = props[i].css_name().as_bytes();
        hash = fnv1a_update(hash, &(name.len() as u32).to_le_bytes());
        hash = fnv1a_update(hash, name);
        i += 1;
    }
    hash
}

/// 无符号 LEB128 变长整数编码写入器（仅用于 `blob-encode` 与单测）。
#[cfg(any(feature = "blob-encode", test))]
#[derive(Default)]
pub(crate) struct BlobWriter {
    buf: Vec<u8>,
}

#[cfg(any(feature = "blob-encode", test))]
impl BlobWriter {
    pub(crate) fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub(crate) fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub(crate) fn write_bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    pub(crate) fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn write_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    pub(crate) fn write_varint(&mut self, mut v: usize) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            self.buf.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    pub(crate) fn write_opt_varint(&mut self, opt: Option<u32>) {
        match opt {
            None => self.write_varint(0),
            Some(v) => self.write_varint(v as usize + 1),
        }
    }
}

/// 字符串表包装器：记录每个条目的引用状态，在 Phase 1 末拒绝未引用填充串以阻断预算膨胀。
#[cfg(feature = "runtime-css")]
pub(crate) struct StringTable<'a> {
    items: Vec<&'a str>,
    used: Vec<bool>,
}

#[cfg(feature = "runtime-css")]
impl<'a> StringTable<'a> {
    pub(crate) fn new(items: Vec<&'a str>) -> Self {
        let used = vec![false; items.len()];
        Self { items, used }
    }

    pub(crate) fn get(&mut self, idx: usize) -> Result<&'a str, SheetParseError> {
        let s =
            self.items.get(idx).copied().ok_or_else(|| {
                BlobReader::err("string index out of range in compiled style blob")
            })?;
        self.used[idx] = true;
        Ok(s)
    }

    pub(crate) fn ensure_all_used(&self) -> Result<(), SheetParseError> {
        if self.used.iter().any(|&u| !u) {
            return Err(BlobReader::err(
                "unreferenced string table entry in compiled style blob",
            ));
        }
        Ok(())
    }
}

/// 严格定界、零 `unsafe` 且带累计堆分配字节预算的二进制游标读取器。
#[cfg(feature = "runtime-css")]
pub(crate) struct BlobReader<'a> {
    data: &'a [u8],
    pos: usize,
    decoded_bytes: usize,
    max_decoded_bytes: usize,
}

#[cfg(feature = "runtime-css")]
impl DecodeByteBudget for BlobReader<'_> {
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), SheetParseError> {
        BlobReader::charge_bytes(self, bytes)
    }

    fn check_transient_bytes(&self, bytes: usize) -> Result<(), SheetParseError> {
        BlobReader::check_transient_bytes(self, bytes)
    }
}

#[cfg(feature = "runtime-css")]
impl<'a> BlobReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            decoded_bytes: 0,
            max_decoded_bytes: MAX_DECODED_BYTES_BUDGET,
        }
    }

    fn err(msg: &'static str) -> SheetParseError {
        SheetParseError::Parse(msg.to_owned())
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub(crate) const fn decoded_bytes(&self) -> usize {
        self.decoded_bytes
    }

    pub(crate) const fn remaining_budget_bytes(&self) -> usize {
        self.max_decoded_bytes.saturating_sub(self.decoded_bytes)
    }

    /// 在真正向堆上物化字符串、节点或集合之前记账并检查累计解码字节预算。
    pub(crate) fn charge_bytes(&mut self, bytes: usize) -> Result<(), SheetParseError> {
        let next = self
            .decoded_bytes
            .checked_add(bytes)
            .ok_or_else(|| Self::err("decoded byte budget overflow in compiled style blob"))?;
        if next > self.max_decoded_bytes {
            return Err(Self::err(
                "compiled style blob exceeds decoded memory budget",
            ));
        }
        self.decoded_bytes = next;
        Ok(())
    }

    /// 在向 Phase 1 哈希表/哈希集插入新键前按 `hashbrown` 翻倍扩容策略保守预扣桶内存。
    pub(crate) fn charge_hash_growth<T>(
        &mut self,
        len: usize,
        cap: usize,
    ) -> Result<(), SheetParseError> {
        if len >= cap {
            let add_buckets = if cap == 0 { 8 } else { cap.saturating_mul(2) };
            let bytes = add_buckets.saturating_mul(std::mem::size_of::<T>().saturating_add(2));
            self.charge_bytes(bytes)?;
        }
        Ok(())
    }

    /// 校验单次瞬时峰值分配（例如单个 `@supports` 叶子词法化后的临时记号向量）是否会越过预算，
    /// 不把释放后即回收的瞬时峰值永久累加进 `decoded_bytes`。
    pub(crate) fn check_transient_bytes(&self, bytes: usize) -> Result<(), SheetParseError> {
        let peak = self
            .decoded_bytes
            .checked_add(bytes)
            .ok_or_else(|| Self::err("decoded byte budget overflow in compiled style blob"))?;
        if peak > self.max_decoded_bytes {
            return Err(Self::err(
                "compiled style blob exceeds decoded memory budget",
            ));
        }
        Ok(())
    }

    /// 校验对 CSS 源码串执行词法化/规范重排/语法解析时的瞬时堆峰值不越过 64 MiB 绝对预算。
    pub(crate) fn check_css_tokenize_transient(
        &self,
        s: &str,
        parse_ast: bool,
        src_copies: usize,
    ) -> Result<(), SheetParseError> {
        <Self as DecodeByteBudget>::check_css_tokenize_transient(self, s, parse_ast, src_copies)
    }

    /// 校验 CSS 词法化/解析瞬时峰值（额外叠加调用方同时存活的临时缓冲字节数）。
    pub(crate) fn check_css_tokenize_transient_with_extra(
        &self,
        s: &str,
        parse_ast: bool,
        src_copies: usize,
        extra_live_bytes: usize,
    ) -> Result<(), SheetParseError> {
        <Self as DecodeByteBudget>::check_css_tokenize_transient_with_extra(
            self,
            s,
            parse_ast,
            src_copies,
            extra_live_bytes,
        )
    }

    pub(crate) fn expect_eof(&self) -> Result<(), SheetParseError> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(Self::err("trailing bytes in compiled style blob"))
        }
    }

    pub(crate) fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], SheetParseError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| Self::err("compiled style blob length overflow"))?;
        if end > self.data.len() {
            return Err(Self::err("unexpected EOF in compiled style blob"));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, SheetParseError> {
        Ok(self.read_bytes(1)?[0])
    }

    pub(crate) fn read_bool(&mut self) -> Result<bool, SheetParseError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Self::err("invalid bool tag in compiled style blob")),
        }
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, SheetParseError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, SheetParseError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn read_u64(&mut self) -> Result<u64, SheetParseError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub(crate) fn read_i32(&mut self) -> Result<i32, SheetParseError> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn read_f64(&mut self) -> Result<f64, SheetParseError> {
        let bits = self.read_u64()?;
        let val = f64::from_bits(bits);
        if !val.is_finite() {
            return Err(Self::err("non-finite f64 in compiled style blob"));
        }
        Ok(val)
    }

    pub(crate) fn read_varint(&mut self) -> Result<usize, SheetParseError> {
        let mut out: usize = 0;
        let mut shift: u32 = 0;
        loop {
            let byte = self.read_u8()?;
            let low = usize::from(byte & 0x7f);
            if shift >= usize::BITS || (low << shift) >> shift != low {
                return Err(Self::err("varint overflow in compiled style blob"));
            }
            out |= low << shift;
            if (byte & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
    }

    pub(crate) fn read_opt_varint(&mut self) -> Result<Option<usize>, SheetParseError> {
        let raw = self.read_varint()?;
        Ok(raw.checked_sub(1))
    }

    /// 读取集合长度并按目标元素类型 `T` 的精确内存占用（`size_of::<T>()`）向堆预算记账。
    pub(crate) fn read_count<T>(&mut self, max: usize) -> Result<usize, SheetParseError> {
        self.read_count_with_extra::<T>(max, 0)
    }

    /// 读取集合长度并按 `size_of::<T>() + extra_per_elem` 向堆预算记账（使用 `checked_mul` 防回绕）。
    pub(crate) fn read_count_with_extra<T>(
        &mut self,
        max: usize,
        extra_per_elem: usize,
    ) -> Result<usize, SheetParseError> {
        let n = self.read_varint()?;
        if n > max || n > self.remaining() {
            return Err(Self::err(
                "collection count exceeds compiled style blob bounds",
            ));
        }
        let per_elem = std::mem::size_of::<T>()
            .checked_add(extra_per_elem)
            .ok_or_else(|| Self::err("decoded byte budget overflow in compiled style blob"))?
            .max(1);
        let total = n
            .checked_mul(per_elem)
            .ok_or_else(|| Self::err("decoded byte budget overflow in compiled style blob"))?;
        self.charge_bytes(total)?;
        Ok(n)
    }

    pub(crate) fn read_owned_str(
        &mut self,
        strings: &mut StringTable<'_>,
    ) -> Result<String, SheetParseError> {
        let idx = self.read_varint()?;
        let s = strings.get(idx)?;
        self.charge_bytes(s.len())?;
        Ok(s.to_owned())
    }

    pub(crate) fn read_opt_owned_str(
        &mut self,
        strings: &mut StringTable<'_>,
    ) -> Result<Option<String>, SheetParseError> {
        match self.read_opt_varint()? {
            None => Ok(None),
            Some(idx) => {
                let s = strings.get(idx)?;
                self.charge_bytes(s.len())?;
                Ok(Some(s.to_owned()))
            }
        }
    }

    pub(crate) fn read_opt_arc_str(
        &mut self,
        strings: &mut StringTable<'_>,
    ) -> Result<Option<Arc<str>>, SheetParseError> {
        match self.read_opt_varint()? {
            None => Ok(None),
            Some(idx) => {
                let s = strings.get(idx)?;
                self.charge_bytes(s.len().saturating_add(16))?;
                Ok(Some(Arc::<str>::from(s)))
            }
        }
    }

    pub(crate) fn read_opt_box_str(
        &mut self,
        strings: &mut StringTable<'_>,
    ) -> Result<Option<Box<str>>, SheetParseError> {
        match self.read_opt_varint()? {
            None => Ok(None),
            Some(idx) => {
                let s = strings.get(idx)?;
                self.charge_bytes(s.len())?;
                Ok(Some(Box::<str>::from(s)))
            }
        }
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) fn check_bounded_depth(depth: usize, max: usize) -> Result<usize, SheetParseError> {
    let next = depth + 1;
    if next > max {
        return Err(SheetParseError::Parse(
            "compiled style blob nesting depth exceeds limit".to_owned(),
        ));
    }
    Ok(next)
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn wide_kw_to_u8(kw: CascadeWideKeyword) -> u8 {
    match kw {
        CascadeWideKeyword::Initial => 0,
        CascadeWideKeyword::Inherit => 1,
        CascadeWideKeyword::Unset => 2,
        CascadeWideKeyword::Revert => 3,
        CascadeWideKeyword::RevertLayer => 4,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_wide_kw(tag: u8) -> Option<CascadeWideKeyword> {
    match tag {
        0 => Some(CascadeWideKeyword::Initial),
        1 => Some(CascadeWideKeyword::Inherit),
        2 => Some(CascadeWideKeyword::Unset),
        3 => Some(CascadeWideKeyword::Revert),
        4 => Some(CascadeWideKeyword::RevertLayer),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn css_wide_kw_to_u8(kw: CssWideKeyword) -> u8 {
    wide_kw_to_u8(CascadeWideKeyword::from_css(kw))
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_css_wide_kw(tag: u8) -> Option<CssWideKeyword> {
    match u8_to_wide_kw(tag) {
        Some(kw) => Some(kw.to_css()),
        None => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn compact_unit_to_u8(u: CompactUnit) -> u8 {
    u as u8
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_compact_unit(tag: u8) -> Option<CompactUnit> {
    match tag {
        0 => Some(CompactUnit::Px),
        1 => Some(CompactUnit::Pt),
        2 => Some(CompactUnit::Rem),
        3 => Some(CompactUnit::Em),
        4 => Some(CompactUnit::Fr),
        5 => Some(CompactUnit::Deg),
        6 => Some(CompactUnit::Rad),
        7 => Some(CompactUnit::Turn),
        8 => Some(CompactUnit::Grad),
        9 => Some(CompactUnit::Ms),
        10 => Some(CompactUnit::S),
        11 => Some(CompactUnit::Vw),
        12 => Some(CompactUnit::Vh),
        13 => Some(CompactUnit::Dvw),
        14 => Some(CompactUnit::Dvh),
        15 => Some(CompactUnit::Svw),
        16 => Some(CompactUnit::Svh),
        17 => Some(CompactUnit::Lvw),
        18 => Some(CompactUnit::Lvh),
        19 => Some(CompactUnit::Ch),
        20 => Some(CompactUnit::Ex),
        21 => Some(CompactUnit::Cap),
        22 => Some(CompactUnit::Ic),
        23 => Some(CompactUnit::Lh),
        24 => Some(CompactUnit::Rlh),
        25 => Some(CompactUnit::Cqw),
        26 => Some(CompactUnit::Cqh),
        27 => Some(CompactUnit::Cqi),
        28 => Some(CompactUnit::Cqb),
        29 => Some(CompactUnit::Cqmin),
        30 => Some(CompactUnit::Cqmax),
        _ => None,
    }
}

pub(crate) const UNIT_OTHER_TAG: u8 = 255;

#[cfg(any(feature = "blob-encode", test))]
pub(crate) fn unit_to_tag(u: &Unit) -> Option<u8> {
    match u {
        Unit::Px => Some(0),
        Unit::Pt => Some(1),
        Unit::Rem => Some(2),
        Unit::Em => Some(3),
        Unit::Fr => Some(4),
        Unit::Deg => Some(5),
        Unit::Rad => Some(6),
        Unit::Turn => Some(7),
        Unit::Grad => Some(8),
        Unit::Ms => Some(9),
        Unit::S => Some(10),
        Unit::Vw => Some(11),
        Unit::Vh => Some(12),
        Unit::Dvw => Some(13),
        Unit::Dvh => Some(14),
        Unit::Svw => Some(15),
        Unit::Svh => Some(16),
        Unit::Lvw => Some(17),
        Unit::Lvh => Some(18),
        Unit::Ch => Some(19),
        Unit::Ex => Some(20),
        Unit::Cap => Some(21),
        Unit::Ic => Some(22),
        Unit::Lh => Some(23),
        Unit::Rlh => Some(24),
        Unit::Cqw => Some(25),
        Unit::Cqh => Some(26),
        Unit::Cqi => Some(27),
        Unit::Cqb => Some(28),
        Unit::Cqmin => Some(29),
        Unit::Cqmax => Some(30),
        Unit::Other(_) => None,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) fn tag_to_fixed_unit(tag: u8) -> Option<Unit> {
    u8_to_compact_unit(tag).map(|u| match u {
        CompactUnit::Px => Unit::Px,
        CompactUnit::Pt => Unit::Pt,
        CompactUnit::Rem => Unit::Rem,
        CompactUnit::Em => Unit::Em,
        CompactUnit::Fr => Unit::Fr,
        CompactUnit::Deg => Unit::Deg,
        CompactUnit::Rad => Unit::Rad,
        CompactUnit::Turn => Unit::Turn,
        CompactUnit::Grad => Unit::Grad,
        CompactUnit::Ms => Unit::Ms,
        CompactUnit::S => Unit::S,
        CompactUnit::Vw => Unit::Vw,
        CompactUnit::Vh => Unit::Vh,
        CompactUnit::Dvw => Unit::Dvw,
        CompactUnit::Dvh => Unit::Dvh,
        CompactUnit::Svw => Unit::Svw,
        CompactUnit::Svh => Unit::Svh,
        CompactUnit::Lvw => Unit::Lvw,
        CompactUnit::Lvh => Unit::Lvh,
        CompactUnit::Ch => Unit::Ch,
        CompactUnit::Ex => Unit::Ex,
        CompactUnit::Cap => Unit::Cap,
        CompactUnit::Ic => Unit::Ic,
        CompactUnit::Lh => Unit::Lh,
        CompactUnit::Rlh => Unit::Rlh,
        CompactUnit::Cqw => Unit::Cqw,
        CompactUnit::Cqh => Unit::Cqh,
        CompactUnit::Cqi => Unit::Cqi,
        CompactUnit::Cqb => Unit::Cqb,
        CompactUnit::Cqmin => Unit::Cqmin,
        CompactUnit::Cqmax => Unit::Cqmax,
    })
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn sys_color_to_u8(c: CascadeSystemColor) -> u8 {
    match c {
        CascadeSystemColor::Canvas => 0,
        CascadeSystemColor::CanvasText => 1,
        CascadeSystemColor::LinkText => 2,
        CascadeSystemColor::VisitedText => 3,
        CascadeSystemColor::ActiveText => 4,
        CascadeSystemColor::ButtonFace => 5,
        CascadeSystemColor::ButtonText => 6,
        CascadeSystemColor::ButtonBorder => 7,
        CascadeSystemColor::Field => 8,
        CascadeSystemColor::FieldText => 9,
        CascadeSystemColor::Highlight => 10,
        CascadeSystemColor::HighlightText => 11,
        CascadeSystemColor::SelectedItem => 12,
        CascadeSystemColor::SelectedItemText => 13,
        CascadeSystemColor::Mark => 14,
        CascadeSystemColor::MarkText => 15,
        CascadeSystemColor::GrayText => 16,
        CascadeSystemColor::AccentColor => 17,
        CascadeSystemColor::AccentColorText => 18,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_sys_color(tag: u8) -> Option<CascadeSystemColor> {
    match tag {
        0 => Some(CascadeSystemColor::Canvas),
        1 => Some(CascadeSystemColor::CanvasText),
        2 => Some(CascadeSystemColor::LinkText),
        3 => Some(CascadeSystemColor::VisitedText),
        4 => Some(CascadeSystemColor::ActiveText),
        5 => Some(CascadeSystemColor::ButtonFace),
        6 => Some(CascadeSystemColor::ButtonText),
        7 => Some(CascadeSystemColor::ButtonBorder),
        8 => Some(CascadeSystemColor::Field),
        9 => Some(CascadeSystemColor::FieldText),
        10 => Some(CascadeSystemColor::Highlight),
        11 => Some(CascadeSystemColor::HighlightText),
        12 => Some(CascadeSystemColor::SelectedItem),
        13 => Some(CascadeSystemColor::SelectedItemText),
        14 => Some(CascadeSystemColor::Mark),
        15 => Some(CascadeSystemColor::MarkText),
        16 => Some(CascadeSystemColor::GrayText),
        17 => Some(CascadeSystemColor::AccentColor),
        18 => Some(CascadeSystemColor::AccentColorText),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn css_sys_color_to_u8(c: SystemColor) -> u8 {
    sys_color_to_u8(CascadeSystemColor::from_css(c))
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_css_sys_color(tag: u8) -> Option<SystemColor> {
    match u8_to_sys_color(tag) {
        Some(c) => Some(c.to_css()),
        None => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn color_space_to_u8(s: ColorSpace) -> u8 {
    match s {
        ColorSpace::Srgb => 0,
        ColorSpace::SrgbLinear => 1,
        ColorSpace::DisplayP3 => 2,
        ColorSpace::A98Rgb => 3,
        ColorSpace::ProphotoRgb => 4,
        ColorSpace::Rec2020 => 5,
        ColorSpace::Xyz => 6,
        ColorSpace::XyzD50 => 7,
        ColorSpace::XyzD65 => 8,
        ColorSpace::Oklab => 9,
        ColorSpace::Oklch => 10,
        ColorSpace::Lab => 11,
        ColorSpace::Lch => 12,
        ColorSpace::Hsl => 13,
        ColorSpace::Hwb => 14,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_color_space(tag: u8) -> Option<ColorSpace> {
    match tag {
        0 => Some(ColorSpace::Srgb),
        1 => Some(ColorSpace::SrgbLinear),
        2 => Some(ColorSpace::DisplayP3),
        3 => Some(ColorSpace::A98Rgb),
        4 => Some(ColorSpace::ProphotoRgb),
        5 => Some(ColorSpace::Rec2020),
        6 => Some(ColorSpace::Xyz),
        7 => Some(ColorSpace::XyzD50),
        8 => Some(ColorSpace::XyzD65),
        9 => Some(ColorSpace::Oklab),
        10 => Some(ColorSpace::Oklch),
        11 => Some(ColorSpace::Lab),
        12 => Some(ColorSpace::Lch),
        13 => Some(ColorSpace::Hsl),
        14 => Some(ColorSpace::Hwb),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn hue_method_to_u8(h: HueInterpolationMethod) -> u8 {
    match h {
        HueInterpolationMethod::Shorter => 0,
        HueInterpolationMethod::Longer => 1,
        HueInterpolationMethod::Increasing => 2,
        HueInterpolationMethod::Decreasing => 3,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_hue_method(tag: u8) -> Option<HueInterpolationMethod> {
    match tag {
        0 => Some(HueInterpolationMethod::Shorter),
        1 => Some(HueInterpolationMethod::Longer),
        2 => Some(HueInterpolationMethod::Increasing),
        3 => Some(HueInterpolationMethod::Decreasing),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn calc_const_to_u8(c: CalcConst) -> u8 {
    match c {
        CalcConst::Infinity => 0,
        CalcConst::NegInfinity => 1,
        CalcConst::NaN => 2,
        CalcConst::Pi => 3,
        CalcConst::E => 4,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_calc_const(tag: u8) -> Option<CalcConst> {
    match tag {
        0 => Some(CalcConst::Infinity),
        1 => Some(CalcConst::NegInfinity),
        2 => Some(CalcConst::NaN),
        3 => Some(CalcConst::Pi),
        4 => Some(CalcConst::E),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn list_sep_to_u8(s: ListSeparator) -> u8 {
    match s {
        ListSeparator::Space => 0,
        ListSeparator::Comma => 1,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_list_sep(tag: u8) -> Option<ListSeparator> {
    match tag {
        0 => Some(ListSeparator::Space),
        1 => Some(ListSeparator::Comma),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn combinator_to_u8(c: Combinator) -> u8 {
    match c {
        Combinator::Descendant => 0,
        Combinator::Child => 1,
        Combinator::NextSibling => 2,
        Combinator::SubsequentSibling => 3,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_combinator(tag: u8) -> Option<Combinator> {
    match tag {
        0 => Some(Combinator::Descendant),
        1 => Some(Combinator::Child),
        2 => Some(Combinator::NextSibling),
        3 => Some(Combinator::SubsequentSibling),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn attr_ns_to_u8(ns: AttrNamespace) -> u8 {
    match ns {
        AttrNamespace::Default => 0,
        AttrNamespace::Any => 1,
        AttrNamespace::None => 2,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_attr_ns(tag: u8) -> Option<AttrNamespace> {
    match tag {
        0 => Some(AttrNamespace::Default),
        1 => Some(AttrNamespace::Any),
        2 => Some(AttrNamespace::None),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn attr_case_to_u8(cs: AttrCaseSensitivity) -> u8 {
    match cs {
        AttrCaseSensitivity::Default => 0,
        AttrCaseSensitivity::Insensitive => 1,
        AttrCaseSensitivity::Sensitive => 2,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_attr_case(tag: u8) -> Option<AttrCaseSensitivity> {
    match tag {
        0 => Some(AttrCaseSensitivity::Default),
        1 => Some(AttrCaseSensitivity::Insensitive),
        2 => Some(AttrCaseSensitivity::Sensitive),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn text_dir_to_u8(d: TextDirection) -> u8 {
    match d {
        TextDirection::Ltr => 0,
        TextDirection::Rtl => 1,
        TextDirection::Other => 2,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_text_dir(tag: u8) -> Option<TextDirection> {
    match tag {
        0 => Some(TextDirection::Ltr),
        1 => Some(TextDirection::Rtl),
        2 => Some(TextDirection::Other),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn range_op_to_u8(op: RangeOp) -> u8 {
    match op {
        RangeOp::Lt => 0,
        RangeOp::Le => 1,
        RangeOp::Gt => 2,
        RangeOp::Ge => 3,
        RangeOp::Eq => 4,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_range_op(tag: u8) -> Option<RangeOp> {
    match tag {
        0 => Some(RangeOp::Lt),
        1 => Some(RangeOp::Le),
        2 => Some(RangeOp::Gt),
        3 => Some(RangeOp::Ge),
        4 => Some(RangeOp::Eq),
        _ => None,
    }
}

#[cfg(any(feature = "blob-encode", test))]
pub(crate) const fn media_type_to_u8(mt: MediaType) -> u8 {
    match mt {
        MediaType::All => 0,
        MediaType::Screen => 1,
        MediaType::Print => 2,
        MediaType::Other => 3,
    }
}

#[cfg(feature = "runtime-css")]
pub(crate) const fn u8_to_media_type(tag: u8) -> Option<MediaType> {
    match tag {
        0 => Some(MediaType::All),
        1 => Some(MediaType::Screen),
        2 => Some(MediaType::Print),
        3 => Some(MediaType::Other),
        _ => None,
    }
}
