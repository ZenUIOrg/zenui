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

use crate::tables::{TAILWIND_COMMIT, TAILWIND_VERSION};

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

fn entries() -> &'static Vec<Value> {
    corpus()["entries"].as_array().expect("entries 是数组")
}

fn entry(id: &str) -> &'static Value {
    entries()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("语料缺少条目 {id}"))
}

fn strings(value: &Value) -> Vec<&str> {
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

fn winner(id: &str, property: &str) -> &'static Value {
    &entry(id)["winners"][property]
}

fn winner_classes(id: &str, property: &str) -> Vec<&'static str> {
    strings(&winner(id, property)["winner"])
}

fn winner_value(id: &str, property: &str) -> &'static str {
    winner(id, property)["value"]
        .as_str()
        .unwrap_or_else(|| panic!("{id}.{property} 的值不是字符串"))
}

fn class_order(id: &str, class: &str) -> Option<u64> {
    entry(id)["class_order"][class].as_u64()
}

/// SHA-256（FIPS 180-4），只用于核对 manifest 里的摘要。
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    let bit_length = (data.len() as u64) * 8;
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes(*word);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

#[test]
fn sha256_matches_the_published_test_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
}

#[test]
fn manifest_pins_the_reference_toolchain_and_the_checked_in_files() {
    let manifest = manifest();
    assert_eq!(manifest["schema"], 1);
    assert_eq!(manifest["tailwind"]["version"], TAILWIND_VERSION);
    assert_eq!(manifest["tailwind"]["commit"], TAILWIND_COMMIT);
    for package in ["tailwindcss", "@tailwindcss/cli", "@tailwindcss/oxide"] {
        assert_eq!(
            manifest["tailwind"]["packages"][package]["version"],
            TAILWIND_VERSION
        );
        let integrity = manifest["tailwind"]["packages"][package]["integrity"]
            .as_str()
            .expect("integrity 是字符串");
        assert!(integrity.starts_with("sha512-"), "{package}: {integrity}");
    }
    assert!(
        manifest["browser"]
            .as_str()
            .is_some_and(|browser| browser.starts_with("Chrome/")),
    );
    assert!(
        manifest["node"]
            .as_str()
            .is_some_and(|node| node.starts_with('v')),
    );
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
        positions.dedup();
        assert_eq!(
            positions,
            (0..positions.len() as u64).collect::<Vec<_>>(),
            "{id}: getClassOrder 名次应从 0 起连续且不重复",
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
            for class in strings(&record["winner"]) {
                assert!(
                    classes.contains(&class),
                    "{id}.{property}: 胜者 {class} 不在条目里"
                );
            }
            for class in strings(&record["affects"]) {
                assert!(
                    classes.contains(&class),
                    "{id}.{property}: affects {class} 不在条目里"
                );
            }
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
        ("group", 9),
        ("has", 8),
        ("important", 9),
        ("in", 2),
        ("inherit", 13),
        ("interaction", 13),
        ("layout", 9),
        ("media", 24),
        ("not", 5),
        ("order", 51),
        ("overflow", 11),
        ("paint", 37),
        ("peer", 10),
        ("position", 15),
        ("pseudo", 12),
        ("size", 18),
        ("spacing", 9),
        ("specificity", 11),
        ("stack", 2),
        ("star", 3),
        ("state", 22),
        ("structural", 13),
        ("type", 46),
        ("value", 76),
        ("variant", 30),
    ] {
        let found = counts.get(group).copied().unwrap_or(0);
        assert_eq!(found, expected, "分组 {group} 的条数变了");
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
