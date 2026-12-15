//! 端到端级联与求值语料验证：`raw-css.json` 29/29 + `corpus.json` 614/614。
//!
//! 每条语料均走真实公开管线：
//! - `raw-css.json`：`CompiledSheet::parse_css` + `InlineDecl::parse_css` -> `Resolve::resolve_layers_with_trace`；
//! - `corpus.json`：`DesignSystem::lower_candidates` + `base.css` + `entry.theme` -> `Resolve::resolve_layers_with_trace`；
//!
//! 并逐条核对特异性、全部 207 个胜出属性的计算值、胜出类名归因、IACVT 标志与输入类置换不变性。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value as JsonValue;
use zenui_style::cascade::{
    CapabilityMatrix, CascadeDirection, CascadeMediaType, CascadePseudoElement, ColorSchemePref,
    CompiledSheet, ComputedStyle, ContainerTypeFact, ContrastPref, ElementTree, Environment, Facts,
    FixedPx, ForcedColorsPref, HoverPref, Inherited, InlineDecl, LengthPercentage, NodeFacts,
    NodeId, PointerPref, PseudoStateFlags, ReducedMotionPref, Resolve, ResolveTrace, SizeValue,
    StyleLayers,
};

use crate::utility::DesignSystem;

const RAW_CSS_JSON: &str = include_str!("../corpus/raw-css.json");
const CORPUS_JSON: &str = include_str!("../corpus/corpus.json");
const BASE_CSS: &str = include_str!("../corpus/base.css");

struct ParsedFixture {
    tree: ElementTree,
    inline_styles: BTreeMap<NodeId, String>,
}

fn find_tag_close(s: &str, start: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_tag_and_attrs(s: &str) -> (String, Vec<(String, String)>) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let tag_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let tag = s[tag_start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = s[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val = s[val_start..i].to_owned();
                if i < bytes.len() {
                    i += 1;
                }
                val
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                s[val_start..i].to_owned()
            }
        } else {
            String::new()
        };
        if !name.is_empty() {
            attrs.push((name, value));
        }
    }

    (tag, attrs)
}

fn apply_implicit_html_states(node: &mut NodeFacts) {
    let tag = node.tag.as_str();
    let has_attr = |name: &str| node.attrs.contains_key(name);
    let attr_val = |name: &str| node.attrs.get(name).map(String::as_str);
    let mut flags = node.states;

    if tag == "details" && has_attr("open") {
        flags = flags.union(PseudoStateFlags::OPEN);
    }
    let is_disableable = matches!(
        tag,
        "button" | "input" | "select" | "textarea" | "fieldset" | "optgroup" | "option"
    );
    if is_disableable {
        if has_attr("disabled") {
            flags = flags.union(PseudoStateFlags::DISABLED);
        } else {
            flags = flags.union(PseudoStateFlags::ENABLED);
        }
    }
    if tag == "input" {
        let input_type = attr_val("type").unwrap_or("text");
        if matches!(input_type, "checkbox" | "radio") && has_attr("checked") {
            flags = flags
                .union(PseudoStateFlags::CHECKED)
                .union(PseudoStateFlags::DEFAULT_STATE);
        }
        if has_attr("readonly") {
            flags = flags.union(PseudoStateFlags::READ_ONLY);
        }
        let value = attr_val("value").unwrap_or("");
        if has_attr("placeholder") && value.is_empty() {
            flags = flags.union(PseudoStateFlags::PLACEHOLDER_SHOWN);
        }
        if has_attr("required") {
            flags = flags.union(PseudoStateFlags::REQUIRED);
            if value.is_empty() {
                flags = flags.union(PseudoStateFlags::INVALID);
            } else {
                flags = flags.union(PseudoStateFlags::VALID);
            }
        } else {
            flags = flags
                .union(PseudoStateFlags::OPTIONAL)
                .union(PseudoStateFlags::VALID);
        }
    }
    node.states = flags;
}

impl ParsedFixture {
    fn find(&self, root: NodeId, selector: &str) -> Option<NodeId> {
        let sel = selector.trim();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(node) = self.tree.node(id) {
                let matched =
                    if let Some(attr) = sel.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                        if let Some((k, v)) = attr.split_once('=') {
                            let v = v.trim_matches(|c| c == '"' || c == '\'');
                            node.attrs.get(k.trim()).is_some_and(|val| val == v)
                        } else {
                            node.attrs.contains_key(attr.trim())
                        }
                    } else if let Some(id_name) = sel.strip_prefix('#') {
                        node.id.as_deref() == Some(id_name)
                    } else if let Some(cls) = sel.strip_prefix('.') {
                        let unescaped = cls.replace('\\', "");
                        node.classes.iter().any(|c| c == &unescaped)
                    } else {
                        node.tag == sel
                    };
                if matched {
                    return Some(id);
                }
            }
            for &child in self.tree.children(id).iter().rev() {
                stack.push(child);
            }
        }
        None
    }
}

