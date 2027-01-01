use super::*;
use quote::quote;

#[test]
fn css_blocks_are_hoisted_into_a_scope_sheet_and_injected_into_every_view() {
    let expanded = expand_component(
        quote! {},
        quote! {
            pub fn Card() -> MountResult<MountPlan> {
                css! {
                    .card { --sheen: oklch(1 0 0 / 0.35); }
                    [data-slot="row"]:has(:checked) [data-slot="label"] { color: var(--color-brand); }
                }
                css! { .card:hover { color: red; } .footer { color: blue; } }
                let open = signal(false);
                view! { <view class="card flex"><Probe /></view> }
                view! { <view class="footer" /> }
            }
        },
    )
    .expect("a component with `css!` blocks expands");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains(
            "Sheet :: scope_static_sheet (& [\"card\" , \"footer\"] , & __ZENUI_SCOPE_STATIC , & __ZENUI_SCOPE_CACHE"
        ),
        "两个块合成一张表，hook 按首次出现去重且发射 StaticSheet 静态 IR：{tokens}"
    );
    let scope_sheet = decode_first_sheet_blob(&expanded);
    assert_eq!(scope_sheet.hooks(), &["card", "footer"]);
    assert_eq!(scope_sheet.rule_count(), 4);
    assert!(
        tokens.contains("static __ZENUI_SCOPE_CACHE : :: std :: sync :: OnceLock"),
        "{tokens}"
    );
    assert!(
        tokens.contains("static __ZENUI_SCOPE : :: zenui :: style :: cascade :: Sheet"),
        "{tokens}"
    );
    assert!(
        !tokens.contains("css !"),
        "`css!` 语句已从函数体移除：{tokens}"
    );
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        2,
        "函数体里每个 `view!` 都拿到作用域表：{tokens}"
    );
    assert!(tokens.contains("let open = signal (false) ;"), "{tokens}");
}

#[test]
fn a_component_without_css_keeps_its_body_and_its_views_unscoped() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                view! { <view class="flex" /> }
            }
        },
    )
    .expect("a component without `css!` expands");
    let tokens = expanded.to_string();
    assert!(!tokens.contains("__ZENUI_SCOPE"), "{tokens}");
    assert!(!tokens.contains("in_scope"), "{tokens}");
}

#[test]
fn css_outside_a_statement_position_is_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                let sheet = css! { .card { color: red; } };
                view! { <view /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn css_inside_a_nested_item_is_left_to_the_css_macro() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                fn helper() {
                    css! { .card { color: red; } }
                }
                view! { <view /> }
            }
        },
    )
    .expect("a nested item is not rewritten");
    let tokens = expanded.to_string();
    assert!(tokens.contains("css !"), "嵌套 item 自带作用域：{tokens}");
    assert!(!tokens.contains("__ZENUI_SCOPE"), "{tokens}");
}

#[test]
fn an_attributed_css_statement_is_rejected() {
    for block in [
        quote! { .ghost { color: red; } },
        quote! { .ghost { color: red; &:hover { color: blue; } } },
    ] {
        let error = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    #[cfg(any())]
                    css! { #block }
                    view! { <view /> }
                }
            },
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("`css!` does not accept attributes"),
            "{message}"
        );
        assert!(
            !message.contains("invalid `css!` block"),
            "属性先于块结构被拒绝：{message}"
        );
    }
}

#[test]
fn a_view_inside_a_nested_item_gets_no_scope() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                fn helper() -> MountResult<MountPlan> {
                    view! { <view class="card" /> }
                }
                view! { <view>{helper}</view> }
            }
        },
    )
    .expect("a nested item is not rewritten");
    let tokens = expanded.to_string();
    assert_eq!(tokens.matches("view !").count(), 2, "{tokens}");
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        1,
        "只有函数体里的 `view!` 拿到作用域表，嵌套 `fn` 里的拿不到：{tokens}"
    );
}

#[test]
fn a_view_with_its_own_scope_prefix_is_rejected_inside_a_scoped_component() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                view! { scope = OTHER; <view /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("remove the `scope = …` prefix"),
        "{error}"
    );
}

#[test]
fn invalid_css_blocks_are_rejected_with_the_scanner_diagnostic() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; &:hover { color: blue; } } }
                view! { <view /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("invalid `css!` block:") && error.to_string().contains("nested"),
        "{error}"
    );
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { @layer components { .card { color: red; } } }
                view! { <view /> }
            }
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("@layer"), "{error}");
}

#[test]
fn the_css_macro_outside_a_component_expands_to_a_compile_error() {
    let expanded = css_outside_component(quote! { .card { color: red; } });
    let tokens = expanded.to_string();
    assert!(tokens.contains("compile_error"), "{tokens}");
    assert!(
        tokens.contains("only allowed as a statement inside a `#[component]` function"),
        "{tokens}"
    );
}

