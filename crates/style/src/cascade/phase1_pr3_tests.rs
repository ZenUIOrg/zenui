//! S01 PR 3 Phase 1 核心契约回归测试：
//! - `ComputedStyle` 热路径体积约束与 `CssomExtras` 规范 `Eq`；
//! - 五类 S01 强类型渲染字段求值（零帧路径 CSS 文本解析）；
//! - `WrittenProperties` 显式与继承写入掩码传播；
//! - `StyleSetParts::normalized` 末次保留语义；
//! - `Sheet::scope_css`、`try_intern_compiled_class_with` 排列无关性与错误零污染；
//! - `Theme::to_cascade_theme_vars` 与 `CompiledSheet::with_theme_defaults` 优先级。

use std::sync::{Arc, OnceLock};

use crate::cascade::{
    BuiltinAnimationVal, CapabilityMatrix, ColorRgba, CompiledSheet, Compose, ComposeInput,
    ComputedStyle, ElementTree, Environment, Facts, FixedDeg, FixedFactor, FixedPercent, FixedPx,
    GridLinePlacement, GridRepeatCount, GridTrackBreadth, GridTrackEntry, GridTrackSize, Inherited,
    InlineDecl, LengthPercentage, NodeFacts, ObjectPositionVal, Resolve, ResolveInput, Sheet,
    SheetRef, StandardProperty, StyleLayers, StyleSet, ThemeGeneration, Transform2dOp,
    TransitionEasing, TransitionPropertyMask, WrittenProperties, lower_typed_inline_to_decls,
};
use crate::theme::Theme;
use crate::token::{ColorToken, TokenId, TokenValue};
use crate::{Color, Property, StyleValue};

fn resolve_sheet_current(
    sheet: &CompiledSheet,
    facts: &Facts,
    inherited: &Inherited,
    env: &Environment,
) -> (ComputedStyle, WrittenProperties) {
    let layers = StyleLayers {
        base: &[],
        components: &[sheet],
        utilities: &[],
        inline: &[],
    };
    let out = Resolve::resolve_layers_with_written(&layers, facts, inherited, None, env)
        .expect("CURRENT resolve should succeed");
    (out.style, out.written)
}

#[test]
fn computed_style_hot_path_size_and_canonical_cssom_eq() {
    let size = std::mem::size_of::<ComputedStyle>();
    assert!(
        size <= 1024,
        "ComputedStyle inline size regressed to {size} bytes (expected <= 1024 after boxing CSSOM/propagation)"
    );

    // 验证空规则与有属性但回落初始值时 CssomExtras 折叠为 None 且 Eq 严格一致。
    let s1 = CompiledSheet::parse_css(".a { padding: 8px; }", CapabilityMatrix::CURRENT)
        .expect("parse s1");
    let s2 = CompiledSheet::parse_css(
        ".a { padding-top: 8px; padding-right: 8px; padding-bottom: 8px; padding-left: 8px; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse s2");
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("a"));
    let (c1, _) = resolve_sheet_current(&s1, &facts, &Inherited::default(), &env);
    let (c2, _) = resolve_sheet_current(&s2, &facts, &Inherited::default(), &env);
    assert_eq!(c1, c2);
    assert!(c1.cssom().is_none());
}

#[test]
fn typed_s01_fields_evaluate_without_string_parsing() {
    let css = r#"
        .box {
            object-position: left bottom;
            grid-template-columns: repeat(3, minmax(0px, 1fr)) 120px;
            grid-auto-rows: minmax(40px, auto);
            grid-column-start: 2;
            grid-column-end: span 3;
            grid-row-start: -1;
            transform: translate(10px, 50%) scale(2, 0.5) rotate(45deg);
            transition-property: background-color, opacity;
            transition-timing-function: ease-in-out;
            animation: var(--animate-spin);
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
    let mut env = Environment::new();
    env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let (style, written) = resolve_sheet_current(&sheet, &facts, &Inherited::default(), &env);

    assert_eq!(
        style.paint.object_position_val,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::ZERO),
            y: LengthPercentage::Percent(FixedPercent::HUNDRED),
        }
    );

    // FullCascade 档位下百分比 `object-position` 同样求值为强类型坐标（零字符串解析）。
    let full_sheet = CompiledSheet::parse_css(
        ".box { object-position: left 25%; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse full object-position");
    let full_env = Environment::full_cascade();
    let (full_style, _) =
        resolve_sheet_current(&full_sheet, &facts, &Inherited::default(), &full_env);
    assert_eq!(
        full_style.paint.object_position_val,
        ObjectPositionVal {
            x: LengthPercentage::Percent(FixedPercent::ZERO),
            y: LengthPercentage::Percent(FixedPercent::from_f64_percent(25.0)),
        }
    );

    let cols = style
        .grid
        .as_ref()
        .and_then(|g| g.template_columns_typed.as_deref())
        .expect("typed grid-template-columns");
    assert_eq!(cols.len(), 2);
    assert_eq!(
        cols[0],
        GridTrackEntry::Repeat {
            count: GridRepeatCount::Count(3),
            tracks: Arc::from([GridTrackSize::MinMax(
                GridTrackBreadth::Px(FixedPx::ZERO),
                GridTrackBreadth::Fr(FixedFactor::ONE),
            )]),
            line_names: Arc::from([]),
        }
    );
    assert_eq!(
        cols[1],
        GridTrackEntry::Single(GridTrackSize::Breadth(GridTrackBreadth::Px(
            FixedPx::from_px_i32(120)
        )))
    );

    let grid = style.grid.as_ref().expect("grid");
    assert_eq!(grid.column_start_typed, GridLinePlacement::Line(2));
    assert_eq!(grid.column_end_typed, GridLinePlacement::Span(3));
    assert_eq!(grid.row_start_typed, GridLinePlacement::Line(-1));
    assert_eq!(grid.row_end_typed, GridLinePlacement::Auto);
    assert_eq!(
        grid.auto_rows_typed.as_deref(),
        Some(
            [GridTrackSize::MinMax(
                GridTrackBreadth::Px(FixedPx::from_px_i32(40)),
                GridTrackBreadth::Auto,
            )]
            .as_slice()
        )
    );

    let fx = style.effects.as_ref().expect("effects");
    assert_eq!(
        fx.transform_ops.as_deref(),
        Some(
            [
                Transform2dOp::Translate(
                    LengthPercentage::Px(FixedPx::from_px_i32(10)),
                    LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
                ),
                Transform2dOp::Scale(FixedFactor::from_f64(2.0), FixedFactor::from_f64(0.5)),
                Transform2dOp::Rotate(FixedDeg::from_f64_deg(45.0)),
            ]
            .as_slice()
        )
    );
    assert_eq!(
        fx.transition_property_mask,
        TransitionPropertyMask::BACKGROUND_COLOR.union(TransitionPropertyMask::OPACITY)
    );
    assert_eq!(fx.transition_easing, Some(TransitionEasing::EASE_IN_OUT));
    assert_eq!(fx.builtin_animation, BuiltinAnimationVal::Spin);
    assert!(written.contains(StandardProperty::ObjectPosition));
    assert!(written.contains(StandardProperty::Transform));
    assert!(written.contains(StandardProperty::AnimationName));
}

