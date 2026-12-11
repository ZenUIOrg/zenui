//! 样式引擎的阶段与原点契约。
//!
//! 一次样式计算切成四个阶段，阶段之间只经各自的输入与输出类型通信：
//!
//! | 阶段 | 输入 | 输出 | 读取的外部状态 |
//! | --- | --- | --- | --- |
//! | [`Parse`] | [`ParseInput`] | [`Sheet`] | [`ReadsNothing`] |
//! | [`Compose`] | [`ComposeInput`] | [`StyleSet`] | [`ReadsNothing`] |
//! | [`Resolve`] | [`ResolveInput`] | [`ComputedStyle`] | [`ReadsThemeAndEnvironment`] |
//! | [`Animate`] | [`AnimateInput`] | [`ComputedStyle`] | [`ReadsClock`] |
//!
//! 级联键的第一项是原点与重要性：[`Origin::precedence`] 给出全部（原点，
//! 重要性）组合从低到高的名次。compose 不合并声明：部件配方与作用域表留在
//! components 原点，调用方 class 留在 utilities 原点，inline 声明留在 inline
//! 原点，胜者由 resolve 按级联键顺序遍历决定。
//!
//! 本模块同时提供紧凑 `Copy + Eq` 声明表示（[`PropertyId`]、[`Value`]、[`Decl`]）
//! 以及声明式能力矩阵（[`CapabilityMatrix`]），把「全量级联语料核对」与「当前
//! 生产渲染器准入」清晰隔开。

pub mod capability;
mod capability_calc;
mod capability_color;
mod capability_conditions;
mod capability_images;
mod capability_motion;
mod capability_paint;
mod capability_values;
pub mod property;
pub mod value;

pub use capability::{CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus};
pub use property::{
    CustomPropId, InternCapacityError, PropertyId, PropertyInternError, StandardProperty,
};
pub use value::{
    CascadeSystemColor, CascadeWideKeyword, CompactColor, CompactUnit, Decl, DeclInternError,
    DeclParseError, F32Bits, NamedColorId, Value, ValuePoolId,
};

use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::{Property, StyleValue};

/// 级联原点。
///
/// 原点之间没有派生的先后；级联里的次序只由 [`Origin::precedence`] 给出，
/// 因为它随重要性变化。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// 元素种类基底与 preflight 子集。
    Base,
    /// 部件配方与 `css!` 作用域表。
    Components,
    /// 调用方 class。
    Utilities,
    /// 元素上的 inline 声明。
    Inline,
}

/// 声明的重要性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Importance {
    /// 普通声明。
    Normal,
    /// `!important` 声明。
    Important,
}

impl Origin {
    /// 同一重要性内的层序，从低到高。
    ///
    /// normal 是 base < components < utilities < inline；important 反转层序：
    /// utilities < components < base < inline，inline 的 important 仍在最上层。
    pub const fn layer_rank(self, importance: Importance) -> u8 {
        match (self, importance) {
            (Self::Base, Importance::Normal) => 0,
            (Self::Components, Importance::Normal) => 1,
            (Self::Utilities, Importance::Normal) => 2,
            (Self::Inline, Importance::Normal) => 3,
            (Self::Utilities, Importance::Important) => 0,
            (Self::Components, Importance::Important) => 1,
            (Self::Base, Importance::Important) => 2,
            (Self::Inline, Importance::Important) => 3,
        }
    }

    /// （原点，重要性）在级联键里的名次，从低到高；八个组合互不相同。
    ///
    /// 全部 normal 声明低于全部 important 声明；important 声明之间按反转后的
    /// 层序排列，inline 的 important 最高。
    pub const fn precedence(self, importance: Importance) -> u8 {
        match importance {
            Importance::Normal => self.layer_rank(importance),
            Importance::Important => 4 + self.layer_rank(importance),
        }
    }
}

/// 阶段不读取任何外部状态。
pub struct ReadsNothing;

/// 阶段读取主题与环境。
pub struct ReadsThemeAndEnvironment;

/// 阶段只读取时钟。
pub struct ReadsClock;

mod sealed {
    /// 阶段trait 的封闭标记；阶段集合固定为四个。
    pub trait Sealed {}
}

