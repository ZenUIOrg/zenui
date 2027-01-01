//! S08 文本引擎边界回归与不变量测试套件（确定性 Tuffy 字体与合成 GSUB 字体覆盖）。

use super::*;
use crate::assets::FontAsset;
use zenui_style::cascade::{FixedPx, OpenTypeFeature, TextOverflowStringId};
use zenui_test_support::TUFFY;

fn tuffy_shaper() -> TextShaper {
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    TextShaper::with_assets(assets).expect("tuffy shaper")
}

/// 校验零残余合成连字符硬不变量（适用于源文本本身不含 `'-'` 的输入）：
/// 1. 末行任何位置不得出现 `'-'`；
/// 2. 非末行中 `'-'` 只能位于行尾且其后至 `visible_display_byte` 必有可见非空白源字符。
fn assert_no_stray_hyphens(shaped: &ShapedText, context: &str) {
    let disp = shaped.display_text();
    let vis_end = shaped.visible_display_byte();
    let vis_prefix = &disp[..vis_end];
    let lines: Vec<Range<usize>> = shaped.layout().lines().map(|l| l.text_range()).collect();
    for (idx, range) in lines.iter().enumerate() {
        let clamped_start = range.start.min(vis_end);
        let clamped_end = range.end.min(vis_end);
        if clamped_start >= clamped_end {
            continue;
        }
        let seg = &vis_prefix[clamped_start..clamped_end];
        let mut search_from = 0usize;
        while let Some(rel) = seg[search_from..].find('-') {
            let abs = clamped_start + search_from + rel;
            assert!(
                idx + 1 < lines.len(),
                "dangling synthetic '-' on final line ({context}): {disp:?}, lines={lines:?}"
            );
            assert_eq!(
                abs + 1,
                range.end,
                "stray mid-line synthetic '-' ({context}): line={seg:?}, full={disp:?}"
            );
            assert!(
                abs + 1 < vis_end
                    && vis_prefix[abs + 1..]
                        .chars()
                        .any(|c| !c.is_whitespace() && c != '\u{FFFC}'),
                "synthetic '-' precedes suffix or empty tail ({context}): full={disp:?}, vis_end={vis_end}"
            );
            search_from += rel + 1;
        }
    }
}

/// 构造仅含指定 GSUB 特性标签列表的最小合法 OpenType 字体字节。
fn synthetic_gsub_font(tags: &[[u8; 4]]) -> FontData {
    let feature_list_len = 2usize + tags.len() * 6;
    let script_list_off: u16 = 10;
    let feature_list_off: u16 = 12;
    let lookup_list_off: u16 = (12 + feature_list_len) as u16;
    let mut gsub = Vec::with_capacity(14 + feature_list_len);
    gsub.extend_from_slice(&1u16.to_be_bytes());
    gsub.extend_from_slice(&0u16.to_be_bytes());
    gsub.extend_from_slice(&script_list_off.to_be_bytes());
    gsub.extend_from_slice(&feature_list_off.to_be_bytes());
    gsub.extend_from_slice(&lookup_list_off.to_be_bytes());
    gsub.extend_from_slice(&0u16.to_be_bytes());
    gsub.extend_from_slice(&(tags.len() as u16).to_be_bytes());
    for tag in tags {
        gsub.extend_from_slice(tag);
        gsub.extend_from_slice(&0u16.to_be_bytes());
    }
    gsub.extend_from_slice(&0u16.to_be_bytes());

    let mut sfnt = Vec::with_capacity(28 + gsub.len());
    sfnt.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    sfnt.extend_from_slice(&1u16.to_be_bytes());
    sfnt.extend_from_slice(&16u16.to_be_bytes());
    sfnt.extend_from_slice(&0u16.to_be_bytes());
    sfnt.extend_from_slice(&0u16.to_be_bytes());
    sfnt.extend_from_slice(b"GSUB");
    sfnt.extend_from_slice(&0u32.to_be_bytes());
    sfnt.extend_from_slice(&28u32.to_be_bytes());
    sfnt.extend_from_slice(&(gsub.len() as u32).to_be_bytes());
    sfnt.extend_from_slice(&gsub);
    FontData {
        data: parley::fontique::Blob::new(Arc::new(sfnt)),
        index: 0,
    }
}