#[test]
fn written_properties_propagates_inherited_but_not_non_inherited() {
    let sheet = CompiledSheet::parse_css(
        ".parent { color: rgb(220, 38, 38); padding-top: 12px; font-weight: 700; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse");
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_class("parent"))
        .expect("add parent");
    let c_id = tree
        .add_node(Some(p_id), NodeFacts::new("span"))
        .expect("add child");
    let tree = Arc::new(tree);
    let env = Environment::new();

    let p_facts = Facts::in_tree(Arc::clone(&tree), p_id);
    let (p_style, p_written) = resolve_sheet_current(&sheet, &p_facts, &Inherited::default(), &env);
    assert!(p_written.contains(StandardProperty::Color));
    assert!(p_written.contains(StandardProperty::PaddingTop));
    assert!(p_written.contains(StandardProperty::FontWeight));

    let c_inherited = Inherited::from_parent(&p_style);
    let c_facts = Facts::in_tree(tree, c_id);
    let (c_style, c_written) = resolve_sheet_current(&sheet, &c_facts, &c_inherited, &env);
    assert_eq!(c_style.text.color, ColorRgba::new(220, 38, 38, 255));
    assert_eq!(c_style.text.font_weight, 700);
    assert!(
        c_written.contains(StandardProperty::Color),
        "inherited color must propagate into child WrittenProperties"
    );
    assert!(
        c_written.contains(StandardProperty::FontWeight),
        "inherited font-weight must propagate into child WrittenProperties"
    );
    assert!(
        !c_written.contains(StandardProperty::PaddingTop),
        "non-inherited padding-top must not leak into child WrittenProperties"
    );
}

#[test]
fn style_set_parts_normalized_keeps_last_occurrence_for_cascade_tie_break() {
    static CACHE_A: OnceLock<CompiledSheet> = OnceLock::new();
    static CACHE_B: OnceLock<CompiledSheet> = OnceLock::new();
    static SHEET_A: Sheet = Sheet::scope_css(&["item"], ".item { padding: 4px; }", &CACHE_A);
    static SHEET_B: Sheet = Sheet::scope_css(&["item"], ".item { padding: 12px; }", &CACHE_B);

    let a = SheetRef::new(&SHEET_A);
    let b = SheetRef::new(&SHEET_B);
    let mut input_parts = ComposeInput::new();
    input_parts.push_scope(a);
    input_parts.push_scope(b);
    input_parts.push_scope(a);
    let normalized = input_parts.into_parts().normalized();
    assert_eq!(normalized.components(), &[b, a]);

    // 验证实际 Resolve 时末次出现的 A（4px）战胜早先出现的 B（12px）。
    let mut input = ComposeInput::new();
    input.push_scope(a);
    input.push_scope(b);
    input.push_scope(a);
    let set = Compose::run(input).expect("compose");
    let facts = Facts::standalone(NodeFacts::new("div").with_class("item"));
    let style = Resolve::run(ResolveInput::new(
        set,
        &facts,
        &Inherited::default(),
        &Environment::new(),
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve");
    assert_eq!(
        style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(4))
    );
}

#[test]
fn scope_css_inline_style_set_and_compiled_class_interner_invariants() {
    static SCOPE_CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static SCOPE: Sheet = Sheet::scope_css(
        &["card"],
        ".card { background-color: rgb(10, 20, 30); }",
        &SCOPE_CACHE,
    );
    assert!(SCOPE.declares_hook("card"));
    assert!(!SCOPE.declares_hook("other"));

    // 纯静态 inline 不再退回 StyleSet::EMPTY。
    let inline = InlineDecl::parse_css("color: rgb(1, 2, 3) !important", CapabilityMatrix::CURRENT)
        .expect("parse inline");
    let mut inline_only = ComposeInput::new();
    for decl in inline {
        inline_only.push_inline(decl);
    }
    let set = Compose::run(inline_only).expect("compose inline");
    assert_ne!(set, StyleSet::EMPTY);
    assert!(set.has_compiled_cascade());

    // 排列无关性：["z-pr3-perm-a", "z-pr3-perm-b"] 与反向顺序命中同一驻留 Sheet 指针。
    let s1 = Sheet::try_intern_compiled_class_with(&["z-pr3-perm-a", "z-pr3-perm-b"], || {
        CompiledSheet::parse_css(".z-pr3-perm-a { padding: 6px; }", CapabilityMatrix::CURRENT)
    })
    .expect("compile s1")
    .expect("intern s1");
    let s2 = Sheet::try_intern_compiled_class_with(
        &["z-pr3-perm-b", "z-pr3-perm-a", "z-pr3-perm-a"],
        || -> Result<CompiledSheet, &'static str> {
            panic!("canonical cache hit must not invoke compiler closure")
        },
    )
    .expect("compile s2")
    .expect("intern s2");
    assert!(std::ptr::eq(s1, s2));

    // 错误零污染：使用唯一哨兵 token，失败后再次用成功闭包可正常驻留，证明失败未污染缓存。
    let sentinel = ["z-pr3-err-sentinel-918273"];
    let err = Sheet::try_intern_compiled_class_with(&sentinel, || {
        Err::<CompiledSheet, &'static str>("simulated compile failure")
    });
    assert!(err.is_err());
    let ok = Sheet::try_intern_compiled_class_with(&sentinel, || {
        CompiledSheet::parse_css(
            ".z-pr3-err-sentinel-918273 { opacity: 0.5; }",
            CapabilityMatrix::CURRENT,
        )
    })
    .expect("compile ok")
    .expect("sentinel must still be internable after failed attempt");
    assert!(ok.is_compiled());

    // 额外动态 inline 覆盖静态 inline，零 StyleSet 驻留池占用。
    let dyn_decls = lower_typed_inline_to_decls(Property::Opacity, StyleValue::Opacity(25), false)
        .expect("lower typed");
    let dyn_inline: Vec<InlineDecl> = dyn_decls.into_iter().map(InlineDecl::from_decl).collect();
    let facts = Facts::standalone(NodeFacts::new("div"));
    let out = Resolve::run_with_extra_inline(
        ResolveInput::new(
            set,
            &facts,
            &Inherited::default(),
            &Environment::new(),
            ThemeGeneration::INITIAL,
        ),
        &dyn_inline,
    )
    .expect("resolve with extra inline");
    assert_eq!(out.style.text.color, ColorRgba::new(1, 2, 3, 255));
    assert_eq!(out.style.paint.opacity, FixedFactor::from_f64(0.25));
    assert!(out.written.contains(StandardProperty::Opacity));
}

