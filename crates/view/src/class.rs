//! 统一 `class` 输入契约：编译期 `&'static Sheet`、响应式 `Read<SheetRef>` 与响应式 `Read<String>`。

use zenui_style::cascade::{Sheet, SheetRef};

use crate::Read;

/// 元素挂载计划内部持有的动态 class 读源（字符串或编译期预降级 [`SheetRef`]）。
#[doc(hidden)]
#[derive(Clone)]
pub enum DynamicClassSource {
    /// 响应式或显式一次性字符串读源（需启用 `dynamic-class` 运行期编译，或仅引用 `css!` hook）。
    Text(Read<String>),
    /// 响应式或显式一次性静态样式表句柄读源（零运行期字符串分配、零运行期 Tailwind 编译）。
    Sheet(Read<SheetRef>),
}

/// 元素 `class={expr}` 与组件 `class` prop 接受的统一输入：空、编译期 `&'static Sheet`、
/// 响应式静态样式表句柄 `Read<SheetRef>` 或响应式字符串读源 `Read<String>`。
#[derive(Default)]
pub enum ClassInput {
    /// 空 class（等价于未传 class）。
    #[default]
    Empty,
    /// 编译期下沉的 Tailwind 4.3.5 / CSS 级联样式表（进入 `utilities` 原点）。
    Sheet(&'static Sheet),
    /// 响应式或显式一次性静态样式表句柄读源（`Signal<SheetRef>`、`Memo<SheetRef>`、`Read<SheetRef>`、`once(...)`）。
    DynamicSheet(Read<SheetRef>),
    /// 响应式或显式一次性字符串读源（`Signal<String>`、`Memo<String>`、`Read<String>`、`once(...)`）。
    Dynamic(Read<String>),
}

impl From<&'static Sheet> for ClassInput {
    fn from(sheet: &'static Sheet) -> Self {
        if sheet.is_empty() {
            Self::Empty
        } else {
            Self::Sheet(sheet)
        }
    }
}

impl From<SheetRef> for ClassInput {
    fn from(sheet: SheetRef) -> Self {
        if sheet.is_empty() {
            Self::Empty
        } else {
            Self::Sheet(sheet.sheet())
        }
    }
}

impl From<Read<SheetRef>> for ClassInput {
    fn from(read: Read<SheetRef>) -> Self {
        Self::DynamicSheet(read)
    }
}

impl From<Read<String>> for ClassInput {
    fn from(read: Read<String>) -> Self {
        Self::Dynamic(read)
    }
}

/// 元素 `class={expr}` 与组件 `class` 位置的归一契约；裸 `&str`/`String` 不会隐式成为静态快照。
#[diagnostic::on_unimplemented(
    message = "`class` expects a string literal, `&'static Sheet`, `SheetRef`, `Signal`/`Memo`/`Read` of `SheetRef` or `String`, `once(...)`, or a closure",
    label = "this value cannot be used as a `class` source",
    note = "write a literal `class=\"p-2\"`, `once(\"p-2\")`, a `Signal`/`Memo`/`Read` of `SheetRef` or `String`, or a `&'static Sheet`"
)]
pub trait IntoClass {
    /// 消费本值并归一为 [`ClassInput`]。
    fn into_class(self) -> ClassInput;
}

impl IntoClass for ClassInput {
    fn into_class(self) -> ClassInput {
        self
    }
}

impl IntoClass for &'static Sheet {
    fn into_class(self) -> ClassInput {
        ClassInput::from(self)
    }
}

impl IntoClass for SheetRef {
    fn into_class(self) -> ClassInput {
        ClassInput::from(self)
    }
}

impl IntoClass for Read<SheetRef> {
    fn into_class(self) -> ClassInput {
        ClassInput::DynamicSheet(self)
    }
}

impl IntoClass for Read<String> {
    fn into_class(self) -> ClassInput {
        ClassInput::Dynamic(self)
    }
}