#[test]
fn s08_multi_tab_synthetic_small_caps_no_underflow_and_exact_hyphen_size() {
    let mut shaper = tuffy_shaper();

    // 1. 多制表符 + 合成小型大写（无原生 `smcp`）：验证第 2、3 个 `\t` 不再触发 `e - seg_cursor` 下溢 panic，
    //    且每个制表符仍按列对齐推进。
    let multi = "inter\u{00AD}national\talpha\tbeta\tgamma";
    let style_clamped = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        hyphens: HyphensVal::Manual,
        font_variant_caps: FontVariantCapsVal::SmallCaps,
        tab_size: TabSizeVal::Px(FixedPx::from_px_i32(64)),
        line_clamp: Some(2),
        text_overflow: TextOverflowVal::Ellipsis,
        ..TextStyle::DEFAULT
    };
    let clamped = shaper.shape(multi, 88.0, style_clamped);
    assert!(clamped.layout().len() <= 2);
    assert_no_stray_hyphens(&clamped, "multi-tab clamped");

    // 2. 混合大小写合成小型大写在连字符断行时不应重复乘算簇宽，且合成 `'-'` 保持原字号（非 0.8x）。
    let mixed = "Inter\u{00AD}National";
    let style_caps = TextStyle {
        hyphens: HyphensVal::Manual,
        font_variant_caps: FontVariantCapsVal::SmallCaps,
        ..TextStyle::DEFAULT
    };
    // 精确测量 `"Inter-"` 在混合合成小型大写下的实际宽度。
    let prefix_w = shaper.shape("Inter-", 500.0, style_caps).layout().width();
    let full_w = shaper
        .shape("InterNational", 500.0, style_caps)
        .layout()
        .width();
    assert!(full_w > prefix_w + 10.0);
    let broken = shaper.shape(mixed, prefix_w + 2.0, style_caps);
    assert_eq!(
        broken.layout().len(),
        2,
        "mixed-case synthetic small-caps must break at 'Inter-' when width fits ({} + 2), got {:?}",
        prefix_w,
        broken.display_text()
    );
    assert_no_stray_hyphens(&broken, "mixed-case small-caps");

    // 验证合成 `'-'` 字形所在 run 为完整 `style.size`，而非 `0.8 * style.size`。
    let shaped_lower = shaper.shape(
        "inter\u{00AD}national",
        60.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            font_variant_caps: FontVariantCapsVal::SmallCaps,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(shaped_lower.layout().len(), 2);
    let all_runs = runs(&shaped_lower, Point::ZERO, FontSmoothingVal::Auto);
    assert!(
        all_runs
            .iter()
            .any(|r| (r.font_size() - TextStyle::DEFAULT.size).abs() < 0.05),
        "synthetic '-' inside all-lowercase small-caps must keep full font_size: {:?}",
        all_runs.iter().map(|r| r.font_size()).collect::<Vec<_>>()
    );
    assert!(
        all_runs
            .iter()
            .any(|r| (r.font_size() - TextStyle::DEFAULT.size * 0.8).abs() < 0.2),
        "lowercase segments must stay 0.8x small-caps"
    );

    // 3. 多制表符在合成小型大写下逐列推进。
    let tab_line = shaper.shape(
        "a\tb\tc",
        500.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            font_variant_caps: FontVariantCapsVal::SmallCaps,
            tab_size: TabSizeVal::Px(FixedPx::from_px_i32(64)),
            ..TextStyle::DEFAULT
        },
    );
    let stops = tab_line.caret_stops(Point::ZERO);
    // 'b' 在第 1 个 64px 制表位，'c' 在第 2 个 128px 制表位。
    assert!(
        (stops[2].1.x - 64.0).abs() < 1.5 && (stops[4].1.x - 128.0).abs() < 1.5,
        "multi-tab small-caps stops must align to 64px and 128px: b={}, c={}",
        stops[2].1.x,
        stops[4].1.x
    );
}

