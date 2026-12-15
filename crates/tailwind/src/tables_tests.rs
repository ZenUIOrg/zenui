use std::collections::{HashMap, HashSet};

use super::decisions::{Decision, Exit, Kind};
use super::variant_order::VariantKind;
use super::*;
use crate::digest::sha256_hex;

/// 全部表：文件名、入库内容、来源文件、来源文件的 sha256、入库内容的 sha256。
///
/// 来源是 `packages/tailwindcss/…` 时指钉住 commit 里的 git blob；
/// `reference-vectors.tsv`、`static-utilities.tsv`、`utility-parity-vectors.tsv`
/// 与 `variant-parity-vectors.tsv` 的来源是 npm 包的构建产物，摘要为产物文件的摘要。
const TABLES: [(&str, &str, &str, &str, &str); 15] = [
    (
        "property-order.tsv",
        PROPERTY_ORDER,
        "packages/tailwindcss/src/property-order.ts",
        "66e54b15f820e1c125f4c612709461e116542098eba01e91fbea244054d3cfa3",
        "522827b107900695fcf8dd13c486e1a8d22801bfaae43f87dbe068f244272e47",
    ),
    (
        "variant-order.tsv",
        VARIANT_ORDER,
        "packages/tailwindcss/src/variants.ts",
        "a4a3ff66b58fc0fd19b1b350a6de05afb498d81286d7c76e2a818b6bc52778d5",
        "2f9a873d30f048d887693f9d6f8aa70e7e6ebea3f3da63f8605d9978af733642",
    ),
    (
        "variant-compare.tsv",
        VARIANT_COMPARE,
        "packages/tailwindcss/src/variants.ts",
        "a4a3ff66b58fc0fd19b1b350a6de05afb498d81286d7c76e2a818b6bc52778d5",
        "d999bb21c289d1a36bdecd16162613b9c15667abcf2e25b7bdf28cd69d1037d8",
    ),
    (
        "variant-rank.tsv",
        VARIANT_RANK,
        "packages/tailwindcss/src/design-system.ts",
        "6249a01353c7762b8e02f6f55c549dea540b4fced70bf2b765a081cdcc404af9",
        "7bb9b64b62c873d19ae74927e093ddc4727a142c5768541b76a7460fa5218f2d",
    ),
    (
        "rule-sort.tsv",
        RULE_SORT,
        "packages/tailwindcss/src/compile.ts",
        "4c9ec493238c2d521765b17d6abaa6062db9385c8609fc2ab1d5a5600e6a17bd",
        "459de9e34198515f149b97fceef9a96307100f6373d00cacd01595dd3b4d106b",
    ),
    (
        "natural-compare.tsv",
        NATURAL_COMPARE,
        "packages/tailwindcss/src/utils/compare.ts",
        "c25ec26694d1cd793fad466aaaf515aab682c61b5ec47aa76bbeb415ae7a6c52",
        "b5dcf295950e412b108e4b745f54250ce5daaf25d14110aa5bdd83fe5ea65485",
    ),
    (
        "breakpoint-compare.tsv",
        BREAKPOINT_COMPARE,
        "packages/tailwindcss/src/utils/compare-breakpoints.ts",
        "4419e9084f2338202238bc6ac1adb75754c3c160c4b57c9f58907ba5bbfd5ad6",
        "21da977a68e981a78db7f767e9b8dbf8a4392a581c3aa29e5a6f31225a6e0ff9",
    ),
    (
        "natural-compare-vectors.tsv",
        NATURAL_COMPARE_VECTORS,
        "packages/tailwindcss/src/utils/compare.test.ts",
        "9e871715545809993d86efdb4870e0102db51738937850dfefd2e28212fba380",
        "43fd622968d1d73d85666db880a05331579c7733f3f5c02f80f5d3476ed5fb5d",
    ),
    (
        "class-order-vectors.tsv",
        CLASS_ORDER_VECTORS,
        "packages/tailwindcss/src/sort.test.ts",
        "bb6e83d7d1646f83d67a2e0bc8c69557105b887f39c2ae77fb6db8e767239eb0",
        "5513759b1a2cbd392582e447f67e990447c0b7500b2c89f672fbe6d66839590f",
    ),
    (
        "reference-vectors.tsv",
        REFERENCE_VECTORS,
        "npm:tailwindcss@4.3.5/dist/lib.mjs",
        "9a0dc742f5553543b0af49e300f789334822f94c80ddd314d5e691f601969be9",
        "3dda02eb4e9835922110d029bd8f33c5ea51744808b731e29f5e00b8c2bbdf4f",
    ),
    (
        "theme.tsv",
        THEME,
        "packages/tailwindcss/theme.css",
        "443d7af364200f8ec8352dc78e39485a118a1840d498c97967bf0ae402b39167",
        "775b6ba1ef9392606fa3e4ac64653b37f04fe7251fa43d91d32da658d0aadb61",
    ),
    (
        "preflight.tsv",
        PREFLIGHT,
        "packages/tailwindcss/preflight.css",
        "ace8310eed6dc5568a56fc16e1d695cf58da7528d81d66d81649e93cce644df6",
        "1a6ebbb0e8942fcc07356088b3d630a92c9e34e18525eb6dfc2f12f859c03d84",
    ),
    (
        "static-utilities.tsv",
        STATIC_UTILITIES,
        "npm:tailwindcss@4.3.5/dist/lib.mjs",
        "9a0dc742f5553543b0af49e300f789334822f94c80ddd314d5e691f601969be9",
        "a43d70dfdac6eceeed0ff489db6746e3b3b83b4809dafd8b869df9f5d2df896c",
    ),
    (
        "utility-parity-vectors.tsv",
        UTILITY_PARITY_VECTORS,
        "npm:tailwindcss@4.3.5/dist/lib.mjs",
        "9a0dc742f5553543b0af49e300f789334822f94c80ddd314d5e691f601969be9",
        "a8d334afd5806ea3453ec6a32f7827a87731b725cc880c7837847f2ef2933f74",
    ),
    (
        "variant-parity-vectors.tsv",
        VARIANT_PARITY_VECTORS,
        "npm:tailwindcss@4.3.5/dist/lib.mjs",
        "9a0dc742f5553543b0af49e300f789334822f94c80ddd314d5e691f601969be9",
        "7c40d9c0e4638c0e38a1326468edc8094c054834f1f7733e6f660e0c4b7bef0b",
    ),
];

