use super::*;

#[test]
fn compiles_inline_svg_with_viewbox_normalization_duotone_and_miter() {
    let svg = r##"<svg viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="square" stroke-linejoin="miter" stroke-miterlimit="10">
        <rect x="4" y="4" width="40" height="40" fill="#ff0000" fill-opacity="0.5" />
        <path d="M12 24 L24 36 L36 12" />
    </svg>"##;
    let compiled =
        compile_svg_document(svg, Some("brand-mark"), true, Span::call_site()).expect("valid svg");
    assert_eq!(compiled.viewbox_w_q256, 6144);
    assert_eq!(compiled.viewbox_h_q256, 6144);
    assert_eq!(compiled.default_stroke_q256, 512);
    assert!(compiled.flags.contains(IconFlags::RTL_MIRROR));
    assert!(compiled.flags.contains(IconFlags::HAS_FILL));
    assert!(compiled.flags.contains(IconFlags::HAS_STROKE));
    assert!(compiled.flags.contains(IconFlags::DUOTONE));
    assert!(compiled.flags.contains(IconFlags::MULTICOLOR));
    assert!(compiled.flags.contains(IconFlags::HAS_MITER));
    assert!(compiled.flags.contains(IconFlags::HAS_SQUARE_CAP));
    assert_eq!(compiled.bounds_q256, [512, 512, 5632, 5632]);
}

#[test]
fn rejects_unsupported_svg_elements_and_missing_viewbox() {
    let err = compile_svg_document(
        r#"<svg viewBox="0 0 24 24"><script>alert(1)</script></svg>"#,
        None,
        false,
        Span::call_site(),
    );
    assert!(err.is_err());

    let err2 = compile_svg_document(
        r#"<svg><path d="M0 0L10 10" /></svg>"#,
        None,
        false,
        Span::call_site(),
    );
    assert!(err2.is_err());

    for bad in [
        r#"<svg viewBox="0 0 24 24"><path style="fill:red" d="M0 0h10" /></svg>"#,
        r#"<svg viewBox="0 0 24 24"><path stroke-dasharray="2 2" d="M0 0h10" /></svg>"#,
        r#"<svg viewBox="0 0 20000 1"><rect width="20000" height="1" /></svg>"#,
    ] {
        assert!(
            compile_svg_document(bad, None, false, Span::call_site()).is_err(),
            "must fail closed for `{bad}`"
        );
    }
}

#[test]
fn preserves_separate_layers_for_filled_translucent_and_fill_stroke_elements() {
    use zenui_asset::{ByteCursor, DecodedIconOp};

    let count_layers = |bytecode: &[u8]| -> usize {
        let mut cur = ByteCursor::new(bytecode);
        let mut n = 0;
        while let Ok(Some(op)) = cur.next_op() {
            if matches!(op, DecodedIconOp::BeginLayer(_)) {
                n += 1;
            }
        }
        n
    };

    // 1. 两个重叠 evenodd 矩形不得合并为单一图层（否则会挖空中间区域）
    let evenodd_svg = r#"<svg viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd">
        <rect x="2" y="2" width="20" height="20" />
        <rect x="6" y="6" width="12" height="12" />
    </svg>"#;
    let eo = compile_svg_document(evenodd_svg, None, false, Span::call_site()).expect("eo");
    assert_eq!(count_layers(&eo.bytecode), 2);
    assert!(eo.flags.contains(IconFlags::MULTI_OP));

    // 2. 两个重叠半透明填充元素不得合并（0.5 叠 0.5 应保持独立图层并标记 MULTI_OP）
    let translucent_svg = r#"<svg viewBox="0 0 24 24">
        <circle cx="9" cy="12" r="6" fill="currentColor" fill-opacity="0.5" />
        <circle cx="15" cy="12" r="6" fill="currentColor" fill-opacity="0.5" />
    </svg>"#;
    let tr = compile_svg_document(translucent_svg, None, false, Span::call_site()).expect("tr");
    assert_eq!(count_layers(&tr.bytecode), 2);
    assert!(tr.flags.contains(IconFlags::MULTI_OP));
    assert!(tr.flags.contains(IconFlags::DUOTONE));

    // 3. 两个重叠 fill+stroke 元素必须保持独立图层维持画家序
    let fill_stroke_svg = r##"<svg viewBox="0 0 24 24">
        <rect x="2" y="2" width="14" height="14" fill="#ff0000" stroke="#0000ff" stroke-width="2" />
        <rect x="8" y="8" width="14" height="14" fill="#ff0000" stroke="#0000ff" stroke-width="2" />
    </svg>"##;
    let fs = compile_svg_document(fill_stroke_svg, None, false, Span::call_site()).expect("fs");
    assert_eq!(count_layers(&fs.bytecode), 2);

    // 4. 连续不透明纯描边元素仍可安全合并为单层默认无包络字节码
    let stroke_svg = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M4 12h16" />
        <path d="M12 4v16" />
    </svg>"#;
    let st = compile_svg_document(stroke_svg, None, false, Span::call_site()).expect("st");
    assert_eq!(
        count_layers(&st.bytecode),
        0,
        "default single stroke omits BeginLayer"
    );
}

