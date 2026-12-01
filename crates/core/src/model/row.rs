use std::collections::BTreeMap;
use std::fmt;

use super::id::{FieldId, FilterId};

/// 应用行数据必须提供的业务键。
///
/// 键只用于查找、排序与 keyed 重排；行身份是 [`super::RowId`]。
pub trait RowKey: Copy + Eq + std::hash::Hash + Ord + 'static {}

impl<T: Copy + Eq + std::hash::Hash + Ord + 'static> RowKey for T {}

/// 通用行模型的行数据。
pub trait Row: Clone + 'static {
    /// 业务键类型；必须可复制、可哈希且全序，Store 用它索引与排序。
    type Key: RowKey;

    /// 当前行的业务键；行存活期间不得变化，更新改键会被
    /// [`super::StoreError::KeyChanged`] 拒绝。
    fn key(&self) -> Self::Key;
}

type FieldDiff<R> = Box<dyn Fn(&R, &R) -> bool>;
type FieldRead<R> = Box<dyn Fn(&R) -> Box<dyn std::any::Any>>;

/// 模型声明的可观察字段、相等判定与类型擦除读取。
///
/// `Store` 在提交时用这些字段比较提交前后的行，产出精确的 `ChangeSet.fields`；
/// `Field<T>` 绑定通过注册的读取器按 `RowId + FieldId` 取值。
/// 未注册字段的修改仍会写入行数据，但不参与字段变化、过滤成员迁移或绑定通知。
pub struct FieldDef<R: Row> {
    id: FieldId,
    differs: FieldDiff<R>,
    read: FieldRead<R>,
}

impl<R: Row> FieldDef<R> {
    /// 用字段访问器比较前后值并读取当前值。
    ///
    /// 值必须 `Clone`：绑定读取返回的是按值克隆的类型擦除快照，不借出 Store
    /// 内部行数据。
    pub fn comparing<T: PartialEq + Clone + 'static>(id: FieldId, get: fn(&R) -> &T) -> Self {
        Self {
            id,
            differs: Box::new(move |before, after| get(before) != get(after)),
            read: Box::new(move |row| Box::new(get(row).clone())),
        }
    }

    /// 字段在 schema 中注册的标识。
    pub const fn id(&self) -> FieldId {
        self.id
    }

    pub(crate) fn differs(&self, before: &R, after: &R) -> bool {
        (self.differs)(before, after)
    }

    pub(crate) fn read(&self, row: &R) -> Box<dyn std::any::Any> {
        (self.read)(row)
    }
}

impl<R: Row> fmt::Debug for FieldDef<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldDef").field("id", &self.id).finish()
    }
}

/// 一个过滤规格：predicate 之外，还声明它观察哪些字段。
///
/// Store 用 `watched_fields` 把字段变化投影到候选行；一个字段变化会重新求值
/// 所有观察该字段的 filter，即使行当前不在结果内，因此“新匹配”的行不会漏掉。
pub trait FilterSpec<R: Row>: 'static {
    /// 在 schema 中注册的过滤标识；同一 Store 内唯一。
    fn id(&self) -> FilterId;

    /// 该 filter 依赖的字段；空列表表示成员只在插入/删除时变化。
    fn watched_fields(&self) -> &'static [FieldId];

    /// 判定 `row` 是否属于本过滤；相同输入必须返回相同结果。
    fn matches(&self, row: &R) -> bool;
}

pub(crate) struct FilterDef<R: Row> {
    pub(crate) spec: Box<dyn FilterSpec<R>>,
    pub(crate) watched: Vec<FieldId>,
}

/// 校验过的模型 schema：字段注册表与过滤注册表。
pub struct Schema<R: Row> {
    fields: BTreeMap<FieldId, FieldDef<R>>,
    filters: BTreeMap<FilterId, FilterDef<R>>,
}

impl<R: Row> Schema<R> {
    pub(crate) fn into_parts(
        self,
    ) -> (
        BTreeMap<FieldId, FieldDef<R>>,
        BTreeMap<FilterId, FilterDef<R>>,
    ) {
        (self.fields, self.filters)
    }

    /// schema 注册的字段 id，按 id 升序。
    pub fn fields(&self) -> impl Iterator<Item = FieldId> + '_ {
        self.fields.keys().copied()
    }

    /// schema 注册的过滤 id，按 id 升序。
    pub fn filters(&self) -> impl Iterator<Item = FilterId> + '_ {
        self.filters.keys().copied()
    }
}

impl<R: Row> fmt::Debug for Schema<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Schema")
            .field("fields", &self.fields.len())
            .field("filters", &self.filters.len())
            .finish()
    }
}

