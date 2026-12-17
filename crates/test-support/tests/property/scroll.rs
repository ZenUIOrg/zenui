//! 滚动几何：每轴内容范围、夹取、隐藏轴与根滚动。
//!
//! 容器偏移是宿主环境输入；场景在构建时把它夹到 `[0, max]`。本套件对任意
//! 请求偏移验证公开的 `ScrollContainer` 度量与夹取结果，并独立重算最大值；
//! 根滚动的实际偏移同样必须落在场景报告的范围内。

use zenui_presentation::PresentationSnapshot;
use zenui_render::{InteractionPaths, Scene, SceneEnv, ScrollAxis, ScrollOffset, Viewport};
use zenui_style::{Condition, Overflow, StyleDeclaration, StyleValue};
use zenui_test_support::fuzz::{Rng, corpus_lines};

use crate::support::{
    Fields, boxed, cases_from_env, caught, check, check_case, close, element, finite_rect,
    height_style, node, points_style, seed_from_env, smaller_i32, snapshot, view,
    viewport_contains, width_style,
};

const SUITE: &str = "scroll";
const SEED: u64 = 0x0C1A_55F0_0000_0004;
const DEFAULT_CASES: usize = 96;

const CORPUS: &str = include_str!("corpus/scroll.txt");

const ROOT_SLOT: u32 = 1;
const CONTAINER_SLOT: u32 = 2;
const CONTENT_SLOT: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Case {
    viewport: (i32, i32),
    container: (i32, i32),
    content: (i32, i32),
    overflow_x: Overflow,
    overflow_y: Overflow,
    requested: (i32, i32),
}

fn overflow_name(overflow: Overflow) -> &'static str {
    match overflow {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Clip => "clip",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

/// 一条溢出声明；用例直接按类型化取值构造，不经过 class 字面量。
fn overflow_style(property: zenui_style::Property, overflow: Overflow) -> StyleDeclaration {
    StyleDeclaration::new(property, StyleValue::Overflow(overflow), Condition::BASE)
}

fn overflow_from_name(name: &str) -> Result<Overflow, String> {
    Ok(match name {
        "visible" => Overflow::Visible,
        "hidden" => Overflow::Hidden,
        "clip" => Overflow::Clip,
        "scroll" => Overflow::Scroll,
        "auto" => Overflow::Auto,
        other => return Err(format!("unknown overflow mode {other:?}")),
    })
}

impl Case {
    fn encode(self) -> String {
        format!(
            "viewport={}x{} container={}x{} content={}x{} overflow_x={} overflow_y={} requested={},{}",
            self.viewport.0,
            self.viewport.1,
            self.container.0,
            self.container.1,
            self.content.0,
            self.content.1,
            overflow_name(self.overflow_x),
            overflow_name(self.overflow_y),
            self.requested.0,
            self.requested.1
        )
    }

    fn decode(line: &str) -> Result<Self, String> {
        let fields = Fields::parse(line)?;
        let viewport = fields.size("viewport")?;
        let container = fields.size("container")?;
        let content = fields.size("content")?;
        for (what, size) in [
            ("viewport", viewport),
            ("container", container),
            ("content", content),
        ] {
            if size.0 < 0 || size.1 < 0 {
                return Err(format!("{what} size must be non-negative"));
            }
        }
        Ok(Self {
            viewport,
            container,
            content,
            overflow_x: overflow_from_name(fields.required("overflow_x")?)?,
            overflow_y: overflow_from_name(fields.required("overflow_y")?)?,
            requested: fields.point("requested")?,
        })
    }
}

fn build_snapshot(case: &Case) -> PresentationSnapshot {
    let content = element(
        CONTENT_SLOT,
        "view",
        "absolute left-0 top-0",
        vec![
            points_style(zenui_style::Property::InsetLeft, 0),
            points_style(zenui_style::Property::InsetTop, 0),
            width_style(case.content.0 as f32),
            height_style(case.content.1 as f32),
        ],
        Vec::new(),
        Vec::new(),
    );
    let container = element(
        CONTAINER_SLOT,
        "view",
        "absolute left-0 top-0",
        vec![
            overflow_style(zenui_style::Property::OverflowX, case.overflow_x),
            overflow_style(zenui_style::Property::OverflowY, case.overflow_y),
            width_style(case.container.0 as f32),
            height_style(case.container.1 as f32),
        ],
        Vec::new(),
        vec![content],
    );
    let root = view(
        ROOT_SLOT,
        "relative",
        vec![
            width_style(case.viewport.0 as f32),
            height_style(case.viewport.1 as f32),
        ],
        vec![container],
    );
    snapshot(vec![root])
}

fn build(case: &Case) -> Result<Scene, String> {
    let viewport = Viewport::new(case.viewport.0 as f32, case.viewport.1 as f32, 1.0)
        .map_err(|error| error.to_string())?;
    let env = SceneEnv::default().with_scroll_offsets([(
        node(CONTAINER_SLOT),
        ScrollOffset::new(case.requested.0, case.requested.1),
    )]);
    let snapshot = build_snapshot(case);
    caught(|| Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default()))?
        .map_err(|error| error.to_string())
}

