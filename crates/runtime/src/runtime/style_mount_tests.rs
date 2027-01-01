use std::sync::OnceLock;

use zenui_style::Opacity;
use zenui_style::cascade::{CompiledSheet, InlineDecl, Sheet, StyleSet};
use zenui_view::{element, on_click0, semantic_label};

use super::*;
use crate::{FakeClock, Runtime, once, signal};

#[test]
fn static_style_attr_populates_non_empty_style_set_and_dynamic_uses_inline_decls() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let opacity = signal(Opacity::percent(50));
            Ok(MountPlan::new(vec![
                element("view", vec![semantic_label("target")], Vec::new())
                    .with_css_style("width", once(zenui_style::px(120.0)))
                    .with_css_style("opacity", opacity),
                element(
                    "button",
                    vec![
                        semantic_label("bump"),
                        on_click0(move || opacity.set(Opacity::percent(80))),
                    ],
                    Vec::new(),
                ),
            ]))
        })
        .expect("mount");

    let snap = runtime.presentation().expect("snapshot");
    let el = snap.find_label("target").expect("target element");
    // 静态 style:width 进入 StyleSet（不再是 StyleSet::EMPTY）。
    assert_ne!(el.style_set(), StyleSet::EMPTY);
    assert!(el.style_set().has_compiled_cascade());
    assert_eq!(el.style_set().parts().inline().len(), 1);
    // 动态 style:opacity 落入 SnapshotElementExtras.inline_decls，不占 StyleSet 池。
    assert_eq!(el.inline_decls().len(), 1);
    let initial_set = el.style_set();
    let initial_inline = el.inline_decls().to_vec();

    let turn = runtime.click_label("bump").expect("click bump");
    assert!(turn.changed());
    let snap2 = runtime.presentation().expect("snapshot 2");
    let el2 = snap2.find_label("target").expect("target element 2");
    assert_eq!(
        el2.style_set(),
        initial_set,
        "reactive style:* must keep StyleSet handle unchanged"
    );
    assert_ne!(el2.inline_decls(), initial_inline.as_slice());
}

#[cfg(feature = "dynamic-class")]
#[test]
fn dynamic_class_toggles_caches_permutations_and_retains_last_on_error() {
    static CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static SCOPE: Sheet = Sheet::scope_css(&["card"], ".card { padding: 8px; }", &CACHE);

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let cls = signal("p-4 card".to_owned());
            Ok(MountPlan::new(vec![
                element("view", vec![semantic_label("box")], Vec::new())
                    .in_scope(&SCOPE)
                    .with_dynamic_class(cls.into()),
                element(
                    "button",
                    vec![
                        semantic_label("permute"),
                        on_click0(move || cls.set("card p-4".to_owned())),
                    ],
                    Vec::new(),
                ),
                element(
                    "button",
                    vec![
                        semantic_label("switch"),
                        on_click0(move || cls.set("p-2 bg-primary".to_owned())),
                    ],
                    Vec::new(),
                ),
                element(
                    "button",
                    vec![
                        semantic_label("back"),
                        on_click0(move || cls.set("p-4 card".to_owned())),
                    ],
                    Vec::new(),
                ),
                element(
                    "button",
                    vec![
                        semantic_label("bad"),
                        on_click0(move || cls.set("bad-one p-2 bad-two".to_owned())),
                    ],
                    Vec::new(),
                ),
            ]))
        })
        .expect("mount valid dynamic class");

    let set1 = runtime
        .presentation()
        .expect("snap1")
        .find_label("box")
        .expect("box")
        .style_set();
    assert!(set1.has_compiled_cascade());

    // 同 token 集逆序排列命中同一 StyleSet 句柄，不改变快照内容。
    let rep = runtime.click_label("permute").expect("permute");
    assert!(
        !rep.changed(),
        "permuted identical token set yields same StyleSet"
    );
    let set_perm = runtime
        .presentation()
        .expect("snap")
        .find_label("box")
        .expect("box")
        .style_set();
    assert_eq!(set1, set_perm);

    // 切到另一组合法类。
    let rep = runtime.click_label("switch").expect("switch");
    assert!(rep.changed());
    let set2 = runtime
        .presentation()
        .expect("snap2")
        .find_label("box")
        .expect("box")
        .style_set();
    assert_ne!(set2, set1);

    // 切回初始组合命中缓存并回到精确同一 StyleSet。
    let rep = runtime.click_label("back").expect("back");
    assert!(rep.changed());
    assert_eq!(
        runtime
            .presentation()
            .expect("snap")
            .find_label("box")
            .expect("box")
            .style_set(),
        set1
    );

    // 写入含多个非法 token 的动态 class：保留上次已提交 StyleSet，并在诊断中列出全部非法 token。
    let rep = runtime.click_label("bad").expect("bad");
    assert!(!rep.changed());
    assert_eq!(
        runtime
            .presentation()
            .expect("snap")
            .find_label("box")
            .expect("box")
            .style_set(),
        set1
    );
    let diags = runtime.take_diagnostics();
    assert_eq!(diags.len(), 1);
    match &diags[0] {
        RuntimeDiagnostic::StyleUpdateFailed {
            error: StyleMountError::UnknownClasses { tokens },
            ..
        } => assert_eq!(tokens, &["bad-one", "bad-two"]),
        other => panic!("unexpected diagnostic: {other:?}"),
    }
}

