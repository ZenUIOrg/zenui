//! 语料的格式、内部一致性与钉住的证伪用例。
//!
//! 语料由 `corpus/generate.mjs` 用 Tailwind CLI、JS API 与无头 Chrome 生成；
//! 这里检查已入库文件的形状与内部一致性。可重现性由生成器的 `--check` 模式
//! 验证：它重新执行 Tailwind 与浏览器并逐字节比对，需要仓库之外的工具目录，
//! 所以对应的测试默认忽略。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;

use crate::digest::sha256_hex;
use crate::tables::{TAILWIND_COMMIT, TAILWIND_VERSION};

mod claims;

const CORPUS: &str = include_str!("../corpus/corpus.json");
const BASE_CSS: &str = include_str!("../corpus/base.css");
const MANIFEST: &str = include_str!("../corpus/manifest.json");
const GENERATOR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/corpus/generate.mjs");
const CORPUS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/corpus");

const PREAMBLES: [&str; 2] = [
    "@layer theme, base, components, utilities;\n",
    "@layer properties;\n@layer theme, base, components, utilities;\n",
];

fn corpus() -> &'static Value {
    static CORPUS_VALUE: OnceLock<Value> = OnceLock::new();
    CORPUS_VALUE.get_or_init(|| serde_json::from_str(CORPUS).expect("corpus.json 是合法 JSON"))
}

fn manifest() -> &'static Value {
    static MANIFEST_VALUE: OnceLock<Value> = OnceLock::new();
    MANIFEST_VALUE
        .get_or_init(|| serde_json::from_str(MANIFEST).expect("manifest.json 是合法 JSON"))
}

pub(super) fn entries() -> &'static Vec<Value> {
    corpus()["entries"].as_array().expect("entries 是数组")
}

pub(super) fn entry(id: &str) -> &'static Value {
    entries()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("语料缺少条目 {id}"))
}

pub(super) fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("期望数组：{value}"))
        .iter()
        .map(|item| {
            item.as_str()
                .unwrap_or_else(|| panic!("期望字符串：{item}"))
        })
        .collect()
}

pub(super) fn winner(id: &str, property: &str) -> &'static Value {
    &entry(id)["winners"][property]
}

pub(super) fn winner_classes(id: &str, property: &str) -> Vec<&'static str> {
    strings(&winner(id, property)["winner"])
}

pub(super) fn winner_value(id: &str, property: &str) -> &'static str {
    winner(id, property)["value"]
        .as_str()
        .unwrap_or_else(|| panic!("{id}.{property} 的值不是字符串"))
}

fn matched_classes(id: &str, property: &str) -> Vec<&'static str> {
    strings(&winner(id, property)["matched"])
}

pub(super) fn class_order(id: &str, class: &str) -> Option<u64> {
    entry(id)["class_order"][class].as_u64()
}

#[test]
fn manifest_pins_the_reference_toolchain_and_the_checked_in_files() {
    let manifest = manifest();
    assert_eq!(manifest["schema"], 1);
    assert_eq!(manifest["tailwind"]["version"], TAILWIND_VERSION);
    assert_eq!(manifest["tailwind"]["commit"], TAILWIND_COMMIT);
    for (package, integrity) in [
        (
            "tailwindcss",
            "sha512-FcQk9BuffmEHJP2G0XmB2SplU1aLTI7j07Kunk+U74Ny+XiWOtzXz9aujFZ/avntw1e2cOv/3PkgzflQ7gX2vQ==",
        ),
        (
            "@tailwindcss/cli",
            "sha512-+evrrLZEgNPDXgdIxD6Zfc23WhSYZQeGwniO5u9M4zC92kbEtIjKd8l2QWeO7du8kl4gF8z7YArnUGHG4y2Jzg==",
        ),
        (
            "@tailwindcss/oxide",
            "sha512-PynqGLZsZvwM9tqD/CUxkOIfyd6K5elZ2MooauzJryP/UqXYgi3yYbtt3N0Xe+MHV/eFKPFQCEfIKAqlAS1CBg==",
        ),
        (
            "@tailwindcss/oxide-win32-x64-msvc",
            "sha512-XiKFfIy1RWe7qK4WqByxNW7Oz1/nkOy8o/BWhHminyV1PmpUd8Eedj5v2A8h2kpqeVlz6xRnwk9Fr/ZXNLcZfg==",
        ),
    ] {
        assert_eq!(
            manifest["tailwind"]["packages"][package]["version"], TAILWIND_VERSION,
            "{package}",
        );
        assert_eq!(
            manifest["tailwind"]["packages"][package]["integrity"], integrity,
            "{package}",
        );
    }
    assert_eq!(manifest["browser"], "Chrome/158.0.8127.107");
    assert_eq!(manifest["node"], "v26.12.1");
    assert_eq!(
        manifest["banner"],
        "/*! tailwindcss v4.3.5 | MIT License | https://tailwindcss.com */",
    );
    assert_eq!(
        manifest["entry_count"].as_u64(),
        Some(entries().len() as u64),
    );
    assert_eq!(manifest["base_css_sha256"], sha256_hex(BASE_CSS.as_bytes()));
    assert_eq!(manifest["corpus_sha256"], sha256_hex(CORPUS.as_bytes()));
    assert!(BASE_CSS.starts_with("@layer base {"));
    assert!(BASE_CSS.contains("box-sizing: border-box;"));
}