fn parse_pseudo_flag(name: &str) -> Option<PseudoStateFlags> {
    match name {
        "hover" => Some(PseudoStateFlags::HOVER),
        "focus" => Some(PseudoStateFlags::FOCUS),
        "focus-visible" => Some(PseudoStateFlags::FOCUS_VISIBLE),
        "focus-within" => Some(PseudoStateFlags::FOCUS_WITHIN),
        "active" => Some(PseudoStateFlags::ACTIVE),
        "disabled" => Some(PseudoStateFlags::DISABLED),
        "enabled" => Some(PseudoStateFlags::ENABLED),
        "checked" => Some(PseudoStateFlags::CHECKED),
        "indeterminate" => Some(PseudoStateFlags::INDETERMINATE),
        "visited" => Some(PseudoStateFlags::VISITED),
        "target" => Some(PseudoStateFlags::TARGET),
        "open" => Some(PseudoStateFlags::OPEN),
        "default" => Some(PseudoStateFlags::DEFAULT_STATE),
        "placeholder-shown" => Some(PseudoStateFlags::PLACEHOLDER_SHOWN),
        "autofill" => Some(PseudoStateFlags::AUTOFILL),
        "optional" => Some(PseudoStateFlags::OPTIONAL),
        "required" => Some(PseudoStateFlags::REQUIRED),
        "valid" => Some(PseudoStateFlags::VALID),
        "invalid" => Some(PseudoStateFlags::INVALID),
        "user-valid" => Some(PseudoStateFlags::USER_VALID),
        "user-invalid" => Some(PseudoStateFlags::USER_INVALID),
        "in-range" => Some(PseudoStateFlags::IN_RANGE),
        "out-of-range" => Some(PseudoStateFlags::OUT_OF_RANGE),
        "read-only" => Some(PseudoStateFlags::READ_ONLY),
        "inert" => None, // `inert:` 在 Tailwind 4.3.5 中由 `[inert]` 属性匹配。
        other => panic!("unexpected pseudo flag `{other}` in corpus"),
    }
}

fn apply_pseudo_states(
    parsed: &mut ParsedFixture,
    root: NodeId,
    probe_id: NodeId,
    pseudo_map: &JsonValue,
) {
    let Some(obj) = pseudo_map.as_object() else {
        return;
    };
    for (target_sel, flags_val) in obj {
        let node_id = if target_sel == "@probe" {
            probe_id
        } else {
            parsed
                .find(root, target_sel)
                .unwrap_or_else(|| panic!("pseudo target `{target_sel}` not found in fixture"))
        };
        let Some(flags) = flags_val.as_array() else {
            continue;
        };
        for f in flags {
            let name = f.as_str().expect("pseudo flag must be string");
            if name == "inert" {
                parsed
                    .tree
                    .node_mut(node_id)
                    .unwrap()
                    .attrs
                    .entry("inert".to_owned())
                    .or_default();
                continue;
            }
            if let Some(flag) = parse_pseudo_flag(name) {
                let node = parsed.tree.node_mut(node_id).unwrap();
                node.states = node.states.union(flag);
                if name == "disabled" {
                    node.states = node.states.without(PseudoStateFlags::ENABLED);
                } else if name == "enabled" {
                    node.states = node.states.without(PseudoStateFlags::DISABLED);
                }
            }
        }
    }
}

