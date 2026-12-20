use super::*;

#[test]
fn reparenting_via_set_children_and_new_with_children_detaches_from_old_parent() {
    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let child = tree.new_leaf(Style::default()).expect("child");
    let p1 = tree
        .new_with_children(Style::default(), &[child])
        .expect("p1");
    assert_eq!(tree.parent(child), Some(p1));
    assert_eq!(tree.children(p1).expect("p1 children"), vec![child]);

    let p2 = tree.new_leaf(Style::default()).expect("p2");
    tree.set_children(p2, &[child]).expect("move to p2");
    assert_eq!(tree.parent(child), Some(p2));
    assert!(
        tree.children(p1).expect("p1 detached").is_empty(),
        "old parent must no longer retain moved child"
    );
    assert_eq!(tree.children(p2).expect("p2 children"), vec![child]);

    let p3 = tree
        .new_with_children(Style::default(), &[child])
        .expect("p3");
    assert_eq!(tree.parent(child), Some(p3));
    assert!(
        tree.children(p2).expect("p2 detached").is_empty(),
        "new_with_children must detach child from previous parent"
    );
    assert_eq!(tree.children(p3).expect("p3 children"), vec![child]);
}

#[test]
fn css_order_reorders_flex_and_grid_stably_and_ignores_block() {
    use taffy::prelude::{FlexDirection, length};

    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let make_box = |tree: &mut CalcTaffyTree<()>, w: f32| {
        tree.new_leaf(Style {
            size: Size {
                width: length(w),
                height: length(20.0),
            },
            ..Style::default()
        })
        .expect("leaf")
    };
    let a = make_box(&mut tree, 30.0);
    let b = make_box(&mut tree, 40.0);
    let c = make_box(&mut tree, 50.0);
    let flex = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                size: Size {
                    width: length(200.0),
                    height: length(40.0),
                },
                ..Style::default()
            },
            &[a, b, c],
        )
        .expect("flex");
    tree.set_order(a, 2).expect("order a");
    tree.set_order(b, -1).expect("order b");
    tree.set_order(c, 2).expect("order c");

    // DOM order stays [a, b, c]; layout order is stable-sorted [b (-1), a (2), c (2)].
    assert_eq!(tree.children(flex).unwrap(), vec![a, b, c]);
    assert_eq!(tree.layout_children(flex).unwrap(), vec![b, a, c]);

    tree.compute_layout_with_measure(
        flex,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(40.0),
        },
        |inputs, _, _, style, calcs| {
            taffy::compute_leaf_layout(
                inputs,
                style,
                |val, basis| calcs.resolve(val, basis),
                |_, _| Size::ZERO,
            )
        },
    )
    .expect("layout");
    assert_eq!(tree.layout(b).unwrap().location.x, 0.0);
    assert_eq!(tree.layout(a).unwrap().location.x, 40.0);
    assert_eq!(tree.layout(c).unwrap().location.x, 70.0);

    // Changing container to Block ignores `order` and uses DOM order [a, b, c].
    tree.set_style(
        flex,
        Style {
            display: Display::Block,
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            ..Style::default()
        },
    )
    .expect("set block");
    assert_eq!(tree.layout_children(flex).unwrap(), vec![a, b, c]);
}

#[test]
fn compute_layout_with_viewport_positions_fixed_against_icb_even_inside_absolute() {
    use taffy::prelude::{Position, auto, length};

    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let fixed_direct = tree
        .new_leaf(Style {
            position: Position::Fixed,
            inset: taffy::Rect {
                left: length(10.0),
                right: auto(),
                top: auto(),
                bottom: length(20.0),
            },
            size: Size {
                width: length(80.0),
                height: length(30.0),
            },
            ..Style::default()
        })
        .expect("fixed_direct");
    let fixed_in_abs = tree
        .new_leaf(Style {
            position: Position::Fixed,
            inset: taffy::Rect {
                left: auto(),
                right: length(15.0),
                top: auto(),
                bottom: length(10.0),
            },
            size: Size {
                width: length(50.0),
                height: length(25.0),
            },
            ..Style::default()
        })
        .expect("fixed_in_abs");
    let abs_box = tree
        .new_with_children(
            Style {
                display: Display::Block,
                position: Position::Absolute,
                inset: taffy::Rect {
                    left: length(0.0),
                    right: auto(),
                    top: length(0.0),
                    bottom: auto(),
                },
                size: Size {
                    width: length(100.0),
                    height: length(100.0),
                },
                ..Style::default()
            },
            &[fixed_in_abs],
        )
        .expect("abs_box");
    let tall = tree
        .new_leaf(Style {
            size: Size {
                width: length(400.0),
                height: length(2000.0),
            },
            ..Style::default()
        })
        .expect("tall");
    let root = tree
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size {
                    width: length(400.0),
                    height: auto(),
                },
                min_size: Size {
                    width: auto(),
                    height: length(300.0),
                },
                ..Style::default()
            },
            &[tall, fixed_direct, abs_box],
        )
        .expect("root");

    let measure = |inputs, _, _: Option<&mut ()>, style: &Style, calcs: &CalcArena| {
        taffy::compute_leaf_layout(
            inputs,
            style,
            |val, basis| calcs.resolve(val, basis),
            |_, _| Size::ZERO,
        )
    };
    tree.compute_layout_with_viewport(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::MaxContent,
        },
        Size {
            width: 400.0,
            height: 300.0,
        },
        TaffyDirection::Ltr,
        measure,
    )
    .expect("layout 1");

    // Document is 2000px tall, but both fixed elements pin to the 300px viewport bottom!
    assert_eq!(tree.layout(root).unwrap().size.height, 2000.0);
    assert_eq!(tree.layout(fixed_direct).unwrap().location.y, 250.0);
    assert_eq!(tree.layout(fixed_in_abs).unwrap().location.x, 335.0);
    assert_eq!(tree.layout(fixed_in_abs).unwrap().location.y, 265.0);

    // Changing viewport height to 500px without mutating root style refreshes fixed ICB.
    tree.compute_layout_with_viewport(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::MaxContent,
        },
        Size {
            width: 400.0,
            height: 500.0,
        },
        TaffyDirection::Ltr,
        measure,
    )
    .expect("layout 2");
    assert_eq!(tree.layout(fixed_direct).unwrap().location.y, 450.0);
    assert_eq!(tree.layout(fixed_in_abs).unwrap().location.y, 465.0);
}

