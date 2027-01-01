//! 统一样式表句柄（[`Sheet`]）、[`SheetRef`]、[`StyleLayers`] 与有界全局驻留池。
//!
//! 保持 [`Sheet`] 为 `Copy` 且无 `Drop` 胶水：
//! - `css!` 作用域表通过 `const fn Sheet::scope_css` 保留编译期 `hooks` 与静态 CSS 文本，
//!   首次 resolve 时经 `&'static OnceLock` 懒编译为 `&'static CompiledSheet`，后续帧路径零锁借用；
//! - 编译后的 class 表按规范化排序去重后的 token 集合在有界池中去重驻留（`flex p-4` 与
//!   `p-4 flex` 命中同一 `&'static Sheet` 指针），同时保留 `tokens()` 与零锁 `compiled_ref()`；
//! - `compiled_ref()` 在所有已编译变体上返回 `&'static CompiledSheet`，消除每节点 `Vec` 克隆与锁抖动。

use std::borrow::Borrow;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use super::InlineDecl;
#[cfg(feature = "runtime-css")]
use super::capability::CapabilityMatrix;
#[cfg(feature = "runtime-css")]
use super::sheet::LoweredSheetBuilder;
use super::sheet::{
    CompiledSheet, MAX_INTERNED_CLASS_SHEETS, MAX_INTERNED_COMPILED_SHEETS, SheetInternError,
    SheetParseError,
};
#[cfg(feature = "runtime-css")]
use super::sheet_intern_pools::{
    BlobKey, BlobReservationGuard, BorrowedBlobKey, InternedBlobKey, compiled_blob_class_sheet_pool,
};
use super::sheet_intern_pools::{
    BorrowedStaticKey, InFlightCompile, InternedStaticKey, StaticReservationGuard, StaticSheetKey,
    compiled_static_class_sheet_pool,
};

/// 供 `view!` 宏展开静态已下沉 `class="..."` 使用的单条下沉规则静态描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticLoweredRule {
    /// 来自 Tailwind 前端的确定性级联排序号。
    pub rule_order: u32,
    /// 下沉后的 CSS 选择器。
    pub selector: &'static str,
    /// 外层 `@media`/`@container`/`@supports` 条件列表 `(name, prelude)`。
    pub at_rules: &'static [(&'static str, &'static str)],
    /// 声明列表 `(property, value, important)`。
    pub decls: &'static [(&'static str, &'static str, bool)],
    /// 可选源类名标签。
    pub label: Option<&'static str>,
}

/// 供 `view!` 宏展开静态已下沉 `class="..."` 使用的 `@property` 静态描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticLoweredProperty {
    /// 自定义属性名（如 `--tw-translate-x`）。
    pub name: &'static str,
    /// 描述符列表 `(key, value)`。
    pub descriptors: &'static [(&'static str, &'static str)],
}

/// 供 `view!` 宏展开静态已下沉 `class="..."` 使用的单个 `@keyframes` 停点静态描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticLoweredKeyframeStop {
    /// 停点偏移（万分之一百分点，`0..=1_000_000`）。
    pub offsets_bp: &'static [u32],
    /// 声明列表 `(property, value)`。
    pub decls: &'static [(&'static str, &'static str)],
}

/// 供 `view!` 宏展开静态已下沉 `class="..."` 使用的 `@keyframes` 静态描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticLoweredKeyframes {
    /// 关键帧动画名（如 `spin`/`ping`/`pulse`/`bounce`）。
    pub name: &'static str,
    /// 关键帧停点列表。
    pub stops: &'static [StaticLoweredKeyframeStop],
}

/// 一张样式表：保持 `Copy` 与零 `Drop` 胶水，支持 `const` 作用域表与零锁已编译样式表句柄。
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    source: SheetSource,
    hooks: &'static [&'static str],
}

#[derive(Clone, Copy)]
enum SheetSource {
    /// 全局规范空样式表哨兵（[`Sheet::EMPTY`] 专用，跨 crate 按规范身份等价）。
    Empty,
    /// `css!` 作用域表：保留编译期 `const` hooks，可选携带已校验 CSS 原文、编译期二进制载荷或静态 IR 与懒水合槽。
    Scope {
        css: Option<&'static str>,
        blob: Option<&'static [u8]>,
        static_sheet: Option<&'static super::static_ir::StaticSheet>,
        compiled: Option<&'static OnceLock<CompiledSheet>>,
    },
    /// 仅携带规范化 token 列表的 class 表（兼容旧 token-only 路径）。
    ClassTokens(&'static [&'static str]),
    /// 已按规范化排序 token 去重驻留的编译 class 表（同时保留 token 列表与零锁编译表）。
    CompiledClass {
        tokens: &'static [&'static str],
        sheet: &'static CompiledSheet,
    },
    /// 驻留在有界编译表池中的完整规则表（零锁借用）。
    Compiled(&'static CompiledSheet),
    /// class token 驻留池满载时的零分配哨兵：由 [`super::Compose::run`] 与
    /// [`super::StyleSet::try_intern`] 拒绝为 [`super::StyleSetInternError::ClassSheetCapacity`]，
    /// 避免静默丢弃或 panic。
    ClassPoolOverflow,
    /// 编译期二进制载荷解码或 `CURRENT` 能力复核失败时的零分配错误哨兵：由
    /// [`super::Compose::run`] 与 [`super::StyleSet::try_intern`] 拒绝为
    /// [`super::StyleSetInternError::InvalidCompiledBlob`]，绝不伪装为池满载或静默丢弃。
    InvalidCompiledBlob,
}

impl fmt::Debug for SheetSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Empty"),
            Self::Scope {
                css,
                blob,
                static_sheet,
                ..
            } => f
                .debug_struct("Scope")
                .field("has_css", &css.is_some())
                .field("has_blob", &blob.is_some())
                .field("has_static", &static_sheet.is_some())
                .finish(),
            Self::ClassTokens(tokens) => f.debug_tuple("ClassTokens").field(tokens).finish(),
            Self::CompiledClass { tokens, .. } => f
                .debug_struct("CompiledClass")
                .field("tokens", tokens)
                .finish(),
            Self::Compiled(sheet) => f
                .debug_tuple("Compiled")
                .field(&(*sheet as *const CompiledSheet))
                .finish(),
            Self::ClassPoolOverflow => f.write_str("ClassPoolOverflow"),
            Self::InvalidCompiledBlob => f.write_str("InvalidCompiledBlob"),
        }
    }
}

