//! class 声明列表的存储表示：静态配方借用，组合结果共享。

use std::ops::Deref;
use std::sync::Arc;

use crate::StyleDeclaration;

/// 一个元素的 class 声明列表在计划、arena 与快照之间的存储表示。
///
/// 静态配方按 `&'static` 借用，挂载与快照都不分配；运行时组合出的列表按
/// `Arc` 共享，元素存活期间由 arena 与快照共同持有，快照重建不复制内容。
#[derive(Clone, Debug)]
pub enum StyleList {
    /// 借用一份 `&'static` 配方。
    Static(&'static [StyleDeclaration]),
    /// 共享一份组合结果。
    Shared(Arc<[StyleDeclaration]>),
}

impl StyleList {
    /// 空列表；等价于元素没有 class 声明。
    pub const fn empty() -> Self {
        Self::Static(&[])
    }

    /// 借用一份静态配方。
    pub const fn from_static(declarations: &'static [StyleDeclaration]) -> Self {
        Self::Static(declarations)
    }

    /// 共享一份已组合的列表；`Vec` 的缓冲区直接进入 `Arc`，不复制声明。
    pub fn from_vec(declarations: Vec<StyleDeclaration>) -> Self {
        Self::Shared(Arc::from(declarations))
    }

    /// 列表内容。
    pub fn as_slice(&self) -> &[StyleDeclaration] {
        match self {
            Self::Static(declarations) => declarations,
            Self::Shared(declarations) => declarations.as_ref(),
        }
    }

    /// 列表是否为空。
    pub fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }

    /// 声明条数。
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }
}

/// 列表按内容比较：同一份声明的静态与共享表示相等，快照复用不因表示不同而重建。
impl PartialEq for StyleList {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for StyleList {}

impl Default for StyleList {
    fn default() -> Self {
        Self::empty()
    }
}

impl Deref for StyleList {
    type Target = [StyleDeclaration];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl From<&'static [StyleDeclaration]> for StyleList {
    fn from(declarations: &'static [StyleDeclaration]) -> Self {
        Self::Static(declarations)
    }
}

impl<const N: usize> From<&'static [StyleDeclaration; N]> for StyleList {
    fn from(declarations: &'static [StyleDeclaration; N]) -> Self {
        Self::Static(declarations)
    }
}

impl From<Vec<StyleDeclaration>> for StyleList {
    fn from(declarations: Vec<StyleDeclaration>) -> Self {
        Self::from_vec(declarations)
    }
}

impl From<Arc<[StyleDeclaration]>> for StyleList {
    fn from(declarations: Arc<[StyleDeclaration]>) -> Self {
        Self::Shared(declarations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Condition, Property, StyleValue};

    fn declaration(property: Property) -> StyleDeclaration {
        StyleDeclaration::new(property, StyleValue::Opacity(50), Condition::Base)
    }

    #[test]
    fn a_static_list_borrows_without_allocating() {
        static RECIPE: &[StyleDeclaration] = &[StyleDeclaration::new(
            Property::Opacity,
            StyleValue::Opacity(100),
            Condition::Base,
        )];
        let list = StyleList::from_static(RECIPE);
        assert!(matches!(list, StyleList::Static(_)));
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn a_shared_list_clones_by_handle_and_keeps_order() {
        let list = StyleList::from_vec(vec![
            declaration(Property::Background),
            declaration(Property::TextColor),
        ]);
        let clone = list.clone();
        assert_eq!(clone.as_slice()[0].property(), Property::Background);
        assert_eq!(clone.as_slice()[1].property(), Property::TextColor);
    }

    #[test]
    fn an_empty_list_compares_equal_to_an_empty_shared_list() {
        assert_eq!(StyleList::empty(), StyleList::from_vec(Vec::new()));
    }

    #[test]
    fn a_style_list_stays_within_two_words_plus_a_tag() {
        assert!(
            std::mem::size_of::<StyleList>() <= 24,
            "arena 与快照按槽位计费，列表表示不能比指针对加标签更大"
        );
    }
}