#[test]
fn every_entry_is_well_formed() {
    let mut ids = HashSet::new();
    let mut hooks: BTreeSet<&str> = BTreeSet::new();
    for entry in entries() {
        let id = entry["id"].as_str().expect("id 是字符串");
        assert!(!id.is_empty());
        assert!(ids.insert(id), "条目 id 重复：{id}");
        assert!(
            entry["note"].as_str().is_some_and(|note| !note.is_empty()),
            "{id} 缺少说明",
        );

        let classes = strings(&entry["classes"]);
        for class in &classes {
            assert!(
                !class.is_empty() && !class.contains(char::is_whitespace),
                "{id}: 非法 class `{class}`",
            );
        }
        let extra = strings(&entry["extra_candidates"]);
        let candidates: HashSet<&str> = classes.iter().chain(extra.iter()).copied().collect();
        let order = entry["class_order"]
            .as_object()
            .expect("class_order 是对象");
        let ordered: HashSet<&str> = order.keys().map(String::as_str).collect();
        assert_eq!(ordered, candidates, "{id}: class_order 的键与候选不一致");
        let mut positions = Vec::new();
        for (class, position) in order {
            match position.as_u64() {
                Some(position) => positions.push(position),
                None => {
                    assert!(position.is_null(), "{id}: {class} 的名次类型非法");
                    if classes.contains(&class.as_str()) {
                        hooks.insert(class.as_str());
                    }
                }
            }
        }
        positions.sort_unstable();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{id}: getClassOrder 名次重复",
        );
        assert_eq!(
            positions,
            (0..positions.len() as u64).collect::<Vec<_>>(),
            "{id}: getClassOrder 名次应从 0 起连续",
        );

        let state = &entry["state"];
        assert!(
            matches!(state["mode"].as_str(), Some("computed" | "rendered")),
            "{id}"
        );
        assert!(matches!(state["dir"].as_str(), Some("ltr" | "rtl")), "{id}");
        assert!(
            state["width"].as_u64().is_some_and(|width| width > 0),
            "{id}"
        );
        assert!(
            matches!(state["media_type"].as_str(), Some("screen" | "print")),
            "{id}"
        );
        assert!(state["media"].is_object(), "{id}");
        assert!(state["pseudo"].is_object(), "{id}");
        assert!(
            matches!(
                state["pseudo_element"].as_str(),
                None | Some("::before" | "::after" | "::placeholder" | "::selection"),
            ),
            "{id}",
        );
        assert!(
            entry["fixture"]
                .as_str()
                .is_some_and(|f| f.contains("data-probe")),
            "{id}"
        );

        let preamble = entry["preamble"].as_str().expect("preamble 是字符串");
        assert!(
            PREAMBLES.contains(&preamble),
            "{id}: 未知的层声明 {preamble:?}"
        );
        let theme = entry["theme"].as_str().expect("theme 是字符串");
        assert!(
            theme.starts_with("@layer theme {") && theme.ends_with("}\n"),
            "{id}"
        );
        let css = entry["css"].as_str().expect("css 是字符串");
        assert!(css.starts_with("@layer utilities"), "{id}");
        for property in entry["properties"].as_array().expect("properties 是数组") {
            assert!(
                property["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("--")),
                "{id}"
            );
            assert!(property["syntax"].is_string(), "{id}");
            assert!(property["inherits"].is_boolean(), "{id}");
        }

        let winners = entry["winners"].as_object().expect("winners 是对象");
        assert!(!winners.is_empty(), "{id}: 没有记录任何属性");
        for (property, record) in winners {
            assert!(!property.is_empty(), "{id}");
            assert!(
                record["value"].is_string(),
                "{id}.{property} 的值不是字符串"
            );
            let matched = strings(&record["matched"]);
            for class in &matched {
                assert!(
                    classes.contains(class),
                    "{id}.{property}: matched {class} 不在条目里"
                );
            }
            let mut sorted = matched.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(
                matched, sorted,
                "{id}.{property}: matched 应按类名排序且不重复"
            );
            for class in strings(&record["winner"]) {
                assert!(
                    classes.contains(&class),
                    "{id}.{property}: 胜者 {class} 不在条目里"
                );
                assert!(
                    matched.contains(&class),
                    "{id}.{property}: 胜者 {class} 的规则没有命中当前状态"
                );
            }
            for class in strings(&record["affects"]) {
                assert!(
                    classes.contains(&class),
                    "{id}.{property}: affects {class} 不在条目里"
                );
                assert!(
                    !matched.contains(&class),
                    "{id}.{property}: affects {class} 同时是写入者"
                );
            }
            // 胜出的声明在计算值阶段无效时才有这个标记。
            if let Some(flag) = record.get("invalid_at_computed_value_time") {
                assert_eq!(flag, &Value::Bool(true), "{id}.{property}");
                assert!(
                    !strings(&record["winner"]).is_empty(),
                    "{id}.{property}: 标记为计算值阶段无效的记录必须有胜者"
                );
            }
        }

        let specificity = entry["specificity"]
            .as_object()
            .expect("specificity 是对象");
        for (class, spec) in specificity {
            assert!(
                classes.contains(&class.as_str()),
                "{id}: specificity 的键 {class} 不在条目里"
            );
            let spec = spec.as_array().expect("specificity 的值是数组");
            assert_eq!(spec.len(), 3, "{id}.{class}");
            assert!(
                spec.iter().all(|part| part.as_u64().is_some()),
                "{id}.{class}: 特异性不是三个数字"
            );
        }
    }
    assert_eq!(
        hooks,
        BTreeSet::from(["card"]),
        "只有设计示例里的 hook 可以没有 getClassOrder 名次",
    );
}