impl Sheet {
    /// 不声明任何 hook 的规范空作用域表（跨 crate 通过 [`SheetRef::EMPTY`] 与
    /// [`Sheet::is_empty`] 共享统一规范身份；显式创建的 `Sheet::scope(&[])` 保留各自静态指针身份）。
    pub const EMPTY: Self = Self {
        source: SheetSource::Empty,
        hooks: &[],
    };

    /// class token 驻留池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时的静态错误哨兵。
    const CLASS_POOL_OVERFLOW: Self = Self {
        source: SheetSource::ClassPoolOverflow,
        hooks: &[],
    };

    /// 编译期 `ZCS1` 载荷解码或能力核验失败时的静态错误哨兵。
    const INVALID_COMPILED_BLOB: Self = Self {
        source: SheetSource::InvalidCompiledBlob,
        hooks: &[],
    };

    /// 是否为 [`Sheet::EMPTY`] 规范空样式表（不包含显式 `Sheet::scope(&[])` 具名作用域表）。
    pub const fn is_empty(&self) -> bool {
        matches!(self.source, SheetSource::Empty)
    }

    /// `css!` 作用域表；`hooks` 是它的选择器声明的 class hook。
    pub const fn scope(hooks: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::Scope {
                css: None,
                blob: None,
                static_sheet: None,
                compiled: None,
            },
            hooks,
        }
    }

    /// 携带静态 CSS 原文与懒编译槽的 `css!` 作用域表（`const fn`，支持展开期 `declares_hook` 断言）。
    ///
    /// `css` 在宏展开期已经过 [`super::CapabilityMatrix::CURRENT`] 校验；运行时首次调用
    /// [`Self::compiled_ref`] 或 [`Self::try_compiled_ref`] 时编译一次并缓存成功结果于 `compiled` 槽中
    /// （编译失败不污染 `OnceLock`，后续可重试）。
    pub const fn scope_css(
        hooks: &'static [&'static str],
        css: &'static str,
        compiled: &'static OnceLock<CompiledSheet>,
    ) -> Self {
        Self {
            source: SheetSource::Scope {
                css: Some(css),
                blob: None,
                static_sheet: None,
                compiled: Some(compiled),
            },
            hooks,
        }
    }

    /// 携带编译期 `ZCS1` 二进制载荷与懒水合槽的 `css!` 作用域表（`const fn`，支持展开期 `declares_hook` 断言）。
    ///
    /// 宏展开期已由 `CompiledSheet::parse_css`（[`super::CapabilityMatrix::CURRENT`]）完成校验与编码；
    /// 运行期首次访问时强制要求 `checked_current == true` 并按 `SelectorCheckMode::Strict` 经
    /// Phase 1 单源门禁核验后原子水合并缓存于 `compiled` 槽中。
    #[cfg(feature = "runtime-css")]
    pub const fn scope_compiled_blob(
        hooks: &'static [&'static str],
        blob: &'static [u8],
        compiled: &'static OnceLock<CompiledSheet>,
    ) -> Self {
        Self {
            source: SheetSource::Scope {
                css: None,
                blob: Some(blob),
                static_sheet: None,
                compiled: Some(compiled),
            },
            hooks,
        }
    }

    /// 携带编译期类型化静态 IR（[`super::static_ir::StaticSheet`]）与懒水合槽的 `css!` 作用域表。
    ///
    /// 运行期首次访问时零解析按 `SelectorCheckMode::Strict` 水合并缓存于 `compiled` 槽中。
    #[doc(hidden)]
    pub const fn scope_static_sheet(
        hooks: &'static [&'static str],
        static_sheet: &'static super::static_ir::StaticSheet,
        compiled: &'static OnceLock<CompiledSheet>,
    ) -> Self {
        Self {
            source: SheetSource::Scope {
                css: None,
                blob: None,
                static_sheet: Some(static_sheet),
                compiled: Some(compiled),
            },
            hooks,
        }
    }

    /// 一个 class 属性的 token 表。
    ///
    /// 只给 crate 内部用：公开的入口是 [`Sheet::try_interned_class_tokens`] 与
    /// [`Sheet::interned_class_tokens`]。
    pub(crate) const fn class_tokens(tokens: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::ClassTokens(tokens),
            hooks: &[],
        }
    }

    /// 规范化（排序去重）并按内容驻留 class token 表：顺序无关且受容量上限保护。
    ///
    /// `["flex", "p-4"]`、`["p-4", "flex"]` 与 `["flex", "p-4", "flex"]` 得到同一张
    /// `&'static Sheet`（指针相等）。
    ///
    /// # Errors
    ///
    /// 当表池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时返回 [`SheetInternError::Capacity`]。
    pub fn try_interned_class_tokens(
        tokens: &'static [&'static str],
    ) -> Result<&'static Sheet, SheetInternError> {
        let mut sheets = class_sheet_interner();
        Self::try_interned_class_tokens_in(&mut sheets, tokens, MAX_INTERNED_CLASS_SHEETS)
    }

    pub(crate) fn try_interned_class_tokens_in(
        sheets: &mut HashMap<Vec<&'static str>, &'static Sheet>,
        tokens: &'static [&'static str],
        limit: usize,
    ) -> Result<&'static Sheet, SheetInternError> {
        let mut canonical: Vec<&'static str> = tokens.to_vec();
        canonical.sort_unstable();
        canonical.dedup();

        if let Some(&sheet) = sheets.get(&canonical) {
            return Ok(sheet);
        }
        if sheets.len() >= limit {
            return Err(SheetInternError::Capacity { limit });
        }
        let leaked_tokens: &'static [&'static str] =
            Box::leak(canonical.clone().into_boxed_slice());
        let sheet: &'static Sheet = Box::leak(Box::new(Self::class_tokens(leaked_tokens)));
        sheets.insert(canonical, sheet);
        Ok(sheet)
    }

    /// 供既有 `view!` 宏桥接使用的顺序无关 class token 驻留入口（公开调用应优先使用
    /// [`Self::try_interned_class_tokens`]）。
    ///
    /// 若触及 [`MAX_INTERNED_CLASS_SHEETS`] 容量上限，返回零分配的容量溢出哨兵而不 panic
    /// 也不静默回退为空表；该哨兵在进入 [`super::Compose::run`] 或 [`super::StyleSet::try_intern`]
    /// 时会被显式拒绝为 [`super::StyleSetInternError::ClassSheetCapacity`]。
    pub fn interned_class_tokens(tokens: &'static [&'static str]) -> &'static Sheet {
        Self::try_interned_class_tokens(tokens).unwrap_or(&Self::CLASS_POOL_OVERFLOW)
    }

    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn interned_class_tokens_in_for_test(
        sheets: &mut HashMap<Vec<&'static str>, &'static Sheet>,
        tokens: &'static [&'static str],
        limit: usize,
    ) -> &'static Sheet {
        Self::try_interned_class_tokens_in(sheets, tokens, limit)
            .unwrap_or(&Self::CLASS_POOL_OVERFLOW)
    }

    /// 按规范化（排序去重）token 集合查找或编译并驻留 Tailwind 下沉 class 样式表。
    ///
    /// 与 `Self::interned_lowered_class` 共用独立确定性池，与调用方自定义编译表严格隔离，
    /// 保证任意自定义 [`Self::try_intern_compiled_class`] 绝不会污染静态/动态 Tailwind 下沉结果。
    ///
    /// # Errors
    ///
    /// `compile()` 失败时返回 `Err(e)`；表池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时返回
    /// `Ok(Err(SheetInternError::Capacity { .. }))`。
    pub fn try_intern_lowered_class_with<E>(
        tokens: &[&str],
        compile: impl FnOnce() -> Result<CompiledSheet, E>,
    ) -> Result<Result<&'static Sheet, SheetInternError>, E> {
        Self::try_intern_class_in_pool(lowered_class_sheet_pool(), tokens, compile)
    }

    /// 按规范化（排序去重）token 集合查找或编译并驻留已编译 class 样式表。
    ///
    /// - 命中缓存时直接返回已有 `&'static Sheet`，不调用 `compile`；
    /// - 未命中时先释放表池锁再执行 `compile()`（避免与属性/值池嵌套加锁死锁）；
    /// - `compile()` 返回 `Err` 时对全局表池零写入；
    /// - `["flex", "p-4"]` 与 `["p-4", "flex"]` 命中同一 `&'static Sheet`（指针相等）；
    /// - 与 `Self::interned_lowered_class` / [`Self::try_intern_lowered_class_with`] 使用独立表池，
    ///   不会与 Tailwind 4.3.5 下沉表冲突。
    ///
    /// # Errors
    ///
    /// `compile()` 失败时返回 `Err(e)`；表池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时返回
    /// `Ok(Err(SheetInternError::Capacity { .. }))`。
    pub fn try_intern_compiled_class_with<E>(
        tokens: &[&str],
        compile: impl FnOnce() -> Result<CompiledSheet, E>,
    ) -> Result<Result<&'static Sheet, SheetInternError>, E> {
        Self::try_intern_class_in_pool(compiled_class_sheet_pool(), tokens, compile)
    }

    fn try_intern_class_in_pool<E>(
        pool: &'static RwLock<ClassSheetPool>,
        tokens: &[&str],
        compile: impl FnOnce() -> Result<CompiledSheet, E>,
    ) -> Result<Result<&'static Sheet, SheetInternError>, E> {
        Self::try_intern_class_in_pool_with_limit(pool, MAX_INTERNED_CLASS_SHEETS, tokens, compile)
    }

    pub(crate) fn try_intern_class_in_pool_with_limit<E>(
        pool: &RwLock<ClassSheetPool>,
        limit: usize,
        tokens: &[&str],
        compile: impl FnOnce() -> Result<CompiledSheet, E>,
    ) -> Result<Result<&'static Sheet, SheetInternError>, E> {
        let mut stack_buf = [""; 32];
        let mut heap_buf: Vec<&str> = Vec::new();
        let canonical: &[&str] = if tokens.len() <= stack_buf.len() {
            let n = tokens.len();
            stack_buf[..n].copy_from_slice(tokens);
            let slice = &mut stack_buf[..n];
            slice.sort_unstable();
            let dedup_len = dedup_sorted_str_slice(slice);
            &stack_buf[..dedup_len]
        } else {
            heap_buf.extend_from_slice(tokens);
            heap_buf.sort_unstable();
            heap_buf.dedup();
            heap_buf.as_slice()
        };
        let lookup_wrapped = BorrowedTokens(canonical);
        let lookup_key: &dyn TokenSliceKey = &lookup_wrapped;

        // 热路径只读快查，命中时零写锁竞争。
        {
            let state = pool.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(&sheet) = state.entries.get(lookup_key) {
                return Ok(Ok(sheet));
            }
        }

        // 未命中时对同一规范化 token key 做单飞（singleflight）串行化并按 `entries.len() + reserved`
        // 预占槽位，再释放表池锁执行 `compile()`：
        // - 避免跨 `compile()` 持锁引发锁序倒挂；
        // - 并发满池竞态绝不在失败前污染底层三张全局池；
        // - 同 key 跨线程并发只允许首个线程执行 `compile()`，其余线程等待结果复用，杜绝失败分支泄漏三池条目；
        // - 同线程同 key 重入（含 `A -> B -> A` 间接重入）直接返回 `SheetInternError::ReentrantCompile`，
        //   既绝不自等条件变量死锁，也绝不二次执行 `compile()` 泄漏三池条目；
        // - RAII 守卫保证 `compile()` 返回 `Err` 或 panic 时必定归还预留槽位并唤醒等待线程。
        let current_thread = std::thread::current().id();
        let key_owned: Vec<String> = canonical.iter().map(|s| (*s).to_owned()).collect();
        let mut reservation = loop {
            let wait_flight = {
                let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
                if let Some(&sheet) = state.entries.get(lookup_key) {
                    return Ok(Ok(sheet));
                }
                if let Some(flight) = state.in_flight.get(&key_owned) {
                    if flight.owner == current_thread {
                        return Ok(Err(SheetInternError::ReentrantCompile));
                    }
                    Some(Arc::clone(flight))
                } else {
                    if state.entries.len().saturating_add(state.reserved) >= limit {
                        return Ok(Err(SheetInternError::Capacity { limit }));
                    }
                    state.reserved += 1;
                    let flight = Arc::new(InFlightCompile::new(current_thread));
                    state
                        .in_flight
                        .insert(key_owned.clone(), Arc::clone(&flight));
                    break PoolReservationGuard {
                        pool,
                        key: key_owned,
                        flight,
                        active: true,
                    };
                }
            };
            if let Some(flight) = wait_flight {
                flight.wait();
            }
        };

        let compiled = compile()?;

        let sheet = {
            let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
            reservation.active = false;
            state.reserved = state.reserved.saturating_sub(1);
            state.in_flight.remove(&reservation.key);
            if let Some(&existing) = state.entries.get(lookup_key) {
                existing
            } else {
                let leaked_strs: Vec<&'static str> = canonical
                    .iter()
                    .map(|s| Box::leak((*s).to_owned().into_boxed_str()) as &'static str)
                    .collect();
                let leaked_tokens: &'static [&'static str] =
                    Box::leak(leaked_strs.into_boxed_slice());
                let leaked_compiled: &'static CompiledSheet = Box::leak(Box::new(compiled));
                let static_sheet: &'static Sheet = Box::leak(Box::new(Self {
                    source: SheetSource::CompiledClass {
                        tokens: leaked_tokens,
                        sheet: leaked_compiled,
                    },
                    hooks: &[],
                }));
                state
                    .entries
                    .insert(InternedTokens(leaked_tokens), static_sheet);
                static_sheet
            }
        };
        reservation.flight.finish();
        Ok(Ok(sheet))
    }

    /// 驻留一张携带规范化 token 列表的调用方自定义已编译 class 样式表。
    ///
    /// 与确定性 Tailwind 下沉池及按 token 去重的 [`Self::try_intern_compiled_class_with`]
    /// 隔离：仅当规范化 token 列表与底层 [`CompiledSheet`] 数据指针均相同时复用既有句柄，
    /// 不同内容的自定义样式表即使共享类名（如两个部件配方均含 `"card"`）也绝不互相覆盖或污染 Tailwind 池。
    ///
    /// # Errors
    ///
    /// 表池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时返回 [`SheetInternError::Capacity`]。
    pub fn try_intern_compiled_class(
        tokens: &[&str],
        sheet: CompiledSheet,
    ) -> Result<&'static Sheet, SheetInternError> {
        let mut canonical: Vec<String> = tokens.iter().map(|s| (*s).to_owned()).collect();
        canonical.sort_unstable();
        canonical.dedup();
        let data_ptr = std::sync::Arc::as_ptr(&sheet.data) as usize;

        let mut pool = direct_compiled_class_sheet_pool();
        if let Some(&existing) = pool.entries.get(&(canonical.clone(), data_ptr)) {
            return Ok(existing);
        }
        if pool.entries.len() >= MAX_INTERNED_CLASS_SHEETS {
            return Err(SheetInternError::Capacity {
                limit: MAX_INTERNED_CLASS_SHEETS,
            });
        }
        let leaked_strs: Vec<&'static str> = canonical
            .iter()
            .map(|s| Box::leak(s.clone().into_boxed_str()) as &'static str)
            .collect();
        let leaked_tokens: &'static [&'static str] = Box::leak(leaked_strs.into_boxed_slice());
        let leaked_compiled: &'static CompiledSheet = Box::leak(Box::new(sheet));
        let static_sheet: &'static Sheet = Box::leak(Box::new(Self {
            source: SheetSource::CompiledClass {
                tokens: leaked_tokens,
                sheet: leaked_compiled,
            },
            hooks: &[],
        }));
        pool.entries.insert((canonical, data_ptr), static_sheet);
        Ok(static_sheet)
    }

    /// 供 `view!` 宏展开经 `zenui-tailwind` 编译期下沉的 `class="..."` 使用的按 token 去重驻留入口。
    ///
    /// 与运行期 `DesignSystem::lower_candidates_with_defaults` 共用完全相同的
    /// [`LoweredSheetBuilder`] 与 [`CapabilityMatrix::CURRENT`] 管线，完整保留 Tailwind 下沉
    /// 选择器（`:is(.dark *)`、`group-hover:`、`[data-*]` 等）、`rule_order`、提升 `@property`
    /// 与最小主题默认值；运行期按规范化排序 token 集合仅构建一次。
    #[cfg(feature = "runtime-css")]
    pub fn interned_lowered_class(
        tokens: &'static [&'static str],
        rules: &'static [StaticLoweredRule],
        properties: &'static [StaticLoweredProperty],
        theme_defaults: &'static [(&'static str, &'static str)],
    ) -> &'static Sheet {
        Self::interned_lowered_class_with_keyframes(tokens, rules, properties, &[], theme_defaults)
    }

    /// 驻留带前端提升 `@keyframes` 定义的已下沉 class 样式表。
    #[cfg(feature = "runtime-css")]
    pub fn interned_lowered_class_with_keyframes(
        tokens: &'static [&'static str],
        rules: &'static [StaticLoweredRule],
        properties: &'static [StaticLoweredProperty],
        keyframes: &'static [StaticLoweredKeyframes],
        theme_defaults: &'static [(&'static str, &'static str)],
    ) -> &'static Sheet {
        let res = Self::try_intern_lowered_class_with(tokens, || {
            let mut builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
            for prop in properties {
                let descs: Vec<(String, String)> = prop
                    .descriptors
                    .iter()
                    .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                    .collect();
                builder.push_lowered_property(prop.name, &descs)?;
            }
            for kf in keyframes {
                let owned_decls: Vec<Vec<(String, String)>> = kf
                    .stops
                    .iter()
                    .map(|stop| {
                        stop.decls
                            .iter()
                            .map(|&(p, v)| (p.to_owned(), v.to_owned()))
                            .collect()
                    })
                    .collect();
                let stop_refs: Vec<super::sheet::LoweredKeyframeStop<'_>> = kf
                    .stops
                    .iter()
                    .zip(&owned_decls)
                    .map(|(stop, decls)| super::sheet::LoweredKeyframeStop {
                        offsets_bp: stop.offsets_bp,
                        decls: decls.as_slice(),
                    })
                    .collect();
                builder.push_lowered_keyframes(kf.name, &stop_refs)?;
            }
            for rule in rules {
                let at_rules: Vec<(String, String)> = rule
                    .at_rules
                    .iter()
                    .map(|&(n, p)| (n.to_owned(), p.to_owned()))
                    .collect();
                let decls: Vec<(String, String, bool)> = rule
                    .decls
                    .iter()
                    .map(|&(p, v, imp)| (p.to_owned(), v.to_owned(), imp))
                    .collect();
                builder.push_lowered_rule(
                    rule.rule_order,
                    rule.selector,
                    &at_rules,
                    &decls,
                    rule.label,
                )?;
            }
            let compiled = builder.finish()?;
            if theme_defaults.is_empty() {
                Ok(compiled)
            } else {
                compiled.with_theme_defaults(theme_defaults)
            }
        });
        match res {
            Ok(Ok(sheet)) => sheet,
            Ok(Err(_)) | Err(_) => &Self::CLASS_POOL_OVERFLOW,
        }
    }

    /// 供 `view!` / `recipe!` 宏展开编译期 `ZCS1` 二进制载荷使用的按规范化 token 与载荷字节内容去重驻留入口。
    ///
    /// 使用独立于确定性 Tailwind 下沉池（`Self::interned_lowered_class` /
    /// [`Self::try_intern_lowered_class_with`]）的内容寻址驻留池：
    /// - 跨 crate 相同规范化 token 集合与相同 `ZCS1` 字节内容复用同一 `&'static Sheet`；
    /// - 不同载荷字节即使携带相同 token 集合也绝不互相覆盖，且绝不污染确定性 Tailwind 下沉池；
    /// - 首次命中经 Phase 1 `CapabilityMatrix::CURRENT` 单源门禁核验后原子水合，失败返回专用的
    ///   无效载荷哨兵（不会伪装成池容量满载）。
    #[cfg(feature = "runtime-css")]
    pub fn interned_compiled_blob(
        tokens: &'static [&'static str],
        blob: &'static [u8],
    ) -> &'static Sheet {
        let mut stack_buf = [""; 32];
        let mut heap_buf: Vec<&str> = Vec::new();
        let canonical: &[&str] = if tokens.len() <= stack_buf.len() {
            let n = tokens.len();
            stack_buf[..n].copy_from_slice(tokens);
            let slice = &mut stack_buf[..n];
            slice.sort_unstable();
            let dedup_len = dedup_sorted_str_slice(slice);
            &stack_buf[..dedup_len]
        } else {
            heap_buf.extend_from_slice(tokens);
            heap_buf.sort_unstable();
            heap_buf.dedup();
            heap_buf.as_slice()
        };
        let lookup_wrapped = BorrowedBlobKey(canonical, blob);
        let lookup_key: &dyn BlobKey = &lookup_wrapped;
        let pool = compiled_blob_class_sheet_pool();
        {
            let state = pool.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(&sheet) = state.entries.get(lookup_key) {
                return sheet;
            }
        }
        let current_thread = std::thread::current().id();
        let flight_key = (
            canonical
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
            blob,
        );
        let mut reservation = loop {
            let wait_flight = {
                let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
                if let Some(&sheet) = state.entries.get(lookup_key) {
                    return sheet;
                }
                if let Some(flight) = state.in_flight.get(&flight_key) {
                    if flight.owner == current_thread {
                        return &Self::CLASS_POOL_OVERFLOW;
                    }
                    Some(Arc::clone(flight))
                } else {
                    if state.entries.len().saturating_add(state.reserved)
                        >= MAX_INTERNED_CLASS_SHEETS
                    {
                        return &Self::CLASS_POOL_OVERFLOW;
                    }
                    state.reserved += 1;
                    let flight = Arc::new(InFlightCompile::new(current_thread));
                    state
                        .in_flight
                        .insert(flight_key.clone(), Arc::clone(&flight));
                    break BlobReservationGuard {
                        pool,
                        key: flight_key,
                        flight,
                        active: true,
                    };
                }
            };
            if let Some(flight) = wait_flight {
                flight.wait();
            }
        };

        let Ok(compiled) = super::blob_decode::decode_compiled_sheet_with_mode(
            blob,
            super::capability::SelectorCheckMode::Lowered,
            true,
        ) else {
            return &Self::INVALID_COMPILED_BLOB;
        };

        let sheet = {
            let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
            reservation.active = false;
            state.reserved = state.reserved.saturating_sub(1);
            state.in_flight.remove(&reservation.key);
            if let Some(&existing) = state.entries.get(lookup_key) {
                existing
            } else {
                let leaked_strs: Vec<&'static str> = canonical
                    .iter()
                    .map(|s| Box::leak((*s).to_owned().into_boxed_str()) as &'static str)
                    .collect();
                let leaked_tokens: &'static [&'static str] =
                    Box::leak(leaked_strs.into_boxed_slice());
                let leaked_compiled: &'static CompiledSheet = Box::leak(Box::new(compiled));
                let static_sheet: &'static Sheet = Box::leak(Box::new(Self {
                    source: SheetSource::CompiledClass {
                        tokens: leaked_tokens,
                        sheet: leaked_compiled,
                    },
                    hooks: &[],
                }));
                state
                    .entries
                    .insert(InternedBlobKey(leaked_tokens, blob), static_sheet);
                static_sheet
            }
        };
        reservation.flight.finish();
        sheet
    }

    /// 供 `view!` / `recipe!` 宏展开编译期类型化静态 IR（[`super::static_ir::StaticSheet`]）
    /// 使用的按规范化 token 与静态表内容去重驻留入口（零解析、零 `zenui-css-value-parse`）。
    #[doc(hidden)]
    pub fn interned_static_sheet(
        tokens: &'static [&'static str],
        static_sheet: &'static super::static_ir::StaticSheet,
    ) -> &'static Sheet {
        let mut stack_buf = [""; 32];
        let mut heap_buf: Vec<&str> = Vec::new();
        let canonical: &[&str] = if tokens.len() <= stack_buf.len() {
            let n = tokens.len();
            stack_buf[..n].copy_from_slice(tokens);
            let slice = &mut stack_buf[..n];
            slice.sort_unstable();
            let dedup_len = dedup_sorted_str_slice(slice);
            &stack_buf[..dedup_len]
        } else {
            heap_buf.extend_from_slice(tokens);
            heap_buf.sort_unstable();
            heap_buf.dedup();
            heap_buf.as_slice()
        };
        let lookup_wrapped = BorrowedStaticKey(canonical, static_sheet);
        let lookup_key: &dyn StaticSheetKey = &lookup_wrapped;
        let pool = compiled_static_class_sheet_pool();
        {
            let state = pool.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(&sheet) = state.entries.get(lookup_key) {
                return sheet;
            }
        }
        let current_thread = std::thread::current().id();
        let flight_key = (
            canonical
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
            static_sheet,
        );
        let mut reservation = loop {
            let wait_flight = {
                let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
                if let Some(&sheet) = state.entries.get(lookup_key) {
                    return sheet;
                }
                if let Some(flight) = state.in_flight.get(&flight_key) {
                    if flight.owner == current_thread {
                        return &Self::CLASS_POOL_OVERFLOW;
                    }
                    Some(Arc::clone(flight))
                } else {
                    if state.entries.len().saturating_add(state.reserved)
                        >= MAX_INTERNED_CLASS_SHEETS
                    {
                        return &Self::CLASS_POOL_OVERFLOW;
                    }
                    state.reserved += 1;
                    let flight = Arc::new(InFlightCompile::new(current_thread));
                    state
                        .in_flight
                        .insert(flight_key.clone(), Arc::clone(&flight));
                    break StaticReservationGuard {
                        pool,
                        key: flight_key,
                        flight,
                        active: true,
                    };
                }
            };
            if let Some(flight) = wait_flight {
                flight.wait();
            }
        };

        let Ok(compiled) = super::static_ir_hydrate::hydrate_static_sheet(
            static_sheet,
            super::capability::SelectorCheckMode::Lowered,
        ) else {
            return &Self::INVALID_COMPILED_BLOB;
        };

        let sheet = {
            let mut state = pool.write().unwrap_or_else(PoisonError::into_inner);
            reservation.active = false;
            state.reserved = state.reserved.saturating_sub(1);
            state.in_flight.remove(&reservation.key);
            if let Some(&existing) = state.entries.get(lookup_key) {
                existing
            } else {
                let leaked_strs: Vec<&'static str> = canonical
                    .iter()
                    .map(|s| Box::leak((*s).to_owned().into_boxed_str()) as &'static str)
                    .collect();
                let leaked_tokens: &'static [&'static str] =
                    Box::leak(leaked_strs.into_boxed_slice());
                let leaked_compiled: &'static CompiledSheet = Box::leak(Box::new(compiled));
                let static_ref: &'static Sheet = Box::leak(Box::new(Self {
                    source: SheetSource::CompiledClass {
                        tokens: leaked_tokens,
                        sheet: leaked_compiled,
                    },
                    hooks: &[],
                }));
                state
                    .entries
                    .insert(InternedStaticKey(leaked_tokens, static_sheet), static_ref);
                static_ref
            }
        };
        reservation.flight.finish();
        sheet
    }

    /// 将一张已编译样式表驻留到有界池中，供 [`super::ComposeInput`] 以 [`SheetRef`] 持有。
    ///
    /// 每次调用均在静态有界池中分配一个新槽位而不按内容去重；调用方应对同一份
    /// [`CompiledSheet`] 只驻留一次并复用返回的 `&'static Sheet`。
    ///
    /// # Errors
    ///
    /// 池容量达到 [`MAX_INTERNED_COMPILED_SHEETS`] 时返回 [`SheetInternError::Capacity`]。
    pub fn try_intern_compiled(sheet: CompiledSheet) -> Result<&'static Sheet, SheetInternError> {
        let mut pool = compiled_sheet_pool();
        if pool.count >= MAX_INTERNED_COMPILED_SHEETS {
            return Err(SheetInternError::Capacity {
                limit: MAX_INTERNED_COMPILED_SHEETS,
            });
        }
        pool.count += 1;
        drop(pool);
        let leaked_compiled: &'static CompiledSheet = Box::leak(Box::new(sheet));
        let static_sheet: &'static Sheet = Box::leak(Box::new(Self {
            source: SheetSource::Compiled(leaked_compiled),
            hooks: &[],
        }));
        Ok(static_sheet)
    }

    /// 按借用获取本表承载的 `&'static CompiledSheet`（热路径零锁、零 `Arc` 克隆）。
    ///
    /// 对于 `scope_css` 作用域表，首次访问时按 [`super::CapabilityMatrix::CURRENT`] 编译并缓存；
    /// 若需区分编译错误，请调用 [`Self::try_compiled_ref`]。
    pub fn compiled_ref(&self) -> Option<&'static CompiledSheet> {
        self.try_compiled_ref().ok().flatten()
    }

    /// 按借用获取本表承载的 `&'static CompiledSheet`，显式暴露 `scope_css` 懒编译错误。
    ///
    /// # Errors
    ///
    /// `scope_css` 携带的 CSS 文本解析或能力校验失败时返回 [`SheetParseError`]。
    pub fn try_compiled_ref(&self) -> Result<Option<&'static CompiledSheet>, SheetParseError> {
        match self.source {
            SheetSource::Compiled(sheet) | SheetSource::CompiledClass { sheet, .. } => {
                Ok(Some(sheet))
            }
            SheetSource::Scope {
                static_sheet: Some(ir),
                compiled: Some(slot),
                ..
            } => {
                if let Some(sheet) = slot.get() {
                    return Ok(Some(sheet));
                }
                let decoded = super::static_ir_hydrate::hydrate_static_sheet(
                    ir,
                    super::capability::SelectorCheckMode::Strict,
                )?;
                Ok(Some(slot.get_or_init(|| decoded)))
            }
            #[cfg(feature = "runtime-css")]
            SheetSource::Scope {
                blob: Some(blob),
                compiled: Some(slot),
                ..
            } => {
                if let Some(sheet) = slot.get() {
                    return Ok(Some(sheet));
                }
                let decoded = super::blob_decode::decode_compiled_sheet_with_mode(
                    blob,
                    super::capability::SelectorCheckMode::Strict,
                    true,
                )?;
                Ok(Some(slot.get_or_init(|| decoded)))
            }
            #[cfg(not(feature = "runtime-css"))]
            SheetSource::Scope { blob: Some(_), .. } => Err(SheetParseError::UnsupportedInput(
                "decoding legacy `ZCS1` scope blobs requires the `runtime-css` feature",
            )),
            #[cfg(feature = "runtime-css")]
            SheetSource::Scope {
                css: Some(css),
                compiled: Some(slot),
                ..
            } => {
                if let Some(sheet) = slot.get() {
                    return Ok(Some(sheet));
                }
                let parsed = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)?;
                Ok(Some(slot.get_or_init(|| parsed)))
            }
            #[cfg(not(feature = "runtime-css"))]
            SheetSource::Scope { css: Some(_), .. } => Err(SheetParseError::UnsupportedInput(
                "runtime `scope_css` parsing requires the `runtime-css` feature",
            )),
            SheetSource::InvalidCompiledBlob => Err(SheetParseError::Parse(
                "compiled style blob failed decode or capability verification".to_owned(),
            )),
            SheetSource::Empty
            | SheetSource::Scope { .. }
            | SheetSource::ClassTokens(_)
            | SheetSource::ClassPoolOverflow => Ok(None),
        }
    }

    /// 若本表承载已编译规则表，按 `Arc` 克隆引用计数返回（不复制规则数组）。
    pub fn compiled(&self) -> Option<CompiledSheet> {
        self.compiled_ref().cloned()
    }

    /// 表是否声明了这个 class hook（可在 `const` 上下文调用）。
    pub const fn declares_hook(&self, name: &str) -> bool {
        let mut index = 0;
        while index < self.hooks.len() {
            if same_text(self.hooks[index], name) {
                return true;
            }
            index += 1;
        }
        false
    }

    /// 运行时检查表（含已编译样式表）是否声明了指定 class hook。
    pub fn declares_hook_runtime(&self, name: &str) -> bool {
        if self.declares_hook(name) {
            return true;
        }
        // `EMPTY` / `scope` / `scope_css` 已在编译期提取完备 `hooks` 切片，未命中时不触发懒编译。
        if matches!(self.source, SheetSource::Empty | SheetSource::Scope { .. }) {
            return false;
        }
        self.compiled_ref()
            .is_some_and(|compiled| compiled.declares_hook(name))
    }

    /// 表声明的静态 class hook。
    pub const fn hooks(&self) -> &'static [&'static str] {
        self.hooks
    }

    /// 是否是 `css!` 作用域表（含 [`Sheet::EMPTY`]）。
    pub const fn is_scope(&self) -> bool {
        matches!(self.source, SheetSource::Empty | SheetSource::Scope { .. })
    }

    /// 是否承载已编译 CSS 规则（含 `Compiled`、`CompiledClass` 与带 CSS/载荷体的 `scope_*`）。
    pub const fn is_compiled(&self) -> bool {
        matches!(
            self.source,
            SheetSource::Compiled(_)
                | SheetSource::CompiledClass { .. }
                | SheetSource::Scope {
                    css: Some(_),
                    compiled: Some(_),
                    ..
                }
                | SheetSource::Scope {
                    blob: Some(_),
                    compiled: Some(_),
                    ..
                }
                | SheetSource::Scope {
                    static_sheet: Some(_),
                    compiled: Some(_),
                    ..
                }
        )
    }

    /// 是否因 class token 驻留池达到容量上限而处于溢出哨兵状态。
    ///
    /// 返回 `true` 的表不会静默生效，在 [`super::Compose::run`] 与
    /// [`super::StyleSet::try_intern`] 中均会被显式拒绝。
    pub const fn is_capacity_exceeded(&self) -> bool {
        matches!(self.source, SheetSource::ClassPoolOverflow)
    }

    /// 是否因编译期 `ZCS1` 载荷解码或能力核验失败而处于错误哨兵状态。
    pub const fn is_invalid_compiled_blob(&self) -> bool {
        matches!(self.source, SheetSource::InvalidCompiledBlob)
    }

    /// class 属性表的规范化 token 列表；作用域表、独立已编译规则表与错误哨兵返回 `None`。
    pub const fn tokens(&self) -> Option<&'static [&'static str]> {
        match self.source {
            SheetSource::ClassTokens(tokens) | SheetSource::CompiledClass { tokens, .. } => {
                Some(tokens)
            }
            SheetSource::Empty
            | SheetSource::Scope { .. }
            | SheetSource::Compiled(_)
            | SheetSource::ClassPoolOverflow
            | SheetSource::InvalidCompiledBlob => None,
        }
    }
}

