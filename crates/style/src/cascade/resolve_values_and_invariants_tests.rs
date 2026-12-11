//! 覆盖 DoS 防护、CSS Values 4 量纲与延迟数学、验证器/简写单一真源、自定义属性双轨缩放与行高单位、
//! 以及 CSS Color 4/5 与强制配色不变量的端到端回归测试。

use std::sync::Arc;

use super::computed::{
    AlignVal, AspectRatioVal, BackgroundBoxVal, ComputedLineHeight, FontStyleVal, SpacingVal,
};
use super::facts::{ElementTree, Environment, Facts, NodeFacts, PseudoStateFlags};
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{
    ColorRgba, ColorSchemePref, FixedDeg, FixedFactor, FixedPercent, FixedPx, ForcedColorsPref,
    LengthPercentage, SizeValue,
};
use super::{CapabilityMatrix, Inherited, Resolve, ResolveTrace};

fn resolve_box(css: &str, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let layers = StyleLayers {
        components: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["box"])),
        &Inherited::root(env),
        None,
        env,
    )
    .expect("resolve")
}

#[test]
fn dos_hardening_deep_layer_and_long_custom_prop_chains() {
    // 1. 50,000 层嵌套点分 `@layer` 迭代构表不发生栈溢出或二次内存膨胀。
    let deep_layer = std::iter::repeat_n("a", 50_000)
        .collect::<Vec<_>>()
        .join(".");
    let css_layer = format!("@layer {deep_layer} {{ .box {{ width: 12px; }} }}");
    let tr_layer = resolve_box(&css_layer, &Environment::full_cascade());
    assert_eq!(
        tr_layer.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(12)))
    );

    // 2. 2,000 跳线性自定义属性链在 O(V + E) 工作表下线性完成（且不受深度截断误伤正常长链或下游重算）。
    let mut decls = String::from(".box { --p2000: 16px; ");
    for i in (0..2000).rev() {
        decls.push_str(&format!("--p{i}: var(--p{}); ", i + 1));
    }
    decls.push_str("width: var(--p0); }");
    let tr_chain = resolve_box(&decls, &Environment::full_cascade());
    assert_eq!(
        tr_chain.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );

    // 3. 含延迟字体相对根的下游长链经 `re_reduce_dirty_set` 单遍反向邻接 BFS 线性收敛。
    let mut em_css = String::from(
        "@property --root-em { syntax: \"<length>\"; inherits: false; initial-value: 0px; }\n\
         .box { font-size: 20px; --root-em: 2em; --d0: var(--root-em); ",
    );
    for i in 1..400 {
        em_css.push_str(&format!("--d{i}: var(--d{}); ", i - 1));
    }
    em_css.push_str("width: var(--d399); }");
    let tr_em_chain = resolve_box(&em_css, &Environment::full_cascade());
    assert_eq!(
        tr_em_chain.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(40)))
    );
}