#[test]
fn specificity_counterexamples_hold_in_the_reference_cascade() {
    // 设计文档的两个特异性反例。
    assert_eq!(
        class_order("specificity-hover-p4-beats-dark-p2", "hover:p-4"),
        Some(0)
    );
    assert_eq!(
        class_order("specificity-hover-p4-beats-dark-p2", "dark:p-2"),
        Some(1)
    );
    for property in [
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
    ] {
        assert_eq!(
            winner_value("specificity-hover-p4-beats-dark-p2", property),
            "16px",
        );
        assert_eq!(
            winner_classes("specificity-hover-p4-beats-dark-p2", property),
            ["hover:p-4"],
        );
    }
    assert_eq!(
        winner_classes(
            "specificity-hover-bg-blue-500-beats-has-h1-bg-red-500",
            "background-color"
        ),
        ["hover:bg-blue-500"],
    );
    assert!(
        winner_value(
            "specificity-hover-bg-blue-500-beats-has-h1-bg-red-500",
            "background-color"
        )
        .starts_with("oklch("),
    );
    assert_eq!(
        winner_classes(
            "specificity-has-h1-applies-without-hover",
            "background-color"
        ),
        ["has-[h1]:bg-red-500"],
    );
    // nth 的 :nth-child(2) 让它多一个伪类：特异性先于变体位置。
    assert_eq!(
        winner_value("specificity-nth-beats-supports", "padding-top"),
        "8px"
    );
    assert_eq!(
        winner_classes("specificity-nth-beats-supports", "padding-top"),
        ["nth-[2]:p-2"],
    );
    assert_eq!(
        winner_classes("specificity-where-adds-nothing", "padding-top"),
        ["hover:p-4"],
    );
    // 值相同时胜者仍按级联顺序取：特异性高的 has-[:checked] 胜过源码顺序靠后的 md。
    assert_eq!(
        winner_value(
            "specificity-beats-source-order-at-equal-value",
            "padding-top"
        ),
        "16px"
    );
    assert_eq!(
        matched_classes(
            "specificity-beats-source-order-at-equal-value",
            "padding-top"
        ),
        ["has-[:checked]:p-4", "md:p-4"],
    );
    assert_eq!(
        winner_classes(
            "specificity-beats-source-order-at-equal-value",
            "padding-top"
        ),
        ["has-[:checked]:p-4"],
    );
}