fn expected_max(scrollable: bool, content: f32, viewport: f32) -> i32 {
    if scrollable {
        (content - viewport).max(0.0).floor() as i32
    } else {
        0
    }
}

fn verify(case: &Case, scene: &Scene) -> Result<(), String> {
    let container = scene.scroll_container(Some(node(CONTAINER_SLOT)));
    let declared_scrollable = case.overflow_x.is_scrollable() || case.overflow_y.is_scrollable();
    if !declared_scrollable {
        if container.is_some() {
            return Err("a container without a scrollable axis was published".to_owned());
        }
        return Ok(());
    }
    let container = container.ok_or_else(|| "the scrollable container is missing".to_owned())?;
    finite_rect(container.border_box())?;
    finite_rect(container.padding_box())?;
    if container.padding_box().x < container.border_box().x - 0.01
        || container.padding_box().y < container.border_box().y - 0.01
        || container.padding_box().width > container.border_box().width + 0.01
        || container.padding_box().height > container.border_box().height + 0.01
    {
        return Err(format!(
            "padding box {:?} is not inside the border box {:?}",
            container.padding_box(),
            container.border_box()
        ));
    }

    let content_width = (case.content.0 as f32).max(case.container.0 as f32);
    let content_height = (case.content.1 as f32).max(case.container.1 as f32);
    if !close(container.content_width(), content_width) {
        return Err(format!(
            "content_width is {}, expected {content_width}",
            container.content_width()
        ));
    }
    if !close(container.content_height(), content_height) {
        return Err(format!(
            "content_height is {}, expected {content_height}",
            container.content_height()
        ));
    }
    if container.content_width() < container.padding_box().width - 0.01
        || container.content_height() < container.padding_box().height - 0.01
    {
        return Err("content extent is smaller than the padding box".to_owned());
    }

    let expected_x = expected_max(
        container.accepts_horizontal(),
        container.content_width(),
        container.padding_box().width,
    );
    let expected_y = expected_max(
        container.accepts_vertical(),
        container.content_height(),
        container.padding_box().height,
    );
    if container.max_offset() != ScrollOffset::new(expected_x, expected_y) {
        return Err(format!(
            "max_offset is {:?}, expected ({expected_x}, {expected_y})",
            container.max_offset()
        ));
    }
    if !container.accepts_horizontal() && container.max_offset().x() != 0 {
        return Err("an axis that rejects scrolling reports a positive max".to_owned());
    }
    if !container.accepts_vertical() && container.max_offset().y() != 0 {
        return Err("an axis that rejects scrolling reports a positive max".to_owned());
    }

    let expected_offset = ScrollOffset::new(
        case.requested.0.clamp(0, expected_x),
        case.requested.1.clamp(0, expected_y),
    );
    if container.offset() != expected_offset {
        return Err(format!(
            "offset is {:?}, expected {expected_offset:?} for request {:?}",
            container.offset(),
            case.requested
        ));
    }
    if container.clamp(ScrollOffset::new(case.requested.0, case.requested.1)) != container.offset()
    {
        return Err("clamp(requested) disagrees with the applied offset".to_owned());
    }
    if container.clamp(container.offset()) != container.offset() {
        return Err("clamping an applied offset moved it".to_owned());
    }
    for extra in [
        ScrollOffset::new(i32::MIN, i32::MIN),
        ScrollOffset::new(i32::MAX, i32::MAX),
        ScrollOffset::new(-1, -1),
        ScrollOffset::new(
            container.max_offset().x() + 1,
            container.max_offset().y() + 1,
        ),
    ] {
        let clamped = container.clamp(extra);
        if clamped.x() < 0
            || clamped.y() < 0
            || clamped.x() > container.max_offset().x()
            || clamped.y() > container.max_offset().y()
        {
            return Err(format!(
                "clamp({extra:?}) escaped [0, {:?}]: {clamped:?}",
                container.max_offset()
            ));
        }
        if container.clamp(clamped) != clamped {
            return Err("clamp is not idempotent".to_owned());
        }
    }

    for axis in [ScrollAxis::Vertical, ScrollAxis::Horizontal] {
        let (offset, max, extent, content) = match axis {
            ScrollAxis::Vertical => (
                container.offset().y(),
                container.max_offset().y(),
                container.padding_box().height,
                container.content_height(),
            ),
            ScrollAxis::Horizontal => (
                container.offset().x(),
                container.max_offset().x(),
                container.padding_box().width,
                container.content_width(),
            ),
        };
        if container.axis_offset(axis) != offset
            || container.axis_max(axis) != max
            || !close(container.viewport_extent(axis), extent)
            || !close(container.content_extent(axis), content)
        {
            return Err(format!(
                "axis {axis:?} accessors disagree with the 2D metrics"
            ));
        }
        let accepts = match axis {
            ScrollAxis::Vertical => container.accepts_vertical(),
            ScrollAxis::Horizontal => container.accepts_horizontal(),
        };
        if container.axis_scrollable(axis) != accepts {
            return Err(format!(
                "axis_scrollable disagrees with accepts for {axis:?}"
            ));
        }
    }

    let root = scene
        .scroll_container(None)
        .ok_or_else(|| "the window root has no scroll metrics".to_owned())?;
    if root.offset().y() != scene.scroll_offset() {
        return Err("root container offset disagrees with Scene::scroll_offset".to_owned());
    }
    if root.max_offset().y() != scene.max_scroll_offset() {
        return Err("root container max disagrees with Scene::max_scroll_offset".to_owned());
    }
    if scene.scroll_offset() < 0 || scene.scroll_offset() > scene.max_scroll_offset() {
        return Err(format!(
            "root offset {} escapes [0, {}]",
            scene.scroll_offset(),
            scene.max_scroll_offset()
        ));
    }
    Ok(())
}

