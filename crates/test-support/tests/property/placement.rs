//! overlay 放置：视口、锚点、浮层尺寸、边、对齐、碰撞策略与方向。
//!
//! 每个用例构造一份手工快照并走完整的 `Scene::build_with`。断言读取公开的
//! `ResolvedPlacement` 与最终元素矩形，并按同样的安全边距公式独立重算可用
//! 空间；浮层中心必须出现在命中链中，证明放置、裁剪与命中读取同一份矩形。

use zenui_style::StyleList;

use zenui_presentation::{
    PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotSemantics,
};
use zenui_render::{
    InteractionPaths, Point, Rect, ResolvedPlacement, Scene, SceneEnv, SceneError, Viewport,
};
use zenui_style::Direction;
use zenui_style::vocabulary::{AttrKey, CollisionPolicy, PlacementAlign, PlacementSide};
use zenui_test_support::fuzz::{Rng, corpus_lines};

use crate::support::{
    Fields, SAFE_MARGIN, boxed, cases_from_env, caught, check, check_case, close, element,
    finite_rect, height_style, node, points_style, seed_from_env, smaller_i32, snapshot, text_attr,
    view, viewport_contains, width_style,
};

const SUITE: &str = "placement";
const SEED: u64 = 0x0C1A_55F0_0000_0003;
const DEFAULT_CASES: usize = 96;

const CORPUS: &str = include_str!("corpus/placement.txt");

const ROOT_SLOT: u32 = 1;
const ANCHOR_SLOT: u32 = 2;
const OVERLAY_SLOT: u32 = 3;
const PANEL_SLOT: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Point {
        x: i32,
        y: i32,
    },
    Rect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Case {
    viewport: (i32, i32),
    anchor: Anchor,
    popup: (i32, i32),
    side: PlacementSide,
    align: PlacementAlign,
    collision: CollisionPolicy,
    offset: i32,
    direction: Direction,
}

impl Case {
    fn encode(self) -> String {
        let anchor = match self.anchor {
            Anchor::Point { x, y } => format!("anchor=point@{x},{y}"),
            Anchor::Rect {
                x,
                y,
                width,
                height,
            } => format!("anchor=rect@{x},{y},{width},{height}"),
        };
        let direction = match self.direction {
            Direction::Ltr => "ltr",
            Direction::Rtl => "rtl",
        };
        format!(
            "viewport={}x{} {anchor} popup={}x{} side={} align={} collision={} offset={} direction={direction}",
            self.viewport.0,
            self.viewport.1,
            self.popup.0,
            self.popup.1,
            self.side.name(),
            self.align.name(),
            self.collision.name(),
            self.offset
        )
    }

    fn decode(line: &str) -> Result<Self, String> {
        let fields = Fields::parse(line)?;
        let viewport = fields.size("viewport")?;
        if viewport.0 < 0 || viewport.1 < 0 {
            return Err("viewport size must be non-negative".to_owned());
        }
        let anchor_text = fields.required("anchor")?;
        let anchor = if let Some(rest) = anchor_text.strip_prefix("point@") {
            let (x, y) = parse_pair(rest, "anchor point")?;
            Anchor::Point { x, y }
        } else if let Some(rest) = anchor_text.strip_prefix("rect@") {
            let parts = parse_list(rest, "anchor rect")?;
            if parts.len() != 4 {
                return Err("anchor rect needs x,y,width,height".to_owned());
            }
            if parts[2] < 0 || parts[3] < 0 {
                return Err("anchor rect size must be non-negative".to_owned());
            }
            Anchor::Rect {
                x: parts[0],
                y: parts[1],
                width: parts[2],
                height: parts[3],
            }
        } else {
            return Err("anchor must be point@x,y or rect@x,y,w,h".to_owned());
        };
        let popup = fields.size("popup")?;
        if popup.0 < 0 || popup.1 < 0 {
            return Err("popup size must be non-negative".to_owned());
        }
        let side = PlacementSide::from_name(fields.required("side")?)
            .map_err(|error| error.to_string())?;
        let align = PlacementAlign::from_name(fields.required("align")?)
            .map_err(|error| error.to_string())?;
        let collision = CollisionPolicy::from_name(fields.required("collision")?)
            .map_err(|error| error.to_string())?;
        let offset = fields.integer("offset")?;
        let direction = match fields.optional("direction").unwrap_or("ltr") {
            "ltr" => Direction::Ltr,
            "rtl" => Direction::Rtl,
            other => return Err(format!("unknown direction {other:?}")),
        };
        Ok(Self {
            viewport,
            anchor,
            popup,
            side,
            align,
            collision,
            offset,
            direction,
        })
    }
}

