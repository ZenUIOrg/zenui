//! 命中路径：逆序绘制扫描、半开区间、祖先裁剪与滚动偏移。
//!
//! 场景命中是"最上层元素优先"的反向扫描；本套件用同一份已发射元素列表
//! 独立实现暴力参考（视口检查 + 逐元素矩形/裁剪），在随机点与边界点上与
//! `Scene::hit_test` 比较，并验证命中链从最深到根有序、每级裁剪包含命中点。

use zenui_presentation::{NodeId, PresentationSnapshot};
use zenui_render::{
    HitChain, InteractionPaths, Point, Rect, Scene, SceneEnv, ScrollOffset, Viewport,
};
use zenui_style::Direction;
use zenui_test_support::fuzz::{Rng, corpus_lines};
use zenui_view::{HitLevel, HitPath, Point as ViewPoint, Rect as ViewRect};

use crate::support::{
    boxed, cases_from_env, caught, check, check_case, close, element, finite_rect, height_style,
    node, points_style, seed_from_env, smaller_i32, snapshot, view, width_style,
};

const SUITE: &str = "hit";
const SEED: u64 = 0x0C1A_55F0_0000_0005;
const DEFAULT_CASES: usize = 96;

const CORPUS: &str = include_str!("corpus/hit.txt");

const ROOT_SLOT: u32 = 1;
const FIRST_BOX_SLOT: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
struct HitCase {
    viewport: (i32, i32),
    boxes: Vec<(i32, i32, i32, i32)>,
    point: (i32, i32),
}

impl HitCase {
    fn encode(&self) -> String {
        let mut text = format!("viewport={}x{}", self.viewport.0, self.viewport.1);
        for (x, y, width, height) in &self.boxes {
            text.push_str(&format!(" box={x},{y},{width},{height}"));
        }
        text.push_str(&format!(" point={},{}", self.point.0, self.point.1));
        text
    }

    fn decode(line: &str) -> Result<Self, String> {
        let mut viewport = None;
        let mut boxes = Vec::new();
        let mut point = None;
        for word in line.split_whitespace() {
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| format!("field {word:?} lacks `=`"))?;
            match key {
                "viewport" => {
                    let (width, height) = value
                        .split_once('x')
                        .ok_or_else(|| "viewport is not `宽x高`".to_owned())?;
                    let width: i32 = width.parse().map_err(|_| "bad viewport width")?;
                    let height: i32 = height.parse().map_err(|_| "bad viewport height")?;
                    if width < 0 || height < 0 {
                        return Err("viewport must be non-negative".to_owned());
                    }
                    viewport = Some((width, height));
                }
                "box" => {
                    let parts: Vec<i32> = value
                        .split(',')
                        .map(|part| part.parse::<i32>().map_err(|_| "bad box integer"))
                        .collect::<Result<_, _>>()?;
                    if parts.len() != 4 {
                        return Err("box needs x,y,width,height".to_owned());
                    }
                    if parts[2] < 0 || parts[3] < 0 {
                        return Err("box size must be non-negative".to_owned());
                    }
                    boxes.push((parts[0], parts[1], parts[2], parts[3]));
                }
                "point" => {
                    let parts: Vec<i32> = value
                        .split(',')
                        .map(|part| part.parse::<i32>().map_err(|_| "bad point integer"))
                        .collect::<Result<_, _>>()?;
                    if parts.len() != 2 {
                        return Err("point needs x,y".to_owned());
                    }
                    point = Some((parts[0], parts[1]));
                }
                other => return Err(format!("unknown field {other:?}")),
            }
        }
        Ok(Self {
            viewport: viewport.ok_or_else(|| "missing viewport".to_owned())?,
            boxes,
            point: point.ok_or_else(|| "missing point".to_owned())?,
        })
    }
}