#[test]
fn hooks_get_const_assertions_and_markers_stay_out_of_them() {
    let expanded = expand(quote! {
        scope = SHEET;
        <view class="card group peer/sidebar flex" />
    })
    .expect("a scoped view with a hook and markers expands");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("& SHEET"),
        "作用域表直接引用组件级 static：{tokens}"
    );
    assert!(
        !tokens.contains("__ZENUI_SCOPE_SHEET"),
        "节点块里不再声明 static：{tokens}"
    );
    assert!(
        tokens.contains(
            "const _ : () = assert ! (SHEET . declares_hook (\"card\") , \
             \"class hook `card` is not declared"
        ),
        "{tokens}"
    );
    assert!(
        !tokens.contains("declares_hook (\"group\")")
            && !tokens.contains("declares_hook (\"peer/sidebar\")"),
        "标记不是 hook：{tokens}"
    );
    assert!(
        tokens.contains(
            "Sheet :: interned_static_sheet (& [\"card\" , \"group\" , \"peer/sidebar\" , \"flex\"]"
        ),
        "{tokens}"
    );
    assert!(
        tokens.contains(
            ":: zenui :: view :: PlanNode :: in_scope (:: zenui :: view :: PlanNode :: \
             with_caller_sheet ("
        ),
        "{tokens}"
    );
}

#[test]
fn an_unscoped_view_keeps_the_vocabulary_diagnostic_and_accepts_markers() {
    let error = expand(quote! { <view class="group flex not-a-utility" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("`not-a-utility` at 0-based character offset 11"),
        "{message}"
    );
    let expanded = expand(quote! { <view class="group peer/named flex" /> })
        .expect("markers are built in, not vocabulary tokens");
    let tokens = expanded.to_string();
    assert!(
        tokens
            .contains("Sheet :: interned_static_sheet (& [\"group\" , \"peer/named\" , \"flex\"]"),
        "{tokens}"
    );
    assert!(
        !tokens.contains("StyleDeclaration :: new (Property ::"),
        "标记走新级联表，不产生旧声明：{tokens}"
    );
}

#[test]
fn roots_of_one_template_reference_the_same_scope_and_interned_token_sheets() {
    let expanded = expand(quote! {
        scope = SHEET;
        <view class="card" />
        <view class="card" />
    })
    .expect("two roots expand");
    let tokens = expanded.to_string();
    assert!(
        tokens.matches("static __ZENUI_CLASS_SHEET").count() == 2
            && tokens.matches("OnceLock :: new").count() == 2,
        "静态 class 应在调用点以 OnceLock 缓存 &'static Sheet：{tokens}"
    );
    assert_eq!(tokens.matches("& SHEET").count(), 2, "{tokens}");
    assert_eq!(
        tokens
            .matches("Sheet :: interned_static_sheet (& [\"card\"]")
            .count(),
        2,
        "{tokens}"
    );
}

#[test]
fn nested_views_inherit_the_scope_of_the_enclosing_template() {
    let expanded = expand(quote! {
        scope = SHEET;
        <view>
            <Probe content={|| view! { <text /> }} />
            <For each={rows} key={|row| row.id}>{ |row| view! { <text /> } }</For>
            <Show when={open} fallback={|| view! { <text /> }} />
        </view>
    })
    .expect("nested views expand");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("scope = SHEET ;").count(),
        3,
        "外层前缀之外，三个嵌套 `view!` 各自拿到同一个作用域：{tokens}"
    );
}

#[test]
fn a_nested_view_with_its_own_scope_is_rejected() {
    let error = expand(quote! {
        scope = SHEET;
        <view>{|| view! { scope = OTHER; <text /> }}</view>
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("remove the `scope = …` prefix"),
        "{error}"
    );
}

#[test]
fn a_view_hidden_in_another_macro_receives_the_enclosing_scope() {
    let expanded = expand(quote! {
        scope = SHEET;
        <view>{|| plan! { view! { <text /> } }}</view>
    })
    .expect("a nested view hidden in another macro expands");
    assert_eq!(
        expanded.to_string().matches("scope = SHEET ;").count(),
        1,
        "{expanded}"
    );
}

#[test]
fn a_css_block_hidden_in_a_template_is_rejected() {
    let error = expand(quote! {
        scope = SHEET;
        <view>{|| plan! { css! { .card { color: red; } } }}</view>
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn a_view_hidden_in_another_macro_receives_the_component_scope() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                plan! { view! { <view class="card" /> } }
            }
        },
    )
    .expect("a view hidden in another macro expands");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        1,
        "{tokens}"
    );
}