fn parse_pair(text: &str, what: &str) -> Result<(i32, i32), String> {
    let parts = parse_list(text, what)?;
    if parts.len() != 2 {
        return Err(format!("{what} needs x,y"));
    }
    Ok((parts[0], parts[1]))
}

fn parse_list(text: &str, what: &str) -> Result<Vec<i32>, String> {
    text.split(',')
        .map(|part| {
            part.parse()
                .map_err(|_| format!("{what} contains a non-integer: {part:?}"))
        })
        .collect()
}

fn overlay_semantics(case: &Case) -> SnapshotSemantics {
    let mut semantics = SnapshotSemantics::default();
    if matches!(case.anchor, Anchor::Rect { .. }) {
        semantics.apply_relation_node(AttrKey::Anchor, node(ANCHOR_SLOT));
    }
    semantics
}

fn overlay_attrs(case: &Case) -> Vec<SnapshotAttr> {
    let mut attrs = vec![
        text_attr("side", case.side.name()),
        text_attr("align", case.align.name()),
        text_attr("collision", case.collision.name()),
        text_attr("offset", &case.offset.to_string()),
    ];
    if let Anchor::Point { x, y } = case.anchor {
        attrs.push(text_attr("anchor-x", &x.to_string()));
        attrs.push(text_attr("anchor-y", &y.to_string()));
    }
    attrs
}

fn build_snapshot(case: &Case) -> PresentationSnapshot {
    let mut children = Vec::new();
    if let Anchor::Rect {
        x,
        y,
        width,
        height,
    } = case.anchor
    {
        children.push(element(
            ANCHOR_SLOT,
            "view",
            "absolute",
            vec![
                points_style(zenui_style::Property::InsetLeft, x),
                points_style(zenui_style::Property::InsetTop, y),
                width_style(width as f32),
                height_style(height as f32),
            ],
            Vec::new(),
            Vec::new(),
        ));
    }
    let panel = boxed(
        PANEL_SLOT,
        "",
        case.popup.0 as f32,
        case.popup.1 as f32,
        Vec::new(),
    );
    let overlay = SnapshotElement::new(
        node(OVERLAY_SLOT),
        "overlay",
        overlay_attrs(case),
        StyleList::empty(),
        None,
        overlay_semantics(case),
        vec![panel],
    );
    children.push(SnapshotNode::Element(overlay));
    let root = view(
        ROOT_SLOT,
        "relative",
        vec![
            width_style(case.viewport.0 as f32),
            height_style(case.viewport.1 as f32),
        ],
        children,
    );
    snapshot(vec![root])
}

fn build(case: &Case) -> Result<Scene, String> {
    let viewport = Viewport::new(case.viewport.0 as f32, case.viewport.1 as f32, 1.0)
        .map_err(|error| error.to_string())?;
    let env = SceneEnv::default().with_direction(case.direction);
    let snapshot = build_snapshot(case);
    caught(|| Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default()))?
        .map_err(|error| error.to_string())
}

/// 与场景事实相同的可见性规则：空裁剪不可见；正尺寸轴要求正交集，
/// 零尺寸轴按点包含。
fn rect_visible(rect: Rect, viewport: Rect) -> bool {
    if viewport.width <= 0.0 || viewport.height <= 0.0 {
        return false;
    }
    let x_visible = if rect.width > 0.0 {
        rect.x < viewport.right() && rect.right() > viewport.x
    } else {
        rect.x >= viewport.x && rect.x <= viewport.right()
    };
    let y_visible = if rect.height > 0.0 {
        rect.y < viewport.bottom() && rect.bottom() > viewport.y
    } else {
        rect.y >= viewport.y && rect.y <= viewport.bottom()
    };
    x_visible && y_visible
}