fn build_snapshot(case: &HitCase) -> PresentationSnapshot {
    let mut children = Vec::new();
    for (index, (x, y, width, height)) in case.boxes.iter().enumerate() {
        children.push(element(
            FIRST_BOX_SLOT + index as u32,
            "view",
            "absolute",
            vec![
                points_style(zenui_style::Property::InsetLeft, *x),
                points_style(zenui_style::Property::InsetTop, *y),
                width_style(*width as f32),
                height_style(*height as f32),
            ],
            Vec::new(),
            Vec::new(),
        ));
    }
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

fn build(case: &HitCase, direction: Direction) -> Result<Scene, String> {
    let viewport = Viewport::new(case.viewport.0 as f32, case.viewport.1 as f32, 1.0)
        .map_err(|error| error.to_string())?;
    let env = SceneEnv::default().with_direction(direction);
    let snapshot = build_snapshot(case);
    caught(|| Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default()))?
        .map_err(|error| error.to_string())
}

/// 暴力参考：视口半开检查 + 已发射元素的逆序扫描。
fn reference_hit(scene: &Scene, point: Point) -> Option<NodeId> {
    let viewport = Rect::new(
        0.0,
        0.0,
        scene.viewport().width(),
        scene.viewport().height(),
    );
    if !viewport.contains(point) {
        return None;
    }
    scene
        .elements()
        .iter()
        .rev()
        .find(|element| element.rect().contains(point) && element.clip().contains(point))
        .map(|element| element.id())
}

fn verify_chain(scene: &Scene, point: Point, hit: NodeId) -> Result<(), String> {
    let chain: HitChain = scene
        .hit_chain(point)
        .ok_or_else(|| format!("{point:?} hits {hit:?} but has no chain"))?;
    if chain.target() != Some(hit) {
        return Err(format!("chain target {:?} != hit {hit:?}", chain.target()));
    }
    let levels = chain.levels();
    if levels.is_empty() {
        return Err("chain is empty".to_owned());
    }
    if levels[0].node() != hit {
        return Err("the deepest chain level is not the hit".to_owned());
    }
    let mut seen: Vec<NodeId> = Vec::new();
    for level in levels {
        if seen.contains(&level.node()) {
            return Err(format!(
                "node {:?} appears twice in the chain",
                level.node()
            ));
        }
        seen.push(level.node());
        if scene.node(level.node()).is_none() {
            return Err(format!("chain node {:?} is not in the scene", level.node()));
        }
        let clip = level
            .clip()
            .ok_or_else(|| "a scene hit level has no clip".to_owned())?;
        if !clip.contains(point) {
            return Err(format!(
                "clip {clip:?} of {:?} excludes the hit point {point:?}",
                level.node()
            ));
        }
        if level.scroll_offset() != 0 || level.scroll_x_offset() != 0 {
            return Err("a flat scene reports a scroll offset".to_owned());
        }
    }
    if !levels[0].rect().contains(point) {
        return Err(format!(
            "target rect {:?} does not contain {point:?}",
            levels[0].rect()
        ));
    }
    for window in levels.windows(2) {
        let parent = scene
            .node(window[0].node())
            .and_then(|element| element.parent());
        if parent != Some(window[1].node()) {
            return Err(format!(
                "chain order is broken: {:?} has parent {parent:?}, next level is {:?}",
                window[0].node(),
                window[1].node()
            ));
        }
    }
    let last = levels[levels.len() - 1].node();
    if scene
        .node(last)
        .and_then(|element| element.parent())
        .is_some()
    {
        return Err("the chain does not end at the root element".to_owned());
    }
    Ok(())
}

/// 边界与网格点：视口边缘、每个盒子的四角与半开边界。
fn probe_points(case: &HitCase) -> Vec<Point> {
    let mut points = vec![Point::new(case.point.0 as f32, case.point.1 as f32)];
    let width = case.viewport.0 as f32;
    let height = case.viewport.1 as f32;
    for x in [
        -10.0,
        -0.5,
        0.0,
        0.5,
        width - 0.5,
        width,
        width + 0.5,
        width + 10.0,
    ] {
        for y in [
            -10.0,
            -0.5,
            0.0,
            0.5,
            height - 0.5,
            height,
            height + 0.5,
            height + 10.0,
        ] {
            points.push(Point::new(x.max(-10.0), y.max(-10.0)));
        }
    }
    for (x, y, box_width, box_height) in &case.boxes {
        let x = *x as f32;
        let y = *y as f32;
        let right = x + *box_width as f32;
        let bottom = y + *box_height as f32;
        for (px, py) in [
            (x, y),
            (x + 0.5, y + 0.5),
            (right - 0.5, bottom - 0.5),
            (right, y),
            (x, bottom),
            (right, bottom),
            (x - 0.5, y - 0.5),
        ] {
            points.push(Point::new(px, py));
        }
    }
    points
}