const fn same_text(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

static CLASS_SHEETS: OnceLock<Mutex<HashMap<Vec<&'static str>, &'static Sheet>>> = OnceLock::new();

fn class_sheet_interner()
-> std::sync::MutexGuard<'static, HashMap<Vec<&'static str>, &'static Sheet>> {
    CLASS_SHEETS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

trait TokenSliceKey {
    fn as_slice(&self) -> &[&str];
}

struct BorrowedTokens<'a>(&'a [&'a str]);

impl TokenSliceKey for BorrowedTokens<'_> {
    #[inline]
    fn as_slice(&self) -> &[&str] {
        self.0
    }
}

#[derive(Clone, Copy)]
struct InternedTokens(&'static [&'static str]);

impl TokenSliceKey for InternedTokens {
    #[inline]
    fn as_slice(&self) -> &[&str] {
        self.0
    }
}

impl<'a> Borrow<dyn TokenSliceKey + 'a> for InternedTokens {
    #[inline]
    fn borrow(&self) -> &(dyn TokenSliceKey + 'a) {
        self
    }
}

impl PartialEq for dyn TokenSliceKey + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for dyn TokenSliceKey + '_ {}

impl Hash for dyn TokenSliceKey + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl PartialEq for InternedTokens {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for InternedTokens {}

impl Hash for InternedTokens {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

fn dedup_sorted_str_slice(slice: &mut [&str]) -> usize {
    if slice.is_empty() {
        return 0;
    }
    let mut write = 1;
    for read in 1..slice.len() {
        if slice[read] != slice[write - 1] {
            slice[write] = slice[read];
            write += 1;
        }
    }
    write
}

#[derive(Default)]
pub(crate) struct ClassSheetPool {
    entries: HashMap<InternedTokens, &'static Sheet>,
    in_flight: HashMap<Vec<String>, Arc<InFlightCompile>>,
    reserved: usize,
}

#[cfg(all(test, feature = "runtime-css"))]
impl ClassSheetPool {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn reserved(&self) -> usize {
        self.reserved
    }
}

struct PoolReservationGuard<'a> {
    pool: &'a RwLock<ClassSheetPool>,
    key: Vec<String>,
    flight: Arc<InFlightCompile>,
    active: bool,
}

impl Drop for PoolReservationGuard<'_> {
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

static LOWERED_CLASS_SHEETS: OnceLock<RwLock<ClassSheetPool>> = OnceLock::new();

fn lowered_class_sheet_pool() -> &'static RwLock<ClassSheetPool> {
    LOWERED_CLASS_SHEETS.get_or_init(|| RwLock::new(ClassSheetPool::default()))
}

