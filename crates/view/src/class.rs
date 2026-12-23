//! class 声明列表：静态配方零拷贝，运行时组合按需拥有。

use std::borrow::Cow;
use std::ops::Deref;

use zenui_style::cascade::Sheet;
use zenui_style::{StyleDeclaration, StyleList};

use crate::Read;

/// 一个元素的旧封闭词表 class 声明列表（S01 并存期兼容通道）。
///
/// 组件配方是 `&'static` 切片，直接借用；配方与调用方 class 合并时转为拥有。
/// 在旧通道内列表顺序即声明顺序，同一属性在同一条件下的冲突按“后来者胜”解决；
/// 新引擎样式表与 `StyleSet` 遵循 `base < components < utilities < inline` 原点与特异性级联。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassList(Cow<'static, [StyleDeclaration]>);

impl ClassList {
    /// 空列表；等价于元素没有 class 声明。
    pub const fn empty() -> Self {
        Self(Cow::Borrowed(&[]))
    }

    /// 借用一份静态配方。
    pub const fn from_static(declarations: &'static [StyleDeclaration]) -> Self {
        Self(Cow::Borrowed(declarations))
    }

    /// 拥有一份已组合的列表。
    pub fn from_vec(declarations: Vec<StyleDeclaration>) -> Self {
        Self(Cow::Owned(declarations))
    }

    /// 列表内容。
    pub fn as_slice(&self) -> &[StyleDeclaration] {
        &self.0
    }

    /// 列表是否为空。
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 声明条数。
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// 追加一条声明；追加后列表转为拥有。
    pub fn push(&mut self, declaration: StyleDeclaration) {
        self.0.to_mut().push(declaration);
    }

    /// 转成存储表示：静态配方继续借用，已组合的列表按 `Arc` 共享。
    pub fn into_style_list(self) -> StyleList {
        match self.0 {
            Cow::Borrowed(declarations) => StyleList::Static(declarations),
            Cow::Owned(declarations) => StyleList::from_vec(declarations),
        }
    }
}

impl Deref for ClassList {
    type Target = [StyleDeclaration];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Extend<StyleDeclaration> for ClassList {
    fn extend<I: IntoIterator<Item = StyleDeclaration>>(&mut self, declarations: I) {
        self.0.to_mut().extend(declarations);
    }
}

impl FromIterator<StyleDeclaration> for ClassList {
    fn from_iter<I: IntoIterator<Item = StyleDeclaration>>(declarations: I) -> Self {
        Self(Cow::Owned(declarations.into_iter().collect()))
    }
}

impl IntoIterator for ClassList {
    type Item = StyleDeclaration;
    type IntoIter = std::vec::IntoIter<StyleDeclaration>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_owned().into_iter()
    }
}

impl From<&'static [StyleDeclaration]> for ClassList {
    fn from(declarations: &'static [StyleDeclaration]) -> Self {
        Self::from_static(declarations)
    }
}

impl<const N: usize> From<&'static [StyleDeclaration; N]> for ClassList {
    fn from(declarations: &'static [StyleDeclaration; N]) -> Self {
        Self::from_static(declarations)
    }
}

impl From<Vec<StyleDeclaration>> for ClassList {
    fn from(declarations: Vec<StyleDeclaration>) -> Self {
        Self::from_vec(declarations)
    }
}

impl From<Cow<'static, [StyleDeclaration]>> for ClassList {
    fn from(declarations: Cow<'static, [StyleDeclaration]>) -> Self {
        Self(declarations)
    }
}

/// 元素 `class={expr}` 与组件 `class` prop 接受的统一输入：空、编译期 `&'static Sheet`、
/// 动态字符串读源 `Read<String>`，以及过渡期的旧 `ClassList`。
#[derive(Default)]
pub enum ClassInput {
    /// 空 class（等价于未传 class）。
    #[default]
    Empty,
    /// 编译期下沉的 Tailwind 4.3.5 / CSS 级联样式表（进入 `utilities` 原点）。
    Sheet(&'static Sheet),
    /// 过渡期旧封闭词表声明列表。
    StaticList(ClassList),
    /// 响应式或显式一次性字符串读源（`Signal<String>`、`Memo<String>`、`Read<String>`、`once(...)`）。
    Dynamic(Read<String>),
}

impl From<&'static Sheet> for ClassInput {
    fn from(sheet: &'static Sheet) -> Self {
        Self::Sheet(sheet)
    }
}

impl From<ClassList> for ClassInput {
    fn from(list: ClassList) -> Self {
        if list.is_empty() {
            Self::Empty
        } else {
            Self::StaticList(list)
        }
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

impl IntoClass for ClassList {
    fn into_class(self) -> ClassInput {
        ClassInput::StaticList(self)
    }
}

impl IntoClass for &'static [StyleDeclaration] {
    fn into_class(self) -> ClassInput {
        ClassInput::StaticList(self.into())
    }
}

impl<const N: usize> IntoClass for &'static [StyleDeclaration; N] {
    fn into_class(self) -> ClassInput {
        ClassInput::StaticList(self.into())
    }
}

impl IntoClass for Vec<StyleDeclaration> {
    fn into_class(self) -> ClassInput {
        ClassInput::StaticList(self.into())
    }
}

impl IntoClass for Cow<'static, [StyleDeclaration]> {
    fn into_class(self) -> ClassInput {
        ClassInput::StaticList(self.into())
    }
}

impl IntoClass for Read<String> {
    fn into_class(self) -> ClassInput {
        ClassInput::Dynamic(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::{Condition, Property, StyleValue};

    fn declaration(property: Property) -> StyleDeclaration {
        StyleDeclaration::new(property, StyleValue::Opacity(50), Condition::BASE)
    }

    #[test]
    fn a_static_recipe_stays_borrowed_until_declarations_are_appended() {
        static RECIPE: &[StyleDeclaration] = &[StyleDeclaration::new(
            Property::Opacity,
            StyleValue::Opacity(100),
            Condition::BASE,
        )];
        let mut list = ClassList::from_static(RECIPE);
        assert_eq!(list.len(), 1);
        list.push(declaration(Property::Background));
        assert_eq!(list.len(), 2);
        assert_eq!(list.as_slice()[1].property(), Property::Background);
    }

    #[test]
    fn appending_keeps_the_recipe_before_the_caller_declarations() {
        static RECIPE: &[StyleDeclaration] = &[StyleDeclaration::new(
            Property::Background,
            StyleValue::Opacity(100),
            Condition::BASE,
        )];
        let caller = ClassList::from_vec(vec![declaration(Property::Background)]);
        let mut merged = ClassList::from_static(RECIPE);
        merged.extend(caller);
        assert_eq!(merged.as_slice()[0].value(), StyleValue::Opacity(100));
        assert_eq!(merged.as_slice()[1].value(), StyleValue::Opacity(50));
    }

    #[test]
    fn an_empty_list_stays_borrowed() {
        assert!(ClassList::empty().is_empty());
        assert!(matches!(
            ClassList::empty().into_style_list(),
            StyleList::Static(_)
        ));
    }

    #[test]
    fn an_owned_list_shares_without_reordering() {
        let list = ClassList::from_vec(vec![
            declaration(Property::Background),
            declaration(Property::TextColor),
        ]);
        let shared = list.into_style_list();
        assert!(matches!(shared, StyleList::Shared(_)));
        assert_eq!(shared[0].property(), Property::Background);
        assert_eq!(shared[1].property(), Property::TextColor);
    }
}