#[test]
fn fill_and_stroke_opacity_override_inherited_values_while_group_opacity_multiplies() {
    use zenui_asset::{ByteCursor, DecodedIconOp};

    let svg = r#"<svg viewBox="0 0 24 24" fill="currentColor" fill-opacity="0.4" opacity="0.5">
        <g fill-opacity="0.5" stroke="currentColor" stroke-width="2" stroke-opacity="0.5">
            <path d="M2 2h20v20H2z" fill-opacity="1" stroke-opacity="0.8" />
        </g>
    </svg>"#;
    let compiled = compile_svg_document(svg, None, false, Span::call_site()).expect("opacity");
    let mut cur = ByteCursor::new(&compiled.bytecode);
    let mut opacities = None;
    while let Ok(Some(op)) = cur.next_op() {
        if let DecodedIconOp::SetOpacity(f, s) = op {
            opacities = Some((f, s));
        }
    }
    // effective fill = 0.5 * 1.0 = 0.5 -> 128; effective stroke = 0.5 * 0.8 = 0.4 -> 102
    assert_eq!(opacities, Some((128, 102)));
}

#[test]
fn arc_tessellation_normalizes_tolerance_across_viewbox_scales_and_clamps_hairline_stroke() {
    use zenui_asset::{ByteCursor, DecodedIconOp};

    // 极小与极大 viewBox 的同一圆弧必须产出一致的归一化三次贝塞尔细分段数
    let small_vb = r#"<svg viewBox="0 0 1 1" fill="none" stroke="currentColor" stroke-width="0.08">
        <path d="M0.1 0.5 A0.4 0.4 0 1 0 0.9 0.5 A0.4 0.4 0 1 0 0.1 0.5" />
    </svg>"#;
    let large_vb = r#"<svg viewBox="0 0 100000 100000" fill="none" stroke="currentColor" stroke-width="8000">
        <path d="M10000 50000 A40000 40000 0 1 0 90000 50000 A40000 40000 0 1 0 10000 50000" />
    </svg>"#;
    let count_cubics = |bytecode: &[u8]| -> usize {
        let mut cur = ByteCursor::new(bytecode);
        let mut n = 0;
        while let Ok(Some(op)) = cur.next_op() {
            if matches!(op, DecodedIconOp::CubicTo(..)) {
                n += 1;
            }
        }
        n
    };
    let sm = compile_svg_document(small_vb, None, false, Span::call_site()).expect("small");
    let lg = compile_svg_document(large_vb, None, false, Span::call_site()).expect("large");
    let sm_c = count_cubics(&sm.bytecode);
    let lg_c = count_cubics(&lg.bytecode);
    assert!(
        sm_c >= 4,
        "small viewBox circle arc must subdivide smoothly, got {sm_c}"
    );
    assert!(
        lg_c <= 32,
        "large viewBox circle arc must not explode ops, got {lg_c}"
    );
    assert_eq!(
        sm_c, lg_c,
        "normalized arc subdivision must be scale-invariant"
    );

    // 极细正描边 0.001 不得量化为 0 而回退继承父级 stroke-width="2"
    let hairline = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
        <path stroke-width="0.001" d="M2 12h20" />
    </svg>"#;
    let hl = compile_svg_document(hairline, None, false, Span::call_site()).expect("hairline");
    let mut cur = ByteCursor::new(&hl.bytecode);
    let mut width_override = None;
    while let Ok(Some(op)) = cur.next_op() {
        if let DecodedIconOp::SetStrokeWidth(w) = op {
            width_override = Some(w);
        }
    }
    assert_eq!(
        width_override,
        Some(1),
        "hairline stroke must clamp to 1/256, not 0 sentinel"
    );
}