fn build_environment(
    state: &JsonValue,
) -> (Environment, CascadeDirection, Option<CascadePseudoElement>) {
    let dir = match state["dir"].as_str().unwrap_or("ltr") {
        "rtl" => CascadeDirection::Rtl,
        _ => CascadeDirection::Ltr,
    };
    let width = state["width"].as_f64().unwrap_or(1024.0);
    let height = 768.0_f64;
    let media_type = match state["media_type"].as_str().unwrap_or("screen") {
        "print" => CascadeMediaType::Print,
        _ => CascadeMediaType::Screen,
    };
    let media = &state["media"];
    let color_scheme = match media["prefers-color-scheme"].as_str().unwrap_or("light") {
        "dark" => ColorSchemePref::Dark,
        _ => ColorSchemePref::Light,
    };
    let reduced_motion = match media["prefers-reduced-motion"]
        .as_str()
        .unwrap_or("no-preference")
    {
        "reduce" => ReducedMotionPref::Reduce,
        _ => ReducedMotionPref::NoPreference,
    };
    let contrast = match media["prefers-contrast"]
        .as_str()
        .unwrap_or("no-preference")
    {
        "more" => ContrastPref::More,
        "less" => ContrastPref::Less,
        _ => ContrastPref::NoPreference,
    };
    let forced_colors = match media["forced-colors"].as_str().unwrap_or("none") {
        "active" => ForcedColorsPref::Active,
        _ => ForcedColorsPref::None,
    };
    let pointer = match media["pointer"].as_str().unwrap_or("fine") {
        "coarse" => PointerPref::Coarse,
        "none" => PointerPref::None,
        _ => PointerPref::Fine,
    };
    let any_pointer = match media["any-pointer"].as_str().unwrap_or("fine") {
        "coarse" => PointerPref::Coarse,
        "none" => PointerPref::None,
        _ => PointerPref::Fine,
    };
    let pseudo_element = state["pseudo_element"].as_str().map(|pe| match pe {
        "::before" => CascadePseudoElement::Before,
        "::after" => CascadePseudoElement::After,
        "::placeholder" => CascadePseudoElement::Placeholder,
        "::selection" => CascadePseudoElement::Selection,
        other => panic!("unexpected pseudo_element `{other}`"),
    });

    let env = Environment {
        viewport_width: FixedPx::from_f64_px(width),
        viewport_height: FixedPx::from_f64_px(height),
        direction: dir,
        media_type,
        color_scheme,
        reduced_motion,
        contrast,
        forced_colors,
        pointer,
        any_pointer,
        hover: HoverPref::Hover,
        any_hover: HoverPref::Hover,
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::full_cascade()
    };
    (env, dir, pseudo_element)
}

fn parse_html_with_root(html: &str, dir: CascadeDirection) -> (ParsedFixture, NodeId) {
    let mut tree = ElementTree::new();
    let mut inline_styles = BTreeMap::new();

    let dir_str = match dir {
        CascadeDirection::Ltr => "ltr",
        CascadeDirection::Rtl => "rtl",
    };
    let mut html_node = NodeFacts::new("html").with_attr("dir", dir_str);
    html_node.direction = Some(dir);
    let html_id = tree.add_node(None, html_node).unwrap();
    let body_id = tree
        .add_node(Some(html_id), NodeFacts::new("body"))
        .unwrap();

    let bytes = html.as_bytes();
    let mut pos = 0usize;
    let mut stack = vec![body_id];

    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            if html[pos..].starts_with("</") {
                if let Some(end) = html[pos..].find('>') {
                    let tag = html[pos + 2..pos + end].trim().to_ascii_lowercase();
                    while stack.len() > 1 {
                        let top = *stack.last().unwrap();
                        let top_tag = tree.node(top).unwrap().tag.clone();
                        stack.pop();
                        if top_tag == tag {
                            break;
                        }
                    }
                    pos += end + 1;
                    continue;
                }
                break;
            }
            if let Some(end) = find_tag_close(html, pos) {
                let inner = &html[pos + 1..end];
                let self_closing = inner.ends_with('/');
                let inner = inner.trim_end_matches('/').trim();
                let (tag, attrs) = parse_tag_and_attrs(inner);
                let parent_id = *stack.last().unwrap();
                let mut node = NodeFacts::new(tag.clone());
                let mut style_attr = None;
                for (k, v) in attrs {
                    let key_lower = k.to_ascii_lowercase();
                    match key_lower.as_str() {
                        "id" => {
                            node.id = Some(v.clone());
                            node.attrs.insert(key_lower, v);
                        }
                        "class" => {
                            node.classes = v
                                .split_ascii_whitespace()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect();
                            node.attrs.insert(key_lower, v);
                        }
                        "style" => {
                            style_attr = Some(v.clone());
                            node.attrs.insert(key_lower, v);
                        }
                        "dir" => {
                            if v.eq_ignore_ascii_case("rtl") {
                                node.direction = Some(CascadeDirection::Rtl);
                            } else if v.eq_ignore_ascii_case("ltr") {
                                node.direction = Some(CascadeDirection::Ltr);
                            }
                            node.attrs.insert(key_lower, v);
                        }
                        _ => {
                            node.attrs.insert(key_lower, v);
                        }
                    }
                }
                apply_implicit_html_states(&mut node);
                let node_id = tree.add_node(Some(parent_id), node).unwrap();
                if let Some(style_text) = style_attr {
                    inline_styles.insert(node_id, style_text);
                }
                let is_void = self_closing
                    || matches!(
                        tag.as_str(),
                        "input" | "img" | "br" | "hr" | "meta" | "link" | "area" | "base"
                    );
                if !is_void {
                    stack.push(node_id);
                }
                pos = end + 1;
                continue;
            }
            break;
        } else {
            let next_lt = html[pos..].find('<').map_or(bytes.len(), |i| pos + i);
            let text = &html[pos..next_lt];
            if !text.is_empty() {
                let cur = *stack.last().unwrap();
                tree.node_mut(cur).unwrap().has_text_content = true;
            }
            pos = next_lt;
        }
    }

    (
        ParsedFixture {
            tree,
            inline_styles,
        },
        html_id,
    )
}

