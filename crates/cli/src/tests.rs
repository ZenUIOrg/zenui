//! `zenui-cli` 单源注册表转换器、桌面适配规则、5 套风格预设无头求值与拷贝模式单元测试。

use std::fs;
use std::path::{Path, PathBuf};

use crate::add::{AddOptions, add_components, format_cargo_dependency_hint, load_style_map};
use crate::manifest::RegistryManifest;
use crate::style_map::{AdaptRules, StyleMap};
use crate::transform::{collect_template_hooks, expand_for_copy_in, expand_for_shadcn_crate};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn registry_dir() -> PathBuf {
    repo_root().join("registry")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "zenui-cli-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn adapt_rules_rewrite_upstream_selectors_and_physical_rtl_prefixes_deterministically() {
    let adapt = AdaptRules::load(&registry_dir().join("styles/zenui-adapt.toml")).expect("adapt");
    assert_eq!(
        adapt.adapt_token("[&_svg]:pointer-events-none"),
        "[&_icon]:pointer-events-none"
    );
    assert_eq!(
        adapt.adapt_token("[&_svg:not([class*='size-'])]:size-4"),
        "[&_icon:not([class*='size-'])]:size-4"
    );
    assert_eq!(
        adapt.adapt_token("has-[>img:first-child]:pt-0"),
        "has-[>image:first-child]:pt-0"
    );
    assert_eq!(
        adapt.adapt_token("[&_input]:outline-none"),
        "[&_text-input]:outline-none"
    );
    // 属性选择器与普通工具类中的 `input` 绝不被误伤
    assert_eq!(adapt.adapt_token("border-input"), "border-input");
    assert_eq!(
        adapt.adapt_token("has-[[data-slot=input-group-control]:focus-visible]:ring-focus"),
        "has-[[data-slot=input-group-control]:focus-visible]:ring-focus"
    );
    assert_eq!(adapt.adapt_token("pl-2.5"), "ps-2.5");
    assert_eq!(adapt.adapt_token("sm:pr-4"), "sm:pe-4");
    assert_eq!(adapt.adapt_token("-ml-1"), "-ms-1");
    assert_eq!(adapt.adapt_token("rounded-l-md"), "rounded-s-md");
}

#[test]
fn registry_manifest_and_all_five_styles_cover_exact_hook_set_and_match_shadcn_crate_byte_for_byte()
{
    let reg = registry_dir();
    let manifest = RegistryManifest::load(&reg).expect("load manifest");
    assert_eq!(manifest.components.len(), 27);
    assert_eq!(
        manifest.styles,
        vec!["nova", "vega", "maia", "lyra", "mira"]
    );

    let expected_hooks = manifest.all_hooks();
    assert_eq!(expected_hooks.len(), 151);

    let shadcn_src = repo_root().join("crates/shadcn/src");
    let nova = load_style_map(&manifest, &reg, "nova").expect("load nova");

    for comp in &manifest.components {
        let tpl = fs::read_to_string(reg.join(&comp.file)).expect("read template");
        let tpl_hooks = collect_template_hooks(&tpl);
        let manifest_hooks: std::collections::BTreeSet<String> =
            comp.hooks.iter().cloned().collect();
        assert_eq!(
            tpl_hooks, manifest_hooks,
            "manifest hooks drifted for {}",
            comp.name
        );

        let expanded = expand_for_shadcn_crate(&tpl, &nova).expect("expand nova");
        let actual = fs::read_to_string(shadcn_src.join(format!("{}.rs", comp.module)))
            .expect("read shadcn crate file")
            .replace("\r\n", "\n");
        assert_eq!(
            expanded, actual,
            "crates/shadcn/src/{}.rs drifted from registry/components/{}.rs + style-nova.css",
            comp.module, comp.module
        );
    }

    for style in &manifest.styles {
        let map = load_style_map(&manifest, &reg, style).expect("load style");
        let defined: std::collections::BTreeSet<String> = map.hooks.keys().cloned().collect();
        assert_eq!(
            defined, expected_hooks,
            "style-{style}.css hook set must match template hooks exactly"
        );
    }
}

