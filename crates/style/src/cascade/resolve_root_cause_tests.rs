//! 级联与 resolve 系统性根因回归测试（覆盖文法统一、两阶段自定义属性、
//! token 边界、数学量纲、简写多图层、Color 4/5 广色域与强制颜色）。

use std::sync::Arc;

use super::{
    AlignVal, AspectRatioVal, BlendModeVal, CapabilityMatrix, CascadeDirection,
    CascadePseudoElement, ColorRgba, CompiledSheet, ElementTree, Environment, Facts, FixedFactor,
    FixedPercent, FixedPx, FontStyleVal, ForcedColorsPref, GridAutoFlowVal, ImageRenderingVal,
    Inherited, LengthPercentage, LengthPercentageOrAuto, NodeFacts, Parse, ParseInput,
    PseudoStateFlags, Resolve, ResolveTrace, SizeValue, StyleLayers, ThemeVars, ZIndexVal,
};
use crate::cascade::types::DeferredMathNode;

fn resolve_box(css: &str, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let util = [&sheet];
    let layers = StyleLayers {
        utilities: &util,
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_classes(["box"]));
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env)
        .expect("resolve")
}

fn supports_full(condition: &str) -> bool {
    let css = format!("@supports {condition} {{ .box {{ z-index: 7; }} }}");
    let tr = resolve_box(&css, &Environment::full_cascade());
    tr.style.layout.z_index == ZIndexVal::Integer(7)
}

#[test]
fn post_var_iacvt_and_unified_grammar_validation() {
    let env = Environment::full_cascade();

    // 1. 经 `var()` 展开的字符串槽位必须经受与直接声明等价的严格文法校验，非法时触发 IACVT。
    let tr_iacvt = resolve_box(
        r#"
        .box {
            --bad-grid: foo bar baz;
            --bad-tf: notafunc(10px);
            --bad-anim: sideways;
            --bad-cname: default;
            --bad-shadow: 1px 2px red 3px;
            --bad-origin: top 10px;
            grid-template-columns: 100px;
            grid-template-columns: var(--bad-grid);
            transform: translateX(10px);
            transform: var(--bad-tf);
            animation-direction: reverse;
            animation-direction: var(--bad-anim);
            container-name: card;
            container-name: var(--bad-cname);
            box-shadow: 2px 2px rgb(0, 0, 0);
            box-shadow: var(--bad-shadow);
            transform-origin: 10px 20px;
            transform-origin: var(--bad-origin);
        }
        "#,
        &env,
    );
    assert_eq!(tr_iacvt.computed_value("grid-template-columns"), "none");
    assert_eq!(tr_iacvt.computed_value("transform"), "none");
    assert_eq!(tr_iacvt.computed_value("animation-direction"), "normal");
    assert_eq!(tr_iacvt.computed_value("container-name"), "none");
    assert_eq!(tr_iacvt.computed_value("box-shadow"), "none");
    assert_eq!(tr_iacvt.computed_value("transform-origin"), "50% 50%");

    // 2. `@supports` 拒绝已被 CSS 移除或跨轴/跨属性的非法值，并接受合法 Chrome 158 文法。
    for rejected in [
        "(outline-color: invert)",
        "(width: fit-content(100px))",
        "(align-content: self-start)",
        "(align-content: safe normal)",
        "(align-content: legacy center)",
        "(place-items: legacy center)",
        "(user-select: contain)",
        "(background-position-x: top)",
        "(background-position-x: x-start)",
        "(background-clip: fill-box)",
        "(background-origin: stroke-box)",
        "(mix-blend-mode: multiply, screen)",
        "(mix-blend-mode: plus-darker)",
        "(background-blend-mode: plus-lighter)",
        "(font-style: oblique 95deg)",
        "(font-style: oblique -95deg)",
        "(font-family: initial, sans-serif)",
        "(container-name: initial foo)",
        "(container-name: default)",
        "(transform-origin: top 10px)",
        "(box-shadow: 1px 2px red 3px)",
        "selector(:is(.a, :unknown-foo))",
        "selector(:is())",
    ] {
        assert!(
            !supports_full(rejected),
            "@supports {rejected} must be false"
        );
    }
    assert!(
        CompiledSheet::parse_css(
            "@supports (color: red;) { .box { z-index: 7; } }",
            CapabilityMatrix::CURRENT,
        )
        .is_err(),
        "@supports (color: red;) must remain rejected at parse time under CURRENT"
    );
    assert!(
        !supports_full("(color: red;)"),
        "@supports (color: red;) must evaluate false as <general-enclosed> under FULL_CASCADE"
    );
    assert!(
        supports_full("not (color: red;)"),
        "@supports not (color: red;) must evaluate true under FULL_CASCADE"
    );
    assert!(
        !super::matcher_conditions::eval_supports_condition(
            &zenui_css_value_parse::at_rule::SupportsCondition::Declaration {
                property: "color".to_owned(),
                value: "red;".to_owned(),
            },
            CapabilityMatrix::FULL_CASCADE,
        ),
        "direct SupportsCondition with trailing semicolon must evaluate false"
    );

    for accepted in [
        "(background-image: radial-gradient(circle at center, red, blue))",
        "(background-image: conic-gradient(from 45deg, red, yellow, green))",
        "(background-image: linear-gradient(red, 25%, blue))",
        "(font-size: xxx-large)",
        "(font-style: oblique 15deg)",
        "(font-style: oblique 90deg)",
        "(flex-basis: content)",
        "(grid-auto-flow: dense row)",
        "(stroke-width: calc(2))",
        "(background-blend-mode: multiply, screen)",
        "(mix-blend-mode: plus-lighter)",
        "(rotate: x 45deg)",
        "(translate: 10px 20px 30px)",
        "(scale: 2 3 4)",
        "(content: open-quote)",
        "(content: \"hi\" / \"alt\")",
        "(text-decoration-thickness: from-font)",
        "(text-decoration-line: blink)",
        "(text-align: match-parent)",
        "(text-transform: full-width)",
        "(word-break: break-word)",
        "(resize: block)",
        "(pointer-events: visiblePainted)",
        "(fill: context-fill)",
        "(stroke: url(#grad))",
        "(image-rendering: crisp-edges)",
        "(place-content: safe center)",
        "(place-items: first baseline)",
        "(place-content: safe center start)",
        "(place-items: center legacy right)",
        "(background-position-x: right 10px)",
        "(background-position: right 10px bottom 20px)",
        "(background-position: left top, right bottom)",
        "(background: url(a.png) right 10px bottom 20px / cover no-repeat)",
        "(text-wrap: wrap balance)",
        "(white-space: preserve nowrap)",
        "(text-decoration: blink)",
        "selector(:is(.a, .b))",
    ] {
        assert!(supports_full(accepted), "@supports {accepted} must be true");
    }

    // 3. 验证新增枚举/值在求值器中真实生效而非仅通过语法校验。
    let tr_eval = resolve_box(
        r#"
        .box {
            font-size: xxx-large;
            font-style: oblique 15deg;
            flex-basis: content;
            grid-auto-flow: dense row;
            mix-blend-mode: plus-lighter;
            background-blend-mode: multiply, screen;
            background-image: radial-gradient(circle at center, red, blue);
            text-decoration-line: blink;
            text-align: match-parent;
            text-transform: full-width;
            word-break: break-word;
            resize: inline;
            pointer-events: visiblePainted;
            image-rendering: crisp-edges;
            rotate: x 45deg;
            content: "hi" / "alt";
            stroke-width: calc(2 + 1);
            align-content: safe center;
        }
        "#,
        &env,
    );
    assert_eq!(tr_eval.style.text.font_size, FixedPx::from_px_i32(48));
    assert_eq!(tr_eval.style.text.font_style, FontStyleVal::Oblique);
    assert_eq!(tr_eval.computed_value("flex-basis"), "content");
    assert_eq!(
        tr_eval.style.layout.grid_auto_flow,
        GridAutoFlowVal::RowDense
    );
    assert_eq!(
        tr_eval
            .style
            .effects
            .as_ref()
            .expect("effects")
            .mix_blend_mode,
        BlendModeVal::PlusLighter
    );
    assert_eq!(
        tr_eval.style.paint.background_blend_mode,
        BlendModeVal::Multiply
    );
    assert!(
        tr_eval
            .computed_value("background-image")
            .contains("radial-gradient")
    );
    assert_eq!(tr_eval.computed_value("text-decoration-line"), "blink");
    // CSS Text 3 `text-align: match-parent` 在非根元素上按父级方向与 `text-align: start` 解析为物理 `left`。
    assert_eq!(tr_eval.computed_value("text-align"), "left");
    assert_eq!(tr_eval.computed_value("text-transform"), "full-width");
    assert_eq!(tr_eval.computed_value("word-break"), "break-word");
    assert_eq!(tr_eval.computed_value("resize"), "inline");
    assert_eq!(tr_eval.computed_value("pointer-events"), "visiblepainted");
    assert_eq!(
        tr_eval.style.props.image_rendering,
        ImageRenderingVal::CrispEdges
    );
    assert_eq!(tr_eval.computed_value("rotate"), "x 45deg");
    assert_eq!(tr_eval.computed_value("stroke-width"), "3px");
    assert_eq!(tr_eval.style.layout.align_content, AlignVal::Center);
}

