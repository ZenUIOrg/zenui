//! 验证单套 canonical `zenui-shadcn` 皮肤在 5 套纯数据 `Theme` 预设与暗色组合下的运行期实时切换。

use std::sync::Arc;

use zenui_style::cascade::{
    ColorRgba, Compose, ComposeInput, ComputedStyle, Environment, Facts, Inherited,
    LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet, ThemeGeneration,
};
use zenui_style::theme::{StylePreset, Theme};
use zenui_style::token::ColorToken;

use crate::{
    ButtonSize, ButtonVariant, ToggleSize, ToggleVariant, button_variants, card_recipe,
    checkbox_recipe, input_recipe, textarea_recipe, toggle_group_recipe, toggle_variants,
};

fn themed_env(theme: Theme) -> Environment {
    let mut env = Environment::new();
    env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
    env
}

fn resolve_sheets(
    sheets: &[&'static Sheet],
    tag: &str,
    configure: impl FnOnce(NodeFacts) -> NodeFacts,
    env: &Environment,
) -> ComputedStyle {
    let mut compose = ComposeInput::new();
    for &sheet in sheets {
        compose = compose.with_recipe(sheet);
    }
    let set = Compose::run(compose).expect("compose recipe sheets");
    let mut node = NodeFacts::new(tag);
    for &sheet in sheets {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            node = node.with_class(tok);
        }
    }
    node = configure(node);
    Resolve::run_with_written(ResolveInput::new(
        set,
        &Facts::standalone(node),
        &Inherited::root(env),
        env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve recipe sheets")
    .style
}

fn radius_px(style: &ComputedStyle) -> f32 {
    match style.paint.border_radius.top_left {
        LengthPercentage::Px(px) => px.to_f32_px(),
        other => panic!("expected px border_radius, got {other:?}"),
    }
}

fn ring_spread_px(style: &ComputedStyle) -> f32 {
    let shadows = style
        .paint
        .box_shadow
        .as_deref()
        .expect("expected ring box-shadow layers");
    assert!(
        shadows.len() >= 4,
        "expected >=4 tailwind shadow layers, got {shadows:?}"
    );
    shadows[3].spread_radius.to_f32_px()
}

fn pad_top_px(style: &ComputedStyle) -> f32 {
    match style.layout.padding.top {
        LengthPercentage::Px(px) => px.to_f32_px(),
        other => panic!("expected px padding, got {other:?}"),
    }
}

#[test]
fn single_canonical_skin_adapts_live_across_all_five_presets_and_dark_mode() {
    let btn_sheets = button_variants(ButtonVariant::Default, ButtonSize::Default);
    let card_sheets = [card_recipe()];
    let checkbox_sheets = [checkbox_recipe()];
    let input_sheets = [input_recipe()];
    let textarea_sheets = [textarea_recipe()];
    let toggle_sheets = toggle_variants(ToggleVariant::Default, ToggleSize::Default);
    let toggle_group_sheets = [toggle_group_recipe()];

    // Nova == Theme::light() baseline.
    let nova_env = themed_env(Theme::nova());
    let light_env = themed_env(Theme::light());
    let nova_btn = resolve_sheets(
        &btn_sheets,
        "button",
        |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
        &nova_env,
    );
    let light_btn = resolve_sheets(
        &btn_sheets,
        "button",
        |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
        &light_env,
    );
    assert_eq!(
        nova_btn, light_btn,
        "Theme::nova() must be bit-identical to Theme::light()"
    );
    assert!((radius_px(&nova_btn) - 10.0).abs() < 0.05);
    assert!((ring_spread_px(&nova_btn) - 3.0).abs() < 0.05);

    let nova_card = resolve_sheets(&card_sheets, "view", |f| f, &nova_env);
    assert!((radius_px(&nova_card) - 14.0).abs() < 0.05);
    assert!((pad_top_px(&nova_card) - 16.0).abs() < 0.05);

    let nova_checkbox = resolve_sheets(&checkbox_sheets, "button", |f| f, &nova_env);
    assert!(
        (radius_px(&nova_checkbox) - 4.0).abs() < 0.05,
        "Nova checkbox min(6px, 4px) == 4px"
    );

    // Vega: spacious 0.28125rem spacing -> Card py-(--card-spacing) = 4 * 4.5 = 18px.
    let vega_env = themed_env(Theme::vega());
    let vega_card = resolve_sheets(&card_sheets, "view", |f| f, &vega_env);
    assert!((pad_top_px(&vega_card) - 18.0).abs() < 0.05);
    assert!((radius_px(&vega_card) - 14.0).abs() < 0.05);

    // Maia: pill controls (--radius-control: full) while Card keeps rounded-xl (12 * 1.4 = 16.8px).
    let maia_env = themed_env(Theme::maia());
    for (name, sheets, tag) in [
        ("Button", &btn_sheets[..], "button"),
        ("Input", &input_sheets[..], "text-input"),
        ("Textarea", &textarea_sheets[..], "text-input"),
        ("Toggle", &toggle_sheets[..], "button"),
        ("ToggleGroup", &toggle_group_sheets[..], "view"),
    ] {
        let st = resolve_sheets(sheets, tag, |f| f, &maia_env);
        assert!(
            radius_px(&st) > 1000.0,
            "Maia `{name}` must adopt pill --radius-control, got {}",
            radius_px(&st)
        );
    }
    let maia_card = resolve_sheets(&card_sheets, "view", |f| f, &maia_env);
    assert!(
        (radius_px(&maia_card) - 16.8).abs() < 0.05,
        "Maia Card must stay rounded-xl (16.8px), got {}",
        radius_px(&maia_card)
    );

    // Lyra: sharp 0px corners everywhere (including Checkbox) + 1px focus ring.
    let lyra_env = themed_env(Theme::lyra());
    let lyra_btn = resolve_sheets(
        &btn_sheets,
        "button",
        |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
        &lyra_env,
    );
    let lyra_card = resolve_sheets(&card_sheets, "view", |f| f, &lyra_env);
    let lyra_checkbox = resolve_sheets(
        &checkbox_sheets,
        "button",
        |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
        &lyra_env,
    );
    assert_eq!(radius_px(&lyra_btn), 0.0);
    assert_eq!(radius_px(&lyra_card), 0.0);
    assert_eq!(
        radius_px(&lyra_checkbox),
        0.0,
        "Lyra checkbox min(0px, 4px) == 0px"
    );
    assert!((ring_spread_px(&lyra_btn) - 1.0).abs() < 0.05);
    assert!((ring_spread_px(&lyra_checkbox) - 1.0).abs() < 0.05);

    // Mira: compact 0.21875rem spacing (Card py = 14px), 8px base radius, 2px focus ring.
    let mira_env = themed_env(Theme::mira());
    let mira_btn = resolve_sheets(
        &btn_sheets,
        "button",
        |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
        &mira_env,
    );
    let mira_card = resolve_sheets(&card_sheets, "view", |f| f, &mira_env);
    assert!((radius_px(&mira_btn) - 8.0).abs() < 0.05);
    assert!((ring_spread_px(&mira_btn) - 2.0).abs() < 0.05);
    assert!((pad_top_px(&mira_card) - 14.0).abs() < 0.05);

    // Orthogonal composition: Dark + Maia keeps dark palette AND Maia pill controls.
    let dark_maia = Theme::dark().with_style_preset(StylePreset::Maia);
    let dark_maia_env = themed_env(dark_maia.clone());
    let dark_maia_btn = resolve_sheets(&btn_sheets, "button", |f| f, &dark_maia_env);
    assert!(radius_px(&dark_maia_btn) > 1000.0);
    assert_eq!(
        dark_maia_btn.paint.background_color,
        ColorRgba(dark_maia.color(ColorToken::Primary).expect("dark primary"))
    );
}