#[test]
fn five_style_presets_produce_distinct_structural_classes_for_button_and_card() {
    let reg = registry_dir();
    let manifest = RegistryManifest::load(&reg).expect("manifest");
    let nova = load_style_map(&manifest, &reg, "nova").expect("nova");
    let vega = load_style_map(&manifest, &reg, "vega").expect("vega");
    let maia = load_style_map(&manifest, &reg, "maia").expect("maia");
    let lyra = load_style_map(&manifest, &reg, "lyra").expect("lyra");
    let mira = load_style_map(&manifest, &reg, "mira").expect("mira");

    assert!(nova.get("cn-button").unwrap().contains("rounded-control"));
    assert!(vega.get("cn-button").unwrap().contains("rounded-md"));
    assert!(vega.get("cn-button-size-default").unwrap().contains("h-9"));
    assert!(maia.get("cn-button").unwrap().contains("rounded-full"));
    assert!(maia.get("cn-card").unwrap().contains("rounded-4xl"));
    assert!(lyra.get("cn-button").unwrap().contains("rounded-none"));
    assert!(lyra.get("cn-card").unwrap().contains("rounded-none"));
    assert!(mira.get("cn-button-size-default").unwrap().contains("h-7"));
}

#[cfg(feature = "validate-css")]
#[test]
fn all_five_style_presets_validate_and_resolve_cleanly_under_current_matrix() {
    let reg = registry_dir();
    let manifest = RegistryManifest::load(&reg).expect("manifest");
    for style in &manifest.styles {
        let map = load_style_map(&manifest, &reg, style).expect("load style");
        let count = crate::validate::validate_and_resolve_all(&map)
            .unwrap_or_else(|err| panic!("style-{style}.css validation failed:\n{err}"));
        assert_eq!(
            count, 151,
            "all 151 hooks must resolve in style-{style}.css"
        );
    }
}