#[test]
fn two_phase_custom_props_chains_cycles_text_scale_and_light_dark() {
    let env = Environment::full_cascade();

    // 1. 多跳 font-size 依赖链 `--len-a -> --len-b` 必须在 font-size 定稿后完整重求值。
    let tr_chain = resolve_box(
        r#"
        @property --len-a { syntax: "<length>"; inherits: false; initial-value: 0px; }
        @property --len-b { syntax: "<length>"; inherits: false; initial-value: 0px; }
        .box {
            font-size: 20px;
            --len-a: 2em;
            --len-b: calc(var(--len-a) + 1em);
            padding-top: var(--len-b);
        }
        "#,
        &env,
    );
    assert_eq!(tr_chain.computed_value("--len-a"), "40px");
    assert_eq!(tr_chain.computed_value("--len-b"), "60px");
    assert_eq!(
        tr_chain.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(60))
    );

    // 2. 链式 `light-dark()` `@property <color>` 在 `color-scheme` 定稿后传播至下游。
    let tr_ld = resolve_box(
        r#"
        @property --c1 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --c2 { syntax: "<color>"; inherits: true; initial-value: black; }
        .box {
            color-scheme: dark;
            --c1: light-dark(rgb(10, 20, 30), rgb(40, 50, 60));
            --c2: var(--c1);
            background-color: var(--c2);
        }
        "#,
        &env,
    );
    assert_eq!(
        tr_ld.style.paint.background_color,
        ColorRgba::new(40, 50, 60, 255)
    );

    // 3. 未激活回退分支中的 `em` 注册属性不得误判为 `font-size` 环。
    let tr_non_cycle = resolve_box(
        r#"
        @property --em-len { syntax: "<length>"; inherits: false; initial-value: 1px; }
        .box {
            --ok: 24px;
            --em-len: 2em;
            font-size: var(--ok, var(--em-len));
            padding-top: var(--em-len);
        }
        "#,
        &env,
    );
    assert_eq!(tr_non_cycle.style.text.font_size, FixedPx::from_px_i32(24));
    assert_eq!(
        tr_non_cycle.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(48))
    );

    // 4. `var()` 展开为 `revert-layer` 时不残留旧层 raw，且暴露的 `font-size` 环会被正确检测。
    let tr_revert = resolve_box(
        r#"
        @property --sz { syntax: "<length>"; inherits: false; initial-value: 10px; }
        @layer base {
            .box { --sz: 2em; font-size: 30px; }
        }
        @layer override {
            .box { --sz: 12px; --sz: var(--missing, revert-layer); }
        }
        "#,
        &env,
    );
    assert_eq!(tr_revert.computed_value("--sz"), "60px");

    let tr_revert_cycle = resolve_box(
        r#"
        @property --sz { syntax: "<length>"; inherits: false; initial-value: 10px; }
        @layer base {
            .box { --sz: 2em; font-size: var(--sz); }
        }
        @layer override {
            .box { font-size: var(--missing, revert-layer); }
        }
        "#,
        &env,
    );
    // 环打断后 `--sz` 退回 `@property` 初始值 `10px`，`font-size` 按 IACVT `unset` 继承 `16px`。
    assert_eq!(
        tr_revert_cycle.style.text.font_size,
        FixedPx::from_px_i32(16)
    );
    assert_eq!(tr_revert_cycle.computed_value("--sz"), "10px");

    // 5. `text_scale = 2.0` 下 `@property <length>` 绝不双重缩放 `1rem`，且 `16px` 正确区分字体与布局。
    let scaled_env = Environment {
        text_scale: FixedFactor::from_f64(2.0),
        ..Environment::full_cascade()
    };
    let tr_scaled = resolve_box(
        r#"
        @property --fs-rem { syntax: "<length>"; inherits: true; initial-value: 0px; }
        @property --fs-px { syntax: "<length>"; inherits: true; initial-value: 0px; }
        .box {
            --fs-rem: 1rem;
            --fs-px: 16px;
            font-size: var(--fs-rem);
            padding-top: var(--fs-rem);
            padding-bottom: var(--fs-px);
        }
        "#,
        &scaled_env,
    );
    assert_eq!(tr_scaled.style.text.font_size, FixedPx::from_px_i32(32));
    assert_eq!(
        tr_scaled.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(32))
    );
    assert_eq!(
        tr_scaled.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    let tr_scaled_px_fs = resolve_box(
        r#"
        @property --fs-px { syntax: "<length>"; inherits: true; initial-value: 0px; }
        .box {
            --fs-px: 16px;
            font-size: var(--fs-px);
        }
        "#,
        &scaled_env,
    );
    assert_eq!(
        tr_scaled_px_fs.style.text.font_size,
        FixedPx::from_px_i32(32)
    );

    // 6. `@property <color>` 中 `color-mix(..., light-dark(...), currentColor)` 继承时保留
    // 声明处 `color-scheme` 对 `light-dark()` 的选择，同时保留 `currentColor` 延迟到子元素求值。
    let sheet_mix = CompiledSheet::parse_css(
        r#"
        @property --mix { syntax: "<color>"; inherits: true; initial-value: black; }
        .parent {
            color-scheme: dark;
            color: rgb(0, 0, 200);
            --mix: color-mix(in srgb, light-dark(rgb(255, 0, 0), rgb(0, 255, 0)) 50%, currentColor);
        }
        .child {
            color-scheme: light;
            color: rgb(0, 0, 100);
            background-color: var(--mix);
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse mix");
    let layers = StyleLayers {
        utilities: &[&sheet_mix],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_classes(["parent"]))
        .unwrap();
    let c_id = tree
        .add_node(Some(p_id), NodeFacts::new("div").with_classes(["child"]))
        .unwrap();
    let tree = Arc::new(tree);
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let child_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, c_id),
        &child_inherited,
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    // 暗色分支 rgb(0,255,0) 与子元素 currentColor rgb(0,0,100) 各 50% -> rgb(0, 128, 50)
    assert_eq!(
        c_tr.style.paint.background_color,
        ColorRgba::new(0, 128, 50, 255)
    );

    // 7. `@property <transform-list>` 将 `em` 按元素 `font-size` 绝对化为 `px`。
    let tr_tf = resolve_box(
        r#"
        @property --tf { syntax: "<transform-list>"; inherits: false; initial-value: translateX(0px); }
        .box { font-size: 20px; --tf: translateX(2em); }
        "#,
        &env,
    );
    assert_eq!(tr_tf.computed_value("--tf"), "translateX(40px)");

    // 8. `ThemeVars` 回退同样遵守 `@property` 类型校验，且支持 `ThemeVars` 内部别名链。
    let mut theme = ThemeVars::new();
    theme.insert("--good-base", "14px").unwrap();
    theme.insert("--good-len", "var(--good-base)").unwrap();
    theme.insert("--bad-len", "not-a-length").unwrap();
    let theme_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let tr_theme = resolve_box(
        r#"
        @property --good-len { syntax: "<length>"; inherits: true; initial-value: 3px; }
        @property --bad-len { syntax: "<length>"; inherits: true; initial-value: 5px; }
        .box {
            padding-top: var(--good-len);
            padding-bottom: var(--bad-len);
        }
        "#,
        &theme_env,
    );
    assert_eq!(
        tr_theme.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(14))
    );
    assert_eq!(
        tr_theme.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::from_px_i32(5))
    );
}

