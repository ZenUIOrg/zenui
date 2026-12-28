//! 24 B 100% Safe Rust 内联值槽、延迟析构枚举与单次分配 `MemoComputeSlot`。
//!
//! 常用原语、样式 `Copy` 值、`RowSet`、短 UTF-8 字符串（`len <= 15`）及高频 `Option`
//! 直接内联在 24 B 枚举内，使稳态 120Hz 拖拽与行局部信号重算零堆分配；其余类型落入
//! `ValueSlot::Boxed(Rc<dyn Any>)`，并支持在释放 `State` 借用之后执行用户 `PartialEq`、
//! `Clone` 与 `Drop`。

use std::any::{Any, TypeId};
use std::marker::PhantomData;
use std::rc::Rc;

use zenui_core::Filter;
use zenui_core::model::{RowId, RowSet};
use zenui_style::cascade::SheetRef;
use zenui_style::vocabulary::Role;
use zenui_style::{Color, Length, Opacity};

use super::SHORT_STR_MAX;
use crate::signal::{MemoCompute, ReactiveValue};

/// 24 B 安全值槽：内联高频类型，其余回落 `Rc<dyn Any>`。
///
/// `String` 与 `Option<String>` 严格按字节长度 `<= 15` 分派至内联短串变体（绝不检查
/// `capacity()`），保证短串与 `Boxed(String)` 的字节长度集合严格不相交。
#[derive(Clone)]
pub(crate) enum ValueSlot {
    Empty,
    Unit,
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Isize(isize),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Usize(usize),
    F32(f32),
    F64(f64),
    Char(char),
    OptBool(Option<bool>),
    OptU32(Option<u32>),
    OptU64(Option<u64>),
    OptUsize(Option<usize>),
    OptF64(Option<f64>),
    Color(Color),
    OptColor(Option<Color>),
    Length(Length),
    OptLength(Option<Length>),
    Opacity(Opacity),
    OptOpacity(Option<Opacity>),
    Role(Role),
    OptRole(Option<Role>),
    SheetRef(SheetRef),
    OptSheetRef(Option<SheetRef>),
    Filter(Filter),
    RowId(RowId),
    OptRowId(Option<RowId>),
    RowSet(RowSet),
    OptRowSet(Option<RowSet>),
    ShortStr { len: u8, buf: [u8; SHORT_STR_MAX] },
    NoneString,
    SomeShortStr { len: u8, buf: [u8; SHORT_STR_MAX] },
    Boxed(Rc<dyn Any>),
}