/// 样式引擎的四个阶段之一。
///
/// trait 把每个阶段的输入、输出与读取的外部状态绑在一起；读取的外部状态是
/// 关联类型 [`Stage::Reads`]，只取三个标记类型之一。阶段集合封闭，下游不能
/// 新增阶段。
pub trait Stage: sealed::Sealed {
    /// 阶段的输入。
    type Input<'a>;
    /// 阶段的输出。
    type Output;
    /// 阶段读取的外部状态：[`ReadsNothing`]、[`ReadsThemeAndEnvironment`] 或
    /// [`ReadsClock`]。
    type Reads;
}

/// parse 阶段：把 class 字符串、`style` 文本与 `css!` 块解析成 sheet。
pub struct Parse;

/// compose 阶段：把部件配方、调用方 class、作用域表与 inline 声明按原点分层。
pub struct Compose;

/// resolve 阶段：读主题与环境，产出计算样式。
pub struct Resolve;

/// animate 阶段：按时钟在相邻两个计算样式之间插值。
pub struct Animate;

impl sealed::Sealed for Parse {}
impl sealed::Sealed for Compose {}
impl sealed::Sealed for Resolve {}
impl sealed::Sealed for Animate {}

impl Stage for Parse {
    type Input<'a> = ParseInput<'a>;
    type Output = Sheet;
    type Reads = ReadsNothing;
}

impl Stage for Compose {
    type Input<'a> = ComposeInput;
    type Output = StyleSet;
    type Reads = ReadsNothing;
}

impl Stage for Resolve {
    type Input<'a> = ResolveInput<'a>;
    type Output = ComputedStyle;
    type Reads = ReadsThemeAndEnvironment;
}

impl Stage for Animate {
    type Input<'a> = AnimateInput<'a>;
    type Output = ComputedStyle;
    type Reads = ReadsClock;
}

/// parse 阶段的输入：class 字符串、`style` 文本或 `css!` 块。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseInput<'a> {
    /// 一个 class 属性里的 token。
    ClassTokens(&'a [&'a str]),
    /// `style="…"` 的 CSS 声明文本。
    StyleText(&'a str),
    /// `css!` 块的 CSS 文本。
    ScopeText(&'a str),
}

/// 一张样式表：parse 阶段的输出，compose 阶段的输入之一。
///
/// S01 PR 1 阶段统一解析器（`zenui-css`）与紧凑声明模型（`Decl`/`Value`）已就绪；
/// 现有 `view!`/`css!` 宏尚未切换过来，因此 `Sheet` 仍暂存来源与 `css!` 声明的
/// class hook，待 S01 后续 `resolve` 与宏切换 PR 将已排序的 `Rule` 列表接入此处。
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    source: SheetSource,
    hooks: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
enum SheetSource {
    /// `css!` 作用域表。
    Scope,
    /// 一个 class 属性里的 token。
    ClassTokens(&'static [&'static str]),
}

impl Sheet {
    /// 不声明任何 hook 的作用域表。
    pub const EMPTY: Self = Self::scope(&[]);