#[test]
fn var_token_boundary_serialization_and_escapes() {
    let env = Environment::full_cascade();

    // 1. 相邻 `var(--s)var(--t)` 含 `/` 与 `*` 绝不拼接为注释起点 `/*`；
    //    `var(--m)var(--n)` 含 `-` 与 `10px` 绝不合并为负维度 `-10px`（在 `padding-top` 触发 IACVT）。
    let tr_tok = resolve_box(
        r#"
        .box {
            --s: /;
            --t: *;
            --e: ;
            --m: -;
            --n: 10px;
            --joined: var(--s)var(--t);
            --space-bridge: /var(--e)*;
            --empty-bridge: /var(--missing,)*;
            padding-top: 8px;
            padding-top: var(--m)var(--n);
            padding-bottom: 8px;
            padding-bottom: var(--m)var(--missing,)var(--n);
            padding-left: 8px;
            padding-left: -/**/var(--missing,)10px;
            --x: 12px;
            margin-top: \76 ar(--x);
        }
        "#,
        &env,
    );
    assert_eq!(tr_tok.computed_value("--joined"), "//**/*");
    assert_eq!(tr_tok.computed_value("--space-bridge"), "//**/*");
    assert_eq!(tr_tok.computed_value("--empty-bridge"), "//**/*");
    assert_eq!(
        tr_tok.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO),
        "`var(--m)var(--n)` must stay `- /**/ 10px` (invalid for padding-top -> IACVT 0px)"
    );
    assert_eq!(
        tr_tok.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::ZERO),
        "`var(--m)var(--missing,)var(--n)` must keep `-` separated from `10px` across empty var"
    );
    assert_eq!(
        tr_tok.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::ZERO),
        "`-/**/var(--missing,)10px` must keep last non-empty token `-` separated from `10px`"
    );
    assert_eq!(
        tr_tok.style.layout.margin.top,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(12)))
    );
}