#[test]
fn source_order_keys_hold_in_the_reference_cascade() {
    for id in ["order-px2-then-p4", "order-p4-then-px2"] {
        assert_eq!(winner_value(id, "padding-left"), "8px", "{id}");
        assert_eq!(winner_classes(id, "padding-left"), ["px-2"], "{id}");
        assert_eq!(winner_value(id, "padding-top"), "16px", "{id}");
        assert_eq!(winner_classes(id, "padding-top"), ["p-4"], "{id}");
    }
    for id in ["order-text-lg-then-text-sm", "order-text-sm-then-text-lg"] {
        assert_eq!(winner_value(id, "font-size"), "14px", "{id}");
        assert_eq!(winner_classes(id, "font-size"), ["text-sm"], "{id}");
    }
    for id in ["order-block-then-hidden", "order-hidden-then-block"] {
        assert_eq!(winner_value(id, "display"), "none", "{id}");
        assert_eq!(winner_classes(id, "display"), ["hidden"], "{id}");
    }
    // 同特异性时由变体位置决胜：dark 的位最高。
    assert_eq!(
        winner_value("variant-dark-hover-after-focus", "padding-top"),
        "16px"
    );
    assert_eq!(
        winner_classes("variant-dark-hover-after-focus", "padding-top"),
        ["dark:hover:p-4"]
    );
    assert_eq!(
        winner_value("variant-stacked-lg-hover-beats-md-focus", "padding-top"),
        "24px"
    );
    assert_eq!(
        winner_classes("variant-stacked-lg-hover-beats-md-focus", "padding-top"),
        ["lg:hover:p-6"],
    );
    assert_eq!(
        winner_value("variant-hover-after-group-hover", "padding-top"),
        "8px"
    );
    assert_eq!(
        winner_classes("variant-hover-after-group-hover", "padding-top"),
        ["hover:p-2"]
    );
    // important 先于特异性。
    assert_eq!(
        winner_value("important-beats-variant-specificity", "padding-top"),
        "16px"
    );
    assert_eq!(
        winner_classes("important-beats-variant-specificity", "padding-top"),
        ["p-4!"],
    );
}

#[test]
fn box_model_and_inheritance_reference_values_hold() {
    assert_eq!(winner_value("box-w20-border-4", "width"), "80px");
    assert_eq!(winner_value("box-w20-border-4", "border-top-width"), "4px");
    for (id, masked) in [
        ("box-border-none-with-border-4", "border-none"),
        ("box-border-hidden-with-border-4", "border-hidden"),
    ] {
        assert_eq!(winner_value(id, "border-top-width"), "0px", "{id}");
        assert_eq!(winner_classes(id, "border-top-width"), ["border-4"], "{id}");
        assert_eq!(
            strings(&winner(id, "border-top-width")["affects"]),
            [masked],
            "{id}"
        );
    }
    assert_eq!(winner_value("box-border-none", "border-top-style"), "none");
    assert_eq!(
        winner_value("box-border-hidden", "border-top-style"),
        "hidden"
    );
    assert_eq!(winner_value("box-hidden", "display"), "none");
    assert_eq!(winner_value("box-invisible", "visibility"), "hidden");
    // 同一元素上 text-red-500 与 border：边框色没有直接写入者，去掉 text-red-500 会改变它。
    for property in [
        "border-top-color",
        "border-right-color",
        "border-bottom-color",
        "border-left-color",
    ] {
        assert_eq!(
            winner_value("inherit-text-red-and-border", property),
            "oklch(0.637 0.237 25.331)",
            "{property}",
        );
        assert!(
            winner_classes("inherit-text-red-and-border", property).is_empty(),
            "{property}",
        );
        assert_eq!(
            strings(&winner("inherit-text-red-and-border", property)["affects"]),
            ["text-red-500"],
            "{property}",
        );
    }
    // 父级 text-red-500 时子级裸 border 的边框色是 currentColor。
    assert_eq!(
        winner_value("inherit-parent-red-child-border", "border-top-color"),
        "oklch(0.637 0.237 25.331)",
    );
    assert!(winner_classes("inherit-parent-red-child-border", "border-top-color").is_empty());
    assert_eq!(winner_value("inherit-parent-font", "font-size"), "18px");
    assert_eq!(winner_value("inherit-parent-font", "font-weight"), "700");
    // 逻辑属性按方向映射到物理槽位。
    assert_eq!(
        winner_value("value-logical-ps2-pl4-ltr", "padding-left"),
        "16px"
    );
    assert_eq!(
        winner_classes("value-logical-ps2-pl4-ltr", "padding-left"),
        ["pl-4"]
    );
    assert_eq!(
        winner_value("value-logical-ps2-pl4-rtl", "padding-left"),
        "16px"
    );
    assert_eq!(
        winner_value("value-logical-ps2-pl4-rtl", "padding-right"),
        "8px"
    );
    assert_eq!(
        winner_classes("value-logical-ps2-pl4-rtl", "padding-right"),
        ["ps-2"]
    );
    // 设计示例：悬停、data-state=open、容器 900px。
    assert_eq!(
        winner_value("card-example-closed", "flex-direction"),
        "column"
    );
    assert_eq!(
        winner_value("card-example-open-hovered-dark", "flex-direction"),
        "row"
    );
    assert_eq!(
        winner_classes("card-example-open-hovered-dark", "flex-direction"),
        ["@md:flex-row"],
    );
    assert_eq!(
        winner_classes("card-example-open-hovered-dark", "border-top-color"),
        ["data-[state=open]:border-amber-500"],
    );
    assert_eq!(
        winner_classes("card-example-open-hovered-dark", "box-shadow"),
        ["data-[state=open]:shadow-lg"],
    );
}