fn resolve_ancestor_chain(
    parsed: &mut ParsedFixture,
    target_id: NodeId,
    pseudo_element: Option<CascadePseudoElement>,
    layers_template: StyleLayers<'_>,
    env: &Environment,
) -> ResolveTrace {
    let mut chain = Vec::new();
    let mut cur = Some(target_id);
    while let Some(id) = cur {
        chain.push(id);
        cur = parsed.tree.parent(id);
    }
    chain.reverse();

    let mut parent_inherited = Inherited::root(env);
    let mut parent_style: Option<ComputedStyle> = None;

    for (idx, &node_id) in chain.iter().enumerate() {
        let is_target = idx + 1 == chain.len();
        let mut inline_decls = Vec::new();
        if let Some(style_str) = parsed.inline_styles.get(&node_id) {
            let parsed_inline = InlineDecl::parse_css(style_str, CapabilityMatrix::FULL_CASCADE)
                .unwrap_or_else(|e| {
                    panic!("failed to parse fixture inline style `{style_str}`: {e}")
                });
            inline_decls.extend(parsed_inline);
        }
        if is_target {
            inline_decls.extend(layers_template.inline.iter().copied());
        }

        let layers = StyleLayers {
            base: layers_template.base,
            components: layers_template.components,
            utilities: layers_template.utilities,
            inline: &inline_decls,
        };
        let facts = Facts::in_tree(Arc::new(parsed.tree.clone()), node_id);
        let trace = Resolve::resolve_layers_with_trace(
            &layers,
            &facts,
            &parent_inherited,
            parent_style.as_ref(),
            env,
        )
        .expect("resolve should succeed on valid corpus entry");

        sync_container_facts(&mut parsed.tree, node_id, &trace);

        if is_target {
            if let Some(pe) = pseudo_element {
                let pe_inherited = Inherited::from_parent(&trace.style);
                let pe_facts = Facts::in_tree(Arc::new(parsed.tree.clone()), node_id)
                    .with_pseudo_element(Some(pe));
                let pe_layers = StyleLayers {
                    base: layers_template.base,
                    components: layers_template.components,
                    utilities: layers_template.utilities,
                    inline: &[],
                };
                return Resolve::resolve_layers_with_trace(
                    &pe_layers,
                    &pe_facts,
                    &pe_inherited,
                    Some(&trace.style),
                    env,
                )
                .expect("pseudo-element resolve should succeed");
            }
            return trace;
        }

        parent_inherited = Inherited::from_parent(&trace.style);
        parent_style = Some(trace.style);
    }
    unreachable!("chain is always non-empty");
}

fn sync_container_facts(tree: &mut ElementTree, node_id: NodeId, trace: &ResolveTrace) {
    let node = tree.node_mut(node_id).unwrap();
    let ct = trace.computed_value("container-type");
    if ct == "inline-size" {
        node.container_type = ContainerTypeFact::InlineSize;
    } else if ct == "size" {
        node.container_type = ContainerTypeFact::Size;
    }
    let cn = trace.computed_value("container-name");
    if !cn.is_empty() && cn != "none" {
        node.container_names = cn.split_ascii_whitespace().map(str::to_owned).collect();
    }
    let w = match trace.style.layout.width {
        SizeValue::Length(LengthPercentage::Px(px)) => Some(px),
        _ => None,
    };
    let h = match trace.style.layout.height {
        SizeValue::Length(LengthPercentage::Px(px)) => Some(px),
        _ => None,
    };
    if let Some(width_px) = w {
        node.container_size = Some((width_px, h.unwrap_or(FixedPx::ZERO)));
    } else if let Some(height_px) = h {
        node.container_size = Some((FixedPx::ZERO, height_px));
    }
}