#[test]
fn units_dimensional_division_infinity_nan_and_deferred_math() {
    let env = Environment::full_cascade();

    // 1. `ch` 字体相对单位在 FULL_CASCADE 声明与 `@media` 中均可解析（CURRENT 仍拒绝 `ch`）。
    let tr_ch = resolve_box(
        r#"
        .box { max-width: 65ch; }
        @media (min-width: 40ch) { .box { z-index: 9; } }
        "#,
        &env,
    );
    assert_eq!(
        tr_ch.style.layout.max_width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(520)))
    );
    assert_eq!(tr_ch.style.layout.z_index, ZIndexVal::Integer(9));

    // 2. 同单位除法产生无量纲数，`calc(±infinity)` / `calc(NaN)` 按 CSS Values 4 饱和钳制。
    let tr_calc = resolve_box(
        r#"
        .box {
            z-index: calc(10px / 2px);
            opacity: calc(10px / 20px);
            flex-grow: calc(infinity);
            font-weight: calc(infinity);
            column-count: calc(0);
            aspect-ratio: calc(-1) / 2;
            padding-top: calc(mod(10px, calc(infinity * 1px)));
            padding-bottom: calc(rem(10px, calc(infinity * 1px)));
        }
        "#,
        &env,
    );
    assert_eq!(tr_calc.style.layout.z_index, ZIndexVal::Integer(5));
    assert!((tr_calc.style.paint.opacity.to_f64() - 0.5).abs() < 1e-4);
    assert!(tr_calc.style.layout.flex_grow.raw() > 0);
    assert_eq!(tr_calc.style.text.font_weight, 1000);
    assert_eq!(tr_calc.computed_value("column-count"), "1");
    assert_eq!(
        tr_calc.style.layout.aspect_ratio,
        AspectRatioVal::Ratio(FixedFactor::ZERO, FixedFactor::from_f64(2.0))
    );
    assert_eq!(
        tr_calc.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );
    assert_eq!(
        tr_calc.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );
    let tr_mod_num = resolve_box(
        ".box { z-index: calc(mod(10, infinity)); opacity: calc(rem(0.5, infinity)); }",
        &env,
    );
    assert_eq!(tr_mod_num.style.layout.z_index, ZIndexVal::Integer(10));
    assert!((tr_mod_num.style.paint.opacity.to_f64() - 0.5).abs() < 1e-4);

    let tr_z_inf = resolve_box(".box { z-index: calc(infinity); }", &env);
    assert_eq!(tr_z_inf.style.layout.z_index, ZIndexVal::Integer(i32::MAX));
    let tr_z_ninf = resolve_box(".box { z-index: calc(-infinity); }", &env);
    assert_eq!(tr_z_ninf.style.layout.z_index, ZIndexVal::Integer(i32::MIN));
    let tr_z_nan = resolve_box(".box { z-index: calc(NaN); }", &env);
    assert_eq!(tr_z_nan.style.layout.z_index, ZIndexVal::Integer(0));

    // 3. `DeferredMathNode::evaluate_px` 按 IEEE-754 传播 `NaN`，且 `ClampNonNegative` 钳为 `0`。
    let nan_min = DeferredMathNode::Min(vec![
        DeferredMathNode::Percent(FixedPercent::from_f64_percent(50.0)),
        DeferredMathNode::Px(FixedPx::from_px_i32(10)),
    ]);
    assert!(nan_min.evaluate_px(f64::NAN).is_nan());
    let clamped_nan = DeferredMathNode::ClampNonNegative(Box::new(nan_min));
    assert_eq!(clamped_nan.evaluate_px(f64::NAN), 0.0);
}

#[test]
fn multi_layer_shorthands_alignment_grid_and_calc_dispatch() {
    let env = Environment::full_cascade();

    let tr = resolve_box(
        r#"
        .box {
            transition: opacity 1s, transform 2s;
            animation: fade 1s, slide 2s;
            place-content: safe center start;
            place-items: first baseline;
            grid-column: foo;
            font: calc(400 + 300) 16px sans-serif;
            columns: calc(1 + 2);
            flex: calc(1 + 1);
            background-position: right 10px bottom 20px;
            text-wrap: wrap balance;
            white-space: preserve nowrap;
        }
        "#,
        &env,
    );
    assert_eq!(
        tr.computed_value("transition-property"),
        "opacity, transform"
    );
    assert_eq!(tr.computed_value("transition-duration"), "1s, 2s");
    assert_eq!(tr.computed_value("animation-name"), "fade, slide");
    assert_eq!(tr.computed_value("animation-duration"), "1s, 2s");
    assert_eq!(tr.style.layout.align_content, AlignVal::Center);
    assert_eq!(tr.style.layout.justify_content, AlignVal::Start);
    assert_eq!(tr.style.layout.align_items, AlignVal::Baseline);
    assert_eq!(tr.style.layout.justify_items, AlignVal::Baseline);
    assert_eq!(tr.computed_value("align-items"), "baseline");
    assert_eq!(tr.computed_value("justify-items"), "baseline");
    assert_eq!(tr.computed_value("grid-column-start"), "foo");
    assert_eq!(tr.computed_value("grid-column-end"), "foo");
    assert_eq!(tr.style.text.font_weight, 700);
    assert_eq!(tr.style.text.font_size, FixedPx::from_px_i32(16));
    assert_eq!(tr.computed_value("column-count"), "3");
    assert!((tr.style.layout.flex_grow.to_f64() - 2.0).abs() < 1e-4);
    assert_eq!(
        tr.computed_value("background-position-x"),
        "calc(100% - 10px)"
    );
    assert_eq!(
        tr.computed_value("background-position-y"),
        "calc(100% - 20px)"
    );

    // 5× `normal` 在 `font` 简写中非法；经 `var()` 展开的浮点 `columns: 2.0` 亦非法。
    assert!(!supports_full(
        "(font: normal normal normal normal normal 16px sans-serif)"
    ));
    let tr_bad_cols = resolve_box(
        r#"
        .box {
            --c: 2.0;
            column-count: 4;
            columns: var(--c);
        }
        "#,
        &env,
    );
    assert_eq!(tr_bad_cols.computed_value("column-count"), "auto");
}