#[test]
fn values4_strict_typing_round_infinity_deferred_math_and_full_cascade_unification() {
    let env = Environment::full_cascade();

    // 1. 严格拒绝 `calc(0)`/`calc(1 - 1)` 伪装为长度或角度，拒绝 `rotate: 0` 与缺省步长的 `round(10px)`。
    assert!(
        CompiledSheet::parse_css(
            ".box { padding-left: round(10px); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err(),
        "direct `round(10px)` without step must be rejected at parse time"
    );
    let tr_reject = resolve_box(
        ".box {
           width: 10px; width: calc(0);
           margin-top: 8px; margin-top: calc(1 - 1);
           rotate: 45deg; rotate: 0; rotate: calc(0);
           --ten: 10px;
           padding-left: 6px; padding-left: round(var(--ten));
         }",
        &env,
    );
    assert_eq!(
        tr_reject.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(10)))
    );
    assert_eq!(
        tr_reject.style.layout.margin.top,
        super::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(8)))
    );
    assert_eq!(
        tr_reject.style.effects.as_ref().and_then(|e| e.rotate),
        Some(FixedDeg::from_f64_deg(45.0))
    );
    // `var()` 展开后在计算值阶段非法 -> IACVT 回退到初始值 `0px`。
    assert_eq!(
        tr_reject.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 2. `round()` 无穷步长与无单位省略步长规则。
    let tr_round = resolve_box(
        ".box {
           width: round(up, 5px, calc(infinity * 1px));
           height: round(down, 5px, calc(infinity * 1px));
           z-index: round(10, infinity);
           order: round(2.6);
         }",
        &env,
    );
    let SizeValue::Length(LengthPercentage::Px(up_px)) = tr_round.style.layout.width else {
        panic!("expected saturated px width");
    };
    assert!(
        up_px.to_f64_px() > 1e6,
        "expected positive saturation, got {up_px:?}"
    );
    assert_eq!(
        tr_round.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::ZERO))
    );
    assert_eq!(
        tr_round.style.layout.z_index,
        super::computed::ZIndexVal::Integer(0)
    );
    assert_eq!(tr_round.style.layout.order, 3);

    // 3. 混合 `%` + `px` 延迟数学：`abs`/`round`/`mod`/`hypot`/`sign` 及 `background-position-x: right min(...)`。
    let tr_math = resolve_box(
        ".box {
           width: abs(calc(10% + 5px));
           min-width: abs(min(10%, 20px));
           max-width: round(calc(10% + 5px), 10px);
           height: mod(calc(10% + 5px), 10px);
           min-height: hypot(10%, 15px);
           padding-left: calc(sign(calc(10% - 50px)) * -10px);
           background-position-x: right min(50%, 5px);
         }",
        &env,
    );
    let resolve_size_at = |sz: SizeValue, basis: f32| match sz {
        SizeValue::Length(lp) => lp.resolve_px(basis),
        other => panic!("expected length size, got {other:?}"),
    };
    assert!((resolve_size_at(tr_math.style.layout.width, 200.0) - 25.0).abs() < 1e-3);
    assert!((resolve_size_at(tr_math.style.layout.min_width, 100.0) - 10.0).abs() < 1e-3);
    assert!((resolve_size_at(tr_math.style.layout.max_width, 200.0) - 30.0).abs() < 1e-3);
    assert!((resolve_size_at(tr_math.style.layout.height, 200.0) - 5.0).abs() < 1e-3);
    assert!((resolve_size_at(tr_math.style.layout.min_height, 200.0) - 25.0).abs() < 1e-3);
    assert!((tr_math.style.layout.padding.left.resolve_px(200.0) - 10.0).abs() < 1e-3);
    assert!(
        (tr_math.style.paint.background_position_x.resolve_px(200.0) - 195.0).abs() < 1e-3,
        "right min(50%, 5px) @ 200px must evaluate to 195px"
    );
    assert_eq!(
        tr_math.computed_value("background-position-x"),
        "calc(100% - min(50%, 5px))"
    );

    // 4. `FULL_CASCADE` 统一支持 `@property`、`transform` 与 1-stop / Values 4 渐变。
    let tr_fc = resolve_box(
        "@property --len { syntax: \"<length>\"; inherits: false; initial-value: 0px; }
         @property --num { syntax: \"<number>\"; inherits: false; initial-value: calc(100px / 25px); }
         @property --inf { syntax: \"<number>\"; inherits: false; initial-value: calc(1 / 0); }
         .box {
           --len: calc(2ch + abs(-10px));
           width: var(--len);
           opacity: var(--num);
           transform: translateX(2ch) translateX(abs(-10px)) scale(calc(100px / 25px));
           background-image: linear-gradient(red), linear-gradient(red 2ch, blue abs(-10px));
         }",
        &env,
    );
    assert_eq!(
        tr_fc.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(26)))
    );
    assert_eq!(tr_fc.computed_value("--num"), "4");
    assert!(
        tr_fc
            .style
            .slots
            .as_ref()
            .is_some_and(|s| s.values.len() == 3),
        "all three FULL_CASCADE @property rules must register"
    );
    assert_eq!(
        tr_fc.computed_value("transform"),
        "translateX(16px) translateX(10px) scale(4)"
    );
    assert_eq!(
        tr_fc.computed_value("background-image"),
        "linear-gradient(rgb(255, 0, 0)), linear-gradient(rgb(255, 0, 0) 16px, rgb(0, 0, 255) 10px)"
    );
}