#[test]
fn s08_clamp_shape_zero_stray_hyphens_fill_parity_and_early_line_overflow() {
    let mut shaper = tuffy_shaper();
    let custom_more = TextOverflowVal::Custom(
        TextOverflowStringId::try_intern(" [MORE]").expect("intern custom"),
    );
    let huge_suffix = TextOverflowVal::Custom(
        TextOverflowStringId::try_intern(" [WIDER THAN CONTAINER OVERFLOW]").expect("intern wide"),
    );

    // 1. 全矩阵扫描：`{Auto, Balance, Pretty}` × `{Ellipsis, Clip, Custom}` × `{normal, hanging}` × 多宽度。
    for wrap_style in [
        TextWrapStyleVal::Auto,
        TextWrapStyleVal::Balance,
        TextWrapStyleVal::Pretty,
    ] {
        for overflow in [
            TextOverflowVal::Ellipsis,
            TextOverflowVal::Clip,
            custom_more,
            huge_suffix,
        ] {
            for (indent_px, hanging) in [(0, false), (24, true)] {
                for width in [48.0_f32, 72.0, 96.0, 120.0, 140.0] {
                    for text in [
                        "inter\u{00AD}national\u{00AD}ization extra words",
                        "a in\u{00AD}abcdefghijklm zzz",
                        "in\u{00AD}W xx",
                    ] {
                        let style = TextStyle {
                            hyphens: HyphensVal::Manual,
                            text_wrap_style: wrap_style,
                            text_overflow: overflow,
                            line_clamp: Some(2),
                            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(indent_px)),
                            text_indent_flags: TextIndentFlags::from_flags(hanging, false),
                            ..TextStyle::DEFAULT
                        };
                        let shaped = shaper.shape(text, width, style);
                        assert!(shaped.layout().len() <= 2);
                        assert_no_stray_hyphens(
                            &shaped,
                            &format!(
                                "{wrap_style:?}/{overflow:?}/ind={indent_px}/w={width}/{text:?}"
                            ),
                        );
                    }
                }
            }
        }
    }

    // 2. 回退分支（超宽收尾串导致 `best == None`）绝不留下悬空末行 `'-'`。
    let fallback_shaped = shaper.shape(
        "inter\u{00AD}national extra",
        72.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            line_clamp: Some(2),
            text_overflow: huge_suffix,
            ..TextStyle::DEFAULT
        },
    );
    assert_no_stray_hyphens(&fallback_shaped, "fallback huge suffix");
    assert!(
        !fallback_shaped.display_text().ends_with('-'),
        "fallback must not end with dangling synthetic '-': {:?}",
        fallback_shaped.display_text()
    );

    // 3. `line-clamp` + `balance` 不得因前序行均衡导致截断欠填充（与贪心 `auto` 截断保持等价可见前缀）。
    let para = "one two three four five six seven eight nine ten eleven twelve";
    let clamp_auto = shaper.shape(
        para,
        140.0,
        TextStyle {
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            text_wrap_style: TextWrapStyleVal::Auto,
            ..TextStyle::DEFAULT
        },
    );
    let clamp_bal = shaper.shape(
        para,
        140.0,
        TextStyle {
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            text_wrap_style: TextWrapStyleVal::Balance,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(clamp_bal.display_text(), clamp_auto.display_text());
    assert_eq!(clamp_bal.visible_chars(), clamp_auto.visible_chars());

    // 4. 前序行（Line 0）超宽但总行数 <= max_lines 时，截断必须定位到超宽的 Line 0 而非 Line 1。
    let early_ov = shaper.shape(
        "supercalifragilistic short",
        60.0,
        TextStyle {
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        layout_end_extent(early_ov.layout()) <= 60.0 + WIDTH_EPSILON,
        "early overflowing line must be clamped within 60px, got {}",
        layout_end_extent(early_ov.layout())
    );
    assert!(
        early_ov.display_text().ends_with('…'),
        "early line overflow must append ellipsis: {:?}",
        early_ov.display_text()
    );

    // 5. 末行截断不被合成连字符提前截短：`"a\u{00AD}bcdefghijklmno"` 在 100px 应填满至多字符再省略，而非 `"a…"`。
    let not_short = shaper.shape(
        "a\u{00AD}bcdefghijklmno",
        100.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            line_clamp: Some(1),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        not_short.visible_chars() >= 4,
        "single-line clamp must not cap at early soft hyphen 'a-': got {:?} (visible={})",
        not_short.display_text(),
        not_short.visible_chars()
    );
    assert_no_stray_hyphens(&not_short, "single-line soft hyphen clamp");
}

#[test]
fn s08_signed_text_indent_fits_clamp_and_measure_parity() {
    let mut shaper = tuffy_shaper();
    let sample = "Building native";
    let sample_w = shaper
        .shape(sample, 500.0, TextStyle::DEFAULT)
        .layout()
        .width();

    // 1. 负 `text-indent: -40px` 扩大首行可用宽度至 `width + 40`：自然宽落在 `(width, width + 40)` 不截断。
    let neg_fit_w = (sample_w - 15.0).max(20.0);
    let neg_fit = shaper.shape(
        sample,
        neg_fit_w,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-40)),
            text_wrap: TextWrapMode::NoWrap,
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        !neg_fit.is_truncated(),
        "negative text-indent must allow advance ({sample_w}) <= width ({neg_fit_w}) + 40 without truncating"
    );

    // 超出 `width + 40` 时应截断，且保留大于 `width`（利用负缩进空间）的可见前缀。
    let long_neg = "Building native desktop interfaces with Rust";
    let neg_trunc = shaper.shape(
        long_neg,
        100.0,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-40)),
            text_wrap: TextWrapMode::NoWrap,
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(neg_trunc.is_truncated());
    assert!(layout_end_extent(neg_trunc.layout()) <= 100.0 + WIDTH_EPSILON);
    assert!(
        neg_trunc.layout().width() > 105.0,
        "truncated negative-indent line must use expanded width > 100px, got {}",
        neg_trunc.layout().width()
    );

    // 2. 正 `text-indent: 40px` 收缩首行可用宽度至 `width - 40`：`advance + 40 > width` 必须截断。
    let pos_box_w = sample_w + 15.0; // advance < pos_box_w，但 advance + 40 > pos_box_w
    let pos_trunc = shaper.shape(
        sample,
        pos_box_w,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(40)),
            text_wrap: TextWrapMode::NoWrap,
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        pos_trunc.is_truncated(),
        "positive text-indent overflow (advance {sample_w} + 40 > {pos_box_w}) must truncate"
    );
    assert!(layout_end_extent(pos_trunc.layout()) <= pos_box_w + WIDTH_EPSILON);

    // 3. 多行 `line-clamp: 2` 搭配负 `text-indent`（normal / hanging / each-line）不得误删合法第二行。
    let two_line_neg = shaper.shape(
        "Building native desktop interfaces with Rust and GPU rendering",
        220.0,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-120)),
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        !two_line_neg.is_truncated(),
        "2-line paragraph fitting under negative text-indent must not lose line 2: {:?}",
        two_line_neg.display_text()
    );
    assert_eq!(two_line_neg.layout().len(), 2);
    assert!(
        two_line_neg.layout().width() > 220.0,
        "line 0 must actually exceed plain box width via negative indent"
    );

    let hanging_neg = shaper.shape(
        &format!("short\n{sample}"),
        neg_fit_w,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-40)),
            text_indent_flags: TextIndentFlags::from_flags(true, false),
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(!hanging_neg.is_truncated());
    assert_eq!(hanging_neg.layout().len(), 2);

    let each_line_neg = shaper.shape(
        &format!("{sample}\n{sample}"),
        neg_fit_w,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-40)),
            text_indent_flags: TextIndentFlags::from_flags(false, true),
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(!each_line_neg.is_truncated());
    assert_eq!(each_line_neg.layout().len(), 2);

    // 4. `measure()` 在负 `text-indent` 下不向 Taffy 泄漏超过 `avail` 的宽度（避免 `measure`/`emit` 漂移）。
    let (measured, _) = shaper.measure(
        "Building native desktop interfaces with Rust",
        TaffySize {
            width: None,
            height: None,
        },
        TaffySize {
            width: AvailableSpace::Definite(160.0),
            height: AvailableSpace::MaxContent,
        },
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-40)),
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        measured.width <= 160.0,
        "measure() under negative text-indent must report end extent <= avail (160), got {}",
        measured.width
    );
}