/// 判定表的全部 scope。
const SCOPES: [&str; 8] = [
    "compare",
    "breakpoint-variants",
    "breakpoint-compare",
    "natural-compare",
    "rule-sort",
    "property-sort",
    "variant-rank",
    "variant-mask",
];

/// 读表头里某个键的值。
fn header<'a>(name: &str, source: &'a str, key: &str) -> &'a str {
    source
        .lines()
        .filter_map(|line| line.strip_prefix("# ")?.split_once(": "))
        .find(|(found, _)| *found == key)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("data/{name} 缺少表头 `{key}`"))
}

fn table(name: &str) -> Table {
    let source = TABLES
        .iter()
        .find(|(found, ..)| *found == name)
        .map(|(_, source, ..)| *source)
        .unwrap_or_else(|| panic!("未登记的表 {name}"));
    Table::parse(name, source)
}

fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[test]
fn tables_are_pinned_to_their_sources_and_content_digests() {
    for (name, source, file, source_digest, digest) in TABLES {
        assert_eq!(header(name, source, "commit"), TAILWIND_COMMIT, "{name}");
        assert_eq!(header(name, source, "version"), TAILWIND_VERSION, "{name}");
        assert_eq!(header(name, source, "source"), file, "{name}");
        assert_eq!(header(name, source, "sha256"), source_digest, "{name}");
        assert!(is_hex_sha256(source_digest), "{name}");
        assert!(
            file.starts_with("packages/tailwindcss/") || file.starts_with("npm:tailwindcss@"),
            "{name}: 来源既不是钉住 commit 的文件，也不是 npm 包的构建产物",
        );
        assert_eq!(sha256_hex(source.as_bytes()), digest, "{name} 的内容变了");
        assert!(!table(name).rows().is_empty(), "{name}");
    }
}

#[test]
fn static_utilities_table_has_all_889_pure_entries() {
    assert_eq!(static_utilities::len(), 889);
    assert!(!static_utilities::is_empty());
    assert!(static_utilities::has("divide-solid"));
    assert!(static_utilities::has("outline-hidden"));
    assert!(static_utilities::has("-inset-px"));
    assert!(!static_utilities::has("container"));
    for name in static_utilities::names() {
        let nodes = static_utilities::get(name).expect("registered static utility");
        assert!(!nodes.is_empty(), "{name} 不能为空");
    }
}

