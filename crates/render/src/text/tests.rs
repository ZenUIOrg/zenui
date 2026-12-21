use super::*;
use zenui_style::cascade::{FixedFactor, FixedPx, TextOverflowStringId};

const LONG_LATIN: &str = "the quick brown fox jumps over the lazy dog";

fn truncate_style() -> TextStyle {
    TextStyle {
        text_wrap: TextWrapMode::NoWrap,
        text_overflow: TextOverflowVal::Ellipsis,
        ..TextStyle::DEFAULT
    }
}

fn clamp_style(lines: u16) -> TextStyle {
    TextStyle {
        line_clamp: Some(lines),
        text_overflow: TextOverflowVal::Ellipsis,
        ..TextStyle::DEFAULT
    }
}

#[test]
fn measured_widths_land_on_the_pixel_grid() {
    let mut shaper = TextShaper::new();
    let prepared = shaper.prepare("Load sample", TextStyle::DEFAULT);
    let layout = shaper.build_prepared(&prepared, TextStyle::DEFAULT);
    let max_content = layout.calculate_content_widths().max;
    assert!(
        max_content.fract() != 0.0,
        "the fixture has a fractional width"
    );

    let (size, _) = shaper.measure(
        "Load sample",
        TaffySize {
            width: None,
            height: None,
        },
        TaffySize {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        },
        TextStyle::DEFAULT,
    );
    assert_eq!(size.width, max_content.ceil());
    assert!(
        size.width >= max_content,
        "the measured width never rounds below the line"
    );
}