#[test]
fn theme_bridge_and_sheet_theme_defaults_priority() {
    let base_sheet = CompiledSheet::parse_css(
        ".btn { background-color: var(--color-primary); padding: calc(var(--spacing) * 4); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse");
    let sheet = base_sheet
        .with_theme_defaults(&[
            ("--color-primary", "rgb(1, 2, 3)"),
            ("--spacing", "0.25rem"),
        ])
        .expect("attach theme defaults");

    let facts = Facts::standalone(NodeFacts::new("div").with_class("btn"));

    // 1. 空 Environment 时回落到 sheet.theme_defaults，且不污染 style.custom。
    let (fallback_style, _) =
        resolve_sheet_current(&sheet, &facts, &Inherited::default(), &Environment::new());
    assert_eq!(
        fallback_style.paint.background_color,
        ColorRgba::new(1, 2, 3, 255)
    );
    assert_eq!(
        fallback_style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );
    assert!(
        fallback_style.custom.is_none(),
        "sheet theme_defaults must not allocate style.custom"
    );

    // 2. Environment.theme_vars（来自实时 Theme）覆盖 sheet.theme_defaults。
    let custom_rgba = [17, 138, 178, 255];
    let mut custom_theme = Theme::light();
    custom_theme
        .set(
            TokenId::Color(ColorToken::Primary),
            TokenValue::Color(custom_rgba),
        )
        .expect("set primary");
    let mut env = Environment::new();
    env.theme_vars = Arc::new(custom_theme.to_cascade_theme_vars());
    let (live_style, _) = resolve_sheet_current(&sheet, &facts, &Inherited::default(), &env);
    assert_eq!(
        live_style.paint.background_color,
        ColorRgba::new(17, 138, 178, 255)
    );

    // 3. 类型化 Color::Token 经 lower_typed_inline_to_decls 也读取实时 Theme 覆盖。
    let decls = lower_typed_inline_to_decls(
        Property::Background,
        StyleValue::Color(Color::Token(ColorToken::Primary)),
        false,
    )
    .expect("lower color token");
    let extra: Vec<InlineDecl> = decls.into_iter().map(InlineDecl::from_decl).collect();
    let out = Resolve::run_with_extra_inline(
        ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &Inherited::default(),
            &env,
            ThemeGeneration::INITIAL,
        ),
        &extra,
    )
    .expect("resolve");
    assert_eq!(
        out.style.paint.background_color,
        ColorRgba::new(17, 138, 178, 255)
    );
}

#[test]
fn current_hot_path_trace_equivalence_no_stale_overrides_and_zero_prop_alloc() {
    let env = Environment::new();
    let parent_sheet = CompiledSheet::parse_css(
        ".p { border-color: rgb(255, 0, 0); outline-color: rgb(255, 0, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse parent");
    let direct_sheet = CompiledSheet::parse_css(
        ".a { color: oklch(0.62 0.21 255); border-color: rgb(255, 0, 0); outline-color: rgb(255, 0, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse direct");
    let inherit_sheet = CompiledSheet::parse_css(
        ".b { color: oklch(0.62 0.21 255); border-color: inherit; outline-color: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inherit");

    let p_facts = Facts::standalone(NodeFacts::new("div").with_class("p"));
    let (parent_style, _) =
        resolve_sheet_current(&parent_sheet, &p_facts, &Inherited::default(), &env);
    assert!(
        parent_style.cssom().is_none(),
        "ordinary sRGB CURRENT resolve should not allocate CssomExtras"
    );
    assert!(
        parent_style.prop_state().is_none(),
        "ordinary non-container CURRENT resolve should not allocate PropagationState"
    );

    let child_inherited = Inherited::from_parent(&parent_style);
    let a_facts = Facts::standalone(NodeFacts::new("div").with_class("a"));
    let b_facts = Facts::standalone(NodeFacts::new("div").with_class("b"));

    let layers_a = StyleLayers {
        base: &[],
        components: &[&direct_sheet],
        utilities: &[],
        inline: &[],
    };
    let layers_b = StyleLayers {
        base: &[],
        components: &[&inherit_sheet],
        utilities: &[],
        inline: &[],
    };
    let direct = Resolve::resolve_layers(
        &layers_a,
        &a_facts,
        &child_inherited,
        Some(&parent_style),
        &env,
    )
    .expect("resolve direct");
    let direct_traced = Resolve::resolve_layers_with_trace(
        &layers_a,
        &a_facts,
        &child_inherited,
        Some(&parent_style),
        &env,
    )
    .expect("resolve direct traced");
    let inherited_border = Resolve::resolve_layers(
        &layers_b,
        &b_facts,
        &child_inherited,
        Some(&parent_style),
        &env,
    )
    .expect("resolve inherit");

    assert_eq!(
        direct, direct_traced.style,
        "CURRENT resolve must be observationally identical with and without trace"
    );
    assert_eq!(
        direct, inherited_border,
        "non-sRGB color must not leave stale border/outline color text overrides breaking Eq"
    );
    assert!(direct.computed_text_overrides().is_none());
    assert!(direct.prop_state().is_none());
}