#[cfg(feature = "dynamic-class")]
#[test]
fn dynamic_class_mount_rejects_unknown_tokens_with_full_list_without_panic() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let err = runtime
        .mount(move || {
            let cls = signal("ghost-a p-4 ghost-b".to_owned());
            Ok(MountPlan::new(vec![
                element("view", Vec::new(), Vec::new()).with_dynamic_class(cls.into()),
            ]))
        })
        .expect_err("mount must reject unknown dynamic class tokens");
    assert_eq!(
        err,
        MountError::Style(StyleMountError::UnknownClasses {
            tokens: vec!["ghost-a".to_owned(), "ghost-b".to_owned()]
        })
    );
}

#[cfg(feature = "dynamic-class")]
#[test]
fn invalid_dynamic_class_does_not_pollute_thread_or_global_class_pools() {
    static CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static SCOPE: Sheet = Sheet::scope_css(&["card-iso"], ".card-iso { padding: 4px; }", &CACHE);

    let empty = ComposeInput::new();
    let err1 = compile_dynamic_class_set("sentinel-bad-alpha-9182", &empty, 0)
        .expect_err("pure unknown token must fail");
    assert_eq!(
        err1,
        StyleMountError::UnknownClasses {
            tokens: vec!["sentinel-bad-alpha-9182".to_owned()]
        }
    );
    let err2 = compile_dynamic_class_set("p-4 sentinel-bad-beta-9183", &empty, 0)
        .expect_err("mixed valid + unknown token must fail");
    assert_eq!(
        err2,
        StyleMountError::UnknownClasses {
            tokens: vec!["sentinel-bad-beta-9183".to_owned()]
        }
    );

    // 线程内缓存不得写入任何非法条目。
    let canonical1 = vec!["sentinel-bad-alpha-9182".to_owned()];
    let canonical2 = vec!["p-4".to_owned(), "sentinel-bad-beta-9183".to_owned()];
    CLASS_CACHE.with(|cache| {
        let guard = cache.borrow();
        assert!(!guard.entries.contains_key(&canonical1));
        assert!(!guard.entries.contains_key(&canonical2));
    });

    // 全局 LOWERED_CLASS_SHEETS 探针：若未入池，闭包将被执行并返回 Err("miss")（对全局池零写入）。
    let probe1 = Sheet::try_intern_lowered_class_with(&["sentinel-bad-alpha-9182"], || {
        Err::<CompiledSheet, _>("miss")
    });
    assert!(matches!(probe1, Err("miss")));
    let probe2 = Sheet::try_intern_lowered_class_with(&["p-4", "sentinel-bad-beta-9183"], || {
        Err::<CompiledSheet, _>("miss")
    });
    assert!(matches!(probe2, Err("miss")));

    // 跨作用域隔离：组件 A 声明 .card-iso 后合法缓存；组件 B 未声明该 hook 时必须拒绝。
    let mut scoped_compose = ComposeInput::new();
    scoped_compose.push_scope(SheetRef::new(&SCOPE));
    let ok_set = compile_dynamic_class_set("card-iso p-4", &scoped_compose, 0)
        .expect("declared hook in scoped component must succeed");
    assert_ne!(ok_set, StyleSet::EMPTY);

    let cross_err = compile_dynamic_class_set("card-iso p-4", &empty, 0)
        .expect_err("undeclared hook must be rejected even after another scope cached it");
    assert_eq!(
        cross_err,
        StyleMountError::UnknownClasses {
            tokens: vec!["card-iso".to_owned()]
        }
    );
}

