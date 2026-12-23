use std::sync::Arc;

use super::capability::CapabilityMatrix;
use super::computed::Inherited;
use super::facts::{Environment, Facts, NodeFacts};
use super::sheet::CompiledSheet;
use super::types::{FixedPx, LengthPercentage, SizeValue};
use super::{
    Compose, ComposeInput, ContainerTypeFact, ElementTree, LegacyCoexistence, MatchDepRecorder,
    PseudoStateFlags, Resolve, ResolveInput, Sheet, SheetBuilder, SheetRef, StyleSet,
    ThemeGeneration,
};

#[test]
fn s02_nb_inner_is_where_nth_descendant_pruning_specificity_and_own_cq_gate() {
    let full_env = Environment {
        capability: CapabilityMatrix::FULL_CASCADE,
        ..Environment::new()
    };

    // 1. FULL_CASCADE single-branch mixed `:is(#hero, .host > text):hover` (and CSS nesting
    //    `#hero, .host > text { &:hover { width: 50px; } }`) under `ancestor_utilities`:
    //    - must NOT leak onto descendant `<view id="hero">:hover`;
    //    - MUST match descendant `<text>:hover` under `.host` AND preserve `:is(#hero, ...)` specificity (1,1,0)
    //      so it beats a competing `.host > text:hover { width: 12px; }` (0,2,1) rule!
    let nested_mixed = CompiledSheet::parse_css(
        "@container (width >= 200px) { \
             #hero, .host > text { &:hover { width: 50px; } } \
             .host > text:hover { width: 12px; } \
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse nested mixed");
    assert!(nested_mixed.targets_descendants());
    assert!(nested_mixed.has_descendant_container_queries());

    let mut tree = ElementTree::new();
    let container = tree
        .add_node(
            None,
            NodeFacts::new("view").with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .expect("container");
    let host = tree
        .add_node(
            Some(container),
            NodeFacts::new("view")
                .with_class("host")
                .with_id("hero")
                .with_states(PseudoStateFlags::HOVER),
        )
        .expect("host");
    let child_hero_view = tree
        .add_node(
            Some(host),
            NodeFacts::new("view")
                .with_id("hero")
                .with_states(PseudoStateFlags::HOVER),
        )
        .expect("child_hero_view");
    let child_text = tree
        .add_node(
            Some(host),
            NodeFacts::new("text").with_states(PseudoStateFlags::HOVER),
        )
        .expect("child_text");
    let tree = Arc::new(tree);

    let hero_view_facts = Facts::in_tree(Arc::clone(&tree), child_hero_view);
    let text_facts = Facts::in_tree(Arc::clone(&tree), child_text);
    assert!(
        !nested_mixed.matches_descendant_container_query(&hero_view_facts, &full_env),
        "inner non-descendant `#hero` branch inside `:is(#hero, .host > text):hover` must not match descendant view"
    );
    assert!(
        nested_mixed.matches_descendant_container_query(&text_facts, &full_env),
        "inner descendant `.host > text` branch must match descendant text"
    );

    let nested_sheet = Sheet::try_intern_compiled(nested_mixed).expect("intern nested");
    let host_set = Compose::run(ComposeInput::new().with_caller(nested_sheet)).expect("compose");
    let ancestor_utils = host_set.descendant_utility_sheets();
    assert_eq!(ancestor_utils.len(), 1);

    let view_deps = StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(
            &[],
            &ancestor_utils,
            &tree,
            child_hero_view,
        )
        .expect("hero view deps");
    assert!(!view_deps.has_container_queries);
    assert!(!view_deps.self_states.contains(PseudoStateFlags::HOVER));

    let view_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &hero_view_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestor_utils),
    )
    .expect("resolve hero view");
    assert_eq!(
        view_out.style.layout.width,
        SizeValue::Auto,
        "non-descendant `#hero` inner branch must not leak width onto descendant view"
    );

    let text_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &text_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestor_utils),
    )
    .expect("resolve text");
    assert_eq!(
        text_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(50))),
        "pruned `:is(#hero, .host > text):hover` must keep original (1,1,0) specificity and beat `.host > text:hover` (0,2,1)"
    );

    // 2. `:nth-child(2n of view, .host > text)` must preserve 2n sibling counting across BOTH `view`
    //    and `.host > text` siblings while refusing to leak onto `view` via `ancestor_utilities`.
    let nth_sheet_compiled = CompiledSheet::parse_css(
        ":nth-child(2n of view, .host > text) { width: 64px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse nth-child of");
    assert!(nth_sheet_compiled.targets_descendants());
    let nth_sheet = Sheet::try_intern_compiled(nth_sheet_compiled).expect("intern nth");
    let nth_host_set = Compose::run(ComposeInput::new().with_caller(nth_sheet)).expect("compose");
    let nth_ancestors = nth_host_set.descendant_utility_sheets();

    let mut tree_nth = ElementTree::new();
    let h_nth = tree_nth
        .add_node(None, NodeFacts::new("view").with_class("host"))
        .expect("h_nth");
    // Child 1 is `<view>` (1st matching `view, .host > text`), Child 2 is `<text>` (2nd -> 2n!).
    // Child 3 is `<view>` (3rd), Child 4 is `<view>` (4th -> 2n, but NOT descendant branch!).
    let _c1_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c1");
    let c2_text = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("text"))
        .expect("c2");
    let _c3_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c3");
    let c4_view = tree_nth
        .add_node(Some(h_nth), NodeFacts::new("view"))
        .expect("c4");
    let tree_nth = Arc::new(tree_nth);

    let c2_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_nth), c2_text),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&nth_ancestors),
    )
    .expect("resolve c2");
    assert_eq!(
        c2_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(64))),
        "2nd matching sibling `<text>` (after 1st `<view>`) must still count as 2n"
    );
    let c4_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_nth), c4_view),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&nth_ancestors),
    )
    .expect("resolve c4");
    assert_eq!(
        c4_out.style.layout.width,
        SizeValue::Auto,
        "4th sibling `<view>` must NOT match via ancestor_utilities even though it is 2n"
    );

    // 3. Labeled `:is(.a, .cls) > view` prunes `.a` and falls back to structural deps cleanly.
    let mut b_lbl = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::CURRENT);
    b_lbl
        .push_lowered_rule(
            0,
            ":is(.a, .cls) > view",
            &[],
            &[("width".to_owned(), "30px".to_owned(), false)],
            Some("cls"),
        )
        .expect("push labeled mixed");
    let lbl_compiled = b_lbl.build();
    assert!(lbl_compiled.targets_descendants());
    let lbl_sheet = Sheet::try_intern_compiled(lbl_compiled).expect("intern lbl");
    let lbl_set = Compose::run(ComposeInput::new().with_caller(lbl_sheet)).expect("compose lbl");
    let lbl_ancestors = lbl_set.descendant_utility_sheets();

    let mut tree_lbl = ElementTree::new();
    let parent_a = tree_lbl
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .expect("parent_a");
    let child_under_a = tree_lbl
        .add_node(Some(parent_a), NodeFacts::new("view"))
        .expect("child_under_a");
    let parent_cls = tree_lbl
        .add_node(None, NodeFacts::new("view").with_class("cls"))
        .expect("parent_cls");
    let child_under_cls = tree_lbl
        .add_node(Some(parent_cls), NodeFacts::new("view"))
        .expect("child_under_cls");
    let tree_lbl = Arc::new(tree_lbl);

    let deps_lbl = StyleSet::EMPTY
        .try_effective_deps_for_tree_node_with_ancestors(
            &[],
            &lbl_ancestors,
            &tree_lbl,
            child_under_cls,
        )
        .expect("lbl deps");
    assert!(
        deps_lbl.has_structural_selectors,
        "pruned compound missing from original lookup must fall back to structural deps"
    );
    let env_cur = Environment::new();
    let out_a = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_lbl), child_under_a),
            &Inherited::root(&env_cur),
            &env_cur,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&lbl_ancestors),
    )
    .expect("resolve under a");
    assert_eq!(out_a.style.layout.width, SizeValue::Auto);
    let mut rec = MatchDepRecorder::new();
    let out_cls = Resolve::run_with_coexistence_and_deps(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_lbl), child_under_cls),
            &Inherited::root(&env_cur),
            &env_cur,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&lbl_ancestors),
        LegacyCoexistence::EMPTY,
        &[],
        Some(&mut rec),
    )
    .expect("resolve under cls");
    assert_eq!(
        out_cls.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(30)))
    );
    assert!(
        rec.raw_consulted().contains(&parent_cls),
        "pruned labeled selector fallback must record parent_cls in MatchDepRecorder for incremental invalidation"
    );

    // 4. Own-sheet `CompiledSheet::matches_container_query` & `StyleSet::{try_,}matches_container_query`
    //    gate on outer `@media` and real selector match, and fail-closed on broken lazy `scope_css`.
    let own_cq_compiled = CompiledSheet::parse_css(
        "@media (width >= 640px) { @container (width >= 200px) { .card { width: 50px; } } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("own cq");
    let mut tree_own = ElementTree::new();
    let plain_node = tree_own
        .add_node(None, NodeFacts::new("view"))
        .expect("plain");
    let card_node = tree_own
        .add_node(None, NodeFacts::new("view").with_class("card"))
        .expect("card");
    let tree_own = Arc::new(tree_own);
    let plain_facts = Facts::in_tree(Arc::clone(&tree_own), plain_node);
    let card_facts = Facts::in_tree(Arc::clone(&tree_own), card_node);

    let mut narrow_env = Environment::new();
    narrow_env.viewport_width = FixedPx::from_px_i32(400);
    let mut wide_env = Environment::new();
    wide_env.viewport_width = FixedPx::from_px_i32(800);

    // Direct `CompiledSheet::matches_container_query` assertions before interning.
    assert!(!own_cq_compiled.matches_container_query(&card_facts, &narrow_env));
    assert!(!own_cq_compiled.matches_container_query(&plain_facts, &wide_env));
    assert!(own_cq_compiled.matches_container_query(&card_facts, &wide_env));

    let own_cq_sheet = Sheet::try_intern_compiled(own_cq_compiled).expect("intern own cq");
    let own_cq_set =
        Compose::run(ComposeInput::new().with_caller(own_cq_sheet)).expect("compose own cq");

    assert!(
        !own_cq_set
            .try_matches_container_query(&card_facts, &narrow_env)
            .unwrap()
    );
    assert!(
        !own_cq_set
            .try_matches_container_query(&plain_facts, &wide_env)
            .unwrap()
    );
    assert!(
        own_cq_set
            .try_matches_container_query(&card_facts, &wide_env)
            .unwrap()
    );
    assert!(!own_cq_set.matches_container_query(&card_facts, &narrow_env));
    assert!(!own_cq_set.matches_container_query(&plain_facts, &wide_env));
    assert!(own_cq_set.matches_container_query(&card_facts, &wide_env));

    // Broken lazy `scope_css`: `try_matches_container_query` returns Err, `matches_container_query` fails closed (`true`).
    static BROKEN_CQ_CACHE: std::sync::OnceLock<CompiledSheet> = std::sync::OnceLock::new();
    static BROKEN_CQ_SCOPE: Sheet = Sheet::scope_css(
        &["broken"],
        ".broken { perspective: 400px; }",
        &BROKEN_CQ_CACHE,
    );
    let mut broken_input = ComposeInput::new();
    broken_input.push_scope(SheetRef::new(&BROKEN_CQ_SCOPE));
    let broken_set = Compose::run(broken_input).expect("compose broken scope");
    assert!(
        broken_set
            .try_matches_container_query(&plain_facts, &wide_env)
            .is_err(),
        "broken lazy scope_css must surface SheetParseError from try_matches_container_query"
    );
    assert!(
        broken_set.matches_container_query(&plain_facts, &wide_env),
        "broken lazy scope_css must fail closed (true) in matches_container_query"
    );

    // 5. Direct mixed `:where(view, .host > text)` pruning: blocks `view` leak, matches `.host > text`,
    //    AND preserves `(0, 0, 0)` specificity (loses `width` to earlier `view > text` `(0, 0, 2)` while
    //    applying `height: 24px`).
    let where_mixed = CompiledSheet::parse_css(
        "view > text { width: 12px; } :where(view, .host > text) { width: 42px; height: 24px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("where mixed");
    assert!(where_mixed.targets_descendants());
    let where_sheet = Sheet::try_intern_compiled(where_mixed).expect("intern where");
    let where_set = Compose::run(ComposeInput::new().with_caller(where_sheet)).expect("compose");
    let where_ancestors = where_set.descendant_utility_sheets();
    let where_view_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &hero_view_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&where_ancestors),
    )
    .expect("resolve where view");
    assert_eq!(where_view_out.style.layout.width, SizeValue::Auto);
    assert_eq!(where_view_out.style.layout.height, SizeValue::Auto);
    let where_text_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &text_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&where_ancestors),
    )
    .expect("resolve where text");
    assert_eq!(
        where_text_out.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(24))),
        "pruned `:where(view, .host > text)` must still match descendant `.host > text`"
    );
    assert_eq!(
        where_text_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(12))),
        "pruned `:where(view, .host > text)` must preserve (0,0,0) specificity and lose to `view > text` (0,0,2)"
    );

    // 6. High-branch-count mixed selectors & fan-out budget exhaustion must NEVER fail open to `.self`:
    //    (a) 32 copies of `:is(.a > .b, .c) + .d` alongside `.self` (1:1 pruning -> zero fan-out budget spent).
    let repeated_32 = std::iter::repeat_n(":is(.a > .b, .c) + .d", 32)
        .chain(std::iter::once(".self"))
        .collect::<Vec<_>>()
        .join(", ");
    let sheet_32_css = format!(":is({repeated_32}) {{ width: 40px; }}");
    let compiled_32 =
        CompiledSheet::parse_css(&sheet_32_css, CapabilityMatrix::FULL_CASCADE).expect("32x");
    assert!(compiled_32.targets_descendants());
    let sheet_32 = Sheet::try_intern_compiled(compiled_32).expect("intern 32x");
    let set_32 = Compose::run(ComposeInput::new().with_caller(sheet_32)).expect("compose 32x");
    let ancestors_32 = set_32.descendant_utility_sheets();

    let mut tree_32 = ElementTree::new();
    let root_a = tree_32
        .add_node(None, NodeFacts::new("view").with_class("a"))
        .expect("root_a");
    let _child_b = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("b"))
        .expect("child_b");
    let child_d = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("d"))
        .expect("child_d");
    let child_self = tree_32
        .add_node(Some(root_a), NodeFacts::new("view").with_class("self"))
        .expect("child_self");
    let tree_32 = Arc::new(tree_32);

    let self_32_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_32), child_self),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestors_32),
    )
    .expect("resolve 32x self");
    assert_eq!(
        self_32_out.style.layout.width,
        SizeValue::Auto,
        "32x nested mixed selector must NEVER fail open and leak `.self`"
    );
    let d_32_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree_32), child_d),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_ancestor_utilities(&ancestors_32),
    )
    .expect("resolve 32x d");
    assert_eq!(
        d_32_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(40))),
        "32x nested mixed selector must still match `.a > .b + .d` via ancestor_utilities"
    );

    //    (b) 65 descendant branches + `.self` under `@container` (labeled `Some("cls")`): `.self` never leaks.
    let branches_65 = (0..65)
        .map(|i| format!(".cls > .d{i}"))
        .chain(std::iter::once(".self".to_owned()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut b_65 = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::FULL_CASCADE);
    b_65.push_lowered_rule(
        0,
        &format!(":is({branches_65})"),
        &[("@container".to_owned(), "(width >= 200px)".to_owned())],
        &[("width".to_owned(), "44px".to_owned(), false)],
        Some("cls"),
    )
    .expect("push 65 branches");
    let compiled_65 = b_65.build();
    assert!(compiled_65.has_descendant_container_queries());
    let mut tree_65 = ElementTree::new();
    let cls_root = tree_65
        .add_node(None, NodeFacts::new("view").with_class("cls"))
        .expect("cls_root");
    let child_self_65 = tree_65
        .add_node(Some(cls_root), NodeFacts::new("view").with_class("self"))
        .expect("child_self_65");
    let child_d64 = tree_65
        .add_node(Some(cls_root), NodeFacts::new("view").with_class("d64"))
        .expect("child_d64");
    let tree_65 = Arc::new(tree_65);
    assert!(
        !compiled_65.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_65), child_self_65),
            &full_env,
        ),
        "65-branch `:is(.cls > .d0..d64, .self)` must never leak `.self` in matches_descendant_container_query"
    );
    assert!(
        compiled_65.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_65), child_d64),
            &full_env,
        ),
        "65-branch `:is(.cls > .d0..d64, .self)` must still match `.cls > .d64`"
    );

    //    (c) True fan-out budget exhaustion (> 64 fan-out splits across a single rule) + `.self`:
    //        spends exact 1 unit per split (branches 0..64 keep both variants; branch 64 keeps only
    //        its 1st variant and fails closed on its 2nd variant) and NEVER fails open to `.self`.
    let fanout_sel = (0..80)
        .map(|i| format!(":is(.s{i}, .a > .b{i}):is(.t{i}, .a > .c{i})"))
        .chain(std::iter::once(".self".to_owned()))
        .collect::<Vec<_>>()
        .join(", ");
    let fanout_compiled = CompiledSheet::parse_css(
        &format!("@container (width >= 200px) {{ :is({fanout_sel}) {{ width: 48px; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("fanout compiled");
    assert!(fanout_compiled.targets_descendants());
    let mut tree_fan = ElementTree::new();
    let fan_root = tree_fan
        .add_node(
            None,
            NodeFacts::new("view").with_class("a").with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .expect("fan_root");
    let fan_self = tree_fan
        .add_node(Some(fan_root), NodeFacts::new("view").with_class("self"))
        .expect("fan_self");
    let fan_s0_c0 = tree_fan
        .add_node(
            Some(fan_root),
            NodeFacts::new("view").with_class("s0").with_class("c0"),
        )
        .expect("fan_s0_c0");
    let fan_s63_c63 = tree_fan
        .add_node(
            Some(fan_root),
            NodeFacts::new("view").with_class("s63").with_class("c63"),
        )
        .expect("fan_s63_c63");
    let fan_s64_c64 = tree_fan
        .add_node(
            Some(fan_root),
            NodeFacts::new("view").with_class("s64").with_class("c64"),
        )
        .expect("fan_s64_c64");
    let fan_b64_t64 = tree_fan
        .add_node(
            Some(fan_root),
            NodeFacts::new("view").with_class("b64").with_class("t64"),
        )
        .expect("fan_b64_t64");
    let tree_fan = Arc::new(tree_fan);
    assert!(
        !fanout_compiled.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_fan), fan_self),
            &full_env,
        ),
        "fan-out budget exhaustion must fail closed and never leak `.self`"
    );
    assert!(
        fanout_compiled.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_fan), fan_s63_c63),
            &full_env,
        ),
        "exact budget accounting must keep all 64 extra splits (branch 63 2nd variant)"
    );
    assert!(
        !fanout_compiled.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_fan), fan_s64_c64),
            &full_env,
        ),
        "65th fan-out split (branch 64 2nd variant) must be fail-closed dropped upon budget exhaustion"
    );
    assert!(
        fanout_compiled.matches_descendant_container_query(
            &Facts::in_tree(Arc::clone(&tree_fan), fan_b64_t64),
            &full_env,
        ),
        "branch 64 1st variant (zero extra fan-out) must still survive"
    );
    let fanout_sheet = Sheet::try_intern_compiled(fanout_compiled).expect("intern fanout");
    let fanout_set = Compose::run(ComposeInput::new().with_caller(fanout_sheet)).expect("compose");
    let fanout_ancestors = fanout_set.descendant_utility_sheets();
    let resolve_fan = |node| {
        Resolve::run_with_written(
            ResolveInput::new(
                StyleSet::EMPTY,
                &Facts::in_tree(Arc::clone(&tree_fan), node),
                &Inherited::root(&full_env),
                &full_env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_utilities(&fanout_ancestors),
        )
        .expect("resolve fanout")
        .style
        .layout
        .width
    };
    assert_eq!(resolve_fan(fan_self), SizeValue::Auto);
    assert_eq!(
        resolve_fan(fan_s0_c0),
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(48)))
    );
    assert_eq!(
        resolve_fan(fan_s63_c63),
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(48)))
    );
    assert_eq!(resolve_fan(fan_s64_c64), SizeValue::Auto);
    assert_eq!(
        resolve_fan(fan_b64_t64),
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(48)))
    );

    // 7. Labeled `:host-context(...)` soundness (`matcher.rs` checks `cur = node_id` first, so
    //    `:host-context(.cls)` can match anchor itself and must NOT be classified as strict-descendant):
    //    - `:host-context(.cls)`, `:host-context(:is(.cls, .zzz))`, `:host-context(.cls) + view` -> NOT descendant;
    //    - `:host-context(:is(.cls, .zzz)) > view` -> pruned to `:host-context(:is(.cls)) > view`;
    //    - `:is(:host-context(.cls), .cls > .x)` -> pruned to `:is(.cls > .x)` (anchor HOST never leaks).
    let push_labeled_full = |sel: &str, width: &str| {
        let mut b = SheetBuilder::for_lowered_rules_with_matrix(CapabilityMatrix::FULL_CASCADE);
        b.push_lowered_rule(
            0,
            sel,
            &[],
            &[("width".to_owned(), width.to_owned(), false)],
            Some("cls"),
        )
        .expect("push labeled host-context");
        b.build()
    };
    let hc_anchor = push_labeled_full(":host-context(.cls)", "30px");
    assert!(
        !hc_anchor.targets_descendants(),
        "labeled `:host-context(.cls)` matches anchor itself when HOST and must not target descendants"
    );
    let hc_anchor_sheet = Sheet::try_intern_compiled(hc_anchor).expect("intern hc_anchor");
    let hc_anchor_set =
        Compose::run(ComposeInput::new().with_caller(hc_anchor_sheet)).expect("compose hc_anchor");
    assert!(
        hc_anchor_set.descendant_utility_sheets().is_empty(),
        "labeled `:host-context(.cls)` must never propagate via descendant_utility_sheets"
    );
    let hc_mixed_anchor = push_labeled_full(":host-context(:is(.cls, .zzz))", "30px");
    assert!(
        !hc_mixed_anchor.targets_descendants(),
        "labeled `:host-context(:is(.cls, .zzz))` cannot be pruned to strict descendant"
    );
    let hc_sibling = push_labeled_full(":host-context(.cls) + view", "30px");
    assert!(
        !hc_sibling.targets_descendants(),
        "labeled `:host-context(.cls) + view` matches sibling of anchor, not strict descendant"
    );

    // `:host-context(:is(.cls, .zzz)) > view` prunes `.zzz` and matches descendant of `.cls` only.
    let hc_child = push_labeled_full(":host-context(:is(.cls, .zzz)) > view", "32px");
    assert!(hc_child.targets_descendants());
    let hc_child_sheet = Sheet::try_intern_compiled(hc_child).expect("intern hc_child");
    let hc_child_set =
        Compose::run(ComposeInput::new().with_caller(hc_child_sheet)).expect("compose hc_child");
    let hc_child_ancestors = hc_child_set.descendant_utility_sheets();

    // `:is(:host-context(.cls), .cls > .x)` prunes anchor-capable `:host-context(.cls)` and keeps `.cls > .x`.
    let hc_mixed_is = push_labeled_full(":is(:host-context(.cls), .cls > .x)", "36px");
    assert!(hc_mixed_is.targets_descendants());
    let hc_mixed_sheet = Sheet::try_intern_compiled(hc_mixed_is).expect("intern hc_mixed");
    let hc_mixed_set =
        Compose::run(ComposeInput::new().with_caller(hc_mixed_sheet)).expect("compose hc_mixed");
    let hc_mixed_ancestors = hc_mixed_set.descendant_utility_sheets();

    let mut tree_hc = ElementTree::new();
    let hc_root_cls = tree_hc
        .add_node(
            None,
            NodeFacts::new("view")
                .with_class("cls")
                .with_states(PseudoStateFlags::HOST),
        )
        .expect("hc_root_cls");
    let hc_mid_x = tree_hc
        .add_node(
            Some(hc_root_cls),
            NodeFacts::new("view")
                .with_class("x")
                .with_states(PseudoStateFlags::HOST),
        )
        .expect("hc_mid_x");
    let hc_leaf_under_cls = tree_hc
        .add_node(Some(hc_mid_x), NodeFacts::new("view"))
        .expect("hc_leaf_under_cls");
    let hc_root_zzz = tree_hc
        .add_node(
            None,
            NodeFacts::new("view")
                .with_class("zzz")
                .with_states(PseudoStateFlags::HOST),
        )
        .expect("hc_root_zzz");
    let hc_leaf_under_zzz = tree_hc
        .add_node(Some(hc_root_zzz), NodeFacts::new("view"))
        .expect("hc_leaf_under_zzz");
    let tree_hc = Arc::new(tree_hc);

    let resolve_hc = |ancestors: &[SheetRef], node| {
        Resolve::run_with_written(
            ResolveInput::new(
                StyleSet::EMPTY,
                &Facts::in_tree(Arc::clone(&tree_hc), node),
                &Inherited::root(&full_env),
                &full_env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_utilities(ancestors),
        )
        .expect("resolve hc")
        .style
        .layout
        .width
    };
    assert_eq!(
        resolve_hc(&hc_child_ancestors, hc_leaf_under_cls),
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(32)))
    );
    assert_eq!(
        resolve_hc(&hc_child_ancestors, hc_leaf_under_zzz),
        SizeValue::Auto,
        "pruned `:host-context(:is(.cls, .zzz)) > view` must not leak `.zzz` branch"
    );
    assert_eq!(
        resolve_hc(&hc_mixed_ancestors, hc_mid_x),
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(36)))
    );
    assert_eq!(
        resolve_hc(&hc_mixed_ancestors, hc_root_cls),
        SizeValue::Auto,
        "pruned `:is(:host-context(.cls), .cls > .x)` must not match anchor HOST itself"
    );
    assert_eq!(
        resolve_hc(&hc_mixed_ancestors, hc_root_zzz),
        SizeValue::Auto,
        "pruned `:is(:host-context(.cls), .cls > .x)` must not leak onto unrelated node"
    );
}