#[test]
fn validators_shorthands_and_evaluators_single_source_of_truth() {
    let env = Environment::full_cascade();

    // 1. `color-scheme`、`justify-content: baseline`、`place-content: baseline`。
    let tr1 = resolve_box(
        ".box {
           color-scheme: only light dark;
           color-scheme: normal dark;
           color-scheme: light only dark;
           justify-content: center;
           justify-content: baseline;
           place-content: baseline;
         }",
        &env,
    );
    assert_eq!(tr1.computed_value("color-scheme"), "only light dark");
    assert_eq!(tr1.style.layout.align_content, AlignVal::Baseline);
    assert_eq!(tr1.style.layout.justify_content, AlignVal::Start);

    let tr_cs2 = resolve_box(".box { color-scheme: light dark only; }", &env);
    assert_eq!(tr_cs2.computed_value("color-scheme"), "light dark only");

    // 2. 简写：`animation`、`flex`、`font`、`list-style`、`columns`、`background`。
    let tr2 = resolve_box(
        ".box {
           animation: 1s none fade;
           animation: 1s default;
           flex: 0 1 0;
           flex: 0 1 2;
           font: calc(0) 16px sans-serif;
           list-style: square;
           list-style: none url(x.png) square;
           columns: 0.0;
           columns: 1.0;
           background: red text border-box;
         }",
        &env,
    );
    assert_eq!(tr2.computed_value("animation-name"), "fade");
    assert_eq!(tr2.computed_value("animation-fill-mode"), "none");
    assert_eq!(tr2.style.layout.flex_grow, FixedFactor::from_f64(0.0));
    assert_eq!(tr2.style.layout.flex_shrink, FixedFactor::from_f64(1.0));
    assert_eq!(
        tr2.style.layout.flex_basis,
        SizeValue::Length(LengthPercentage::Px(FixedPx::ZERO))
    );
    assert_eq!(tr2.style.text.font_weight, 1);
    assert_eq!(tr2.style.text.font_size, FixedPx::from_px_i32(16));
    assert_eq!(tr2.computed_value("list-style-type"), "square");
    assert_eq!(tr2.computed_value("column-width"), "0px");
    assert_eq!(
        tr2.style.paint.background_origin,
        BackgroundBoxVal::BorderBox
    );
    assert_eq!(tr2.style.paint.background_clip, BackgroundBoxVal::Text);

    let tr_sh2 = resolve_box(
        ".box {
           animation: 1s \"slide-in\";
           flex: 0px 1 2;
           font: 0/0 sans-serif;
           background-clip: border-area;
         }",
        &env,
    );
    assert_eq!(tr_sh2.computed_value("animation-name"), "\"slide-in\"");
    assert_eq!(tr_sh2.style.layout.flex_grow, FixedFactor::from_f64(1.0));
    assert_eq!(tr_sh2.style.layout.flex_shrink, FixedFactor::from_f64(2.0));
    assert_eq!(tr_sh2.style.text.font_size, FixedPx::ZERO);
    assert_eq!(
        tr_sh2.style.text.line_height,
        ComputedLineHeight::Number(FixedFactor::from_f64(0.0))
    );
    assert_eq!(
        tr_sh2.style.paint.background_clip,
        BackgroundBoxVal::BorderArea
    );

    // 3. 长手文法收紧：非法字面量全部在预级联被丢弃，合法扩展全部生效。
    let tr3 = resolve_box(
        ".box {
           max-width: 100px; max-width: auto;
           aspect-ratio: 0 / 1;
           grid-column-start: span 2 main;
           grid-column-start: 0;
           grid-column-start: 1 2;
           grid-column-start: foo bar;
           grid-column-start: span -1;
           grid-column-start: span span;
           grid-column-start: 1.0;
           grid-template-columns: 1fr;
           grid-template-columns: repeat(2, bogus());
           grid-auto-columns: 20px;
           grid-auto-columns: none;
           content: linear-gradient(red, blue);
           content: foo();
           clip-path: inset(10px) border-box;
           clip-path: bogus();
           clip-path: inset(10px) inset(20px);
           appearance: none; appearance: bogus;
           animation-name: spin; animation-name: default;
           list-style-type: disc; list-style-type: default;
           animation-timeline: scroll(root inline); animation-timeline: bogus;
           will-change: transform; will-change: default; will-change: none; will-change: all; will-change: opacity, auto;
           transition-property: opacity; transition-property: opacity, none;
           transition-timing-function: steps(2); transition-timing-function: steps(1.0);
           font-feature-settings: \"kern\" 1; font-feature-settings: \"kern\" 1.0;
           mask-position: center, top left;
           animation-iteration-count: 1, calc(-1);
           font-style: oblique 0deg;
           letter-spacing: 0px;
           word-spacing: 10%;
         }",
        &env,
    );
    assert_eq!(
        tr3.style.layout.max_width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(100)))
    );
    assert_eq!(
        tr3.style.layout.aspect_ratio,
        AspectRatioVal::Ratio(FixedFactor::from_f64(0.0), FixedFactor::from_f64(1.0))
    );
    assert_eq!(tr3.computed_value("grid-column-start"), "span 2 main");
    assert_eq!(tr3.computed_value("grid-template-columns"), "1fr");
    assert_eq!(tr3.computed_value("grid-auto-columns"), "20px");
    assert_eq!(
        tr3.computed_value("content"),
        "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"
    );
    assert_eq!(tr3.computed_value("clip-path"), "inset(10px) border-box");
    assert_eq!(tr3.computed_value("animation-name"), "spin");
    assert_eq!(tr3.computed_value("list-style-type"), "disc");
    assert_eq!(tr3.computed_value("will-change"), "transform");
    assert_eq!(tr3.computed_value("transition-property"), "opacity");
    assert_eq!(tr3.computed_value("transition-timing-function"), "steps(2)");
    assert_eq!(tr3.computed_value("font-feature-settings"), "\"kern\"");
    assert_eq!(tr3.computed_value("animation-iteration-count"), "1, 0");
    assert_eq!(tr3.style.text.font_style, FontStyleVal::Normal);
    assert_eq!(tr3.computed_value("font-style"), "normal");
    assert_eq!(tr3.style.text.letter_spacing, SpacingVal::Normal);
    assert_eq!(tr3.computed_value("letter-spacing"), "normal");
    assert_eq!(
        tr3.style.text.word_spacing,
        SpacingVal::Percent(FixedPercent::from_f64_percent(10.0))
    );

    // 4. `font-weight: bolder` 在 950 保持 950，`lighter` 在 50 保持 50。
    let mut parent_950 = Inherited::root(&env);
    parent_950.font_weight = 950;
    let sheet_w = CompiledSheet::parse_css(
        ".b { font-weight: bolder; } .l { font-weight: lighter; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers_w = StyleLayers {
        components: &[&sheet_w],
        ..StyleLayers::EMPTY
    };
    let tr_b = Resolve::resolve_layers_with_trace(
        &layers_w,
        &Facts::standalone(NodeFacts::new("div").with_classes(["b"])),
        &parent_950,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_b.style.text.font_weight, 950);

    let mut parent_50 = Inherited::root(&env);
    parent_50.font_weight = 50;
    let tr_l = Resolve::resolve_layers_with_trace(
        &layers_w,
        &Facts::standalone(NodeFacts::new("div").with_classes(["l"])),
        &parent_50,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_l.style.text.font_weight, 50);
}