#[test]
fn hoisted_children_bijection_prevents_round_layout_panic_on_display_none_and_remove() {
    use taffy::prelude::{Position, Rect, length};

    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let abs = tree
        .new_leaf(Style {
            position: Position::Absolute,
            inset: Rect {
                top: length(0.0),
                left: length(0.0),
                ..Rect::auto()
            },
            size: Size {
                width: length(20.0),
                height: length(20.0),
            },
            ..Style::default()
        })
        .expect("abs");
    let cb = tree
        .new_with_children(
            Style {
                position: Position::Relative,
                size: Size {
                    width: length(100.0),
                    height: length(100.0),
                },
                ..Style::default()
            },
            &[abs],
        )
        .expect("cb");
    let outer = tree
        .new_with_children(Style::default(), &[cb])
        .expect("outer");
    let root = tree
        .new_with_children(Style::default(), &[outer])
        .expect("root");
    let measure = |inputs, _, _: Option<&mut ()>, style: &Style, calcs: &CalcArena| {
        taffy::compute_leaf_layout(
            inputs,
            style,
            |val, basis| calcs.resolve(val, basis),
            |_, _| Size::ZERO,
        )
    };
    let avail = Size {
        width: AvailableSpace::Definite(200.0),
        height: AvailableSpace::Definite(200.0),
    };
    let icb = Size {
        width: 200.0,
        height: 200.0,
    };
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .expect("frame 1");
    assert_eq!(tree.hoisted_children(cb).unwrap(), &[abs]);

    // Frame 2: hide `outer` (`PerformHiddenLayout` reaches `cb`), then remove `abs` -> must not panic!
    tree.set_style(
        outer,
        Style {
            display: Display::None,
            ..Style::default()
        },
    )
    .expect("hide outer");
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .expect("frame 2 hidden");
    assert!(tree.hoisted_children(cb).unwrap().is_empty());

    tree.remove(abs).expect("remove abs");
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .expect("frame 3 after remove");
}

#[test]
fn reorder_in_flow_slots_pins_oof_and_avoids_spurious_order_dirty() {
    use taffy::prelude::Position;

    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let a = tree.new_leaf(Style::default()).expect("a");
    let abs1 = tree
        .new_leaf(Style {
            position: Position::Absolute,
            ..Style::default()
        })
        .expect("abs1");
    let b = tree.new_leaf(Style::default()).expect("b");
    let abs2 = tree
        .new_leaf(Style {
            position: Position::Absolute,
            ..Style::default()
        })
        .expect("abs2");
    let flex = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                ..Style::default()
            },
            &[a, abs1, b, abs2],
        )
        .expect("flex");

    // Changing OOF order or monotonic in-flow order must NOT reorder or return true.
    assert!(!tree.set_order(abs1, 99).unwrap());
    assert!(!tree.set_order(b, 5).unwrap());
    assert_eq!(tree.layout_children(flex).unwrap(), &[a, abs1, b, abs2]);

    // Only when `a` gets a larger order than `b` do the in-flow slots swap while OOF slots stay pinned!
    assert!(tree.set_order(a, 10).unwrap());
    assert_eq!(tree.layout_children(flex).unwrap(), &[b, abs1, a, abs2]);

    // Non-flex/grid block container: `set_order` never dirties layout.
    let c1 = tree.new_leaf(Style::default()).expect("c1");
    let c2 = tree.new_leaf(Style::default()).expect("c2");
    let block = tree
        .new_with_children(
            Style {
                display: Display::Block,
                ..Style::default()
            },
            &[c1, c2],
        )
        .expect("block");
    assert!(!tree.set_order(c1, 2).unwrap());
    assert_eq!(tree.layout_children(block).unwrap(), &[c1, c2]);
}