#[test]
fn hand_written_notes_agree_with_the_reference_winners() {
    // size 的 --tw-sort: size 不在属性顺序表里：w-20 与 h-20 各自胜出。
    assert_eq!(
        winner_classes("order-w20-h20-then-size-10", "width"),
        ["w-20"]
    );
    assert_eq!(
        winner_classes("order-w20-h20-then-size-10", "height"),
        ["h-20"]
    );
    assert_eq!(winner_value("order-w20-h20-then-size-10", "width"), "80px");
    // 同属性同条数：类名自然序靠后的胜。
    for (id, property, class) in [
        (
            "order-bg-red-500-then-bg-blue-500",
            "background-color",
            "bg-red-500",
        ),
        (
            "order-text-red-500-then-text-blue-500",
            "color",
            "text-red-500",
        ),
        ("order-shadow-sm-then-shadow-lg", "box-shadow", "shadow-sm"),
        (
            "order-underline-then-line-through",
            "text-decoration-line",
            "underline",
        ),
        (
            "order-text-left-then-text-center",
            "text-align",
            "text-left",
        ),
    ] {
        assert_eq!(winner_classes(id, property), [class], "{id}.{property}");
    }
    // in-hover 的 :where() 不加特异性：(0,1,0) 输给 (0,2,0)。
    assert_eq!(
        winner_classes("specificity-where-adds-nothing", "padding-top"),
        ["hover:p-4"],
    );
    // max-* 组内按宽度降序：都命中时最窄的排在最后。
    assert_eq!(
        winner_classes("breakpoint-max-descending-at-700", "padding-top"),
        ["max-md:p-4"],
    );
    assert_eq!(
        winner_value("breakpoint-max-descending-at-700", "padding-top"),
        "16px"
    );
    assert_eq!(
        winner_classes("breakpoint-max-descending-at-500", "padding-top"),
        ["max-sm:p-2"],
    );
    // has 的注册顺序在 hover 之后。
    assert_eq!(
        winner_classes("has-checked-and-hover", "padding-top"),
        ["has-[:checked]:p-2"],
    );
    // important 先于非重要的声明，与类名顺序无关。
    assert_eq!(
        winner_classes("important-does-not-change-order", "padding-top"),
        ["p-6!"]
    );
    // RTL：逻辑属性与物理属性映射到相反的一侧；text-align 保持逻辑值。
    assert_eq!(
        winner_classes("value-logical-ps2-pl4-rtl", "padding-right"),
        ["ps-2"]
    );
    assert_eq!(
        winner_classes("value-logical-ps2-pl4-rtl", "padding-left"),
        ["pl-4"]
    );
    assert_eq!(
        winner_classes("value-logical-ms4-ml2-rtl", "margin-right"),
        ["ms-4"]
    );
    assert_eq!(
        winner_classes("value-logical-ms4-ml2-rtl", "margin-left"),
        ["ml-2"]
    );
    assert_eq!(
        winner_classes("value-logical-text-start-text-left-rtl", "text-align"),
        ["text-start"],
    );
    assert_eq!(
        winner_value("value-logical-text-start-text-left-rtl", "text-align"),
        "start"
    );
    // style 为 none 时 border-width 的计算值归零。
    assert_eq!(
        winner_value("box-border-none-with-border-4", "border-top-width"),
        "0px"
    );
}