#[test]
fn color4_lch_powerless_hue_wide_gamut_hsl_hwb_and_nan_inf() {
    let env = Environment::full_cascade();

    // 1. `white` 经 D65->D50 转 `lch` 时 `H` 必须判定为无力色相，混合保留目标色相 240°。
    let tr_lch = resolve_box(
        ".box { color: color-mix(in lch, white, lch(50 50 240)); }",
        &env,
    );
    let lch_str = tr_lch.computed_value("color");
    assert!(
        lch_str.starts_with("lch(") && lch_str.contains(" 240"),
        "expected hue 240 preserved in `{lch_str}`"
    );

    // 2. 广色域 `display-p3` 经相对 `hsl(from ...)` / `hwb(from ...)` 不应被过早钳制到 sRGB 色域内。
    let tr_wide = resolve_box(
        r#"
        .box {
            color: hsl(from color(display-p3 1 0 0) h s l);
            background-color: hwb(from color(display-p3 1 0 0) h w b);
        }
        "#,
        &env,
    );
    let hsl_p3 = tr_wide.computed_value("color");
    let hwb_p3 = tr_wide.computed_value("background-color");
    assert!(
        hsl_p3.starts_with("color(srgb 1.09") && hsl_p3.contains("-0.22"),
        "expected unclamped wide-gamut srgb from hsl(from display-p3), got `{hsl_p3}`"
    );
    assert!(
        hwb_p3.starts_with("color(srgb 1.09") && hwb_p3.contains("-0.22"),
        "expected unclamped wide-gamut srgb from hwb(from display-p3), got `{hwb_p3}`"
    );

    // 3. `l == 1` 或 `l == 0` 的超色域 `srgb` 转相对 `hsl` 不得除零产生 `inf`/`NaN`。
    let tr_poles = resolve_box(
        r#"
        .box {
            color: hsl(from color(srgb 1.5 0.5 0.5) h s l);
            background-color: hsl(from color(srgb 0.5 -0.5 0) h s l);
        }
        "#,
        &env,
    );
    assert_eq!(
        tr_poles.style.text.color,
        ColorRgba::new(255, 255, 255, 255)
    );
    assert_eq!(
        tr_poles.style.paint.background_color,
        ColorRgba::new(0, 0, 0, 255)
    );
    assert!(!tr_poles.computed_value("color").contains("NaN"));
    assert!(!tr_poles.computed_value("color").contains("inf"));

    // 4. 相对颜色色相通道拒绝 `<percentage>`；`NaN`/`infinity` 序列化符合 CSS 语法。
    assert!(!supports_full("(color: hsl(from red 50% s l))"));
    assert!(!supports_full("(color: oklch(from red l c 50%))"));
    let tr_edge_num = resolve_box(
        r#"
        .box {
            color: oklch(calc(NaN) 0.2 120);
            background-color: color(srgb calc(infinity) 0 0);
        }
        "#,
        &env,
    );
    assert_eq!(tr_edge_num.computed_value("color"), "oklch(0 0.2 120)");
    assert_eq!(
        tr_edge_num.computed_value("background-color"),
        "color(srgb calc(infinity) 0 0)"
    );
}