#[test]
fn close_path_resets_subpath_start_and_op_cap_and_unsupported_attrs_reject() {
    use zenui_asset::icon_bytecode::{ByteCursor, DecodedIconOp};

    // `ClosePath` 必须将当前点复位至子路径起点 `(4, 4)`，使后续相对 `l4 2` 落于 `(8, 6)` 而非 `(20, 18)`。
    let svg_close = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
        <path d="M4 4L16 16Z l4 2" />
    </svg>"#;
    let compiled =
        compile_svg_document(svg_close, None, false, Span::call_site()).expect("close reset");
    let mut cur = ByteCursor::new(&compiled.bytecode);
    let mut lines = Vec::new();
    while let Ok(Some(op)) = cur.next_op() {
        if let DecodedIconOp::LineTo(x, y) = op {
            lines.push((x, y));
        }
    }
    assert_eq!(
        lines,
        vec![(16 * 256, 16 * 256), (8 * 256, 6 * 256)],
        "relative command after ClosePath must start from subpath origin"
    );

    // 直接测试内层逐段预算守卫（`parse_d_to_path_els` 与 `element_to_path_elements`）：
    // 绕开外层总操作上限，确保 `<path>`、`<polyline>` 与 `<polygon>`（含闭合 `ClosePath`）各自立即熔断。
    let err_d =
        super::parse_d_to_path_els("M0 0 L1 1 L2 2 L3 3 L4 4", 0.05, 1e-4, 4, Span::call_site())
            .expect_err("path exceeding inner max_ops must fail");
    assert!(
        err_d.to_string().contains("maximum path op budget"),
        "unexpected parse_d op-budget error: {err_d}"
    );

    let poly_doc = roxmltree::Document::parse(
        r#"<svg viewBox="0 0 24 24">
            <polyline points="0,0 1,1 2,2 3,3 4,4" />
            <polygon points="0,0 1,1 2,2 3,3" />
        </svg>"#,
    )
    .expect("parse poly svg");
    let polyline_node = poly_doc
        .descendants()
        .find(|n| n.has_tag_name("polyline"))
        .expect("polyline node");
    let err_polyline = super::element_to_path_elements(
        &polyline_node,
        "polyline",
        0.05,
        1e-4,
        4,
        Span::call_site(),
    )
    .expect_err("polyline exceeding max_ops must fail");
    assert!(
        err_polyline.to_string().contains("maximum path op budget"),
        "unexpected polyline op-budget error: {err_polyline}"
    );

    let polygon_node = poly_doc
        .descendants()
        .find(|n| n.has_tag_name("polygon"))
        .expect("polygon node");
    // 4 个顶点 + 1 个 ClosePath = 5 ops > max_ops=4，定向验证 `polygon` 闭合段预算校验。
    let err_polygon =
        super::element_to_path_elements(&polygon_node, "polygon", 0.05, 1e-4, 4, Span::call_site())
            .expect_err("polygon ClosePath pushing past max_ops must fail");
    assert!(
        err_polygon.to_string().contains("maximum path op budget"),
        "unexpected polygon op-budget error: {err_polygon}"
    );

    // 端到端编译管线同样对超过 `MAX_ICON_PATH_OPS` 的路径显式报错。
    let many_lines = format!(
        r#"<svg viewBox="0 0 24 24"><path d="M0 0{}" /></svg>"#,
        " L1 1".repeat(MAX_ICON_PATH_OPS + 2)
    );
    let err_path = compile_svg_document(&many_lines, None, false, Span::call_site())
        .expect_err("path exceeding MAX_ICON_PATH_OPS must fail");
    assert!(
        err_path.to_string().contains("maximum path op budget"),
        "unexpected op-budget error: {err_path}"
    );

    // `vector-effect` 与 `paint-order` 必须显式报错拒绝而非静默忽略。
    for attr_svg in [
        r#"<svg viewBox="0 0 24 24"><path vector-effect="non-scaling-stroke" d="M2 12h20" /></svg>"#,
        r#"<svg viewBox="0 0 24 24"><path paint-order="stroke" d="M2 12h20" /></svg>"#,
    ] {
        let err = compile_svg_document(attr_svg, None, false, Span::call_site())
            .expect_err("unsupported SVG paint/vector attr must fail");
        assert!(
            err.to_string().contains("unsupported SVG attribute"),
            "unexpected attr error: {err}"
        );
    }
}

#[test]
fn icon_file_rejects_empty_and_absolute_or_rooted_paths() {
    let empty = expand_icon_file(quote! { "" }).expect_err("empty path must fail");
    assert!(
        empty.to_string().contains("non-empty relative"),
        "unexpected empty-path error: {empty}"
    );

    // 跨平台均须拦截 POSIX 根路径、Windows 反斜杠根路径、盘符相对路径与盘符绝对路径。
    for rejected in [
        "/definitely/not/relative.svg",
        r"\definitely\not\relative.svg",
        "C:drive_relative.svg",
        r"C:\definitely\not\relative.svg",
    ] {
        let err =
            expand_icon_file(quote! { #rejected }).expect_err("rooted/absolute path must fail");
        assert!(
            err.to_string().contains("not an absolute or rooted path"),
            "path `{rejected}` failed for wrong reason: {err}"
        );
    }

    // 指向仓库内真实存在 SVG 夹具的绝对路径也必须因绝对路径门禁被拒绝（若移除门禁会直接返回 Ok）。
    let fixture_abs = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../zenui/tests/fixtures/sample_icon.svg");
    assert!(
        fixture_abs.is_file(),
        "test fixture must exist at {}",
        fixture_abs.display()
    );
    let fixture_str = fixture_abs.to_str().expect("utf-8 fixture path");
    let err = expand_icon_file(quote! { #fixture_str })
        .expect_err("existing absolute fixture path must be rejected");
    assert!(
        err.to_string().contains("not an absolute or rooted path"),
        "existing absolute path failed for wrong reason: {err}"
    );
}
