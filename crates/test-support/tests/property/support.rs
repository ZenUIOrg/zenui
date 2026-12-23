//! property harness 的共享夹具：失败报告、语料字段与手工快照。
//!
//! 每个输入面一个模块；本模块只提供它们共用的机械，避免场景构造与复现
//! 命令在五个目标里各写一份。

use std::fmt::Display;

use zenui_presentation::{
    Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode,
    SnapshotSemantics, SnapshotValue,
};
use zenui_render::{Point, Rect};
use zenui_style::cascade::{CapabilityMatrix, InlineDecl};
use zenui_test_support::fuzz::minimize;

/// overlay 与 viewport 边缘的安全边距；与场景放置使用同一数值。
pub const SAFE_MARGIN: f32 = 8.0;

/// 环境变量允许的最大用例数；防止误设导致 CI 失控。
pub const MAX_CASES: usize = 1_000_000;

/// 一个稳定的快照节点身份；每个用例使用独立的 runtime 编号。
pub fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

/// 读取 `ZENUI_FUZZ_SEED`；未设置时使用套件自己的固定种子。
pub fn seed_from_env(default: u64) -> u64 {
    match std::env::var("ZENUI_FUZZ_SEED") {
        Ok(text) => parse_seed(&text),
        Err(_) => default,
    }
}

/// 读取 `ZENUI_FUZZ_CASES`；未设置时使用套件的 smoke 用例数。
pub fn cases_from_env(default: usize) -> usize {
    match std::env::var("ZENUI_FUZZ_CASES") {
        Ok(text) => {
            let trimmed = text.trim();
            let cases: usize = trimmed
                .parse()
                .unwrap_or_else(|_| panic!("ZENUI_FUZZ_CASES 必须是正整数，收到 {trimmed:?}"));
            assert!(cases > 0, "ZENUI_FUZZ_CASES 必须大于 0");
            cases.min(MAX_CASES)
        }
        Err(_) => default,
    }
}

fn parse_seed(text: &str) -> u64 {
    let trimmed = text.trim();
    let parsed = if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16)
    } else {
        trimmed.parse()
    };
    parsed.unwrap_or_else(|_| {
        panic!("ZENUI_FUZZ_SEED 必须是 u64 或 0x 前缀十六进制，收到 {trimmed:?}")
    })
}

/// 以固定格式报告 property 失败：seed 与用例编码足以复现与最小化。
pub fn fail(suite: &str, seed: u64, case: &str, detail: impl Display) -> ! {
    panic!(
        "property failure\n  suite: {suite}\n  seed: 0x{seed:016x}\n  case: {case}\n  detail: {detail}\n  reproduce: ZENUI_FUZZ_SEED=0x{seed:016x} cargo test --locked -p zenui-test-support --test property {suite} -- --test-threads=1 --nocapture"
    )
}

/// 单个用例的断言结果；失败时补上套件、seed 与编码。
pub fn check(suite: &str, seed: u64, case: &str, result: Result<(), String>) {
    if let Err(detail) = result {
        fail(suite, seed, case, detail);
    }
}

/// 在 unwind 边界内运行一段代码，把 panic 转成带上下文的失败文本。
pub fn caught<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    zenui_core::catch_panic(f).map_err(|info| format!("panic: {}", info.message()))
}

/// 运行一个生成的输入；失败时先收缩再报告原始与最小用例。
///
/// `cost` 必须与 `candidates` 一致：候选只产生严格更小的代价，收缩因此
/// 有限步终止。失败信息同时给出 seed、原始用例与最小用例；几何套件的
/// 最小编码与语料同格式，可直接回放。
#[allow(clippy::too_many_arguments)]
pub fn check_case<T: Clone>(
    suite: &str,
    seed: u64,
    label: &str,
    case: T,
    cost: impl Fn(&T) -> usize,
    candidates: impl Fn(&T) -> Vec<T>,
    encode: impl Fn(&T) -> String,
    verify: impl Fn(&T) -> Result<(), String>,
) {
    let Err(detail) = verify(&case) else {
        return;
    };
    let minimized = minimize(case, cost, candidates, |candidate| {
        verify(candidate).is_err()
    });
    let minimized_detail = verify(&minimized.case)
        .err()
        .unwrap_or_else(|| "the minimized case unexpectedly passed".to_owned());
    fail(
        suite,
        seed,
        label,
        format!(
            "{detail}\n  minimized: {}\n  minimized detail: {minimized_detail}\n  minimizer steps: {}",
            encode(&minimized.case),
            minimized.accepted
        ),
    );
}

/// 一个整数字段的收缩候选：归零，再减半；零没有候选。
pub fn smaller_i32(value: i32) -> Vec<i32> {
    if value == 0 {
        Vec::new()
    } else {
        vec![0, value / 2]
    }
}

/// 把浮点几何断言成有限值。
pub fn finite_rect(rect: Rect) -> Result<(), String> {
    if rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite() && rect.height.is_finite()
    {
        Ok(())
    } else {
        Err(format!("non-finite rect {rect:?}"))
    }
}