impl ValueSlot {
    /// 编译期可常量折叠的判定：类型 `T` 的 `PartialEq` 是否已知为纯标准/内核实现
    /// （永不 panic、永不重入 runtime），允许在 `State` 借用内直接比较。
    #[inline]
    pub(crate) fn is_pure_builtin<T: 'static>() -> bool {
        let id = TypeId::of::<T>();
        id == TypeId::of::<()>()
            || id == TypeId::of::<bool>()
            || id == TypeId::of::<i8>()
            || id == TypeId::of::<i16>()
            || id == TypeId::of::<i32>()
            || id == TypeId::of::<i64>()
            || id == TypeId::of::<isize>()
            || id == TypeId::of::<u8>()
            || id == TypeId::of::<u16>()
            || id == TypeId::of::<u32>()
            || id == TypeId::of::<u64>()
            || id == TypeId::of::<usize>()
            || id == TypeId::of::<f32>()
            || id == TypeId::of::<f64>()
            || id == TypeId::of::<char>()
            || id == TypeId::of::<Option<bool>>()
            || id == TypeId::of::<Option<u32>>()
            || id == TypeId::of::<Option<u64>>()
            || id == TypeId::of::<Option<usize>>()
            || id == TypeId::of::<Option<f64>>()
            || id == TypeId::of::<Color>()
            || id == TypeId::of::<Option<Color>>()
            || id == TypeId::of::<Length>()
            || id == TypeId::of::<Option<Length>>()
            || id == TypeId::of::<Opacity>()
            || id == TypeId::of::<Option<Opacity>>()
            || id == TypeId::of::<Role>()
            || id == TypeId::of::<Option<Role>>()
            || id == TypeId::of::<SheetRef>()
            || id == TypeId::of::<Option<SheetRef>>()
            || id == TypeId::of::<Filter>()
            || id == TypeId::of::<RowId>()
            || id == TypeId::of::<Option<RowId>>()
            || id == TypeId::of::<RowSet>()
            || id == TypeId::of::<Option<RowSet>>()
            || id == TypeId::of::<String>()
            || id == TypeId::of::<Option<String>>()
    }

    #[inline]
    fn pack_short_bytes(s: &str) -> (u8, [u8; SHORT_STR_MAX]) {
        debug_assert!(s.len() <= SHORT_STR_MAX);
        let mut buf = [0u8; SHORT_STR_MAX];
        buf[..s.len()].copy_from_slice(s.as_bytes());
        (s.len() as u8, buf)
    }

    /// 将任意 `'static` 值零分配装入内联槽位（非内联类型落入 `Boxed(Rc)`）。
    ///
    /// 单态化后 `TypeId` 分支在 release 构建中折叠为单条寄存器搬运，零 `unsafe`。
    #[inline]
    pub(crate) fn from_value<T: 'static>(value: T) -> Self {
        let mut slot = Some(value);
        let any: &mut dyn Any = &mut slot;
        if let Some(opt) = any.downcast_mut::<Option<()>>() {
            let _ = opt.take();
            return Self::Unit;
        }
        if let Some(opt) = any.downcast_mut::<Option<bool>>() {
            return Self::Bool(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<i8>>() {
            return Self::I8(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<i16>>() {
            return Self::I16(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<i32>>() {
            return Self::I32(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<i64>>() {
            return Self::I64(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<isize>>() {
            return Self::Isize(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<u8>>() {
            return Self::U8(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<u16>>() {
            return Self::U16(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<u32>>() {
            return Self::U32(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<u64>>() {
            return Self::U64(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<usize>>() {
            return Self::Usize(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<f32>>() {
            return Self::F32(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<f64>>() {
            return Self::F64(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<char>>() {
            return Self::Char(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<bool>>>() {
            return Self::OptBool(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<u32>>>() {
            return Self::OptU32(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<u64>>>() {
            return Self::OptU64(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<usize>>>() {
            return Self::OptUsize(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<f64>>>() {
            return Self::OptF64(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Color>>() {
            return Self::Color(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<Color>>>() {
            return Self::OptColor(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Length>>() {
            return Self::Length(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<Length>>>() {
            return Self::OptLength(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Opacity>>() {
            return Self::Opacity(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<Opacity>>>() {
            return Self::OptOpacity(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Role>>() {
            return Self::Role(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<Role>>>() {
            return Self::OptRole(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<SheetRef>>() {
            return Self::SheetRef(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<SheetRef>>>() {
            return Self::OptSheetRef(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Filter>>() {
            return Self::Filter(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<RowId>>() {
            return Self::RowId(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<RowId>>>() {
            return Self::OptRowId(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<RowSet>>() {
            return Self::RowSet(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<RowSet>>>() {
            return Self::OptRowSet(opt.take().expect("value"));
        }
        if let Some(opt) = any.downcast_mut::<Option<String>>() {
            let text = opt.take().expect("value");
            if text.len() <= SHORT_STR_MAX {
                let (len, buf) = Self::pack_short_bytes(&text);
                return Self::ShortStr { len, buf };
            }
            return Self::Boxed(Rc::new(text));
        }
        if let Some(opt) = any.downcast_mut::<Option<Option<String>>>() {
            return match opt.take().expect("value") {
                None => Self::NoneString,
                Some(text) if text.len() <= SHORT_STR_MAX => {
                    let (len, buf) = Self::pack_short_bytes(&text);
                    Self::SomeShortStr { len, buf }
                }
                other => Self::Boxed(Rc::new(other)),
            };
        }
        Self::Boxed(Rc::new(slot.take().expect("value")))
    }

    #[inline]
    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    /// 在不调用任何用户 `Clone` 的前提下做浅拷贝（内联值直接按字节复制，`Boxed` 仅增 `Rc` 计数）。
    ///
    /// 用于在持有 `RefCell<State>` 借用内取出值快照，释放借用后再执行用户 `T::clone()` 或 `with`。
    #[inline]
    pub(crate) fn clone_shallow(&self) -> Self {
        self.clone()
    }

    /// 内联快速等价判断：若双方均为 `Boxed`，返回 `None` 交由借用外 `PartialEq::eq` 处理；
    /// 只要任一方为内联变体即可零分配、零重入给出精确结论。
    #[inline]
    pub(crate) fn eq_inline(&self, other: &Self) -> Option<bool> {
        match (self, other) {
            (Self::Boxed(_), Self::Boxed(_)) => None,
            (Self::Empty, Self::Empty) | (Self::Unit, Self::Unit) => Some(true),
            (Self::Bool(a), Self::Bool(b)) => Some(a == b),
            (Self::I8(a), Self::I8(b)) => Some(a == b),
            (Self::I16(a), Self::I16(b)) => Some(a == b),
            (Self::I32(a), Self::I32(b)) => Some(a == b),
            (Self::I64(a), Self::I64(b)) => Some(a == b),
            (Self::Isize(a), Self::Isize(b)) => Some(a == b),
            (Self::U8(a), Self::U8(b)) => Some(a == b),
            (Self::U16(a), Self::U16(b)) => Some(a == b),
            (Self::U32(a), Self::U32(b)) => Some(a == b),
            (Self::U64(a), Self::U64(b)) => Some(a == b),
            (Self::Usize(a), Self::Usize(b)) => Some(a == b),
            // 浮点遵循 PartialEq 语义：NaN != NaN 且 -0.0 == +0.0。
            (Self::F32(a), Self::F32(b)) => Some(a == b),
            (Self::F64(a), Self::F64(b)) => Some(a == b),
            (Self::Char(a), Self::Char(b)) => Some(a == b),
            (Self::OptBool(a), Self::OptBool(b)) => Some(a == b),
            (Self::OptU32(a), Self::OptU32(b)) => Some(a == b),
            (Self::OptU64(a), Self::OptU64(b)) => Some(a == b),
            (Self::OptUsize(a), Self::OptUsize(b)) => Some(a == b),
            (Self::OptF64(a), Self::OptF64(b)) => Some(a == b),
            (Self::Color(a), Self::Color(b)) => Some(a == b),
            (Self::OptColor(a), Self::OptColor(b)) => Some(a == b),
            (Self::Length(a), Self::Length(b)) => Some(a == b),
            (Self::OptLength(a), Self::OptLength(b)) => Some(a == b),
            (Self::Opacity(a), Self::Opacity(b)) => Some(a == b),
            (Self::OptOpacity(a), Self::OptOpacity(b)) => Some(a == b),
            (Self::Role(a), Self::Role(b)) => Some(a == b),
            (Self::OptRole(a), Self::OptRole(b)) => Some(a == b),
            (Self::SheetRef(a), Self::SheetRef(b)) => Some(a == b),
            (Self::OptSheetRef(a), Self::OptSheetRef(b)) => Some(a == b),
            (Self::Filter(a), Self::Filter(b)) => Some(a == b),
            (Self::RowId(a), Self::RowId(b)) => Some(a == b),
            (Self::OptRowId(a), Self::OptRowId(b)) => Some(a == b),
            (Self::RowSet(a), Self::RowSet(b)) => Some(a == b),
            (Self::OptRowSet(a), Self::OptRowSet(b)) => Some(a == b),
            (
                Self::ShortStr {
                    len: len_a,
                    buf: buf_a,
                },
                Self::ShortStr {
                    len: len_b,
                    buf: buf_b,
                },
            ) => Some(len_a == len_b && buf_a[..*len_a as usize] == buf_b[..*len_b as usize]),
            (Self::NoneString, Self::NoneString) => Some(true),
            (
                Self::SomeShortStr {
                    len: len_a,
                    buf: buf_a,
                },
                Self::SomeShortStr {
                    len: len_b,
                    buf: buf_b,
                },
            ) => Some(len_a == len_b && buf_a[..*len_a as usize] == buf_b[..*len_b as usize]),
            // 短串/NoneString 与 Boxed(String/Option<String>) 字节长度严格不相交，直接不等。
            _ => Some(false),
        }
    }

    /// 取出类型化值 `T`（应在释放 `RefCell<State>` 借用之后调用，隔离用户 `T::clone()`）。
    #[inline]
    pub(crate) fn into_value<T: Clone + 'static>(self) -> Option<T> {
        if let Self::Boxed(rc) = self {
            return rc.downcast_ref::<T>().cloned();
        }
        let mut out: Option<T> = None;
        let any: &mut dyn Any = &mut out;
        match self {
            Self::Empty => return None,
            Self::Unit => *any.downcast_mut::<Option<()>>()? = Some(()),
            Self::Bool(v) => *any.downcast_mut::<Option<bool>>()? = Some(v),
            Self::I8(v) => *any.downcast_mut::<Option<i8>>()? = Some(v),
            Self::I16(v) => *any.downcast_mut::<Option<i16>>()? = Some(v),
            Self::I32(v) => *any.downcast_mut::<Option<i32>>()? = Some(v),
            Self::I64(v) => *any.downcast_mut::<Option<i64>>()? = Some(v),
            Self::Isize(v) => *any.downcast_mut::<Option<isize>>()? = Some(v),
            Self::U8(v) => *any.downcast_mut::<Option<u8>>()? = Some(v),
            Self::U16(v) => *any.downcast_mut::<Option<u16>>()? = Some(v),
            Self::U32(v) => *any.downcast_mut::<Option<u32>>()? = Some(v),
            Self::U64(v) => *any.downcast_mut::<Option<u64>>()? = Some(v),
            Self::Usize(v) => *any.downcast_mut::<Option<usize>>()? = Some(v),
            Self::F32(v) => *any.downcast_mut::<Option<f32>>()? = Some(v),
            Self::F64(v) => *any.downcast_mut::<Option<f64>>()? = Some(v),
            Self::Char(v) => *any.downcast_mut::<Option<char>>()? = Some(v),
            Self::OptBool(v) => *any.downcast_mut::<Option<Option<bool>>>()? = Some(v),
            Self::OptU32(v) => *any.downcast_mut::<Option<Option<u32>>>()? = Some(v),
            Self::OptU64(v) => *any.downcast_mut::<Option<Option<u64>>>()? = Some(v),
            Self::OptUsize(v) => *any.downcast_mut::<Option<Option<usize>>>()? = Some(v),
            Self::OptF64(v) => *any.downcast_mut::<Option<Option<f64>>>()? = Some(v),
            Self::Color(v) => *any.downcast_mut::<Option<Color>>()? = Some(v),
            Self::OptColor(v) => *any.downcast_mut::<Option<Option<Color>>>()? = Some(v),
            Self::Length(v) => *any.downcast_mut::<Option<Length>>()? = Some(v),
            Self::OptLength(v) => *any.downcast_mut::<Option<Option<Length>>>()? = Some(v),
            Self::Opacity(v) => *any.downcast_mut::<Option<Opacity>>()? = Some(v),
            Self::OptOpacity(v) => *any.downcast_mut::<Option<Option<Opacity>>>()? = Some(v),
            Self::Role(v) => *any.downcast_mut::<Option<Role>>()? = Some(v),
            Self::OptRole(v) => *any.downcast_mut::<Option<Option<Role>>>()? = Some(v),
            Self::SheetRef(v) => *any.downcast_mut::<Option<SheetRef>>()? = Some(v),
            Self::OptSheetRef(v) => *any.downcast_mut::<Option<Option<SheetRef>>>()? = Some(v),
            Self::Filter(v) => *any.downcast_mut::<Option<Filter>>()? = Some(v),
            Self::RowId(v) => *any.downcast_mut::<Option<RowId>>()? = Some(v),
            Self::OptRowId(v) => *any.downcast_mut::<Option<Option<RowId>>>()? = Some(v),
            Self::RowSet(v) => *any.downcast_mut::<Option<RowSet>>()? = Some(v),
            Self::OptRowSet(v) => *any.downcast_mut::<Option<Option<RowSet>>>()? = Some(v),
            Self::ShortStr { len, buf } => {
                let s = std::str::from_utf8(&buf[..len as usize])
                    .expect("ShortStr stores valid utf-8")
                    .to_owned();
                *any.downcast_mut::<Option<String>>()? = Some(s);
            }
            Self::NoneString => {
                *any.downcast_mut::<Option<Option<String>>>()? = Some(None);
            }
            Self::SomeShortStr { len, buf } => {
                let s = std::str::from_utf8(&buf[..len as usize])
                    .expect("SomeShortStr stores valid utf-8")
                    .to_owned();
                *any.downcast_mut::<Option<Option<String>>>()? = Some(Some(s));
            }
            Self::Boxed(_) => unreachable!("handled above"),
        }
        out
    }

    /// 消费自身并取出装箱值 `Rc<dyn Any>`，不额外增加引用计数。
    #[inline]
    pub(crate) fn into_boxed(self) -> Option<Rc<dyn Any>> {
        match self {
            Self::Boxed(rc) => Some(rc),
            _ => None,
        }
    }

    /// 零拷贝按引用访问槽内值（应在释放 `RefCell<State>` 借用之后调用）。
    ///
    /// 对 `Boxed(Rc<dyn Any>)` 直接借用 `&*rc`，不触发 `T::clone()` 或堆分配；
    /// 对内联值在栈上还原后借出引用。类型不符时返回 `None`。
    #[inline]
    pub(crate) fn with_ref<T: Clone + 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        if let Self::Boxed(rc) = self {
            let value = rc.downcast_ref::<T>()?;
            return Some(f(value));
        }
        let value = self.clone_shallow().into_value::<T>()?;
        Some(f(&value))
    }

    /// 对纯内建类型做零分配等价判断（含短串、长串与原语）；类型不匹配返回 `None`。
    #[inline]
    pub(crate) fn eq_pure_value<T: ReactiveValue>(&self, other: &T) -> Option<bool> {
        match self {
            Self::Boxed(rc) => Some(rc.downcast_ref::<T>()?.equivalent(other)),
            Self::ShortStr { len, buf } => {
                let s = (other as &dyn Any).downcast_ref::<String>()?;
                Some(s.as_bytes() == &buf[..*len as usize])
            }
            Self::NoneString => {
                let opt = (other as &dyn Any).downcast_ref::<Option<String>>()?;
                Some(opt.is_none())
            }
            Self::SomeShortStr { len, buf } => {
                let opt = (other as &dyn Any).downcast_ref::<Option<String>>()?;
                Some(
                    opt.as_deref()
                        .is_some_and(|s| s.as_bytes() == &buf[..*len as usize]),
                )
            }
            _ => self.with_ref::<T, bool>(|cur| cur.equivalent(other)),
        }
    }

    /// 按需转为 `Rc<dyn Any>`，仅供 `SelectorReconcile` 与 `test-support` 差分 oracle 使用。
    pub(crate) fn to_rc_any(&self) -> Option<Rc<dyn Any>> {
        Some(match self {
            Self::Empty => return None,
            Self::Unit => Rc::new(()),
            Self::Bool(v) => Rc::new(*v),
            Self::I8(v) => Rc::new(*v),
            Self::I16(v) => Rc::new(*v),
            Self::I32(v) => Rc::new(*v),
            Self::I64(v) => Rc::new(*v),
            Self::Isize(v) => Rc::new(*v),
            Self::U8(v) => Rc::new(*v),
            Self::U16(v) => Rc::new(*v),
            Self::U32(v) => Rc::new(*v),
            Self::U64(v) => Rc::new(*v),
            Self::Usize(v) => Rc::new(*v),
            Self::F32(v) => Rc::new(*v),
            Self::F64(v) => Rc::new(*v),
            Self::Char(v) => Rc::new(*v),
            Self::OptBool(v) => Rc::new(*v),
            Self::OptU32(v) => Rc::new(*v),
            Self::OptU64(v) => Rc::new(*v),
            Self::OptUsize(v) => Rc::new(*v),
            Self::OptF64(v) => Rc::new(*v),
            Self::Color(v) => Rc::new(*v),
            Self::OptColor(v) => Rc::new(*v),
            Self::Length(v) => Rc::new(*v),
            Self::OptLength(v) => Rc::new(*v),
            Self::Opacity(v) => Rc::new(*v),
            Self::OptOpacity(v) => Rc::new(*v),
            Self::Role(v) => Rc::new(*v),
            Self::OptRole(v) => Rc::new(*v),
            Self::SheetRef(v) => Rc::new(*v),
            Self::OptSheetRef(v) => Rc::new(*v),
            Self::Filter(v) => Rc::new(*v),
            Self::RowId(v) => Rc::new(*v),
            Self::OptRowId(v) => Rc::new(*v),
            Self::RowSet(v) => Rc::new(v.clone()),
            Self::OptRowSet(v) => Rc::new(v.clone()),
            Self::ShortStr { len, buf } => {
                let s = std::str::from_utf8(&buf[..*len as usize])
                    .expect("ShortStr stores valid utf-8")
                    .to_owned();
                Rc::new(s)
            }
            Self::NoneString => Rc::new(Option::<String>::None),
            Self::SomeShortStr { len, buf } => {
                let s = std::str::from_utf8(&buf[..*len as usize])
                    .expect("SomeShortStr stores valid utf-8")
                    .to_owned();
                Rc::new(Some(s))
            }
            Self::Boxed(rc) => Rc::clone(rc),
        })
    }

    /// 槽位之外的额外堆字节估算（供 `MemoryReport::signal_memo_bytes` 统计）。
    ///
    /// 内联变体的字节已计入所在 SoA 槽头，这里返回 0；`Boxed` 计载荷与 `Rc` 计数头。
    pub(crate) fn extra_heap_bytes(&self) -> usize {
        let Self::Boxed(rc) = self else {
            return 0;
        };
        let value = &**rc;
        let payload = if let Some(text) = value.downcast_ref::<String>() {
            text.capacity()
        } else if let Some(Some(text)) = value.downcast_ref::<Option<String>>() {
            text.capacity()
        } else {
            std::mem::size_of_val(value)
        };
        payload + 2 * std::mem::size_of::<usize>()
    }

    /// 仅当持有唯一强引用的用户 `Boxed` 值时转交延迟析构队列，消除释放路径的堆分配与重复装箱。
    #[inline]
    pub(crate) fn into_pending_drop(self) -> Option<PendingDrop> {
        match self {
            Self::Boxed(rc) if Rc::strong_count(&rc) == 1 => Some(PendingDrop::RcAny(rc)),
            _ => None,
        }
    }

    /// 若双方均为 `Boxed`，克隆两者 `Rc` 以便释放 `State` 借用后执行 `eq_slot`。
    #[inline]
    pub(crate) fn clone_boxed(&self) -> Option<Rc<dyn Any>> {
        match self {
            Self::Boxed(rc) => Some(Rc::clone(rc)),
            _ => None,
        }
    }
}

/// 24 B 延迟析构枚举：消除旧路径 `Box::new(rc)` 双重装箱；变体载荷仅用于延长所有权至延迟 `Drop`。
#[allow(dead_code)]
pub(crate) enum PendingDrop {
    RcAny(Rc<dyn Any>),
    MemoCompute(Rc<dyn MemoComputeSlot>),
    Selector(crate::selector::SelectorReconcile),
    BoxAny(Box<dyn Any>),
}

impl PendingDrop {
    #[inline]
    pub(crate) fn from_compute(compute: Rc<dyn MemoComputeSlot>) -> Option<Self> {
        (Rc::strong_count(&compute) == 1).then_some(Self::MemoCompute(compute))
    }

    #[inline]
    pub(crate) fn from_selector(reconcile: crate::selector::SelectorReconcile) -> Option<Self> {
        (Rc::strong_count(&reconcile) == 1).then_some(Self::Selector(reconcile))
    }

    #[inline]
    pub(crate) fn from_box<T: 'static>(value: T) -> Option<Self> {
        std::mem::needs_drop::<T>().then(|| Self::BoxAny(Box::new(value)))
    }
}

/// 内部 Memo 计算契约：直接返回 `ValueSlot` 并支持无额外 `Box` 的单次分配。
///
/// 继承 [`MemoCompute`] 以经由 trait upcasting 零改动兼容 `zenui-test-support` 的差分 oracle。
pub(crate) trait MemoComputeSlot: MemoCompute {
    /// 执行闭包并将结果直接装入 24 B `ValueSlot`。
    fn call_slot(&self) -> ValueSlot;

    /// 在借用外比较两个 `Boxed` `Rc<dyn Any>` 缓存值。
    fn eq_boxed(&self, old: &dyn Any, new: &dyn Any) -> bool;
}

/// 单次 `Rc` 分配的泛型 Memo 计算适配器（消除旧 `Box<dyn Fn() -> T>` 二次装箱）。
pub(crate) struct TypedMemoComputeSlot<F, T> {
    compute: F,
    _marker: PhantomData<fn() -> T>,
}

impl<F, T> TypedMemoComputeSlot<F, T>
where
    F: Fn() -> T + 'static,
    T: ReactiveValue,
{
    pub(crate) fn new_rc(compute: F) -> Rc<dyn MemoComputeSlot> {
        Rc::new(Self {
            compute,
            _marker: PhantomData,
        })
    }
}

impl<F, T> MemoCompute for TypedMemoComputeSlot<F, T>
where
    F: Fn() -> T + 'static,
    T: ReactiveValue,
{
    fn call(&self) -> Box<dyn Any> {
        Box::new((self.compute)())
    }

    fn eq(&self, old: &dyn Any, new: &dyn Any) -> bool {
        let old = old.downcast_ref::<T>().expect("memo old value type");
        let new = new.downcast_ref::<T>().expect("memo new value type");
        old.equivalent(new)
    }
}

impl<F, T> MemoComputeSlot for TypedMemoComputeSlot<F, T>
where
    F: Fn() -> T + 'static,
    T: ReactiveValue,
{
    #[inline]
    fn call_slot(&self) -> ValueSlot {
        ValueSlot::from_value((self.compute)())
    }

    #[inline]
    fn eq_boxed(&self, old: &dyn Any, new: &dyn Any) -> bool {
        let old = old.downcast_ref::<T>().expect("memo old value type");
        let new = new.downcast_ref::<T>().expect("memo new value type");
        old.equivalent(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_str_dispatches_strictly_by_len_not_capacity() {
        let mut s = String::with_capacity(64);
        s.push_str("note 10");
        assert_eq!(s.len(), 7);
        assert!(s.capacity() >= 64);

        let slot = ValueSlot::from_value(s);
        assert!(matches!(slot, ValueSlot::ShortStr { len: 7, .. }));
        assert_eq!(slot.extra_heap_bytes(), 0);
        assert_eq!(
            slot.clone_shallow().into_value::<String>(),
            Some("note 10".into())
        );

        let long = "0123456789abcdef".to_owned();
        assert_eq!(long.len(), 16);
        let long_slot = ValueSlot::from_value(long);
        assert!(matches!(long_slot, ValueSlot::Boxed(_)));
        assert_eq!(slot.eq_inline(&long_slot), Some(false));
        assert_eq!(long_slot.eq_inline(&slot), Some(false));
    }

    #[test]
    fn float_equality_matches_partial_eq_semantics() {
        let nan_a = ValueSlot::from_value(f64::NAN);
        let nan_b = ValueSlot::from_value(f64::NAN);
        assert_eq!(nan_a.eq_inline(&nan_b), Some(false));

        let neg_zero = ValueSlot::from_value(-0.0_f64);
        let pos_zero = ValueSlot::from_value(0.0_f64);
        assert_eq!(neg_zero.eq_inline(&pos_zero), Some(true));

        let nan32 = ValueSlot::from_value(f32::NAN);
        assert_eq!(nan32.eq_inline(&nan32), Some(false));
        assert_eq!(
            ValueSlot::from_value(-0.0_f32).eq_inline(&ValueSlot::from_value(0.0_f32)),
            Some(true)
        );
    }

    #[test]
    fn option_string_inlines_none_and_short_values() {
        let none_slot = ValueSlot::from_value(Option::<String>::None);
        assert!(matches!(none_slot, ValueSlot::NoneString));
        assert_eq!(none_slot.extra_heap_bytes(), 0);
        assert_eq!(
            none_slot.clone_shallow().into_value::<Option<String>>(),
            Some(None)
        );

        let short_some = ValueSlot::from_value(Some(String::from("row-42")));
        assert!(matches!(short_some, ValueSlot::SomeShortStr { len: 6, .. }));
        assert_eq!(none_slot.eq_inline(&short_some), Some(false));
        assert_eq!(
            short_some.clone_shallow().into_value::<Option<String>>(),
            Some(Some(String::from("row-42")))
        );

        let long_some = ValueSlot::from_value(Some("a".repeat(20)));
        assert!(matches!(long_some, ValueSlot::Boxed(_)));
        assert_eq!(short_some.eq_inline(&long_some), Some(false));
    }

    #[test]
    fn with_ref_borrows_boxed_values_without_cloning() {
        use std::cell::Cell;

        struct CountedClone {
            value: u32,
            clones: Rc<Cell<u32>>,
        }
        impl Clone for CountedClone {
            fn clone(&self) -> Self {
                self.clones.set(self.clones.get() + 1);
                Self {
                    value: self.value,
                    clones: Rc::clone(&self.clones),
                }
            }
        }
        impl PartialEq for CountedClone {
            fn eq(&self, other: &Self) -> bool {
                self.value == other.value
            }
        }

        let clones = Rc::new(Cell::new(0));
        let slot = ValueSlot::from_value(CountedClone {
            value: 42,
            clones: Rc::clone(&clones),
        });
        let read = slot.with_ref::<CountedClone, u32>(|v| v.value);
        assert_eq!(read, Some(42));
        assert_eq!(clones.get(), 0, "with_ref must not clone Boxed values");
    }

    #[test]
    fn pending_drop_only_enqueues_unique_boxed_rc() {
        let slot = ValueSlot::from_value(vec![1u32, 2, 3]);
        let shared = slot.clone_shallow();
        assert!(slot.into_pending_drop().is_none());
        assert!(shared.into_pending_drop().is_some());
        assert!(ValueSlot::from_value(42_i64).into_pending_drop().is_none());
    }

    #[test]
    fn typed_memo_compute_upcasts_to_memo_compute_for_oracle() {
        let slot_compute: Rc<dyn MemoComputeSlot> = TypedMemoComputeSlot::new_rc(|| 123_i32);
        assert_eq!(slot_compute.call_slot().into_value::<i32>(), Some(123));

        // Trait upcasting（Rust 1.86+）直接交给 oracle，无需重新包装。
        let oracle_compute: Rc<dyn MemoCompute> = slot_compute;
        let a = oracle_compute.call();
        let b = oracle_compute.call();
        assert!(oracle_compute.eq(&*a, &*b));
    }
}