#[test]
fn a_css_block_hidden_in_another_macro_is_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                discard! { css! { .hidden { color: red; } } }
                view! { <view class="card" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn a_css_block_hidden_in_another_macro_is_rejected_without_a_direct_block() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                discard! { css! { .hidden { color: red; } } }
                view! { <view class="flex" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn a_css_block_hidden_in_an_unscoped_template_is_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                view! { <view on:click={|| discard_expr! { css! { .hidden { color: red; } } }} /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn a_css_block_hidden_in_a_discarded_scoped_view_is_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                discard! {
                    view! { <view class="card" on:click={|| discard_expr! { css! { .hidden { color: red; } } }} /> }
                }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn a_css_block_hidden_in_an_item_in_tokens_is_rejected() {
    for hidden in [
        quote! { fn helper() { css! { .hidden { color: red; } } } },
        quote! { macro_rules! m { () => { css! { .hidden { color: red; } } }; } },
    ] {
        let error = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    discard! { #hidden }
                    view! { <view class="flex" /> }
                }
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("`css!` must be a statement in a `#[component]` function"),
            "{error}"
        );
    }
}

#[test]
fn a_css_block_hidden_in_an_attributed_macro_is_rejected_with_the_attribute_diagnostic() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                #[cfg(any())]
                discard! { css! { .ghost { color: red; } } }
                view! { <view class="flex" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` does not accept attributes"),
        "{error}"
    );
}

#[test]
fn a_view_in_an_item_macro_wrapper_receives_the_component_scope() {
    // 注入是文本级的：`item!` 在 token 层看不出它展开成嵌套 `fn`，它捕获的
    // token 里的 `view!` 照样拿到组件的作用域表。
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                identity! { item! { view! { <view class="card" /> } } }
            }
        },
    )
    .expect("a view inside an item-position macro invocation expands");
    assert_eq!(
        expanded
            .to_string()
            .matches("scope = __ZENUI_SCOPE ;")
            .count(),
        1,
        "{expanded}"
    );
}

#[test]
fn a_raw_css_block_hidden_in_another_macro_is_rejected() {
    // `r#css!` 与 `css!` 是同一个宏。
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                discard! { r#css! { .hidden { color: red; } } }
                view! { <view class="flex" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn an_attributed_raw_css_statement_is_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                #[cfg(any())]
                r#css! { .ghost { color: red; } }
                view! { <view class="flex" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` does not accept attributes"),
        "{error}"
    );
}

#[test]
fn a_raw_css_statement_is_collected_and_a_raw_view_gets_the_scope() {
    // 语句位置与 token 层（嵌在其它宏的 token 树里）都认 `r#view!`。
    for template in [
        quote! { r#view! { <view class="card" /> } },
        quote! { plan! { r#view! { <view class="card" /> } } },
    ] {
        let expanded = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    r#css! { .card { color: red; } }
                    #template
                }
            },
        )
        .expect("a raw-spelled component expands");
        let tokens = expanded.to_string();
        assert_eq!(
            tokens.matches("scope = __ZENUI_SCOPE ;").count(),
            1,
            "{tokens}"
        );
        assert!(tokens.contains("\"card\""), "{tokens}");
    }
}

#[test]
fn a_css_block_under_an_attribute_in_tokens_gets_the_attribute_diagnostic() {
    for hidden in [
        quote! { discard_expr! { css! { .ghost { color: red; } } } },
        quote! { discard_expr! { r#css! { .ghost { color: red; } } } },
        quote! { { css! { .ghost { color: red; } } } },
        quote! { let _ = discard_expr! { css! { .ghost { color: red; } } }; },
    ] {
        let error = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    view! { <view>{|| { #[cfg(any())] #hidden }}</view> }
                }
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("`css!` does not accept attributes"),
            "{error}"
        );
    }
}

#[test]
fn a_css_block_after_an_attributed_statement_in_tokens_gets_the_placement_diagnostic() {
    // 属性只到 `;` 为止：后面那条语句里的 `css!` 不带属性。
    for attributed in [quote! { other!(); }, quote! { let _flag = true; }] {
        let error = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    discard! {
                        #[cfg(any())]
                        #attributed
                        discard! { css! { .hidden { color: red; } } }
                    }
                    view! { <view class="flex" /> }
                }
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("`css!` must be a statement in a `#[component]` function"),
            "{error}"
        );
    }
}

#[test]
fn a_css_block_hidden_in_an_attribute_is_rejected() {
    // 属性自己的 token 树里藏着的 `css!` 不是语句。
    for hidden in [
        quote! { discard_expr! { css! { .ghost { color: red; } } } },
        quote! { discard_expr! { r#css! { .ghost { color: red; } } } },
    ] {
        for wrapper in [
            quote! { #[cfg_attr(any(), #hidden)] let _flag = true; },
            quote! { #[cfg_attr(any(), #hidden)] other!(); },
            quote! { let _ = #[cfg_attr(any(), #hidden)] 1; },
            quote! { match ready { #[cfg_attr(any(), #hidden)] _ => 1 } },
        ] {
            let error = expand_component(
                quote! {},
                quote! {
                    fn Probe() -> MountResult<MountPlan> {
                        #wrapper
                        view! { <view class="flex" /> }
                    }
                },
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("`css!` must be a statement in a `#[component]` function"),
                "{error}"
            );
        }
    }
}

#[test]
fn a_css_block_hidden_in_an_attribute_in_tokens_is_rejected() {
    for hidden in [
        quote! { css! { .ghost { color: red; } } },
        quote! { r#css! { .ghost { color: red; } } },
    ] {
        for holder in [
            quote! { discard! { #[cfg_attr(any(), discard_expr! { #hidden })] () } },
            quote! { view! { <view>{|| { #[cfg_attr(any(), discard_expr! { #hidden })] () }}</view> } },
        ] {
            let error = expand_component(
                quote! {},
                quote! {
                    fn Probe() -> MountResult<MountPlan> {
                        #holder
                    }
                },
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("`css!` must be a statement in a `#[component]` function"),
                "{error}"
            );
        }
    }
}

#[test]
fn an_attribute_still_governs_the_next_group_after_its_own_tokens_are_scanned() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                view! { <view>{|| {
                    #[cfg_attr(any(), discard_expr! { css! { .ghost { color: red; } } })]
                    discard_expr! { css! { .hidden { color: red; } } }
                }}</view> }
            }
        },
    )
    .unwrap_err();
    // 合并后的 `syn::Error` 逐条取出：属性自己的 token 树里那条是位置诊断，后面
    // 那个括号组里那条是属性诊断。
    let messages: Vec<String> = error.into_iter().map(|error| error.to_string()).collect();
    assert!(
        messages
            .iter()
            .any(|message| message
                .contains("`css!` must be a statement in a `#[component]` function")),
        "属性自己的 token 树里的 `css!`：{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("`css!` does not accept attributes")),
        "属性后面那个括号组里的 `css!`：{messages:?}"
    );
}

#[test]
fn a_view_in_an_attribute_receives_the_component_scope() {
    for attribute in [
        quote! { #[trace(view! { <view class="card" /> })] let _flag = true; },
        quote! { #[cfg_attr(any(), trace(view! { <view class="card" /> }))] let _flag = true; },
        quote! { #[trace = view! { <view class="card" /> }] let _flag = true; },
    ] {
        let expanded = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    css! { .card { color: red; } }
                    #attribute
                    view! { <view class="card" /> }
                }
            },
        )
        .expect("a view inside an attribute's tokens expands");
        assert_eq!(
            expanded
                .to_string()
                .matches("scope = __ZENUI_SCOPE ;")
                .count(),
            2,
            "{expanded}"
        );
    }
}

#[test]
fn a_raw_scope_prefix_is_rejected_inside_a_scoped_component() {
    // `r#scope` 与 `scope` 是同一个名字：手写的前缀照样和外层作用域冲突。
    for template in [
        quote! { r#view! { r#scope = OTHER; <view /> } },
        quote! { plan! { r#view! { r#scope = OTHER; <view /> } } },
    ] {
        let error = expand_component(
            quote! {},
            quote! {
                fn Probe() -> MountResult<MountPlan> {
                    css! { .card { color: red; } }
                    #template
                }
            },
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("remove the `scope = …` prefix"),
            "{error}"
        );
    }
}

#[test]
fn a_nested_component_keeps_its_own_css_but_a_macro_built_one_is_rejected() {
    // 语法树上的嵌套 item 自带作用域：嵌套的 `#[component]` 各自收集自己的 `css!`，
    // 由 `macro_rules!` 在函数体里拼出来的也一样。
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Outer() -> MountResult<MountPlan> {
                css! { .outer { color: blue; } }
                #[component]
                fn Inner() -> MountResult<MountPlan> {
                    css! { .inner { color: red; } }
                    view! { <view class="inner" /> }
                }
                macro_rules! made {
                    ($name:ident) => {
                        #[component]
                        fn $name() -> MountResult<MountPlan> {
                            css! { .made { color: red; } }
                            view! { <view class="made" /> }
                        }
                    };
                }
                made!(Made);
                view! { <view class="outer" /> }
            }
        },
    )
    .expect("nested items keep their own scope");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("css !"),
        "嵌套 item 里的 `css!` 不被外层收集：{tokens}"
    );
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        1,
        "只有外层的 `view!` 拿到外层的作用域表：{tokens}"
    );

    // token 树里的 item 不跳过：token 层看不出它展开成函数体的语句还是自带作用域的
    // item，所以由宏拼出来的嵌套 `#[component]` 里的 `css!` 同样被拒绝。
    let error = expand_component(
        quote! {},
        quote! {
            fn Outer() -> MountResult<MountPlan> {
                define! {
                    #[component]
                    fn Inner() -> MountResult<MountPlan> {
                        css! { .inner { color: red; } }
                        view! { <view class="inner" /> }
                    }
                }
                view! { <view /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`css!` must be a statement in a `#[component]` function"),
        "{error}"
    );
}

#[test]
fn items_in_another_macros_tokens_do_not_receive_the_scope() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                plan! {
                    fn helper() -> MountResult<MountPlan> {
                        view! { <view class="card" /> }
                    }
                    impl Probe {
                        fn method(&self) -> MountResult<MountPlan> {
                            view! { <view class="card" /> }
                        }
                    }
                    const PLAN: MountPlan = view! { <view class="card" /> };
                    static SHEET: u8 = { view! { <view class="card" /> }; 1 };
                    mod inner {
                        pub fn f() -> MountResult<MountPlan> {
                            view! { <view class="card" /> }
                        }
                    }
                    macro_rules! nested {
                        () => { view! { <view class="card" /> } };
                    }
                    async fn raw() -> MountResult<MountPlan> {
                        view! { <view class="card" /> }
                    }
                }
                nested!();
                view! { <view class="card" /> }
            }
        },
    )
    .expect("items hidden in another macro's tokens are not rewritten");
    let tokens = expanded.to_string();
    assert_eq!(tokens.matches("view !").count(), 8, "{tokens}");
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        1,
        "只有函数体里的 `view!` 拿到作用域表：{tokens}"
    );
}

#[test]
fn block_expressions_and_type_positions_in_tokens_are_not_items() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                plan! {
                    const { view! { <view class="card" /> } };
                    async { view! { <view class="card" /> } };
                    let _f: fn() -> MountResult<MountPlan> = helper;
                    let _g: Box<dyn Fn() -> MountResult<MountPlan>> = boxed;
                    let _h: Box<impl Fn() -> MountResult<MountPlan>> = boxed;
                }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("block expressions hidden in another macro's tokens expand");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("scope = __ZENUI_SCOPE ;").count(),
        3,
        "块表达式里的 `view!` 属于函数体的表达式：{tokens}"
    );
}

#[test]
fn a_view_hidden_in_a_nested_item_of_a_template_gets_no_scope() {
    let expanded = expand(quote! {
        scope = SHEET;
        <view>{|| {
            fn helper() -> MountResult<MountPlan> {
                view! { <view class="card" /> }
            }
            view! { <view class="card" /> }
        }}</view>
    })
    .expect("a nested item inside a template is not rewritten");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("scope = SHEET ;").count(),
        1,
        "闭包体里的 `view!` 拿到作用域，嵌套 `fn` 里的没有：{tokens}"
    );
}

#[test]
fn a_css_below_an_attributed_statement_or_expression_is_rejected() {
    for block in [
        quote! { .ghost { color: red; } },
        quote! { .ghost { color: red; &:hover { color: blue; } } },
    ] {
        for wrapper in [
            quote! { #[cfg(any())] { css! { #block } } },
            quote! { #[cfg(any())] let _ = css! { #block }; },
            quote! { #[cfg(any())] (css! { #block }); },
            quote! { if ready { #[cfg(any())] { css! { #block } } } else { view! { <view /> } } },
            quote! { let _ = #[cfg(any())] css! { #block }; },
            quote! { match ready { #[cfg(any())] _ => { css! { #block } } } },
        ] {
            let error = expand_component(
                quote! {},
                quote! {
                    fn Probe() -> MountResult<MountPlan> {
                        #wrapper
                        view! { <view class="flex" /> }
                    }
                },
            )
            .unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains("`css!` does not accept attributes"),
                "{message}"
            );
            assert!(
                !message.contains("invalid `css!` block"),
                "属性先于块结构被拒绝：{message}"
            );
        }
    }
}

#[test]
fn a_view_below_an_attributed_block_still_receives_the_scope() {
    let expanded = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { color: red; } }
                #[cfg(any())]
                {
                    view! { <view class="card" /> }
                }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("attributes around a `view!` do not change its scope");
    assert_eq!(
        expanded
            .to_string()
            .matches("scope = __ZENUI_SCOPE ;")
            .count(),
        2
    );
}

#[test]
fn an_unscoped_template_leaves_nested_views_untouched() {
    let expanded = expand(quote! { <view>{|| view! { <text /> }}</view> })
        .expect("an unscoped template expands");
    assert!(!expanded.to_string().contains("scope ="), "{expanded}");
}

#[test]
fn a_scoped_component_node_carries_the_caller_sheet_to_its_root() {
    let expanded = expand(quote! {
        scope = SHEET;
        <Probe class="card group" />
    })
    .expect("a scoped component node expands");
    let tokens = expanded.to_string();
    assert!(
        tokens
            .contains(":: zenui :: view :: PlanNode :: in_scope (:: zenui :: view :: component ("),
        "{tokens}"
    );
    assert!(
        !tokens.contains("with_caller_sheet"),
        "component caller class must flow through .class(...) without root duplication: {tokens}"
    );
    assert!(tokens.contains(". class ("), "{tokens}");
}

#[test]
fn raw_style_attribute_lowers_and_rejects_mixed_typed_style_or_deferred_features() {
    let expanded = expand(quote! {
        <view style="padding: 8px; color: red !important" />
    })
    .expect("valid raw style lowers");
    let tokens = expanded.to_string();
    assert!(tokens.contains("with_inline_decls_result"), "{tokens}");
    assert!(
        tokens.contains("InlineDecl :: from_static_decls_cached"),
        "{tokens}"
    );
    let inline_decls = decode_first_inline_blob(&expanded);
    assert_eq!(inline_decls.len(), 2);
    assert!(inline_decls[1].important());
    assert!(tokens.contains("OnceLock"), "{tokens}");
    assert!(
        !tokens.contains(". expect ("),
        "raw style expansion must not emit runtime .expect() panics: {tokens}"
    );

    let combined = expand(quote! {
        <view style="width: 100px" style:height={once(px(20.0))} />
    })
    .expect("raw `style` and dynamic `style:*` coexist cleanly in unified cascade");
    let combined_tokens = combined.to_string();
    assert!(
        combined_tokens.contains("with_inline_decls_result")
            && combined_tokens.contains("with_css_style"),
        "{combined_tokens}"
    );

    let non_literal = expand(quote! { <view style={dynamic_css} /> }).unwrap_err();
    assert!(
        non_literal
            .to_string()
            .contains("`style` expects a CSS string literal"),
        "{non_literal}"
    );

    let s09_ok = expand(quote! { <view style="backdrop-filter: blur(4px)" /> })
        .expect("S09 backdrop-filter inline style must lower");
    assert_eq!(decode_first_inline_blob(&s09_ok).len(), 1);

    let contain_ok = expand(
        quote! { <view style="will-change: transform; contain: layout paint; all: unset; display: block; cursor: default" /> },
    )
    .expect("will-change, contain, and all inline style must lower");
    assert_eq!(decode_first_inline_blob(&contain_ok).len(), 5);

    let unsupported = expand(quote! { <view style="perspective: 400px" /> }).unwrap_err();
    assert!(
        unsupported.to_string().contains("invalid inline `style`")
            && unsupported.to_string().contains("3D transforms"),
        "{unsupported}"
    );
}

#[test]
fn component_empty_class_literal_still_emits_empty_class_setter() {
    for raw in ["", "   "] {
        let expanded = expand(quote! {
            <Card class=#raw />
        })
        .expect("empty class literal on component lowers");
        let tokens = expanded.to_string();
        assert!(
            tokens.contains(". class (:: zenui :: view :: ClassInput :: Empty)"),
            "empty literal `{raw}` must emit `.class(ClassInput::Empty)`: {tokens}"
        );
    }
}

#[test]
fn open_data_attributes_and_dynamic_class_expressions_lower() {
    let expanded = expand(quote! {
        <view data:state="open" data:row-id={row_sig} data:active={true} class={|| "p-4".to_owned()} />
    })
    .expect("open data:* and closure class lower");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("view :: attr (\"data-state\" , \"open\")"),
        "{tokens}"
    );
    assert!(
        tokens.contains("view :: attr (\"data-row-id\" , { row_sig })"),
        "{tokens}"
    );
    assert!(tokens.contains("view :: attr (\"data-active\""), "{tokens}");
    assert!(tokens.contains("with_class_input"), "{tokens}");
    assert!(tokens.contains("memo (move | |"), "{tokens}");

    let bad = expand(quote! { <view data:Upper="x" /> }).unwrap_err();
    assert!(
        bad.to_string()
            .contains("invalid data attribute `data:Upper`"),
        "{bad}"
    );
}

#[test]
fn tailwind_arbitrary_values_lower_and_s03_utilities_reject_honestly() {
    let expanded = expand(quote! { <view class="bg-[#ff0000] p-[7px]" /> })
        .expect("Tailwind 4.3.5 arbitrary values lower");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let arb_sheet = decode_first_sheet_blob(&expanded);
    assert_eq!(arb_sheet.rule_count(), 2);

    let s09_class = expand(quote! { <view class="backdrop-blur-md mask-t-from-50%" /> })
        .expect("S09 backdrop/mask Tailwind classes must lower");
    assert!(
        s09_class
            .to_string()
            .contains("Sheet :: interned_static_sheet"),
        "{s09_class}"
    );

    let contain_class =
        expand(quote! { <view class="will-change-transform contain-layout contain-paint" /> })
            .expect("will-change and contain Tailwind classes must lower");
    assert!(
        contain_class
            .to_string()
            .contains("Sheet :: interned_static_sheet"),
        "{contain_class}"
    );

    let unsupported = expand(quote! { <view class="border-spacing-2" /> }).unwrap_err();
    assert!(
        unsupported.to_string().contains("not supported in S01"),
        "{unsupported}"
    );

    // S03 起 `::after` 伪元素在 `css!` 中合法通过；S05 起 `filter`/`mix-blend-mode` 通过；S09 起 `backdrop-filter`/`mask` 通过，未解锁项仍诚实拒绝。
    let pseudo_ok = expand_component(
        quote! {},
        quote! {
            fn ProbeOk() -> MountResult<MountPlan> {
                css! { .card::after { content: ""; color: red; } }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("::after should pass css! in S03");
    let pseudo_sheet = decode_first_sheet_blob(&pseudo_ok);
    assert!(
        pseudo_sheet
            .pseudo_element_mask()
            .contains(zenui_style::cascade::PseudoElementMask::AFTER),
        "{pseudo_ok}"
    );

    // S05/S09 起 `filter`、`mix-blend-mode`、`backdrop-filter` 与 `mask-image` 在 `css!` 中合法通过，不支持的 `perspective` 仍诚实拒绝。
    let s05_ok = expand_component(
        quote! {},
        quote! {
            fn ProbeS05Ok() -> MountResult<MountPlan> {
                css! { .card { filter: blur(4px) brightness(110%); mix-blend-mode: multiply; backdrop-filter: blur(4px); mask-image: linear-gradient(black, transparent); } }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("filter, mix-blend-mode, backdrop-filter, and mask-image should pass css!");
    assert!(s05_ok.to_string().contains("card"), "{s05_ok}");

    let contain_css_ok = expand_component(
        quote! {},
        quote! {
            fn ProbeContainOk() -> MountResult<MountPlan> {
                css! { .card { will-change: transform, opacity; contain: strict; } }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("will-change and contain should pass css!");
    assert!(
        contain_css_ok.to_string().contains("card"),
        "{contain_css_ok}"
    );

    let unsupported_css = expand_component(
        quote! {},
        quote! {
            fn Probe() -> MountResult<MountPlan> {
                css! { .card { perspective: 400px; } }
                view! { <view class="card" /> }
            }
        },
    )
    .unwrap_err();
    assert!(
        unsupported_css.to_string().contains("invalid `css!` block")
            && unsupported_css.to_string().contains("3D transforms"),
        "{unsupported_css}"
    );
}

#[test]
fn component_forwards_element_attrs_and_rejects_invalid_identifiers_without_panicking() {
    let expanded = expand(quote! {
        <Child
            aria:label="Save"
            aria:invalid={has_err}
            data:slot="card"
            style="padding: 8px"
            style:color={color}
            tab-index={0}
            access-key="s"
            ref={handle}
            on:click={move || {}}
            part={outer}
            class="w-full"
        />
    })
    .expect("component element-level attributes forward via PartContext::apply_overrides_to");
    let tokens = expanded.to_string();
    assert!(tokens.contains("apply_to (outer"), "{tokens}");
    assert!(tokens.contains("apply_overrides_to"), "{tokens}");
    assert!(tokens.contains("semantic_label"), "{tokens}");
    assert!(tokens.contains("data-slot"), "{tokens}");
    assert!(tokens.contains("inline_decls_result"), "{tokens}");
    assert!(tokens.contains("css_style (\"color\""), "{tokens}");
    assert!(tokens.contains(". bind (handle)"), "{tokens}");
    assert!(tokens.contains("on_click0"), "{tokens}");

    let err_unknown_ns = expand(quote! { <Child foo:bar="x" /> }).unwrap_err();
    assert!(
        err_unknown_ns
            .to_string()
            .contains("not a valid Rust prop identifier"),
        "{err_unknown_ns}"
    );

    let err_bad_aria = expand(quote! { <Child aria:bogus="x" /> }).unwrap_err();
    assert!(
        err_bad_aria.to_string().contains("unknown aria attribute"),
        "{err_bad_aria}"
    );

    let err_tag = expand(quote! { <My-Card /> }).unwrap_err();
    assert!(
        err_tag
            .to_string()
            .contains("not a valid Rust component path"),
        "{err_tag}"
    );
}

#[test]
fn new_foundation_macro_features_lower_cleanly() {
    // 1. recipe! with Tailwind + tw-animate-css classes (honoring ADR-0075: `flex w-fit`, not `inline-flex`)
    let r = expand_recipe(quote! { "flex w-fit items-center animate-in fade-in-0" })
        .expect("recipe! lowers");
    assert!(
        r.to_string().contains("Sheet :: interned_static_sheet"),
        "{r}"
    );
    let r_empty = expand_recipe(quote! { "" }).expect("empty recipe! lowers");
    assert!(r_empty.to_string().contains("Sheet :: EMPTY"), "{r_empty}");
    let r_root = expand_recipe(quote! { root = ::zenui_runtime; "bg-border shrink-0" })
        .expect("recipe! with custom root lowers");
    assert!(
        r_root
            .to_string()
            .contains(":: zenui_runtime :: style :: cascade :: Sheet"),
        "{r_root}"
    );

    // 2. part={ctx}, style:--*, style:<css-prop>, bare bool, on:enterfinished/on:exitfinished
    let expanded = expand(quote! {
        <button
            part={part}
            disabled
            style:--progress={|| "50%".to_owned()}
            style:transform="translateX(8px)"
            on:enterfinished={|_| {}}
            on:exitfinished={|_| {}}
        >"Go"</button>
    })
    .expect("part, style:--*, bare bool, enterfinished/exitfinished lower");
    let tokens = expanded.to_string();
    assert!(tokens.contains("PartContext :: apply_to"), "{tokens}");
    assert!(tokens.contains("with_css_style"), "{tokens}");
    assert!(tokens.contains("--progress"), "{tokens}");
    assert!(tokens.contains("translateX(8px)"), "{tokens}");
    assert!(tokens.contains("on_enter_finished"), "{tokens}");
    assert!(tokens.contains("on_exit_finished"), "{tokens}");
    assert!(
        tokens.contains("AttrKey :: Disabled , :: zenui :: once (true)"),
        "{tokens}"
    );

    // 3. Module-qualified component path + bare bool prop + part={ctx}
    let comp = expand(quote! {
        <shadcn::Button disabled part={part} class="px-4" />
    })
    .expect("module-qualified component with bare bool and part lowers");
    let comp_tokens = comp.to_string();
    assert!(
        comp_tokens.contains("shadcn :: Button :: builder ()"),
        "{comp_tokens}"
    );
    assert!(comp_tokens.contains(". disabled (true)"), "{comp_tokens}");
    assert!(
        comp_tokens.contains("PartContext :: apply_to"),
        "{comp_tokens}"
    );

    // 4. #[component] with generics, where clause, #[optional(default)], Option<T>, root propagation
    let comp_def = expand_component(
        quote! { root = ::zenui_runtime },
        quote! {
            /// Generic box component.
            #[allow(dead_code)]
            pub fn GenericBox<T>(
                #[optional(42usize)] limit: usize,
                #[optional] title: Option<String>,
                #[optional] children: Option<Children>,
                item: T,
            ) -> MountResult<MountPlan>
            where
                T: Clone + 'static,
            {
                let _ = (limit, title, children, item);
                let _sheet = recipe! { "flex gap-2" };
                view! { <view /> }
            }
        },
    )
    .expect("generic #[component] expands");
    let def_tokens = comp_def.to_string();
    assert!(
        def_tokens.contains("pub struct GenericBox < T > (:: core :: marker :: PhantomData"),
        "{def_tokens}"
    );
    assert!(
        def_tokens.contains("pub struct GenericBoxBuilder < T >"),
        "{def_tokens}"
    );
    assert!(def_tokens.contains("IntoOptionProp"), "{def_tokens}");
    assert!(
        def_tokens.contains("unwrap_or_else (|| 42usize)"),
        "{def_tokens}"
    );
    assert!(
        def_tokens.contains("recipe ! { root = :: zenui_runtime ; \"flex gap-2\" }"),
        "{def_tokens}"
    );
    assert!(
        def_tokens.contains("view ! { root = :: zenui_runtime ;"),
        "{def_tokens}"
    );
    assert!(
        def_tokens.contains("Generic box component."),
        "{def_tokens}"
    );
}

#[test]
fn macro_class_splitter_matches_runtime_unicode_whitespace() {
    // Macro, legacy `parse_class_literal`, and runtime dynamic `class` all split on `char::is_whitespace()`.
    let expanded = expand(quote! { <view class="p-4\u{3000}flex" /> })
        .expect("ideographic space U+3000 must split class tokens consistently");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("\"p-4\"") && tokens.contains("\"flex\""),
        "expected split tokens in output: {tokens}"
    );
}
