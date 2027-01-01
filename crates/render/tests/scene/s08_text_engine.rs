//! S08 文本引擎扩展场景集成测试：
//! - 统一最优断行（`balance` / `pretty` / `stable` / `>10` 行回退 / `>512` 尾窗 / 宽度不变式）；
//! - `text-align: justify`、`text-indent`（`hanging` / `each-line` / 负缩进离屏预整形外扩）；
//! - `white-space` 全部组合、`white-space-collapse`、`tab-size`、`word-spacing`、`text-transform`；
//! - `text-overflow: "<string>"`、`font` 简写（含系统字体）、`font-variant-caps` 合成小型大写、
//!   `font-feature-settings`、`font-variation-settings`、`-webkit-font-smoothing`；
//! - `hyphens: none | manual | auto`（内置英文 Liang 与 `TextAssets::with_hyphenation_provider`）；
//! - S07 增量发射与全量重建等价性。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use zenui::prelude::*;
use zenui_render::{
    FontAsset, HyphenationProvider, InteractionPaths, Scene, SceneCache, SceneEnv, TextAssets,
    Viewport,
};
use zenui_style::cascade::{
    FontSmoothingVal, FontVariantCapsVal, HyphensVal, TextAlignVal, TextOverflowVal,
    TextTransformVal, TextWrapStyleVal, WhiteSpaceCollapseVal,
};
use zenui_test_support::TUFFY;

fn tuffy_assets() -> TextAssets {
    TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY))
}

fn tuffy_cache() -> SceneCache {
    SceneCache::with_text_assets(tuffy_assets()).expect("tuffy cache")
}

