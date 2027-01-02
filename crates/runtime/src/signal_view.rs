//! `Signal`、`Memo` 与 `Once` 到 `zenui-view` 契约转换的 trait 实现。

use super::{Memo, Once, Signal};

impl zenui_view::IntoText for Once<String> {
    fn into_text(self) -> zenui_view::Read<String> {
        zenui_view::Read::Once(zenui_view::OnceRead::new(self.into_inner()))
    }
}

impl zenui_view::IntoText for Once<&'static str> {
    fn into_text(self) -> zenui_view::Read<String> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoText for Signal<String> {
    fn into_text(self) -> zenui_view::Read<String> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoText for Memo<String> {
    fn into_text(self) -> zenui_view::Read<String> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoClass for Once<String> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::Dynamic(zenui_view::IntoText::into_text(self))
    }
}

impl From<Once<String>> for zenui_view::ClassInput {
    fn from(value: Once<String>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Once<&'static str> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::Dynamic(zenui_view::IntoText::into_text(self))
    }
}

impl From<Once<&'static str>> for zenui_view::ClassInput {
    fn from(value: Once<&'static str>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Signal<String> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::Dynamic(zenui_view::Read::from(self))
    }
}

impl From<Signal<String>> for zenui_view::ClassInput {
    fn from(value: Signal<String>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Memo<String> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::Dynamic(zenui_view::Read::from(self))
    }
}

impl From<Memo<String>> for zenui_view::ClassInput {
    fn from(value: Memo<String>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Once<zenui_style::cascade::SheetRef> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::DynamicSheet(zenui_view::Read::from(self))
    }
}

impl From<Once<zenui_style::cascade::SheetRef>> for zenui_view::ClassInput {
    fn from(value: Once<zenui_style::cascade::SheetRef>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Signal<zenui_style::cascade::SheetRef> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::DynamicSheet(zenui_view::Read::from(self))
    }
}

impl From<Signal<zenui_style::cascade::SheetRef>> for zenui_view::ClassInput {
    fn from(value: Signal<zenui_style::cascade::SheetRef>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoClass for Memo<zenui_style::cascade::SheetRef> {
    fn into_class(self) -> zenui_view::ClassInput {
        zenui_view::ClassInput::DynamicSheet(zenui_view::Read::from(self))
    }
}

impl From<Memo<zenui_style::cascade::SheetRef>> for zenui_view::ClassInput {
    fn from(value: Memo<zenui_style::cascade::SheetRef>) -> Self {
        zenui_view::IntoClass::into_class(value)
    }
}

impl zenui_view::IntoAttr for Once<String> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoAttr for Once<&'static str> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Once<bool> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Bool(zenui_view::Read::Once(zenui_view::OnceRead::new(
            self.into_inner(),
        )))
    }
}

impl zenui_view::IntoAttr for Signal<String> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Memo<String> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Signal<bool> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Bool(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Memo<bool> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Bool(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Once<Option<String>> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::OptionalText(zenui_view::Read::Once(zenui_view::OnceRead::new(
            self.into_inner(),
        )))
    }
}

impl zenui_view::IntoAttr for Once<Option<&'static str>> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::OptionalText(zenui_view::Read::Once(zenui_view::OnceRead::new(
            self.into_inner().map(str::to_owned),
        )))
    }
}

impl zenui_view::IntoAttr for Signal<Option<String>> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::OptionalText(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Memo<Option<String>> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::OptionalText(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Once<zenui_asset::IconGlyph> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Icon(zenui_view::Read::Once(zenui_view::OnceRead::new(
            self.into_inner(),
        )))
    }
}

impl zenui_view::IntoAttr for Signal<zenui_asset::IconGlyph> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Icon(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Memo<zenui_asset::IconGlyph> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Icon(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Once<zenui_asset::ImageHandle> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Image(zenui_view::Read::Once(zenui_view::OnceRead::new(
            self.into_inner(),
        )))
    }
}

impl zenui_view::IntoAttr for Signal<zenui_asset::ImageHandle> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Image(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoAttr for Memo<zenui_asset::ImageHandle> {
    fn into_attr(self) -> zenui_view::AttrValue {
        zenui_view::AttrValue::Image(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Once<String> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoCssValue for Once<&'static str> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoCssValue for Signal<String> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Memo<String> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Text(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Once<zenui_style::Length> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Length(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Signal<zenui_style::Length> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Length(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Memo<zenui_style::Length> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Length(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Once<zenui_style::Color> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Color(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Signal<zenui_style::Color> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Color(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Memo<zenui_style::Color> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Color(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Once<zenui_style::Opacity> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Opacity(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Signal<zenui_style::Opacity> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Opacity(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoCssValue for Memo<zenui_style::Opacity> {
    fn into_css_value(self) -> zenui_view::CssStyleValue {
        zenui_view::CssStyleValue::Opacity(zenui_view::Read::from(self))
    }
}

impl zenui_view::IntoRoleRead for Signal<zenui_style::vocabulary::Role> {
    fn into_role_read(self) -> zenui_view::Read<zenui_style::vocabulary::Role> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoRoleRead for Memo<zenui_style::vocabulary::Role> {
    fn into_role_read(self) -> zenui_view::Read<zenui_style::vocabulary::Role> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoRoleRead for Once<zenui_style::vocabulary::Role> {
    fn into_role_read(self) -> zenui_view::Read<zenui_style::vocabulary::Role> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoStateRead for Signal<bool> {
    fn into_state_read(self) -> zenui_view::Read<bool> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoStateRead for Memo<bool> {
    fn into_state_read(self) -> zenui_view::Read<bool> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoStateRead for Once<bool> {
    fn into_state_read(self) -> zenui_view::Read<bool> {
        zenui_view::Read::from(self)
    }
}

impl zenui_view::IntoNode for Once<String> {
    fn into_node(self) -> zenui_view::PlanNode {
        zenui_view::PlanNode::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoNode for Once<&'static str> {
    fn into_node(self) -> zenui_view::PlanNode {
        zenui_view::PlanNode::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoNode for Signal<String> {
    fn into_node(self) -> zenui_view::PlanNode {
        zenui_view::PlanNode::Text(zenui_view::IntoText::into_text(self))
    }
}

impl zenui_view::IntoNode for Memo<String> {
    fn into_node(self) -> zenui_view::PlanNode {
        zenui_view::PlanNode::Text(zenui_view::IntoText::into_text(self))
    }
}

impl From<crate::runtime::ReactiveError> for zenui_view::HandlerError {
    fn from(error: crate::runtime::ReactiveError) -> Self {
        Self::new(error.to_string())
    }
}