#[test]
fn shaped_layouts_are_reused_only_for_identical_layout_inputs() {
    let mut shaper = TextShaper::new();
    let first = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
    assert_eq!(shaper.shaped.len(), 1);
    let cached = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
    assert_eq!(shaper.shaped.len(), 1, "an identical shape is a cache hit");
    assert_eq!(
        (first.layout().width(), first.layout().height()),
        (cached.layout().width(), cached.layout().height())
    );

    shaper.shape("hello", 90.0, TextStyle::DEFAULT);
    assert_eq!(shaper.shaped.len(), 2, "a different width is a new entry");
    shaper.shape(
        "hello",
        100.0,
        TextStyle {
            size: 18.0,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(shaper.shaped.len(), 3, "a different style is a new entry");

    for (index, style) in [
        TextStyle {
            decoration: TextDecoration::Underline,
            ..TextStyle::DEFAULT
        },
        TextStyle {
            letter_spacing: StyleLetterSpacing::from_fixed(2),
            ..TextStyle::DEFAULT
        },
        TextStyle {
            word_break: WordBreak::BreakAll,
            ..TextStyle::DEFAULT
        },
        TextStyle {
            text_wrap: TextWrapMode::NoWrap,
            ..TextStyle::DEFAULT
        },
        TextStyle {
            line_clamp: Some(2),
            ..TextStyle::DEFAULT
        },
        TextStyle {
            font_family: FontFamilyId::try_intern("monospace").expect("mono"),
            ..TextStyle::DEFAULT
        },
        TextStyle {
            text_wrap_style: TextWrapStyleVal::Balance,
            ..TextStyle::DEFAULT
        },
        TextStyle {
            text_transform: TextTransformVal::Uppercase,
            ..TextStyle::DEFAULT
        },
    ]
    .into_iter()
    .enumerate()
    {
        shaper.shape("hello", 100.0, style);
        assert_eq!(
            shaper.shaped.len(),
            4 + index,
            "a distinct layout input is a new entry"
        );
    }
}

#[test]
fn repeated_measurements_reuse_the_cached_result() {
    let mut shaper = TextShaper::new();
    let dimensions = TaffySize {
        width: Some(180.0),
        height: None,
    };
    let available = TaffySize {
        width: AvailableSpace::Definite(180.0),
        height: AvailableSpace::MaxContent,
    };
    let first = shaper.measure("hello world", dimensions, available, TextStyle::DEFAULT);
    assert_eq!(shaper.measured.len(), 1);
    let second = shaper.measure("hello world", dimensions, available, TextStyle::DEFAULT);
    assert_eq!(
        shaper.measured.len(),
        1,
        "an identical measure is a cache hit"
    );
    assert_eq!(first, second);

    let wider = TaffySize {
        width: AvailableSpace::Definite(240.0),
        height: AvailableSpace::MaxContent,
    };
    shaper.measure("hello world", dimensions, wider, TextStyle::DEFAULT);
    assert_eq!(shaper.measured.len(), 2, "a different width is a new entry");
}

#[test]
fn a_non_collapsed_selection_produces_ordered_rects() {
    let mut shaper = TextShaper::new();
    let shaped = shaper.shape("hello world", 200.0, TextStyle::DEFAULT);
    let origin = Point::new(10.0, 20.0);
    let rects = shaped.selection(origin, CharRange::new(1, 4));
    assert!(!rects.is_empty(), "a selection has geometry");
    assert!(
        rects
            .iter()
            .all(|rect| rect.width > 0.0 && rect.height > 0.0)
    );
    let caret = shaped.caret(origin, 1);
    assert!(rects[0].x >= caret.x, "selection starts at its first char");

    let reversed = shaped.selection(origin, CharRange::new(4, 1));
    assert_eq!(rects, reversed, "the range is normalized");
    assert!(
        shaped.selection(origin, CharRange::new(2, 2)).is_empty(),
        "a collapsed selection has no highlight"
    );
}

#[test]
fn single_line_truncation_fits_the_measured_ellipsis_and_folds_hidden_carets() {
    let mut shaper = TextShaper::new();
    let style = truncate_style();
    let origin = Point::new(5.0, 15.0);
    let shaped = shaper.shape(LONG_LATIN, 70.0, style);
    assert!(shaped.is_truncated(), "the fixture overflows the width");
    assert_eq!(shaped.source_chars(), LONG_LATIN.chars().count());
    assert!(
        shaped.visible_chars() < shaped.source_chars(),
        "some characters are hidden"
    );
    assert_eq!(shaped.layout().len(), 1, "truncate keeps a single line");
    assert!(
        shaped.layout().width() <= 70.0 + WIDTH_EPSILON,
        "the visible prefix plus ellipsis fits the measured width"
    );
    assert!(shaped.display_text().ends_with('\u{2026}'));

    let boundary = shaped.visible_chars();
    let visible_caret = shaped.caret(origin, boundary);
    let hidden_caret = shaped.caret(origin, shaped.source_chars());
    assert_eq!(visible_caret, hidden_caret);
    assert!(
        shaped
            .selection(origin, CharRange::new(boundary + 1, shaped.source_chars()))
            .is_empty(),
        "a fully hidden selection has no geometry"
    );
    let visible_selection = shaped.selection(origin, CharRange::new(1, boundary));
    assert!(!visible_selection.is_empty());
    assert!(visible_selection.iter().all(|rect| rect.right() <= 75.0));

    let stops = shaped.caret_stops(origin);
    assert_eq!(stops.len(), shaped.source_chars() + 1);
    assert_eq!(stops[boundary].1, stops[shaped.source_chars()].1);
}

#[test]
fn line_clamp_keeps_the_requested_line_count_for_one_two_and_many() {
    let mut shaper = TextShaper::new();
    let mut heights = Vec::new();
    for lines in [1_u16, 2, 3] {
        let shaped = shaper.shape(LONG_LATIN, 90.0, clamp_style(lines));
        assert!(shaped.is_truncated());
        assert!(shaped.layout().len() <= usize::from(lines));
        assert!(shaped.layout().width() <= 90.0 + WIDTH_EPSILON);
        assert!(shaped.display_text().ends_with('\u{2026}'));
        heights.push(shaped.layout().height());
    }
    assert!(
        heights[0] < heights[1] && heights[1] < heights[2],
        "more clamped lines are taller: {heights:?}"
    );
}

#[test]
fn clamping_without_ellipsis_drops_lines_instead_of_appending_one() {
    let mut shaper = TextShaper::new();
    let style = TextStyle {
        line_clamp: Some(2),
        text_overflow: TextOverflowVal::Clip,
        ..TextStyle::DEFAULT
    };
    let shaped = shaper.shape(LONG_LATIN, 90.0, style);
    assert!(shaped.is_truncated());
    assert!(!shaped.display_text().contains('\u{2026}'));
    assert!(shaped.layout().len() <= 2);
    assert!(shaped.visible_chars() < shaped.source_chars());
}

#[test]
fn text_that_fits_is_not_marked_truncated() {
    let mut shaper = TextShaper::new();
    let shaped = shaper.shape("hello", 200.0, clamp_style(2));
    assert!(!shaped.is_truncated());
    assert_eq!(shaped.visible_chars(), shaped.source_chars());
    assert_eq!(
        shaped.caret_stops(Point::ZERO).len(),
        shaped.source_chars() + 1
    );
}

#[test]
fn letter_spacing_widens_the_same_text() {
    let mut shaper = TextShaper::new();
    let base = shaper.shape("hello world", 1000.0, TextStyle::DEFAULT);
    let wide = shaper.shape(
        "hello world",
        1000.0,
        TextStyle {
            letter_spacing: StyleLetterSpacing::from_fixed(8),
            ..TextStyle::DEFAULT
        },
    );
    assert!(wide.layout().width() > base.layout().width());
    let tight = shaper.shape(
        "hello world",
        1000.0,
        TextStyle {
            letter_spacing: StyleLetterSpacing::from_fixed(-8),
            ..TextStyle::DEFAULT
        },
    );
    assert!(tight.layout().width() < base.layout().width());
}

#[test]
fn latin_words_wrap_only_when_break_rules_allow_it() {
    let mut shaper = TextShaper::new();
    let word = "abcdefghijklmnopqrstuvwxyz";
    let normal = shaper.shape(word, 40.0, TextStyle::DEFAULT);
    assert_eq!(normal.layout().len(), 1);
    let broken = shaper.shape(
        word,
        40.0,
        TextStyle {
            word_break: WordBreak::BreakAll,
            ..TextStyle::DEFAULT
        },
    );
    assert!(broken.layout().len() > 1);
    let emergency = shaper.shape(
        word,
        40.0,
        TextStyle {
            overflow_wrap: OverflowWrap::BreakWord,
            ..TextStyle::DEFAULT
        },
    );
    assert!(emergency.layout().len() > 1);
}

#[test]
fn cjk_words_keep_together_only_under_keep_all() {
    let mut shaper = TextShaper::new();
    let text = "你好世界你好世界";
    let normal = shaper.shape(text, 30.0, TextStyle::DEFAULT);
    assert!(normal.layout().len() > 1);
    let kept = shaper.shape(
        text,
        30.0,
        TextStyle {
            word_break: WordBreak::KeepAll,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(kept.layout().len(), 1);
}

#[test]
fn wrapping_can_be_disabled_without_ellipsis() {
    let mut shaper = TextShaper::new();
    let shaped = shaper.shape(
        LONG_LATIN,
        60.0,
        TextStyle {
            text_wrap: TextWrapMode::NoWrap,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(shaped.layout().len(), 1);
    assert!(!shaped.is_truncated());
}

#[test]
fn rtl_truncation_keeps_carets_inside_the_measured_line() {
    let mut shaper = TextShaper::new();
    let text = "שלום עולם שלום עולם";
    let shaped = shaper.shape(text, 60.0, truncate_style());
    assert!(shaped.is_truncated());
    assert_eq!(shaped.layout().len(), 1);
    assert!(shaped.layout().width() <= 60.0 + WIDTH_EPSILON);
    let origin = Point::new(0.0, 0.0);
    for (_, caret) in shaped.caret_stops(origin) {
        assert!(caret.x >= -WIDTH_EPSILON && caret.right() <= 60.0 + 1.0);
        assert!(caret.y.is_finite() && caret.height > 0.0);
    }
    let boundary = shaped.visible_chars();
    assert_eq!(
        shaped.caret(origin, boundary),
        shaped.caret(origin, shaped.source_chars())
    );
}

#[test]
fn line_geometry_reports_one_extent_per_visible_line() {
    let mut shaper = TextShaper::new();
    let shaped = shaper.shape(LONG_LATIN, 90.0, clamp_style(2));
    let origin = Point::new(3.0, 7.0);
    let lines = line_geometry(shaped.layout(), origin);
    assert_eq!(lines.len(), shaped.layout().len());
    let mut previous = f32::MIN;
    for line in &lines {
        assert!(line.left < line.right);
        assert!(line.baseline > previous);
        previous = line.baseline;
    }
}

#[test]
fn hard_breaks_count_towards_the_clamp() {
    let mut shaper = TextShaper::new();
    let text = "alpha\nbravo\ncharlie\ndelta";
    let shaped = shaper.shape(text, 200.0, clamp_style(2));
    assert!(shaped.is_truncated());
    assert!(shaped.layout().len() <= 2);
    assert!(shaped.display_text().ends_with('\u{2026}'));
    assert!(shaped.visible_chars() < shaped.source_chars());
    let stops = shaped.caret_stops(Point::ZERO);
    assert_eq!(stops.len(), shaped.source_chars() + 1);
    assert_eq!(
        stops[shaped.visible_chars()].1,
        stops[shaped.source_chars()].1
    );
}

#[test]
fn empty_and_fitting_text_are_never_truncated() {
    let mut shaper = TextShaper::new();
    let empty = shaper.shape("", 0.0, truncate_style());
    assert!(!empty.is_truncated());
    assert_eq!(empty.visible_chars(), 0);
    assert_eq!(empty.caret_stops(Point::ZERO).len(), 1);

    let short = shaper.shape("short", 200.0, truncate_style());
    assert!(!short.is_truncated());
    assert_eq!(short.visible_chars(), short.source_chars());
}

#[test]
fn a_zero_width_clamp_hides_everything_without_panicking() {
    let mut shaper = TextShaper::new();
    let shaped = shaper.shape(LONG_LATIN, 0.0, truncate_style());
    assert_eq!(shaped.visible_chars(), 0);
    assert!(shaped.layout().width() <= WIDTH_EPSILON);
    let origin = Point::new(0.0, 0.0);
    assert_eq!(
        shaped.caret(origin, 0),
        shaped.caret(origin, shaped.source_chars())
    );
}

// ============================================================================
// S08 文本引擎核心单元测试
// ============================================================================

#[test]
fn s08_balance_reduces_line_width_variance_and_preserves_line_count() {
    let mut shaper = TextShaper::new();
    let heading = "Building native desktop interfaces with Rust and GPU rendering";
    let base_style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Collapse,
        text_wrap_style: TextWrapStyleVal::Auto,
        ..TextStyle::DEFAULT
    };
    // 取单行自然宽度的 72%（与具体字体无关）：贪心将把 ~70% 塞进首行、~30% 留给末行，
    // `balance` 则精确拆成 ~50% / ~50%，显著降低行宽方差并保持相同行数。
    let width = (shaper.content_widths(heading, base_style).max * 0.72).ceil();
    let greedy = shaper.shape(heading, width, base_style);
    let balanced = shaper.shape(
        heading,
        width,
        TextStyle {
            text_wrap_style: TextWrapStyleVal::Balance,
            ..base_style
        },
    );
    assert_eq!(
        balanced.layout().len(),
        greedy.layout().len(),
        "balance must preserve greedy line count"
    );
    assert!(balanced.layout().len() >= 2);
    let variance = |layout: &Layout<()>| -> f64 {
        let ws: Vec<f64> = layout
            .lines()
            .map(|l| f64::from(l.metrics().advance - l.metrics().hanging_advance))
            .collect();
        let mean = ws.iter().sum::<f64>() / ws.len() as f64;
        ws.iter().map(|w| (w - mean) * (w - mean)).sum::<f64>() / ws.len() as f64
    };
    let v_greedy = variance(greedy.layout());
    let v_balanced = variance(balanced.layout());
    assert!(
        v_balanced * 2.0 < v_greedy,
        "balanced variance ({v_balanced:.1}) must be less than half of greedy ({v_greedy:.1}) at width={width}"
    );
    assert_eq!(
        balanced.caret_stops(Point::ZERO).len(),
        heading.chars().count() + 1
    );
}

#[test]
fn s08_pretty_eliminates_orphan_word_without_increasing_line_count() {
    let mut shaper = TextShaper::new();
    let para = "This short paragraph should avoid leaving a single tiny orphan word alone";
    // 选择一个恰好让贪心末行只剩最后一个词 `"alone"` 的宽度。
    let mut chosen_w = None;
    for w in (160..=320).step_by(8) {
        let g = shaper.shape(
            para,
            w as f32,
            TextStyle {
                white_space_collapse: WhiteSpaceCollapseVal::Collapse,
                text_wrap_style: TextWrapStyleVal::Auto,
                ..TextStyle::DEFAULT
            },
        );
        if g.layout().len() >= 2
            && let Some(last) = g.layout().lines().last()
            && para[last.text_range()].trim() == "alone"
        {
            chosen_w = Some((w as f32, g.layout().len()));
            break;
        }
    }
    let (w, greedy_lines) = chosen_w.expect("fixture must produce a single-word orphan in greedy");
    let pretty = shaper.shape(
        para,
        w,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Collapse,
            text_wrap_style: TextWrapStyleVal::Pretty,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        pretty.layout().len() <= greedy_lines,
        "pretty must never increase line count"
    );
    let last_line = pretty.layout().lines().last().unwrap();
    let last_words = pretty.display_text()[last_line.text_range()]
        .split_whitespace()
        .count();
    assert!(
        last_words >= 2,
        "pretty should pull at least one word onto the last line to eliminate the orphan, got {:?}",
        &pretty.display_text()[last_line.text_range()]
    );
}

#[test]
fn s08_balance_measure_does_not_shrink_multiline_box_width() {
    let mut shaper = TextShaper::new();
    let heading = "Building native desktop interfaces with Rust and GPU rendering";
    let style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Collapse,
        text_wrap_style: TextWrapStyleVal::Balance,
        ..TextStyle::DEFAULT
    };
    let (measured, _) = shaper.measure(
        heading,
        TaffySize {
            width: None,
            height: None,
        },
        TaffySize {
            width: AvailableSpace::Definite(240.0),
            height: AvailableSpace::MaxContent,
        },
        style,
    );
    assert!(
        (measured.width - 240.0).abs() <= 1.0,
        "CSS Text 4: balance must keep intrinsic definite box width (240), got {}",
        measured.width
    );
}

#[test]
fn s08_text_transform_1_to_n_preserves_source_map_and_kana_full_width() {
    let mut shaper = TextShaper::new();
    let src = "straße";
    let shaped = shaper.shape(
        src,
        400.0,
        TextStyle {
            text_transform: TextTransformVal::Uppercase,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(shaped.display_text(), "STRASSE");
    assert_eq!(shaped.source_chars(), 6);
    let stops = shaped.caret_stops(Point::ZERO);
    assert_eq!(stops.len(), 7);
    assert!(stops[5].1.x > stops[4].1.x);

    let fw = shaper.shape(
        "Ab 1!",
        400.0,
        TextStyle {
            text_transform: TextTransformVal::FullWidth,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(fw.display_text(), "Ａｂ\u{3000}１！");

    let kana = shaper.shape(
        "ぁぃぅァィゥッ",
        400.0,
        TextStyle {
            text_transform: TextTransformVal::FullSizeKana,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(kana.display_text(), "あいうアイウツ");
}

#[test]
fn s08_tab_size_column_aligns_tabs_and_custom_text_overflow_string() {
    let mut shaper = TextShaper::new();
    let style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        text_wrap: TextWrapMode::NoWrap,
        tab_size: TabSizeVal::Px(FixedPx::from_px_i32(64)),
        ..TextStyle::DEFAULT
    };
    let s1 = shaper.shape("a\tb", 400.0, style);
    let s2 = shaper.shape("abc\tb", 400.0, style);
    let x1 = s1.caret(Point::ZERO, 2).x;
    let x2 = s2.caret(Point::ZERO, 4).x;
    assert!(
        (x1 - 64.0).abs() < 1.0 && (x2 - 64.0).abs() < 1.0,
        "tab-size: 64px must column-align both 'b' positions to ~64px, got x1={x1}, x2={x2}"
    );

    let suffix_id = TextOverflowStringId::try_intern(" [+]").expect("intern suffix");
    let custom_trunc = shaper.shape(
        LONG_LATIN,
        90.0,
        TextStyle {
            text_wrap: TextWrapMode::NoWrap,
            text_overflow: TextOverflowVal::Custom(suffix_id),
            ..TextStyle::DEFAULT
        },
    );
    assert!(custom_trunc.is_truncated());
    assert!(custom_trunc.display_text().ends_with(" [+]"));
    assert!(custom_trunc.layout().width() <= 90.0 + WIDTH_EPSILON);
}

#[test]
fn s08_hyphens_none_manual_and_auto_render_trailing_hyphen_only_on_break() {
    let mut shaper = TextShaper::new();
    let soft = "inter\u{00AD}national\u{00AD}ization";

    // 未断行时软连字符不可见。
    let wide_manual = shaper.shape(
        soft,
        400.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(wide_manual.display_text(), "internationalization");
    assert_eq!(wide_manual.layout().len(), 1);

    // 窄宽度下 `manual` 在软连字符处断行并渲染行尾 `'-'`。
    let narrow_manual = shaper.shape(
        soft,
        70.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    assert!(narrow_manual.layout().len() >= 2);
    assert!(
        narrow_manual.display_text().contains('-'),
        "manual soft-hyphen break must insert visible '-', got {:?}",
        narrow_manual.display_text()
    );

    // `hyphens: none` 禁止在软连字符处断词。
    let narrow_none = shaper.shape(
        soft,
        70.0,
        TextStyle {
            hyphens: HyphensVal::None,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(narrow_none.layout().len(), 1);
    assert!(!narrow_none.display_text().contains('-'));

    // `hyphens: auto` 对无软连字符的长英文词自动断词并渲染 `'-'`。
    let narrow_auto = shaper.shape(
        "internationalization",
        70.0,
        TextStyle {
            hyphens: HyphensVal::Auto,
            ..TextStyle::DEFAULT
        },
    );
    assert!(narrow_auto.layout().len() >= 2);
    assert!(
        narrow_auto.display_text().contains('-'),
        "auto hyphenation must break 'internationalization' with '-', got {:?}",
        narrow_auto.display_text()
    );
    assert_eq!(
        narrow_auto.caret_stops(Point::ZERO).len(),
        "internationalization".chars().count() + 1
    );
}

#[test]
fn s08_white_space_collapse_modes_and_word_spacing_and_text_indent() {
    let mut shaper = TextShaper::new();
    let raw = "  alpha   beta\n  gamma  ";
    let collapsed = shaper.shape(
        raw,
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Collapse,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(collapsed.display_text(), "alpha beta gamma");
    assert_eq!(collapsed.layout().len(), 1);

    let pre_line = shaper.shape(
        raw,
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::PreserveBreaks,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(pre_line.layout().len(), 2);

    let base = shaper.shape("one two three", 400.0, TextStyle::DEFAULT);
    let spaced = shaper.shape(
        "one two three",
        400.0,
        TextStyle {
            word_spacing: SpacingVal::Px(FixedPx::from_px_i32(12)),
            ..TextStyle::DEFAULT
        },
    );
    assert!(spaced.layout().width() > base.layout().width() + 20.0);

    let indented = shaper.shape(
        "first line text that wraps cleanly onto a second line",
        140.0,
        TextStyle {
            text_indent: LengthPercentage::Px(FixedPx::from_px_i32(24)),
            ..TextStyle::DEFAULT
        },
    );
    let lines = line_geometry(indented.layout(), Point::ZERO);
    assert!(lines.len() >= 2);
    assert!(
        lines[0].left >= lines[1].left + 20.0,
        "first line must be indented by ~24px relative to line 2: {lines:?}"
    );
    let _ = FixedFactor::ONE;
}

#[test]
fn s08_hyphens_with_tabs_small_caps_line_clamp_and_empty_collapsed_text() {
    let mut shaper = TextShaper::new();
    // 组合：软连字符断行（在行尾插入 `'-'` 偏移后续字节）+ 保留制表位 `\t` + 合成小型大写 + `line-clamp: 2`。
    let combined = "inter\u{00AD}national\talpha\tbeta gamma delta epsilon zeta eta theta";
    let shaped = shaper.shape(
        combined,
        88.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            hyphens: HyphensVal::Manual,
            font_variant_caps: FontVariantCapsVal::SmallCaps,
            line_clamp: Some(2),
            text_overflow: TextOverflowVal::Ellipsis,
            ..TextStyle::DEFAULT
        },
    );
    assert!(shaped.layout().len() <= 2);
    assert_eq!(
        shaped.caret_stops(Point::ZERO).len(),
        combined.chars().count() + 1
    );

    // 边界：全空白折叠为空串、全软连字符剥离为空串，均不得 panic 且保持正确 caret 停靠数。
    let all_ws = shaper.shape(
        "   \t\n  ",
        100.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Collapse,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(all_ws.display_text(), "");
    assert_eq!(all_ws.caret_stops(Point::ZERO).len(), 8);

    let all_shy = shaper.shape(
        "\u{00AD}\u{00AD}",
        100.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(all_shy.display_text(), "");
    assert_eq!(all_shy.caret_stops(Point::ZERO).len(), 3);
}