#[test]
fn transformed_static_ancestor_claims_fixed_and_absolute_and_releases_on_clear() {
    use taffy::prelude::{Position, length};
    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let fixed = tree
        .new_leaf(Style {
            position: Position::Fixed,
            size: Size {
                width: length(20.0),
                height: length(10.0),
            },
            inset: taffy::Rect {
                left: length(5.0),
                top: length(7.0),
                right: taffy::prelude::auto(),
                bottom: taffy::prelude::auto(),
            },
            ..Style::default()
        })
        .unwrap();
    let transformed = tree
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size {
                    width: length(100.0),
                    height: length(80.0),
                },
                ..Style::default()
            },
            &[fixed],
        )
        .unwrap();
    let root = tree
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size {
                    width: length(400.0),
                    height: length(300.0),
                },
                ..Style::default()
            },
            &[transformed],
        )
        .unwrap();
    let avail = Size {
        width: AvailableSpace::Definite(400.0),
        height: AvailableSpace::Definite(300.0),
    };
    let icb = Size {
        width: 400.0,
        height: 300.0,
    };
    let measure = |_: LayoutInput, _: NodeId, _: Option<&mut ()>, _: &Style, _: &CalcArena| {
        LayoutOutput::HIDDEN
    };

    assert!(tree.set_establishes_fixed_cb(transformed, true).unwrap());
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .unwrap();
    assert_eq!(tree.hoisted_children(transformed).unwrap(), &[fixed]);
    assert!(tree.hoisted_children(root).unwrap().is_empty());

    assert!(tree.set_establishes_fixed_cb(transformed, false).unwrap());
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .unwrap();
    assert!(tree.hoisted_children(transformed).unwrap().is_empty());
    assert_eq!(tree.hoisted_children(root).unwrap(), &[fixed]);
}

#[test]
fn fixed_inside_absolute_under_transformed_ancestor_claims_and_releases_on_clear() {
    use taffy::prelude::{Position, length};
    let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
    let fixed = tree
        .new_leaf(Style {
            position: Position::Fixed,
            size: Size {
                width: length(20.0),
                height: length(10.0),
            },
            inset: taffy::Rect {
                right: length(5.0),
                bottom: length(5.0),
                left: taffy::prelude::auto(),
                top: taffy::prelude::auto(),
            },
            ..Style::default()
        })
        .unwrap();
    let abs = tree
        .new_with_children(
            Style {
                position: Position::Absolute,
                size: Size {
                    width: length(60.0),
                    height: length(40.0),
                },
                inset: taffy::Rect {
                    left: length(0.0),
                    top: length(0.0),
                    right: taffy::prelude::auto(),
                    bottom: taffy::prelude::auto(),
                },
                ..Style::default()
            },
            &[fixed],
        )
        .unwrap();
    let transformed = tree
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size {
                    width: length(100.0),
                    height: length(80.0),
                },
                ..Style::default()
            },
            &[abs],
        )
        .unwrap();
    let root = tree
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size {
                    width: length(400.0),
                    height: length(300.0),
                },
                ..Style::default()
            },
            &[transformed],
        )
        .unwrap();
    let avail = Size {
        width: AvailableSpace::Definite(400.0),
        height: AvailableSpace::Definite(300.0),
    };
    let icb = Size {
        width: 400.0,
        height: 300.0,
    };
    let measure = |_: LayoutInput, _: NodeId, _: Option<&mut ()>, _: &Style, _: &CalcArena| {
        LayoutOutput::HIDDEN
    };

    assert!(tree.set_establishes_fixed_cb(transformed, true).unwrap());
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .unwrap();
    assert_eq!(tree.hoisted_children(transformed).unwrap(), &[abs, fixed]);
    assert!(tree.hoisted_children(root).unwrap().is_empty());
    let fixed_under_tx = tree.layout(fixed).unwrap().location;
    assert_eq!((fixed_under_tx.x, fixed_under_tx.y), (75.0, 65.0));

    assert!(tree.set_establishes_fixed_cb(transformed, false).unwrap());
    tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
        .unwrap();
    assert!(tree.hoisted_children(transformed).unwrap().is_empty());
    assert_eq!(tree.hoisted_children(root).unwrap(), &[abs, fixed]);
    let fixed_under_icb = tree.layout(fixed).unwrap().location;
    assert_eq!((fixed_under_icb.x, fixed_under_icb.y), (375.0, 285.0));
}