#[test]
fn ancestor_components_propagate_descendant_rules_with_default_components_sheet() {
    use std::sync::OnceLock;

    let default_comp = CompiledSheet::parse_css(
        "button { display: flex; } icon { width: 12px; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("default components sheet");
    static RECIPE_CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static RECIPE_SHEET: Sheet = Sheet::scope_css(
        &[],
        "button { width: 80px; } button icon { width: 16px; }",
        &RECIPE_CACHE,
    );
    let parent_set =
        Compose::run(ComposeInput::new().with_recipe(&RECIPE_SHEET)).expect("compose recipe");
    let desc_comps = parent_set.descendant_component_sheets();
    assert_eq!(
        desc_comps.len(),
        1,
        "recipe sheet targeting descendants must propagate"
    );

    let mut tree = ElementTree::new();
    let btn = tree.add_node(None, NodeFacts::new("button")).expect("btn");
    let icon = tree
        .add_node(Some(btn), NodeFacts::new("icon"))
        .expect("icon");
    let tree = Arc::new(tree);
    let env = Environment::new();

    // Child icon with default_components + ancestor_components must apply `button icon { width: 16px }`
    // and MUST NOT leak non-descendant `button { width: 80px }` onto the icon.
    let icon_out = Resolve::run_with_written(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::in_tree(Arc::clone(&tree), icon),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_default_sheets(None, Some(&default_comp))
        .with_ancestor_components(&desc_comps),
    )
    .expect("resolve icon with ancestor_components");
    assert_eq!(
        icon_out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16))),
        "ancestor Origin::Components descendant rule must override default_components"
    );

    // Child's own Origin::Utilities must still beat ancestor Origin::Components.
    static UTIL_CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static CHILD_UTIL: Sheet = Sheet::scope_css(&[], "icon { width: 24px; }", &UTIL_CACHE);
    let child_set =
        Compose::run(ComposeInput::new().with_caller(&CHILD_UTIL)).expect("compose util");
    let icon_override = Resolve::run_with_written(
        ResolveInput::new(
            child_set,
            &Facts::in_tree(Arc::clone(&tree), icon),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_default_sheets(None, Some(&default_comp))
        .with_ancestor_components(&desc_comps),
    )
    .expect("resolve icon with child utility override");
    assert_eq!(
        icon_override.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(24))),
        "child Origin::Utilities must beat ancestor Origin::Components"
    );
}