#[test]
fn custom_props_indirect_cycles_text_scale_lh_rlh_and_initial_light_dark() {
    let env = Environment::full_cascade();

    // 1. 间接 `font-size` 循环精确失效环上全部中间属性（未注册→GI、非继承注册→initial、可继承注册→父值），
    //    非环上观测者 `--other: var(--e)` 仍解析为 `--e` 的回退初始值。
    let sheet_cyc = CompiledSheet::parse_css(
        "@property --e { syntax: \"<length>\"; inherits: false; initial-value: 10px; }
         @property --reg-mid { syntax: \"<length>\"; inherits: false; initial-value: 77px; }
         @property --reg-parent { syntax: \"<length>\"; inherits: true; initial-value: 11px; }
         .parent { --reg-parent: 99px; }
         .child {
           --e: 2em;
           --mid: var(--e, 50px);
           --reg-mid: var(--mid);
           --reg-parent: var(--reg-mid);
           --other: var(--e);
           font-size: var(--reg-parent);
           width: var(--mid);
           height: var(--reg-mid);
           padding-top: var(--reg-parent);
           padding-left: var(--other);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers_cyc = StyleLayers {
        components: &[&sheet_cyc],
        ..StyleLayers::EMPTY
    };
    let mut tree_cyc = ElementTree::new();
    let p_id = tree_cyc.add_node(None, NodeFacts::new("div").with_classes(["parent"]));
    let c_id = tree_cyc.add_node(Some(p_id), NodeFacts::new("div").with_classes(["child"]));
    let tree_cyc = Arc::new(tree_cyc);
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers_cyc,
        &Facts::in_tree(Arc::clone(&tree_cyc), p_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers_cyc,
        &Facts::in_tree(tree_cyc, c_id),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.style.text.font_size, FixedPx::from_px_i32(16));
    assert_eq!(c_tr.style.layout.width, SizeValue::Auto);
    assert_eq!(
        c_tr.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(77)))
    );
    assert_eq!(
        c_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(99))
    );
    assert_eq!(
        c_tr.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );

    // 2. `text_scale = 2.0` 下混合 `@property <length>` `calc(1rem + 1px)` 及多跳未注册链 + 子元素继承。
    let scaled_env = Environment {
        text_scale: FixedFactor::from_f64(2.0),
        ..Environment::full_cascade()
    };
    let sheet_ts = CompiledSheet::parse_css(
        "@property --c { syntax: \"<length>\"; inherits: true; initial-value: 0px; }
         .parent {
           --c: calc(1rem + 1px);
           --u: calc(var(--c) + 1px);
           width: var(--c);
           font-size: var(--c);
         }
         .child {
           width: var(--u);
           font-size: var(--u);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers_ts = StyleLayers {
        components: &[&sheet_ts],
        ..StyleLayers::EMPTY
    };
    let mut tree_ts = ElementTree::new();
    let tp = tree_ts.add_node(None, NodeFacts::new("div").with_classes(["parent"]));
    let tc = tree_ts.add_node(Some(tp), NodeFacts::new("div").with_classes(["child"]));
    let tree_ts = Arc::new(tree_ts);
    let p_ts = Resolve::resolve_layers_with_trace(
        &layers_ts,
        &Facts::in_tree(Arc::clone(&tree_ts), tp),
        &Inherited::root(&scaled_env),
        None,
        &scaled_env,
    )
    .unwrap();
    assert_eq!(
        p_ts.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(33)))
    );
    assert_eq!(p_ts.style.text.font_size, FixedPx::from_px_i32(34));
    let c_ts = Resolve::resolve_layers_with_trace(
        &layers_ts,
        &Facts::in_tree(tree_ts, tc),
        &Inherited::from_parent(&p_ts.style),
        Some(&p_ts.style),
        &scaled_env,
    )
    .unwrap();
    assert_eq!(
        c_ts.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(34)))
    );
    assert_eq!(c_ts.style.text.font_size, FixedPx::from_px_i32(36));

    // 3. `lh` / `rlh` 基于真实计算行高，且 `font-size: 2lh` / `line-height: 2lh` 使用父级行高。
    let sheet_lh = CompiledSheet::parse_css(
        ":root { font-size: 16px; line-height: 2; width: 10lh; }
         .p { font-size: 20px; line-height: 30px; }
         .c1 { line-height: 2lh; width: 1lh; height: 5rlh; }
         .c2 { font-size: 2lh; line-height: 50px; width: 1lh; }
         @property --em-lh { syntax: \"<length>\"; inherits: false; initial-value: 0px; }
         .c3 { --em-lh: 2em; font: 30px/var(--em-lh) sans-serif; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers_lh = StyleLayers {
        components: &[&sheet_lh],
        ..StyleLayers::EMPTY
    };
    let mut tree_lh = ElementTree::new();
    let r_id = tree_lh.add_node(
        None,
        NodeFacts::new("html").with_states(PseudoStateFlags::ROOT),
    );
    let lp_id = tree_lh.add_node(Some(r_id), NodeFacts::new("div").with_classes(["p"]));
    let lc1 = tree_lh.add_node(Some(lp_id), NodeFacts::new("div").with_classes(["c1"]));
    let lc2 = tree_lh.add_node(Some(lp_id), NodeFacts::new("div").with_classes(["c2"]));
    let lc3 = tree_lh.add_node(Some(lp_id), NodeFacts::new("div").with_classes(["c3"]));
    let tree_lh = Arc::new(tree_lh);
    let r_tr = Resolve::resolve_layers_with_trace(
        &layers_lh,
        &Facts::in_tree(Arc::clone(&tree_lh), r_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        r_tr.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(320)))
    );
    let lp_tr = Resolve::resolve_layers_with_trace(
        &layers_lh,
        &Facts::in_tree(Arc::clone(&tree_lh), lp_id),
        &Inherited::from_parent(&r_tr.style),
        Some(&r_tr.style),
        &env,
    )
    .unwrap();
    let c1_tr = Resolve::resolve_layers_with_trace(
        &layers_lh,
        &Facts::in_tree(Arc::clone(&tree_lh), lc1),
        &Inherited::from_parent(&lp_tr.style),
        Some(&lp_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        c1_tr.style.text.line_height,
        ComputedLineHeight::Px(FixedPx::from_px_i32(60))
    );
    assert_eq!(
        c1_tr.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(60)))
    );
    assert_eq!(
        c1_tr.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(160)))
    );
    let c2_tr = Resolve::resolve_layers_with_trace(
        &layers_lh,
        &Facts::in_tree(Arc::clone(&tree_lh), lc2),
        &Inherited::from_parent(&lp_tr.style),
        Some(&lp_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c2_tr.style.text.font_size, FixedPx::from_px_i32(60));
    assert_eq!(
        c2_tr.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50)))
    );
    let c3_tr = Resolve::resolve_layers_with_trace(
        &layers_lh,
        &Facts::in_tree(tree_lh, lc3),
        &Inherited::from_parent(&lp_tr.style),
        Some(&lp_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c3_tr.style.text.font_size, FixedPx::from_px_i32(30));
    assert_eq!(
        c3_tr.style.text.line_height,
        ComputedLineHeight::Px(FixedPx::from_px_i32(60))
    );

    // 4. `@property initial-value: light-dark(red, blue)` 即使在深色配色方案下仍按 Light 求值。
    let dark_env = Environment {
        color_scheme: ColorSchemePref::Dark,
        ..Environment::full_cascade()
    };
    let tr_ld = resolve_box(
        "@property --ld { syntax: \"<color>\"; inherits: false; initial-value: light-dark(red, blue); }
         .box { color-scheme: dark; color: var(--ld); }",
        &dark_env,
    );
    assert_eq!(tr_ld.style.text.color, ColorRgba::new(255, 0, 0, 255));
}