#[test]
fn boundary_invariants_and_forced_colors_preserve_parent() {
    let env = Environment::full_cascade();

    // 1. `ElementTree` 祖先 `dir="rtl"` 必须同步驱动逻辑属性与 `:dir(rtl)`。
    let sheet_rtl = CompiledSheet::parse_css(
        ".child { padding-inline-start: 12px; } .child:dir(rtl) { z-index: 3; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_attr("dir", "rtl"))
        .unwrap();
    let c_id = tree
        .add_node(Some(p_id), NodeFacts::new("span").with_classes(["child"]))
        .unwrap();
    let tree = Arc::new(tree);
    let tr_rtl = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_rtl],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(tree, c_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_rtl.style.layout.z_index, ZIndexVal::Integer(3));
    assert_eq!(
        tr_rtl.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );
    assert_eq!(
        tr_rtl.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 2. `ParseInput::StyleText` 不得泄漏至 `::before` 伪元素解析。
    let style_sheet = Parse::run(
        ParseInput::StyleText("padding-top: 18px;"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_pseudo = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            components: &[&style_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div"))
            .with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_pseudo.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 3. `FULL_CASCADE` 遇到非法 `@property` 时仅丢弃该规则，不中止整张样式表。
    let tr_bad_prop = resolve_box(
        r#"
        @property --broken { syntax: "<length>"; inherits: false; }
        @property --bad-desc { syntax: "<length>"; inherits: false; initial-value: 0px; bogus: 1; }
        .box { padding-top: 22px; }
        "#,
        &env,
    );
    assert_eq!(
        tr_bad_prop.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(22))
    );

    // 4. 按 Selectors 4 语义，独立节点与树根节点均作为唯一子元素命中 `:first-child` 等结构伪类。
    let tr_standalone = resolve_box(
        ".box:first-child { z-index: 99; } .box { padding-top: 4px; }",
        &env,
    );
    assert_eq!(tr_standalone.style.layout.z_index, ZIndexVal::Integer(99));

    // 5. `MatchBudget` 在深层 `:not(...)` 耗尽时 fail-closed，绝不翻转为假阳性命中。
    let mut deep_tree = ElementTree::new();
    let mut cur = deep_tree.add_node(None, NodeFacts::new("div")).unwrap();
    for _ in 0..300 {
        let next = deep_tree
            .add_node(Some(cur), NodeFacts::new("div").with_classes(["d"]))
            .unwrap();
        for _ in 0..20 {
            let _ = deep_tree
                .add_node(Some(cur), NodeFacts::new("span"))
                .unwrap();
        }
        cur = next;
    }
    let deep_tree = Arc::new(deep_tree);
    let deep_sheet = CompiledSheet::parse_css(
        ".d:not(.x .d .d .d .d .d) { z-index: 42; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_deep = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&deep_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(deep_tree, cur),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_deep.style.layout.z_index,
        ZIndexVal::Auto,
        "budget exhaustion inside :not(...) must fail closed"
    );

    // 6. `forced-colors: active` + `preserve-parent-color` 保留 `border: 1px solid` 与显式 `currentColor`，
    //    并覆盖 `fill` / `stroke` / `caret-color` / `accent-color`。
    let forced_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        direction: CascadeDirection::Ltr,
        ..Environment::full_cascade()
    };
    let sheet_fc = CompiledSheet::parse_css(
        r#"
        .parent {
            forced-color-adjust: none;
            color: rgb(12, 34, 56);
        }
        .child {
            forced-color-adjust: preserve-parent-color;
            border: 1px solid;
        }
        .auto-fc {
            fill: rgb(255, 0, 0);
            stroke: rgb(0, 255, 0);
            caret-color: rgb(0, 0, 255);
            accent-color: rgb(123, 45, 67);
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let fc_layers = StyleLayers {
        utilities: &[&sheet_fc],
        ..StyleLayers::EMPTY
    };
    let mut fc_tree = ElementTree::new();
    let fp = fc_tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_classes(["parent"])
                .with_states(PseudoStateFlags::ROOT),
        )
        .unwrap();
    let fc = fc_tree
        .add_node(Some(fp), NodeFacts::new("div").with_classes(["child"]))
        .unwrap();
    let fa = fc_tree
        .add_node(Some(fp), NodeFacts::new("div").with_classes(["auto-fc"]))
        .unwrap();
    let fc_tree = Arc::new(fc_tree);

    let p_res = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), fp),
        &Inherited::root(&forced_env),
        None,
        &forced_env,
    )
    .unwrap();
    let fc_inherited = Inherited::from_parent(&p_res.style);
    let c_res = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), fc),
        &fc_inherited,
        Some(&p_res.style),
        &forced_env,
    )
    .unwrap();
    assert_eq!(c_res.style.text.color, ColorRgba::new(12, 34, 56, 255));
    assert_eq!(
        c_res.style.paint.border_color.top,
        ColorRgba::new(12, 34, 56, 255),
        "`border: 1px solid` under preserve-parent-color must follow preserved parent foreground"
    );

    let a_res = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(fc_tree, fa),
        &Inherited::root(&forced_env),
        None,
        &forced_env,
    )
    .unwrap();
    assert_eq!(
        a_res.style.paint.fill,
        Some(forced_env.system_colors.canvas_text)
    );
    assert_eq!(
        a_res.style.paint.stroke,
        Some(forced_env.system_colors.canvas_text)
    );
    assert_eq!(
        a_res.style.paint.caret_color,
        Some(forced_env.system_colors.canvas_text)
    );
    assert_eq!(a_res.style.paint.accent_color, None);
    assert_eq!(a_res.computed_value("accent-color"), "auto");
}