#[test]
fn iacvt_and_cyclic_declarations_mark_written_and_explicit_masks() {
    let env = Environment::new();
    let iacvt_sheet = CompiledSheet::parse_css(
        ".x { background-color: var(--missing); color: var(--missing); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse iacvt");
    let facts = Facts::standalone(NodeFacts::new("div").with_class("x"));
    let layers = StyleLayers {
        base: &[],
        components: &[&iacvt_sheet],
        utilities: &[],
        inline: &[],
    };
    let out =
        Resolve::resolve_layers_with_written(&layers, &facts, &Inherited::default(), None, &env)
            .expect("resolve iacvt");
    assert!(out.written.contains(StandardProperty::BackgroundColor));
    assert!(
        out.written_explicit
            .contains(StandardProperty::BackgroundColor)
    );
    assert!(out.written.contains(StandardProperty::Color));
    assert!(out.written_explicit.contains(StandardProperty::Color));

    // Tier-B 检验 `direction` 的 IACVT 与 `revert` 语义，以及 `font-size` 循环回退。
    let mut full_env = Environment::new();
    full_env.capability = CapabilityMatrix::FULL_CASCADE;
    let dir_sheet = CompiledSheet::parse_css(
        "@property --fs { syntax: '<length>'; inherits: false; initial-value: 10px; }
         .d { direction: var(--missing); --fs: 2em; font-size: var(--fs); }
         .r { direction: revert; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse full");
    let d_facts = Facts::standalone(NodeFacts::new("div").with_class("d"));
    let d_layers = StyleLayers {
        base: &[],
        components: &[&dir_sheet],
        utilities: &[],
        inline: &[],
    };
    let d_out = Resolve::resolve_layers_with_written(
        &d_layers,
        &d_facts,
        &Inherited::default(),
        None,
        &full_env,
    )
    .expect("resolve dir+cyclic");
    assert!(d_out.written.contains(StandardProperty::Direction));
    assert!(d_out.written_explicit.contains(StandardProperty::Direction));
    assert!(d_out.written.contains(StandardProperty::FontSize));
    assert!(d_out.written_explicit.contains(StandardProperty::FontSize));

    let r_facts = Facts::standalone(NodeFacts::new("div").with_class("r"));
    let r_out = Resolve::resolve_layers_with_written(
        &d_layers,
        &r_facts,
        &Inherited::default(),
        None,
        &full_env,
    )
    .expect("resolve revert");
    assert!(!r_out.written_explicit.contains(StandardProperty::Direction));
}

#[test]
fn scope_css_compile_failure_propagates_as_resolve_error_without_poisoning() {
    static BAD_CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static BAD_SCOPE: Sheet =
        Sheet::scope_css(&["bad"], ".bad { perspective: 400px; }", &BAD_CACHE);
    let mut input = ComposeInput::new();
    input.push_scope(SheetRef::new(&BAD_SCOPE));
    let set = Compose::run(input).expect("compose");
    let facts = Facts::standalone(NodeFacts::new("div").with_class("bad"));
    let err = Resolve::run(ResolveInput::new(
        set,
        &facts,
        &Inherited::default(),
        &Environment::new(),
        ThemeGeneration::INITIAL,
    ))
    .expect_err("invalid scope_css must propagate ResolveError::SheetCompile");
    assert!(
        matches!(err, super::ResolveError::SheetCompile(_)),
        "expected SheetCompile, got {err:?}"
    );
    assert!(
        BAD_CACHE.get().is_none(),
        "failed scope_css compilation must not poison OnceLock"
    );
    assert!(set.try_has_container_queries().is_err());
    assert!(set.has_container_queries());
    // Hook miss on ScopeCss must not force compilation.
    assert!(BAD_SCOPE.declares_hook_runtime("bad"));
    assert!(!BAD_SCOPE.declares_hook_runtime("absent"));
}

#[test]
fn ancestor_explicit_initial_custom_prop_blocks_sheet_theme_default_resurrection() {
    let env = Environment::new();
    let parent_sheet = CompiledSheet::parse_css(
        ".p { --color-red-500: initial; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse parent");
    let child_sheet = CompiledSheet::parse_css(
        ".c { background-color: var(--color-red-500, rgb(1, 2, 3)); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse child")
    .with_theme_defaults(&[("--color-red-500", "rgb(255, 0, 0)")])
    .expect("theme defaults");

    let p_facts = Facts::standalone(NodeFacts::new("div").with_class("p"));
    let (parent_style, _) =
        resolve_sheet_current(&parent_sheet, &p_facts, &Inherited::default(), &env);
    let child_inherited = Inherited::from_parent(&parent_style);
    let c_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let (child_style, _) = resolve_sheet_current(&child_sheet, &c_facts, &child_inherited, &env);
    assert_eq!(
        child_style.paint.background_color,
        ColorRgba::new(1, 2, 3, 255),
        "ancestor explicit `--color-red-500: initial` must stay GuaranteedInvalid and use var() fallback rather than resurrecting sheet_theme_defaults"
    );
}

#[test]
fn inline_decl_parse_css_cached_reuses_slice_and_surfaces_errors_without_poisoning() {
    static OK_CACHE: OnceLock<Box<[InlineDecl]>> = OnceLock::new();
    let a = InlineDecl::parse_css_cached(&OK_CACHE, "padding: 8px", CapabilityMatrix::CURRENT)
        .expect("parse cached");
    let b = InlineDecl::parse_css_cached(&OK_CACHE, "padding: 8px", CapabilityMatrix::CURRENT)
        .expect("hit cache");
    assert!(std::ptr::eq(a.as_ptr(), b.as_ptr()));
    assert_eq!(a.len(), 1);

    static ERR_CACHE: OnceLock<Box<[InlineDecl]>> = OnceLock::new();
    let err =
        InlineDecl::parse_css_cached(&ERR_CACHE, "perspective: 400px", CapabilityMatrix::CURRENT);
    assert!(err.is_err());
    assert!(ERR_CACHE.get().is_none());
}

#[test]
fn current_border_color_inherit_under_oklch_has_zero_cssom_box_and_eq_parity() {
    let env = Environment::new();
    let parent_sheet = CompiledSheet::parse_css(".p {}", CapabilityMatrix::CURRENT).expect("p");
    let a_sheet = CompiledSheet::parse_css(
        ".a { color: oklch(0.62 0.21 255); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("a");
    let b_sheet = CompiledSheet::parse_css(
        ".b { color: oklch(0.62 0.21 255); border-color: currentColor; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("b");
    let c_sheet = CompiledSheet::parse_css(
        ".c { color: oklch(0.62 0.21 255); border-color: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("c");

    let p_facts = Facts::standalone(NodeFacts::new("div").with_class("p"));
    let p_layers = StyleLayers {
        base: &[],
        components: &[&parent_sheet],
        utilities: &[],
        inline: &[],
    };
    let p_out = Resolve::resolve_layers_with_written(
        &p_layers,
        &p_facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("parent");
    assert!(p_out.style.cssom().is_none());

    let child_inherited = Inherited::from_parent(&p_out.style);
    let resolve_child = |sheet: &CompiledSheet, cls: &str| {
        let layers = StyleLayers {
            base: &[],
            components: &[sheet],
            utilities: &[],
            inline: &[],
        };
        let facts = Facts::standalone(NodeFacts::new("div").with_class(cls));
        Resolve::resolve_layers_with_written(
            &layers,
            &facts,
            &child_inherited,
            Some(&p_out.style),
            &env,
        )
        .expect("child")
        .style
    };
    let a_style = resolve_child(&a_sheet, "a");
    let b_style = resolve_child(&b_sheet, "b");
    let c_style = resolve_child(&c_sheet, "c");
    assert!(a_style.computed_text_overrides().is_none());
    assert!(b_style.computed_text_overrides().is_none());
    assert!(c_style.computed_text_overrides().is_none());
    assert!(a_style.color_css().is_none());
    assert!(c_style.color_css().is_none());
    assert_eq!(a_style, b_style);
    assert_eq!(a_style, c_style);
}

#[test]
fn current_unitless_line_height_and_animate_spin_do_not_box_cssom_extras() {
    let env = Environment::new();
    let sheet = CompiledSheet::parse_css(
        ".a { line-height: 1.5; --animate-spin: spin 2s linear infinite; animation: var(--animate-spin); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse");
    let layers = StyleLayers {
        base: &[],
        components: &[&sheet],
        utilities: &[],
        inline: &[],
    };
    let parent_out = Resolve::resolve_layers_with_written(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("a")),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("parent");
    assert!(
        parent_out.style.cssom().is_none(),
        "unitless line-height: 1.5 and animate-spin must not allocate CssomExtras in CURRENT"
    );
    let effects = parent_out.style.effects.as_deref().expect("effects");
    assert_eq!(effects.animation_duration.millis(), 2000);
    assert_eq!(
        effects.animation_easing,
        Some(super::TransitionEasing::LINEAR)
    );
    let child_inherited = Inherited::from_parent(&parent_out.style);
    let child_out = Resolve::resolve_layers_with_written(
        &StyleLayers::default(),
        &Facts::standalone(NodeFacts::new("span")),
        &child_inherited,
        Some(&parent_out.style),
        &env,
    )
    .expect("child");
    assert!(
        child_out.style.cssom().is_none(),
        "descendant inheriting unitless line-height: 1.5 must not allocate CssomExtras"
    );
}

#[test]
fn descendant_without_custom_decls_reuses_parent_custom_props_arc_ptr_eq() {
    let mut env = Environment::new();
    env.theme_vars = Arc::new(crate::theme::Theme::light().to_cascade_theme_vars());
    let mut tree = ElementTree::new();
    let root_id = tree.add_node(None, NodeFacts::new("div")).expect("root");
    let child_id = tree
        .add_node(Some(root_id), NodeFacts::new("div"))
        .expect("child");
    let grand_id = tree
        .add_node(Some(child_id), NodeFacts::new("div").with_class("r"))
        .expect("grand");
    let tree = Arc::new(tree);

    let root_facts = Facts::in_tree(Arc::clone(&tree), root_id);
    let root_out = Resolve::resolve_layers_with_written(
        &StyleLayers::default(),
        &root_facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("root");
    let root_custom = root_out
        .style
        .custom
        .as_ref()
        .expect("root theme_vars populated");

    let child_facts = Facts::in_tree(Arc::clone(&tree), child_id);
    let child_inherited = Inherited::from_parent(&root_out.style);
    let child_out = Resolve::resolve_layers_with_written(
        &StyleLayers::default(),
        &child_facts,
        &child_inherited,
        Some(&root_out.style),
        &env,
    )
    .expect("child");
    let child_custom = child_out.style.custom.as_ref().expect("child custom");
    assert!(
        Arc::ptr_eq(root_custom, child_custom),
        "descendant without custom declarations must reuse parent Arc<CustomProps>"
    );

    // Tier 2: descendant with a registered `@property` rule still reuses parent's unregistered `Arc<CustomProps>`.
    let reg_sheet = CompiledSheet::parse_css(
        "@property --tw-ring { syntax: '<length>'; inherits: false; initial-value: 0px; } .r { --tw-ring: 2px; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("reg");
    let grand_facts = Facts::in_tree(tree, grand_id);
    let grand_inherited = Inherited::from_parent(&child_out.style);
    let grand_layers = StyleLayers {
        base: &[],
        components: &[],
        utilities: &[&reg_sheet],
        inline: &[],
    };
    let grand_out = Resolve::resolve_layers_with_written(
        &grand_layers,
        &grand_facts,
        &grand_inherited,
        Some(&child_out.style),
        &env,
    )
    .expect("grand");
    let grand_custom = grand_out.style.custom.as_ref().expect("grand custom");
    assert!(
        Arc::ptr_eq(root_custom, grand_custom),
        "descendant declaring only registered @property must still reuse parent Arc<CustomProps>"
    );
}

#[test]
fn current_rejects_out_of_range_grid_integers_and_custom_transition_targets_and_unwired_pseudos() {
    assert!(
        CompiledSheet::parse_css(
            ".g { grid-template-columns: repeat(70000, 10px); }",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    assert!(
        CompiledSheet::parse_css(
            ".g { grid-column-start: 70000; }",
            CapabilityMatrix::CURRENT
        )
        .is_err()
    );
    assert!(
        CompiledSheet::parse_css(".g { grid-column: 1 / 70000; }", CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        CompiledSheet::parse_css(
            ".g { grid-column-start: span 70000; }",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    // S06 已放行全部自定义属性过渡目标（含已注册 `@property` 动画）。
    assert!(
        CompiledSheet::parse_css(
            ".t { transition-property: --fg; }",
            CapabilityMatrix::CURRENT
        )
        .is_ok()
    );
    assert!(
        CompiledSheet::parse_css(".t { transition: --fg 150ms; }", CapabilityMatrix::CURRENT)
            .is_ok()
    );
    for sel in [".p:default", ".p:user-valid", ".p:user-invalid", ".p:inert"] {
        let css = format!("{sel} {{ color: red; }}");
        assert!(
            CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).is_err(),
            "{sel} must be rejected in CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE).is_ok(),
            "{sel} must stay accepted in FULL_CASCADE"
        );
    }
}

#[test]
fn theme_explicit_overrides_project_into_cascade_theme_vars_without_altering_defaults() {
    use crate::token::{
        FontSizeToken, RadiusToken, RadiusValue, SpacingToken, TokenId, TokenValue,
    };

    fn lookup<'a>(vars: &'a super::ThemeVars, name: &str) -> Option<&'a str> {
        super::CustomPropId::lookup_existing(name).and_then(|id| vars.get(id))
    }
    let light_vars = crate::theme::Theme::light().to_cascade_theme_vars();
    assert_eq!(lookup(&light_vars, "--spacing"), Some("0.25rem"));
    assert_eq!(lookup(&light_vars, "--radius"), Some("10px"));
    assert_eq!(lookup(&light_vars, "--radius-md"), Some("8px"));
    assert_eq!(lookup(&light_vars, "--primary"), Some("rgb(23, 23, 23)"));
    assert_eq!(lookup(&light_vars, "--text-base"), None);

    let mut custom = crate::theme::Theme::light();
    custom
        .set(
            TokenId::Radius(RadiusToken::Medium),
            TokenValue::Radius(RadiusValue::Points(20)),
        )
        .expect("set radius");
    custom
        .set(
            TokenId::FontSize(FontSizeToken::Base),
            TokenValue::FontSize(18),
        )
        .expect("set font size");
    custom
        .set(
            TokenId::Spacing(SpacingToken::Step1),
            TokenValue::Spacing(8),
        )
        .expect("set spacing");
    let custom_vars = custom.to_cascade_theme_vars();
    assert_eq!(lookup(&custom_vars, "--radius-md"), Some("20px"));
    assert_eq!(lookup(&custom_vars, "--text-base"), Some("18px"));
    assert_eq!(lookup(&custom_vars, "--spacing"), Some("8px"));
    assert_eq!(lookup(&custom_vars, "--radius-lg"), Some("10px"));

    let mut rad_override = crate::theme::Theme::light();
    rad_override
        .set(
            TokenId::Radius(RadiusToken::None),
            TokenValue::Radius(RadiusValue::Points(4)),
        )
        .expect("set radius none");
    rad_override
        .set(
            TokenId::Radius(RadiusToken::Full),
            TokenValue::Radius(RadiusValue::Points(12)),
        )
        .expect("set radius full");
    rad_override
        .set(
            TokenId::Radius(RadiusToken::Medium),
            TokenValue::Radius(RadiusValue::Full),
        )
        .expect("set radius md full");
    let rad_vars = rad_override.to_cascade_theme_vars();
    assert_eq!(lookup(&rad_vars, "--radius-none"), Some("4px"));
    assert_eq!(lookup(&rad_vars, "--radius-full"), Some("12px"));
    assert_eq!(
        lookup(&rad_vars, "--radius-md"),
        Some("calc(infinity * 1px)")
    );
}

#[test]
fn current_cursor_inherit_and_unset_reject_full_cascade_parent_url_cursor() {
    let full_env = Environment::full_cascade();
    let parent_sheet = CompiledSheet::parse_css(
        r#".p { cursor: url("a.png"), pointer; }"#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("full parse");
    let parent_layers = StyleLayers {
        base: &[],
        components: &[&parent_sheet],
        utilities: &[],
        inline: &[],
    };
    let parent_out = Resolve::resolve_layers_with_written(
        &parent_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("p")),
        &Inherited::default(),
        None,
        &full_env,
    )
    .expect("parent full resolve");
    assert_eq!(parent_out.style.props.cursor, super::CursorVal::Pointer);

    let current_env = Environment::new();
    let child_inherited = Inherited::from_parent(&parent_out.style);
    for decl in [".c { cursor: inherit; }", ".c { cursor: unset; }"] {
        let child_sheet =
            CompiledSheet::parse_css(decl, CapabilityMatrix::CURRENT).expect("child parse");
        let child_layers = StyleLayers {
            base: &[],
            components: &[&child_sheet],
            utilities: &[],
            inline: &[],
        };
        let err = Resolve::resolve_layers_with_written(
            &child_layers,
            &Facts::standalone(NodeFacts::new("div").with_class("c")),
            &child_inherited,
            Some(&parent_out.style),
            &current_env,
        )
        .expect_err("CURRENT must reject inheriting a FULL_CASCADE url() cursor");
        assert!(
            matches!(err, super::ResolveError::Capability(_)),
            "expected CapabilityError for `{decl}`, got {err:?}"
        );
    }
}

#[test]
fn compiled_class_sheet_interner_isolates_distinct_sheets_and_lowered_tailwind_pool() {
    let sheet_a =
        CompiledSheet::parse_css(".r3-iso-card { opacity: 0.25; }", CapabilityMatrix::CURRENT)
            .expect("sheet_a");
    let sheet_b =
        CompiledSheet::parse_css(".r3-iso-card { opacity: 0.75; }", CapabilityMatrix::CURRENT)
            .expect("sheet_b");
    let a = Sheet::try_intern_compiled_class(&["r3-iso-card"], sheet_a).expect("intern a");
    let b = Sheet::try_intern_compiled_class(&["r3-iso-card"], sheet_b).expect("intern b");
    assert!(
        !std::ptr::eq(a, b),
        "distinct compiled sheets sharing a token must not alias"
    );
    let env = Environment::new();
    let resolve_op = |sheet: &'static Sheet| {
        let compiled = sheet.try_compiled_ref().expect("ok").expect("compiled");
        let layers = StyleLayers {
            base: &[],
            components: &[compiled],
            utilities: &[],
            inline: &[],
        };
        Resolve::resolve_layers_with_written(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class("r3-iso-card")),
            &Inherited::default(),
            None,
            &env,
        )
        .expect("resolve")
        .style
        .paint
        .opacity
        .to_f32()
    };
    assert!((resolve_op(a) - 0.25).abs() < 0.01);
    assert!((resolve_op(b) - 0.75).abs() < 0.01);

    let custom_bg =
        CompiledSheet::parse_css(".bg-red-500 { opacity: 0.2; }", CapabilityMatrix::CURRENT)
            .expect("custom bg");
    let custom_sheet =
        Sheet::try_intern_compiled_class(&["bg-red-500"], custom_bg).expect("intern custom bg");
    let lowered_sheet = Sheet::try_intern_lowered_class_with(&["bg-red-500"], || {
        CompiledSheet::parse_css(
            ".bg-red-500 { background-color: #ef4444; }",
            CapabilityMatrix::CURRENT,
        )
        .map_err(|e| e.to_string())
    })
    .expect("compile lowered bg")
    .expect("intern lowered bg");
    assert!(
        !std::ptr::eq(custom_sheet, lowered_sheet),
        "direct compiled class sheet must not poison the lowered Tailwind pool"
    );
}

#[test]
fn current_rejects_standalone_svg_or_decoration_transition_targets_while_allowing_tailwind_colors()
{
    // S06 已放行独立 `fill`/`stroke`/`text-decoration-color` 过渡目标。
    for prop in ["fill", "stroke", "text-decoration-color"] {
        let css = format!(".t {{ transition-property: {prop}; }}");
        assert!(
            CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).is_ok(),
            "S06 must accept `{prop}` as a standalone transition-property target"
        );
    }
    let tw_colors = ".t { transition-property: color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to; }";
    assert!(
        CompiledSheet::parse_css(tw_colors, CapabilityMatrix::CURRENT).is_ok(),
        "Tailwind transition-colors companion list must remain accepted in CURRENT"
    );
}

#[test]
fn components_and_base_important_revert_layer_sets_reverted_utilities_or_above_even_with_base_fallback()
 {
    let env = Environment::new();
    let base_green = CompiledSheet::parse_css(
        ".box { background-color: rgb(0, 128, 0); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base_green");
    let comp_rev_imp = CompiledSheet::parse_css(
        ".box { background-color: revert-layer !important; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("comp_rev_imp");
    let comp_dir_rev_imp = CompiledSheet::parse_css(
        ".box { direction: revert-layer !important; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("comp_dir_rev_imp");
    let base_rev_imp = CompiledSheet::parse_css(
        ".box { background-color: revert-layer !important; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base_rev_imp");
    let inline_rev_imp = InlineDecl::parse_css(
        "background-color: revert-layer !important; color: revert-layer !important",
        CapabilityMatrix::CURRENT,
    )
    .expect("inline_rev_imp");
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));

    // Components !important revert-layer without Base rule still marks reverted_utilities_or_above.
    let out_comp_only = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&comp_rev_imp],
            utilities: &[],
            inline: &[],
        },
        &facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("comp_only");
    assert!(
        out_comp_only
            .reverted_utilities_or_above
            .contains(StandardProperty::BackgroundColor)
    );
    let out_dir_rev = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&comp_dir_rev_imp],
            utilities: &[],
            inline: &[],
        },
        &facts,
        &Inherited::default(),
        None,
        &Environment::full_cascade(),
    )
    .expect("dir_rev");
    assert!(
        out_dir_rev
            .reverted_utilities_or_above
            .contains(StandardProperty::Direction)
    );

    // Components !important revert-layer with a lower Base fallback rule wins Base AND marks reverted_utilities_or_above.
    let out_with_base = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[&base_green],
            components: &[&comp_rev_imp],
            utilities: &[],
            inline: &[],
        },
        &facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("with_base");
    assert_eq!(
        out_with_base.style.paint.background_color.0,
        [0, 128, 0, 255]
    );
    assert!(
        out_with_base
            .written
            .contains(StandardProperty::BackgroundColor)
    );
    assert!(
        out_with_base
            .written_utilities_or_above
            .contains(StandardProperty::BackgroundColor)
    );
    assert!(
        out_with_base
            .reverted_utilities_or_above
            .contains(StandardProperty::BackgroundColor)
    );

    // Base !important revert-layer also reverts Utilities/legacy.
    let out_base_imp = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[&base_rev_imp],
            components: &[],
            utilities: &[],
            inline: &[],
        },
        &facts,
        &Inherited::default(),
        None,
        &env,
    )
    .expect("base_imp");
    assert!(
        out_base_imp
            .reverted_utilities_or_above
            .contains(StandardProperty::BackgroundColor)
    );

    // Negative control: Inline !important revert-layer reverts only Inline, NOT Utilities/legacy.
    let mut legacy = super::LegacyCoexistence::EMPTY;
    legacy.color = Some([12, 34, 56, 255]);
    let ss = StyleSet::EMPTY;
    let out_inline_imp = Resolve::run_with_coexistence(
        ResolveInput::new(
            ss,
            &facts,
            &Inherited::default(),
            &env,
            ThemeGeneration::INITIAL,
        ),
        legacy,
        &inline_rev_imp,
    )
    .expect("inline_imp");
    assert!(
        !out_inline_imp
            .reverted_utilities_or_above
            .contains(StandardProperty::BackgroundColor)
    );
    assert!(
        !out_inline_imp
            .reverted_utilities_or_above
            .contains(StandardProperty::Color)
    );
    assert_eq!(out_inline_imp.style.text.color.0, [12, 34, 56, 255]);
}