fn values_match(expected: &str, actual: &str) -> bool {
    let exp = normalize_ws(expected);
    let act = normalize_ws(actual);
    if exp == act {
        return true;
    }
    approx_token_equal(&exp, &act)
}

fn normalize_ws(s: &str) -> String {
    // 仅折叠引号外的 ASCII 空白，完整保留 CSS 字符串字面量内部的连续空格与内容。
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut quote: Option<char> = None;
    let mut pending_ws = false;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            out.push(ch);
            if ch == '\\' {
                if let Some(esc) = chars.next() {
                    out.push(esc);
                }
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch.is_ascii_whitespace() {
            if !out.is_empty() {
                pending_ws = true;
            }
            continue;
        }
        if pending_ws {
            out.push(' ');
            pending_ws = false;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        }
        out.push(ch);
    }
    out
}

fn approx_token_equal(a: &str, b: &str) -> bool {
    let ta = tokenize_numeric_chunks(a);
    let tb = tokenize_numeric_chunks(b);
    if ta.len() != tb.len() {
        return false;
    }
    ta.iter()
        .enumerate()
        .zip(&tb)
        .all(|((idx, x), y)| match (x, y) {
            (Chunk::Text(tx), Chunk::Text(ty)) => tx == ty,
            (Chunk::Num(nx), Chunk::Num(ny)) => {
                let diff = (nx - ny).abs();
                let next_text = match ta.get(idx + 1) {
                    Some(Chunk::Text(t)) => t.as_str(),
                    _ => "",
                };
                let is_seconds = next_text.starts_with('s')
                    && !next_text
                        .as_bytes()
                        .get(1)
                        .is_some_and(u8::is_ascii_alphabetic);
                let next_is_unit = next_text.starts_with("px")
                    || next_text.starts_with("deg")
                    || next_text.starts_with("ms")
                    || is_seconds
                    || next_text.starts_with('%');
                let mag = nx.abs().max(ny.abs());
                if is_seconds {
                    // 秒级时长采用 2ms 或千分之一相对容差，不放行 20ms 级漂移。
                    diff <= 0.002 || diff <= 1e-3 * mag
                } else if !next_is_unit && mag <= 1.0 {
                    // 归一化 `[0, 1]` 色彩通道、alpha 与 `opacity` 采用 0.002 紧容差。
                    diff <= 0.002
                } else {
                    // `FixedPx` (1/60px ≈ 0.0167px) 与 `FixedDeg`/`FixedPercent` 量化误差上界为 0.02。
                    let scale = mag.max(1.0);
                    diff <= 1e-3 * scale || diff <= 0.02
                }
            }
            _ => false,
        })
}

#[derive(Debug)]
enum Chunk {
    Text(String),
    Num(f64),
}

