//! [`super::sheet_intern::Sheet`] 内容寻址驻留池的共享键类型、单飞守卫与静态表存储。
//!
//! 从 `sheet_intern.rs` 拆出以控制单文件体积，承接 `ZCS1` 载荷池与 `ZCT1` 静态 IR 池的
//! 单飞并发去重逻辑。

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};

use super::sheet_intern::Sheet;
use super::static_ir::StaticSheet;

pub(super) struct InFlightCompile {
    pub(super) owner: std::thread::ThreadId,
    done: Mutex<bool>,
    cvar: Condvar,
}

impl InFlightCompile {
    pub(super) fn new(owner: std::thread::ThreadId) -> Self {
        Self {
            owner,
            done: Mutex::new(false),
            cvar: Condvar::new(),
        }
    }

    pub(super) fn wait(&self) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while !*done {
            done = self.cvar.wait(done).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(super) fn finish(&self) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        *done = true;
        self.cvar.notify_all();
    }
}

#[cfg(feature = "runtime-css")]
pub(super) trait BlobKey {
    fn tokens(&self) -> &[&str];
    fn blob(&self) -> &[u8];
}

#[cfg(feature = "runtime-css")]
pub(super) struct BorrowedBlobKey<'a>(pub(super) &'a [&'a str], pub(super) &'a [u8]);

#[cfg(feature = "runtime-css")]
impl BlobKey for BorrowedBlobKey<'_> {
    #[inline]
    fn tokens(&self) -> &[&str] {
        self.0
    }
    #[inline]
    fn blob(&self) -> &[u8] {
        self.1
    }
}

#[cfg(feature = "runtime-css")]
#[derive(Clone, Copy)]
pub(super) struct InternedBlobKey(pub(super) &'static [&'static str], pub(super) &'static [u8]);

#[cfg(feature = "runtime-css")]
impl BlobKey for InternedBlobKey {
    #[inline]
    fn tokens(&self) -> &[&str] {
        self.0
    }
    #[inline]
    fn blob(&self) -> &[u8] {
        self.1
    }
}

#[cfg(feature = "runtime-css")]
impl<'a> Borrow<dyn BlobKey + 'a> for InternedBlobKey {
    #[inline]
    fn borrow(&self) -> &(dyn BlobKey + 'a) {
        self
    }
}

#[cfg(feature = "runtime-css")]
impl PartialEq for dyn BlobKey + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.tokens() == other.tokens()
            && (std::ptr::eq(self.blob(), other.blob()) || self.blob() == other.blob())
    }
}

#[cfg(feature = "runtime-css")]
impl Eq for dyn BlobKey + '_ {}

#[cfg(feature = "runtime-css")]
impl Hash for dyn BlobKey + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tokens().hash(state);
        self.blob().hash(state);
    }
}

#[cfg(feature = "runtime-css")]
impl PartialEq for InternedBlobKey {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && (std::ptr::eq(self.1, other.1) || self.1 == other.1)
    }
}

#[cfg(feature = "runtime-css")]
impl Eq for InternedBlobKey {}

#[cfg(feature = "runtime-css")]
impl Hash for InternedBlobKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.hash(state);
    }
}

#[cfg(feature = "runtime-css")]
#[derive(Default)]
pub(super) struct CompiledBlobClassPool {
    pub(super) entries: HashMap<InternedBlobKey, &'static Sheet>,
    pub(super) in_flight: HashMap<(Vec<String>, &'static [u8]), Arc<InFlightCompile>>,
    pub(super) reserved: usize,
}

#[cfg(feature = "runtime-css")]
pub(super) struct BlobReservationGuard<'a> {
    pub(super) pool: &'a RwLock<CompiledBlobClassPool>,
    pub(super) key: (Vec<String>, &'static [u8]),
    pub(super) flight: Arc<InFlightCompile>,
    pub(super) active: bool,
}

#[cfg(feature = "runtime-css")]
impl Drop for BlobReservationGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            {
                let mut state = self.pool.write().unwrap_or_else(PoisonError::into_inner);
                state.reserved = state.reserved.saturating_sub(1);
                state.in_flight.remove(&self.key);
            }
            self.flight.finish();
        }
    }
}

#[cfg(feature = "runtime-css")]
static COMPILED_BLOB_CLASS_SHEETS: OnceLock<RwLock<CompiledBlobClassPool>> = OnceLock::new();

#[cfg(feature = "runtime-css")]
pub(super) fn compiled_blob_class_sheet_pool() -> &'static RwLock<CompiledBlobClassPool> {
    COMPILED_BLOB_CLASS_SHEETS.get_or_init(|| RwLock::new(CompiledBlobClassPool::default()))
}

pub(super) trait StaticSheetKey {
    fn tokens(&self) -> &[&str];
    fn static_sheet(&self) -> &StaticSheet;
}

pub(super) struct BorrowedStaticKey<'a>(pub(super) &'a [&'a str], pub(super) &'a StaticSheet);

impl StaticSheetKey for BorrowedStaticKey<'_> {
    #[inline]
    fn tokens(&self) -> &[&str] {
        self.0
    }
    #[inline]
    fn static_sheet(&self) -> &StaticSheet {
        self.1
    }
}

#[derive(Clone, Copy)]
pub(super) struct InternedStaticKey(
    pub(super) &'static [&'static str],
    pub(super) &'static StaticSheet,
);

impl StaticSheetKey for InternedStaticKey {
    #[inline]
    fn tokens(&self) -> &[&str] {
        self.0
    }
    #[inline]
    fn static_sheet(&self) -> &StaticSheet {
        self.1
    }
}

impl<'a> Borrow<dyn StaticSheetKey + 'a> for InternedStaticKey {
    #[inline]
    fn borrow(&self) -> &(dyn StaticSheetKey + 'a) {
        self
    }
}

impl PartialEq for dyn StaticSheetKey + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.tokens() == other.tokens() && self.static_sheet() == other.static_sheet()
    }
}

impl Eq for dyn StaticSheetKey + '_ {}

impl Hash for dyn StaticSheetKey + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tokens().hash(state);
        self.static_sheet().hash(state);
    }
}

impl PartialEq for InternedStaticKey {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl Eq for InternedStaticKey {}

impl Hash for InternedStaticKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.hash(state);
    }
}

#[derive(Default)]
pub(super) struct CompiledStaticClassPool {
    pub(super) entries: HashMap<InternedStaticKey, &'static Sheet>,
    pub(super) in_flight: HashMap<(Vec<String>, &'static StaticSheet), Arc<InFlightCompile>>,
    pub(super) reserved: usize,
}

pub(super) struct StaticReservationGuard<'a> {
    pub(super) pool: &'a RwLock<CompiledStaticClassPool>,
    pub(super) key: (Vec<String>, &'static StaticSheet),
    pub(super) flight: Arc<InFlightCompile>,
    pub(super) active: bool,
}

impl Drop for StaticReservationGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            {
                let mut state = self.pool.write().unwrap_or_else(PoisonError::into_inner);
                state.reserved = state.reserved.saturating_sub(1);
                state.in_flight.remove(&self.key);
            }
            self.flight.finish();
        }
    }
}

static COMPILED_STATIC_CLASS_SHEETS: OnceLock<RwLock<CompiledStaticClassPool>> = OnceLock::new();

pub(super) fn compiled_static_class_sheet_pool() -> &'static RwLock<CompiledStaticClassPool> {
    COMPILED_STATIC_CLASS_SHEETS.get_or_init(|| RwLock::new(CompiledStaticClassPool::default()))
}