#[test]
fn current_transition_property_gradient_custom_props_are_case_sensitive_and_supports_typed_inline_matches_lowering()
 {
    // S06 已放行任意合法 CSS `<custom-ident>` 自定义属性过渡目标（保留大小写敏感语义）。
    assert!(
        CompiledSheet::parse_css(
            ".t { transition-property: color, --TW-GRADIENT-FROM; }",
            CapabilityMatrix::CURRENT,
        )
        .is_ok(),
        "S06 accepts custom property names in transition-property"
    );
    assert!(
        CompiledSheet::parse_css(
            ".t { transition-property: color, TEXT-DECORATION-COLOR, --tw-gradient-from; }",
            CapabilityMatrix::CURRENT,
        )
        .is_ok(),
        "standard CSS identifiers remain ASCII case-insensitive while lowercase --tw-gradient-from is accepted"
    );

    use crate::token::ShadowToken;
    use crate::{Color, ContainerType, Length, Overflow, Property, StyleValue};
    let samples = [
        (Property::Opacity, StyleValue::Opacity(50)),
        (Property::Width, StyleValue::Length(Length::px(24.0))),
        (
            Property::TextColor,
            StyleValue::Color(Color::Literal([1, 2, 3, 255])),
        ),
        (Property::OverflowX, StyleValue::Overflow(Overflow::Hidden)),
        (
            Property::TextColor,
            StyleValue::Color(Color::Token(crate::ColorToken::Foreground)),
        ),
        (
            Property::Shadow,
            StyleValue::Token(crate::TokenId::Shadow(ShadowToken::Medium)),
        ),
        (
            Property::Container,
            StyleValue::Container(ContainerType::InlineSize),
        ),
        (Property::Opacity, StyleValue::Opacity(80)),
    ];
    for (prop, val) in samples {
        let supported = super::supports_typed_inline_decl(prop, val);
        let lowered = !super::lower_typed_inline_to_decls(prop, val, false)
            .expect("lower_typed_inline_to_decls must not fail on small sample")
            .is_empty();
        assert_eq!(
            supported, lowered,
            "supports_typed_inline_decl must agree with lower_typed_inline_to_decls for ({prop:?}, {val:?})"
        );
    }
}