#[test]
fn property_order_indices_are_contiguous_unique_and_in_source_order() {
    let name = "property-order.tsv";
    let table = table(name);
    let mut names = HashSet::new();
    let mut previous_line = 0;
    for (position, row) in table.rows().iter().enumerate() {
        assert_eq!(table.number(name, row, "index") as usize, position);
        let property = table.cell(name, row, "property");
        assert!(names.insert(property), "属性名重复：{property}");
        let letters = property
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        let standard = letters && !property.starts_with("--");
        let custom = property.starts_with("--tw-");
        assert!(standard || custom, "{property}");
        let line = table.number(name, row, "line");
        assert!(line > previous_line, "{property} 的行号没有递增");
        previous_line = line;
    }
    assert_eq!(property_order::len(), table.rows().len());
    assert_eq!(property_order::properties().len(), property_order::len());
    assert_eq!(property_order::index_of("container-type"), Some(0));
    assert_eq!(
        property_order::index_of("forced-color-adjust"),
        Some((property_order::len() - 1) as u16),
    );
    assert_eq!(property_order::index_of("not-a-property"), None);
    assert_eq!(property_order::source_line(0), Some(2));
}

#[test]
fn variant_registration_orders_follow_the_source_and_group_members_share_one_order() {
    let name = "variant-order.tsv";
    let table = table(name);
    let mut previous_order = 0;
    let mut previous_line = 0;
    for row in table.rows() {
        let order = table.number(name, row, "order");
        let line = table.number(name, row, "line");
        assert!(order >= previous_order, "注册顺序必须不降");
        assert!(line >= previous_line, "注册语句必须按源码顺序");
        previous_order = order;
        previous_line = line;
    }
    let variants = variant_order::variants();
    assert_eq!(variants.len(), 88);
    assert_eq!(variants.len(), table.rows().len());
    let mut names = HashSet::new();
    for variant in variants {
        assert!(names.insert(variant.name), "变体名重复：{}", variant.name);
    }
    let mut orders: Vec<u16> = variants.iter().map(|variant| variant.order).collect();
    orders.dedup();
    assert_eq!(
        orders,
        (1..=orders.len() as u16).collect::<Vec<_>>(),
        "注册序号应从 1 起连续",
    );
    for pair in variants.windows(2) {
        if pair[0].line == pair[1].line {
            assert_eq!(pair[0].order, pair[1].order);
            assert_eq!(pair[0].group, pair[1].group);
            assert_eq!(pair[0].theme, pair[1].theme);
        }
    }
    for variant in variants {
        assert!(!variant.name.is_empty());
        match (variant.group, variant.theme) {
            (None, None) => {}
            (Some(group), Some(theme)) => {
                assert!(matches!(group, "max" | "min" | "@max" | "@"), "{group}");
                assert!(matches!(theme, "--breakpoint" | "--container"), "{theme}");
                let members = variants
                    .iter()
                    .filter(|other| other.group == Some(group))
                    .count();
                assert!(members >= 1);
            }
            other => panic!("group 与 theme 必须同时出现或同时缺席：{other:?}"),
        }
    }
    let hover = variant_order::get("hover").expect("hover 已注册");
    let focus = variant_order::get("focus").expect("focus 已注册");
    let dark = variant_order::get("dark").expect("dark 已注册");
    assert!(hover.order < focus.order && focus.order < dark.order);
    assert_eq!(variant_order::get("not-a-variant"), None);
    for breakpoint in ["sm", "md", "lg", "xl", "2xl"] {
        let variant = variant_order::get(breakpoint).unwrap_or_else(|| panic!("{breakpoint}"));
        assert_eq!(variant.order, variant_order::get("min").expect("min").order);
        assert_eq!(variant.kind, VariantKind::Static);
        assert_eq!(variant.group, Some("min"));
        assert_eq!(variant.theme, Some("--breakpoint"));
    }
}

