//! 供应商前缀属性级联隔离、使用态 `color-scheme` 系统色板与初始 `color`、`subgrid` 自动重复限次、
//! 规范计算值序列化（`grid-auto-flow`/`scrollbar-gutter`/`scroll-snap-align`/`step-*`/双位置渐变色标）
//! 与 `display`/`text-decoration-line` 扩展值回归测试。

use std::sync::Arc;

use super::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, ColorRgba, ColorSchemePref, CompiledSheet,
    ComputedStyle, Environment, Facts, ForcedColorsPref, Inherited, InlineDecl, NodeFacts, Resolve,
    StyleLayers, SystemColorPalette, UserSelectVal,
};

fn resolve_full_standalone(css: &str, node: NodeFacts, env: &Environment) -> super::ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(node),
        &Inherited::root(env),
        None,
        env,
    )
    .unwrap()
}

fn resolve_parent_child(
    css: &str,
    parent_node: NodeFacts,
    child_node: NodeFacts,
    env: &Environment,
) -> (super::ResolveTrace, super::ResolveTrace) {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = super::ElementTree::new();
    let p_id = tree.add_node(None, parent_node).unwrap();
    let c_id = tree.add_node(Some(p_id), child_node).unwrap();
    let tree = Arc::new(tree);

    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(env),
        None,
        env,
    )
    .unwrap();
    let c_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, c_id),
        &c_inherited,
        Some(&p_tr.style),
        env,
    )
    .unwrap();
    (p_tr, c_tr)
}