#[test]
fn raw_inline_decls_enter_style_set_and_trigger_presentation_delta() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let decls = InlineDecl::parse_css(
        "padding: 12px; color: red !important",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inline");
    runtime
        .mount(move || {
            Ok(MountPlan::new(vec![
                element("view", Vec::new(), Vec::new()).with_inline_decls(decls),
            ]))
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let el = snap.roots()[0].as_element().expect("el");
    assert_ne!(el.style_set(), StyleSet::EMPTY);
    assert_eq!(el.style_set().parts().inline().len(), 2);
}

#[test]
fn inline_style_cached_error_propagates_to_mount_error_without_panic() {
    static ERR_CACHE: OnceLock<Box<[InlineDecl]>> = OnceLock::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let err = runtime
        .mount(|| {
            let res = InlineDecl::parse_css_cached(
                &ERR_CACHE,
                "mask-type: luminance",
                CapabilityMatrix::CURRENT,
            );
            Ok(MountPlan::new(vec![
                element("view", Vec::new(), Vec::new()).with_inline_decls_result(res),
            ]))
        })
        .expect_err("cached inline style error must surface as MountError::Style");
    assert!(
        matches!(err, MountError::Style(StyleMountError::Capability { .. })),
        "expected Capability error, got {err:?}"
    );
}

#[cfg(feature = "dynamic-class")]
#[test]
fn caller_static_class_beats_child_root_dynamic_class_on_mount_and_refresh() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let caller_sheet = Sheet::try_intern_compiled_class(
        &["z-caller-static-probe"],
        CompiledSheet::parse_css(
            ".z-caller-static-probe { background-color: rgb(255, 0, 0); }",
            CapabilityMatrix::CURRENT,
        )
        .expect("caller css"),
    )
    .expect("intern caller");

    runtime
        .mount(move || {
            let cls = signal("bg-blue-500".to_owned());
            let child = zenui_view::component("Child", move || {
                Ok(MountPlan::new(vec![
                    element("view", vec![semantic_label("root")], Vec::new())
                        .with_dynamic_class(cls.into()),
                ]))
            })
            .with_caller_sheet(caller_sheet);
            Ok(MountPlan::new(vec![
                child,
                element(
                    "button",
                    vec![
                        semantic_label("flip"),
                        on_click0(move || cls.set("bg-green-500".to_owned())),
                    ],
                    Vec::new(),
                ),
            ]))
        })
        .expect("mount");

    for step in 0..2 {
        let snap = runtime.presentation().expect("snap");
        let el = snap.find_label("root").expect("root");
        let utils = el.style_set().parts().utilities().to_vec();
        assert_eq!(
            utils.len(),
            2,
            "step {step}: expected child + caller utilities"
        );
        assert!(
            std::ptr::eq(utils[1].sheet(), caller_sheet),
            "step {step}: parent caller sheet must remain last in utilities origin"
        );
        if step == 0 {
            runtime.click_label("flip").expect("flip");
        }
    }
}

#[test]
fn inline_overflow_visible_overrides_class_overflow_hidden_for_clip_check() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let hidden = Sheet::try_intern_compiled_class(
        &["overflow-hidden"],
        CompiledSheet::parse_css(
            ".overflow-hidden { overflow: hidden; }",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse hidden"),
    )
    .expect("intern");
    let reset = InlineDecl::parse_css("overflow: visible", CapabilityMatrix::CURRENT)
        .expect("parse overflow visible");
    runtime
        .mount(move || {
            Ok(MountPlan::new(vec![
                zenui_view::element("view", vec![semantic_label("box")], Vec::new())
                    .with_caller_sheet(hidden)
                    .with_inline_decls(reset),
            ]))
        })
        .expect("mount");
    let target_id = runtime
        .presentation()
        .expect("snap")
        .find_label("box")
        .expect("box")
        .id();
    let clips = {
        let state = runtime.state.borrow();
        let slot = state
            .elements
            .iter()
            .position(|el| el.id == target_id)
            .expect("mounted element");
        crate::runtime::observe::element_clips_vertically_for_test(&state, slot)
    };
    assert!(
        !clips,
        "inline `overflow: visible` must override `overflow-hidden` in vertical-clip detection"
    );
}

#[test]
fn element_style_set_overflow_matches_id_selector_and_enforces_dynamic_class_caps() {
    let sheet = Sheet::try_intern_compiled_class(
        &["id-overflow-probe"],
        CompiledSheet::parse_css(
            "#scroll-box { overflow-x: hidden; overflow-y: auto; }",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse"),
    )
    .expect("intern");
    let mut compose = ComposeInput::default();
    compose.push_scope(SheetRef::new(sheet));
    let style_set = Compose::run(compose).expect("compose");
    let attrs = vec![SnapshotAttr::new(
        "id",
        SnapshotValue::Text(String::from("scroll-box")),
    )];
    let (ox, oy) = element_style_set_overflow(
        "view",
        &attrs,
        &SnapshotSemantics::default(),
        false,
        style_set,
        &[],
    );
    assert_eq!(ox, Some(OverflowVal::Hidden));
    assert_eq!(oy, Some(OverflowVal::Auto));

    // 校验动态 class 超长字节与超量 token 防护，防止恶意超长输入放大分配。
    let empty_base = ComposeInput::default();
    let oversized_bytes = "a ".repeat(MAX_DYNAMIC_CLASS_BYTES / 2 + 1);
    assert!(matches!(
        compile_dynamic_class_set(&oversized_bytes, &empty_base, 0),
        Err(StyleMountError::Capacity(_))
    ));
    let oversized_tokens = "a ".repeat(MAX_DYNAMIC_CLASS_TOKENS + 1);
    assert!(matches!(
        compile_dynamic_class_set(&oversized_tokens, &empty_base, 0),
        Err(StyleMountError::Capacity(_))
    ));
}

#[test]
fn dynamic_css_color_memo_chain_inside_for_updates_on_store_commit() {
    use crate::prelude::*;
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoRow, TodoStore};
    use zenui_style::{Color, token::ColorToken};
    use zenui_view::{
        ForStore, MountPlan, PlanNode, Read, element, for_each, keyed_attr, on_change, on_click0,
        semantic_label,
    };

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let todos = TodoStore::new();
            let visible = {
                let todos = todos.clone();
                memo(move || todos.rows(TodoFilter::All))
            };
            let add_todos = todos.clone();
            let row_todos = todos.clone();
            Ok(MountPlan::new(vec![
                element(
                    "button",
                    vec![
                        semantic_label("Add A"),
                        on_click0(move || {
                            let _ = add_todos.insert("A");
                        }),
                    ],
                    Vec::new(),
                ),
                for_each(
                    todos.for_source(visible),
                    |row: &TodoRow| row.id,
                    move |row| {
                        let row_id = row.id();
                        let completed = row_todos.completed(row_id);
                        let done = memo(move || completed.get().is_ok_and(|d| d));
                        let tint = memo(move || {
                            if done.get() {
                                Color::Token(ColorToken::MutedForeground)
                            } else {
                                Color::Token(ColorToken::Foreground)
                            }
                        });
                        let change_todos = row_todos.clone();
                        Ok(MountPlan::new(vec![element(
                            "view",
                            Vec::new(),
                            vec![
                                element(
                                    "checkbox",
                                    vec![
                                        keyed_attr(
                                            "checked",
                                            zenui_style::vocabulary::AttrKey::Checked,
                                            completed,
                                        ),
                                        semantic_label("Complete A"),
                                        on_change(move |event: &mut crate::ChangeEvent| {
                                            let d = event.proposed();
                                            let _ = change_todos.set_completed(row_id, d);
                                        }),
                                    ],
                                    Vec::new(),
                                ),
                                element(
                                    "text",
                                    vec![semantic_label("RowA")],
                                    vec![PlanNode::Text(Read::Static("A".to_owned()))],
                                )
                                .with_css_style("color", tint),
                            ],
                        )]))
                    },
                ),
            ]))
        })
        .expect("mount");
    runtime.click_label("Add A").expect("add A");
    let before = runtime
        .presentation()
        .expect("before")
        .find_label("RowA")
        .expect("RowA")
        .inline_decls()
        .to_vec();
    assert_eq!(before.len(), 1);
    runtime.change("Complete A", true).expect("complete A");
    let after = runtime
        .presentation()
        .expect("after")
        .find_label("RowA")
        .expect("RowA")
        .inline_decls()
        .to_vec();
    assert_ne!(
        before, after,
        "two-hop memo style:color inside For must update when completed changes"
    );
}