#[test]
fn add_components_resolves_closure_rewrites_facade_paths_and_respects_overwrite_guard() {
    let reg = registry_dir();
    let tmp = TempDirGuard::new("add-closure");

    // 1. 纯结构 Card：零 ui-* 特性，零 zenui::ui 引用
    let card_dir = tmp.0.join("card_only");
    let card_report = add_components(&AddOptions {
        registry_dir: reg.clone(),
        out_dir: card_dir.clone(),
        style: "lyra".to_owned(),
        components: vec!["card".to_owned()],
        dry_run: false,
        overwrite: false,
        validate_css: cfg!(feature = "validate-css"),
    })
    .expect("add card");
    assert_eq!(card_report.resolved_components, vec!["card"]);
    assert!(card_report.ui_features.is_empty());
    assert!(
        format_cargo_dependency_hint(&card_report.ui_features).contains("default-features = false")
    );
    let card_src = fs::read_to_string(card_dir.join("card.rs")).expect("card.rs");
    assert!(!card_src.contains("zenui_ui"));
    assert!(!card_src.contains("zenui_runtime"));
    assert!(!card_src.contains("zenui_macro"));
    assert!(!card_src.contains("root = ::zenui_runtime"));
    assert!(!card_src.contains("mod tests"));
    assert!(card_src.contains("rounded-none"));
    assert!(card_src.contains("use zenui::{component, recipe, view};"));

    // 2. 复合 InputGroup：按拓扑序展开 button/input/textarea/input-group，仅需 ui-button + ui-input
    let ig_dir = tmp.0.join("input_group");
    let ig_report = add_components(&AddOptions {
        registry_dir: reg.clone(),
        out_dir: ig_dir.clone(),
        style: "maia".to_owned(),
        components: vec!["input_group".to_owned()],
        dry_run: false,
        overwrite: false,
        validate_css: cfg!(feature = "validate-css"),
    })
    .expect("add input_group");
    assert_eq!(
        ig_report.resolved_components,
        vec!["button", "input", "textarea", "input-group"]
    );
    assert_eq!(ig_report.ui_features, vec!["ui-button", "ui-input"]);
    let ig_src = fs::read_to_string(ig_dir.join("input_group.rs")).expect("input_group.rs");
    assert!(ig_src.contains("use super::button::"));
    assert!(ig_src.contains("use super::input::input_recipe;"));
    assert!(ig_src.contains("use super::textarea::textarea_recipe;"));
    assert!(ig_src.contains("use zenui::ui::"));
    assert!(!ig_src.contains("zenui_ui::"));
    assert!(!ig_src.contains("zenui_shadcn"));
    let mod_src = fs::read_to_string(ig_dir.join("mod.rs")).expect("mod.rs");
    for m in ["button", "input", "textarea", "input_group"] {
        assert!(
            mod_src.contains(&format!("pub mod {m};")),
            "missing {m} in mod.rs"
        );
    }

    // 3. 防覆盖保护：修改 button.rs 后再次运行（overwrite=false）应跳过并保留用户修改
    let btn_path = ig_dir.join("button.rs");
    fs::write(&btn_path, "// user custom edit\n").expect("custom edit");
    let second = add_components(&AddOptions {
        registry_dir: reg.clone(),
        out_dir: ig_dir.clone(),
        style: "mira".to_owned(),
        components: vec!["button".to_owned()],
        dry_run: false,
        overwrite: false,
        validate_css: cfg!(feature = "validate-css"),
    })
    .expect("second add");
    assert_eq!(second.skipped_files, vec![btn_path.clone()]);
    assert_eq!(
        fs::read_to_string(&btn_path).expect("read preserved"),
        "// user custom edit\n"
    );

    // 4. 自定义 .css 覆写 + 桌面适配规则（svg->icon、pl->ps）
    let custom_css = tmp.0.join("brand.css");
    fs::write(
        &custom_css,
        ".cn-badge {\n  @apply flex w-fit items-center pl-2 [&_svg]:size-3 rounded-md;\n}\n",
    )
    .expect("write custom css");
    let custom_dir = tmp.0.join("custom_out");
    let custom_report = add_components(&AddOptions {
        registry_dir: reg.clone(),
        out_dir: custom_dir.clone(),
        style: custom_css.to_string_lossy().into_owned(),
        components: vec!["badge".to_owned()],
        dry_run: false,
        overwrite: false,
        validate_css: cfg!(feature = "validate-css"),
    })
    .expect("add with custom css");
    assert_eq!(custom_report.style_name, "brand");
    let badge_src = fs::read_to_string(custom_dir.join("badge.rs")).expect("badge.rs");
    assert!(badge_src.contains("ps-2"));
    assert!(badge_src.contains("[&_icon]:size-3"));
    assert!(!badge_src.contains("[&_svg]"));

    // 5. 不受 CURRENT 支持的自定义 CSS（例如 inline-flex）必须在写入前闭默认拒绝
    #[cfg(feature = "validate-css")]
    {
        let bad_css = tmp.0.join("unsupported.css");
        fs::write(&bad_css, ".cn-badge {\n  @apply inline-flex;\n}\n").expect("write bad css");
        let err = add_components(&AddOptions {
            registry_dir: reg,
            out_dir: tmp.0.join("bad_out"),
            style: bad_css.to_string_lossy().into_owned(),
            components: vec!["badge".to_owned()],
            dry_run: false,
            overwrite: false,
            validate_css: true,
        })
        .expect_err("unsupported inline-flex must fail closed");
        assert!(err.contains("inline-flex"), "{err}");
    }
}