fn assert_decision_scope(scope: &str, rows: &[&Decision]) {
    assert!(!rows.is_empty(), "{scope}");
    let mut steps: Vec<u16> = rows.iter().map(|row| row.step).collect();
    steps.dedup();
    assert_eq!(
        steps,
        (1..=steps.len() as u16).collect::<Vec<_>>(),
        "{scope} 的 step 必须从 1 起连续",
    );
    for pair in rows.windows(2) {
        assert!(
            (pair[0].step, pair[0].arm) < (pair[1].step, pair[1].arm),
            "{scope} 的行必须按 (step, arm) 升序",
        );
    }
    for step in &steps {
        let arms: Vec<&Decision> = rows
            .iter()
            .copied()
            .filter(|row| row.step == *step)
            .collect();
        if arms.len() == 1 && arms[0].arm == 0 {
            assert_eq!(arms[0].guard, "-", "{scope} 第 {step} 步");
            continue;
        }
        let numbers: Vec<u16> = arms.iter().map(|row| row.arm).collect();
        assert_eq!(
            numbers,
            (1..=arms.len() as u16).collect::<Vec<_>>(),
            "{scope} 第 {step} 步的 arm 必须从 1 起连续",
        );
        if arms.len() > 1 {
            assert_eq!(arms[arms.len() - 1].guard, "else", "{scope} 第 {step} 步");
        }
        for row in &arms[..arms.len() - 1] {
            assert!(
                !matches!(row.guard, "-" | "else"),
                "{scope}.{}：只有最后一行可以是 else 或无条件",
                row.key,
            );
        }
    }
    let mut keys = HashSet::new();
    let mut seen_loop = false;
    for row in rows {
        assert!(keys.insert(row.key), "{scope}.{} 重复", row.key);
        assert!(
            matches!(
                row.file,
                "src/variants.ts"
                    | "src/design-system.ts"
                    | "src/compile.ts"
                    | "src/utils/compare.ts"
                    | "src/utils/compare-breakpoints.ts",
            ),
            "{scope}.{}",
            row.key,
        );
        assert!(
            row.line > 0 && !row.source.is_empty(),
            "{scope}.{}",
            row.key
        );
        if row.arm != 0 {
            assert!(!row.guard.is_empty(), "{scope}.{}", row.key);
        }
        if !matches!(row.kind, Kind::Next | Kind::Loop | Kind::Continue) {
            assert!(
                !row.result.is_empty() && row.result != "-",
                "{scope}.{} 需要 result",
                row.key,
            );
        }
        match row.exit {
            Exit::End => assert!(
                matches!(row.kind, Kind::Return | Kind::Yield),
                "{scope}.{}：只有 return / yield 行可以结束函数",
                row.key,
            ),
            Exit::Back => assert!(seen_loop, "{scope}.{}：back 之前没有 loop 行", row.key),
            Exit::Step(target) => {
                assert!(
                    (1..=steps.len() as u16).contains(&target),
                    "{scope}.{}",
                    row.key
                )
            }
        }
        if row.kind == Kind::Loop {
            seen_loop = true;
        }
    }
}

#[test]
fn decision_tables_cover_every_branch_with_exact_conditions() {
    let all = decisions::all();
    assert_eq!(all.len(), 120);
    let mut total = 0;
    for scope in SCOPES {
        let rows: Vec<&Decision> = decisions::scope(scope).collect();
        assert_decision_scope(scope, &rows);
        total += rows.len();
    }
    assert_eq!(total, all.len(), "判定行只属于已登记的 scope");
    let compare: Vec<&str> = decisions::scope("compare").map(|row| row.key).collect();
    assert_eq!(compare.first(), Some(&"identity"));
    assert_eq!(compare.last(), Some(&"value-greater"));
    for key in [
        "z-null",
        "z-arbitrary",
        "z-arbitrary-value",
        "a-modifier",
        "z-modifier",
        "no-modifier",
    ] {
        assert!(compare.contains(&key), "compare 缺少 {key}");
    }
    let natural: Vec<&str> = decisions::scope("natural-compare")
        .map(|row| row.key)
        .collect();
    assert!(natural.contains(&"equal-number-greater"));
    let breakpoint: Vec<&str> = decisions::scope("breakpoint-compare")
        .map(|row| row.key)
        .collect();
    for key in [
        "a-bucket-unit",
        "a-bucket-function",
        "z-bucket-unit",
        "z-bucket-function",
    ] {
        assert!(breakpoint.contains(&key), "breakpoint-compare 缺少 {key}");
    }
    let property: Vec<&str> = decisions::scope("property-sort")
        .map(|row| row.key)
        .collect();
    for key in [
        "seen-tw-sort",
        "tw-sort-valid",
        "tw-sort-invalid",
        "nested-nodes",
    ] {
        assert!(property.contains(&key), "property-sort 缺少 {key}");
    }
    let rule_sort: Vec<&str> = decisions::scope("rule-sort").map(|row| row.key).collect();
    assert_eq!(
        rule_sort,
        [
            "sorting-entries",
            "variant-mask-differs",
            "offset-init",
            "offset-loop",
            "property-difference",
            "declaration-count",
            "candidate-compare",
        ],
    );
}