#[test]
fn s08_auto_hyphenation_never_splits_1_to_n_expansions_and_preserves_word_ranges() {
    let mut shaper = tuffy_shaper();

    // 1. 启用 `hyphenation-en` 时，内置 Liang 含 `s1s`/`f1f` 模式：`"straßen"` (`"STRASSEN"`) 与
    //    `"oﬃcial"` (`"OFFICIAL"`) 绝不在 1-to-N 展开内部插入连字符或切分截断。
    for input in ["straßen", "oﬃcial", "Fußball"] {
        let style = TextStyle {
            text_transform: TextTransformVal::Uppercase,
            hyphens: HyphensVal::Auto,
            line_clamp: Some(1),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        };
        let prep = shaper.prepare(input, style);
        #[cfg(not(feature = "hyphenation-en"))]
        assert!(
            prep.hyphen_points.is_empty(),
            "without hyphenation-en or custom provider, auto hyphen points must be empty"
        );
        for &pt in &prep.hyphen_points {
            assert!(
                prep.map.is_source_boundary(&prep.display, pt),
                "auto hyphen point {pt} inside {:?} ({:?}) must lie on a source boundary",
                prep.display,
                input
            );
        }
        for w in [36.0_f32, 48.0, 56.0, 64.0, 72.0] {
            let shaped = shaper.shape(input, w, style);
            assert!(
                !shaped.display_text().contains("S-S") && !shaped.display_text().contains("F-F"),
                "1-to-N expansion must never be split by hyphen: {:?}",
                shaped.display_text()
            );
            assert_eq!(
                shaped.caret(Point::ZERO, shaped.visible_chars()),
                shaped.caret(Point::ZERO, shaped.source_chars()),
                "visible boundary caret must match source end caret for {input:?} at w={w}"
            );
            if shaped.visible_chars() < shaped.source_chars() {
                assert!(
                    shaped
                        .selection(
                            Point::ZERO,
                            CharRange::new(shaped.visible_chars(), shaped.source_chars())
                        )
                        .is_empty(),
                    "hidden suffix must have empty selection for {input:?} at w={w}"
                );
            }
        }
    }

    // 2. `word_ranges()` 绝不吞并被折叠/剥离的尾随空白、`\n` 前空格、CJK 段换行或尾随 `\u{00AD}`。
    let collapse_style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Collapse,
        ..TextStyle::DEFAULT
    };
    assert_eq!(
        shaper.shape("hello  ", 400.0, collapse_style).word_ranges(),
        vec![(0, 5)]
    );
    assert_eq!(
        shaper
            .shape("  alpha   beta  ", 400.0, collapse_style)
            .word_ranges(),
        vec![(2, 7), (10, 14)]
    );
    assert_eq!(
        shaper
            .shape(
                "alpha   \nbeta",
                400.0,
                TextStyle {
                    white_space_collapse: WhiteSpaceCollapseVal::PreserveBreaks,
                    ..TextStyle::DEFAULT
                },
            )
            .word_ranges(),
        vec![(0, 5), (9, 13)]
    );
    let cjk_ranges = shaper
        .shape("中文\n排版", 400.0, collapse_style)
        .word_ranges();
    assert!(
        !cjk_ranges.is_empty() && cjk_ranges.iter().all(|&(s, e)| !(s <= 2 && 2 < e)),
        "elided CJK segment break at index 2 must not be absorbed into any word range: {cjk_ranges:?}"
    );
    assert_eq!(
        shaper
            .shape(
                "ｶﾞ  ",
                400.0,
                TextStyle {
                    text_transform: TextTransformVal::FullWidth,
                    white_space_collapse: WhiteSpaceCollapseVal::Collapse,
                    ..TextStyle::DEFAULT
                },
            )
            .word_ranges(),
        vec![(0, 2)]
    );
    assert_eq!(
        shaper
            .shape(
                "hello\u{00AD}",
                400.0,
                TextStyle {
                    hyphens: HyphensVal::Manual,
                    ..TextStyle::DEFAULT
                },
            )
            .word_ranges(),
        vec![(0, 5)]
    );
    assert_eq!(
        shaper
            .shape(
                "foo\r\nbar",
                400.0,
                TextStyle {
                    white_space_collapse: WhiteSpaceCollapseVal::Preserve,
                    ..TextStyle::DEFAULT
                },
            )
            .word_ranges(),
        vec![(0, 3), (5, 8)]
    );
}