fn verify(case: &HitCase) -> Result<(), String> {
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = build(case, direction)?;
        for element in scene.elements() {
            finite_rect(element.rect())?;
            finite_rect(element.clip())?;
        }
        for point in probe_points(case) {
            let expected = reference_hit(&scene, point);
            let actual = scene.hit_test(point);
            if actual != expected {
                return Err(format!(
                    "hit_test({point:?}) = {actual:?}, reference {expected:?} (direction {direction:?})"
                ));
            }
            if let Some(hit) = actual {
                verify_chain(&scene, point, hit)?;
            } else if scene.hit_chain(point).is_some() {
                return Err(format!("{point:?} has a chain but no hit"));
            }
        }
    }
    Ok(())
}

fn generated(rng: &mut Rng) -> HitCase {
    let viewports = [(400, 300), (640, 480), (220, 180), (0, 0), (1280, 720)];
    let viewport = *rng.pick(&viewports);
    let count = rng.below(5) as usize;
    let mut boxes = Vec::new();
    for _ in 0..count {
        boxes.push((
            rng.range_i32(-50, viewport.0 + 50),
            rng.range_i32(-50, viewport.1 + 50),
            rng.range_i32(0, 220),
            rng.range_i32(0, 160),
        ));
    }
    HitCase {
        viewport,
        boxes,
        point: (
            rng.range_i32(-20, viewport.0 + 20),
            rng.range_i32(-20, viewport.1 + 20),
        ),
    }
}

/// 盒子数量按等级计入代价，收缩优先丢弃盒子，再收缩数值。
fn cost(case: &HitCase) -> usize {
    let boxes: u64 = case
        .boxes
        .iter()
        .map(|(x, y, width, height)| {
            u64::from(x.unsigned_abs())
                + u64::from(y.unsigned_abs())
                + u64::from(width.unsigned_abs())
                + u64::from(height.unsigned_abs())
        })
        .sum();
    let total = boxes
        + u64::from(case.viewport.0.unsigned_abs())
        + u64::from(case.viewport.1.unsigned_abs())
        + u64::from(case.point.0.unsigned_abs())
        + u64::from(case.point.1.unsigned_abs())
        + case.boxes.len() as u64 * 1_000_000;
    usize::try_from(total).unwrap_or(usize::MAX)
}

fn candidates(case: &HitCase) -> Vec<HitCase> {
    let mut candidates = Vec::new();
    for index in 0..case.boxes.len() {
        let mut candidate = case.clone();
        candidate.boxes.remove(index);
        candidates.push(candidate);
    }
    for index in 0..case.boxes.len() {
        for field in 0..4 {
            let value = match field {
                0 => case.boxes[index].0,
                1 => case.boxes[index].1,
                2 => case.boxes[index].2,
                _ => case.boxes[index].3,
            };
            for smaller in smaller_i32(value) {
                let mut candidate = case.clone();
                match field {
                    0 => candidate.boxes[index].0 = smaller,
                    1 => candidate.boxes[index].1 = smaller,
                    2 => candidate.boxes[index].2 = smaller,
                    _ => candidate.boxes[index].3 = smaller,
                }
                candidates.push(candidate);
            }
        }
    }
    for smaller in smaller_i32(case.viewport.0) {
        let mut candidate = case.clone();
        candidate.viewport.0 = smaller;
        candidates.push(candidate);
    }
    for smaller in smaller_i32(case.viewport.1) {
        let mut candidate = case.clone();
        candidate.viewport.1 = smaller;
        candidates.push(candidate);
    }
    for smaller in smaller_i32(case.point.0) {
        let mut candidate = case.clone();
        candidate.point.0 = smaller;
        candidates.push(candidate);
    }
    for smaller in smaller_i32(case.point.1) {
        let mut candidate = case.clone();
        candidate.point.1 = smaller;
        candidates.push(candidate);
    }
    candidates
}