#[test]
fn vendor_prefixed_properties_never_clobber_canonical_cascade_slots() {
    let env = Environment::full_cascade();

    // 1. `@supports` 与 Chrome 158 对齐：`-webkit-user-select` 为真别名，其余 3 个非 Chrome 前缀为 false。
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(-webkit-user-select: none)"),
        Ok(true)
    );
    for unsupported_vendor in [
        "(-webkit-hyphens: none)",
        "(-webkit-backdrop-filter: blur(4px))",
        "(-moz-osx-font-smoothing: grayscale)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(unsupported_vendor),
            Ok(false),
            "`{unsupported_vendor}`"
        );
    }

    // 2. `-webkit-user-select` 与 `user-select` 共用同一级联槽位（特异性、源码顺序、inline、!important、revert-layer、all、继承）。
    let (p_us, c_us) = resolve_parent_child(
        "@layer base { .sel { user-select: none; } }\n\
         @layer util { .sel { -webkit-user-select: text; } }\n\
         #p.sel { -webkit-user-select: all; }\n\
         .c { }",
        NodeFacts::new("div").with_id("p").with_class("sel"),
        NodeFacts::new("span").with_class("c"),
        &env,
    );
    assert_eq!(p_us.style.props.user_select, UserSelectVal::All);
    assert_eq!(p_us.computed_value("user-select"), "all");
    assert_eq!(p_us.computed_value("-webkit-user-select"), "all");
    assert_eq!(c_us.style.props.user_select, UserSelectVal::All);
    assert_eq!(c_us.computed_value("user-select"), "all");
    assert_eq!(c_us.computed_value("-webkit-user-select"), "all");

    let sheet_imp = CompiledSheet::parse_css(
        ".sel { -webkit-user-select: none; user-select: none; }\n\
         #t { user-select: text; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let inline = InlineDecl::parse_css(
        "user-select: all !important",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_spec = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_imp],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_id("t").with_class("sel")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_spec.style.props.user_select, UserSelectVal::Text);
    assert_eq!(tr_spec.computed_value("user-select"), "text");
    assert_eq!(tr_spec.computed_value("-webkit-user-select"), "text");

    let tr_inl = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_imp],
            inline: &inline,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_id("t").with_class("sel")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_inl.style.props.user_select, UserSelectVal::All);

    // `revert-layer` 跨 `-webkit-user-select` / `user-select` 正常回退，`all: initial` 复位两者。
    let rev_tr = resolve_full_standalone(
        "@layer a { #e { -webkit-user-select: text; } }\n\
         @layer b { #e { user-select: revert-layer; } }\n\
         #reset { -webkit-user-select: none; all: initial; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(rev_tr.computed_value("user-select"), "text");
    let reset_tr = resolve_full_standalone(
        "#reset { -webkit-user-select: none; all: initial; }",
        NodeFacts::new("div").with_id("reset"),
        &env,
    );
    assert_eq!(reset_tr.computed_value("user-select"), "auto");
    assert_eq!(reset_tr.computed_value("-webkit-user-select"), "auto");

    // 3. `-webkit-hyphens`、`-webkit-backdrop-filter`、`-moz-osx-font-smoothing` 绝不反覆写规范槽位与继承值。
    let (p_v, c_v) = resolve_parent_child(
        ".p {\n\
           -webkit-hyphens: none;\n\
           hyphens: auto;\n\
           -webkit-backdrop-filter: blur(2px);\n\
           backdrop-filter: blur(8px);\n\
           -webkit-font-smoothing: auto;\n\
           -moz-osx-font-smoothing: grayscale;\n\
         }\n\
         .c { backdrop-filter: inherit; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(p_v.computed_value("hyphens"), "auto");
    assert_eq!(c_v.computed_value("hyphens"), "auto");
    assert_eq!(p_v.computed_value("-webkit-hyphens"), "");
    assert_eq!(p_v.computed_value("backdrop-filter"), "blur(8px)");
    assert_eq!(c_v.computed_value("backdrop-filter"), "blur(8px)");
    assert_eq!(p_v.computed_value("-webkit-backdrop-filter"), "");
    assert_eq!(p_v.computed_value("-webkit-font-smoothing"), "auto");
    assert_eq!(c_v.computed_value("-webkit-font-smoothing"), "auto");
    assert_eq!(p_v.computed_value("-moz-osx-font-smoothing"), "");

    // 仅声明非 Chrome 前缀属性时，规范属性保持初始值且前缀查询返回空串。
    let solo = resolve_full_standalone(
        "#e { -webkit-hyphens: none; -webkit-backdrop-filter: blur(4px); -moz-osx-font-smoothing: grayscale; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(solo.computed_value("hyphens"), "manual");
    assert_eq!(solo.computed_value("backdrop-filter"), "none");
    assert_eq!(solo.computed_value("-webkit-font-smoothing"), "auto");
}

#[test]
fn used_color_scheme_drives_dark_system_palette_initial_color_and_registered_props() {
    let env = Environment::full_cascade();

    // Case 1: `:root { color-scheme: dark; }` 根初始 `color` 取深色 `CanvasText` 并向后代继承（即使子级切回 light）。
    let (root_dark, child_light) = resolve_parent_child(
        ":root { color-scheme: dark; background-color: Canvas; }\n\
         .c { color-scheme: light; }",
        NodeFacts::new("html"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(root_dark.computed_value("color"), "rgb(255, 255, 255)");
    assert_eq!(
        root_dark.computed_value("background-color"),
        "rgb(18, 18, 18)"
    );
    assert_eq!(
        root_dark.computed_value("border-top-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(child_light.computed_value("color"), "rgb(255, 255, 255)");

    // Case 2 & 3: 非根节点仅声明 `color-scheme: dark` 继承父黑；显式 `color: initial` / `CanvasText` 取深色白。
    let (_, child_dark_inherit) = resolve_parent_child(
        ":root { color-scheme: light; }\n\
         .d { color-scheme: dark; }",
        NodeFacts::new("html"),
        NodeFacts::new("div").with_class("d"),
        &env,
    );
    assert_eq!(child_dark_inherit.computed_value("color"), "rgb(0, 0, 0)");

    let (_, child_dark_init) = resolve_parent_child(
        ":root { color-scheme: light; }\n\
         .d {\n\
           color-scheme: dark;\n\
           color: initial;\n\
           background-color: Canvas;\n\
           scrollbar-color: CanvasText Canvas;\n\
           outline-color: currentColor;\n\
           caret-color: auto;\n\
         }",
        NodeFacts::new("html"),
        NodeFacts::new("div").with_class("d"),
        &env,
    );
    assert_eq!(
        child_dark_init.computed_value("color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        child_dark_init.computed_value("background-color"),
        "rgb(18, 18, 18)"
    );
    assert_eq!(
        child_dark_init.computed_value("border-top-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        child_dark_init.computed_value("outline-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        child_dark_init.computed_value("text-decoration-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        child_dark_init.computed_value("caret-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        child_dark_init.computed_value("scrollbar-color"),
        "rgb(255, 255, 255) rgb(18, 18, 18)"
    );

    // Case 4a & 4b: `all: initial` 与 `color-scheme: dark` 声明先后顺序。
    let all_after = resolve_full_standalone(
        "#e { color-scheme: dark; all: initial; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(all_after.computed_value("color-scheme"), "normal");
    assert_eq!(all_after.computed_value("color"), "rgb(0, 0, 0)");

    let all_before = resolve_full_standalone(
        "#e { all: initial; color-scheme: dark; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(all_before.computed_value("color-scheme"), "dark");
    assert_eq!(all_before.computed_value("color"), "rgb(255, 255, 255)");

    // Case 5a & 5b: `Environment { color_scheme: Dark }` + `light dark` vs `normal`。
    let dark_env = Environment {
        color_scheme: ColorSchemePref::Dark,
        ..Environment::full_cascade()
    };
    let (r_ld, _) = resolve_parent_child(
        ":root { color-scheme: light dark; background-color: Canvas; }",
        NodeFacts::new("html"),
        NodeFacts::new("div"),
        &dark_env,
    );
    assert_eq!(r_ld.computed_value("color"), "rgb(255, 255, 255)");
    assert_eq!(r_ld.computed_value("background-color"), "rgb(18, 18, 18)");

    let (r_norm, _) = resolve_parent_child(
        ":root { color-scheme: normal; background-color: Canvas; }",
        NodeFacts::new("html"),
        NodeFacts::new("div"),
        &dark_env,
    );
    assert_eq!(r_norm.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(
        r_norm.computed_value("background-color"),
        "rgb(255, 255, 255)"
    );

    // Case 6: 父级深色解析出的系统色继承到浅色子元素后保留父级 RGB，不被子级 `light` 重查覆盖。
    let (p_sys, c_sys) = resolve_parent_child(
        ".p { color-scheme: dark; color: CanvasText; background-color: Canvas; }\n\
         .c { color-scheme: light; background-color: inherit; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(p_sys.computed_value("color"), "rgb(255, 255, 255)");
    assert_eq!(p_sys.computed_value("background-color"), "rgb(18, 18, 18)");
    assert_eq!(c_sys.computed_value("color"), "rgb(255, 255, 255)");
    assert_eq!(c_sys.computed_value("background-color"), "rgb(18, 18, 18)");

    // Case 7 & 8: `@property` `<color>` 延迟系统色与 `color-mix(in srgb, Canvas, CanvasText)`。
    let (p_prop, c_prop) = resolve_parent_child(
        "@property --c { syntax: \"<color>\"; inherits: true; initial-value: CanvasText; }\n\
         @property --init { syntax: \"<color>\"; inherits: false; initial-value: CanvasText; }\n\
         .p { color-scheme: dark; --c: CanvasText; background-color: color-mix(in srgb, Canvas, CanvasText); }\n\
         .c { color-scheme: light; }",
        NodeFacts::new("div").with_class("p"),
        NodeFacts::new("div").with_class("c"),
        &env,
    );
    assert_eq!(p_prop.computed_value("--init"), "rgb(0, 0, 0)");
    assert_eq!(p_prop.computed_value("--c"), "rgb(255, 255, 255)");
    assert_eq!(c_prop.computed_value("--c"), "rgb(255, 255, 255)");
    assert_eq!(
        p_prop.computed_value("background-color"),
        "color(srgb 0.535294 0.535294 0.535294)"
    );

    // 自定义宿主系统色板与 `forced-colors: active` 不被默认深色色板覆盖。
    let mut custom_palette = SystemColorPalette::light();
    custom_palette.canvas = ColorRgba::new(12, 34, 56, 255);
    custom_palette.canvas_text = ColorRgba::new(200, 210, 220, 255);
    let custom_env = Environment {
        system_colors: custom_palette,
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let custom_tr = resolve_full_standalone(
        "#e { color-scheme: dark; background-color: Canvas; color: CanvasText; }",
        NodeFacts::new("div").with_id("e"),
        &custom_env,
    );
    assert_eq!(
        custom_tr.computed_value("background-color"),
        "rgb(12, 34, 56)"
    );
    assert_eq!(custom_tr.computed_value("color"), "rgb(200, 210, 220)");
}

#[test]
fn subgrid_auto_fill_cap_canonical_serializations_display_and_text_decoration_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. `subgrid` 最多允许一个 `repeat(auto-fill, ...)`（长手、`grid-template` 与 `grid` 简写）。
    for bad in [
        "(grid-template-columns: subgrid repeat(auto-fill, [a]) repeat(auto-fill, [b]))",
        "(grid-template-rows: subgrid repeat(auto-fill, [a]) [b] repeat(auto-fill, [c]))",
        "(grid-template: subgrid repeat(auto-fill, [a]) repeat(auto-fill, [b]) / 100px)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "`{bad}`"
        );
    }
    for ok in [
        "(grid-template-columns: subgrid repeat(auto-fill, [a] [b]))",
        "(grid-template-columns: subgrid repeat(2, [a]) repeat(2, [b]))",
        "(grid-template-columns: subgrid [x] repeat(auto-fill, [a]) [y] repeat(2, [b]))",
        "(grid-template-columns: subgrid repeat(auto-fill, []))",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(ok),
            Ok(true),
            "`{ok}`"
        );
    }
    let sg_tr = resolve_full_standalone(
        "#e { grid-template-columns: 100px 200px; grid-template-columns: subgrid repeat(auto-fill, [a]) repeat(auto-fill, [b]); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(sg_tr.computed_value("grid-template-columns"), "100px 200px");

    // 2. 规范计算值序列化：`grid-auto-flow`、`scrollbar-gutter`、`scroll-snap-align`、`step-*`、双位置渐变色标及 `ComputedStyle` `Eq`。
    let canon_tr = resolve_full_standalone(
        "#e {\n\
           grid-auto-flow: dense row;\n\
           scrollbar-gutter: both-edges stable;\n\
           scroll-snap-align: start start;\n\
           transition-timing-function: step-start, step-end;\n\
           animation: spin 1s step-start;\n\
           background-image: linear-gradient(red 10% 20%, blue 30% 40%);\n\
         }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(canon_tr.computed_value("grid-auto-flow"), "dense");
    assert_eq!(
        canon_tr.computed_value("scrollbar-gutter"),
        "stable both-edges"
    );
    assert_eq!(canon_tr.computed_value("scroll-snap-align"), "start");
    assert_eq!(
        canon_tr.computed_value("transition-timing-function"),
        "steps(1, start), steps(1)"
    );
    assert_eq!(
        canon_tr.computed_value("animation-timing-function"),
        "steps(1, start)"
    );
    assert_eq!(
        canon_tr.computed_value("background-image"),
        "linear-gradient(rgb(255, 0, 0) 10%, rgb(255, 0, 0) 20%, rgb(0, 0, 255) 30%, rgb(0, 0, 255) 40%)"
    );

    // 双位置渐变色标支持 `currentColor` 动态继承。
    let (p_grad, c_grad) = resolve_parent_child(
        ".p { color: rgb(10, 20, 30); list-style-image: linear-gradient(currentColor 10% 20%, blue); }\n\
         .c { color: rgb(40, 50, 60); }",
        NodeFacts::new("ul").with_class("p"),
        NodeFacts::new("li").with_class("c"),
        &env,
    );
    assert_eq!(
        p_grad.computed_value("list-style-image"),
        "linear-gradient(rgb(10, 20, 30) 10%, rgb(10, 20, 30) 20%, rgb(0, 0, 255))"
    );
    assert_eq!(
        c_grad.computed_value("list-style-image"),
        "linear-gradient(rgb(40, 50, 60) 10%, rgb(40, 50, 60) 20%, rgb(0, 0, 255))"
    );

    // 等价初始值写入后保持与默认 `ComputedStyle` 相等（`none none` == 初始 `none` 等）。
    let eq_init = resolve_full_standalone(
        "#e { scroll-snap-align: none none; scroll-snap-type: none; touch-action: auto; background-size: auto; list-style-type: disc; will-change: auto; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let baseline = resolve_full_standalone("", NodeFacts::new("div").with_id("e"), &env);
    assert_eq!(eq_init.style, baseline.style);
    assert_eq!(eq_init.style.props.scroll_snap_align, None);
    assert_eq!(eq_init.style.props.scroll_snap_type, None);
    assert_eq!(eq_init.style.props.touch_action, None);
    assert_eq!(eq_init.style.paint.background_size, None);
    assert_eq!(eq_init.style.props.list_style_type, None);
    assert_eq!(eq_init.style.effects, None);
    assert_eq!(
        ComputedStyle::initial().layout.grid_auto_flow.as_css_str(),
        "row"
    );
    assert_eq!(super::GridAutoFlowVal::RowDense.as_css_str(), "dense");

    // 3. `display` CSS Display 3 多关键字与 `ruby` 值，及 `CURRENT` 能力分级。
    for (input, expected) in [
        ("flow", "block"),
        ("inline list-item", "inline list-item"),
        ("list-item inline", "inline list-item"),
        ("inline flow list-item", "inline list-item"),
        ("flow-root list-item", "flow-root list-item"),
        ("block flow-root list-item", "flow-root list-item"),
        ("inline flow-root list-item", "inline flow-root list-item"),
        ("ruby", "ruby"),
        ("inline ruby", "ruby"),
        ("block ruby", "block ruby"),
        ("ruby-text", "ruby-text"),
        ("-webkit-box", "flow-root"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ display: flex; display: {input}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("display"), expected, "display `{input}`");
    }
    for bad_display in [
        "(display: flex list-item)",
        "(display: grid list-item)",
        "(display: table list-item)",
        "(display: ruby list-item)",
        "(display: ruby-base)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad_display),
            Ok(false),
            "`{bad_display}`"
        );
    }
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("display: flow"),
        Err(CapabilityError {
            status: CapabilityStatus::Deferred { step: "S02", .. },
            ..
        })
    ));
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("display: inline list-item"),
        Err(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));

    // 4. `text-decoration-line` 与 `text-decoration` 简写中的 `spelling-error` / `grammar-error`。
    for (decl, want_line) in [
        ("text-decoration-line: spelling-error;", "spelling-error"),
        ("text-decoration-line: grammar-error;", "grammar-error"),
        (
            "text-decoration: spelling-error red wavy;",
            "spelling-error",
        ),
        ("text-decoration: grammar-error wavy;", "grammar-error"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            tr.computed_value("text-decoration-line"),
            want_line,
            "`{decl}`"
        );
    }
    for bad_td in [
        "(text-decoration-line: underline spelling-error)",
        "(text-decoration-line: spelling-error grammar-error)",
        "(text-decoration: underline spelling-error)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad_td),
            Ok(false),
            "`{bad_td}`"
        );
    }
    for cur_td in [
        "text-decoration-line: spelling-error",
        "text-decoration: grammar-error red",
    ] {
        assert!(
            matches!(
                CapabilityMatrix::CURRENT.check_inline_style_css(cur_td),
                Err(CapabilityError {
                    status: CapabilityStatus::Deferred { step: "S03", .. },
                    ..
                })
            ),
            "CURRENT must defer `{cur_td}` to S03"
        );
    }
}

#[test]
fn overflow_overlay_style_query_dark_host_timeline_escape_and_empty_line_names() {
    let env = Environment::full_cascade();

    // 1. `overflow: overlay` 作为 `auto` 的遗留别名（含单值、逻辑属性与双值配对规范化）。
    for q in [
        "(overflow: overlay)",
        "(overflow-x: overlay)",
        "(overflow-y: overlay)",
        "(overflow-inline: overlay)",
        "(overflow-block: overlay)",
        "(overflow: visible overlay)",
        "(overflow: clip overlay)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(q),
            Ok(true),
            "supports `{q}`"
        );
    }
    assert!(matches!(
        CapabilityMatrix::CURRENT.check_inline_style_css("overflow: overlay"),
        Err(CapabilityError {
            status: CapabilityStatus::Unsupported { .. },
            ..
        })
    ));

    for (decl, want_x, want_y) in [
        ("overflow: overlay;", "auto", "auto"),
        ("overflow-x: overlay;", "auto", "auto"),
        ("overflow-y: overlay;", "auto", "auto"),
        ("overflow-inline: overlay;", "auto", "auto"),
        ("overflow-block: overlay;", "auto", "auto"),
        ("overflow: overlay hidden;", "auto", "hidden"),
        ("overflow: hidden overlay;", "hidden", "auto"),
        ("overflow: visible overlay;", "auto", "auto"),
        ("overflow: overlay visible;", "auto", "auto"),
        ("overflow: clip overlay;", "clip", "auto"),
        ("overflow: overlay clip;", "auto", "clip"),
        ("overflow: scroll overlay;", "scroll", "auto"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("overflow-x"), want_x, "x `{decl}`");
        assert_eq!(tr.computed_value("overflow-y"), want_y, "y `{decl}`");
    }
    let tr_overlay = resolve_full_standalone(
        "#e { overflow: overlay; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let tr_auto = resolve_full_standalone(
        "#e { overflow: auto; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(tr_overlay.style, tr_auto.style);

    // 2. `@container style()` 在宿主显式配置深色调色板时必须与 `validate_typed_initial` 一致。
    let dark_host_css = r#"
        @property --tc { syntax: "<color>"; inherits: true; initial-value: CanvasText; }
        .box { color-scheme: dark; container-name: c; }
        @container c style(--tc: initial) { .child { z-index: 10; } }
        @container c style(--tc) { .child { opacity: 0.5; } }
        @container c style(--tc: rgb(255, 255, 255)) { .child { order: 7; } }
        @container c style(--tc: rgb(0, 0, 0)) { .child { order: 99; } }
    "#;
    for forced in [ForcedColorsPref::None, ForcedColorsPref::Active] {
        let dark_host_env = Environment {
            color_scheme: ColorSchemePref::Dark,
            forced_colors: forced,
            system_colors: SystemColorPalette::dark(),
            ..Environment::full_cascade()
        };
        let (p_tr, c_tr) = resolve_parent_child(
            dark_host_css,
            NodeFacts::new("div").with_class("box"),
            NodeFacts::new("div").with_class("child"),
            &dark_host_env,
        );
        assert_eq!(p_tr.computed_value("--tc"), "rgb(255, 255, 255)");
        assert_eq!(c_tr.computed_value("z-index"), "10");
        assert_eq!(c_tr.computed_value("opacity"), "1");
        assert_eq!(c_tr.computed_value("order"), "7");
    }
    // 对比默认浅色调色板宿主下的深色容器：`@property initial-value: CanvasText` 仍求值为黑色。
    let (p_light_host, c_light_host) = resolve_parent_child(
        dark_host_css,
        NodeFacts::new("div").with_class("box"),
        NodeFacts::new("div").with_class("child"),
        &env,
    );
    assert_eq!(p_light_host.computed_value("--tc"), "rgb(0, 0, 0)");
    assert_eq!(c_light_host.computed_value("z-index"), "10");
    assert_eq!(c_light_host.computed_value("opacity"), "1");
    assert_eq!(c_light_host.computed_value("order"), "99");

    // 3. `animation-timeline` `<dashed-ident>` 按 CSSOM 转义序列化。
    for (decl, want) in [
        ("animation-timeline: --my\\ timeline;", "--my\\ timeline"),
        (
            "animation-timeline: --a, --my\\ b, scroll(), view();",
            "--a, --my\\ b, scroll(), view()",
        ),
        ("animation-timeline: --\\ ;", "--\\ "),
        ("animation-timeline: --123;", "--123"),
        ("animation-timeline: --a\\!b;", "--a\\!b"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value("animation-timeline"), want, "`{decl}`");
    }

    // 4. 非 `subgrid` 轨道列表省略空 `<line-names>` `[]`，而 `subgrid` 保留 `[]` 占位。
    for (decl, prop, want) in [
        (
            "grid-template-columns: [] 100px;",
            "grid-template-columns",
            "100px",
        ),
        (
            "grid-template-columns: [] 100px [];",
            "grid-template-columns",
            "100px",
        ),
        (
            "grid-template-columns: [a] 100px [] 200px [b];",
            "grid-template-columns",
            "[a] 100px 200px [b]",
        ),
        (
            "grid-template-columns: repeat(2, [] 100px []);",
            "grid-template-columns",
            "repeat(2, 100px)",
        ),
        (
            "grid-template-columns: repeat(auto-fill, [] 100px);",
            "grid-template-columns",
            "repeat(auto-fill, 100px)",
        ),
        (
            "grid-template-columns: [a] repeat(2, [] 100px []) [b];",
            "grid-template-columns",
            "[a] repeat(2, 100px) [b]",
        ),
        (
            "grid-template-columns: [my\\ name] 100px;",
            "grid-template-columns",
            "[my\\ name] 100px",
        ),
        (
            "grid-template-columns: subgrid [] [];",
            "grid-template-columns",
            "subgrid [] []",
        ),
        (
            "grid-template-columns: subgrid [a] [] [b];",
            "grid-template-columns",
            "subgrid [a] [] [b]",
        ),
        (
            "grid-template-columns: subgrid repeat(auto-fill, []);",
            "grid-template-columns",
            "subgrid repeat(auto-fill, [])",
        ),
        (
            "grid-template-columns: subgrid [a] repeat(2, []) [b];",
            "grid-template-columns",
            "subgrid [a] repeat(2, []) [b]",
        ),
        (
            r#"grid-template: [] "a" 100px [] / [] 200px [];"#,
            "grid-template-rows",
            "100px",
        ),
        (
            r#"grid-template: [] "a" 100px [] / [] 200px [];"#,
            "grid-template-columns",
            "200px",
        ),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {decl} }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(tr.computed_value(prop), want, "`{decl}` ({prop})");
    }
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(grid-template-columns: [a] [] 100px)"),
        Ok(false)
    );
}

#[test]
fn computed_style_eq_canonical_initial_values_and_animation_duration_auto() {
    let env = Environment::full_cascade();
    let baseline = resolve_full_standalone("", NodeFacts::new("div").with_id("e"), &env);
    assert!(baseline.style.grid.is_none());
    assert!(baseline.style.effects.is_none());

    // 1. 所有显式 CSS 初始声明（含简写与等价形式）均须与空基线保持结构 `Eq`，且不分配稀疏块。
    let explicit_all = resolve_full_standalone(
        "#e { \
            transform: none; translate: none; scale: none; rotate: none; \
            filter: none; backdrop-filter: none; clip-path: none; \
            mix-blend-mode: normal; transform-origin: center; \
            will-change: auto; transition: all 0s ease 0s; animation: none; \
            grid-template-columns: none; grid-template-rows: none; grid-template-areas: none; \
            grid-auto-columns: auto; grid-auto-rows: auto; \
            grid-column-start: auto; grid-column-end: auto; \
            grid-row-start: auto; grid-row-end: auto; \
            content: normal; object-position: center; word-spacing: 0px; \
        }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert!(explicit_all.style.grid.is_none());
    assert!(explicit_all.style.effects.is_none());
    assert_eq!(explicit_all.style, baseline.style);

    for single in [
        "transform-origin: 50% 50%;",
        "transform-origin: 50% 50% 0px;",
        "animation-duration: auto;",
        "animation-duration: initial;",
        "object-position: 50% 50%;",
        "word-spacing: normal;",
        "word-spacing: 0px;",
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ {single} }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert!(tr.style.effects.is_none(), "effects sparse for `{single}`");
        assert!(tr.style.grid.is_none(), "grid sparse for `{single}`");
        assert_eq!(tr.style, baseline.style, "Eq baseline for `{single}`");
    }

    // 2. 先写入非默认值再 `initial` 重置时，Stage 7 折叠稀疏块回 `None` 并恢复结构 `Eq`。
    let reset_back = resolve_full_standalone(
        "#e { transform: scale(2); grid-template-columns: 1fr; } \
         #e { transform: initial; grid-template-columns: initial; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert!(reset_back.style.effects.is_none());
    assert!(reset_back.style.grid.is_none());
    assert_eq!(reset_back.style, baseline.style);

    // 3. 显式 `animation-duration: 0s` 与初始 `auto` 必须保持可区分，且子元素 `inherit + scroll()` 精确对齐 Chrome 158。
    let explicit_zero = resolve_full_standalone(
        "#e { animation-duration: 0s; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_ne!(explicit_zero.style, baseline.style);
    assert_eq!(explicit_zero.computed_value("animation-duration"), "0s");

    for (parent_decl, child_decl, want_child) in [
        (
            "",
            "animation-duration: inherit; animation-timeline: scroll();",
            "auto",
        ),
        (
            "animation-duration: auto;",
            "animation-duration: inherit; animation-timeline: scroll();",
            "auto",
        ),
        (
            "animation-duration: initial;",
            "animation-duration: inherit; animation-timeline: scroll();",
            "auto",
        ),
        (
            "animation: none;",
            "animation-duration: inherit; animation-timeline: scroll();",
            "auto",
        ),
        (
            "animation-duration: 0s;",
            "animation-duration: inherit; animation-timeline: scroll();",
            "0s",
        ),
        (
            "animation-duration: auto, auto;",
            "animation-duration: inherit; animation-timeline: scroll(), auto;",
            "auto, auto",
        ),
    ] {
        let css = format!(".p {{ {parent_decl} }} .c {{ {child_decl} }}");
        let (_, c_tr) = resolve_parent_child(
            &css,
            NodeFacts::new("div").with_class("p"),
            NodeFacts::new("div").with_class("c"),
            &env,
        );
        assert_eq!(
            c_tr.computed_value("animation-duration"),
            want_child,
            "parent `{parent_decl}` -> child `{child_decl}`"
        );
    }
}

#[test]
fn root_color_inherit_unset_current_color_and_border_width_medium_parity() {
    let env_light = Environment::full_cascade();
    let env_dark = Environment {
        color_scheme: ColorSchemePref::Dark,
        ..Environment::full_cascade()
    };

    // 1. 根元素 `:root` 在 `color-scheme: dark` 下的 `initial`/`inherit`/`unset`/`currentColor`/`revert`/`all` 矩阵。
    for (css, env, want_color, want_border) in [
        (
            ":root { color-scheme: dark; }",
            &env_light,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { color-scheme: dark; color: initial; }",
            &env_light,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { color-scheme: dark; color: inherit; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: dark; color: unset; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: dark; color: currentColor; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: dark; color: color-mix(in srgb, currentColor 50%, red); }",
            &env_light,
            "color(srgb 0.5 0 0)",
            "color(srgb 0.5 0 0)",
        ),
        (
            ":root { color-scheme: dark; color: revert; }",
            &env_light,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { color-scheme: dark; color: revert-layer; }",
            &env_light,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { all: initial; color-scheme: dark; }",
            &env_light,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { all: inherit; color-scheme: dark; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { all: unset; color-scheme: dark; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: dark; all: initial; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: light dark; color: initial; }",
            &env_dark,
            "rgb(255, 255, 255)",
            "rgb(255, 255, 255)",
        ),
        (
            ":root { color-scheme: light dark; color: inherit; }",
            &env_dark,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: light dark; color: unset; }",
            &env_dark,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
        (
            ":root { color-scheme: light dark; color: initial; }",
            &env_light,
            "rgb(0, 0, 0)",
            "rgb(0, 0, 0)",
        ),
    ] {
        let root_node = NodeFacts::new("html").with_states(super::PseudoStateFlags::ROOT);
        let tr = resolve_full_standalone(css, root_node, env);
        assert_eq!(tr.computed_value("color"), want_color, "color `{css}`");
        assert_eq!(
            tr.computed_value("border-top-color"),
            want_border,
            "border-top-color `{css}`"
        );
        assert_eq!(
            tr.computed_value("outline-color"),
            want_border,
            "outline-color `{css}`"
        );
        assert_eq!(
            tr.computed_value("caret-color"),
            want_border,
            "caret-color `{css}`"
        );
        assert_eq!(
            tr.computed_value("text-decoration-color"),
            want_border,
            "text-decoration-color `{css}`"
        );
    }

    // 2. 初始 `border-width: medium`(3px) 仅在 `border-style: none|hidden` 时归零，且 `inherit` 对齐 Chrome 158。
    let tr_solid = resolve_full_standalone(
        ".x { border-style: solid; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    for side in [
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
    ] {
        assert_eq!(tr_solid.computed_value(side), "3px", "solid {side}");
    }

    let tr_top_solid = resolve_full_standalone(
        ".x { border-top-style: solid; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    assert_eq!(tr_top_solid.computed_value("border-top-width"), "3px");
    assert_eq!(tr_top_solid.computed_value("border-right-width"), "0px");
    assert_eq!(tr_top_solid.computed_value("border-bottom-width"), "0px");
    assert_eq!(tr_top_solid.computed_value("border-left-width"), "0px");

    for decl in [
        "border-style: solid; border-width: initial;",
        "border-style: solid; border-width: unset;",
        "border-style: solid; border-width: revert;",
        "border-style: solid; border-width: var(--missing);",
    ] {
        let tr = resolve_full_standalone(
            &format!(".x {{ {decl} }}"),
            NodeFacts::new("div").with_class("x"),
            &env_light,
        );
        assert_eq!(tr.computed_value("border-top-width"), "3px", "`{decl}`");
    }

    for decl in [
        "border-style: none; border-width: 5px;",
        "border-style: hidden; border-width: 5px;",
    ] {
        let tr = resolve_full_standalone(
            &format!(".x {{ {decl} }}"),
            NodeFacts::new("div").with_class("x"),
            &env_light,
        );
        assert_eq!(tr.computed_value("border-top-width"), "0px", "`{decl}`");
    }

    // 父子 `border-width: inherit` 矩阵（对齐 Chrome 158）。
    for (p_decl, c_decl, want_p, want_c) in [
        (
            "border-style: none; border-width: 5px;",
            "border-style: solid; border-width: inherit;",
            "0px",
            "5px",
        ),
        (
            "border-style: hidden; border-width: 5px;",
            "border-style: solid; border-width: inherit;",
            "0px",
            "5px",
        ),
        (
            "border-style: none;",
            "border-style: solid; border-width: inherit;",
            "0px",
            "3px",
        ),
        (
            "border-width: 0px;",
            "border-style: solid; border-width: inherit;",
            "0px",
            "0px",
        ),
        (
            "border-style: solid; border-width: 5px;",
            "border-style: none; border-width: inherit;",
            "5px",
            "0px",
        ),
        (
            "border-style: solid; border-width: 5px;",
            "border-style: solid; border-width: inherit;",
            "5px",
            "5px",
        ),
    ] {
        let css = format!(".p {{ {p_decl} }} .c {{ {c_decl} }}");
        let (p_tr, c_tr) = resolve_parent_child(
            &css,
            NodeFacts::new("div").with_class("p"),
            NodeFacts::new("div").with_class("c"),
            &env_light,
        );
        assert_eq!(
            p_tr.computed_value("border-top-width"),
            want_p,
            "parent `{p_decl}`"
        );
        assert_eq!(
            c_tr.computed_value("border-top-width"),
            want_c,
            "child `{p_decl}` -> `{c_decl}`"
        );
    }

    // `ComputedStyle` 结构 `Eq` 与兄弟 `outline-width`（不被 `outline-style: none` 归零）回归。
    let base = resolve_full_standalone("", NodeFacts::new("div").with_class("x"), &env_light);
    let bw_med = resolve_full_standalone(
        ".x { border-width: medium; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    let bw_3 = resolve_full_standalone(
        ".x { border-width: 3px; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    let solid_med = resolve_full_standalone(
        ".x { border-style: solid; border-width: medium; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    assert_eq!(base.style, bw_med.style);
    assert_eq!(base.style, bw_3.style);
    assert_eq!(tr_solid.style, solid_med.style);
    assert_eq!(
        base.style.layout.border_width,
        ComputedStyle::initial().layout.border_width
    );

    let tr_outline = resolve_full_standalone(
        ".x { outline-style: none; outline-width: 5px; }",
        NodeFacts::new("div").with_class("x"),
        &env_light,
    );
    assert_eq!(tr_outline.computed_value("outline-width"), "5px");
    assert_eq!(base.computed_value("outline-width"), "3px");
}

#[test]
fn container_style_attr_cycle_key_case_matches_chrome_158() {
    let env = Environment::full_cascade();

    // 1. 直接大小写不同环：`data-a="attr(DATA-A type(*), red)"`，`--x` 与 `@container style()` 均按原始属性名判定环并求值为 `red`。
    let css_direct = r#"
        #p { container-type: normal; --x: attr(data-a type(*), blue); }
        @container style(--x: attr(data-a type(*), blue)) { #c { color: green; } }
        @container style(--x: red) { #c { z-index: 10; } }
        @container style(--x: blue) { #c { order: 99; } }
    "#;
    let (p1, c1) = resolve_parent_child(
        css_direct,
        NodeFacts::new("div")
            .with_id("p")
            .with_attr("data-a", "attr(DATA-A type(*), red)"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(p1.computed_value("--x"), "red");
    assert_eq!(c1.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(c1.computed_value("z-index"), "10");
    assert_eq!(c1.computed_value("order"), "0");

    // 2. 大写入口对比：`--x: attr(DATA-A ...)` 求值为 `red`，而查询 `attr(data-a ...)` 立即命中 `"data-a"` 环得 `blue`（不匹配）。
    let css_upper = r#"
        #p { container-type: normal; --x: attr(DATA-A type(*), blue); }
        @container style(--x: attr(data-a type(*), blue)) { #c { color: green; } }
    "#;
    let (p2, c2) = resolve_parent_child(
        css_upper,
        NodeFacts::new("div")
            .with_id("p")
            .with_attr("data-a", "attr(data-a type(*), red)"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(p2.computed_value("--x"), "red");
    assert_eq!(c2.computed_value("color"), "rgb(0, 0, 0)");

    // 3. 互相引用环：`data-a -> data-b -> DATA-A -> data-b` 在 `data-b` 成环回退 `yellow`，查询与 `--x` 一致匹配。
    let css_mutual = r#"
        #p { container-type: normal; --x: attr(data-a type(*), blue); }
        @container style(--x: attr(data-a type(*), blue)) { #c { color: green; } }
        @container style(--x: attr(DATA-A type(*), blue)) { #c { order: 77; } }
    "#;
    let (p3, c3) = resolve_parent_child(
        css_mutual,
        NodeFacts::new("div")
            .with_id("p")
            .with_attr("data-a", "attr(data-b type(*), yellow)")
            .with_attr("data-b", "attr(DATA-A type(*), red)"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(p3.computed_value("--x"), "yellow");
    assert_eq!(c3.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(c3.computed_value("order"), "0");

    // 4. 精确同大小写自环与内层回退重入外层环：两侧均回退外层 `blue` 并匹配。
    for attr_val in [
        "attr(data-a type(*), red)",
        "attr(DATA-A type(*), attr(data-a type(*), orange))",
    ] {
        let (p4, c4) = resolve_parent_child(
            css_direct,
            NodeFacts::new("div")
                .with_id("p")
                .with_attr("data-a", attr_val),
            NodeFacts::new("div").with_id("c"),
            &env,
        );
        assert_eq!(p4.computed_value("--x"), "blue", "`{attr_val}`");
        assert_eq!(c4.computed_value("color"), "rgb(0, 128, 0)", "`{attr_val}`");
        assert_eq!(c4.computed_value("order"), "99", "`{attr_val}`");
    }
}

#[test]
fn background_and_mask_layer_list_normalization_inheritance_and_eq_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. 双图层默认扩展（含 `none, none`）：8 个 `background-*` 与 7 个 `mask-*` 子属性均按图层数扩展。
    for bg_img in ["url(a.png), linear-gradient(red, blue)", "none, none"] {
        let tr = resolve_full_standalone(
            &format!("#a {{ background-image: {bg_img}; }}"),
            NodeFacts::new("div").with_id("a"),
            &env,
        );
        for (prop, want) in [
            ("background-blend-mode", "normal, normal"),
            ("background-repeat", "repeat, repeat"),
            ("background-size", "auto, auto"),
            ("background-position-x", "0%, 0%"),
            ("background-position-y", "0%, 0%"),
            ("background-origin", "padding-box, padding-box"),
            ("background-clip", "border-box, border-box"),
            ("background-attachment", "scroll, scroll"),
        ] {
            assert_eq!(tr.computed_value(prop), want, "`{bg_img}` -> {prop}");
        }
    }
    for mask_img in ["url(a.svg), linear-gradient(red, blue)", "none, none"] {
        let tr = resolve_full_standalone(
            &format!("#a {{ mask-image: {mask_img}; mask-type: alpha; }}"),
            NodeFacts::new("div").with_id("a"),
            &env,
        );
        for (prop, want) in [
            ("mask-repeat", "repeat, repeat"),
            ("mask-size", "auto, auto"),
            ("mask-position", "0% 0%, 0% 0%"),
            ("mask-origin", "border-box, border-box"),
            ("mask-clip", "border-box, border-box"),
            ("mask-composite", "add, add"),
            ("mask-mode", "match-source, match-source"),
            ("mask-type", "alpha"),
        ] {
            assert_eq!(tr.computed_value(prop), want, "`{mask_img}` -> {prop}");
        }
    }

    // 2. 循环扩展（`N=3, M=2`）与超长截断（`N=1` 与 `N=2`），以及函数/引号内部逗号词法保护。
    let tr_cyclic = resolve_full_standalone(
        "#a { \
            background-image: url(a.png), url(b.png), url(c.png); \
            background-blend-mode: multiply, screen; \
            background-repeat: no-repeat, repeat-x; \
            background-size: clamp(1px, 2%, 3px) auto, cover; \
            background-position-x: min(50%, 5px), 10px; \
            mask-image: url(a.svg), url(b.svg), url(c.svg); \
            mask-composite: subtract, intersect; \
         }",
        NodeFacts::new("div").with_id("a"),
        &env,
    );
    assert_eq!(
        tr_cyclic.computed_value("background-blend-mode"),
        "multiply, screen, multiply"
    );
    assert_eq!(
        tr_cyclic.computed_value("background-repeat"),
        "no-repeat, repeat-x, no-repeat"
    );
    assert_eq!(
        tr_cyclic.computed_value("background-size"),
        "clamp(1px, 2%, 3px) auto, cover, clamp(1px, 2%, 3px) auto"
    );
    assert_eq!(
        tr_cyclic.computed_value("background-position-x"),
        "min(50%, 5px), 10px, min(50%, 5px)"
    );
    assert_eq!(
        tr_cyclic.computed_value("mask-composite"),
        "subtract, intersect, subtract"
    );

    let tr_inner_comma = resolve_full_standalone(
        r#"#a { background-image: url("a,b.png"); background-blend-mode: multiply, screen; }"#,
        NodeFacts::new("div").with_id("a"),
        &env,
    );
    assert_eq!(
        tr_inner_comma.computed_value("background-blend-mode"),
        "multiply"
    );

    let tr_imageset = resolve_full_standalone(
        r#"#a { background-image: image-set(url("a.png") 1x, url("b.png") 2x); background-repeat: no-repeat, repeat; }"#,
        NodeFacts::new("div").with_id("a"),
        &env,
    );
    assert_eq!(tr_imageset.computed_value("background-repeat"), "no-repeat");

    // 3. `inherit` 精确对齐 Chrome 158：父级超长截断后继承 + 不可整除周期（`N=3, M=2 -> child N=4` vs `M=3`）。
    let (p_trunc, c_trunc) = resolve_parent_child(
        "#p { background-image: url(a.png); background-blend-mode: multiply, screen; background-size: 10px, 20px; mask-repeat: no-repeat, space; } \
         #c { background-image: url(a.png), url(b.png); background-blend-mode: inherit; background-size: inherit; mask-image: url(a.svg), url(b.svg); mask-repeat: inherit; }",
        NodeFacts::new("div").with_id("p"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(p_trunc.computed_value("background-blend-mode"), "multiply");
    assert_eq!(
        c_trunc.computed_value("background-blend-mode"),
        "multiply, multiply"
    );
    assert_eq!(
        c_trunc.computed_value("background-size"),
        "10px auto, 10px auto"
    );
    assert_eq!(
        c_trunc.computed_value("mask-repeat"),
        "no-repeat, no-repeat"
    );

    let (_, c_period2) = resolve_parent_child(
        "#p { background-image: url(a), url(b), url(c); background-repeat: no-repeat, space; background-size: 10px, 20px; mask-image: url(a), url(b), url(c); mask-repeat: no-repeat, space; } \
         #c { background-image: url(a), url(b), url(c), url(d); background-repeat: inherit; background-size: inherit; mask-image: url(a), url(b), url(c), url(d); mask-repeat: inherit; }",
        NodeFacts::new("div").with_id("p"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(
        c_period2.computed_value("background-repeat"),
        "no-repeat, space, no-repeat, space"
    );
    assert_eq!(
        c_period2.computed_value("background-size"),
        "10px auto, 20px auto, 10px auto, 20px auto"
    );
    assert_eq!(
        c_period2.computed_value("mask-repeat"),
        "no-repeat, space, no-repeat, space"
    );

    let (_, c_period3) = resolve_parent_child(
        "#p { background-image: url(a), url(b), url(c); background-repeat: no-repeat, space, no-repeat; mask-image: url(a), url(b), url(c); mask-repeat: no-repeat, space, no-repeat; } \
         #c { background-image: url(a), url(b), url(c), url(d); background-repeat: inherit; mask-image: url(a), url(b), url(c), url(d); mask-repeat: inherit; }",
        NodeFacts::new("div").with_id("p"),
        NodeFacts::new("div").with_id("c"),
        &env,
    );
    assert_eq!(
        c_period3.computed_value("background-repeat"),
        "no-repeat, space, no-repeat, no-repeat"
    );
    assert_eq!(
        c_period3.computed_value("mask-repeat"),
        "no-repeat, space, no-repeat, no-repeat"
    );

    // 4. `ComputedStyle` 结构 `Eq` 不变量（含 `forced-colors` 折叠渐变与非图层兄弟隔离）。
    let a1 = resolve_full_standalone(
        "#e { background-image: url(a.png); background-blend-mode: multiply, screen; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let b1 = resolve_full_standalone(
        "#e { background-image: url(a.png); background-blend-mode: multiply; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(a1.style, b1.style);

    let a2 = resolve_full_standalone(
        "#e { background-image: url(a.png), linear-gradient(red, blue); background-blend-mode: multiply; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let b2 = resolve_full_standalone(
        "#e { background-image: url(a.png), linear-gradient(red, blue); background-blend-mode: multiply, multiply; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(a2.style, b2.style);

    let a3 = resolve_full_standalone(
        "#e { background-image: url(a.png); background-blend-mode: normal, normal; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let b3 = resolve_full_standalone(
        "#e { background-image: url(a.png); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(a3.style, b3.style);

    let a4 = resolve_full_standalone(
        "#e { background-image: url(a.png), url(b.png); background-size: auto; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    let b4 = resolve_full_standalone(
        "#e { background-image: url(a.png), url(b.png); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(a4.style, b4.style);

    // `forced-colors: active` 将纯渐变双图层折叠为 `none` 后，背景子属性随之归一化回单图层。
    let forced_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let tr_forced = resolve_full_standalone(
        "#e { background-image: linear-gradient(red, blue), linear-gradient(green, yellow); background-blend-mode: multiply, screen; }",
        NodeFacts::new("div").with_id("e"),
        &forced_env,
    );
    assert_eq!(tr_forced.computed_value("background-image"), "none");
    assert_eq!(
        tr_forced.computed_value("background-blend-mode"),
        "multiply"
    );

    // 负向保护：`transition-*` 与 `animation-*` 绝不按 `transition-property`/`animation-name` 截断或扩展。
    let tr_ta = resolve_full_standalone(
        "#e { transition-property: opacity, transform; transition-duration: 1s; animation-name: a, b; animation-duration: 2s; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(tr_ta.computed_value("transition-duration"), "1s");
    assert_eq!(tr_ta.computed_value("transition-timing-function"), "ease");
    assert_eq!(tr_ta.computed_value("animation-duration"), "2s");
    assert_eq!(tr_ta.computed_value("animation-timing-function"), "ease");

    // DoS 字节预算防线：大量 `none` 图层乘大计算项必须在分配前快速失败并返回 `EvalDepthExceeded`。
    let many_layers = std::iter::repeat_n("none", 4_000)
        .collect::<Vec<_>>()
        .join(",");
    let long_min = format!(
        "min({})",
        (1..=30)
            .map(|i| format!("{i}px + {i}%"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let dos_css =
        format!("#e {{ background-image: {many_layers}; background-position-x: {long_min}; }}");
    let sheet = CompiledSheet::parse_css(&dos_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let res = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_id("e")),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert!(matches!(
        res,
        Err(super::ResolveError::EvalDepthExceeded { .. })
    ));
}
