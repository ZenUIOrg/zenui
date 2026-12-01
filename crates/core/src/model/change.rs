use super::id::{FieldId, FilterId, RowId};

/// 一次 Store 提交的精确净变化。
///
/// 非泛型：只使用行身份、字段与过滤标识。`inserted`/`removed` 是不同的行身份，
/// 同一业务键的删除后重建不会被合并。`fields` 只包含仍存活行上注册字段的变化
/// （按行身份、字段 id 去重排序）；`membership` 只列出成员真正发生迁移的过滤；
/// `order` 只表示存活行的相对顺序因显式重排而变化，插入/删除由
/// `inserted`/`removed`/`membership` 表达。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
    /// 本次提交新建的行身份，按插入顺序。
    pub inserted: Vec<RowId>,
    /// 本次提交删除的行身份，按删除顺序。
    pub removed: Vec<RowId>,
    /// 仍存活行上发生值变化的字段，按 `(RowId, FieldId)` 去重排序。
    pub fields: Vec<(RowId, FieldId)>,
    /// 成员真正发生迁移的过滤，按 `FilterId` 排序。
    pub membership: Vec<FilterId>,
    /// 存活行因显式重排而改变相对顺序。
    pub order: bool,
}

impl ChangeSet {
    /// 是否没有记录任何净变化；相等写入与空事务返回 `true`。
    pub fn is_empty(&self) -> bool {
        self.inserted.is_empty()
            && self.removed.is_empty()
            && self.fields.is_empty()
            && self.membership.is_empty()
            && !self.order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_change_set_is_empty() {
        assert!(ChangeSet::default().is_empty());
    }

    #[test]
    fn any_recorded_change_is_not_empty() {
        let id = super::super::RowId::new(0, super::super::id::next_generation());
        assert!(
            !ChangeSet {
                inserted: vec![id],
                ..ChangeSet::default()
            }
            .is_empty()
        );
        assert!(
            !ChangeSet {
                order: true,
                ..ChangeSet::default()
            }
            .is_empty()
        );
    }
}