/// schema 构建错误。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SchemaError {
    /// 字段 id 重复注册。
    DuplicateField(FieldId),
    /// 过滤 id 重复注册。
    DuplicateFilter(FilterId),
    /// 过滤声明观察一个未注册的字段。
    UnknownWatchedField {
        /// 声明了该观察的过滤。
        filter: FilterId,
        /// 未注册的字段。
        field: FieldId,
    },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateField(field) => write!(f, "duplicate field id {}", field.index()),
            Self::DuplicateFilter(filter) => write!(f, "duplicate filter id {}", filter.index()),
            Self::UnknownWatchedField { filter, field } => write!(
                f,
                "filter {} watches unregistered field {}",
                filter.index(),
                field.index()
            ),
        }
    }
}

impl std::error::Error for SchemaError {}

/// 构建 schema；重复 id 与未注册的观察字段在 [`SchemaBuilder::build`] 拒绝。
pub struct SchemaBuilder<R: Row> {
    fields: Vec<FieldDef<R>>,
    filters: Vec<Box<dyn FilterSpec<R>>>,
}

impl<R: Row> SchemaBuilder<R> {
    /// 创建不包含字段与过滤的构建器。
    pub fn new() -> Self {
        Self {
            fields: Vec::new(),
            filters: Vec::new(),
        }
    }

    /// 注册一个字段；重复 id 在 [`Self::build`] 拒绝。
    pub fn field(mut self, def: FieldDef<R>) -> Self {
        self.fields.push(def);
        self
    }

    /// 注册一个过滤；重复 id 或观察未注册字段在 [`Self::build`] 拒绝。
    pub fn filter(mut self, spec: impl FilterSpec<R>) -> Self {
        self.filters.push(Box::new(spec));
        self
    }

    /// 校验并冻结 schema；失败时返回第一个发现的错误。
    pub fn build(self) -> Result<Schema<R>, SchemaError> {
        let mut fields = BTreeMap::new();
        for def in self.fields {
            let id = def.id();
            if fields.insert(id, def).is_some() {
                return Err(SchemaError::DuplicateField(id));
            }
        }
        let mut filters = BTreeMap::new();
        for spec in self.filters {
            let id = spec.id();
            let watched = spec.watched_fields().to_vec();
            for field in &watched {
                if !fields.contains_key(field) {
                    return Err(SchemaError::UnknownWatchedField {
                        filter: id,
                        field: *field,
                    });
                }
            }
            if filters.insert(id, FilterDef { spec, watched }).is_some() {
                return Err(SchemaError::DuplicateFilter(id));
            }
        }
        Ok(Schema { fields, filters })
    }
}

impl<R: Row> Default for SchemaBuilder<R> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Note {
        key: &'static str,
        text: String,
        pinned: bool,
    }

    impl Row for Note {
        type Key = &'static str;

        fn key(&self) -> Self::Key {
            self.key
        }
    }

    const TEXT: FieldId = FieldId::new(0);
    const PINNED: FieldId = FieldId::new(1);

    struct Pinned;

    impl FilterSpec<Note> for Pinned {
        fn id(&self) -> FilterId {
            FilterId::new(0)
        }

        fn watched_fields(&self) -> &'static [FieldId] {
            &[PINNED]
        }

        fn matches(&self, row: &Note) -> bool {
            row.pinned
        }
    }

    #[test]
    fn a_schema_keeps_the_registered_fields_and_filters() {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
            .field(FieldDef::comparing(PINNED, |row: &Note| &row.pinned))
            .filter(Pinned)
            .build()
            .expect("valid schema");
        assert_eq!(schema.fields().collect::<Vec<_>>(), vec![TEXT, PINNED]);
        assert_eq!(schema.filters().collect::<Vec<_>>(), vec![FilterId::new(0)]);
    }

    #[test]
    fn duplicate_field_ids_are_rejected() {
        let error = SchemaBuilder::new()
            .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
            .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
            .build()
            .expect_err("duplicate field");
        assert_eq!(error, SchemaError::DuplicateField(TEXT));
    }

    #[test]
    fn duplicate_filter_ids_are_rejected() {
        let error = SchemaBuilder::new()
            .field(FieldDef::comparing(PINNED, |row: &Note| &row.pinned))
            .filter(Pinned)
            .filter(Pinned)
            .build()
            .expect_err("duplicate filter");
        assert_eq!(error, SchemaError::DuplicateFilter(FilterId::new(0)));
    }

    #[test]
    fn watching_an_unregistered_field_is_rejected() {
        let error = SchemaBuilder::new()
            .filter(Pinned)
            .build()
            .expect_err("unregistered field");
        assert_eq!(
            error,
            SchemaError::UnknownWatchedField {
                filter: FilterId::new(0),
                field: PINNED,
            }
        );
    }
}