    /// `css!` 作用域表；`hooks` 是它的选择器声明的 class hook。
    pub const fn scope(hooks: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::Scope,
            hooks,
        }
    }

    /// 一个 class 属性的 token 表。
    ///
    /// 只给 crate 内部用：公开的入口是 [`Sheet::interned_class_tokens`]。内容相同
    /// 的 token 表必须驻留成同一张，[`SheetRef`] 按地址比较时才会相等。
    pub(crate) const fn class_tokens(tokens: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::ClassTokens(tokens),
            hooks: &[],
        }
    }

    /// 按内容驻留的 class token 表：token 列表相同的表得到同一张 `&'static Sheet`。
    ///
    /// `view!` 用它给带 class 的节点取表：同一个字面量列表在不同节点、不同组件
    /// 实例里是同一张表，[`SheetRef`] 按地址比较时才会相等。作用域表不走这里，
    /// 它们的身份是各自的 `static`。
    ///
    /// 两个当前的限制：驻留按书写顺序比较，`flex p-4` 与 `p-4 flex` 是两张不同的
    /// 表，步骤 1 的规范化会消除这个差别；驻留表在进程内一直存活，不回收。
    pub fn interned_class_tokens(tokens: &'static [&'static str]) -> &'static Sheet {
        static SHEETS: OnceLock<Mutex<HashMap<Vec<&'static str>, &'static Sheet>>> =
            OnceLock::new();
        let mut sheets = SHEETS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(sheet) = sheets.get(tokens) {
            return sheet;
        }
        let sheet: &'static Sheet = Box::leak(Box::new(Self::class_tokens(tokens)));
        sheets.insert(tokens.to_vec(), sheet);
        sheet
    }

    /// 表是否声明了这个 class hook。
    ///
    /// `view!` 在 const 上下文里调用它，为非工具类 token 生成展开期断言。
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

    /// 表声明的 class hook。
    pub const fn hooks(&self) -> &'static [&'static str] {
        self.hooks
    }

    /// 是否是 `css!` 作用域表。
    pub const fn is_scope(&self) -> bool {
        matches!(self.source, SheetSource::Scope)
    }

    /// class 属性表的 token；作用域表返回 `None`。
    pub const fn tokens(&self) -> Option<&'static [&'static str]> {
        match self.source {
            SheetSource::Scope => None,
            SheetSource::ClassTokens(tokens) => Some(tokens),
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

/// 指向一个 `static` sheet 的句柄。
///
/// 句柄按被引用表的地址比较与哈希：两张 hook 列表相同的表仍是两张表，
/// compose 不合并它们。规则解析落地后，表的身份来自解析后的内容。
#[derive(Clone, Copy)]
pub struct SheetRef(&'static Sheet);

impl SheetRef {
    /// 引用一张 `static` sheet。
    pub const fn new(sheet: &'static Sheet) -> Self {
        Self(sheet)
    }

    /// 被引用的 sheet。
    pub const fn sheet(self) -> &'static Sheet {
        self.0
    }
}

impl PartialEq for SheetRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for SheetRef {}

impl Hash for SheetRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.0 as *const Sheet).hash(state);
    }
}

impl fmt::Debug for SheetRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("SheetRef")
            .field(&(self.0 as *const Sheet))
            .finish()
    }
}

/// inline 原点的一条声明。
///
/// S01 PR 1 阶段仍保留类型化 `Property`/`StyleValue` 入口；待 S01 后续 `resolve` 与
/// 作者面切换 PR 接入 `zenui-css::parse_inline_style` 后，`style="…"` 文本将直接产出
/// 统一的 [`Decl`] 声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InlineDecl {
    property: Property,
    value: StyleValue,
}

impl InlineDecl {
    /// 一条 inline 声明。
    pub const fn new(property: Property, value: StyleValue) -> Self {
        Self { property, value }
    }

    /// 声明的属性。
    pub const fn property(self) -> Property {
        self.property
    }

    /// 声明的取值。
    pub const fn value(self) -> StyleValue {
        self.value
    }
}

/// compose 阶段的输入：部件配方、调用方 class、作用域表与 inline 声明。
///
/// 四类输入各归各的原点，compose 只分层，不合并。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposeInput {
    recipe: Vec<SheetRef>,
    scope: Vec<SheetRef>,
    caller: Vec<SheetRef>,
    inline: Vec<InlineDecl>,
}

impl ComposeInput {
    /// 没有任何输入；等价于 [`StyleSet::EMPTY`] 的内容。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一张部件配方；它落在 components 原点。
    #[must_use]
    pub fn with_recipe(mut self, sheet: &'static Sheet) -> Self {
        self.recipe.push(SheetRef::new(sheet));
        self
    }

    /// 追加一张作用域表；它落在 components 原点、配方之后。
    #[must_use]
    pub fn with_scope(mut self, sheet: &'static Sheet) -> Self {
        self.scope.push(SheetRef::new(sheet));
        self
    }

    /// 追加一张调用方 class 表；它落在 utilities 原点。
    #[must_use]
    pub fn with_caller(mut self, sheet: &'static Sheet) -> Self {
        self.caller.push(SheetRef::new(sheet));
        self
    }

    /// 追加一条 inline 声明。
    #[must_use]
    pub fn with_inline(mut self, declaration: InlineDecl) -> Self {
        self.inline.push(declaration);
        self
    }