#[test]
fn single_property_style_rejects_semicolon_smuggling_at_mount_and_refresh() {
    let mut rt = Runtime::with_clock(FakeClock::new());
    let err = rt
        .mount(|| {
            Ok(MountPlan::new(vec![
                element("view", Vec::new(), Vec::new())
                    .with_css_style("width", "10px; background-color: red"),
            ]))
        })
        .expect_err("smuggled declaration must be rejected at mount");
    assert!(matches!(err, MountError::Style(_)), "{err:?}");

    // 动态刷新偷渡第二条声明时必须拒绝，保留先前已提交声明并记录诊断。
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount(|| {
        let w = signal(String::from("10px"));
        Ok(MountPlan::new(vec![
            element("view", vec![semantic_label("box")], Vec::new()).with_css_style("width", w),
            element(
                "button",
                vec![
                    semantic_label("smuggle"),
                    on_click0(move || w.set(String::from("20px; background-color: red"))),
                ],
                Vec::new(),
            ),
        ]))
    })
    .expect("mount");
    let before = rt2
        .presentation()
        .expect("before")
        .find_label("box")
        .expect("box")
        .inline_decls()
        .to_vec();
    assert_eq!(before.len(), 1);
    rt2.click_label("smuggle").expect("smuggle click");
    let after = rt2
        .presentation()
        .expect("after")
        .find_label("box")
        .expect("box")
        .inline_decls()
        .to_vec();
    assert_eq!(
        after, before,
        "smuggled refresh must not commit or inject extra declarations"
    );
    assert!(
        rt2.take_diagnostics()
            .iter()
            .any(|d| matches!(d, RuntimeDiagnostic::StyleUpdateFailed { .. })),
        "smuggled refresh must emit StyleUpdateFailed diagnostic"
    );
}

