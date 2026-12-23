//! 动作原语（[`Button`] / [`ButtonType`]）与未迁移动作控件样式表的内部契约。

use zenui_style::cascade::{
    Compose, ComposeInput, Environment, Facts, Inherited, NodeFacts, Resolve, ResolveInput, Sheet,
    ThemeGeneration,
};

use super::{
    ActionSize, ActionVariant, ButtonType, action_button_styles, action_icon_button_styles,
    link_styles,
};
use crate::control::BoolProp;

const VARIANTS: [ActionVariant; 4] = [
    ActionVariant::Primary,
    ActionVariant::Secondary,
    ActionVariant::Ghost,
    ActionVariant::Destructive,
];

const SIZES: [ActionSize; 3] = [ActionSize::Small, ActionSize::Medium, ActionSize::Large];

fn resolve_sheets(sheets: &[&'static Sheet]) -> zenui_style::cascade::ComputedStyle {
    let mut compose = ComposeInput::new();
    let mut facts = NodeFacts::new("button");
    for &sheet in sheets {
        compose = compose.with_recipe(sheet);
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
    }
    let set = Compose::run(compose).expect("compose recipe sheets");
    let facts = Facts::standalone(facts);
    let env = Environment::new();
    let inherited = Inherited::root(&env);
    Resolve::run_with_written(ResolveInput::new(
        set,
        &facts,
        &inherited,
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve recipe sheets")
    .style
}

#[test]
fn every_action_variant_and_size_resolves_through_cascade() {
    for variant in VARIANTS {
        for size in SIZES {
            let styles = action_button_styles(variant, size);
            let computed = resolve_sheets(&styles);
            assert!(
                computed.layout.padding.left != Default::default(),
                "{variant:?}/{size:?} must declare horizontal padding"
            );
            let icon_styles = action_icon_button_styles(variant, size);
            let icon_computed = resolve_sheets(&icon_styles);
            assert!(
                icon_computed.layout.padding.left != Default::default(),
                "icon action {variant:?}/{size:?} must declare padding"
            );
        }
    }
    let link = link_styles();
    assert!(!link.tokens().unwrap_or(&[]).is_empty());
}

#[test]
fn unified_bool_prop_and_button_type_cover_static_and_read_sources() {
    assert!(!BoolProp::from(false).current());
    assert!(BoolProp::from(false).is_static_false());
    assert!(BoolProp::from(true).current());
    assert!(!BoolProp::from(true).is_static_false());
    assert!(!BoolProp::from(zenui_runtime::once(false)).current());
    assert!(!BoolProp::default().current());
    assert_eq!(ButtonType::default(), ButtonType::Button);
    assert_eq!(ButtonType::Button.as_str(), "button");
    assert_eq!(ButtonType::Submit.as_str(), "submit");
    assert_eq!(ButtonType::Reset.as_str(), "reset");
}