    /// 追加一张作用域表；[`crate::cascade`] 的作用域传播用它给已建好的元素
    /// 补上外层作用域。
    pub fn push_scope(&mut self, sheet: SheetRef) {
        self.scope.push(sheet);
    }

    /// 追加一张调用方 class 表。
    pub fn push_caller(&mut self, sheet: SheetRef) {
        self.caller.push(sheet);
    }

    /// 部件配方，按追加顺序。
    pub fn recipes(&self) -> &[SheetRef] {
        &self.recipe
    }

    /// 作用域表，按追加顺序。
    pub fn scopes(&self) -> &[SheetRef] {
        &self.scope
    }

    /// 调用方 class 表，按追加顺序。
    pub fn callers(&self) -> &[SheetRef] {
        &self.caller
    }

    /// inline 声明，按追加顺序。
    pub fn inline(&self) -> &[InlineDecl] {
        &self.inline
    }

    /// 按原点分层：配方与作用域表进 components，调用方 class 进 utilities，
    /// inline 声明进 inline。
    pub fn into_parts(self) -> StyleSetParts {
        let Self {
            recipe,
            scope,
            caller,
            inline,
        } = self;
        StyleSetParts {
            base: Vec::new(),
            components: recipe.into_iter().chain(scope).collect(),
            utilities: caller,
            inline,
        }
    }
}

impl Compose {
    /// 按原点分层并驻留成 [`StyleSet`]。
    pub fn run(input: ComposeInput) -> StyleSet {
        StyleSet::intern(input.into_parts())
    }
}

/// [`StyleSet`] 的内容：按原点分层的有序 sheet 列表加 inline 声明。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StyleSetParts {
    base: Vec<SheetRef>,
    components: Vec<SheetRef>,
    utilities: Vec<SheetRef>,
    inline: Vec<InlineDecl>,
}

impl StyleSetParts {
    /// 没有任何 sheet 与声明。
    pub fn new() -> Self {
        Self::default()
    }

    /// base 原点的 sheet。
    pub fn base(&self) -> &[SheetRef] {
        &self.base
    }

    /// components 原点的 sheet：部件配方在前，作用域表在后。
    pub fn components(&self) -> &[SheetRef] {
        &self.components
    }

    /// utilities 原点的 sheet。
    pub fn utilities(&self) -> &[SheetRef] {
        &self.utilities
    }

    /// inline 原点的声明。
    pub fn inline(&self) -> &[InlineDecl] {
        &self.inline
    }

    /// 是否没有任何 sheet 与声明。
    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
            && self.components.is_empty()
            && self.utilities.is_empty()
            && self.inline.is_empty()
    }

    /// 每个原点内按首次出现去重，顺序不变；inline 声明不去重。
    fn normalized(self) -> Self {
        fn dedup(sheets: Vec<SheetRef>) -> Vec<SheetRef> {
            let mut seen: Vec<SheetRef> = Vec::with_capacity(sheets.len());
            for sheet in sheets {
                if !seen.contains(&sheet) {
                    seen.push(sheet);
                }
            }
            seen
        }
        Self {
            base: dedup(self.base),
            components: dedup(self.components),
            utilities: dedup(self.utilities),
            inline: self.inline,
        }
    }
}

/// 规范化驻留的样式集句柄：呈现快照只携带它，不携带解析后的样式。
///
/// 内容相同的 [`StyleSetParts`] 得到同一个句柄，`Eq` 按句柄比较。运行时合成
/// 的句柄目前只携带按原点分层的 sheet 列表；inline 声明随快照集成一并进入
/// 句柄。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct StyleSet(u32);

impl StyleSet {
    /// 没有任何 sheet 与声明的样式集。
    pub const EMPTY: Self = Self(0);

    /// 规范化并驻留一份内容，返回它的句柄。
    ///
    /// 驻留表在进程内一直存活，不回收；`u32` 的 id 空间耗尽时 panic。步骤 1 把
    /// 驻留换成有界或可失败的入口，公开 API 不再 panic。
    pub fn intern(parts: StyleSetParts) -> Self {
        let parts = parts.normalized();
        let mut registry = registry();
        if let Some(id) = registry.ids.get(&parts) {
            return Self(*id);
        }
        let id = u32::try_from(registry.parts.len()).expect("style set registry exhausted");
        registry.parts.push(parts.clone());
        registry.ids.insert(parts, id);
        Self(id)
    }

