//! 组件样式表与 props 的内部契约（单引擎 Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::{
    Compose, ComposeInput, Environment, Facts, Inherited, NodeFacts, Resolve, ResolveInput, Sheet,
    ThemeGeneration,
};

use super::{BoolProp, ButtonSize, ButtonVariant, button_styles, icon_button_styles, link_styles};

const VARIANTS: [ButtonVariant; 4] = [
    ButtonVariant::Primary,
    ButtonVariant::Secondary,
    ButtonVariant::Ghost,
    ButtonVariant::Destructive,
];

const SIZES: [ButtonSize; 3] = [ButtonSize::Small, ButtonSize::Medium, ButtonSize::Large];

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
fn every_button_variant_and_size_resolves_through_cascade() {
    for variant in VARIANTS {
        for size in SIZES {
            let styles = button_styles(variant, size);
            let computed = resolve_sheets(&styles);
            assert!(
                computed.layout.padding.left != Default::default(),
                "{variant:?}/{size:?} must declare horizontal padding"
            );
            let icon_styles = icon_button_styles(variant, size);
            let icon_computed = resolve_sheets(&icon_styles);
            assert!(
                icon_computed.layout.padding.left != Default::default(),
                "icon button {variant:?}/{size:?} must declare padding"
            );
        }
    }
    let link = link_styles();
    assert!(!link.tokens().unwrap_or(&[]).is_empty());
}

#[test]
fn bool_props_accept_static_and_read_sources() {
    assert!(!BoolProp::from(false).get());
    assert!(BoolProp::from(true).get());
    assert!(!BoolProp::from(zenui_runtime::once(false)).get());
    assert!(!BoolProp::default().get());
}