/// 近似相等；布局按 1/64 点定点，比较容差覆盖舍入。
pub fn close(left: f32, right: f32) -> bool {
    (left - right).abs() <= 0.01
}

/// viewport 半开区间包含；与场景 `hit_test` 的入口检查一致。
pub fn viewport_contains(width: f32, height: f32, x: f32, y: f32) -> bool {
    Rect::new(0.0, 0.0, width, height).contains(Point::new(x, y))
}

/// 语料的一行 `key=value` 字段集合。
pub struct Fields<'a> {
    pairs: Vec<(&'a str, &'a str)>,
}

impl<'a> Fields<'a> {
    /// 解析以空白分隔的 `key=value`；重复键与缺少 `=` 都显式报错。
    pub fn parse(line: &'a str) -> Result<Self, String> {
        let mut pairs = Vec::new();
        for word in line.split_whitespace() {
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| format!("字段 `{word}` 缺少 `=`"))?;
            if pairs.iter().any(|(existing, _)| *existing == key) {
                return Err(format!("字段 `{key}` 重复"));
            }
            pairs.push((key, value));
        }
        Ok(Self { pairs })
    }

    /// 必填字段。
    pub fn required(&self, key: &str) -> Result<&'a str, String> {
        self.pairs
            .iter()
            .find(|(existing, _)| *existing == key)
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("缺少字段 `{key}`"))
    }

    /// 可选字段。
    pub fn optional(&self, key: &str) -> Option<&'a str> {
        self.pairs
            .iter()
            .find(|(existing, _)| *existing == key)
            .map(|(_, value)| *value)
    }

    /// 必填整数。
    pub fn integer(&self, key: &str) -> Result<i32, String> {
        self.required(key)?
            .parse()
            .map_err(|_| format!("字段 `{key}` 不是整数"))
    }

    /// 必填 `宽x高` 尺寸。
    pub fn size(&self, key: &str) -> Result<(i32, i32), String> {
        let text = self.required(key)?;
        let (width, height) = text
            .split_once('x')
            .ok_or_else(|| format!("字段 `{key}` 不是 `宽x高`"))?;
        Ok((
            width
                .parse()
                .map_err(|_| format!("字段 `{key}` 的宽不是整数"))?,
            height
                .parse()
                .map_err(|_| format!("字段 `{key}` 的高不是整数"))?,
        ))
    }

    /// 必填 `x,y` 坐标。
    pub fn point(&self, key: &str) -> Result<(i32, i32), String> {
        let text = self.required(key)?;
        let (x, y) = text
            .split_once(',')
            .ok_or_else(|| format!("字段 `{key}` 不是 `x,y`"))?;
        Ok((
            x.parse()
                .map_err(|_| format!("字段 `{key}` 的 x 不是整数"))?,
            y.parse()
                .map_err(|_| format!("字段 `{key}` 的 y 不是整数"))?,
        ))
    }
}

/// 一个元素节点；attrs 只放场景已登记的数据属性，样式通过纯 CSS Cascade 内联声明注入。
pub fn element(
    slot: u32,
    tag: &'static str,
    css: &str,
    styles: Vec<String>,
    attrs: Vec<SnapshotAttr>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut parts: Vec<&str> = Vec::with_capacity(styles.len() + 1);
    if !css.trim().is_empty() {
        parts.push(css);
    }
    for s in &styles {
        if !s.trim().is_empty() {
            parts.push(s.as_str());
        }
    }
    let combined = parts.join("; ");
    let inline = if combined.is_empty() {
        Vec::new()
    } else {
        InlineDecl::parse_css(&combined, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("fixture css {combined:?}: {err}"))
    };
    SnapshotNode::Element(
        SnapshotElement::new(
            node(slot),
            tag,
            attrs,
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_inline_decls(inline),
    )
}

/// 一个没有属性的 `view`。
pub fn view(
    slot: u32,
    css: &str,
    styles: Vec<String>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    element(slot, "view", css, styles, Vec::new(), children)
}

/// 固定尺寸的 `view`。
pub fn boxed(
    slot: u32,
    css: &str,
    width: f32,
    height: f32,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    view(
        slot,
        css,
        vec![width_style(width), height_style(height)],
        children,
    )
}

/// 一条文本数据属性。
pub fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Text(value.to_owned()))
}

/// 一条宽度声明。
pub fn width_style(value: f32) -> String {
    format!("width: {value}px")
}

/// 一条高度声明。
pub fn height_style(value: f32) -> String {
    format!("height: {value}px")
}

/// 一条 `left` 偏移声明。
pub fn left_style(value: i32) -> String {
    format!("left: {value}px")
}

/// 一条 `top` 偏移声明。
pub fn top_style(value: i32) -> String {
    format!("top: {value}px")
}

/// 以一组根节点构造快照；revision 固定为 1，重复构建得到同一输入。
pub fn snapshot(roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), 1)
}