#[test]
fn missing_cn_hook_and_malformed_css_fail_closed() {
    let adapt = AdaptRules::default();
    let empty_map = StyleMap::parse("empty", "", &adapt).expect("empty map");
    let err = expand_for_copy_in(
        "fn f() -> &'static Sheet { recipe!(root = ::zenui_runtime; \"cn-button\") }",
        &empty_map,
        &[],
    )
    .expect_err("missing hook must fail closed");
    assert!(err.contains(".cn-button"), "{err}");

    let bad_css = StyleMap::parse("bad", ".not-cn { @apply flex; }", &adapt)
        .expect_err("non-cn selector must be rejected");
    assert!(bad_css.contains(".cn-"), "{bad_css}");

    // 引号与方括号内的 `;` 不截断 @apply 语句
    let quoted_map = StyleMap::parse(
        "quoted",
        ".cn-sep { @apply before:content-['a;b'] flex; }",
        &adapt,
    )
    .expect("quoted semicolon in @apply");
    assert_eq!(
        quoted_map.get("cn-sep"),
        Some("before:content-['a;b'] flex")
    );

    // 字符字面量 `'"'`、原始字符串与嵌套块注释不破坏后续 recipe! 展开
    let tricky_src = concat!(
        "const Q: char = '\"';\n",
        "const RAW: &str = r#\"recipe!(root = ::zenui_runtime; \"cn-fake\")\"#;\n",
        "/* outer /* inner \" */ */\n",
        "fn ok() -> &'static Sheet { recipe!(root = ::zenui_runtime; \"cn-sep\") }\n",
    );
    let expanded = expand_for_copy_in(tricky_src, &quoted_map, &[]).expect("tricky expand");
    assert!(
        expanded.contains("recipe!(\"before:content-['a;b'] flex\")"),
        "{expanded}"
    );
    assert!(
        expanded.contains("cn-fake"),
        "raw string must stay untouched: {expanded}"
    );
}

#[test]
fn style_map_and_adapt_handle_descendant_combinators_quotes_comments_and_non_selector_brackets() {
    let adapt = AdaptRules::load(&registry_dir().join("styles/zenui-adapt.toml")).expect("adapt");

    // 1. `_` 后代组合符不吞噬标签名
    assert_eq!(
        adapt.adapt_token("[&_svg_path]:fill-current"),
        "[&_icon_path]:fill-current"
    );
    assert_eq!(
        adapt.adapt_token("[&_input_+_label]:ps-2"),
        "[&_text-input_+_label]:ps-2"
    );
    assert_eq!(
        adapt.adapt_token("group-[&_svg_path]/card:fill-current"),
        "group-[&_icon_path]/card:fill-current"
    );
    assert_eq!(adapt.adapt_token("[&:has(>svg)]:p-2"), "[&:has(>icon)]:p-2");

    // 2. 属性变体、引号内容与工具类任意值绝不被误改
    assert_eq!(
        adapt.adapt_token("data-[input]:bg-red-500"),
        "data-[input]:bg-red-500"
    );
    assert_eq!(
        adapt.adapt_token("group-data-[input]:border-ring"),
        "group-data-[input]:border-ring"
    );
    assert_eq!(adapt.adapt_token("bg-[url(img.png)]"), "bg-[url(img.png)]");
    assert_eq!(
        adapt.adapt_token("before:content-['a>svg:b']"),
        "before:content-['a>svg:b']"
    );
    assert_eq!(
        adapt.adapt_token("[&[data-x=\"a>svg:b\"]]:z-10"),
        "[&[data-x=\"a>svg:b\"]]:z-10"
    );
    assert_eq!(
        adapt.adapt_token("[&_svg]:has-[>img]:bg-[url(img.png)]"),
        "[&_icon]:has-[>image]:bg-[url(img.png)]"
    );

    // 3. CSS 引号内的 `/*` 与 `/*...*/` 不被误识别为块注释，且反斜杠转义引号被正确保留
    let parsed = StyleMap::parse(
        "comments-in-quotes",
        concat!(
            "/* real comment */\n",
            ".cn-q {\n",
            "  @apply before:content-['a/*b'] before:content-[\"c/*d*/e\"] data-[foo=bar\\\"baz]:p-4 flex;\n",
            "}\n",
        ),
        &adapt,
    )
    .expect("quotes with /* and escaped quotes must parse");
    assert_eq!(
        parsed.get("cn-q"),
        Some("before:content-['a/*b'] before:content-[\"c/*d*/e\"] data-[foo=bar\\\"baz]:p-4 flex")
    );
}