#[test]
fn the_corpus_matches_the_brute_force_hit() {
    let seed = seed_from_env(SEED);
    for line in corpus_lines(CORPUS) {
        let case = format!("line {}: {}", line.line(), line.text());
        let result = (|| {
            let decoded = HitCase::decode(line.text())?;
            verify(&decoded)
        })();
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn generated_hits_match_the_brute_force_reference() {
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
            case.clone(),
            cost,
            candidates,
            |case| case.encode(),
            verify,
        );
    }
}

#[test]
fn generated_hit_cases_are_reproducible_from_the_seed() {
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
fn rect_contains_uses_half_open_edges() {
    let rect = Rect::new(10.0, 10.0, 100.0, 50.0);
    assert!(rect.contains(Point::new(10.0, 10.0)));
    assert!(rect.contains(Point::new(109.9, 59.9)));
    assert!(!rect.contains(Point::new(110.0, 30.0)));
    assert!(!rect.contains(Point::new(30.0, 60.0)));
    assert!(!rect.contains(Point::new(9.9, 30.0)));
    assert!(!rect.contains(Point::new(30.0, 9.9)));
    let zero = Rect::new(10.0, 10.0, 0.0, 50.0);
    assert!(!zero.contains(Point::new(10.0, 20.0)));
}

#[test]
fn hit_path_is_ordered_and_translates_local_positions() {
    let first = node(10);
    let second = node(11);
    let third = node(12);
    let levels = vec![
        HitLevel::new(first, ViewRect::new(20.0, 30.0, 40.0, 20.0))
            .with_clip(Some(ViewRect::new(0.0, 0.0, 200.0, 100.0)))
            .with_scroll_offset(7)
            .with_scroll_x_offset(3),
        HitLevel::new(second, ViewRect::new(10.0, 10.0, 100.0, 80.0)),
        HitLevel::new(third, ViewRect::new(0.0, 0.0, 200.0, 100.0)),
    ];
    let path = HitPath::new(levels.clone());
    assert_eq!(path.target(), Some(first));
    assert_eq!(path.levels().len(), 3);
    assert_eq!(path.level(second).map(|level| level.node()), Some(second));
    assert_eq!(path.level(node(99)), None);
    assert_eq!(
        path.target_rect(),
        Some(ViewRect::new(20.0, 30.0, 40.0, 20.0))
    );
    assert_eq!(
        path.local_position(ViewPoint::new(25.0, 35.0)),
        Some(ViewPoint::new(5.0, 5.0))
    );
    assert_eq!(path.levels()[0].scroll_offset(), 7);
    assert_eq!(path.levels()[0].scroll_x_offset(), 3);

    let first_duplicate = HitPath::new(vec![
        levels[0],
        HitLevel::new(first, ViewRect::new(0.0, 0.0, 1.0, 1.0)),
    ]);
    assert_eq!(
        first_duplicate.level(first).map(|level| level.rect()),
        Some(ViewRect::new(20.0, 30.0, 40.0, 20.0)),
        "the first matching level wins"
    );

    let empty = HitPath::new(Vec::new());
    assert!(empty.is_empty());
    assert_eq!(empty.target(), None);
    assert_eq!(empty.target_rect(), None);
    assert_eq!(empty.local_position(ViewPoint::new(1.0, 2.0)), None);
}

/// 嵌套滚动：内容矩形平移、裁剪仍按容器 padding box，命中链报告应用偏移。
fn scroll_scene(offset: (i32, i32)) -> Scene {
    let container = element(
        3,
        "view",
        "absolute left-0 top-0 overflow-x-auto overflow-y-auto",
        vec![width_style(200.0), height_style(150.0)],
        Vec::new(),
        vec![element(
            4,
            "view",
            "absolute left-0 top-0",
            vec![
                points_style(zenui_style::Property::InsetLeft, 0),
                points_style(zenui_style::Property::InsetTop, 0),
                width_style(500.0),
                height_style(700.0),
            ],
            Vec::new(),
            Vec::new(),
        )],
    );
    let root = view(
        ROOT_SLOT,
        "relative",
        vec![width_style(400.0), height_style(300.0)],
        vec![container],
    );
    let snapshot = snapshot(vec![root]);
    let env =
        SceneEnv::default().with_scroll_offsets([(node(3), ScrollOffset::new(offset.0, offset.1))]);
    Scene::build_with(
        &snapshot,
        Viewport::new(400.0, 300.0, 1.0).expect("viewport"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene")
}

#[test]
fn nested_scroll_clips_and_reports_offsets_in_the_chain() {
    let seed = seed_from_env(SEED);
    let scene = scroll_scene((30, 60));
    let container = scene.scroll_container(Some(node(3))).expect("container");
    assert_eq!(container.offset(), ScrollOffset::new(30, 60));
    let content = scene.node(node(4)).expect("content");
    assert!(close(content.rect().x, -30.0));
    assert!(close(content.rect().y, -60.0));

    let inside = Point::new(10.0, 10.0);
    let hit = scene.hit_test(inside).expect("content is visible");
    assert_eq!(hit, node(4));
    let chain = scene.hit_chain(inside).expect("chain");
    let level = chain
        .levels()
        .iter()
        .find(|level| level.node() == node(4))
        .expect("content level");
    check(
        SUITE,
        seed,
        "scroll chain offsets",
        if level.scroll_offset() == 60 && level.scroll_x_offset() == 30 {
            Ok(())
        } else {
            Err(format!(
                "content level reports ({}, {})",
                level.scroll_x_offset(),
                level.scroll_offset()
            ))
        },
    );

    // 容器裁剪之外、视口之内：命中回落到根元素。
    let outside_clip = Point::new(10.0, 160.0);
    assert_eq!(scene.hit_test(outside_clip), Some(node(ROOT_SLOT)));
    // 视口之外：没有命中，也没有命中链。
    assert_eq!(scene.hit_test(Point::new(-5.0, 10.0)), None);
    assert!(scene.hit_chain(Point::new(-5.0, 10.0)).is_none());
    // 视口右下边界是半开区间。
    assert_eq!(scene.hit_test(Point::new(400.0, 300.0)), None);
}

#[test]
fn root_scroll_shifts_the_hit_path() {
    let seed = seed_from_env(SEED);
    let root = view(
        ROOT_SLOT,
        "flex-col",
        Vec::new(),
        vec![boxed(2, "", 300.0, 700.0, Vec::new())],
    );
    let snapshot = snapshot(vec![root]);
    let env = SceneEnv::default().with_scroll_offset(100);
    let scene = Scene::build_with(
        &snapshot,
        Viewport::new(400.0, 300.0, 1.0).expect("viewport"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(scene.scroll_offset(), 100);
    let child = scene.node(node(2)).expect("child");
    assert!(close(child.rect().y, -100.0));
    let hit = Point::new(10.0, 20.0);
    let chain = scene.hit_chain(hit).expect("chain");
    check(
        SUITE,
        seed,
        "root scroll chain",
        if chain.target() == Some(node(2))
            && chain
                .levels()
                .iter()
                .any(|level| level.node() == node(2) && level.scroll_offset() == 100)
        {
            Ok(())
        } else {
            Err(format!(
                "chain {:?}",
                chain
                    .levels()
                    .iter()
                    .map(|level| (level.node(), level.scroll_offset()))
                    .collect::<Vec<_>>()
            ))
        },
    );
}

#[test]
fn an_empty_scene_has_no_hits() {
    let seed = seed_from_env(SEED);
    let root = view(
        ROOT_SLOT,
        "relative",
        vec![width_style(0.0), height_style(0.0)],
        Vec::new(),
    );
    let snapshot = snapshot(vec![root]);
    let scene =
        Scene::build(&snapshot, Viewport::new(0.0, 0.0, 1.0).expect("viewport")).expect("scene");
    check(
        SUITE,
        seed,
        "empty scene",
        if scene.hit_test(Point::new(0.0, 0.0)).is_none()
            && scene.hit_chain(Point::new(0.0, 0.0)).is_none()
        {
            Ok(())
        } else {
            Err("a zero-sized scene produced a hit".to_owned())
        },
    );
}
