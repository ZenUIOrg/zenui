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
    let total_entries = |s: &TextShaper| s.shaped.len() + s.interval_shaped.len();

    let first = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
    assert_eq!(total_entries(&shaper), 1);
    let cached = shaper.shape("hello", 100.0, TextStyle::DEFAULT);
    assert_eq!(
        total_entries(&shaper),
        1,
        "an identical shape is a cache hit"
    );
    assert_eq!(
        (first.layout().width(), first.layout().height()),
        (cached.layout().width(), cached.layout().height())
    );

    // 左锚定单行在安全宽区间 `[needed + eps, +inf]` 内改变容器宽度零新增条目，防止缩放期缓存风暴。
    let same_interval = shaper.shape("hello", 90.0, TextStyle::DEFAULT);
    assert_eq!(
        total_entries(&shaper),
        1,
        "same single-line interval reuses the single interval entry"
    );
    assert_eq!(
        (
            same_interval.layout().width(),
            same_interval.layout().height()
        ),
        (first.layout().width(), first.layout().height())
    );

    // 居中对齐等依赖容器宽度的样式必须按精确宽度隔离缓存。
    let centered = TextStyle {
        align: TextAlignVal::Center,
        ..TextStyle::DEFAULT
    };
    shaper.shape("hello", 100.0, centered);
    assert_eq!(total_entries(&shaper), 2);
    shaper.shape("hello", 90.0, centered);
    assert_eq!(
        total_entries(&shaper),
        3,
        "a different width on centered text is a new entry"
    );
    shaper.shape(
        "hello",
        100.0,
        TextStyle {
            size: 18.0,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(
        total_entries(&shaper),
        4,
        "a different style is a new entry"
    );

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
            total_entries(&shaper),
            5 + index,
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
    assert_eq!(shaper.single_line_measured.len(), 1);
    assert_eq!(
        shaper.measured.len(),
        0,
        "unwrapped single-line definite measure does not pollute per-pixel measured table"
    );
    let second = shaper.measure("hello world", dimensions, available, TextStyle::DEFAULT);
    assert_eq!(shaper.single_line_measured.len(), 1);
    assert_eq!(first, second);

    // 居中按钮在任意足够宽的拖拽宽度下同样命中单行测量快路径。
    let centered = TextStyle {
        align: TextAlignVal::Center,
        ..TextStyle::DEFAULT
    };
    let c1 = shaper.measure(
        "Submit",
        TaffySize::NONE,
        TaffySize {
            width: AvailableSpace::Definite(160.0),
            height: AvailableSpace::MaxContent,
        },
        centered,
    );
    let c2 = shaper.measure(
        "Submit",
        TaffySize::NONE,
        TaffySize {
            width: AvailableSpace::Definite(240.0),
            height: AvailableSpace::MaxContent,
        },
        centered,
    );
    assert_eq!(c1, c2);
    assert_eq!(shaper.measured.len(), 0);

    // 窄宽折行时走精确 `measured` 缓存并按不同宽度隔离。
    let narrow_a = TaffySize {
        width: AvailableSpace::Definite(40.0),
        height: AvailableSpace::MaxContent,
    };
    let narrow_b = TaffySize {
        width: AvailableSpace::Definite(55.0),
        height: AvailableSpace::MaxContent,
    };
    shaper.measure("hello world", TaffySize::NONE, narrow_a, TextStyle::DEFAULT);
    assert_eq!(shaper.measured.len(), 1);
    shaper.measure("hello world", TaffySize::NONE, narrow_b, TextStyle::DEFAULT);
    assert_eq!(
        shaper.measured.len(),
        2,
        "a different wrapped width is a new entry"
    );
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

    // `hyphens: auto` 对无软连字符的长英文词自动断词并渲染 `'-'`（仅启用内置英文表时生效）。
    #[cfg(feature = "hyphenation-en")]
    {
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
    assert_eq!(pre_line.display_text(), "alpha beta\ngamma");
    assert_eq!(pre_line.layout().len(), 2);
    let pre_line_geom = line_geometry(pre_line.layout(), Point::ZERO);
    assert_eq!(pre_line_geom.len(), 2);
    assert!(
        (pre_line_geom[0].left - pre_line_geom[1].left).abs() < 0.5,
        "preserve-breaks must strip leading space on line 1: {pre_line_geom:?}"
    );
    let pre_line_single_lead = shaper.shape(
        " alpha\nbeta ",
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::PreserveBreaks,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(pre_line_single_lead.display_text(), "alpha\nbeta");

    // 覆盖 `preserve-spaces`、`break-spaces` 与中日文段断行消去。
    let preserve_spaces = shaper.shape(
        "a  \nb",
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::PreserveSpaces,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(preserve_spaces.display_text(), "a   b");

    let break_spaces = shaper.shape(
        "a   b",
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::BreakSpaces,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(break_spaces.display_text(), "a   b");

    let cjk_elide = shaper.shape(
        "中文\n排版",
        400.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Collapse,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(cjk_elide.display_text(), "中文排版");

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

    // 验证合成小型大写（使用不含 GSUB `smcp` 的 Tuffy 字体）在连字符插入后偏移同步生效且制表位仍推进。
    let tuffy_assets = TextAssets::new("Tuffy")
        .with_font(crate::assets::FontAsset::new(zenui_test_support::TUFFY));
    let mut tuffy_shaper = TextShaper::with_assets(tuffy_assets).expect("tuffy shaper");
    let non_clamped_style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        hyphens: HyphensVal::Manual,
        font_variant_caps: FontVariantCapsVal::SmallCaps,
        tab_size: TabSizeVal::Px(FixedPx::from_px_i32(64)),
        ..TextStyle::DEFAULT
    };
    let hy_tab_caps = tuffy_shaper.shape("inter\u{00AD}national\tAb", 72.0, non_clamped_style);
    assert!(hy_tab_caps.layout().len() >= 2);
    let run_sizes: Vec<f32> = runs(&hy_tab_caps, Point::ZERO, FontSmoothingVal::Auto)
        .into_iter()
        .map(|r| r.font_size())
        .collect();
    assert!(
        run_sizes
            .iter()
            .any(|&s| (s - TextStyle::DEFAULT.size * 0.8).abs() < 0.2),
        "small-cap ranges must remain aligned after hyphen insertion: {run_sizes:?}"
    );
}

/// 构造仅含指定 GSUB 特性标签列表的最小合法 OpenType 字体字节供单测验证。
fn synthetic_gsub_font(tags: &[[u8; 4]]) -> FontData {
    let feature_list_len = 2usize + tags.len() * 6;
    let script_list_off: u16 = 10;
    let feature_list_off: u16 = 12;
    let lookup_list_off: u16 = (12 + feature_list_len) as u16;
    let mut gsub = Vec::with_capacity(14 + feature_list_len);
    gsub.extend_from_slice(&1u16.to_be_bytes()); // major
    gsub.extend_from_slice(&0u16.to_be_bytes()); // minor
    gsub.extend_from_slice(&script_list_off.to_be_bytes());
    gsub.extend_from_slice(&feature_list_off.to_be_bytes());
    gsub.extend_from_slice(&lookup_list_off.to_be_bytes());
    gsub.extend_from_slice(&0u16.to_be_bytes()); // empty ScriptList
    gsub.extend_from_slice(&(tags.len() as u16).to_be_bytes());
    for tag in tags {
        gsub.extend_from_slice(tag);
        gsub.extend_from_slice(&0u16.to_be_bytes());
    }
    gsub.extend_from_slice(&0u16.to_be_bytes()); // empty LookupList

    let mut sfnt = Vec::with_capacity(28 + gsub.len());
    sfnt.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    sfnt.extend_from_slice(&1u16.to_be_bytes()); // numTables
    sfnt.extend_from_slice(&16u16.to_be_bytes()); // searchRange
    sfnt.extend_from_slice(&0u16.to_be_bytes()); // entrySelector
    sfnt.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
    sfnt.extend_from_slice(b"GSUB");
    sfnt.extend_from_slice(&0u32.to_be_bytes()); // checkSum
    sfnt.extend_from_slice(&28u32.to_be_bytes()); // offset
    sfnt.extend_from_slice(&(gsub.len() as u32).to_be_bytes());
    sfnt.extend_from_slice(&gsub);
    FontData {
        data: parley::fontique::Blob::new(Arc::new(sfnt)),
        index: 0,
    }
}

#[test]
fn s08_hyphen_never_renders_mid_line_under_dp_uax14_break_all_or_letter_spacing() {
    let mut shaper = TextShaper::new();

    // 1. `hyphens: manual | auto` 组合 `text-wrap-style: pretty | balance` 不得残留词中 `'-'`。
    for wrap_style in [TextWrapStyleVal::Pretty, TextWrapStyleVal::Balance] {
        for (input, hyphens) in [
            (
                "alpha beta gamma inter\u{00AD}nationalization",
                HyphensVal::Manual,
            ),
            ("Hello world inter\u{00AD}national", HyphensVal::Manual),
            ("aaaa aaaa\u{00AD}bbbb", HyphensVal::Manual),
            ("alpha beta gamma internationalization", HyphensVal::Auto),
        ] {
            for width in [110.0_f32, 135.0, 150.0, 180.0, 210.0, 240.0] {
                let shaped = shaper.shape(
                    input,
                    width,
                    TextStyle {
                        hyphens,
                        text_wrap_style: wrap_style,
                        ..TextStyle::DEFAULT
                    },
                );
                let disp = shaped.display_text();
                let line_ranges: Vec<Range<usize>> =
                    shaped.layout().lines().map(|l| l.text_range()).collect();
                for (i, r) in line_ranges.iter().enumerate() {
                    let line_str = &disp[r.clone()];
                    let trimmed = line_str.trim_end();
                    // 源文本自身不含 `'-'`，因此任何行内非行尾（或末行任何位置）均不得出现 `'-'`。
                    if i + 1 == line_ranges.len() {
                        assert!(
                            !line_str.contains('-'),
                            "stray hyphen on last line ({wrap_style:?}, w={width}, {input:?}): {line_str:?}"
                        );
                    } else if let Some(hpos) = trimmed.find('-') {
                        assert_eq!(
                            hpos,
                            trimmed.len() - 1,
                            "stray mid-line hyphen ({wrap_style:?}, w={width}, {input:?}): {line_str:?}"
                        );
                    }
                }
            }
        }
    }

    // 2. UAX-14 原生连字符（`"alpha be\u{00AD}ta-gamma"`）与多连字符长词不产生假连字符。
    let probe_w = shaper
        .shape("alpha be-ta-", 500.0, TextStyle::DEFAULT)
        .layout()
        .width();
    let existing_hy = shaper.shape(
        "alpha be\u{00AD}ta-gamma",
        probe_w,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(
        existing_hy.display_text(),
        "alpha beta-gamma",
        "existing hyphen break must prevent spurious '-' inside 'beta-'"
    );

    let world_test = shaper.shape(
        "hello world-test-inter\u{00AD}nationalization",
        150.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            ..TextStyle::DEFAULT
        },
    );
    let wt_disp = world_test.display_text();
    assert!(
        !wt_disp.contains("inter-nationalization")
            || world_test
                .layout()
                .lines()
                .take(world_test.layout().len().saturating_sub(1))
                .any(|l| wt_disp[l.text_range()].ends_with("inter-")),
        "inserted '-' in {wt_disp:?} must terminate a non-final line"
    );

    // 3. `word-break: break-all` 与 `letter-spacing` 下同样不允许残留词中 `'-'`。
    let break_all_w = shaper
        .shape("abcd-ef", 500.0, TextStyle::DEFAULT)
        .layout()
        .width();
    let break_all = shaper.shape(
        "abcd\u{00AD}efghij",
        break_all_w,
        TextStyle {
            hyphens: HyphensVal::Manual,
            word_break: WordBreak::BreakAll,
            ..TextStyle::DEFAULT
        },
    );
    assert!(
        !break_all.display_text().contains('-'),
        "word-break: break-all must not leave stray hyphen: {:?}",
        break_all.display_text()
    );

    let spaced = shaper.shape(
        "hello inter\u{00AD}nationalization",
        160.0,
        TextStyle {
            hyphens: HyphensVal::Manual,
            letter_spacing: StyleLetterSpacing::from_fixed(24),
            ..TextStyle::DEFAULT
        },
    );
    let sp_disp = spaced.display_text();
    let sp_lines: Vec<Range<usize>> = spaced.layout().lines().map(|l| l.text_range()).collect();
    for (i, r) in sp_lines.iter().enumerate() {
        let s = &sp_disp[r.clone()];
        if i + 1 == sp_lines.len() {
            assert!(!s.contains('-'), "stray hyphen with letter-spacing: {s:?}");
        } else if let Some(p) = s.find('-') {
            assert_eq!(p, s.len() - 1, "mid-line hyphen with letter-spacing: {s:?}");
        }
    }
}

#[test]
fn s08_negative_text_indent_balance_pretty_and_tail_window_indent() {
    let mut shaper = TextShaper::new();
    let text = "Building native desktop interfaces with Rust and GPU rendering";
    let base_style = TextStyle {
        text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-120)),
        ..TextStyle::DEFAULT
    };
    let greedy = shaper.shape(
        text,
        220.0,
        TextStyle {
            text_wrap_style: TextWrapStyleVal::Auto,
            ..base_style
        },
    );
    let balanced = shaper.shape(
        text,
        220.0,
        TextStyle {
            text_wrap_style: TextWrapStyleVal::Balance,
            ..base_style
        },
    );
    assert_eq!(balanced.layout().len(), greedy.layout().len());
    assert!(
        balanced.layout().len() >= 2,
        "negative text-indent must still wrap onto multiple lines"
    );

    // 确认 `extract_opportunity_units` 不会受负 `text-indent` 影响把所有词融成 1 单元。
    let prepared = shaper.prepare(text, base_style);
    let mut raw = shaper.build_prepared(&prepared, base_style);
    let indent = IndentSpec {
        amount_px: -120.0,
        flags: TextIndentFlags::NONE,
    };
    raw.set_text_indent(indent.amount_px, indent.to_parley_options());
    let units = super::line_break::extract_opportunity_units(&mut raw, &prepared.display, indent);
    assert!(
        units.len() >= 8,
        "extract_opportunity_units must preserve individual word units under negative text-indent, got {}",
        units.len()
    );

    // 超长段落（>512 单元）在 `pretty` + `hanging` / `each-line` 下的尾窗优化。
    let long_para = "word ".repeat(540);
    for flags in [
        TextIndentFlags::from_flags(true, false),
        TextIndentFlags::from_flags(false, true),
    ] {
        let pretty_long = shaper.shape(
            &long_para,
            260.0,
            TextStyle {
                text_wrap_style: TextWrapStyleVal::Pretty,
                text_indent: LengthPercentage::Px(FixedPx::from_px_i32(28)),
                text_indent_flags: flags,
                ..TextStyle::DEFAULT
            },
        );
        let greedy_long = shaper.shape(
            &long_para,
            260.0,
            TextStyle {
                text_wrap_style: TextWrapStyleVal::Auto,
                text_indent: LengthPercentage::Px(FixedPx::from_px_i32(28)),
                text_indent_flags: flags,
                ..TextStyle::DEFAULT
            },
        );
        assert!(pretty_long.layout().len() <= greedy_long.layout().len());
    }
}

#[test]
fn s08_word_ranges_preserve_1_to_n_hyphenated_and_tab_boundaries() {
    let mut shaper = TextShaper::new();

    // 1. 1-to-N `"ß" -> "SS"` 在长串与 Bidi 文本中均不丢失词首边界。
    let long_upper = "one two three four five ßtest";
    let shaped_upper = shaper.shape(
        long_upper,
        400.0,
        TextStyle {
            text_transform: TextTransformVal::Uppercase,
            ..TextStyle::DEFAULT
        },
    );
    let ranges = shaped_upper.word_ranges();
    assert!(
        ranges.contains(&(24, 29)),
        "1-to-N uppercase 'ßtest' must retain word range (24, 29), got {ranges:?}"
    );

    let bidi_upper = "שלום ßa שלום";
    let shaped_bidi = shaper.shape(
        bidi_upper,
        400.0,
        TextStyle {
            text_transform: TextTransformVal::Uppercase,
            ..TextStyle::DEFAULT
        },
    );
    let bidi_ranges = shaped_bidi.word_ranges();
    assert!(
        bidi_ranges.contains(&(5, 7)),
        "bidi 1-to-N uppercase 'ßa' must retain word range (5, 7), got {bidi_ranges:?}"
    );

    // 2. 断词插入行尾 `'-'` 不得将单个词拆成两段词区间。
    #[cfg(feature = "hyphenation-en")]
    {
        let hy_word = shaper.shape(
            "internationalization",
            72.0,
            TextStyle {
                hyphens: HyphensVal::Auto,
                ..TextStyle::DEFAULT
            },
        );
        assert!(hy_word.layout().len() >= 2);
        assert!(hy_word.display_text().contains('-'));
        assert_eq!(
            hy_word.word_ranges(),
            vec![(0, 20)],
            "hyphenated single word must stay one word range"
        );
    }

    // 3. 保留模式 `\t` 必须作为词分隔符，绝不作为独立词发射。
    let tab_words = shaper.shape(
        "foo\tbar",
        200.0,
        TextStyle {
            white_space_collapse: WhiteSpaceCollapseVal::Preserve,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(tab_words.word_ranges(), vec![(0, 3), (4, 7)]);
}

#[test]
fn s08_petite_caps_falls_back_to_smcp_when_pcap_absent_and_synthesizes_when_both_absent() {
    let font_smcp_only = synthetic_gsub_font(&[*b"smcp"]);
    let font_smcp_c2sc = synthetic_gsub_font(&[*b"smcp", *b"c2sc"]);
    let font_pcap_only = synthetic_gsub_font(&[*b"pcap"]);
    let font_none = synthetic_gsub_font(&[*b"liga"]);

    assert_eq!(
        determine_synthetic_caps(
            FontVariantCapsVal::PetiteCaps,
            FontFeatureSettingsId::NORMAL,
            Some(&font_smcp_only),
        ),
        SyntheticCapsMode::None
    );
    let feats_petite_smcp = resolve_font_features(
        FontVariantNumericFlags::NORMAL,
        FontVariantCapsVal::PetiteCaps,
        FontFeatureSettingsId::NORMAL,
        Some(&font_smcp_only),
    );
    assert!(
        feats_petite_smcp
            .iter()
            .any(|f| f.tag.to_bytes() == *b"smcp" && f.value == 1),
        "petite-caps on font with smcp (no pcap) must emit smcp=1: {feats_petite_smcp:?}"
    );

    let feats_all_petite_smcp = resolve_font_features(
        FontVariantNumericFlags::NORMAL,
        FontVariantCapsVal::AllPetiteCaps,
        FontFeatureSettingsId::NORMAL,
        Some(&font_smcp_c2sc),
    );
    assert!(
        feats_all_petite_smcp
            .iter()
            .any(|f| f.tag.to_bytes() == *b"smcp" && f.value == 1)
            && feats_all_petite_smcp
                .iter()
                .any(|f| f.tag.to_bytes() == *b"c2sc" && f.value == 1),
        "all-petite-caps on font with smcp+c2sc (no pcap/c2pc) must emit smcp=1 & c2sc=1: {feats_all_petite_smcp:?}"
    );

    let feats_petite_native = resolve_font_features(
        FontVariantNumericFlags::NORMAL,
        FontVariantCapsVal::PetiteCaps,
        FontFeatureSettingsId::NORMAL,
        Some(&font_pcap_only),
    );
    assert!(
        feats_petite_native
            .iter()
            .any(|f| f.tag.to_bytes() == *b"pcap" && f.value == 1)
            && !feats_petite_native
                .iter()
                .any(|f| f.tag.to_bytes() == *b"smcp"),
        "petite-caps on font with native pcap must emit pcap=1 without extra smcp: {feats_petite_native:?}"
    );

    assert_eq!(
        determine_synthetic_caps(
            FontVariantCapsVal::PetiteCaps,
            FontFeatureSettingsId::NORMAL,
            Some(&font_none),
        ),
        SyntheticCapsMode::LowercaseOnly
    );
    assert_eq!(
        determine_synthetic_caps(
            FontVariantCapsVal::AllPetiteCaps,
            FontFeatureSettingsId::NORMAL,
            Some(&font_none),
        ),
        SyntheticCapsMode::AllLetters
    );
}

#[test]
fn s08_full_width_composes_voiced_kana_and_lowercase_sigma_and_capitalize() {
    let mut shaper = TextShaper::new();

    // CSS Text 3 半角片假名 + 浊音/半浊音合成，以及孤立浊音符保留。
    let fw = shaper.shape(
        "ｶﾞﾊﾟｳﾞﾜﾞｦﾞﾞﾟ",
        300.0,
        TextStyle {
            text_transform: TextTransformVal::FullWidth,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(fw.display_text(), "ガパヴヷヺ゛゜");
    assert_eq!(
        fw.caret_stops(Point::ZERO).len(),
        "ｶﾞﾊﾟｳﾞﾜﾞｦﾞﾞﾟ".chars().count() + 1
    );

    // 希腊词尾小写 `Σ -> ς` 与孤立 `Σ -> σ`。
    let greek = shaper.shape(
        "ΟΔΟΣ Σ",
        300.0,
        TextStyle {
            text_transform: TextTransformVal::Lowercase,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(greek.display_text(), "οδος σ");

    // `capitalize` 不在词内撇号后错误大写。
    let cap = shaper.shape(
        "don't stop",
        300.0,
        TextStyle {
            text_transform: TextTransformVal::Capitalize,
            ..TextStyle::DEFAULT
        },
    );
    assert_eq!(cap.display_text(), "Don't Stop");
}

#[test]
fn s08_clamp_shape_never_splits_1_to_n_transform_expansion() {
    let mut shaper = TextShaper::new();
    let style = TextStyle {
        text_transform: TextTransformVal::Uppercase,
        text_wrap: TextWrapMode::NoWrap,
        text_overflow: TextOverflowVal::Ellipsis,
        ..TextStyle::DEFAULT
    };
    let w_stras = shaper
        .shape("STRAS…", 500.0, TextStyle::DEFAULT)
        .layout()
        .width();
    let w_full = shaper
        .shape("STRASSE", 500.0, TextStyle::DEFAULT)
        .layout()
        .width();
    assert!(w_full > w_stras + 1.0);
    // 宽度恰好能放下 `"STRAS…"` 但放不下完整 `"STRASSE"`：必须完整避开切分 `'ß' -> "SS"`，截断为 `"STRA…"`。
    let mid_w = (w_stras + w_full) * 0.5;
    let clamped = shaper.shape("straße", mid_w, style);
    assert_eq!(clamped.display_text(), "STRA…");
    assert_eq!(clamped.visible_chars(), 4);
    assert_eq!(
        clamped.caret(Point::ZERO, clamped.visible_chars()),
        clamped.caret(Point::ZERO, clamped.source_chars()),
        "caret at visible boundary must match caret at end of source"
    );
    assert!(
        clamped
            .selection(Point::ZERO, CharRange::new(4, 5))
            .is_empty(),
        "hidden 'ß' source range (4..5) must have empty selection geometry"
    );
}

#[test]
fn two_level_cache_take_prunes_empty_outer_buckets() {
    let mut cache: TwoLevelCache<u32, u32> = TwoLevelCache::new();
    for key in 0..1000u32 {
        cache.insert(key, "sample", key);
        assert_eq!(cache.take(&key, "sample"), Some(key));
    }
    assert_eq!(cache.len(), 0);
    assert!(
        cache.buckets.is_empty(),
        "TwoLevelCache::take must remove empty outer buckets to prevent unbounded leak"
    );
}

#[test]
fn resize_sweep_interval_and_single_line_caches_match_fresh_shaper_bit_for_bit() {
    let mut cached = TextShaper::new();

    let cases: &[(&str, TextStyle)] = &[
        ("Button Label", TextStyle::DEFAULT),
        (
            "Centered Action",
            TextStyle {
                align: TextAlignVal::Center,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "Right Aligned",
            TextStyle {
                align: TextAlignVal::Right,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "Justified paragraph with multiple words that wrap cleanly across container widths during live dragging.",
            TextStyle {
                align: TextAlignVal::Justify,
                ..TextStyle::DEFAULT
            },
        ),
        (LONG_LATIN, TextStyle::DEFAULT),
        (
            "中英文混合段落 ZenUI 240Hz 窗口缩放测试，验证贪心宽区间缓存与新鲜整形器逐像素完全等价。",
            TextStyle::DEFAULT,
        ),
        (
            "مرحبا بالعالم Hello 123",
            TextStyle {
                direction: Direction::Rtl,
                align: TextAlignVal::Start,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "Balanced headline that wraps across multiple lines nicely",
            TextStyle {
                text_wrap_style: TextWrapStyleVal::Balance,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "Pretty paragraph with several words to verify non-greedy wrapping bypasses interval caching cleanly.",
            TextStyle {
                text_wrap_style: TextWrapStyleVal::Pretty,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "super\u{00AD}cali\u{00AD}fragilistic documentation",
            TextStyle {
                hyphens: HyphensVal::Manual,
                ..TextStyle::DEFAULT
            },
        ),
        (
            "internationalization documentation optimization",
            TextStyle {
                hyphens: HyphensVal::Auto,
                ..TextStyle::DEFAULT
            },
        ),
        (LONG_LATIN, truncate_style()),
        (LONG_LATIN, clamp_style(2)),
        (
            "Percent indented paragraph that wraps across widths",
            TextStyle {
                text_indent: LengthPercentage::Percent(FixedPercent::from_f64_percent(10.0)),
                ..TextStyle::DEFAULT
            },
        ),
        (
            "Negative indented single line",
            TextStyle {
                text_indent: LengthPercentage::Px(FixedPx::from_px_i32(-8)),
                ..TextStyle::DEFAULT
            },
        ),
    ];

    // 以 0.5px 步进横跨宽/窄区间，逐点核对缓存路径与全新 `TextShaper::new()` 的测量与整形完全一致。
    for step in 0..80 {
        let width = 80.0 + (step as f32) * 3.5;
        let avail = TaffySize {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::MaxContent,
        };
        for (idx, &(text, style)) in cases.iter().enumerate() {
            let mut fresh = TextShaper::new();
            let m_cached = cached.measure(text, TaffySize::NONE, avail, style);
            let m_fresh = fresh.measure(text, TaffySize::NONE, avail, style);
            assert_eq!(
                m_cached, m_fresh,
                "measure mismatch at case {idx}, width={width}"
            );

            let s_cached = cached.shape(text, width, style);
            let s_fresh = fresh.shape(text, width, style);
            assert_eq!(
                s_cached.layout().len(),
                s_fresh.layout().len(),
                "line count mismatch at case {idx}, width={width}"
            );
            assert_eq!(
                s_cached.display_text(),
                s_fresh.display_text(),
                "display_text mismatch at case {idx}, width={width}"
            );
            assert_eq!(
                s_cached.is_truncated(),
                s_fresh.is_truncated(),
                "truncation mismatch at case {idx}, width={width}"
            );
            assert!(
                (s_cached.layout().width() - s_fresh.layout().width()).abs() < 1e-3
                    && (s_cached.layout().height() - s_fresh.layout().height()).abs() < 1e-3,
                "layout dims mismatch at case {idx}, width={width}: {:?} vs {:?}",
                (s_cached.layout().width(), s_cached.layout().height()),
                (s_fresh.layout().width(), s_fresh.layout().height()),
            );
            for li in 0..s_fresh.layout().len() {
                let lc = s_cached.layout().get(li).expect("cached line");
                let lf = s_fresh.layout().get(li).expect("fresh line");
                assert_eq!(
                    lc.text_range(),
                    lf.text_range(),
                    "line {li} text_range mismatch at case {idx}, width={width}"
                );
                assert!(
                    (lc.metrics().offset - lf.metrics().offset).abs() < 1e-3
                        && (lc.metrics().advance - lf.metrics().advance).abs() < 1e-3,
                    "line {li} metrics mismatch at case {idx}, width={width}"
                );
            }
        }
    }

    // 200 步全页面拖拽不应把 `measured` / `shaped` 撑爆触发全清。
    let mut drag_shaper = TextShaper::new();
    let centered_btn = TextStyle {
        align: TextAlignVal::Center,
        ..TextStyle::DEFAULT
    };
    for step in 0..200 {
        let w = 220.0 + step as f32;
        let avail = TaffySize {
            width: AvailableSpace::Definite(w),
            height: AvailableSpace::MaxContent,
        };
        let _ = drag_shaper.measure("Primary Action", TaffySize::NONE, avail, centered_btn);
        let _ = drag_shaper.shape(LONG_LATIN, w, TextStyle::DEFAULT);
    }
    assert_eq!(
        drag_shaper.measured.len(),
        0,
        "200-step resize of centered single-line labels must not pollute measured table"
    );
    assert!(
        drag_shaper.shaped.len() <= 8,
        "200-step resize of greedy paragraph must absorb almost all widths in interval_shaped (only boundary safety-band widths fall back to shaped), saw {}",
        drag_shaper.shaped.len()
    );
    assert_eq!(drag_shaper.prebreak.len(), 2);

    // 负 letter-spacing、负 word-spacing、RTL + text-align:left 与 SMP RTL 码点必须禁用贪心区间复用。
    let neg_tracking = TextStyle {
        letter_spacing: StyleLetterSpacing::from_fixed(-24),
        ..TextStyle::DEFAULT
    };
    let neg_word_spacing = TextStyle {
        word_spacing: SpacingVal::Px(FixedPx::from_px_i32(-4)),
        ..TextStyle::DEFAULT
    };
    let rtl_left_break = TextStyle {
        direction: Direction::Rtl,
        align: TextAlignVal::Left,
        word_break: WordBreak::BreakAll,
        ..TextStyle::DEFAULT
    };
    let mut edge_shaper = TextShaper::new();
    for (label, text, style) in [
        ("neg-tracking", "hello WWii", neg_tracking),
        (
            "neg-word-spacing",
            "alpha beta gamma delta",
            neg_word_spacing,
        ),
        ("rtl-left-break", "hello world 12345", rtl_left_break),
        (
            "smp-rtl-adlam",
            "hello \u{1E900}\u{1E901} world",
            TextStyle::DEFAULT,
        ),
        (
            "smp-rtl-phoenician",
            "hello \u{10900}\u{10901} world",
            TextStyle::DEFAULT,
        ),
    ] {
        for w_int in 20..=140 {
            let w = w_int as f32;
            let cached = edge_shaper.shape(text, w, style);
            let mut fresh_shaper = TextShaper::new();
            let fresh = fresh_shaper.shape(text, w, style);
            assert_eq!(
                cached.layout().len(),
                fresh.layout().len(),
                "{label}: line count diverged at width={w}"
            );
            assert!(
                (cached.layout().width() - fresh.layout().width()).abs() < 1e-3
                    && (cached.layout().height() - fresh.layout().height()).abs() < 1e-3,
                "{label}: dims diverged at width={w}"
            );
        }
    }
    assert!(
        edge_shaper.interval_shaped.buckets.is_empty(),
        "negative letter/word spacing, RTL, and SMP RTL text must not populate interval_shaped"
    );

    // 显式换行 + 保留空白 + 正/悬挂缩进与条件挂起空格：连续宽度扫描必须与全新 shaper 逐项一致。
    let indent_preserve = TextStyle {
        text_indent: LengthPercentage::Px(FixedPx::from_px_i32(40)),
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        ..TextStyle::DEFAULT
    };
    let indent_hanging_preserve = TextStyle {
        text_indent: LengthPercentage::Px(FixedPx::from_px_i32(40)),
        text_indent_flags: TextIndentFlags::HANGING,
        white_space_collapse: WhiteSpaceCollapseVal::Preserve,
        ..TextStyle::DEFAULT
    };
    let break_spaces_style = TextStyle {
        white_space_collapse: WhiteSpaceCollapseVal::BreakSpaces,
        ..TextStyle::DEFAULT
    };
    let mut ws_shaper = TextShaper::new();
    for (label, text, style) in [
        ("indent-ws-newline", "   \nhi", indent_preserve),
        ("indent-ws-paragraph", "   \nhello world", indent_preserve),
        ("hanging-ws-newline", "hi\n   ", indent_hanging_preserve),
        ("preserve-multi-spaces", "a     b", TextStyle::DEFAULT),
        ("break-spaces", "a     b  c", break_spaces_style),
    ] {
        for w_int in 15..=90 {
            let w = w_int as f32;
            let cached = ws_shaper.shape(text, w, style);
            let cached_m = ws_shaper.measure(
                text,
                TaffySize::NONE,
                TaffySize {
                    width: AvailableSpace::Definite(w),
                    height: AvailableSpace::MaxContent,
                },
                style,
            );
            let mut fresh_shaper = TextShaper::new();
            let fresh = fresh_shaper.shape(text, w, style);
            let fresh_m = fresh_shaper.measure(
                text,
                TaffySize::NONE,
                TaffySize {
                    width: AvailableSpace::Definite(w),
                    height: AvailableSpace::MaxContent,
                },
                style,
            );
            assert_eq!(
                cached.layout().len(),
                fresh.layout().len(),
                "{label}: line count diverged at width={w}"
            );
            assert!(
                (cached.layout().width() - fresh.layout().width()).abs() < 1e-3
                    && (cached.layout().height() - fresh.layout().height()).abs() < 1e-3
                    && (cached_m.0.width - fresh_m.0.width).abs() < 1e-3
                    && (cached_m.0.height - fresh_m.0.height).abs() < 1e-3
                    && (cached_m.1 - fresh_m.1).abs() < 1e-3,
                "{label}: width={w} shape=({},{}) vs ({},{}), measure={cached_m:?} vs {fresh_m:?}",
                cached.layout().width(),
                cached.layout().height(),
                fresh.layout().width(),
                fresh.layout().height(),
            );
        }
    }
}

#[cfg(all(windows, feature = "system-fonts"))]
#[test]
fn windows_boot_shaper_defers_system_scan_for_latin_and_upgrades_lazily_for_cjk_emoji_and_serif() {
    // 1. ASCII 与常用拉丁标点（Segoe UI 覆盖）保持延迟枚举，不触发全量 DirectWrite 扫描。
    let mut shaper = TextShaper::new();
    let boot_active = shaper.system_fonts_deferred;
    let shaped_ascii = shaper.shape("Button — Ready…", 240.0, TextStyle::DEFAULT);
    assert!(
        shaped_ascii.layout().width() > 0.0,
        "ASCII + Segoe UI punctuation must shape non-empty width"
    );
    assert_eq!(
        shaper.system_fonts_deferred, boot_active,
        "Segoe UI-covered Latin text must keep system font scan deferred"
    );

    // 2. Tailwind 等宽回退栈（ui-monospace / Consolas）同样停留在启动快路径。
    let mono_id = FontFamilyId::try_intern("ui-monospace, Consolas, monospace").expect("mono");
    let mono_style = TextStyle {
        font_family: mono_id,
        ..TextStyle::DEFAULT
    };
    let shaped_mono = shaper.shape("fn main() {}", 240.0, mono_style);
    assert!(shaped_mono.layout().width() > 0.0);
    if win_boot_fonts::get().is_some_and(|b| b.has_mono_regular()) {
        assert_eq!(
            shaper.system_fonts_deferred, boot_active,
            "Consolas mono stack must stay on boot fast path"
        );
    }

    // 3. 首次遇到中文 CJK 自动升级到完整系统字体集合并正常整形。
    let shaped_cjk = shaper.shape("中文界面测试", 240.0, TextStyle::DEFAULT);
    assert!(
        !shaper.system_fonts_deferred,
        "CJK text must trigger lazy full system font load"
    );
    assert!(shaped_cjk.layout().width() > 0.0);

    // 4. 首次遇到 Emoji 或显式衬线家族同样触发懒加载。
    let mut emoji_shaper = TextShaper::new();
    let shaped_emoji = emoji_shaper.shape("Rocket 🚀", 240.0, TextStyle::DEFAULT);
    assert!(!emoji_shaper.system_fonts_deferred);
    assert!(shaped_emoji.layout().width() > 0.0);

    let mut serif_shaper = TextShaper::new();
    let serif_id = FontFamilyId::try_intern("ui-serif, Georgia, serif").expect("serif");
    let shaped_serif = serif_shaper.shape(
        "Serif Heading",
        240.0,
        TextStyle {
            font_family: serif_id,
            ..TextStyle::DEFAULT
        },
    );
    assert!(!serif_shaper.system_fonts_deferred);
    assert!(shaped_serif.layout().width() > 0.0);
}

#[cfg(all(windows, feature = "system-fonts"))]
#[test]
fn windows_boot_shaper_matches_full_system_fonts_across_generics_weights_italics_and_stacks() {
    let mut full = TextShaper::from_fonts(
        FontContext::new(),
        Some(win_boot_fonts::full_default_family()),
        None,
        None,
        None,
    );

    let sans_generic = FontFamilyId::try_intern("sans-serif").expect("sans-serif");
    let ui_sans_consolas =
        FontFamilyId::try_intern("ui-sans-serif, Consolas").expect("ui-sans-serif, Consolas");
    let ui_mono_consolas = FontFamilyId::try_intern("ui-monospace, Consolas, monospace")
        .expect("ui-monospace, Consolas, monospace");
    let ui_mono_courier = FontFamilyId::try_intern("ui-monospace, \"Courier New\", monospace")
        .expect("ui-monospace, Courier New, monospace");
    let prefix_roboto = FontFamilyId::try_intern("\"Roboto\", \"Segoe UI\", sans-serif")
        .expect("Roboto, Segoe UI, sans-serif");
    let system_ui = FontFamilyId::try_intern("system-ui, sans-serif").expect("system-ui");

    let style_w = |weight, font_style| TextStyle {
        weight,
        font_style,
        ..TextStyle::DEFAULT
    };
    let style_f = |font_family, font_style| TextStyle {
        font_family,
        font_style,
        ..TextStyle::DEFAULT
    };
    let cases: [(&str, &str, TextStyle, Option<bool>); 18] = [
        // (标签, 文本, 样式, Some(true)=必须保持延迟 / Some(false)=必须升级全量 / None=视系统文件)
        (
            "default-400-n",
            "Button Ready 123",
            TextStyle::DEFAULT,
            Some(true),
        ),
        (
            "default-500-n",
            "Medium Weight",
            style_w(500, FontStyleVal::Normal),
            Some(true),
        ),
        (
            "default-600-n",
            "Semibold Heading",
            style_w(600, FontStyleVal::Normal),
            None,
        ),
        (
            "default-600-i",
            "Semibold Italic",
            style_w(600, FontStyleVal::Italic),
            None,
        ),
        (
            "default-700-i",
            "Bold Italic",
            style_w(700, FontStyleVal::Italic),
            None,
        ),
        (
            "default-350-n",
            "Semilight 350",
            style_w(350, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "default-300-n",
            "Light 300",
            style_w(300, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "default-750-n",
            "ExtraBold 750",
            style_w(750, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "default-900-n",
            "Black 900",
            style_w(900, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "default-oblique",
            "Oblique Text",
            TextStyle {
                font_style: FontStyleVal::Oblique,
                font_oblique_angle_cdeg: 1400,
                ..TextStyle::DEFAULT
            },
            Some(false),
        ),
        (
            "generic-sans-serif",
            "Generic Sans Serif",
            style_f(sans_generic, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "system-ui",
            "System UI Label",
            style_f(system_ui, FontStyleVal::Normal),
            Some(true),
        ),
        (
            "ui-sans-consolas",
            "0123456789 code",
            style_f(ui_sans_consolas, FontStyleVal::Normal),
            None,
        ),
        (
            "ui-mono-consolas-n",
            "fn main() {}",
            style_f(ui_mono_consolas, FontStyleVal::Normal),
            None,
        ),
        (
            "ui-mono-consolas-i",
            "fn italic() {}",
            style_f(ui_mono_consolas, FontStyleVal::Italic),
            None,
        ),
        (
            "ui-mono-courier",
            "Courier New Stack",
            style_f(ui_mono_courier, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "prefix-roboto",
            "Installed Prefix Stack",
            style_f(prefix_roboto, FontStyleVal::Normal),
            Some(false),
        ),
        (
            "emoji-star-2b50",
            "Star ⭐",
            TextStyle::DEFAULT,
            Some(false),
        ),
    ];

    let extract_glyphs = |layout: &Layout<()>| -> Vec<(usize, u32, u32, i32)> {
        let mut out = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(gr) = item {
                    let font = gr.run().font();
                    let font_len = font.data.as_ref().len();
                    let font_idx = font.index;
                    for g in gr.positioned_glyphs() {
                        out.push((font_len, font_idx, g.id, (g.advance * 100.0).round() as i32));
                    }
                }
            }
        }
        out
    };

    for (label, text, style, expect_deferred) in cases {
        let mut boot = TextShaper::new();
        let boot_active = boot.system_fonts_deferred;
        let shaped_boot = boot.shape(text, 320.0, style);
        let shaped_full = full.shape(text, 320.0, style);

        if let Some(want_deferred) = expect_deferred {
            if want_deferred {
                assert_eq!(
                    boot.system_fonts_deferred, boot_active,
                    "{label}: expected boot fast path to stay deferred"
                );
            } else {
                assert!(
                    !boot.system_fonts_deferred,
                    "{label}: expected escalation to full system fonts"
                );
            }
        }

        let b_layout = shaped_boot.layout();
        let f_layout = shaped_full.layout();
        assert_eq!(
            b_layout.len(),
            f_layout.len(),
            "{label}: line count mismatch"
        );
        assert!(
            (b_layout.width() - f_layout.width()).abs() < 1e-3
                && (b_layout.height() - f_layout.height()).abs() < 1e-3,
            "{label}: dims mismatch boot=({},{}) vs full=({},{})",
            b_layout.width(),
            b_layout.height(),
            f_layout.width(),
            f_layout.height()
        );
        assert_eq!(
            extract_glyphs(b_layout),
            extract_glyphs(f_layout),
            "{label}: font face / glyph IDs / advances diverged from full FontContext::new()"
        );
    }
}