#[test]
fn s08_transform_skips_soft_hyphen_and_combining_marks_and_opentype_avoids_double_shrink() {
    let mut shaper = tuffy_shaper();

    // 1. 希腊词尾 `Σ` 与 `capitalize` 词内撇号跳过 `\u{00AD}` 及组合附加符。
    for (input, expected) in [
        ("Α\u{00AD}Σ", "ας"),
        ("ΑΣ\u{00AD}Β", "ασβ"),
        ("ΟΔΟ\u{00AD}Σ\u{00AD} ", "οδος "),
        ("Α\u{0301}Σ", "α\u{0301}ς"),
    ] {
        let shaped = shaper.shape(
            input,
            300.0,
            TextStyle {
                text_transform: TextTransformVal::Lowercase,
                white_space_collapse: WhiteSpaceCollapseVal::Preserve,
                ..TextStyle::DEFAULT
            },
        );
        assert_eq!(shaped.display_text(), expected, "lowercase for {input:?}");
    }
    for (input, expected) in [
        ("don\u{00AD}'t", "Don't"),
        ("don'\u{00AD}t", "Don't"),
        ("'hello'", "'Hello'"),
        ("foo''bar", "Foo''Bar"),
        ("e\u{0301}cole", "E\u{0301}cole"),
    ] {
        let shaped = shaper.shape(
            input,
            300.0,
            TextStyle {
                text_transform: TextTransformVal::Capitalize,
                ..TextStyle::DEFAULT
            },
        );
        assert_eq!(shaped.display_text(), expected, "capitalize for {input:?}");
    }

    // 2. 合成小型大写启用时绝不同时下发 `smcp`/`c2sc`/`pcap`/`c2pc`（防止部分表字体双重缩放），
    //    同时保留显式 `font-feature-settings`。
    let font_c2sc_only = synthetic_gsub_font(&[*b"c2sc"]);
    let font_none = synthetic_gsub_font(&[*b"liga"]);
    assert_eq!(
        determine_synthetic_caps(
            FontVariantCapsVal::AllSmallCaps,
            FontFeatureSettingsId::NORMAL,
            Some(&font_c2sc_only),
        ),
        SyntheticCapsMode::AllLetters
    );
    assert!(
        resolve_font_features(
            FontVariantNumericFlags::NORMAL,
            FontVariantCapsVal::AllSmallCaps,
            FontFeatureSettingsId::NORMAL,
            Some(&font_c2sc_only),
        )
        .is_empty(),
        "synthetic AllSmallCaps on c2sc-only font must not emit c2sc/smcp tags"
    );
    let explicit_tnum = FontFeatureSettingsId::try_intern(&[OpenTypeFeature {
        tag: *b"tnum",
        value: 1,
    }])
    .expect("tnum");
    let feats = resolve_font_features(
        FontVariantNumericFlags::NORMAL,
        FontVariantCapsVal::SmallCaps,
        explicit_tnum,
        Some(&font_none),
    );
    assert_eq!(feats.len(), 1);
    assert_eq!(feats[0].tag.to_bytes(), *b"tnum");

    // 3. `letter-spacing` 不再被 `find_hyphen_breaks` 重复计入。
    let ls_style = TextStyle {
        hyphens: HyphensVal::Manual,
        letter_spacing: StyleLetterSpacing::from_fixed(48), // +12px at 16px
        ..TextStyle::DEFAULT
    };
    let inter_hyphen_w = shaper.shape("inter-", 500.0, ls_style).layout().width();
    let ls_broken = shaper.shape("inter\u{00AD}national", inter_hyphen_w + 0.5, ls_style);
    assert_eq!(
        ls_broken.layout().len(),
        2,
        "letter-spacing must not be double-counted against hyphen_advance (w={})",
        inter_hyphen_w + 0.5
    );
    assert_no_stray_hyphens(&ls_broken, "letter-spacing hyphen");

    // 4. 2-to-1 全角浊音合成停靠点非空洞单调验证 + `>512` 尾窗 `pretty` DP 真正消除孤儿末行。
    let fw = shaper.shape(
        "ｶﾞﾊﾟ",
        300.0,
        TextStyle {
            text_transform: TextTransformVal::FullWidth,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(fw.display_text(), "ガパ");
    let stops = fw.caret_stops(Point::ZERO);
    assert_eq!(stops.len(), 5);
    assert!(stops[0].1.x < stops[1].1.x, "after 'ｶﾞ' must advance x");
    assert_eq!(
        stops[1].1, stops[2].1,
        "interior of 2-to-1 composed 'ｶﾞ' collapses to same boundary as end of 'ガ'"
    );
    assert!(stops[2].1.x < stops[3].1.x);
    assert_eq!(stops[3].1, stops[4].1);

    // 构造 >512 单元长段并在尾行制造单字孤儿，验证 `pretty` 尾窗在 `hanging` 与 `each-line` 下均真实生效。
    let mut long_para = String::new();
    for i in 0..540 {
        if i > 0 {
            long_para.push(' ');
        }
        long_para.push_str(if i % 5 == 0 { "medium" } else { "word" });
    }
    long_para.push_str(" end");
    for flags in [
        TextIndentFlags::from_flags(true, false),
        TextIndentFlags::from_flags(false, true),
    ] {
        // 寻找令贪心末行恰好为 1 词孤儿的容器宽。
        let orphan_width = (180..=280)
            .step_by(4)
            .map(|w| w as f32)
            .find(|&w| {
                let g = shaper.shape(
                    &long_para,
                    w,
                    TextStyle {
                        text_wrap_style: TextWrapStyleVal::Auto,
                        text_indent: LengthPercentage::Px(FixedPx::from_px_i32(24)),
                        text_indent_flags: flags,
                        ..TextStyle::DEFAULT
                    },
                );
                let last_words = g
                    .layout()
                    .lines()
                    .last()
                    .map(|l| g.display_text()[l.text_range()].split_whitespace().count())
                    .unwrap_or(0);
                g.layout().len() > 10 && last_words == 1
            })
            .expect("must find orphan-producing width for >512-unit paragraph");

        let p = shaper.shape(
            &long_para,
            orphan_width,
            TextStyle {
                text_wrap_style: TextWrapStyleVal::Pretty,
                text_indent: LengthPercentage::Px(FixedPx::from_px_i32(24)),
                text_indent_flags: flags,
                ..TextStyle::DEFAULT
            },
        );
        let p_last_words = p
            .layout()
            .lines()
            .last()
            .map(|l| p.display_text()[l.text_range()].split_whitespace().count())
            .unwrap_or(0);
        assert!(
            p_last_words >= 2,
            "pretty tail-window DP under {flags:?} (w={orphan_width}) must pull >= 2 words onto last line, got {p_last_words}"
        );
    }
}

#[test]
fn preserve_spaces_converts_tabs_to_plain_spaces_without_tab_stops() {
    let mut shaper = tuffy_shaper();
    let style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::PreserveSpaces,
        tab_size: TabSizeVal::Px(FixedPx::from_px_i32(64)),
        ..TextStyle::DEFAULT
    };
    let with_tab = shaper.shape("a\tb", 400.0, style);
    let with_space = shaper.shape("a b", 400.0, style);
    assert_eq!(with_tab.display_text(), "a b");
    assert!(
        !with_tab.display_text().contains('\u{FFFC}'),
        "preserve-spaces must never emit inline tab-stop placeholder"
    );
    assert!(
        (with_tab.layout().width() - with_space.layout().width()).abs() < 0.01,
        "preserve-spaces tab width {} must match single space width {}, not 64px tab stop",
        with_tab.layout().width(),
        with_space.layout().width()
    );
    let mixed = shaper.shape("a\t\r\n  b", 400.0, style);
    assert_eq!(mixed.display_text(), "a    b");
    assert_eq!(mixed.source_chars(), 7);
    assert_eq!(mixed.word_ranges(), vec![(0, 1), (6, 7)]);
}

#[test]
fn synthetic_all_small_caps_and_all_petite_caps_preserve_uncased_scripts_full_size() {
    let mut shaper = tuffy_shaper();
    for caps in [
        FontVariantCapsVal::AllSmallCaps,
        FontVariantCapsVal::AllPetiteCaps,
    ] {
        let prepared = super::transform::prepare_text(
            "中A文あ한عאaǅ1!",
            WhiteSpaceCollapseVal::Collapse,
            TextTransformVal::None,
            super::opentype::SyntheticCapsMode::AllLetters,
            HyphensVal::None,
            None,
        );
        // 仅 Unicode Cased 字符（'A'、'a'、'ǅ'）进入缩小的 small_cap_ranges，
        // CJK/假名/韩文/阿拉伯/希伯来/数字/标点必须保持原字号。
        let small_cap_text: String = prepared
            .small_cap_ranges
            .iter()
            .map(|r| &prepared.display[r.clone()])
            .collect();
        assert_eq!(
            small_cap_text, "AAǄ",
            "only cased characters may shrink under {caps:?}, got ranges {:?} in {:?}",
            prepared.small_cap_ranges, prepared.display
        );

        let shaped = shaper.shape(
            "中A文a",
            400.0,
            TextStyle {
                size: 16.0,
                font_variant_caps: caps,
                ..TextStyle::DEFAULT
            },
        );
        let mut sizes: Vec<(String, f32)> = Vec::new();
        for line in shaped.layout().lines() {
            for item in line.items() {
                if let parley::PositionedLayoutItem::GlyphRun(gr) = item {
                    let run = gr.run();
                    sizes.push((
                        shaped.display_text()[run.text_range()].to_owned(),
                        run.font_size(),
                    ));
                }
            }
        }
        assert!(
            sizes
                .iter()
                .any(|(s, sz)| s.contains('中') && (*sz - 16.0).abs() < 0.01),
            "CJK '中' must remain 16px under {caps:?}: {sizes:?}"
        );
        assert!(
            sizes
                .iter()
                .any(|(s, sz)| s.contains('A') && (*sz - 12.8).abs() < 0.05),
            "cased 'A'/'a' must shrink to 12.8px under {caps:?}: {sizes:?}"
        );
    }
}

#[test]
fn final_sigma_honors_full_unicode_case_ignorable_and_cased_rules() {
    let lower = |s: &str| {
        super::transform::prepare_text(
            s,
            WhiteSpaceCollapseVal::Preserve,
            TextTransformVal::Lowercase,
            super::opentype::SyntheticCapsMode::None,
            HyphensVal::None,
            None,
        )
        .display
    };
    // Cf 格式符（U+2060 WORD JOINER、U+200B ZWSP、U+FEFF BOM、双向控制符）均为 Case_Ignorable。
    assert_eq!(lower("Α\u{2060}Σ"), "α\u{2060}ς");
    assert_eq!(lower("Α\u{200B}Σ"), "α\u{200B}ς");
    assert_eq!(lower("Α\u{FEFF}Σ"), "α\u{FEFF}ς");
    assert_eq!(lower("Α\u{202E}Σ"), "α\u{202E}ς");
    assert_eq!(lower("ΑΣ\u{2060}Β"), "ασ\u{2060}β");
    // Titlecase Lt（U+01C5）属 Cased 且非 Case_Ignorable；
    // 兼具 Cased 与 Case_Ignorable 的字符（U+0345、U+02B0）按 Unicode Table 3-17 占有规则
    // 必须被跳过，仅对首个非 Case_Ignorable 字符检验 Cased（与 Rust std `to_lowercase()` 一致）。
    for (input, expected) in [
        ("ǅΣ", "ǆς"),
        ("\u{0345}Σ", "\u{0345}σ"),
        ("Α\u{0345}Σ", "α\u{0345}ς"),
        ("ΑΣ\u{0345}", "ας\u{0345}"),
        ("ΑΣ\u{0345}Α", "ασ\u{0345}α"),
        ("ʰΣ", "ʰσ"),
        ("ΑΣʰ", "αςʰ"),
        ("ΑʰΣ", "αʰς"),
        ("Σ", "σ"),
        ("Α Σ", "α σ"),
    ] {
        assert_eq!(lower(input), expected, "Final_Sigma mismatch for {input:?}");
        assert_eq!(
            lower(input),
            input.to_lowercase(),
            "Final_Sigma must match Rust std Unicode SpecialCasing for {input:?}"
        );
    }
}

#[test]
fn capitalize_apostrophe_context_skips_combining_marks_and_word_format_without_skipping_quotes() {
    let cap = |s: &str| {
        super::transform::prepare_text(
            s,
            WhiteSpaceCollapseVal::Preserve,
            TextTransformVal::Capitalize,
            super::opentype::SyntheticCapsMode::None,
            HyphensVal::None,
            None,
        )
        .display
    };
    // 组合附加符（U+0301）和格式符（U+2060 / U+00AD）不打断词内撇号上下文。
    assert_eq!(cap("e\u{0301}'s"), "E\u{0301}'s");
    assert_eq!(cap("e\u{0301}\u{2019}s"), "E\u{0301}\u{2019}s");
    assert_eq!(cap("e\u{0301}\u{2060}'\u{00AD}s"), "E\u{0301}\u{2060}'s");
    assert_eq!(cap("don'\u{00AD}t"), "Don't");
    // 连续引号和 ZWSP（WordBreak::Other）仍是词边界。
    assert_eq!(cap("foo''bar"), "Foo''Bar");
    assert_eq!(cap("foo\u{2019}\u{2019}bar"), "Foo\u{2019}\u{2019}Bar");
    assert_eq!(cap("e\u{200B}'s"), "E\u{200B}'S");
    // 词首 Titlecase Lt 字符不被误转成全大写。
    assert_eq!(cap("ǅa"), "ǅa");
}

#[test]
fn identity_caret_stops_and_word_ranges_match_per_offset_and_scale_linearly() {
    let mut shaper = tuffy_shaper();
    let plain = "a中b🎉c hello 世界";
    let whole = shaper.shape(plain, 400.0, TextStyle::DEFAULT);
    let stops = whole.caret_stops(Point::ZERO);
    assert_eq!(stops.len(), whole.source_chars() + 1);
    for (offset, rect) in &stops {
        assert_eq!(*rect, whole.caret(Point::ZERO, *offset));
    }
    let truncated = shaper.shape(
        plain,
        60.0,
        TextStyle {
            line_clamp: Some(1),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(truncated.is_truncated());
    let t_stops = truncated.caret_stops(Point::ZERO);
    assert_eq!(t_stops.len(), truncated.source_chars() + 1);
    for (offset, rect) in &t_stops {
        assert_eq!(*rect, truncated.caret(Point::ZERO, *offset));
    }

    // 2,000 字符普通文本走 Identity 路径，验证 caret_stops 与 word_ranges 精确且线性完成。
    let big = "ab中 ".repeat(500);
    let big_shaped = shaper.shape(&big, 320.0, TextStyle::DEFAULT);
    assert_eq!(big_shaped.caret_stops(Point::ZERO).len(), 2_001);
    let words = big_shaped.word_ranges();
    assert_eq!(words.first().copied(), Some((0, 2)));
    assert_eq!(words.last().copied(), Some((1_998, 1_999)));
}

#[test]
fn linear_hyphen_break_search_shift_helpers_and_negative_letter_spacing() {
    // 1. 验证 shift_ranges 与 shift_offsets 在边界与区间内多次插入下的精确切分。
    let shifted_r =
        super::hyphen::shift_ranges(&[0..6, 6..10, 12..15], &[(0, 1), (3, 1), (6, 1), (8, 1)]);
    assert_eq!(shifted_r, vec![1..4, 5..8, 9..11, 12..14, 16..19]);
    let shifted_o = super::hyphen::shift_offsets(&[0, 3, 6, 12], &[(0, 1), (3, 1), (6, 1), (8, 1)]);
    assert_eq!(shifted_o, vec![1, 5, 9, 16]);

    // 2. 验证尾随大量软连字符+空白时 O(N) 过滤精确剔除全部尾部无效断点。
    let trailing_ws = format!("a{}", " \u{00AD}".repeat(2_000));
    let prep_drop = super::transform::prepare_text(
        &trailing_ws,
        WhiteSpaceCollapseVal::Preserve,
        TextTransformVal::None,
        super::opentype::SyntheticCapsMode::None,
        HyphensVal::Manual,
        None,
    );
    assert!(prep_drop.hyphen_points.is_empty());

    let bounded_ws = format!("a{}b", "\u{00AD} ".repeat(500));
    let prep_keep = super::transform::prepare_text(
        &bounded_ws,
        WhiteSpaceCollapseVal::Preserve,
        TextTransformVal::None,
        super::opentype::SyntheticCapsMode::None,
        HyphensVal::Manual,
        None,
    );
    assert_eq!(prep_keep.hyphen_points.len(), 500);

    // 3. 长连续软连字符词（含正常与负 letter-spacing）在窄宽下快速收敛且零残余连字符。
    let mut shaper = tuffy_shaper();
    let long_shy = format!("{}ab", "ab\u{00AD}".repeat(300));
    let normal = shaper.shape(
        &long_shy,
        60.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    assert!(normal.layout().len() > 20);
    assert_no_stray_hyphens(&normal, "long_shy_normal");

    let neg_ls = shaper.shape(
        &format!("{}Wi", "Wi\u{00AD}".repeat(80)),
        60.0,
        TextStyle {
            size: 16.0,
            hyphens: HyphensVal::Manual,
            letter_spacing: StyleLetterSpacing::from_fixed(-24),
            ..TextStyle::DEFAULT
        },
    );
    let has_negative_cluster = neg_ls.layout().lines().any(|line| {
        line.runs()
            .any(|run| run.clusters().any(|c| c.advance() < 0.0))
    });
    assert!(
        has_negative_cluster,
        "negative letter-spacing test must produce negative cluster advances to exercise suffix_min"
    );
    assert!(neg_ls.layout().len() > 5);
    assert_no_stray_hyphens(&neg_ls, "long_shy_negative_letter_spacing");

    // 4. 多制表位 + 合成小型大写单调游标验证：每行 `a\tb` 的列对齐结果一致。
    let many_tabs = "a\tb\n".repeat(40);
    let tab_shaped = shaper.shape(
        &many_tabs,
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            font_variant_caps: FontVariantCapsVal::SmallCaps,
            tab_size: TabSizeVal::Px(FixedPx::from_px_i32(48)),
            ..TextStyle::DEFAULT
        },
    );
    let mut tab_line_widths: Vec<f32> = tab_shaped
        .layout()
        .lines()
        .filter(|l| l.metrics().advance > 0.0)
        .map(|l| l.metrics().advance)
        .collect();
    assert_eq!(tab_line_widths.len(), 40);
    let first_w = tab_line_widths.remove(0);
    assert!(first_w >= 48.0);
    assert!(
        tab_line_widths.iter().all(|&w| (w - first_w).abs() < 0.05),
        "all 40 small-caps tab-aligned lines must share identical advance: first={first_w}, rest={tab_line_widths:?}"
    );
}

#[test]
fn visual_char_spans_linear_scan_matches_parley_visual_offset() {
    let mut shaper = tuffy_shaper();
    let origin = Point::new(13.5, 7.25);
    let cases: [(&str, f32, TextStyle); 8] = [
        ("Hello world\nSecond line", 240.0, TextStyle::DEFAULT),
        (
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}",
            240.0,
            TextStyle {
                direction: zenui_style::Direction::Rtl,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} def",
            240.0,
            TextStyle::DEFAULT,
        ),
        (
            "Centered line\nRight",
            240.0,
            TextStyle {
                align: zenui_style::cascade::TextAlignVal::Center,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "col1\tcol2\tcol3",
            240.0,
            TextStyle {
                white_space_collapse: WhiteSpaceCollapseVal::Preserve,
                tab_size: TabSizeVal::Px(FixedPx::from_px_i32(48)),
                ..TextStyle::DEFAULT
            },
        ),
        (
            "indented paragraph text",
            240.0,
            TextStyle {
                text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-12)),
                ..TextStyle::DEFAULT
            },
        ),
        (
            "ab\r\ncd\r\nef",
            240.0,
            TextStyle {
                white_space_collapse: WhiteSpaceCollapseVal::Preserve,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "super\u{00AD}cali\u{00AD}fragi\u{00AD}listic overflow suffix",
            84.0,
            TextStyle {
                hyphens: HyphensVal::Manual,
                line_clamp: Some(2),
                text_overflow: TextOverflowVal::Ellipsis,
                ..TextStyle::DEFAULT
            },
        ),
    ];

    for (sample, max_width, style) in cases {
        let shaped = shaper.shape(sample, max_width, style);
        let fast = shaped.visual_char_spans(origin);
        let reference_xs = shaped.visual_char_spans_reference(origin);
        assert_eq!(
            fast.len(),
            reference_xs.len(),
            "span count mismatch for {sample:?}"
        );
        for (idx, (span, (ref_x0, ref_x1))) in fast.iter().zip(reference_xs.iter()).enumerate() {
            assert!(
                (span.x0 - ref_x0).abs() < 1e-4 && (span.x1 - ref_x1).abs() < 1e-4,
                "O(N) visual_char_spans diverged from Parley visual_offset on {sample:?}[{idx}]: got ({}, {}) vs ({ref_x0}, {ref_x1})",
                span.x0,
                span.x1
            );
        }
    }
}