#[test]
fn reverted_inherited_color_propagates_to_descendants_via_written_inherited() {
    let mut env = Environment::new();
    env.color_scheme = super::ColorSchemePref::Dark;
    let rev_inline =
        InlineDecl::parse_css("color: revert", CapabilityMatrix::CURRENT).expect("rev");
    let parent_out = Resolve::run_with_extra_inline(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("div")),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ),
        &rev_inline,
    )
    .expect("parent");
    assert!(
        parent_out
            .reverted_utilities_or_above
            .contains(StandardProperty::Color)
    );
    assert!(
        parent_out
            .style
            .written_inherited()
            .contains(StandardProperty::Color),
        "reverted inherited `color` must propagate via `written_inherited` to descendants"
    );
    let child_inherited = Inherited::from_parent(&parent_out.style);
    let child_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("span")),
            &child_inherited,
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(&parent_out.style),
    )
    .expect("child");
    assert!(child_out.written.contains(StandardProperty::Color));
    assert_eq!(child_out.style.text.color, parent_out.style.text.color);
}

#[test]
fn cyclic_font_size_and_line_height_after_revert_layer_preserve_reverted_utilities_or_above() {
    let env = Environment::new();
    let base_fs = CompiledSheet::parse_css(
        "@property --cyc-fs { syntax: '<length>'; inherits: false; initial-value: 10px; } .box { --cyc-fs: 2em; font-size: var(--cyc-fs); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("base_fs");
    let util_rev_fs = CompiledSheet::parse_css(
        ".box { font-size: revert-layer; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("util_rev_fs");

    let base_lh = CompiledSheet::parse_css(
        "@property --cyc-lh { syntax: '<length>'; inherits: false; initial-value: 10px; } .box { --cyc-lh: 2lh; line-height: var(--cyc-lh); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("base_lh");
    let util_rev_lh = CompiledSheet::parse_css(
        ".box { line-height: revert-layer; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("util_rev_lh");

    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let mut inherited = Inherited::root(&env);
    inherited.font_size = super::FixedPx::from_px_i32(14);

    let legacy_fs = super::LegacyCoexistence {
        font_size_unscaled: Some(18.0),
        ..super::LegacyCoexistence::EMPTY
    };
    let out_fs = super::resolve::resolve_layers_with_coexistence_inner(
        &StyleLayers {
            base: &[&base_fs],
            components: &[],
            utilities: &[&util_rev_fs],
            inline: &[],
        },
        legacy_fs,
        &facts,
        &inherited,
        None,
        &env,
        None,
    )
    .expect("resolve fs cycle");
    assert!(
        out_fs
            .reverted_utilities_or_above
            .contains(StandardProperty::FontSize),
        "cyclic font-size after utilities revert-layer must retain reverted_utilities_or_above"
    );
    assert!(
        out_fs
            .written_utilities_or_above
            .contains(StandardProperty::FontSize)
    );
    assert_eq!(out_fs.style.text.font_size, inherited.font_size);

    let full_env = Environment::full_cascade();
    let legacy_lh = super::LegacyCoexistence {
        line_height: Some(1.75),
        ..super::LegacyCoexistence::EMPTY
    };
    let out_lh = super::resolve::resolve_layers_with_coexistence_inner(
        &StyleLayers {
            base: &[&base_lh],
            components: &[],
            utilities: &[&util_rev_lh],
            inline: &[],
        },
        legacy_lh,
        &facts,
        &inherited,
        None,
        &full_env,
        None,
    )
    .expect("resolve lh cycle");
    assert!(
        out_lh
            .reverted_utilities_or_above
            .contains(StandardProperty::LineHeight),
        "cyclic line-height after utilities revert-layer must retain reverted_utilities_or_above"
    );
    assert!(
        out_lh
            .written_utilities_or_above
            .contains(StandardProperty::LineHeight)
    );
    assert_eq!(out_lh.style.text.line_height, inherited.line_height);

    // 根节点仅命中非继承旧字号/行高时，本元素 `style` 消费旧值，而 `descendant_style()` 与干净根节点等价
    // 且不得改写供后代 `rem`/`rlh` 使用的 `root_font_size_px`/`root_line_height_px`。
    let mut root_tree = ElementTree::new();
    let root_id = root_tree
        .add_node(None, NodeFacts::new("view"))
        .expect("root");
    let root_facts = Facts::in_tree(Arc::new(root_tree), root_id);
    let root_inherited = Inherited::root(&env);
    let clean_root = super::resolve::resolve_layers_with_coexistence_inner(
        &StyleLayers::default(),
        super::LegacyCoexistence::EMPTY,
        &root_facts,
        &root_inherited,
        None,
        &env,
        None,
    )
    .expect("clean root");
    let root_out = super::resolve::resolve_layers_with_coexistence_inner(
        &StyleLayers::default(),
        super::LegacyCoexistence {
            font_size_unscaled: Some(24.0),
            line_height: Some(2.5),
            ..super::LegacyCoexistence::EMPTY
        },
        &root_facts,
        &root_inherited,
        None,
        &env,
        None,
    )
    .expect("root legacy");
    assert_eq!(root_out.style.text.font_size, FixedPx::from_px_i32(24));
    assert!(!std::ptr::eq(root_out.descendant_style(), &root_out.style));
    let child_inherited = Inherited::from_parent(root_out.descendant_style());
    assert_eq!(
        child_inherited,
        Inherited::from_parent(clean_root.descendant_style())
    );
    assert_eq!(
        child_inherited.root_font_size_px, None,
        "non-inheriting legacy font-size on root must not pollute root_font_size_px"
    );
    assert_eq!(
        child_inherited.root_line_height_px, None,
        "non-inheriting legacy font-size/line-height on root must not pollute root_line_height_px"
    );
    assert_eq!(
        child_inherited.written_inherited(),
        WrittenProperties::EMPTY
    );
}