#[test]
fn forced_states_and_unmasked_properties_have_exact_winners() {
    for (id, class, pseudo) in [
        ("state-checked", "checked:p-4", "checked"),
        ("state-indeterminate", "indeterminate:p-4", "indeterminate"),
    ] {
        assert_eq!(entry(id)["fixture"], "<div data-probe></div>", "{id}");
        assert_eq!(
            entry(id)["state"]["pseudo"]["@probe"],
            serde_json::json!([pseudo])
        );
        for property in [
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ] {
            assert_eq!(winner_value(id, property), "16px", "{id}.{property}");
            assert_eq!(winner_classes(id, property), [class], "{id}.{property}");
        }
    }
    for property in [
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
    ] {
        assert_eq!(
            winner_value("state-checked-miss", property),
            "0px",
            "{property}"
        );
        assert!(
            winner_classes("state-checked-miss", property).is_empty(),
            "{property}"
        );
    }
    // :default 只能用真实 radio；opacity 不被 UA 屏蔽。
    assert_eq!(winner_value("state-default", "opacity"), "0.5");
    assert_eq!(
        winner_classes("state-default", "opacity"),
        ["default:opacity-50"]
    );
    assert_eq!(winner_value("state-default-miss", "opacity"), "1");
    assert!(winner_classes("state-default-miss", "opacity").is_empty());
}

#[test]
fn equal_valued_writers_resolve_to_the_cascade_winner() {
    // 多个写入者声明同一个值时，胜者是级联顺序上最后的那一个，不是并列。
    for (id, property, class) in [
        ("order-p1-px1-pl1", "padding-left", "pl-1"),
        ("order-p1-px1-pl1", "padding-right", "px-1"),
        ("order-p1-px1-pl1", "padding-top", "p-1"),
        ("order-p1-px1-pl1", "padding-bottom", "p-1"),
        ("order-border-then-border-2", "border-top-style", "border-2"),
        ("order-border-2-then-border", "border-top-style", "border-2"),
        (
            "order-border-x-2-then-border-l-4",
            "border-left-style",
            "border-l-4",
        ),
        (
            "order-transition-then-transition-colors",
            "transition-duration",
            "transition-colors",
        ),
        (
            "order-transition-then-transition-colors",
            "transition-timing-function",
            "transition-colors",
        ),
        ("order-flex-1-then-grow", "flex-grow", "grow"),
        ("pseudo-before-box", "content", "before:bg-red-500"),
        (
            "pseudo-after-empty-content",
            "content",
            "after:content-['']",
        ),
    ] {
        assert_eq!(winner_classes(id, property), [class], "{id}.{property}");
    }
    // 这些属性有多个命中的写入者，去掉任何一个都不改变最终值。
    for (id, property) in [
        ("order-p1-px1-pl1", "padding-left"),
        ("order-p1-px1-pl1", "padding-right"),
        ("order-border-then-border-2", "border-top-style"),
        ("order-border-2-then-border", "border-top-style"),
        ("order-border-x-2-then-border-l-4", "border-left-style"),
        (
            "order-transition-then-transition-colors",
            "transition-duration",
        ),
        (
            "order-transition-then-transition-colors",
            "transition-timing-function",
        ),
        ("order-flex-1-then-grow", "flex-grow"),
        ("pseudo-before-box", "content"),
        ("pseudo-after-empty-content", "content"),
    ] {
        assert!(
            matched_classes(id, property).len() > 1,
            "{id}.{property}: 应有多个命中的写入者",
        );
    }
    // 多个类名共同组成一个值时（去掉任何一个都会改变最终值）才是并列胜出。
    for (id, property, classes) in [
        (
            "compose-filter-chain",
            "filter",
            ["blur-sm", "brightness-50"],
        ),
        (
            "compose-inset-shadow-and-shadow",
            "box-shadow",
            ["inset-shadow-sm", "shadow-md"],
        ),
        (
            "compose-gradient-stops",
            "--tw-gradient-stops",
            ["from-red-500", "to-blue-500"],
        ),
    ] {
        assert_eq!(winner_classes(id, property), classes, "{id}.{property}");
    }
}

