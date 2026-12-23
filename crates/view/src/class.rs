//! 统一 `class` 输入契约：编译期 `&'static Sheet` 与响应式 `Read<String>`。

use zenui_style::cascade::Sheet;

use crate::Read;

/// 元素 `class={expr}` 与组件 `class` prop 接受的统一输入：空、编译期 `&'static Sheet`
/// 或响应式字符串读源 `Read<String>`。
#[derive(Default)]
pub enum ClassInput {
    /// 空 class（等价于未传 class）。
    #[default]
    Empty,
    /// 编译期下沉的 Tailwind 4.3.5 / CSS 级联样式表（进入 `utilities` 原点）。
    Sheet(&'static Sheet),
    /// 响应式或显式一次性字符串读源（`Signal<String>`、`Memo<String>`、`Read<String>`、`once(...)`）。
    Dynamic(Read<String>),
}

impl From<&'static Sheet> for ClassInput {
    fn from(sheet: &'static Sheet) -> Self {
        Self::Sheet(sheet)
    }
}

impl From<Read<String>> for ClassInput {
    fn from(read: Read<String>) -> Self {
        Self::Dynamic(read)
    }
}

/// 元素 `class={expr}` 与组件 `class` 位置的归一契约；裸 `&str`/`String` 不会隐式成为静态快照。
#[diagnostic::on_unimplemented(
    message = "`class` expects a string literal, `&'static Sheet`, `Signal<String>`, `Memo<String>`, `once(...)`, or a closure",
    label = "this value cannot be used as a `class` source",
    note = "write a literal `class=\"p-2\"`, `once(\"p-2\")`, a `Signal<String>`/`Memo<String>`/`Read<String>`, or a `&'static Sheet`"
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
        ClassInput::Sheet(self)
    }
}

impl IntoClass for Read<String> {
    fn into_class(self) -> ClassInput {
        ClassInput::Dynamic(self)
    }
}