fn verify_build(case: &Case) -> Result<(), String> {
    let scene = build(case)?;
    verify(case, &scene)
}

fn generated(rng: &mut Rng) -> Case {
    let viewports = [(400, 300), (640, 480), (220, 180), (0, 0), (1280, 720)];
    let viewport = *rng.pick(&viewports);
    let overflow_values = [Overflow::Auto, Overflow::Scroll, Overflow::Hidden];
    let requested = if rng.below(16) == 0 {
        *rng.pick(&[(i32::MIN, i32::MAX), (i32::MAX, i32::MIN), (-1, -1)])
    } else {
        (rng.range_i32(-100, 1000), rng.range_i32(-100, 1000))
    };
    Case {
        viewport,
        container: (rng.range_i32(0, 450), rng.range_i32(0, 350)),
        content: (rng.range_i32(0, 900), rng.range_i32(0, 900)),
        overflow_x: *rng.pick(&overflow_values),
        overflow_y: *rng.pick(&overflow_values),
        requested,
    }
}

fn magnitude(value: i32) -> u64 {
    u64::from(value.unsigned_abs())
}

fn cost(case: &Case) -> usize {
    let total = magnitude(case.viewport.0)
        + magnitude(case.viewport.1)
        + magnitude(case.container.0)
        + magnitude(case.container.1)
        + magnitude(case.content.0)
        + magnitude(case.content.1)
        + magnitude(case.requested.0)
        + magnitude(case.requested.1);
    usize::try_from(total).unwrap_or(usize::MAX)
}