#[cfg(feature = "dynamic-class")]
#[test]
fn part_context_multi_dynamic_classes_and_caller_inline_precedence() {
    use crate::prelude::*;
    use zenui_style::cascade::{
        ColorRgba, Environment, Facts, Inherited, LengthPercentage, NodeFacts, Resolve,
    };
    use zenui_view::{ForStore, PartContext, for_each};

    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(|| {
        let p1_cls = signal(String::from("p-1"));
        let p2_cls = signal(String::from("text-xs"));
        let el_cls = signal(String::from("p-4"));
        let part_dyn_color = signal(String::from("rgb(255, 0, 0)"));

        let part = PartContext::new()
            .class_input(p1_cls)
            .css_style("background-color", "rgb(10, 20, 30)")
            .css_style("color", part_dyn_color)
            .merge(PartContext::new().class_input(p2_cls));

        let caller_inline = InlineDecl::parse_css(
            "background-color: rgb(1, 2, 3); color: rgb(4, 5, 6)",
            CapabilityMatrix::CURRENT,
        )
        .expect("caller inline");
        let node = part
            .apply_to(
                element("view", vec![semantic_label("target")], Vec::new())
                    .with_dynamic_class(el_cls.into())
                    .with_inline_decls(caller_inline),
            )
            .expect("apply_to");

        // 验证 `For::with_dynamic_class` 同样作用于行根节点并响应刷新。
        use crate::runtime::tests::todo_fixture::{TodoFilter, TodoRow, TodoStore};
        let todos = TodoStore::new();
        let visible = {
            let todos = todos.clone();
            memo(move || todos.rows(TodoFilter::All))
        };
        let seed_todos = todos.clone();
        let row_cls = signal(String::from("p-2"));
        let rows_node = for_each(
            todos.for_source(visible),
            |row: &TodoRow| row.id,
            |_| {
                Ok(MountPlan::new(vec![element(
                    "view",
                    vec![semantic_label("row")],
                    Vec::new(),
                )]))
            },
        )
        .with_dynamic_class(row_cls.into());

        Ok(MountPlan::new(vec![
            node,
            rows_node,
            element(
                "button",
                vec![
                    semantic_label("seed"),
                    on_click0(move || {
                        let _ = seed_todos.insert("Item1");
                    }),
                ],
                Vec::new(),
            ),
            element(
                "button",
                vec![
                    semantic_label("flip"),
                    on_click0(move || {
                        p1_cls.set(String::from("p-8"));
                        el_cls.set(String::from(""));
                        part_dyn_color.set(String::from("rgb(0, 255, 0)"));
                        row_cls.set(String::from("p-6"));
                    }),
                ],
                Vec::new(),
            ),
        ]))
    })
    .expect("mount");
    rt.click_label("seed").expect("seed row");

    let resolve_el = |el: &zenui_presentation::SnapshotElement| {
        let env = Environment::new();
        let mut facts_node = NodeFacts::new("view");
        el.style_set().with_parts(|parts| {
            for s in parts.utilities() {
                if let Some(toks) = s.sheet().tokens() {
                    for &t in toks {
                        facts_node.classes.push(t.to_owned());
                    }
                }
            }
        });
        Resolve::run_with_extra_inline(
            ResolveInput::new(
                el.style_set(),
                &Facts::standalone(facts_node),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            el.inline_decls(),
        )
        .expect("resolve")
        .style
    };
    let pad_px = |lp: LengthPercentage| match lp {
        LengthPercentage::Px(px) => px.to_f64_px(),
        other => panic!("expected px padding, got {other:?}"),
    };

    let snap = rt.presentation().expect("initial");
    let target = snap.find_label("target").expect("target");
    let st = resolve_el(target);
    // 元素动态 class `p-4`（16px）胜过部件动态 class `p-1`（4px），且第二条部件动态 class `text-xs` 仍保留。
    assert!((pad_px(st.layout.padding.top) - 16.0).abs() < 0.1);
    assert!((st.text.font_size.to_f64_px() - 12.0).abs() < 0.1);
    // 调用方静态 `style="..."` 胜过部件静态与动态 `css_style`。
    assert_eq!(st.paint.background_color, ColorRgba::new(1, 2, 3, 255));
    assert_eq!(st.text.color, ColorRgba::new(4, 5, 6, 255));
    let row_st = resolve_el(snap.find_label("row").expect("row"));
    assert!((pad_px(row_st.layout.padding.top) - 8.0).abs() < 0.1);

    // 刷新后：`el_cls` 清空、`p1_cls` 变为 `p-8`（32px）立即生效；调用方 `color` 依然压过部件动态更新；For 行变为 `p-6`（24px）。
    rt.click_label("flip").expect("flip");
    let snap2 = rt.presentation().expect("after flip");
    let st2 = resolve_el(snap2.find_label("target").expect("target"));
    assert!((pad_px(st2.layout.padding.top) - 32.0).abs() < 0.1);
    assert!((st2.text.font_size.to_f64_px() - 12.0).abs() < 0.1);
    assert_eq!(st2.text.color, ColorRgba::new(4, 5, 6, 255));
    let row_st2 = resolve_el(snap2.find_label("row").expect("row"));
    assert!((pad_px(row_st2.layout.padding.top) - 24.0).abs() < 0.1);
}

#[test]
fn inline_folding_preserves_shorthand_transitive_and_mixed_case_source_order() {
    use crate::prelude::*;
    use zenui_style::cascade::{
        ColorRgba, Environment, Facts, Inherited, LengthPercentage, NodeFacts, Resolve,
        StandardProperty,
    };
    use zenui_view::PartContext;

    // 单源 `StandardProperty::may_overlap` 的对称性、别名与 `all` 语义检查。
    assert!(StandardProperty::PaddingTop.may_overlap(StandardProperty::Padding));
    assert!(StandardProperty::Padding.may_overlap(StandardProperty::PaddingTop));
    assert!(StandardProperty::PaddingInline.may_overlap(StandardProperty::Padding));
    assert!(StandardProperty::WhiteSpace.may_overlap(StandardProperty::TextWrap));
    assert!(StandardProperty::WebkitUserSelect.may_overlap(StandardProperty::UserSelect));
    assert!(StandardProperty::All.may_overlap(StandardProperty::Color));
    assert!(!StandardProperty::All.may_overlap(StandardProperty::Direction));
    assert!(!StandardProperty::Color.may_overlap(StandardProperty::PaddingLeft));

    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(|| {
        let dyn_pt = signal(String::from("24px"));
        let dyn_pi = signal(String::from("30px"));
        let dyn_bw = signal(String::from("4px"));
        let dyn_color = signal(String::from("rgb(255, 0, 0)"));

        // 1) 动态长手 + 调用方静态简写 + 后续静态长手（传递屏障）+ 不相关静态属性（仍折叠进 StyleSet）。
        let shorthand_node = PartContext::new()
            .css_style("padding-top", dyn_pt)
            .apply_to(
                element("view", vec![semantic_label("shorthand")], Vec::new())
                    .with_inline_decls(
                        InlineDecl::parse_css(
                            "padding: 8px; padding-bottom: 18px; opacity: 0.5",
                            CapabilityMatrix::CURRENT,
                        )
                        .expect("shorthand inline"),
                    ),
            )
            .expect("apply shorthand");

        // 2) 动态逻辑简写 `padding-inline` + 调用方静态简写 `padding: 10px`。
        let logical_shorthand_node = PartContext::new()
            .css_style("padding-inline", dyn_pi)
            .apply_to(
                element("view", vec![semantic_label("logical-shorthand")], Vec::new())
                    .with_inline_decls(
                        InlineDecl::parse_css("padding: 10px", CapabilityMatrix::CURRENT)
                            .expect("logical inline"),
                    ),
            )
            .expect("apply logical shorthand");

        // 3) 动态 `border-width` + 静态 `border-inline`（重叠）+ 静态 `border-left-color`（仅与前者传递重叠）。
        let transitive_border_node = PartContext::new()
            .css_style("border-width", dyn_bw)
            .apply_to(
                element("view", vec![semantic_label("transitive-border")], Vec::new())
                    .with_inline_decls(
                        InlineDecl::parse_css(
                            "border-inline: 2px solid rgb(200, 0, 0); border-left-color: rgb(0, 0, 200)",
                            CapabilityMatrix::CURRENT,
                        )
                        .expect("border inline"),
                    ),
            )
            .expect("apply transitive border");

        // 4) 混合大小写动态 `Color` + 调用方静态 `color` 与 `padding-inline-start` → `padding-left` 顺序。
        let mixed_case_node = PartContext::new()
            .css_style("Color", dyn_color)
            .apply_to(
                element("view", vec![semantic_label("mixed-case")], Vec::new())
                    .with_inline_decls(
                        InlineDecl::parse_css(
                            "color: rgb(9, 8, 7); padding-inline-start: 10px; padding-left: 20px",
                            CapabilityMatrix::CURRENT,
                        )
                        .expect("mixed case inline"),
                    ),
            )
            .expect("apply mixed case");

        // 5) 动态 `color` + 调用方 `all: unset` + 后续 `display`/`cursor`/`opacity`（全部受 `all` 屏障保序）。
        let all_node = PartContext::new()
            .css_style("color", dyn_color)
            .apply_to(
                element("view", vec![semantic_label("all-reset")], Vec::new())
                    .with_inline_decls(
                        InlineDecl::parse_css(
                            "all: unset; display: block; cursor: default; opacity: 0.25",
                            CapabilityMatrix::CURRENT,
                        )
                        .expect("all inline"),
                    ),
            )
            .expect("apply all");

        Ok(MountPlan::new(vec![
            shorthand_node,
            logical_shorthand_node,
            transitive_border_node,
            mixed_case_node,
            all_node,
        ]))
    })
    .expect("mount");

    let resolve_el = |el: &zenui_presentation::SnapshotElement| {
        let env = Environment::new();
        Resolve::run_with_extra_inline(
            ResolveInput::new(
                el.style_set(),
                &Facts::standalone(NodeFacts::new("view")),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            el.inline_decls(),
        )
        .expect("resolve")
        .style
    };
    let pad_px = |lp: LengthPercentage| match lp {
        LengthPercentage::Px(px) => px.to_f64_px(),
        other => panic!("expected px padding, got {other:?}"),
    };

    let snap = rt.presentation().expect("snap");

    // 1) `padding: 8px` 覆盖动态 `padding-top: 24px`，且后续 `padding-bottom: 18px` 胜过 `padding: 8px`；
    //    不相关的 `opacity: 0.5` 安全折叠进 `StyleSet::inline`（不留在动态 `inline_decls` 里）。
    let el1 = snap.find_label("shorthand").expect("shorthand");
    let st1 = resolve_el(el1);
    assert!((pad_px(st1.layout.padding.top) - 8.0).abs() < 0.1);
    assert!((pad_px(st1.layout.padding.bottom) - 18.0).abs() < 0.1);
    assert!((st1.paint.opacity.to_f64() - 0.5).abs() < 1e-3);
    assert!(
        el1.inline_decls()
            .iter()
            .all(|d| d.decl().property != PropertyId::Standard(StandardProperty::Opacity)),
        "unrelated static opacity should fold into StyleSet inline"
    );

    // 2) `padding: 10px` 胜过前置动态 `padding-inline: 30px`。
    let st2 = resolve_el(snap.find_label("logical-shorthand").expect("logical"));
    assert!((pad_px(st2.layout.padding.left) - 10.0).abs() < 0.1);
    assert!((pad_px(st2.layout.padding.right) - 10.0).abs() < 0.1);

    // 3) `border-left-color` 胜过前置静态 `border-inline`（尽管它不与动态 `border-width` 直接重叠）。
    let st3 = resolve_el(snap.find_label("transitive-border").expect("border"));
    assert_eq!(st3.paint.border_color.left, ColorRgba::new(0, 0, 200, 255));
    assert_eq!(st3.paint.border_color.right, ColorRgba::new(200, 0, 0, 255));

    // 4) 混合大小写 `Color` 被后续 `color` 覆盖，且 `padding-inline-start` → `padding-left` 保持源序。
    let st4 = resolve_el(snap.find_label("mixed-case").expect("mixed"));
    assert_eq!(st4.text.color, ColorRgba::new(9, 8, 7, 255));
    assert!((pad_px(st4.layout.padding.left) - 20.0).abs() < 0.1);

    // 5) `all: unset` 覆盖动态 `color`，且后续 `opacity: 0.25` 不被 `all: unset` 反转覆盖。
    let st5 = resolve_el(snap.find_label("all-reset").expect("all"));
    assert_ne!(st5.text.color, ColorRgba::new(255, 0, 0, 255));
    assert!((st5.paint.opacity.to_f64() - 0.25).abs() < 1e-3);
}

#[test]
fn override_inlines_beat_component_dynamic_longhands_and_preserve_shorthand_order() {
    use zenui_style::cascade::{
        CapabilityMatrix, Environment, Facts, Inherited, InlineDecl, LengthPercentage, NodeFacts,
        Resolve, ResolveInput, ThemeGeneration,
    };
    use zenui_view::{MountPlan, PartContext, element, on_click0, semantic_label};

    let mut rt = Runtime::new();
    rt.mount(move || {
        let dyn_pt = crate::signal::signal(String::from("24px"));
        let comp_el = element("view", vec![semantic_label("override-target")], Vec::new())
            .with_css_style("padding-top", dyn_pt);
        let overrides = PartContext::new()
            .inline_decl(
                InlineDecl::parse_css("padding: 12px", CapabilityMatrix::CURRENT)
                    .expect("override shorthand")[0],
            )
            .css_style("padding-bottom", "30px");
        let node = overrides
            .apply_overrides_to(comp_el)
            .expect("apply overrides");
        let bump = element(
            "button",
            vec![
                semantic_label("bump-top"),
                on_click0(move || dyn_pt.set(String::from("40px"))),
            ],
            Vec::new(),
        );
        Ok(MountPlan::new(vec![node, bump]))
    })
    .expect("mount");

    let resolve_pad = |rt: &Runtime| {
        let snap = rt.presentation().expect("snap");
        let el = snap.find_label("override-target").expect("target");
        let env = Environment::new();
        let style = Resolve::run_with_extra_inline(
            ResolveInput::new(
                el.style_set(),
                &Facts::standalone(NodeFacts::new("view")),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            el.inline_decls(),
        )
        .expect("resolve")
        .style;
        let px = |lp: LengthPercentage| match lp {
            LengthPercentage::Px(v) => v.to_f64_px(),
            other => panic!("expected px, got {other:?}"),
        };
        (
            px(style.layout.padding.top),
            px(style.layout.padding.bottom),
        )
    };

    let (top, bottom) = resolve_pad(&rt);
    assert!(
        (top - 12.0).abs() < 0.1,
        "call-site shorthand padding: 12px must override component dynamic padding-top, got {top}"
    );
    assert!(
        (bottom - 30.0).abs() < 0.1,
        "call-site padding-bottom: 30px must override padding: 12px, got {bottom}"
    );

    // 动态长属性更新后，调用点简写仍必须保持严格后胜源序。
    rt.click_label("bump-top").expect("update");
    let (top_after, bottom_after) = resolve_pad(&rt);
    assert!((top_after - 12.0).abs() < 0.1);
    assert!((bottom_after - 30.0).abs() < 0.1);
}

#[cfg(not(feature = "dynamic-class"))]
#[test]
fn without_dynamic_class_feature_markers_and_hooks_stay_isolated_from_lowered_pool() {
    static HOOK_CACHE: OnceLock<CompiledSheet> = OnceLock::new();
    static HOOK_SCOPE: Sheet =
        Sheet::scope_css(&["hidden"], ".hidden { padding: 6px; }", &HOOK_CACHE);

    let mut scoped_compose = ComposeInput::new();
    scoped_compose.push_scope(SheetRef::new(&HOOK_SCOPE));

    // 1. 内置标记类与作用域 `css!` 钩子类在关闭 `dynamic-class` 时均被允许且复用同一表句柄。
    let s1 = compile_dynamic_class_sheet("group hidden", &scoped_compose)
        .expect("marker + scope hook allowed")
        .expect("non-empty");
    let s2 = compile_dynamic_class_sheet("hidden group", &scoped_compose)
        .expect("permuted allowed")
        .expect("non-empty");
    assert!(std::ptr::eq(s1.sheet(), s2.sheet()));

    // 2. 绝不写入全局 `lowered_class_sheet_pool()`：探针闭包必须未被命中。
    let probe =
        Sheet::try_intern_lowered_class_with(&["hidden"], || Err::<CompiledSheet, _>("miss"));
    assert!(
        matches!(probe, Err("miss")),
        "no-feature dynamic hook must never poison global lowered_class_sheet_pool"
    );

    // 3. 未在作用域声明的运行期 Tailwind 工具类必须返回显式 Capability 错误。
    let empty_compose = ComposeInput::new();
    let err = compile_dynamic_class_sheet("p-4", &empty_compose)
        .expect_err("runtime utility must fail without dynamic-class feature");
    assert!(
        matches!(err, StyleMountError::Capability { ref target, .. } if target == "dynamic-class"),
        "expected dynamic-class Capability error, got {err:?}"
    );
}

#[test]
fn dynamic_sheet_class_input_updates_reactively_without_runtime_tailwind() {
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Environment, Facts, Inherited, LengthPercentage,
        NodeFacts, Resolve, ResolveInput, Sheet, SheetRef, ThemeGeneration,
    };
    use zenui_view::{MountPlan, element, on_click0, semantic_label};

    let sheet_a =
        CompiledSheet::parse_css(".p-a { padding-top: 12px; }", CapabilityMatrix::CURRENT)
            .expect("sheet a");
    let sheet_b =
        CompiledSheet::parse_css(".p-b { padding-top: 28px; }", CapabilityMatrix::CURRENT)
            .expect("sheet b");
    let ref_a =
        SheetRef::new(Sheet::try_intern_compiled_class(&["p-a"], sheet_a).expect("intern a"));
    let ref_b =
        SheetRef::new(Sheet::try_intern_compiled_class(&["p-b"], sheet_b).expect("intern b"));

    let mut rt = Runtime::new();
    rt.mount(move || {
        let mode = crate::signal::signal(0_u8);
        let sheet_memo = crate::signal::memo(move || match mode.get() {
            0 => ref_a,
            1 => ref_b,
            _ => SheetRef::EMPTY,
        });
        let target = element("view", vec![semantic_label("dyn-sheet-target")], Vec::new())
            .with_class_input(sheet_memo);
        let btn = element(
            "button",
            vec![
                semantic_label("next-sheet"),
                on_click0(move || mode.set((mode.get() + 1) % 3)),
            ],
            Vec::new(),
        );
        Ok(MountPlan::new(vec![target, btn]))
    })
    .expect("mount");

    let resolve_pad_top = |rt: &Runtime| {
        let snap = rt.presentation().expect("snap");
        let el = snap.find_label("dyn-sheet-target").expect("target");
        let env = Environment::new();
        let mut nf = NodeFacts::new("view");
        el.style_set().with_parts(|parts| {
            for s in parts.utilities() {
                if let Some(toks) = s.sheet().tokens() {
                    for &t in toks {
                        nf.classes.push(t.to_owned());
                    }
                }
            }
        });
        let st = Resolve::run(ResolveInput::new(
            el.style_set(),
            &Facts::standalone(nf),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve");
        match st.layout.padding.top {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px, got {other:?}"),
        }
    };

    assert!((resolve_pad_top(&rt) - 12.0).abs() < 0.1);
    rt.click_label("next-sheet").expect("switch to b");
    assert!((resolve_pad_top(&rt) - 28.0).abs() < 0.1);
    rt.click_label("next-sheet").expect("switch to empty");
    assert!((resolve_pad_top(&rt) - 0.0).abs() < 0.1);
    rt.click_label("next-sheet").expect("switch back to a");
    assert!((resolve_pad_top(&rt) - 12.0).abs() < 0.1);

    // 跨 crate `SheetRef::EMPTY` 等价性与 `ClassInput::from` 归一，以及 `Signal<SheetRef>` 卸载验证。
    assert!(matches!(
        zenui_view::ClassInput::from(SheetRef::EMPTY),
        zenui_view::ClassInput::Empty
    ));
    assert!(matches!(
        zenui_view::ClassInput::from(SheetRef::new(&Sheet::EMPTY)),
        zenui_view::ClassInput::Empty
    ));
    assert_eq!(SheetRef::EMPTY, SheetRef::new(&Sheet::EMPTY));

    let mut rt_sig = Runtime::new();
    rt_sig
        .mount(move || {
            let show_sig = crate::signal::signal(true);
            let sig_sheet = crate::signal::signal(ref_a);
            let branch = zenui_view::show(
                show_sig,
                move || {
                    let child =
                        element("view", vec![semantic_label("sig-sheet-target")], Vec::new())
                            .with_class_input(sig_sheet);
                    Ok(MountPlan::new(vec![child]))
                },
                None,
            );
            let switch_btn = element(
                "button",
                vec![
                    semantic_label("switch-sig"),
                    on_click0(move || sig_sheet.set(ref_b)),
                ],
                Vec::new(),
            );
            let hide_btn = element(
                "button",
                vec![
                    semantic_label("hide-sig"),
                    on_click0(move || show_sig.set(false)),
                ],
                Vec::new(),
            );
            Ok(MountPlan::new(vec![branch, switch_btn, hide_btn]))
        })
        .expect("mount signal SheetRef");
    let resolve_sig_pad = |rt: &Runtime| {
        let snap = rt.presentation().expect("snap");
        let el = snap.find_label("sig-sheet-target").expect("target");
        let env = Environment::new();
        let mut nf = NodeFacts::new("view");
        el.style_set().with_parts(|parts| {
            for s in parts.utilities() {
                if let Some(toks) = s.sheet().tokens() {
                    for &t in toks {
                        nf.classes.push(t.to_owned());
                    }
                }
            }
        });
        let st = Resolve::run(ResolveInput::new(
            el.style_set(),
            &Facts::standalone(nf),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve");
        match st.layout.padding.top {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px, got {other:?}"),
        }
    };
    assert!((resolve_sig_pad(&rt_sig) - 12.0).abs() < 0.1);
    rt_sig
        .click_label("switch-sig")
        .expect("switch signal SheetRef");
    assert!((resolve_sig_pad(&rt_sig) - 28.0).abs() < 0.1);
    rt_sig
        .click_label("hide-sig")
        .expect("teardown signal SheetRef");
    assert!(
        rt_sig
            .presentation()
            .expect("snap after teardown")
            .find_label("sig-sheet-target")
            .is_none()
    );
}