static COMPILED_CLASS_SHEETS: OnceLock<RwLock<ClassSheetPool>> = OnceLock::new();

fn compiled_class_sheet_pool() -> &'static RwLock<ClassSheetPool> {
    COMPILED_CLASS_SHEETS.get_or_init(|| RwLock::new(ClassSheetPool::default()))
}

struct DirectCompiledClassPool {
    entries: HashMap<(Vec<String>, usize), &'static Sheet>,
}

static DIRECT_COMPILED_CLASS_SHEETS: OnceLock<Mutex<DirectCompiledClassPool>> = OnceLock::new();

fn direct_compiled_class_sheet_pool() -> std::sync::MutexGuard<'static, DirectCompiledClassPool> {
    DIRECT_COMPILED_CLASS_SHEETS
        .get_or_init(|| {
            Mutex::new(DirectCompiledClassPool {
                entries: HashMap::new(),
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

struct CompiledSheetPool {
    count: usize,
}

static COMPILED_SHEETS: OnceLock<Mutex<CompiledSheetPool>> = OnceLock::new();

fn compiled_sheet_pool() -> std::sync::MutexGuard<'static, CompiledSheetPool> {
    COMPILED_SHEETS
        .get_or_init(|| Mutex::new(CompiledSheetPool { count: 0 }))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 全工作区唯一规范空样式表静态槽，杜绝跨 crate `const` 提升地址漂移。
static EMPTY_SHEET: Sheet = Sheet::EMPTY;

/// 指向一个 `static` sheet 的句柄（`Copy + Eq + Hash`，按规范地址比较；空表跨 crate 等价）。
#[derive(Clone, Copy)]
pub struct SheetRef(&'static Sheet);

impl SheetRef {
    /// 空样式表静态句柄（等价于 `SheetRef::new(&Sheet::EMPTY)`，跨 crate 比较恒相等）。
    pub const EMPTY: Self = Self::new(&EMPTY_SHEET);

    /// 引用一张 `static` sheet。
    pub const fn new(sheet: &'static Sheet) -> Self {
        Self(sheet)
    }

    /// 被引用的 sheet。
    pub const fn sheet(self) -> &'static Sheet {
        self.0
    }

    /// 是否为空样式表句柄（不依赖跨 crate `const` 提升指针地址一致性）。
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub(super) const fn canonical_ptr(self) -> *const Sheet {
        if self.0.is_empty() {
            std::ptr::from_ref(&EMPTY_SHEET)
        } else {
            std::ptr::from_ref(self.0)
        }
    }
}

impl PartialEq for SheetRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.canonical_ptr(), other.canonical_ptr())
    }
}

impl Eq for SheetRef {}

impl Hash for SheetRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canonical_ptr().hash(state);
    }
}

impl fmt::Debug for SheetRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("SheetRef")
            .field(&self.canonical_ptr())
            .finish()
    }
}

/// 零全局驻留的借用样式分层视图，供 [`super::Resolve::resolve_layers`] 直接消费。
#[derive(Clone, Copy, Debug, Default)]
pub struct StyleLayers<'a> {
    /// `base` 原点样式表列表。
    pub base: &'a [&'a CompiledSheet],
    /// `components` 原点样式表列表（部件配方在前，子作用域次之，父作用域在后）。
    pub components: &'a [&'a CompiledSheet],
    /// `utilities` 原点样式表列表。
    pub utilities: &'a [&'a CompiledSheet],
    /// `inline` 原点声明列表。
    pub inline: &'a [InlineDecl],
}

impl<'a> StyleLayers<'a> {
    /// 空分层输入。
    pub const EMPTY: Self = Self {
        base: &[],
        components: &[],
        utilities: &[],
        inline: &[],
    };
}