#[test]
fn transform_escapes_rust_literals_survives_unicode_and_strips_multiline_cfg_tests() {
    let adapt = AdaptRules::default();
    let css = concat!(
        ".cn-esc {\n",
        "  @apply flex before:content-[\"x\"] [&[data-state=\"open\"]]:bg-primary [[data-x=\\&]]:z-10 data-[foo=bar\\\"baz]:p-4;\n",
        "}\n",
    );
    let map = StyleMap::parse("esc", css, &adapt).expect("parse esc css");

    #[cfg(feature = "validate-css")]
    {
        let mut subset = std::collections::BTreeSet::new();
        subset.insert("cn-esc".to_owned());
        crate::validate::validate_style_subset(&map, &subset)
            .expect("escaped candidates must pass CURRENT validation");
    }

    // Unicode 标识符 + 转义单引号 `'\''` 紧邻 `'"'` + malformed `recipe!(root_id; "cn-fake")` + 多行 `#[cfg(all(...))]` + 中间 `#[allow(...)]`
    let template = concat!(
        "pub fn demo(s: &str) -> &'static Sheet {\n",
        "    let 标签 = 1;\n",
        "    let _ = (标签, ['\\\'', '\"'], s.replace('\\\'','\"'));\n",
        "    let _ = recipe!(root_id; \"cn-fake\");\n",
        "    recipe!(root = ::zenui_runtime; \"cn-esc\")\n",
        "}\n",
        "\n",
        "#[cfg(\n",
        "    all(\n",
        "        test,\n",
        "        feature = \"button\",\n",
        "        feature = \"input\",\n",
        "    )\n",
        ")]\n",
        "#[allow(clippy::unwrap_used)]\n",
        "mod tests {\n",
        "    #[test]\n",
        "    fn internal_only() {}\n",
        "}\n",
    );

    assert_eq!(
        collect_template_hooks(template)
            .into_iter()
            .collect::<Vec<_>>(),
        vec!["cn-esc".to_owned()]
    );

    let copy_in = expand_for_copy_in(template, &map, &[]).expect("expand copy-in");
    assert!(
        copy_in.contains("recipe!(root_id; \"cn-fake\")"),
        "malformed root_id call must not expand cn-fake:\n{copy_in}"
    );
    assert!(
        copy_in.contains(
            r#"recipe!("flex before:content-[\"x\"] [&[data-state=\"open\"]]:bg-primary [[data-x=\\&]]:z-10 data-[foo=bar\\\"baz]:p-4")"#
        ),
        "expanded literal must escape quotes and backslashes for Rust:\n{copy_in}"
    );
    assert!(
        !copy_in.contains("mod tests"),
        "multi-line cfg(test) tail must be stripped:\n{copy_in}"
    );
    assert!(
        !copy_in.contains("clippy::unwrap_used"),
        "attributes attached to mod tests must be stripped:\n{copy_in}"
    );

    let managed = expand_for_shadcn_crate(template, &map).expect("expand managed");
    assert!(
        managed.contains("fn internal_only()"),
        "managed output must preserve test tail:\n{managed}"
    );

    // 否定 `#[cfg(not(test))]` 与注释里的 `// test` 绝不被误判为测试尾段而剥离
    let non_test_mods = concat!(
        "#[cfg(\n",
        "    feature = \"x\" // test\n",
        ")]\n",
        "mod tests {\n",
        "    pub fn keep_a() {}\n",
        "}\n",
        "#[cfg(not(test))]\n",
        "mod tests_b {\n",
        "    pub fn keep_b() {}\n",
        "}\n",
    );
    let kept = expand_for_copy_in(non_test_mods, &map, &[]).expect("expand non-test");
    assert!(kept.contains("keep_a"), "{kept}");
    assert!(kept.contains("keep_b"), "{kept}");
    let not_test_mod_tests = "#[cfg(not(test))]\nmod tests {\n    pub fn keep_c() {}\n}\n";
    let kept_c = expand_for_copy_in(not_test_mod_tests, &map, &[]).expect("expand not(test)");
    assert!(kept_c.contains("keep_c"), "{kept_c}");
}