#[test]
fn color4_5_comma_rejection_hwb_wide_gamut_mix_clamping_and_forced_colors() {
    let env = Environment::full_cascade();

    // 1. 空格语法颜色函数拒绝逗号分隔参数；`color-mix()` 字面超界拒绝而 `calc()` 钳制；`infinity` 相对颜色正常求值。
    assert!(
        CompiledSheet::parse_css(
            ".box { color: rgb(from red, r, g, b); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err(),
        "comma-separated relative `rgb(from ...)` must be rejected"
    );
    assert!(
        CompiledSheet::parse_css(
            ".box { color: color-mix(in srgb, red -10%, blue); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err(),
        "literal negative percentage in `color-mix()` must be rejected"
    );
    assert!(
        CompiledSheet::parse_css(
            ".box { color: color-mix(in srgb, red 120%, blue); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err(),
        "literal >100% percentage in `color-mix()` must be rejected"
    );
    let tr = resolve_box(
        ".box {
           color: rgb(1, 2, 3);
           color: oklab(0.5, 0.1, 0.1);
           color: lab(50%, 10, 20);
           color: lch(50%, 10, 120);
           color: hwb(120, 10%, 20%);
           color: color(srgb, 1, 0, 0);
           --bad-rel: from red, r, g, b;
           --neg-pct: -10%;
           border-left-color: rgb(9, 8, 7);
           border-left-color: rgb(var(--bad-rel));
           background-color: color-mix(in srgb, red calc(-10%), blue);
           border-top-color: color-mix(in srgb, red calc(120%), blue);
           border-right-color: color-mix(in srgb, red calc(NaN * 1%), blue);
           border-bottom-color: rgb(4, 5, 6);
           border-bottom-color: color-mix(in srgb, red var(--neg-pct), blue);
           outline-color: rgb(from red calc(r + calc(infinity)) g b);
         }",
        &env,
    );
    assert_eq!(tr.style.text.color, ColorRgba::new(1, 2, 3, 255));
    // `rgb(var(--bad-rel))` 经替换后被拒绝 -> IACVT 回退到 `currentColor`（`rgb(1, 2, 3)`）。
    assert_eq!(
        tr.style.paint.border_color.left,
        ColorRgba::new(1, 2, 3, 255)
    );
    assert_eq!(
        tr.style.paint.background_color,
        ColorRgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        tr.style.paint.border_color.top,
        ColorRgba::new(255, 0, 0, 255)
    );
    assert_eq!(
        tr.style.paint.border_color.right,
        ColorRgba::new(0, 0, 255, 255)
    );
    // `var(--neg-pct)` 替换后的字面 `-10%` 被拒绝 -> IACVT 回退到 `currentColor`（`rgb(1, 2, 3)`）。
    assert_eq!(
        tr.style.paint.border_color.bottom,
        ColorRgba::new(1, 2, 3, 255)
    );
    assert_eq!(tr.style.paint.outline_color, ColorRgba::new(255, 0, 0, 255));

    // 2. 宽色域 HWB 相对颜色不翻转色相也不在 `l ∈ {0, 1}` 丢失色相。
    let tr_hwb = resolve_box(
        ".box {
           color: hwb(from color(srgb 2 1 1) h w b);
           background-color: hwb(from color(srgb 1.5 0.5 0.5) calc(h + 120) w b);
         }",
        &env,
    );
    assert_eq!(tr_hwb.computed_value("color"), "color(srgb 2 1 1)");
    assert_eq!(
        tr_hwb.computed_value("background-color"),
        "color(srgb 0.5 1.5 0.5)"
    );

    // 3. `forced-colors: active` 下 `preserve-parent-color` 与 `none` 区分、`initial`/`unset`/IACVT 跟踪 `currentColor`。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let sheet_fc = CompiledSheet::parse_css(
        ".p-auto { forced-color-adjust: auto; color: rgb(10, 20, 30); }
         .c-preserve {
           forced-color-adjust: preserve-parent-color;
           background-color: rgb(255, 0, 0);
           border-top-color: initial;
           border-right-color: unset;
           border-bottom-color: var(--missing);
         }
         .c-preserve-own {
           forced-color-adjust: preserve-parent-color;
           color: rgb(1, 2, 3);
           background-color: rgb(255, 0, 0);
         }
         .c-none {
           forced-color-adjust: none;
           background-color: rgb(255, 0, 0);
         }
         .link-auto {
           color: LinkText;
           border-top: 1px solid red;
           border-top-color: initial;
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let fc_layers = StyleLayers {
        components: &[&sheet_fc],
        ..StyleLayers::EMPTY
    };
    let mut fc_tree = ElementTree::new();
    let pa = fc_tree.add_node(None, NodeFacts::new("div").with_classes(["p-auto"]));
    let cp = fc_tree.add_node(Some(pa), NodeFacts::new("div").with_classes(["c-preserve"]));
    let cpo = fc_tree.add_node(
        Some(pa),
        NodeFacts::new("div").with_classes(["c-preserve-own"]),
    );
    let cn = fc_tree.add_node(Some(pa), NodeFacts::new("div").with_classes(["c-none"]));
    let la = fc_tree.add_node(None, NodeFacts::new("a").with_classes(["link-auto"]));
    let fc_tree = Arc::new(fc_tree);

    let pa_tr = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), pa),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    )
    .unwrap();
    assert_eq!(pa_tr.style.text.color, fc_env.system_colors.canvas_text);

    let parent_inherited = Inherited::from_parent(&pa_tr.style);
    let cp_tr = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), cp),
        &parent_inherited,
        Some(&pa_tr.style),
        &fc_env,
    )
    .unwrap();
    assert_eq!(cp_tr.style.text.color, fc_env.system_colors.canvas_text);
    assert_eq!(
        cp_tr.style.paint.background_color,
        ColorRgba::new(255, 0, 0, 255)
    );
    assert_eq!(
        cp_tr.style.paint.border_color.top,
        fc_env.system_colors.canvas_text
    );
    assert_eq!(
        cp_tr.style.paint.border_color.right,
        fc_env.system_colors.canvas_text
    );
    assert_eq!(
        cp_tr.style.paint.border_color.bottom,
        fc_env.system_colors.canvas_text
    );

    let cpo_tr = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), cpo),
        &parent_inherited,
        Some(&pa_tr.style),
        &fc_env,
    )
    .unwrap();
    assert_eq!(cpo_tr.style.text.color, ColorRgba::new(1, 2, 3, 255));
    assert_eq!(
        cpo_tr.style.paint.background_color,
        ColorRgba::new(255, 0, 0, 255)
    );

    let cn_tr = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(Arc::clone(&fc_tree), cn),
        &parent_inherited,
        Some(&pa_tr.style),
        &fc_env,
    )
    .unwrap();
    assert_eq!(cn_tr.style.text.color, ColorRgba::new(10, 20, 30, 255));
    assert_eq!(
        cn_tr.style.paint.background_color,
        ColorRgba::new(255, 0, 0, 255)
    );

    let la_tr = Resolve::resolve_layers_with_trace(
        &fc_layers,
        &Facts::in_tree(fc_tree, la),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    )
    .unwrap();
    assert_eq!(la_tr.style.text.color, fc_env.system_colors.link_text);
    assert_eq!(
        la_tr.style.paint.border_color.top,
        fc_env.system_colors.link_text
    );
}
