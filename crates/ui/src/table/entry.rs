//! 表格的列与行描述：稳定行键、列宽/对齐与单元格文本。
//!
//! 描述类型只携带数据。行键是整张表的业务身份：选择值、`on_select`
//! 回调与受控值都用它；单元格文本只参与显示与 typeahead。列宽与对齐在
//! 挂载时固定，表头与正文行共用同一份列定义，因此每行的列边界一致。

use std::fmt;

use zenui_core::model::{FieldDef, FieldId, FilterId, FilterSpec, Row, Schema, SchemaBuilder};
use zenui_style::{Length, TextAlign};

/// 一行的稳定业务键。
///
/// 选择按这个键保存，行重排或行窗口推进后选择值仍按原键保留。键在整张表
/// 内唯一；重复键会在行挂载前被 `For` 拒绝。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TableRowKey(u64);

impl TableRowKey {
    /// 用原始整数构造业务键。
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// 业务键的原始整数。
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl From<u64> for TableRowKey {
    fn from(raw: u64) -> Self {
        Self::new(raw)
    }
}

impl From<TableRowKey> for u64 {
    fn from(key: TableRowKey) -> Self {
        key.raw()
    }
}

impl fmt::Display for TableRowKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// 一列的固定宽度策略。
///
/// `Fill` 列共享固定列之外的剩余宽度；同一张表的所有行使用同一组列定义，
/// 因此列边界不随单元格文本变化。固定宽度是逻辑点或 `em` 长度，`em` 随
/// 辅助功能文本缩放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TableColumnWidth {
    /// 与其它填充列平分固定列之外的剩余宽度。
    Fill,
    /// 显式宽度；列不因内容或容器变窄而收缩。
    Fixed(Length),
}

/// 一列的定义。
///
/// `key` 是列的业务身份，必须在表内唯一；`label` 同时是表头文本与
/// 列头单元的辅助技术名称。默认填充、起始边对齐、不是行头列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumn {
    key: String,
    label: String,
    width: TableColumnWidth,
    align: TextAlign,
    row_header: bool,
}

impl TableColumn {
    /// 用稳定列键与表头标签创建一列。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            width: TableColumnWidth::Fill,
            align: TextAlign::Start,
            row_header: false,
        }
    }

    /// 使用固定宽度；`em` 宽度随文本缩放，固定列不因内容变窄而收缩。
    #[must_use]
    pub fn width(mut self, width: Length) -> Self {
        self.width = TableColumnWidth::Fixed(width);
        self
    }

    /// 使用填充宽度；与其它填充列平分剩余宽度。
    #[must_use]
    pub fn fill(mut self) -> Self {
        self.width = TableColumnWidth::Fill;
        self
    }

    /// 设置单元格文本对齐；`Start`/`End` 随界面方向翻转。
    #[must_use]
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// 把这一列声明为行头列：正文单元格使用 `rowheader` 角色，表头单元格
    /// 仍是列头。
    #[must_use]
    pub fn row_header(mut self, row_header: bool) -> Self {
        self.row_header = row_header;
        self
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn column_width(&self) -> TableColumnWidth {
        self.width
    }

    pub(crate) fn alignment(&self) -> TextAlign {
        self.align
    }

    pub(crate) fn is_row_header(&self) -> bool {
        self.row_header
    }
}

/// 表格的一行数据。
///
/// 单元格是纯文本；数量少于列数时缺少的单元格显示为空，多出的单元格不
/// 渲染。行键唯一且稳定；`disabled` 行不可聚焦、不可选择，也不参与移动、
/// 类型查找与激活。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRow {
    key: TableRowKey,
    cells: Vec<String>,
    disabled: bool,
}

impl TableRow {
    /// 用稳定行键与单元格文本创建一行。
    pub fn new(
        key: impl Into<TableRowKey>,
        cells: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            key: key.into(),
            cells: cells.into_iter().map(Into::into).collect(),
            disabled: false,
        }
    }

    /// 设置禁用标记。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 行的稳定业务键。
    pub const fn key(&self) -> TableRowKey {
        self.key
    }

    /// 单元格文本，按列顺序。
    pub fn cells(&self) -> &[String] {
        &self.cells
    }

    /// 替换单元格文本；经 Store 事务调用时推进单元格字段的变更。
    pub fn set_cells(&mut self, cells: impl IntoIterator<Item = impl Into<String>>) {
        self.cells = cells.into_iter().map(Into::into).collect();
    }

    /// 行是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 设置禁用标记；经 Store 事务调用时推进禁用字段的变更。
    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
    }

    /// 构造表格行 Store 所需的 schema。
    ///
    /// 表格只注册单元格与禁用标记两个可观察字段，以及一个包含全部行的
    /// 过滤。schema 是静态且有效的；用同一份 `Schema` 创建 Store 后把句柄
    /// 传给 [`Table`](super::Table)。
    pub fn schema() -> Schema<Self> {
        SchemaBuilder::new()
            .field(FieldDef::comparing(CELLS_FIELD, |row: &Self| &row.cells))
            .field(FieldDef::comparing(DISABLED_FIELD, |row: &Self| {
                &row.disabled
            }))
            .filter(AllTableRows)
            .build()
            .expect("the table row schema is static and valid")
    }
}

impl Row for TableRow {
    type Key = TableRowKey;

    fn key(&self) -> Self::Key {
        self.key
    }
}

pub(crate) const CELLS_FIELD: FieldId = FieldId::new(0);
pub(crate) const DISABLED_FIELD: FieldId = FieldId::new(1);
pub(crate) const ALL_FILTER: FilterId = FilterId::new(0);

pub(crate) struct AllTableRows;

impl FilterSpec<TableRow> for AllTableRows {
    fn id(&self) -> FilterId {
        ALL_FILTER
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &TableRow) -> bool {
        true
    }
}

/// 行的 typeahead 文本：全部单元格用空格连接。
pub(crate) fn row_text(row: &TableRow) -> String {
    if row.cells.is_empty() {
        format!("Row {}", row.key.raw())
    } else {
        row.cells.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_schema_is_valid_and_rejects_duplicate_keys_at_the_store() {
        let store = zenui_core::model::Store::new(TableRow::schema());
        store
            .insert(TableRow::new(1u64, ["a"]))
            .expect("first insertion");
        assert!(
            store.insert(TableRow::new(1u64, ["b"])).is_err(),
            "the store rejects a duplicate business key"
        );
    }

    #[test]
    fn row_text_is_stable_for_empty_rows() {
        assert_eq!(
            row_text(&TableRow::new(7u64, Vec::<String>::new())),
            "Row 7"
        );
        assert_eq!(row_text(&TableRow::new(7u64, ["a", "b"])), "a b");
    }
}