#[test]
fn manifest_validation_blocks_path_traversal_and_invalid_identifiers() {
    let base_json = r#"{
        "schema_version": 1,
        "default_style": "nova",
        "styles": ["nova"],
        "adapt_file": "styles/zenui-adapt.toml",
        "components": [{
            "name": "badge",
            "module": "badge",
            "file": "components/badge.rs",
            "pure_structural": true
        }]
    }"#;
    let valid: RegistryManifest = serde_json::from_str(base_json).expect("valid json");
    valid.validate().expect("valid manifest");

    let mut bad_module = valid.clone();
    bad_module.components[0].module = "../../outside".to_owned();
    assert!(bad_module.validate().is_err());

    let mut kw_module = valid.clone();
    kw_module.components[0].module = "mod".to_owned();
    assert!(kw_module.validate().is_err());

    let mut bad_file = valid.clone();
    bad_file.components[0].file = "../secret.rs".to_owned();
    assert!(bad_file.validate().is_err());

    let mut abs_file = valid.clone();
    abs_file.components[0].file = "/etc/passwd".to_owned();
    assert!(abs_file.validate().is_err());

    let mut bad_adapt = valid.clone();
    bad_adapt.adapt_file = "../evil.toml".to_owned();
    assert!(bad_adapt.validate().is_err());

    let mut bad_style = valid.clone();
    bad_style.styles = vec!["../evil".to_owned()];
    bad_style.default_style = "../evil".to_owned();
    assert!(bad_style.validate().is_err());

    let mut missing_default = valid;
    missing_default.default_style = "maia".to_owned();
    assert!(missing_default.validate().is_err());
}

#[test]
fn update_mod_rs_recognizes_visibility_and_comments_and_ignores_nested_test_mods() {
    let reg = registry_dir();
    let tmp = TempDirGuard::new("mod-rs-dedup");
    let out_dir = tmp.0.join("ui");
    fs::create_dir_all(&out_dir).expect("mkdir");
    fs::write(out_dir.join("button.rs"), "// existing\n").expect("write button");
    fs::write(
        out_dir.join("mod.rs"),
        concat!(
            "const ASSET_DIR: &str = r#\"C:\\assets\\\"#;\n",
            "const BACKSLASH: &str = r\"\\\";\n",
            "const INNER_QUOTES: &str = r#\"a\"b\"#;\n",
            "const TRICKY_RAW: &str = r#\"x\"'\\abcdefghij'\"#;\n",
            "const FAKE_DECL: &str = r#\"add \"pub mod input_group;\" to enable\"#;\n",
            "const CHAR_PAIR: [char; 2] = ['\\\'','\"'];\n",
            "pub(crate) mod button;\n",
            "pub(super) mod input;\n",
            "pub mod textarea; // customized\n",
            "const Q: char = '\"';\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    mod input_group {}\n",
            "}\n",
        ),
    )
    .expect("write mod.rs");

    let _ = add_components(&AddOptions {
        registry_dir: reg,
        out_dir: out_dir.clone(),
        style: "nova".to_owned(),
        components: vec!["input-group".to_owned()],
        dry_run: false,
        overwrite: false,
        validate_css: cfg!(feature = "validate-css"),
    })
    .expect("add input-group");

    let mod_rs = fs::read_to_string(out_dir.join("mod.rs")).expect("read mod.rs");
    assert_eq!(
        mod_rs.matches("mod button;").count(),
        1,
        "must not duplicate pub(crate) mod button after raw strings and escaped quotes:\n{mod_rs}"
    );
    assert_eq!(
        mod_rs.matches("mod input;").count(),
        1,
        "must not duplicate pub(super) mod input:\n{mod_rs}"
    );
    assert_eq!(
        mod_rs.matches("mod textarea;").count(),
        1,
        "must not duplicate commented mod textarea:\n{mod_rs}"
    );
    assert!(
        mod_rs.ends_with("pub mod input_group;\n"),
        "raw-string fake decl & nested mod inside tests must not mask top-level pub mod input_group:\n{mod_rs}"
    );
}

#[cfg(not(feature = "validate-css"))]
#[test]
fn add_components_fails_closed_when_validate_css_requested_without_feature() {
    let reg = registry_dir();
    let tmp = TempDirGuard::new("validate-fail-closed");
    let err = add_components(&AddOptions {
        registry_dir: reg,
        out_dir: tmp.0.join("ui"),
        style: "nova".to_owned(),
        components: vec!["badge".to_owned()],
        dry_run: true,
        overwrite: false,
        validate_css: true,
    })
    .expect_err("validate_css=true without feature must fail closed");
    assert!(err.contains("validate-css"), "{err}");
}