fn candidates(case: &Case) -> Vec<Case> {
    let mut candidates = Vec::new();
    for (field, values) in [
        (0, smaller_i32(case.viewport.0)),
        (1, smaller_i32(case.viewport.1)),
        (2, smaller_i32(case.container.0)),
        (3, smaller_i32(case.container.1)),
        (4, smaller_i32(case.content.0)),
        (5, smaller_i32(case.content.1)),
        (6, smaller_i32(case.requested.0)),
        (7, smaller_i32(case.requested.1)),
    ] {
        for value in values {
            let mut candidate = *case;
            match field {
                0 => candidate.viewport.0 = value,
                1 => candidate.viewport.1 = value,
                2 => candidate.container.0 = value,
                3 => candidate.container.1 = value,
                4 => candidate.content.0 = value,
                5 => candidate.content.1 = value,
                6 => candidate.requested.0 = value,
                _ => candidate.requested.1 = value,
            }
            candidates.push(candidate);
        }
    }
    candidates
}

#[test]
fn the_corpus_clamps_every_requested_offset() {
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
fn generated_scroll_geometry_clamps_offsets() {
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
fn generated_scroll_cases_are_reproducible_from_the_seed() {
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
fn repeated_builds_report_the_same_offsets() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES.min(24));
    let mut rng = Rng::new(seed);
    for index in 0..cases {
        let case = generated(&mut rng);
        let encoded = format!("case {index}: {}", case.encode());
        let result = (|| {
            let first = build(&case)?;
            let second = build(&case)?;
            let first_metrics = first
                .scroll_container(Some(node(CONTAINER_SLOT)))
                .map(|container| (container.offset(), container.max_offset()));
            let second_metrics = second
                .scroll_container(Some(node(CONTAINER_SLOT)))
                .map(|container| (container.offset(), container.max_offset()));
            if first_metrics != second_metrics {
                return Err(format!(
                    "container metrics {first_metrics:?} != {second_metrics:?}"
                ));
            }
            if first.scroll_offset() != second.scroll_offset()
                || first.max_scroll_offset() != second.max_scroll_offset()
            {
                return Err("root scroll metrics diverged".to_owned());
            }
            Ok(())
        })();
        check(SUITE, seed, &encoded, result);
    }
}

#[test]
fn the_window_root_clamps_its_requested_offset() {
    let seed = seed_from_env(SEED);
    let root = view(
        ROOT_SLOT,
        "flex-col",
        Vec::new(),
        vec![
            boxed(2, "", 200.0, 400.0, Vec::new()),
            boxed(3, "", 200.0, 400.0, Vec::new()),
        ],
    );
    let snapshot = snapshot(vec![root]);
    let viewport = Viewport::new(300.0, 300.0, 1.0).expect("viewport");
    for requested in [-1000, -1, 0, 1, 100, 10_000, i32::MAX, i32::MIN] {
        let env = SceneEnv::default().with_scroll_offset(requested);
        let case = format!("root offset {requested}");
        let result = match caught(|| {
            Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
        }) {
            Ok(Ok(scene)) => {
                let max = scene.max_scroll_offset();
                let expected = requested.clamp(0, max);
                if max < 0 {
                    Err(format!("negative max scroll offset {max}"))
                } else if scene.scroll_offset() != expected {
                    Err(format!(
                        "root offset {} != clamp({requested}, 0, {max})",
                        scene.scroll_offset()
                    ))
                } else if max == 0 && requested > 0 {
                    Err("a tall page reports no scroll range".to_owned())
                } else {
                    Ok(())
                }
            }
            Ok(Err(error)) => Err(format!("root build failed: {error}")),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn zero_viewport_never_panics() {
    let seed = seed_from_env(SEED);
    for overflow in [Overflow::Auto, Overflow::Scroll, Overflow::Hidden] {
        let case = Case {
            viewport: (0, 0),
            container: (100, 80),
            content: (300, 200),
            overflow_x: overflow,
            overflow_y: overflow,
            requested: (50, 60),
        };
        let encoded = format!("zero viewport {}", case.encode());
        let result = match caught(|| build(&case)) {
            Ok(Ok(scene)) => {
                let root = scene
                    .scroll_container(None)
                    .ok_or_else(|| "missing root metrics".to_owned());
                match root {
                    Ok(root) => {
                        let offset = scene.scroll_offset();
                        if offset < 0 || offset > scene.max_scroll_offset() {
                            Err("root offset escaped its range".to_owned())
                        } else if root.max_offset().y() != scene.max_scroll_offset() {
                            Err("root max disagrees".to_owned())
                        } else {
                            Ok(())
                        }
                    }
                    Err(detail) => Err(detail),
                }
            }
            Ok(Err(_)) => Ok(()),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &encoded, result);
    }
}

#[test]
fn hidden_axes_never_publish_a_scroll_container() {
    let seed = seed_from_env(SEED);
    let case = Case {
        viewport: (400, 300),
        container: (200, 150),
        content: (500, 700),
        overflow_x: Overflow::Hidden,
        overflow_y: Overflow::Hidden,
        requested: (40, 50),
    };
    let encoded = case.encode();
    check(SUITE, seed, &encoded, verify_build(&case));
}

#[test]
fn hit_geometry_shifts_with_the_applied_offset() {
    let seed = seed_from_env(SEED);
    let case = Case {
        viewport: (400, 300),
        container: (200, 150),
        content: (500, 700),
        overflow_x: Overflow::Auto,
        overflow_y: Overflow::Auto,
        requested: (30, 60),
    };
    let encoded = case.encode();
    let result = (|| {
        let scene = build(&case)?;
        let container = scene
            .scroll_container(Some(node(CONTAINER_SLOT)))
            .ok_or_else(|| "missing container".to_owned())?;
        let content_scene = scene
            .node(node(CONTENT_SLOT))
            .ok_or_else(|| "missing content".to_owned())?;
        let expected_x = -(container.offset().x() as f32);
        let expected_y = -(container.offset().y() as f32);
        if !close(content_scene.rect().x, expected_x) || !close(content_scene.rect().y, expected_y)
        {
            return Err(format!(
                "content rect {:?} does not apply offset {:?}",
                content_scene.rect(),
                container.offset()
            ));
        }
        let inside =
            zenui_render::Point::new(content_scene.rect().x + 1.0, content_scene.rect().y + 1.0);
        if viewport_contains(400.0, 300.0, inside.x, inside.y) {
            let chain = scene
                .hit_chain(inside)
                .ok_or_else(|| "content is not hittable at its shifted origin".to_owned())?;
            let level = chain
                .levels()
                .iter()
                .find(|level| level.node() == node(CONTENT_SLOT))
                .ok_or_else(|| "content is not on the hit chain".to_owned())?;
            if level.scroll_offset() != container.offset().y()
                || level.scroll_x_offset() != container.offset().x()
            {
                return Err(format!(
                    "hit level reports offsets ({}, {}), expected ({}, {})",
                    level.scroll_x_offset(),
                    level.scroll_offset(),
                    container.offset().x(),
                    container.offset().y()
                ));
            }
        }
        Ok(())
    })();
    check(SUITE, seed, &encoded, result);
}

#[test]
fn scroll_offsets_round_trip_their_axes() {
    for (x, y) in [(0, 0), (-1, 7), (i32::MIN, i32::MAX)] {
        let offset = ScrollOffset::new(x, y);
        assert_eq!((offset.x(), offset.y()), (x, y));
    }
    assert_eq!(ScrollOffset::default(), ScrollOffset::ZERO);
}