fn main_space(side: PlacementSide, anchor: Rect, viewport: Viewport, offset: f32) -> f32 {
    match side {
        PlacementSide::Bottom => viewport.height() - SAFE_MARGIN - (anchor.bottom() + offset),
        PlacementSide::Top => anchor.y - offset - SAFE_MARGIN,
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => {
            viewport.width() - SAFE_MARGIN - (anchor.right() + offset)
        }
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            anchor.x - offset - SAFE_MARGIN
        }
    }
}

fn verify(case: &Case, scene: &Scene) -> Result<(), String> {
    let overlay_id = node(OVERLAY_SLOT);
    let element = scene
        .node(overlay_id)
        .ok_or_else(|| "the overlay is missing from the scene".to_owned())?;
    let rect = element.rect();
    finite_rect(rect)?;
    let placement: ResolvedPlacement = scene
        .placement(overlay_id)
        .ok_or_else(|| "the overlay has no resolved placement".to_owned())?;

    let anchor_rect = match case.anchor {
        Anchor::Point { x, y } => Rect::new(x as f32, y as f32, 0.0, 0.0),
        Anchor::Rect {
            x,
            y,
            width,
            height,
        } => {
            let actual = scene
                .node(node(ANCHOR_SLOT))
                .ok_or_else(|| "the anchor element is missing".to_owned())?
                .rect();
            let expected = Rect::new(x as f32, y as f32, width as f32, height as f32);
            if !close(actual.x, expected.x)
                || !close(actual.y, expected.y)
                || !close(actual.width, expected.width)
                || !close(actual.height, expected.height)
            {
                return Err(format!(
                    "anchor layout {actual:?} does not match the requested rect {expected:?}"
                ));
            }
            actual
        }
    };
    let viewport_rect = Rect::new(0.0, 0.0, case.viewport.0 as f32, case.viewport.1 as f32);

    if placement.anchor_rect() != Some(anchor_rect) {
        return Err(format!(
            "anchor_rect is {:?}, expected {anchor_rect:?}",
            placement.anchor_rect()
        ));
    }
    if placement.align() != case.align {
        return Err(format!(
            "align is {:?}, expected {:?}",
            placement.align(),
            case.align
        ));
    }
    let resolved_side = case.side.resolve(case.direction);
    let expected_side = if placement.flipped() {
        if case.collision != CollisionPolicy::Flip {
            return Err(format!(
                "collision {:?} flipped to {:?}",
                case.collision,
                placement.side()
            ));
        }
        resolved_side.opposite()
    } else {
        resolved_side
    };
    if placement.side() != expected_side {
        return Err(format!(
            "side is {:?}, expected {expected_side:?} (requested {:?}, flipped {})",
            placement.side(),
            case.side,
            placement.flipped()
        ));
    }
    if placement.anchor_visible() != rect_visible(anchor_rect, viewport_rect) {
        return Err(format!(
            "anchor_visible is {} for anchor {anchor_rect:?}",
            placement.anchor_visible()
        ));
    }
    // 未声明碰撞的浮层不做夹取；Ignore 从不翻转。
    if case.collision == CollisionPolicy::Ignore && placement.clamped() {
        return Err("collision none reported a clamped placement".to_owned());
    }

    let offset = case.offset as f32;
    let max_width = (viewport_rect.width - SAFE_MARGIN * 2.0).max(0.0);
    let max_height = (viewport_rect.height - SAFE_MARGIN * 2.0).max(0.0);
    let space = main_space(placement.side(), anchor_rect, scene.viewport(), offset).max(0.0);
    let (expected_width, expected_height) = if placement.inside() {
        (max_width, max_height)
    } else if placement.side().is_vertical() {
        (max_width, space)
    } else {
        (space, max_height)
    };
    if !close(placement.available_width(), expected_width) {
        return Err(format!(
            "available_width is {}, expected {expected_width}",
            placement.available_width()
        ));
    }
    if !close(placement.available_height(), expected_height) {
        return Err(format!(
            "available_height is {}, expected {expected_height}",
            placement.available_height()
        ));
    }
    if !placement.available_width().is_finite() || !placement.available_height().is_finite() {
        return Err("available extents are not finite".to_owned());
    }

    // 碰撞处理后：
    // - 主轴（非 inside-anchor 时）夹在 `[SAFE_MARGIN, max_main]`；inside-anchor 时夹在锚点内；
    // - 交叉轴朝向 `[SAFE_MARGIN, max_cross]` shift，但不越过锚点远端（锚点滚出视口时跟随锚点）。
    if case.collision != CollisionPolicy::Ignore {
        let max_x = (viewport_rect.width - SAFE_MARGIN - rect.width).max(SAFE_MARGIN);
        let max_y = (viewport_rect.height - SAFE_MARGIN - rect.height).max(SAFE_MARGIN);
        if placement.side().is_vertical() {
            if placement.inside() {
                let min_inside = anchor_rect.y;
                let max_inside = (anchor_rect.bottom() - rect.height).max(min_inside);
                if rect.y < min_inside - 0.01 || rect.y > max_inside + 0.01 {
                    return Err(format!(
                        "{rect:?} escaped inside-anchor y range [{min_inside}, {max_inside}]"
                    ));
                }
            } else if rect.y < SAFE_MARGIN - 0.01 || rect.y > max_y + 0.01 {
                return Err(format!(
                    "{rect:?} exceeded main-axis y bounds [{SAFE_MARGIN}, {max_y}]"
                ));
            }
            let cross_min = SAFE_MARGIN.min(anchor_rect.x - rect.width);
            let cross_max = max_x.max(anchor_rect.right());
            if rect.x < cross_min - 0.01 || rect.x > cross_max + 0.01 {
                return Err(format!(
                    "{rect:?} escaped cross-axis x bounds [{cross_min}, {cross_max}]"
                ));
            }
            if anchor_rect.right() >= SAFE_MARGIN - 0.01
                && anchor_rect.x - rect.width <= max_x + 0.01
                && (rect.x < SAFE_MARGIN - 0.01 || rect.x > max_x + 0.01)
            {
                return Err(format!(
                    "{rect:?} did not stay inside safe x margin [{SAFE_MARGIN}, {max_x}] for on-screen anchor"
                ));
            }
        } else {
            if placement.inside() {
                let min_inside = anchor_rect.x;
                let max_inside = (anchor_rect.right() - rect.width).max(min_inside);
                if rect.x < min_inside - 0.01 || rect.x > max_inside + 0.01 {
                    return Err(format!(
                        "{rect:?} escaped inside-anchor x range [{min_inside}, {max_inside}]"
                    ));
                }
            } else if rect.x < SAFE_MARGIN - 0.01 || rect.x > max_x + 0.01 {
                return Err(format!(
                    "{rect:?} exceeded main-axis x bounds [{SAFE_MARGIN}, {max_x}]"
                ));
            }
            let cross_min = SAFE_MARGIN.min(anchor_rect.y - rect.height);
            let cross_max = max_y.max(anchor_rect.bottom());
            if rect.y < cross_min - 0.01 || rect.y > cross_max + 0.01 {
                return Err(format!(
                    "{rect:?} escaped cross-axis y bounds [{cross_min}, {cross_max}]"
                ));
            }
            if anchor_rect.bottom() >= SAFE_MARGIN - 0.01
                && anchor_rect.y - rect.height <= max_y + 0.01
                && (rect.y < SAFE_MARGIN - 0.01 || rect.y > max_y + 0.01)
            {
                return Err(format!(
                    "{rect:?} did not stay inside safe y margin [{SAFE_MARGIN}, {max_y}] for on-screen anchor"
                ));
            }
        }
    }

    if rect.width > 0.0 && rect.height > 0.0 {
        let center = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        if viewport_contains(
            viewport_rect.width,
            viewport_rect.height,
            center.x,
            center.y,
        ) {
            let chain = scene
                .hit_chain(center)
                .ok_or_else(|| format!("the overlay center {center:?} misses everything"))?;
            if !chain
                .levels()
                .iter()
                .any(|level| level.node() == overlay_id)
            {
                return Err(format!(
                    "the overlay is not on the hit chain at its center {center:?}: {:?}",
                    chain
                        .levels()
                        .iter()
                        .map(|level| level.node())
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    Ok(())
}

fn verify_build(case: &Case) -> Result<(), String> {
    let scene = build(case)?;
    verify(case, &scene)
}

fn generated(rng: &mut Rng) -> Case {
    let viewports = [
        (400, 300),
        (640, 480),
        (220, 180),
        (16, 16),
        (1, 1),
        (0, 0),
        (1280, 720),
    ];
    let viewport = *rng.pick(&viewports);
    let anchor = if rng.boolean() {
        Anchor::Point {
            x: rng.range_i32(-100, viewport.0 + 100),
            y: rng.range_i32(-100, viewport.1 + 100),
        }
    } else {
        Anchor::Rect {
            x: rng.range_i32(-50, viewport.0),
            y: rng.range_i32(-50, viewport.1),
            width: rng.range_i32(0, 200),
            height: rng.range_i32(0, 120),
        }
    };
    let popup_steps = [0, 1, 8, 40, 120, 400, 900];
    let popup = (*rng.pick(&popup_steps), *rng.pick(&popup_steps));
    let sides = [
        PlacementSide::Top,
        PlacementSide::Bottom,
        PlacementSide::Left,
        PlacementSide::Right,
        PlacementSide::Start,
        PlacementSide::End,
        PlacementSide::InlineStart,
        PlacementSide::InlineEnd,
    ];
    let aligns = [
        PlacementAlign::Start,
        PlacementAlign::Center,
        PlacementAlign::End,
    ];
    let collisions = [
        CollisionPolicy::Flip,
        CollisionPolicy::Clamp,
        CollisionPolicy::Ignore,
    ];
    let offsets = [-32, -8, -1, 0, 4, 8, 16, 64, 1000];
    Case {
        viewport,
        anchor,
        popup,
        side: *rng.pick(&sides),
        align: *rng.pick(&aligns),
        collision: *rng.pick(&collisions),
        offset: *rng.pick(&offsets),
        direction: if rng.boolean() {
            Direction::Ltr
        } else {
            Direction::Rtl
        },
    }
}

fn magnitude(value: i32) -> u64 {
    u64::from(value.unsigned_abs())
}

fn cost(case: &Case) -> usize {
    let anchor = match case.anchor {
        Anchor::Point { x, y } => magnitude(x) + magnitude(y),
        Anchor::Rect {
            x,
            y,
            width,
            height,
        } => magnitude(x) + magnitude(y) + magnitude(width) + magnitude(height),
    };
    let total = magnitude(case.viewport.0)
        + magnitude(case.viewport.1)
        + magnitude(case.popup.0)
        + magnitude(case.popup.1)
        + magnitude(case.offset)
        + anchor;
    usize::try_from(total).unwrap_or(usize::MAX)
}

fn variants(case: &Case, values: Vec<i32>, mut set: impl FnMut(&mut Case, i32)) -> Vec<Case> {
    values
        .into_iter()
        .map(|value| {
            let mut candidate = *case;
            set(&mut candidate, value);
            candidate
        })
        .collect()
}

fn candidates(case: &Case) -> Vec<Case> {
    let mut candidates = Vec::new();
    candidates.extend(variants(case, smaller_i32(case.viewport.0), |c, v| {
        c.viewport.0 = v;
    }));
    candidates.extend(variants(case, smaller_i32(case.viewport.1), |c, v| {
        c.viewport.1 = v;
    }));
    candidates.extend(variants(case, smaller_i32(case.popup.0), |c, v| {
        c.popup.0 = v;
    }));
    candidates.extend(variants(case, smaller_i32(case.popup.1), |c, v| {
        c.popup.1 = v;
    }));
    candidates.extend(variants(case, smaller_i32(case.offset), |c, v| {
        c.offset = v;
    }));
    match case.anchor {
        Anchor::Point { x, y } => {
            candidates.extend(variants(case, smaller_i32(x), |c, v| {
                if let Anchor::Point { x, .. } = &mut c.anchor {
                    *x = v;
                }
            }));
            candidates.extend(variants(case, smaller_i32(y), |c, v| {
                if let Anchor::Point { y, .. } = &mut c.anchor {
                    *y = v;
                }
            }));
        }
        Anchor::Rect {
            x,
            y,
            width,
            height,
        } => {
            candidates.extend(variants(case, smaller_i32(x), |c, v| {
                if let Anchor::Rect { x, .. } = &mut c.anchor {
                    *x = v;
                }
            }));
            candidates.extend(variants(case, smaller_i32(y), |c, v| {
                if let Anchor::Rect { y, .. } = &mut c.anchor {
                    *y = v;
                }
            }));
            candidates.extend(variants(case, smaller_i32(width), |c, v| {
                if let Anchor::Rect { width, .. } = &mut c.anchor {
                    *width = v;
                }
            }));
            candidates.extend(variants(case, smaller_i32(height), |c, v| {
                if let Anchor::Rect { height, .. } = &mut c.anchor {
                    *height = v;
                }
            }));
        }
    }
    candidates
}

#[test]
fn the_corpus_places_within_its_viewport() {
    let seed = seed_from_env(SEED);
    for line in corpus_lines(CORPUS) {
        let case = format!("line {}: {}", line.line(), line.text());
        let result = (|| {
            let decoded = Case::decode(line.text())?;
            verify_build(&decoded)
        })();
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn generated_placements_stay_finite_and_inside_the_margins() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let mut rng = Rng::new(seed);
    for index in 0..cases {
        let case = generated(&mut rng);
        let label = format!("case {index}: {}", case.encode());
        check_case(
            SUITE,
            seed,
            &label,
            case,
            cost,
            candidates,
            |case| case.encode(),
            verify_build,
        );
    }
}

#[test]
fn generated_placements_are_reproducible_from_the_seed() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let mut first = Rng::new(seed);
    let mut second = Rng::new(seed);
    for index in 0..cases {
        let left = generated(&mut first).encode();
        let right = generated(&mut second).encode();
        assert_eq!(left, right, "case {index} diverged for seed {seed:#x}");
    }
}

#[test]
fn repeated_builds_produce_the_same_placement() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES.min(32));
    let mut rng = Rng::new(seed);
    for index in 0..cases {
        let case = generated(&mut rng);
        let encoded = format!("case {index}: {}", case.encode());
        let result = (|| {
            let first = build(&case)?;
            let second = build(&case)?;
            let first_rect = first.node(node(OVERLAY_SLOT)).map(|element| element.rect());
            let second_rect = second
                .node(node(OVERLAY_SLOT))
                .map(|element| element.rect());
            if first_rect != second_rect {
                return Err(format!("rect {first_rect:?} != {second_rect:?}"));
            }
            let first_placement = first.placement(node(OVERLAY_SLOT));
            let second_placement = second.placement(node(OVERLAY_SLOT));
            if first_placement != second_placement {
                return Err(format!(
                    "placement {first_placement:?} != {second_placement:?}"
                ));
            }
            Ok(())
        })();
        check(SUITE, seed, &encoded, result);
    }
}

#[test]
fn zero_and_tiny_viewports_never_panic() {
    let seed = seed_from_env(SEED);
    for viewport in [(0, 0), (1, 1), (8, 8), (15, 15), (16, 16)] {
        for side in [
            PlacementSide::Top,
            PlacementSide::Bottom,
            PlacementSide::Left,
            PlacementSide::Right,
        ] {
            let case = Case {
                viewport,
                anchor: Anchor::Point { x: 0, y: 0 },
                popup: (120, 80),
                side,
                align: PlacementAlign::Start,
                collision: CollisionPolicy::Flip,
                offset: 0,
                direction: Direction::Ltr,
            };
            let encoded = format!("tiny {}", case.encode());
            let result = match caught(|| build(&case)) {
                Ok(Ok(scene)) => {
                    let rect = scene.node(node(OVERLAY_SLOT)).map(|element| element.rect());
                    match rect {
                        Some(rect) => finite_rect(rect),
                        None => Ok(()),
                    }
                }
                Ok(Err(_)) => Ok(()),
                Err(detail) => Err(detail),
            };
            check(SUITE, seed, &encoded, result);
        }
    }
}

#[test]
fn extreme_offsets_and_offscreen_anchors_stay_finite() {
    let seed = seed_from_env(SEED);
    for offset in [-1_000_000_000, 1_000_000_000] {
        for anchor in [
            Anchor::Point { x: -500, y: -500 },
            Anchor::Point { x: 900, y: 800 },
            Anchor::Rect {
                x: -300,
                y: -300,
                width: 40,
                height: 40,
            },
        ] {
            for collision in [
                CollisionPolicy::Flip,
                CollisionPolicy::Clamp,
                CollisionPolicy::Ignore,
            ] {
                let case = Case {
                    viewport: (400, 300),
                    anchor,
                    popup: (120, 80),
                    side: PlacementSide::Bottom,
                    align: PlacementAlign::Center,
                    collision,
                    offset,
                    direction: Direction::Ltr,
                };
                let encoded = format!("extreme {}", case.encode());
                check(SUITE, seed, &encoded, verify_build(&case));
            }
        }
    }
}

#[test]
fn non_finite_viewports_are_explicit_errors() {
    let seed = seed_from_env(SEED);
    for (width, height, scale) in [
        (f32::NAN, 300.0, 1.0),
        (400.0, f32::INFINITY, 1.0),
        (400.0, 300.0, 0.0),
        (400.0, 300.0, f32::NAN),
        (-1.0, 300.0, 1.0),
        (400.0, -1.0, 1.0),
    ] {
        let case = format!("viewport {width}x{height}@{scale}");
        let result = match caught(|| Viewport::new(width, height, scale)) {
            Ok(Ok(_)) => Err("an invalid viewport was accepted".to_owned()),
            Ok(Err(_)) => Ok(()),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn invalid_placement_attributes_are_explicit_errors() {
    let seed = seed_from_env(SEED);
    let invalid = [
        ("offset", "NaN"),
        ("offset", "inf"),
        ("offset", "-inf"),
        ("offset", "1e9999"),
        ("offset", ""),
        ("side", "outside"),
        ("align", "middle"),
        ("collision", "push"),
        ("anchor-x", "5"),
        ("anchor-x", "not-a-number"),
    ];
    for (name, value) in invalid {
        let mut attrs = Vec::new();
        if name != "side" {
            attrs.push(text_attr("side", "bottom"));
        }
        attrs.push(text_attr(name, value));
        if name != "anchor-x" {
            attrs.push(text_attr("anchor-x", "10"));
            attrs.push(text_attr("anchor-y", "10"));
        }
        let overlay = SnapshotElement::new(
            node(OVERLAY_SLOT),
            "overlay",
            attrs,
            StyleList::empty(),
            None,
            SnapshotSemantics::default(),
            vec![boxed(PANEL_SLOT, "", 40.0, 40.0, Vec::new())],
        );
        let root = view(
            ROOT_SLOT,
            "relative",
            vec![width_style(400.0), height_style(300.0)],
            vec![SnapshotNode::Element(overlay)],
        );
        let snapshot = snapshot(vec![root]);
        let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
        let case = format!("attr {name}={value:?}");
        let result = match caught(|| {
            Scene::build_with(
                &snapshot,
                viewport,
                &SceneEnv::default(),
                &InteractionPaths::default(),
            )
        }) {
            Ok(Err(SceneError::InvalidPlacement { .. })) => Ok(()),
            Ok(Err(other)) => Err(format!("expected InvalidPlacement, got {other}")),
            Ok(Ok(_)) => Err("invalid placement attribute was accepted".to_owned()),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn rtl_mirrors_logical_sides_and_vertical_alignment_while_keeping_physical_sides() {
    let seed = seed_from_env(SEED);
    for side in [
        PlacementSide::Top,
        PlacementSide::Bottom,
        PlacementSide::Left,
        PlacementSide::Right,
        PlacementSide::Start,
        PlacementSide::End,
        PlacementSide::InlineStart,
        PlacementSide::InlineEnd,
    ] {
        for align in [
            PlacementAlign::Start,
            PlacementAlign::Center,
            PlacementAlign::End,
        ] {
            let ltr_case = Case {
                viewport: (400, 300),
                anchor: Anchor::Point { x: 200, y: 150 },
                popup: (120, 80),
                side,
                align,
                collision: CollisionPolicy::Flip,
                offset: 4,
                direction: Direction::Ltr,
            };
            let rtl_case = Case {
                direction: Direction::Rtl,
                ..ltr_case
            };
            let mirrored_ltr = Case {
                side: if side.is_logical() {
                    side.opposite()
                } else {
                    side
                },
                align: if side.is_vertical() {
                    match align {
                        PlacementAlign::Start => PlacementAlign::End,
                        PlacementAlign::End => PlacementAlign::Start,
                        PlacementAlign::Center => PlacementAlign::Center,
                    }
                } else {
                    align
                },
                ..ltr_case
            };
            let encoded = format!("rtl {}", ltr_case.encode());
            let result = (|| {
                let rtl = build(&rtl_case)?;
                let expected = build(&mirrored_ltr)?;
                let rtl_rect = rtl.node(node(OVERLAY_SLOT)).map(|element| element.rect());
                let expected_rect = expected
                    .node(node(OVERLAY_SLOT))
                    .map(|element| element.rect());
                if rtl_rect != expected_rect {
                    return Err(format!("RTL {rtl_rect:?} != expected {expected_rect:?}"));
                }
                let rtl_side = rtl.placement(node(OVERLAY_SLOT)).map(|p| p.side());
                let expected_side = expected.placement(node(OVERLAY_SLOT)).map(|p| p.side());
                if rtl_side != expected_side {
                    return Err(format!(
                        "RTL side {rtl_side:?} != expected {expected_side:?}"
                    ));
                }
                Ok(())
            })();
            check(SUITE, seed, &encoded, result);
        }
    }
}

#[test]
fn duplicate_node_ids_never_panic() {
    let seed = seed_from_env(SEED);
    let duplicate = node(OVERLAY_SLOT);
    let overlay = SnapshotElement::new(
        duplicate,
        "overlay",
        vec![
            text_attr("side", "bottom"),
            text_attr("anchor-x", "10"),
            text_attr("anchor-y", "10"),
        ],
        StyleList::empty(),
        None,
        SnapshotSemantics::default(),
        vec![boxed(PANEL_SLOT, "", 40.0, 40.0, Vec::new())],
    );
    let second = SnapshotElement::new(
        duplicate,
        "overlay",
        vec![
            text_attr("side", "top"),
            text_attr("anchor-x", "20"),
            text_attr("anchor-y", "20"),
        ],
        StyleList::empty(),
        None,
        SnapshotSemantics::default(),
        vec![boxed(PANEL_SLOT + 1, "", 30.0, 30.0, Vec::new())],
    );
    let root = view(
        ROOT_SLOT,
        "relative",
        vec![width_style(400.0), height_style(300.0)],
        vec![
            SnapshotNode::Element(overlay),
            SnapshotNode::Element(second),
        ],
    );
    let snapshot = snapshot(vec![root]);
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let result = match caught(|| {
        Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
        )
    }) {
        Ok(Ok(scene)) => {
            if scene.elements().iter().any(|element| {
                let rect = element.rect();
                !rect.x.is_finite()
                    || !rect.y.is_finite()
                    || !rect.width.is_finite()
                    || !rect.height.is_finite()
            }) {
                Err("duplicate ids produced a non-finite rect".to_owned())
            } else {
                Ok(())
            }
        }
        Ok(Err(_)) => Ok(()),
        Err(detail) => Err(detail),
    };
    check(SUITE, seed, "duplicate overlay ids", result);
}