    /// 句柄的内容；驻留时已规范化。
    pub fn parts(self) -> StyleSetParts {
        registry()
            .parts
            .get(self.0 as usize)
            .cloned()
            .expect("style set ids are minted by the registry")
    }

    /// 是否等于 [`StyleSet::EMPTY`]。
    pub fn is_empty(self) -> bool {
        self == Self::EMPTY
    }
}

impl fmt::Debug for StyleSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "StyleSet({})", self.0)
    }
}

struct Registry {
    ids: HashMap<StyleSetParts, u32>,
    parts: Vec<StyleSetParts>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY
        .get_or_init(|| {
            Mutex::new(Registry {
                ids: HashMap::from([(StyleSetParts::new(), 0)]),
                parts: vec![StyleSetParts::new()],
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 主题代数；变化时引擎全量重解析并重排 sheet。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThemeGeneration(u64);

impl ThemeGeneration {
    /// 初始代数。
    pub const INITIAL: Self = Self(0);

    /// 指定代数。
    pub const fn new(generation: u64) -> Self {
        Self(generation)
    }

    /// 代数值。
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// 确定性时钟：animate 阶段唯一的时间输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Clock(u64);

impl Clock {
    /// 以毫秒计的时钟读数。
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// 时钟读数，毫秒。
    pub const fn millis(self) -> u64 {
        self.0
    }
}

/// resolve 阶段读取的关系与状态事实；引擎核心落地前是不透明占位。
#[derive(Debug)]
pub struct Facts {
    _private: (),
}

/// resolve 阶段读取的继承输入；引擎核心落地前是不透明占位。
#[derive(Debug)]
pub struct Inherited {
    _private: (),
}

/// resolve 阶段读取的环境；引擎核心落地前是不透明占位。
#[derive(Debug)]
pub struct Environment {
    _private: (),
}

/// 计算样式：resolve 与 animate 阶段的输出；引擎核心落地前是不透明占位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputedStyle {
    _private: (),
}

/// resolve 阶段的输入：样式集、事实、继承、环境与主题代数。
#[derive(Debug)]
pub struct ResolveInput<'a> {
    style_set: StyleSet,
    facts: &'a Facts,
    inherited: &'a Inherited,
    environment: &'a Environment,
    theme: ThemeGeneration,
}

impl<'a> ResolveInput<'a> {
    /// 一次 resolve 的全部输入。
    pub const fn new(
        style_set: StyleSet,
        facts: &'a Facts,
        inherited: &'a Inherited,
        environment: &'a Environment,
        theme: ThemeGeneration,
    ) -> Self {
        Self {
            style_set,
            facts,
            inherited,
            environment,
            theme,
        }
    }

    /// 元素的样式集。
    pub const fn style_set(&self) -> StyleSet {
        self.style_set
    }

    /// 关系与状态事实。
    pub const fn facts(&self) -> &'a Facts {
        self.facts
    }

    /// 继承输入。
    pub const fn inherited(&self) -> &'a Inherited {
        self.inherited
    }

    /// 环境。
    pub const fn environment(&self) -> &'a Environment {
        self.environment
    }

    /// 主题代数。
    pub const fn theme(&self) -> ThemeGeneration {
        self.theme
    }
}

/// animate 阶段的输入：相邻两个计算样式与时钟读数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimateInput<'a> {
    from: &'a ComputedStyle,
    to: &'a ComputedStyle,
    clock: Clock,
}

impl<'a> AnimateInput<'a> {
    /// 一次 animate 的全部输入。
    pub const fn new(from: &'a ComputedStyle, to: &'a ComputedStyle, clock: Clock) -> Self {
        Self { from, to, clock }
    }

    /// 过渡起点。
    pub const fn from(&self) -> &'a ComputedStyle {
        self.from
    }

    /// 过渡终点。
    pub const fn to(&self) -> &'a ComputedStyle {
        self.to
    }

    /// 时钟读数。
    pub const fn clock(&self) -> Clock {
        self.clock
    }
}

#[cfg(test)]
mod capability_tests;
#[cfg(test)]
mod tests;