#[test]
fn theme_vars_three_mode_deferred_aliases_non_inherited_root_and_unset_parity() {
    // 1. 多跳 `ThemeVars` 别名保留 `light-dark()` / `em` / `text_scale` 延迟依赖与间接循环检测。
    let mut theme = ThemeVars::new();
    theme
        .insert("--color-base", "light-dark(rgb(1, 2, 3), rgb(4, 5, 6))")
        .unwrap();
    theme.insert("--color-alias", "var(--color-base)").unwrap();
    theme.insert("--len-em", "2em").unwrap();
    theme.insert("--len-alias", "var(--len-em)").unwrap();
    theme.insert("--rem-len", "calc(1rem + 2px)").unwrap();
    theme.insert("--rem-alias", "var(--rem-len)").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme.clone()),
        ..Environment::full_cascade()
    };
    let sheet = CompiledSheet::parse_css(
        "@property --color-base { syntax: \"<color>\"; inherits: true; initial-value: rgb(0, 0, 0); }
         @property --len-em { syntax: \"<length>\"; inherits: true; initial-value: 0px; }
         @property --rem-len { syntax: \"<length>\"; inherits: true; initial-value: 0px; }
         .box {
             color-scheme: dark;
             font-size: 20px;
             background-color: var(--color-base);
             color: var(--color-alias);
             height: var(--len-em);
             width: var(--len-alias);
         }
         .cyc { font-size: var(--len-alias); }
         .local-override { --len-em: 5em; width: var(--len-alias); }
         .scale-a { font-size: var(--rem-len); }
         .scale-b { font-size: var(--rem-alias); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let tr_box = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_box.computed_value("background-color"), "rgb(4, 5, 6)");
    assert_eq!(tr_box.computed_value("color"), "rgb(4, 5, 6)");
    assert_eq!(tr_box.computed_value("height"), "40px");
    assert_eq!(tr_box.computed_value("width"), "40px");

    // 间接延迟循环 `font-size: var(--len-alias)` -> `--len-em: 2em` 必须破环并回退至继承字号 16px。
    let tr_cyc = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("cyc")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_cyc.computed_value("font-size"), "16px");

    // 非根局部覆盖 `--len-em: 5em` 不得污染虚拟根主题别名 `--len-alias`。
    let tr_local = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("local-override")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_local.computed_value("width"), "32px");

    // `text_scale = 2.0` 下直接与别名 `font-size` 均保持单次缩放（32px + 4px = 36px）。
    let scaled_env = Environment {
        text_scale: FixedFactor::from_f64(2.0),
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let tr_sa = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("scale-a")),
        &Inherited::root(&scaled_env),
        None,
        &scaled_env,
    )
    .unwrap();
    let tr_sb = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("scale-b")),
        &Inherited::root(&scaled_env),
        None,
        &scaled_env,
    )
    .unwrap();
    assert_eq!(tr_sa.computed_value("font-size"), "36px");
    assert_eq!(tr_sb.computed_value("font-size"), "36px");

    // 2. `:root` 拥有 `@layer theme` 声明（含 `inherits: false`）；显式 `unset`/`inherit`/`revert`
    //    在 `:root` 上清空为初始值且后代不复活，`revert-layer` 回落至主题层。
    let mut root_theme = ThemeVars::new();
    root_theme.insert("--ni", "20px").unwrap();
    root_theme.insert("--via-ni", "var(--ni)").unwrap();
    root_theme.insert("--tx", "20px").unwrap();
    root_theme.insert("--ty", "30px").unwrap();
    root_theme.insert("--tz", "40px").unwrap();
    root_theme.insert("--tw", "50px").unwrap();
    let root_env = Environment {
        theme_vars: Arc::new(root_theme),
        ..Environment::full_cascade()
    };
    let root_sheet = CompiledSheet::parse_css(
        "@property --ni { syntax: \"<length>\"; inherits: false; initial-value: 5px; }
         :root {
             --tx: unset;
             --ty: inherit;
             --tz: revert;
             --tw: revert-layer;
             width: var(--tx, 10px);
             height: var(--ty, 11px);
             min-width: var(--tz, 12px);
             max-width: var(--tw, 13px);
             padding-top: var(--ni);
             padding-bottom: var(--via-ni);
         }
         .child {
             width: var(--tx, 10px);
             padding-top: var(--ni);
             padding-bottom: var(--via-ni);
         }
         .child-inherit-ni {
             --ni: inherit;
             padding-top: var(--ni);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let root_layers = StyleLayers {
        components: &[&root_sheet],
        ..StyleLayers::EMPTY
    };
    let tr_root = Resolve::resolve_layers_with_trace(
        &root_layers,
        &Facts::standalone(NodeFacts::new("html").with_states(PseudoStateFlags::ROOT)),
        &Inherited::root(&root_env),
        None,
        &root_env,
    )
    .unwrap();
    assert_eq!(tr_root.computed_value("--ni"), "20px");
    assert_eq!(tr_root.computed_value("--via-ni"), "20px");
    assert_eq!(tr_root.computed_value("padding-top"), "20px");
    assert_eq!(tr_root.computed_value("padding-bottom"), "20px");
    assert_eq!(tr_root.computed_value("width"), "10px");
    assert_eq!(tr_root.computed_value("height"), "11px");
    assert_eq!(tr_root.computed_value("min-width"), "12px");
    assert_eq!(tr_root.computed_value("max-width"), "50px");

    let child_parent = Inherited::from_parent(&tr_root.style);
    let tr_child = Resolve::resolve_layers_with_trace(
        &root_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &child_parent,
        Some(&tr_root.style),
        &root_env,
    )
    .unwrap();
    assert_eq!(
        tr_child.computed_value("width"),
        "10px",
        "real descendant must not resurrect theme --tx after :root unset it"
    );
    assert_eq!(tr_child.computed_value("padding-top"), "5px");
    assert_eq!(tr_child.computed_value("padding-bottom"), "20px");

    let tr_child_explicit = Resolve::resolve_layers_with_trace(
        &root_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child-inherit-ni")),
        &child_parent,
        Some(&tr_root.style),
        &root_env,
    )
    .unwrap();
    assert_eq!(tr_child_explicit.computed_value("padding-top"), "20px");
}

#[test]
fn all_inherited_longhands_survive_inherit_unset_all_and_iacvt_without_parent_style() {
    use super::property::StandardProperty;

    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        ".parent {
            caption-side: bottom;
            border-collapse: collapse;
            border-spacing: 12px 6px;
            list-style-image: url(\"dot.png\");
            direction: rtl;
            visibility: hidden;
            cursor: url(\"a.png\") 4 8, pointer;
            font-style: oblique 20deg;
            color: oklch(0.6 0.2 140);
            fill: rgb(1, 2, 3);
            stroke: rgb(4, 5, 6);
            caret-color: rgb(7, 8, 9);
            accent-color: rgb(10, 11, 12);
        }
        .c-inherit {
            caption-side: inherit;
            border-collapse: inherit;
            border-spacing: inherit;
            list-style-image: inherit;
        }
        .c-unset {
            caption-side: unset;
            border-collapse: unset;
            border-spacing: unset;
            list-style-image: unset;
        }
        .c-iacvt {
            caption-side: var(--missing);
            border-collapse: var(--missing);
            border-spacing: var(--missing);
            list-style-image: var(--missing);
        }
        .c-all-unset { all: unset; }
        .c-all-inherit { all: inherit; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let parent = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let from_parent = Inherited::from_parent(&parent.style);

    for cls in [
        "c-inherit",
        "c-unset",
        "c-iacvt",
        "c-all-unset",
        "c-all-inherit",
    ] {
        let with_none = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &from_parent,
            None,
            &env,
        )
        .unwrap();
        let with_some = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &from_parent,
            Some(&parent.style),
            &env,
        )
        .unwrap();
        assert_eq!(with_none.computed_value("caption-side"), "bottom", "{cls}");
        assert_eq!(
            with_none.computed_value("border-collapse"),
            "collapse",
            "{cls}"
        );
        assert_eq!(
            with_none.computed_value("border-spacing"),
            "12px 6px",
            "{cls}"
        );
        assert_eq!(
            with_none.computed_value("list-style-image"),
            "url(\"dot.png\")",
            "{cls}"
        );
        for prop in StandardProperty::ALL {
            if prop.is_inherited() && !prop.is_shorthand() {
                let name = prop.css_name();
                assert_eq!(
                    with_none.computed_value(name),
                    with_some.computed_value(name),
                    "inherited property `{name}` on `.{cls}` must not depend on parent_style"
                );
            }
        }
    }
}

#[test]
fn forced_colors_preserves_inherited_system_colors_and_wide_gamut_alpha_with_trace_sync() {
    let env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let pal = env.system_colors;

    // 1. 宽色域边框继承在 `forced-colors: active` 下统一回退为不透明 `currentColor`（即 `CanvasText`），
    //    不保留作者 alpha，且 `ResolveTrace::computed_value` 与 `ComputedStyle` 严格同步。
    let wg_sheet = CompiledSheet::parse_css(
        ".parent {
            forced-color-adjust: none;
            color: oklch(0.6 0.2 120);
            border-top-color: oklch(0.6 0.2 120 / 0);
            border-right-color: oklch(0.6 0.2 120 / 0.5);
            border-bottom-color: oklch(0.6 0.2 120);
        }
        .child {
            forced-color-adjust: auto;
            border-top-color: inherit;
            border-right-color: inherit;
            border-bottom-color: inherit;
            border-left-color: initial;
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let wg_layers = StyleLayers {
        components: &[&wg_sheet],
        ..StyleLayers::EMPTY
    };
    let wg_parent = Resolve::resolve_layers_with_trace(
        &wg_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let wg_child = Resolve::resolve_layers_with_trace(
        &wg_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &Inherited::from_parent(&wg_parent.style),
        Some(&wg_parent.style),
        &env,
    )
    .unwrap();
    assert_eq!(wg_child.style.paint.border_color.top, pal.canvas_text);
    assert_eq!(wg_child.style.paint.border_color.right, pal.canvas_text);
    assert_eq!(wg_child.style.paint.border_color.bottom, pal.canvas_text);
    assert_eq!(wg_child.computed_value("border-top-color"), "rgb(0, 0, 0)");
    assert_eq!(
        wg_child.computed_value("border-right-color"),
        "rgb(0, 0, 0)"
    );
    assert_eq!(
        wg_child.computed_value("border-bottom-color"),
        "rgb(0, 0, 0)"
    );
    assert_eq!(wg_child.computed_value("border-left-color"), "rgb(0, 0, 0)");

    // 2. 系统色身份跨隐式继承（`fill`/`stroke`/`caret-color`/`accent-color`）与显式 `inherit`
    //    （`background-color`/`border-top-color`/`outline-color`/`text-decoration-color`）保持不变；
    //    未注册 `--u-sys: Highlight` 保留系统色，而 `@property --p-sys <color>` 对齐 Chrome 158 按计算色被强制覆盖。
    let sys_sheet = CompiledSheet::parse_css(
        "@property --p-sys { syntax: \"<color>\"; inherits: true; initial-value: rgb(255, 0, 0); }
        .sys-parent {
            forced-color-adjust: none;
            --u-sys: Highlight;
            --p-sys: Highlight;
            fill: Highlight;
            stroke: VisitedText;
            caret-color: LinkText;
            accent-color: Highlight;
            background-color: ButtonFace;
            border-top-color: Highlight;
            outline-color: Highlight;
            text-decoration-color: LinkText;
        }
        .sys-child {
            forced-color-adjust: auto;
            background-color: inherit;
            border-top-color: inherit;
            outline-color: inherit;
            text-decoration-color: inherit;
        }
        .sys-unreg { forced-color-adjust: auto; fill: var(--u-sys); }
        .sys-reg { forced-color-adjust: auto; fill: var(--p-sys); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sys_layers = StyleLayers {
        components: &[&sys_sheet],
        ..StyleLayers::EMPTY
    };
    let sys_parent = Resolve::resolve_layers_with_trace(
        &sys_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("sys-parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let sys_inherited = Inherited::from_parent(&sys_parent.style);
    let sys_child = Resolve::resolve_layers_with_trace(
        &sys_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("sys-child")),
        &sys_inherited,
        Some(&sys_parent.style),
        &env,
    )
    .unwrap();
    assert_eq!(sys_child.style.paint.fill, Some(pal.highlight));
    assert_eq!(sys_child.style.paint.stroke, Some(pal.visited_text));
    assert_eq!(sys_child.style.paint.caret_color, Some(pal.link_text));
    assert_eq!(sys_child.style.paint.accent_color, Some(pal.highlight));
    assert_eq!(sys_child.style.paint.background_color, pal.button_face);
    assert_eq!(sys_child.style.paint.border_color.top, pal.highlight);
    assert_eq!(sys_child.style.paint.outline_color, pal.highlight);
    assert_eq!(sys_child.style.text.text_decoration_color, pal.link_text);

    let unreg_child = Resolve::resolve_layers_with_trace(
        &sys_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("sys-unreg")),
        &sys_inherited,
        Some(&sys_parent.style),
        &env,
    )
    .unwrap();
    assert_eq!(unreg_child.style.paint.fill, Some(pal.highlight));

    let reg_child = Resolve::resolve_layers_with_trace(
        &sys_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("sys-reg")),
        &sys_inherited,
        Some(&sys_parent.style),
        &env,
    )
    .unwrap();
    assert_eq!(reg_child.style.paint.fill, Some(pal.canvas_text));
}