#[test]
fn a_fixture_class_on_the_probe_keeps_the_state_it_declares() {
    // 夹具写在探针上的 .foo 保留：not-[.foo] 不命中。
    for property in [
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
    ] {
        assert_eq!(
            winner_value("not-class-miss", property),
            "0px",
            "{property}"
        );
        assert!(
            winner_classes("not-class-miss", property).is_empty(),
            "{property}"
        );
        assert!(
            matched_classes("not-class-miss", property).is_empty(),
            "{property}"
        );
    }
    // 对照：没有 .foo 的探针上同一个类名命中。
    for property in [
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
    ] {
        assert_eq!(winner_value("not-class", property), "16px", "{property}");
        assert_eq!(
            winner_classes("not-class", property),
            ["not-[.foo]:p-4"],
            "{property}"
        );
    }
}

#[test]
fn variant_order_entries_isolate_what_they_claim() {
    // 两个竞争者都命中。
    for (id, matched, class) in [
        (
            "variant-nth-after-data",
            ["data-[x]:p-2", "nth-[2]:p-4"],
            "nth-[2]:p-4",
        ),
        (
            "variant-forced-colors-after-print",
            ["forced-colors:p-4", "print:p-2"],
            "forced-colors:p-4",
        ),
        (
            "variant-checked-after-peer-checked",
            ["checked:p-2", "peer-checked:p-4"],
            "checked:p-2",
        ),
        (
            "variant-print-after-dark",
            ["dark:p-2", "print:p-4"],
            "print:p-4",
        ),
        (
            "variant-has-after-in",
            ["has-[:where(:checked)]:p-4", "in-hover:p-2"],
            "has-[:where(:checked)]:p-4",
        ),
        (
            "breakpoint-max-descending-arbitrary",
            ["max-[500px]:p-4", "max-[600px]:p-2"],
            "max-[500px]:p-4",
        ),
        (
            "container-max-descending",
            ["@max-[500px]:p-4", "@max-[600px]:p-2"],
            "@max-[500px]:p-4",
        ),
        ("breakpoint-sm-md-lg-at-800", ["md:p-4", "sm:p-2"], "md:p-4"),
    ] {
        assert_eq!(matched_classes(id, "padding-top"), matched, "{id}");
        assert_eq!(winner_classes(id, "padding-top"), [class], "{id}");
    }
    for id in [
        "variant-forced-colors-after-print",
        "variant-print-after-dark",
    ] {
        assert_eq!(entry(id)["state"]["media_type"], "print", "{id}");
    }
    // 互斥的媒体特性与方向：只有后一个命中，先后由 class_order 给出。
    for (id, earlier, later) in [
        (
            "variant-pointer-fine-single-state",
            "pointer-coarse:p-2",
            "pointer-fine:p-4",
        ),
        (
            "variant-any-pointer-fine-single-state",
            "any-pointer-coarse:p-2",
            "any-pointer-fine:p-4",
        ),
        ("variant-rtl-single-state", "ltr:p-2", "rtl:p-4"),
        (
            "media-motion-reduce-single-state",
            "motion-safe:p-2",
            "motion-reduce:p-4",
        ),
    ] {
        assert_eq!(matched_classes(id, "padding-top"), [later], "{id}");
        assert_eq!(winner_classes(id, "padding-top"), [later], "{id}");
        assert!(
            class_order(id, later) > class_order(id, earlier),
            "{id}: {later} 应排在 {earlier} 之后",
        );
    }
}

#[test]
fn entries_cover_every_falsification_target() {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for entry in entries() {
        let id = entry["id"].as_str().expect("id 是字符串");
        let group = id.split('-').next().expect("id 以分组开头");
        *counts.entry(group).or_default() += 1;
    }
    // 每个分组的条数钉住：分组变少说明语料被裁剪过。
    for (group, expected) in [
        ("arbitrary", 7),
        ("aria", 5),
        ("background", 10),
        ("box", 14),
        ("breakpoint", 12),
        ("card", 2),
        ("compose", 55),
        ("container", 12),
        ("data", 8),
        ("display", 10),
        ("flex", 10),
        ("grid", 10),
        ("group", 10),
        ("has", 8),
        ("important", 9),
        ("in", 2),
        ("inherit", 13),
        ("interaction", 13),
        ("layout", 9),
        ("media", 23),
        ("not", 5),
        ("order", 51),
        ("overflow", 11),
        ("paint", 37),
        ("peer", 10),
        ("position", 15),
        ("pseudo", 12),
        ("size", 18),
        ("spacing", 9),
        ("specificity", 13),
        ("stack", 2),
        ("star", 3),
        ("state", 22),
        ("structural", 13),
        ("type", 46),
        ("value", 76),
        ("variant", 29),
    ] {
        let found = counts.get(group).copied().unwrap_or(0);
        assert_eq!(found, expected, "分组 {group} 的条数变了");
    }
}