#[test]
fn every_decision_row_has_a_runtime_reference_vector() {
    let vectors = vectors::reference();
    assert_eq!(vectors.len(), 135);
    let mut covered: HashSet<(&str, &str, u16)> = HashSet::new();
    let mut seen: HashSet<(&str, &str, u16, &str, &str)> = HashSet::new();
    for vector in vectors {
        let row = decisions::scope(vector.scope)
            .find(|row| row.key == vector.key)
            .unwrap_or_else(|| panic!("向量指向不存在的行 {}.{}", vector.scope, vector.key));
        assert_eq!(row.arm, vector.arm, "{}.{}", vector.scope, vector.key);
        assert!(!vector.a.is_empty(), "{}.{}", vector.scope, vector.key);
        assert!(
            seen.insert((vector.scope, vector.key, vector.arm, vector.a, vector.z)),
            "{}.{} 的向量重复",
            vector.scope,
            vector.key,
        );
        covered.insert((vector.scope, vector.key, vector.arm));
        let sign = matches!(vector.expected, "-1" | "0" | "1");
        match vector.scope {
            "compare"
            | "breakpoint-variants"
            | "breakpoint-compare"
            | "natural-compare"
            | "rule-sort" => {
                assert!(sign, "{}.{}: {}", vector.scope, vector.key, vector.expected);
                assert_ne!(vector.z, "-", "{}.{}", vector.scope, vector.key);
            }
            "variant-mask" => {
                if vector.z == "-" {
                    assert!(
                        vector.expected == "null" || vector.expected.parse::<u64>().is_ok(),
                        "variant-mask.{}: {}",
                        vector.key,
                        vector.expected,
                    );
                } else {
                    assert!(sign, "variant-mask.{}: {}", vector.key, vector.expected);
                }
            }
            "property-sort" => {
                assert_eq!(vector.z, "-", "property-sort.{}", vector.key);
                let (order, count) = vector
                    .expected
                    .split_once(';')
                    .and_then(|(order, count)| {
                        Some((order.strip_prefix("order=")?, count.strip_prefix("count=")?))
                    })
                    .unwrap_or_else(|| panic!("property-sort.{}: {}", vector.key, vector.expected));
                let indices: Vec<u64> = order
                    .split(',')
                    .filter(|part| !part.is_empty())
                    .map(|part| part.parse().expect("属性序号"))
                    .collect();
                assert!(
                    indices.windows(2).all(|pair| pair[0] < pair[1]),
                    "property-sort.{}: {}",
                    vector.key,
                    vector.expected,
                );
                assert!(count.parse::<u64>().is_ok(), "property-sort.{}", vector.key);
            }
            "variant-rank" => {
                if vector.z == "@again" {
                    assert_eq!(vector.expected, "same", "variant-rank.{}", vector.key);
                } else {
                    assert_eq!(vector.z, "-", "variant-rank.{}", vector.key);
                    let ranks: Vec<&str> = vector.expected.split(',').collect();
                    assert_eq!(
                        ranks.len(),
                        vector.a.split(',').count(),
                        "variant-rank.{}",
                        vector.key
                    );
                    for rank in ranks {
                        assert!(
                            rank == "-" || rank.parse::<u64>().is_ok(),
                            "variant-rank.{}: {}",
                            vector.key,
                            vector.expected,
                        );
                    }
                }
            }
            other => panic!("向量指向未登记的 scope {other}"),
        }
    }
    for row in decisions::all() {
        assert!(
            covered.contains(&(row.scope, row.key, row.arm)),
            "{}.{} 没有参考向量",
            row.scope,
            row.key,
        );
    }
}

#[test]
fn theme_variables_are_unique_and_grouped_by_block() {
    let name = "theme.tsv";
    let table = table(name);
    let variables = theme::variables();
    assert_eq!(variables.len(), table.rows().len());
    let mut seen = HashMap::new();
    let mut previous: Option<(&str, u32)> = None;
    for variable in variables {
        assert!(variable.name.starts_with("--"), "{}", variable.name);
        assert!(!variable.value.is_empty(), "{}", variable.name);
        assert!(
            matches!(variable.block, "default" | "default inline reference"),
            "{}",
            variable.name,
        );
        assert!(
            seen.insert(variable.name, variable.line).is_none(),
            "{}",
            variable.name
        );
        if let Some((block, line)) = previous
            && block == variable.block
        {
            assert!(variable.line > line, "{} 的行号没有递增", variable.name);
        }
        previous = Some((variable.block, variable.line));
    }
    assert_eq!(
        theme::get("--spacing").map(|variable| variable.value),
        Some("0.25rem")
    );
    assert_eq!(
        theme::get("--breakpoint-md").map(|variable| variable.value),
        Some("48rem")
    );
    assert_eq!(theme::get("--nope"), None);
    let colors: Vec<&str> = theme::namespace("--color")
        .map(|variable| variable.name)
        .collect();
    assert!(colors.contains(&"--color-red-500"));
    assert!(colors.iter().all(|name| name.starts_with("--color-")));
    let breakpoints: Vec<&str> = theme::namespace("--breakpoint")
        .map(|variable| variable.name)
        .collect();
    assert_eq!(
        breakpoints,
        [
            "--breakpoint-sm",
            "--breakpoint-md",
            "--breakpoint-lg",
            "--breakpoint-xl",
            "--breakpoint-2xl",
        ],
    );
}

