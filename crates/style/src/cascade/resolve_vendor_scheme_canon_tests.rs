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