#[test]
fn corrected_entries_hit_in_the_reference_cascade() {
    // 属性选择器、group-disabled、指针媒体：修正后命中。
    for (id, class) in [
        ("data-prefix-match", "data-[x^=foo]:p-4"),
        ("data-suffix-match", "data-[x$=bar]:p-4"),
        ("data-contains-match", "data-[x*=oba]:p-4"),
        ("data-word-match", "data-[x~=baz]:p-4"),
        ("group-disabled", "group-disabled:p-4"),
        ("group-has-disabled", "group-has-disabled:p-4"),
        ("media-pointer-coarse", "pointer-coarse:p-4"),
        ("media-any-pointer-coarse", "any-pointer-coarse:p-4"),
    ] {
        assert_eq!(winner_value(id, "padding-top"), "16px", "{id}");
        assert_eq!(winner_classes(id, "padding-top"), [class], "{id}");
    }
    // 容器：嵌套 @media 里的 max-width。
    assert_eq!(winner_value("value-theme-container", "max-width"), "1024px");
    assert_eq!(
        winner_classes("value-theme-container", "max-width"),
        ["container"]
    );
    // 渐变：没有色标时 background-image 在计算值阶段无效；有色标时是渐变。
    for id in ["compose-gradient-to-r", "compose-gradient-and-color"] {
        assert_eq!(winner_value(id, "background-image"), "none", "{id}");
        assert_eq!(
            winner_classes(id, "background-image"),
            ["bg-linear-to-r"],
            "{id}"
        );
        assert_eq!(
            winner(id, "background-image")["invalid_at_computed_value_time"],
            true,
            "{id}"
        );
    }
    assert_eq!(
        winner_value("compose-gradient-stops", "background-image"),
        "linear-gradient(to right, oklch(0.637 0.237 25.331) 0%, oklch(0.623 0.214 259.815) 100%)",
    );
    assert_eq!(
        winner_classes("compose-gradient-stops", "background-image"),
        ["bg-linear-to-r"]
    );
    assert!(
        winner("compose-gradient-stops", "background-image")
            .get("invalid_at_computed_value_time")
            .is_none()
    );
    // 占位符：读 ::placeholder。
    assert_eq!(
        entry("paint-placeholder-red-500")["state"]["pseudo_element"],
        "::placeholder"
    );
    assert_eq!(
        winner_value("paint-placeholder-red-500", "color"),
        "oklch(0.637 0.237 25.331)"
    );
    assert_eq!(
        winner_classes("paint-placeholder-red-500", "color"),
        ["placeholder-red-500"]
    );
    // Chrome 忽略 :visited 的非颜色声明，也无法仿真 pointer: none：两条已删除。
    for removed in ["state-visited", "media-pointer-none"] {
        assert!(
            entries().iter().all(|entry| entry["id"] != removed),
            "{removed} 应已删除"
        );
    }
}

#[test]
#[ignore = "需要仓库之外的 Tailwind 工具目录与无头 Chrome；设置 ZENUI_TAILWIND_TOOLS、ZENUI_TAILWIND_WORK、ZENUI_TAILWIND_BROWSER 后运行"]
fn corpus_reproduces_under_the_pinned_toolchain() {
    let tools = std::env::var("ZENUI_TAILWIND_TOOLS").expect("ZENUI_TAILWIND_TOOLS 指向工具目录");
    let work =
        std::env::var("ZENUI_TAILWIND_WORK").expect("ZENUI_TAILWIND_WORK 指向工具目录内的临时目录");
    let browser =
        std::env::var("ZENUI_TAILWIND_BROWSER").expect("ZENUI_TAILWIND_BROWSER 指向 chrome.exe");
    let status = Command::new("node")
        .arg(GENERATOR)
        .args(["--tools", &tools, "--work", &work, "--browser", &browser])
        .args(["--out", CORPUS_DIR, "--check"])
        .status()
        .expect("node 可执行");
    assert!(status.success(), "generate.mjs --check 失败：{status}");
}