#[test]
fn preflight_subset_is_the_adopted_declarations_of_adr_0075() {
    let name = "preflight.tsv";
    let table = table(name);
    let declarations = preflight::all();
    assert_eq!(declarations.len(), table.rows().len());
    let mut previous_line = 0;
    for declaration in declarations {
        assert!(!declaration.selector.is_empty());
        assert!(!declaration.value.is_empty());
        assert!(declaration.line > previous_line);
        previous_line = declaration.line;
    }
    let adopted: Vec<(&str, &str)> = preflight::adopted()
        .map(|declaration| (declaration.selector, declaration.property))
        .collect();
    assert_eq!(
        adopted,
        [
            (
                "*, ::after, ::before, ::backdrop, ::file-selector-button",
                "box-sizing"
            ),
            (
                "*, ::after, ::before, ::backdrop, ::file-selector-button",
                "margin"
            ),
            (
                "*, ::after, ::before, ::backdrop, ::file-selector-button",
                "padding"
            ),
            (
                "*, ::after, ::before, ::backdrop, ::file-selector-button",
                "border"
            ),
            ("html, :host", "line-height"),
            ("html, :host", "tab-size"),
            ("a", "color"),
            ("a", "text-decoration"),
            ("table", "border-collapse"),
            ("ol, ul, menu", "list-style"),
            (
                "img, svg, video, canvas, audio, iframe, embed, object",
                "display"
            ),
            ("img, video", "max-width"),
            (
                "button, input, select, optgroup, textarea, ::file-selector-button",
                "font"
            ),
            (
                "button, input, select, optgroup, textarea, ::file-selector-button",
                "color"
            ),
            (
                "button, input, select, optgroup, textarea, ::file-selector-button",
                "border-radius"
            ),
            (
                "button, input, select, optgroup, textarea, ::file-selector-button",
                "background-color"
            ),
        ],
    );
}

fn is_permutation(left: &[&str], right: &[&str]) -> bool {
    let mut left = left.to_vec();
    let mut right = right.to_vec();
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

#[test]
fn upstream_reference_vectors_are_well_formed() {
    let natural = vectors::natural_compare();
    assert_eq!(natural.len(), 16);
    let mut pairs: HashMap<(&str, &str), i8> = HashMap::new();
    for vector in natural {
        match vector {
            vectors::NaturalCompare::Pair { a, b, expected } => {
                assert!(matches!(expected, -1..=1));
                assert_eq!(*expected == 0, a == b, "{a} / {b}");
                assert!(pairs.insert((a, b), *expected).is_none(), "{a} / {b} 重复");
            }
            vectors::NaturalCompare::Sort { input, sorted } => {
                assert!(!input.is_empty());
                assert!(is_permutation(input, sorted), "{input:?} → {sorted:?}");
            }
        }
    }
    for ((a, b), expected) in &pairs {
        if a != b {
            assert_eq!(pairs.get(&(b, a)), Some(&-*expected), "{a} / {b}");
        }
    }
    let class_order = vectors::class_order();
    assert_eq!(class_order.len(), 6);
    let mut inputs: HashSet<Vec<&str>> = HashSet::new();
    for vector in class_order {
        assert!(is_permutation(&vector.input, &vector.expected));
        assert!(
            vector.input.iter().collect::<HashSet<_>>().len() == vector.input.len(),
            "{:?} 有重复的类名",
            vector.input,
        );
        assert!(
            inputs.insert(vector.input.clone()),
            "{:?} 重复",
            vector.input
        );
    }
    assert_eq!(
        class_order[0].expected,
        ["p-1", "px-3", "py-3"],
        "padding → padding-inline → padding-block",
    );
}