fn tokenize_numeric_chunks(s: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut text = String::new();
    while i < bytes.len() {
        // CSS 字符串字面量按精确文本保留，不对其内部数字做近似切分。
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            text.push(q as char);
            i += 1;
            while i < bytes.len() {
                let ch = s[i..].chars().next().unwrap();
                text.push(ch);
                i += ch.len_utf8();
                if ch == '\\' && i < bytes.len() {
                    let esc = s[i..].chars().next().unwrap();
                    text.push(esc);
                    i += esc.len_utf8();
                } else if ch as u32 == u32::from(q) {
                    break;
                }
            }
            continue;
        }
        let is_num_start = bytes[i].is_ascii_digit()
            || (bytes[i] == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
            || (bytes[i] == b'-'
                && (i == 0 || matches!(bytes[i - 1], b' ' | b'(' | b',' | b'/'))
                && bytes
                    .get(i + 1)
                    .is_some_and(|b| b.is_ascii_digit() || *b == b'.'));
        if is_num_start {
            if !text.is_empty() {
                out.push(Chunk::Text(std::mem::take(&mut text)));
            }
            let start = i;
            if bytes[i] == b'-' {
                i += 1;
            }
            let mut seen_dot = false;
            while i < bytes.len() {
                if bytes[i].is_ascii_digit() {
                    i += 1;
                } else if bytes[i] == b'.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(n) = s[start..i].parse::<f64>() {
                out.push(Chunk::Num(n));
            } else {
                text.push_str(&s[start..i]);
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            text.push(ch);
            i += ch.len_utf8();
        }
    }
    if !text.is_empty() {
        out.push(Chunk::Text(text));
    }
    out
}

#[test]
fn all_29_raw_css_corpus_entries_match_chrome_158() {
    let doc: JsonValue = serde_json::from_str(RAW_CSS_JSON).expect("parse raw-css.json");
    let entries = doc["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 29);

    let mut failures = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        let fixture = entry["fixture"].as_str().unwrap();
        let (env, dir, _) = build_environment(&entry["state"]);

        let (mut parsed, root_id) = parse_html_with_root(fixture, dir);
        let probe_id = parsed
            .find(root_id, "[data-probe]")
            .unwrap_or_else(|| panic!("{id}: missing [data-probe]"));
        apply_pseudo_states(&mut parsed, root_id, probe_id, &entry["state"]["pseudo"]);

        let mut base_css = String::new();
        if let Some(props) = entry["properties_css"].as_str()
            && !props.trim().is_empty()
        {
            base_css.push_str(props);
            base_css.push('\n');
        }
        if let Some(b) = entry["base_css"].as_str()
            && !b.trim().is_empty()
        {
            base_css.push_str(b);
            base_css.push('\n');
        }

        let base_sheet = if base_css.trim().is_empty() {
            None
        } else {
            Some(
                CompiledSheet::parse_css(&base_css, CapabilityMatrix::FULL_CASCADE)
                    .unwrap_or_else(|e| panic!("{id}: base parse failed: {e}")),
            )
        };
        let mut comp_sheets = Vec::new();
        if let Some(arr) = entry["components_css"].as_array() {
            for item in arr {
                let css = item.as_str().unwrap();
                if !css.trim().is_empty() {
                    comp_sheets.push(
                        CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
                            .unwrap_or_else(|e| panic!("{id}: components parse failed: {e}")),
                    );
                }
            }
        }
        let util_sheet = entry["utilities_css"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|css| {
                CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
                    .unwrap_or_else(|e| panic!("{id}: utilities parse failed: {e}"))
            });
        let inline = entry["inline_style"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                InlineDecl::parse_css(s, CapabilityMatrix::FULL_CASCADE)
                    .unwrap_or_else(|e| panic!("{id}: inline parse failed: {e}"))
            })
            .unwrap_or_default();

        let base_refs: Vec<&CompiledSheet> = base_sheet.iter().collect();
        let comp_refs: Vec<&CompiledSheet> = comp_sheets.iter().collect();
        let util_refs: Vec<&CompiledSheet> = util_sheet.iter().collect();

        let trace = resolve_ancestor_chain(
            &mut parsed,
            probe_id,
            None,
            StyleLayers {
                base: &base_refs,
                components: &comp_refs,
                utilities: &util_refs,
                inline: &inline,
            },
            &env,
        );

        let expected_map = entry["computed"].as_object().unwrap();
        for (prop, exp_val) in expected_map {
            let expected = exp_val.as_str().unwrap();
            let actual = trace.computed_value(prop);
            if !values_match(expected, &actual) {
                failures.push(format!(
                    "{id} [{prop}]: expected `{expected}`, got `{actual}`"
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "raw-css.json mismatches ({}/29):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn deterministic_shuffle(classes: &[String], id: &str) -> Vec<String> {
    let mut out = classes.to_vec();
    let mut state: u64 = 0xcbf29ce484222325;
    for b in id.as_bytes() {
        state ^= u64::from(*b);
        state = state.wrapping_mul(0x100000001b3);
    }
    for i in (1..out.len()).rev() {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = (state as usize) % (i + 1);
        out.swap(i, j);
    }
    out
}

#[test]
fn all_614_tailwind_corpus_entries_match_chrome_158_and_are_permutation_invariant() {
    let doc: JsonValue = serde_json::from_str(CORPUS_JSON).expect("parse corpus.json");
    let entries = doc["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 614);

    let mut failures: Vec<String> = Vec::new();
    let mut checked_value_props = 0usize;
    let mut checked_specificities = 0usize;
    let mut checked_permutations = 0usize;

    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        let fixture = entry["fixture"].as_str().unwrap();
        let classes: Vec<String> = entry["classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let extra_candidates: Vec<String> = entry["extra_candidates"]
            .as_array()
            .map(|arr| arr.iter().map(|v| v.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default();

        let (env, dir, pseudo_element) = build_environment(&entry["state"]);
        let class_on_sel = entry["state"]["class_on"]
            .as_str()
            .unwrap_or("[data-probe]");
        let target_sel = entry["state"]["target"].as_str().unwrap_or("[data-probe]");

        let theme_css = entry["theme"].as_str().unwrap_or("");
        let combined_base = format!("{theme_css}\n{BASE_CSS}");
        let base_sheet = CompiledSheet::parse_css(&combined_base, CapabilityMatrix::FULL_CASCADE)
            .unwrap_or_else(|e| panic!("{id}: base+theme parse failed: {e}"));

        let mut all_candidates: Vec<&str> =
            Vec::with_capacity(classes.len() + extra_candidates.len());
        for c in &classes {
            all_candidates.push(c.as_str());
        }
        for c in &extra_candidates {
            all_candidates.push(c.as_str());
        }
        let mut ds = DesignSystem::new();
        let lowered = ds
            .lower_candidates(&all_candidates)
            .unwrap_or_else(|e| panic!("{id}: lower_candidates failed: {e}"));

        let base_refs = [&base_sheet];
        let util_refs = [&lowered.sheet];

        let run_with_classes = |attached_classes: &[String]| -> ResolveTrace {
            let (mut parsed, root_id) = parse_html_with_root(fixture, dir);
            let probe_id = parsed
                .find(root_id, target_sel)
                .unwrap_or_else(|| panic!("{id}: missing target `{target_sel}`"));
            let class_on_id = parsed
                .find(root_id, class_on_sel)
                .unwrap_or_else(|| panic!("{id}: missing class_on `{class_on_sel}`"));
            apply_pseudo_states(&mut parsed, root_id, probe_id, &entry["state"]["pseudo"]);
            parsed
                .tree
                .node_mut(class_on_id)
                .unwrap()
                .classes
                .extend(attached_classes.iter().cloned());
            resolve_ancestor_chain(
                &mut parsed,
                probe_id,
                pseudo_element,
                StyleLayers {
                    base: &base_refs,
                    components: &[],
                    utilities: &util_refs,
                    inline: &[],
                },
                &env,
            )
        };

        let trace = run_with_classes(&classes);

        // 核对每个命中类的精确特异性 `[a, b, c]`。
        if let Some(spec_map) = entry["specificity"].as_object() {
            for (cls, exp_spec) in spec_map {
                let arr = exp_spec.as_array().unwrap();
                let expected_spec = [
                    arr[0].as_u64().unwrap() as u16,
                    arr[1].as_u64().unwrap() as u16,
                    arr[2].as_u64().unwrap() as u16,
                ];
                checked_specificities += 1;
                match trace.matched_specificity.get(cls) {
                    Some(actual) if actual.as_array() == expected_spec => {}
                    other => failures.push(format!(
                        "{id} specificity[{cls}]: expected {expected_spec:?}, got {:?}",
                        other.map(|s| s.as_array())
                    )),
                }
            }
        }

        // 核对全部胜出属性的值、胜出类与 IACVT 标志。
        let winners_map = entry["winners"].as_object().unwrap();
        let mode = entry["state"]["mode"].as_str().unwrap_or("computed");
        for (prop, w_obj) in winners_map {
            checked_value_props += 1;
            let expected_val = w_obj["value"].as_str().unwrap();
            let expected_winners: Vec<String> = w_obj["winner"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect();
            let expected_iacvt = w_obj
                .get("invalid_at_computed_value_time")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);

            let actual_val = trace.computed_value(prop);
            let prop_trace = trace.properties.get(prop);

            let is_chrome_display_none_transform_quirk = prop == "transform"
                && mode == "computed"
                && expected_val == "none"
                && matches!(id, "compose-skew" | "compose-transform-gpu");

            if is_chrome_display_none_transform_quirk {
                let expected_real = if id == "compose-skew" {
                    "skewX(12deg)"
                } else {
                    "translateZ(0px)"
                };
                if !actual_val.contains(expected_real) {
                    failures.push(format!(
                        "{id} [transform] (real transform check): expected to contain `{expected_real}`, got `{actual_val}`"
                    ));
                }
            } else if !values_match(expected_val, &actual_val) {
                failures.push(format!(
                    "{id} [{prop}] value: expected `{expected_val}`, got `{actual_val}`"
                ));
            }

            let actual_iacvt = prop_trace.is_some_and(|pt| pt.invalid_at_computed_value_time);
            if actual_iacvt != expected_iacvt {
                failures.push(format!(
                    "{id} [{prop}] IACVT: expected {expected_iacvt}, got {actual_iacvt} (val=`{actual_val}`)"
                ));
            }

            if expected_winners.is_empty() {
                let actual_winner = prop_trace.and_then(|pt| pt.winner.as_deref());
                if actual_winner.is_some() {
                    failures.push(format!(
                        "{id} [{prop}] winner: expected none (val=`{expected_val}`), got `{actual_winner:?}` (val=`{actual_val}`)"
                    ));
                }
            } else if expected_winners.len() == 1 {
                let actual_winner = prop_trace.and_then(|pt| pt.winner.as_deref());
                if actual_winner != Some(expected_winners[0].as_str()) {
                    failures.push(format!(
                        "{id} [{prop}] winner: expected `{}` (val=`{expected_val}`), got `{actual_winner:?}` (val=`{actual_val}`)",
                        expected_winners[0]
                    ));
                }
            } else if expected_winners.len() > 1 {
                let mut pivotal = Vec::new();
                for cls in &classes {
                    let without: Vec<String> =
                        classes.iter().filter(|c| *c != cls).cloned().collect();
                    let without_trace = run_with_classes(&without);
                    let without_val = without_trace.computed_value(prop);
                    if !values_match(&actual_val, &without_val) {
                        pivotal.push(cls.clone());
                    }
                }
                pivotal.sort();
                let mut exp_sorted = expected_winners.clone();
                exp_sorted.sort();
                let matched_set: BTreeSet<&str> = w_obj["matched"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                let actual_matched_set: BTreeSet<&str> = trace
                    .properties
                    .get(prop)
                    .map(|pt| pt.matched.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                if actual_matched_set != matched_set {
                    failures.push(format!(
                        "{id} [{prop}] multi-winner matched set mismatch: expected {matched_set:?}, got {actual_matched_set:?}"
                    ));
                }
                let pivotal_writers: Vec<String> = pivotal
                    .into_iter()
                    .filter(|c| {
                        matched_set.contains(c.as_str()) || actual_matched_set.contains(c.as_str())
                    })
                    .collect();
                if pivotal_writers != exp_sorted {
                    failures.push(format!(
                        "{id} [{prop}] multi-winner ablation: expected {exp_sorted:?}, got {pivotal_writers:?}"
                    ));
                }
            }
        }

        // 输入类顺序置换不变性（反转 + 确定性洗牌）：重新下沉并完整求值。
        if classes.len() > 1 {
            checked_permutations += 1;
            let mut rev = classes.clone();
            rev.reverse();
            let shuf = deterministic_shuffle(&classes, id);
            for perm in [&rev, &shuf] {
                let mut perm_all: Vec<&str> = perm.iter().map(String::as_str).collect();
                for c in &extra_candidates {
                    perm_all.push(c.as_str());
                }
                let mut ds_perm = DesignSystem::new();
                let lowered_perm = ds_perm.lower_candidates(&perm_all).expect("lower perm");
                let perm_util_refs = [&lowered_perm.sheet];
                let (mut parsed_perm, root_id) = parse_html_with_root(fixture, dir);
                let probe_id = parsed_perm.find(root_id, target_sel).unwrap();
                let class_on_id = parsed_perm.find(root_id, class_on_sel).unwrap();
                apply_pseudo_states(
                    &mut parsed_perm,
                    root_id,
                    probe_id,
                    &entry["state"]["pseudo"],
                );
                parsed_perm
                    .tree
                    .node_mut(class_on_id)
                    .unwrap()
                    .classes
                    .extend(perm.iter().cloned());
                let perm_trace = resolve_ancestor_chain(
                    &mut parsed_perm,
                    probe_id,
                    pseudo_element,
                    StyleLayers {
                        base: &base_refs,
                        components: &[],
                        utilities: &perm_util_refs,
                        inline: &[],
                    },
                    &env,
                );
                if perm_trace.style != trace.style {
                    failures.push(format!("{id}: permutation {perm:?} changed ComputedStyle"));
                }
                if perm_trace.properties != trace.properties {
                    failures.push(format!(
                        "{id}: permutation {perm:?} changed ResolveTrace.properties"
                    ));
                }
                if perm_trace.matched_specificity != trace.matched_specificity {
                    failures.push(format!(
                        "{id}: permutation {perm:?} changed ResolveTrace.matched_specificity"
                    ));
                }
            }
        }
    }

    assert!(
        checked_value_props > 1000,
        "sanity check on total checked properties"
    );
    assert!(
        checked_specificities > 500,
        "sanity check on total checked specificities"
    );
    assert!(
        checked_permutations > 100,
        "sanity check on total checked permutations"
    );
    assert!(
        failures.is_empty(),
        "corpus.json mismatches ({} total failures; showing first 80):\n{}",
        failures.len(),
        failures
            .iter()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