/// 统计每行可见字形的水平包络（排除 Parley 居中/断行时留在行尾的悬挂空白占位）。
fn line_widths_of(el: &zenui_render::SceneElement) -> Vec<(f32, f32)> {
    type GlyphSpan = (u32, f32, f32);
    let mut lines: Vec<(f32, Vec<GlyphSpan>)> = Vec::new();
    for run in el.text() {
        let base = run.baseline();
        let entry = match lines.iter_mut().find(|l| (l.0 - base).abs() < 1.0) {
            Some(e) => e,
            None => {
                lines.push((base, Vec::new()));
                lines.last_mut().unwrap()
            }
        };
        for g in run.glyphs() {
            entry.1.push((g.id, g.x, g.x + g.advance));
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines
        .into_iter()
        .filter_map(|(_, mut glyphs)| {
            // Tuffy 中字形 ID 3 为空格；跳过悬挂在行尾的空格以测量纯可见墨迹宽度。
            while glyphs.last().is_some_and(|g| g.0 == 3) {
                glyphs.pop();
            }
            let min_x = glyphs.iter().map(|g| g.1).fold(f32::MAX, f32::min);
            let max_x = glyphs.iter().map(|g| g.2).fold(f32::MIN, f32::max);
            (min_x < max_x).then_some((min_x, max_x))
        })
        .collect()
}

fn variance(widths: &[f32]) -> f64 {
    let n = widths.len() as f64;
    let mean = widths.iter().map(|&w| f64::from(w)).sum::<f64>() / n;
    widths
        .iter()
        .map(|&w| {
            let d = f64::from(w) - mean;
            d * d
        })
        .sum::<f64>()
        / n
}

#[test]
fn s08_text_wrap_balance_pretty_stable_justify_and_indent() {
    let long_para: String = (0..560).map(|i| format!("w{i} ")).collect();
    let heading = "Building native desktop interfaces with Rust and GPU rendering";
    let orphan_para = "This short paragraph should avoid leaving a single tiny orphan word alone";
    let justify_para =
        "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron";
    let many_lines = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty twentyone twentytwo";

    let mut app = Runtime::new();
    let _win = app
        .open_window("main", move |_| {
            let lp = long_para.clone();
            view! {
                <view style="display: flex; flex-direction: column; width: 420px; gap: 8px; font-size: 16px">
                    <text aria:label="GreedyHeading" style="width: 340px; text-wrap-style: auto">
                        {heading}
                    </text>
                    <text aria:label="BalancedHeading" class="text-balance" style="width: 340px">
                        {heading}
                    </text>
                    <text aria:label="BalancedCentered" class="text-balance text-center" style="width: 340px">
                        {heading}
                    </text>
                    <text aria:label="GreedyPretty" style="width: 248px; text-wrap-style: auto">
                        {orphan_para}
                    </text>
                    <text aria:label="PrettyPara" class="text-pretty" style="width: 248px">
                        {orphan_para}
                    </text>
                    <text aria:label="StablePara" style="width: 248px; text-wrap-style: stable">
                        {orphan_para}
                    </text>
                    <text aria:label="LongPretty" class="text-pretty" style="width: 260px">
                        {once(lp)}
                    </text>
                    <text aria:label="OverTenBalance" class="text-balance" style="width: 90px">
                        {many_lines}
                    </text>
                    <text aria:label="OverTenGreedy" style="width: 90px; text-wrap-style: auto">
                        {many_lines}
                    </text>
                    <text aria:label="LeftPara" class="text-left" style="width: 260px">
                        {justify_para}
                    </text>
                    <text aria:label="JustifyPara" class="text-justify" style="width: 260px">
                        {justify_para}
                    </text>
                    <text aria:label="IndentNormal" style="width: 240px; text-indent: 32px">
                        {justify_para}
                    </text>
                    <text aria:label="IndentHanging" style="width: 240px; text-indent: 32px hanging">
                        {justify_para}
                    </text>
                    <text aria:label="IndentEachLine" style="width: 240px; white-space: pre-wrap; text-indent: 24px each-line">
                        {"First paragraph line\nSecond paragraph line"}
                    </text>
                </view>
            }
        })
        .expect("open window");

    let snap = app.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        Viewport::new(480.0, 6000.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let el = |label: &str| {
        let id = snap.find_label(label).expect(label).id();
        scene.node(id).expect(label)
    };

    // 1. `text-balance` strictly lowers variance, preserves line count, and preserves box width.
    let g_h = el("GreedyHeading");
    let b_h = el("BalancedHeading");
    assert_eq!(
        b_h.resolved_style().text_wrap_style(),
        TextWrapStyleVal::Balance
    );
    let g_lines = line_widths_of(g_h);
    let b_lines = line_widths_of(b_h);
    assert_eq!(b_lines.len(), g_lines.len());
    assert!(b_lines.len() >= 2);
    let g_ws: Vec<f32> = g_lines.iter().map(|(l, r)| r - l).collect();
    let b_ws: Vec<f32> = b_lines.iter().map(|(l, r)| r - l).collect();
    assert!(
        variance(&b_ws) * 2.0 < variance(&g_ws),
        "balance must significantly cut variance: greedy={g_ws:?} balanced={b_ws:?}"
    );
    assert!(
        (b_h.rect().width - g_h.rect().width).abs() < 0.5,
        "balance must preserve box width"
    );

    // Balanced + center still centers every line horizontally inside its 340px box.
    let bc = el("BalancedCentered");
    let bc_lines = line_widths_of(bc);
    assert_eq!(bc_lines.len(), b_lines.len());
    for (l, r) in &bc_lines {
        let left_margin = *l - bc.rect().x;
        let right_margin = bc.rect().right() - *r;
        assert!(
            (left_margin - right_margin).abs() < 4.0,
            "balanced centered line must stay symmetric: left={left_margin} right={right_margin}"
        );
    }

    // 2. `text-pretty` keeps lines <= greedy and never drops content; long >512-unit paragraph succeeds cleanly.
    let gp = el("GreedyPretty");
    let pp = el("PrettyPara");
    assert_eq!(
        pp.resolved_style().text_wrap_style(),
        TextWrapStyleVal::Pretty
    );
    let gp_lines = line_widths_of(gp);
    let pp_lines = line_widths_of(pp);
    assert!(pp_lines.len() <= gp_lines.len());
    assert!(pp_lines.len() >= 2);
    let gp_last_w = gp_lines.last().map_or(0.0, |&(l, r)| r - l);
    let pp_last_w = pp_lines.last().map_or(0.0, |&(l, r)| r - l);
    assert!(
        pp_last_w > gp_last_w + 10.0,
        "text-pretty must pull extra word(s) onto the orphan last line: pretty={pp_last_w} vs greedy={gp_last_w}"
    );
    let sp = el("StablePara");
    assert_eq!(
        sp.resolved_style().text_wrap_style(),
        TextWrapStyleVal::Stable
    );
    assert_eq!(line_widths_of(sp).len(), gp_lines.len());
    let lp = el("LongPretty");
    assert!(
        line_widths_of(lp).len() > 12,
        "long pretty paragraph (>512 units tail window) must lay out completely"
    );

    // 3. `balance` >10-line cap falls back cleanly to greedy.
    let over_ten_bal = line_widths_of(el("OverTenBalance"));
    let over_ten_greedy = line_widths_of(el("OverTenGreedy"));
    assert!(over_ten_greedy.len() > 10, "fixture must exceed 10 lines");
    assert_eq!(over_ten_bal.len(), over_ten_greedy.len());
    for (a, b) in over_ten_bal.iter().zip(over_ten_greedy.iter()) {
        assert!(((a.1 - a.0) - (b.1 - b.0)).abs() < 0.5);
    }

    // 4. `text-align: justify` stretches interior lines close to container width while leaving last line unstretched.
    let lp_j = el("LeftPara");
    let jp = el("JustifyPara");
    assert_eq!(jp.resolved_style().text_align_val(), TextAlignVal::Justify);
    let lp_lines = line_widths_of(lp_j);
    let jp_lines = line_widths_of(jp);
    assert_eq!(jp_lines.len(), lp_lines.len());
    assert!(jp_lines.len() >= 3);
    let first_left_w = lp_lines[0].1 - lp_lines[0].0;
    let first_just_w = jp_lines[0].1 - jp_lines[0].0;
    assert!(
        first_just_w > first_left_w + 5.0 && (260.0 - first_just_w).abs() < 4.0,
        "justified interior line must stretch to fill 260px: left={first_left_w} just={first_just_w}"
    );
    let last_left_w = lp_lines.last().unwrap().1 - lp_lines.last().unwrap().0;
    let last_just_w = jp_lines.last().unwrap().1 - jp_lines.last().unwrap().0;
    assert!(
        (last_just_w - last_left_w).abs() < 1.0,
        "justified last line must remain unstretched: left={last_left_w} just={last_just_w}"
    );

    // 5. `text-indent` normal, `hanging`, and `each-line`.
    let ind_n = line_widths_of(el("IndentNormal"));
    assert!(ind_n.len() >= 2);
    assert!(
        (ind_n[0].0 - ind_n[1].0 - 32.0).abs() < 2.0,
        "normal text-indent must indent first line by 32px: {ind_n:?}"
    );
    let ind_h = line_widths_of(el("IndentHanging"));
    assert!(ind_h.len() >= 2);
    assert!(
        (ind_h[1].0 - ind_h[0].0 - 32.0).abs() < 2.0,
        "hanging text-indent must indent lines 2+ by 32px: {ind_h:?}"
    );
    let ind_el = line_widths_of(el("IndentEachLine"));
    assert_eq!(ind_el.len(), 2);
    let box_x = el("IndentEachLine").rect().x;
    assert!(
        (ind_el[0].0 - box_x - 24.0).abs() < 2.0 && (ind_el[1].0 - box_x - 24.0).abs() < 2.0,
        "each-line text-indent must indent both hard-break lines by 24px: {ind_el:?}"
    );
}

#[test]
fn s08_white_space_tab_size_word_spacing_transform_opentype_and_smoothing() {
    let mut app = Runtime::new();
    let _win = app
        .open_window("main", |_| {
            view! {
                <view style="display: flex; flex-direction: column; width: 420px; gap: 6px; font-size: 16px">
                    <text aria:label="WsNormal" class="whitespace-normal" style="width: 300px">
                        {"  alpha   beta\ngamma  "}
                    </text>
                    <text aria:label="WsPreLine" class="whitespace-pre-line" style="width: 300px">
                        {"  alpha   beta\ngamma  "}
                    </text>
                    <text aria:label="WsPreWrap" class="whitespace-pre-wrap" style="width: 300px">
                        {"alpha   beta\ngamma"}
                    </text>
                    <text aria:label="TabDefault" class="whitespace-pre" style="width: 360px">
                        {"a\tb"}
                    </text>
                    <text aria:label="TabEight" class="whitespace-pre" style="width: 360px; tab-size: 8">
                        {"a\tb"}
                    </text>
                    <text aria:label="TabPx" class="whitespace-pre" style="width: 360px; tab-size: 72px">
                        {"a\tb"}
                    </text>
                    <text aria:label="WordSpaceZero" style="width: 300px; word-spacing: 0px">
                        {"one two three"}
                    </text>
                    <text aria:label="WordSpaceWide" style="width: 300px; word-spacing: 20px">
                        {"one two three"}
                    </text>
                    <text aria:label="TransformUpper" class="uppercase" style="width: 300px">
                        {"straße"}
                    </text>
                    <text aria:label="TransformLower" class="lowercase" style="width: 300px">
                        {"HELLO"}
                    </text>
                    <text aria:label="TransformCap" class="capitalize" style="width: 300px">
                        {"don't stop"}
                    </text>
                    <text aria:label="TransformFullWidth" style="width: 300px; text-transform: full-width">
                        {"AB"}
                    </text>
                    <text aria:label="TransformFullKana" style="width: 300px; text-transform: full-size-kana">
                        {"ぁぃ"}
                    </text>
                    <text aria:label="CustomOverflow" style="width: 110px; white-space: nowrap; overflow: hidden; text-overflow: \" [+]\"">
                        {"This text is far too long for 110px"}
                    </text>
                    <text aria:label="FontShorthand" style="font: italic small-caps bold 20px/1.6 sans-serif">
                        {"Abc"}
                    </text>
                    <text aria:label="FontMenu" style="font: menu">
                        {"Menu item"}
                    </text>
                    <text aria:label="SmallCaps" style="font-size: 20px; font-variant-caps: small-caps">
                        {"Ab"}
                    </text>
                    <text aria:label="OpenType" style="font-feature-settings: \"tnum\" 1, \"liga\" 0; font-variation-settings: \"wght\" 650">
                        {"12345"}
                    </text>
                    <text aria:label="SmoothAuto" class="subpixel-antialiased">
                        {"Smooth"}
                    </text>
                    <text aria:label="SmoothAnti" class="antialiased">
                        {"Smooth"}
                    </text>
                    <text aria:label="SmoothNone" style="-webkit-font-smoothing: none">
                        {"Smooth"}
                    </text>
                    <text-input aria:label="EditableSpaces" value={"a   b"} style="width: 200px" />
                </view>
            }
        })
        .expect("open window");

    let snap = app.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        Viewport::new(480.0, 2000.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let el = |label: &str| {
        let id = snap.find_label(label).expect(label).id();
        scene.node(id).expect(label)
    };

    // White-space collapse modes.
    assert_eq!(
        el("WsNormal").resolved_style().white_space_collapse(),
        WhiteSpaceCollapseVal::Collapse
    );
    assert_eq!(line_widths_of(el("WsNormal")).len(), 1);
    let pre_line_lines = line_widths_of(el("WsPreLine"));
    assert_eq!(pre_line_lines.len(), 2);
    assert!(
        (pre_line_lines[0].0 - pre_line_lines[1].0).abs() < 0.5,
        "pre-line must strip leading spaces on line 1 so both lines align at left edge: {pre_line_lines:?}"
    );
    assert_eq!(line_widths_of(el("WsPreWrap")).len(), 2);
    let pre_line_w0 = pre_line_lines[0].1 - pre_line_lines[0].0;
    let pre_wrap_w0 = {
        let l = line_widths_of(el("WsPreWrap"))[0];
        l.1 - l.0
    };
    assert!(
        pre_wrap_w0 > pre_line_w0 + 4.0,
        "pre-wrap must preserve multi-space run wider than pre-line: {pre_wrap_w0} vs {pre_line_w0}"
    );

    // Tab-size: preflight default 4 < 8, and explicit 72px lands `'b'` at x + 72.
    let tab_b_x = |label: &str| -> f32 {
        let e = el(label);
        let glyphs: Vec<_> = e.text().iter().flat_map(|r| r.glyphs()).collect();
        glyphs.last().expect("b glyph").x - e.rect().x
    };
    let x4 = tab_b_x("TabDefault");
    let x8 = tab_b_x("TabEight");
    let x72 = tab_b_x("TabPx");
    assert!(
        x8 > x4 + 8.0,
        "tab-size: 8 must advance further than preflight tab-size: 4 ({x8} vs {x4})"
    );
    assert!(
        (x72 - 72.0).abs() < 1.0,
        "tab-size: 72px must align 'b' at column 72px, got {x72}"
    );

    // Word spacing adds 2 * 20px = 40px across two spaces.
    let ws0 = line_widths_of(el("WordSpaceZero"))[0];
    let ws20 = line_widths_of(el("WordSpaceWide"))[0];
    assert!(
        ((ws20.1 - ws20.0) - (ws0.1 - ws0.0) - 40.0).abs() < 2.0,
        "word-spacing: 20px must widen two spaces by ~40px"
    );

    // Text-transform: 1-to-N `"straße" -> "STRASSE"` expands 6 -> 7 glyphs.
    let upper = el("TransformUpper");
    assert_eq!(
        upper.resolved_style().text_transform(),
        TextTransformVal::Uppercase
    );
    let upper_glyphs: usize = upper.text().iter().map(|r| r.glyphs().len()).sum();
    assert_eq!(
        upper_glyphs, 7,
        "straße uppercased to STRASSE must have 7 glyphs"
    );
    assert_eq!(
        el("TransformLower").resolved_style().text_transform(),
        TextTransformVal::Lowercase
    );
    assert_eq!(
        el("TransformLower")
            .text()
            .iter()
            .map(|r| r.glyphs().len())
            .sum::<usize>(),
        5
    );
    assert_eq!(
        el("TransformCap").resolved_style().text_transform(),
        TextTransformVal::Capitalize
    );
    assert_eq!(
        el("TransformCap")
            .text()
            .iter()
            .map(|r| r.glyphs().len())
            .sum::<usize>(),
        10
    );
    assert_eq!(
        el("TransformFullWidth").resolved_style().text_transform(),
        TextTransformVal::FullWidth
    );
    assert_eq!(
        el("TransformFullKana").resolved_style().text_transform(),
        TextTransformVal::FullSizeKana
    );

    // Custom text-overflow string.
    let ov = el("CustomOverflow");
    assert!(matches!(
        ov.resolved_style().text_overflow_val(),
        TextOverflowVal::Custom(id) if id.as_str() == " [+]"
    ));
    let ov_lines = line_widths_of(ov);
    assert_eq!(ov_lines.len(), 1);
    assert!(ov_lines[0].1 - ov_lines[0].0 <= 111.0);

    // Font shorthand & system font `menu`.
    let fs = el("FontShorthand").resolved_style();
    assert!((fs.font_size() - 20.0).abs() < 0.05);
    assert_eq!(fs.font_weight(), 700);
    assert_eq!(fs.font_variant_caps(), FontVariantCapsVal::SmallCaps);
    assert!(el("FontMenu").resolved_style().font_size() > 0.0);

    // Synthetic small-caps shrinks lowercase run on Tuffy (which lacks GSUB `smcp`).
    let sc = el("SmallCaps");
    let sizes: Vec<f32> = sc.text().iter().map(|r| r.font_size()).collect();
    assert!(
        sizes.iter().any(|&s| (s - 20.0).abs() < 0.1)
            && sizes.iter().any(|&s| (s - 16.0).abs() < 0.2),
        "small-caps synthetic fallback must mix 20px upper and ~16px lower runs: {sizes:?}"
    );

    // OpenType features & variations parsed and shaped into runs cleanly.
    let open_type = el("OpenType");
    assert_eq!(
        open_type
            .text()
            .iter()
            .map(|r| r.glyphs().len())
            .sum::<usize>(),
        5
    );
    assert_eq!(
        open_type.resolved_style().font_features().entries().len(),
        2
    );
    assert_eq!(
        open_type.resolved_style().font_variations().entries().len(),
        1
    );

    // `-webkit-font-smoothing` propagates to `TextRun::font_smoothing()`.
    assert_eq!(
        el("SmoothAuto").resolved_style().font_smoothing(),
        FontSmoothingVal::Auto
    );
    assert_eq!(
        el("SmoothAnti").resolved_style().font_smoothing(),
        FontSmoothingVal::Antialiased
    );
    assert_eq!(
        el("SmoothNone").resolved_style().font_smoothing(),
        FontSmoothingVal::None
    );
    assert_eq!(
        el("SmoothAuto").text()[0].font_smoothing(),
        FontSmoothingVal::Auto
    );
    assert_eq!(
        el("SmoothAnti").text()[0].font_smoothing(),
        FontSmoothingVal::Antialiased
    );
    assert_eq!(
        el("SmoothNone").text()[0].font_smoothing(),
        FontSmoothingVal::None
    );

    // `<text-input>` preserves multiple spaces by default via `INTRINSIC_COMPONENTS_CSS`.
    let editable = el("EditableSpaces");
    assert_eq!(
        editable.resolved_style().white_space_collapse(),
        WhiteSpaceCollapseVal::Preserve
    );
    let edit_glyphs: usize = editable.text().iter().map(|r| r.glyphs().len()).sum();
    assert_eq!(
        edit_glyphs, 5,
        "text-input must preserve all 3 spaces in 'a   b'"
    );
}

struct FixedHyphenProvider {
    calls: AtomicUsize,
}

impl HyphenationProvider for FixedHyphenProvider {
    fn hyphen_points(&self, word: &str) -> Vec<usize> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if word.eq_ignore_ascii_case("qwxzqwxzqwxz") {
            vec![4, 8]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn s08_hyphens_none_manual_auto_and_custom_provider() {
    let mut app = Runtime::new();
    let _win = app
        .open_window("main", |_| {
            view! {
                <view style="display: flex; flex-direction: column; width: 200px; gap: 6px; font-size: 16px">
                    <text aria:label="HyNone" class="hyphens-none" style="width: 72px">
                        {"inter\u{00AD}national"}
                    </text>
                    <text aria:label="HyManualBreak" class="hyphens-manual" style="width: 72px">
                        {"inter\u{00AD}national"}
                    </text>
                    <text aria:label="HyManualFit" class="hyphens-manual" style="width: 240px">
                        {"inter\u{00AD}national"}
                    </text>
                    <text aria:label="HyAutoBuiltin" class="hyphens-auto" style="width: 96px">
                        {"internationalization"}
                    </text>
                    <text aria:label="HyAutoCustom" class="hyphens-auto" style="width: 72px">
                        {"qwxzqwxzqwxz"}
                    </text>
                </view>
            }
        })
        .expect("open window");

    let snap = app.presentation().expect("snap");
    let mut builtin_cache = tuffy_cache();
    let s_builtin = Scene::build_cached(
        &snap,
        Viewport::new(300.0, 600.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut builtin_cache,
    )
    .expect("builtin scene");

    let get = |sc: &Scene, label: &str| {
        let id = snap.find_label(label).unwrap().id();
        sc.node(id).unwrap().clone()
    };

    assert_eq!(
        get(&s_builtin, "HyNone").resolved_style().hyphens(),
        HyphensVal::None
    );
    assert_eq!(line_widths_of(&get(&s_builtin, "HyNone")).len(), 1);

    let manual_break = get(&s_builtin, "HyManualBreak");
    let manual_fit = get(&s_builtin, "HyManualFit");
    assert_eq!(manual_break.resolved_style().hyphens(), HyphensVal::Manual);
    assert_eq!(line_widths_of(&manual_break).len(), 2);
    assert_eq!(line_widths_of(&manual_fit).len(), 1);
    let break_glyphs: usize = manual_break.text().iter().map(|r| r.glyphs().len()).sum();
    let fit_glyphs: usize = manual_fit.text().iter().map(|r| r.glyphs().len()).sum();
    assert_eq!(
        break_glyphs,
        fit_glyphs + 1,
        "broken soft hyphen must insert exactly one visible '-' glyph"
    );

    let auto_builtin = get(&s_builtin, "HyAutoBuiltin");
    assert_eq!(auto_builtin.resolved_style().hyphens(), HyphensVal::Auto);
    #[cfg(feature = "hyphenation-en")]
    assert!(
        line_widths_of(&auto_builtin).len() >= 2,
        "built-in Liang engine must hyphenate 'internationalization' at 96px"
    );
    // 非英语虚构词在内置英文 Liang 引擎下无断点（1 行），确保下方自定义提供器测试非空洞。
    assert_eq!(
        line_widths_of(&get(&s_builtin, "HyAutoCustom")).len(),
        1,
        "built-in engine must leave synthetic non-English word unbroken"
    );

    // Custom `HyphenationProvider` via `TextAssets::with_hyphenation_provider`.
    let provider = Arc::new(FixedHyphenProvider {
        calls: AtomicUsize::new(0),
    });
    let custom_assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_hyphenation_provider(provider.clone());
    let mut custom_cache = SceneCache::with_text_assets(custom_assets).expect("custom cache");
    let s_custom = Scene::build_cached(
        &snap,
        Viewport::new(300.0, 600.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut custom_cache,
    )
    .expect("custom scene");
    let custom_el = get(&s_custom, "HyAutoCustom");
    assert!(
        provider.calls.load(Ordering::Relaxed) > 0,
        "custom HyphenationProvider must actually be invoked"
    );
    assert!(
        line_widths_of(&custom_el).len() >= 2,
        "custom HyphenationProvider must break 'qwxzqwxzqwxz' at 72px"
    );
}

#[test]
fn s08_negative_text_indent_offscreen_culling_and_incremental_parity() {
    #[component]
    fn DynamicS08View(mode: Signal<u8>) -> MountResult<MountPlan> {
        css! {
            .dyn-s08 {
                position: absolute;
                left: 12px;
                top: 60px;
                width: 220px;
            }
            .dyn-s08[data-mode="0"] {
                text-transform: none;
                -webkit-font-smoothing: auto;
            }
            .dyn-s08[data-mode="1"] {
                text-transform: uppercase;
                -webkit-font-smoothing: none;
            }
            .dyn-s08[data-mode="2"] {
                text-transform: capitalize;
                -webkit-font-smoothing: antialiased;
                font-variant-caps: small-caps;
            }
        }
        view! {
            <view style="position: relative; width: 400px; height: 220px; font-size: 16px">
                <text
                    aria:label="NegativeIndentOffscreen"
                    style="position: absolute; left: 310px; top: 16px; width: 140px; text-indent: -80px"
                >
                    {"Protruding text into viewport"}
                </text>
                <text
                    aria:label="DynamicS08"
                    class="dyn-s08"
                    data:mode={move || mode.get().to_string()}
                >
                    {"Dynamic S08 typography parity"}
                </text>
                <button
                    aria:label="StepMode"
                    style="position: absolute; left: 12px; top: 160px; width: 60px; height: 24px"
                    on:click={move || mode.set((mode.get() + 1) % 3)}
                >
                    {"Step"}
                </button>
            </view>
        }
    }

    let mut app = Runtime::new();
    let mode = app.setup(|| signal(0u8)).expect("mode");
    let _win = app
        .open_window("main", move |_| view! { <DynamicS08View mode={mode} /> })
        .expect("open window");

    let vp = Viewport::new(300.0, 220.0, 1.0).expect("vp");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let shared_assets = tuffy_assets();
    let mut cached = SceneCache::with_text_assets(shared_assets.clone()).expect("cached");

    for step in 0..4 {
        if step > 0 {
            app.click_label("StepMode").expect("step mode");
        }
        let snap = app.presentation().expect("snap");
        let inc = Scene::build_cached(&snap, vp, &env, &paths, &mut cached).expect("cached");
        let mut fresh_cache = SceneCache::with_text_assets(shared_assets.clone()).expect("fresh");
        let fresh = Scene::build_cached(&snap, vp, &env, &paths, &mut fresh_cache).expect("fresh");

        let off_id = snap.find_label("NegativeIndentOffscreen").unwrap().id();
        let off_el = inc.node(off_id).expect("offscreen indented node");
        assert!(
            !off_el.text().is_empty(),
            "negative text-indent protruding into viewport must not be pre-shaping culled"
        );
        let min_x = off_el
            .text()
            .iter()
            .flat_map(|r| r.glyphs())
            .map(|g| g.x)
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_x < 295.0,
            "negative-indented glyph must protrude inside [0, 300) viewport, got min_x={min_x}"
        );

        let dyn_id = snap.find_label("DynamicS08").unwrap().id();
        let d_inc = inc.node(dyn_id).expect("inc dyn");
        let d_fresh = fresh.node(dyn_id).expect("fresh dyn");
        assert_eq!(d_inc.resolved_style(), d_fresh.resolved_style());
        assert_eq!(d_inc.text(), d_fresh.text());
        assert_eq!(d_inc.paint_bounds(), d_fresh.paint_bounds());
    }
}
