use super::*;
use quote::quote;

#[test]
fn unsupported_events_are_rejected() {
    let error = expand(quote! { <button on:paste={move || {}} /> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown event `paste`");
}

#[test]
fn unknown_intrinsic_tags_name_the_bad_token() {
    let error = expand(quote! { <widget>"Add"</widget> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown intrinsic `widget`");
}

#[test]
fn unknown_attributes_name_the_bad_token() {
    let error = expand(quote! { <button bogus="Add">"Add"</button> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown attribute `bogus`");
}

#[test]
fn unknown_literal_roles_name_the_bad_token() {
    let error = expand(quote! { <view role="marquee" /> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown role `marquee`");
    let error = expand(quote! { <view role={"marquee"} /> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown role `marquee`");
}

#[test]
fn registered_roles_and_aliases_lower_to_typed_semantics() {
    let expanded = expand(quote! {
        <view role="treeitem" aria:label="row" aria:pressed={true} selected={true} />
    })
    .expect("registered roles and aliases lower");
    let tokens = expanded.to_string();
    assert!(tokens.contains("semantic_role"), "{tokens}");
    assert!(tokens.contains("Role :: TreeItem"), "{tokens}");
    assert!(tokens.contains("semantic_label"), "{tokens}");
    assert!(tokens.contains("semantic_state"), "{tokens}");
    assert!(tokens.contains("AttrKey :: Pressed"), "{tokens}");
    assert!(tokens.contains("AttrKey :: Selected"), "{tokens}");
    assert!(!tokens.contains("keyed_attr"), "no attribute data path");
    assert!(
        tokens.contains("intrinsic_element") || tokens.contains("intrinsic_styled_element"),
        "{tokens}"
    );
    assert!(tokens.contains("Intrinsic :: View"), "{tokens}");
}

#[test]
fn dynamic_role_keeps_the_expression_path() {
    let expanded =
        expand(quote! { <view role={role} /> }).expect("a dynamic role keeps the non-closure path");
    let tokens = expanded.to_string();
    assert!(tokens.contains("semantic_role"), "{tokens}");
    assert!(tokens.contains("role"), "{tokens}");
    assert!(!tokens.contains("memo"), "{tokens}");
}

#[test]
fn unknown_aria_attributes_name_the_bad_token_and_the_migration() {
    let error = expand(quote! { <view aria:modal="true" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("unknown aria attribute `aria:modal`"),
        "{message}"
    );
    assert!(message.contains("aria:label"), "{message}");
    assert!(message.contains("selected"), "{message}");
}

#[test]
fn state_and_text_semantics_reject_wrong_literal_shapes() {
    let error = expand(quote! { <view selected="yes" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("selected expects a bool, not a string literal"),
        "{message}"
    );
    assert!(message.contains("Signal<bool>"), "{message}");

    let error = expand(quote! { <view level={2} /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("level expects text, not an integer literal"),
        "{message}"
    );
    assert!(message.contains("Read<String>"), "{message}");

    let error = expand(quote! { <view role={42} /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("role expects a registered role name"),
        "{message}"
    );
    assert!(message.contains("Role::Dialog"), "{message}");
}

#[test]
fn focus_and_blur_events_are_supported() {
    expand(quote! {
        <button
            on:focus={move |_event: FocusEvent| {}}
            on:blur={move |_event: BlurEvent| {}}
        />
    })
    .expect("focus and blur lower to typed handlers");
}

#[test]
fn composition_events_are_supported() {
    expand(quote! {
        <text-input
            on:compositionstart={move |_event: CompositionEvent| {}}
            on:compositionupdate={move |_event: CompositionEvent| {}}
            on:compositionend={move |_event: CompositionEvent| {}}
            on:compositioncancel={move |_event: CompositionEvent| {}}
        />
    })
    .expect("composition events lower to typed handlers");
}

#[test]
fn context_menu_events_are_supported() {
    expand(quote! {
        <view
            on:contextmenu={move |_event: &mut ContextMenuEvent| {}}
            on:contextmenu_capture={move |_event: &mut ContextMenuEvent| {}}
            on:contextmenu_bubble={move || {}}
        />
    })
    .expect("context menu events lower to typed handlers");
}

#[test]
fn ref_binds_intrinsic_elements_through_the_typed_constructor() {
    let expanded = expand(quote! {
        <button ref={handle} aria:label="action">"Run"</button>
    })
    .expect("a ref lowers to the typed constructor");
    let tokens = expanded.to_string();
    assert!(tokens.contains("intrinsic_element_with_ref"), "{tokens}");
    assert!(tokens.contains("handle"), "{tokens}");
    assert!(!tokens.contains("keyed_attr"), "ref is not an attribute");
    assert!(
        !tokens.contains("\"ref\""),
        "ref never reaches the snapshot"
    );

    let expanded = expand(quote! {
        <view ref={handle} class="p-2" />
    })
    .expect("a styled ref keeps the styled constructor");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("intrinsic_styled_element_with_ref"),
        "{tokens}"
    );
}

#[test]
fn duplicate_refs_and_component_refs_are_rejected() {
    let error = expand(quote! {
        <view ref={first} ref={second} />
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "duplicate ref attribute");

    let error = expand(quote! {
        <Widget ref={handle} />
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("`ref` binds intrinsic elements"),
        "{error}"
    );

    let error = expand(quote! {
        <view ref="node-id" />
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ref expects an ElementRef created in component setup"),
        "{error}"
    );
}

#[test]
fn relation_attributes_accept_only_element_refs() {
    let expanded = expand(quote! {
        <view labelled-by={title} described-by={caption} controls={toggle} />
    })
    .expect("relations lower through the unified constructor");
    let tokens = expanded.to_string();
    assert_eq!(tokens.matches("semantic_relation").count(), 3, "{tokens}");
    assert!(!tokens.contains("semantic_text"), "{tokens}");
    assert!(!tokens.contains("zenui :: memo"), "{tokens}");
}

#[test]
fn relation_attributes_reject_text_and_closures() {
    let error = expand(quote! {
        <view labelled-by="caption" />
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("labelled-by expects an ElementRef, not a string literal"),
        "{error}"
    );

    let error = expand(quote! {
        <view controls={|| ids.get()} />
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("controls expects an ElementRef, not a closure"),
        "{error}"
    );
}

#[test]
fn show_requires_when() {
    let error = expand(quote! { <Show><text>"x"</text></Show> }).unwrap_err();
    assert!(error.to_string().contains("Show needs `when`"));
}

#[test]
fn components_must_return_a_mount_result() {
    let error = expand_component(quote! {}, quote! { fn Bad() -> u8 { 0 } }).unwrap_err();
    assert!(error.to_string().contains("MountResult"));
}

#[test]
fn data_position_closures_lower_to_implicit_memos() {
    let expanded = expand(quote! {
        <view>
            <text>{|| format!("{}", count.get())}</text>
            <button disabled={|| count.get() == 0}>"Clear"</button>
            <view style:color={|| tint.get()} />
            <Show when={|| shown.get()}><text>"Shown"</text></Show>
        </view>
    })
    .expect("data closures lower");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("zenui :: memo").count(),
        4,
        "text, attribute, style and Show positions each become a memo: {tokens}"
    );
}

#[test]
fn event_and_factory_closures_are_not_data_memos() {
    let expanded = expand(quote! {
        <button on:click={|| save()}>"Save"</button>
    })
    .expect("event closures lower as handlers");
    assert!(
        !expanded.to_string().contains("memo"),
        "an event handler is not a data position"
    );

    let expanded = expand(quote! {
        <For each={rows} key={|row| row.id}>
            {|row| Ok(MountPlan::new(vec![]))}
        </For>
    })
    .expect("For key and row factory lower as closures");
    assert!(
        !expanded.to_string().contains("memo"),
        "For key and the row factory are not data positions"
    );
}

#[test]
fn zero_argument_event_closures_wrap_every_payload_slot() {
    let expanded = expand(quote! {
        <view>
            <button
                on:dblclick={|| save()}
                on:click_capture={|| save()}
                on:click_bubble={|| save()}
            >"Click"</button>
            <checkbox on:change={|| save()} />
            <text-input
                on:input={|| save()}
                on:keydown={|| save()}
                on:keydown_capture={|| save()}
                on:focus={|| save()}
                on:blur={|| save()}
                on:compositionstart={|| save()}
            />
            <form on:submit={|| save()} />
        </view>
    })
    .expect("zero-argument event closures lower to typed handlers");
    let tokens = expanded.to_string();
    assert_eq!(
        tokens.matches("move | _event : & mut").count(),
        11,
        "each non-click event slot wraps the zero-argument closure: {tokens}"
    );
    assert!(
        !tokens.contains("on_input_string"),
        "a zero-argument input handler takes the typed payload path: {tokens}"
    );
}

#[test]
fn role_is_not_a_closure_position() {
    let expanded = expand(quote! {
        <view role={|| Role::Group} />
    })
    .expect("role keeps the expression; the type check rejects a closure");
    assert!(
        !expanded.to_string().contains("memo"),
        "role needs a typed Role read source, not an implicit memo"
    );
}

#[test]
fn data_position_closures_must_take_no_arguments() {
    let error = expand(quote! {
        <button disabled={|value: bool| value}>"Blocked"</button>
    })
    .unwrap_err();
    assert!(error.to_string().contains("take no arguments"));
}

#[test]
fn style_literals_name_the_expected_type_and_constructor() {
    let error = expand(quote! { <view style:height="tall" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("style:height expects a Length, not a string literal"),
        "{message}"
    );
    assert!(message.contains("px(12.0)"), "{message}");

    let error = expand(quote! { <view style:width=12 /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("style:width expects a Length, not an integer literal"),
        "{message}"
    );

    let error = expand(quote! { <view style:opacity=-1.0 /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("style:opacity expects an Opacity, not a float literal"),
        "{message}"
    );
    assert!(message.contains("Opacity::percent(50)"), "{message}");

    let error = expand(quote! { <view style:color="red" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("style:color expects a Color, not a string literal"),
        "{message}"
    );
    assert!(message.contains("Color::Token"), "{message}");
    assert!(!message.contains("plan.rs"), "{message}");
}

#[test]
fn max_size_styles_lower_to_typed_constructors() {
    let expanded = expand(quote! {
        <view style:max-height={px(120.0)} style:max-width={px(240.0)} />
    })
    .expect("max-size styles lower");
    let tokens = expanded.to_string();
    assert!(tokens.contains("style_max_height"), "{tokens}");
    assert!(tokens.contains("style_max_width"), "{tokens}");

    let error = expand(quote! { <view style:max-height="tall" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("style:max-height expects a Length, not a string literal"),
        "{message}"
    );
}

#[test]
fn stacking_classes_lower_to_z_layer_declarations() {
    let expanded =
        expand(quote! { <view class="absolute z-overlay" /> }).expect("stacking classes lower");
    let tokens = expanded.to_string();
    assert!(tokens.contains("ZIndex"), "{tokens}");
    assert!(tokens.contains("ZLayerToken :: Overlay"), "{tokens}");
}

#[test]
fn outline_and_ring_classes_lower_to_paint_declarations() {
    let expanded = expand(quote! {
        <view class="focus-visible:ring outline-offset-2 outline-radius-lg" />
    })
    .expect("outline classes lower");
    let tokens = expanded.to_string();
    for expected in [
        "OutlineWidth",
        "OutlineColor",
        "ColorToken :: Ring",
        "OutlineOffset",
        "OutlineRadius",
        "Condition :: single",
        "Layer :: FocusVisible",
    ] {
        assert!(tokens.contains(expected), "missing {expected}: {tokens}");
    }
}

#[test]
fn stacked_classes_lower_to_an_ordered_layer_list() {
    let expanded =
        expand(quote! { <view class="dark:hover:bg-accent" /> }).expect("stacked conditions lower");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Condition :: from_layers ([:: zenui :: style :: Layer :: Dark , :: zenui :: style :: Layer :: Hover])"),
        "{tokens}"
    );
}

#[test]
fn wide_breakpoint_conditions_lower_to_their_variants() {
    let expanded = expand(quote! { <view class="3xl:flex-row @h-4xl:flex-col" /> })
        .expect("wide breakpoint conditions lower");
    let tokens = expanded.to_string();
    for expected in [
        "Layer :: ViewportWidth (:: zenui :: style :: Breakpoint :: ThreeXLarge)",
        "Layer :: ContainerHeight (:: zenui :: style :: Breakpoint :: FourXLarge)",
    ] {
        assert!(tokens.contains(expected), "missing {expected}: {tokens}");
    }
}

#[test]
fn data_attribute_conditions_lower_to_typed_keys() {
    let expanded = expand(quote! { <view class="data-[size=lg]:w-4" /> })
        .expect("data attribute conditions lower");
    let tokens = expanded.to_string();
    for expected in [
        "Layer :: Attr",
        "DataKey :: Size",
        "value : :: core :: option :: Option :: Some (\"lg\")",
    ] {
        assert!(tokens.contains(expected), "missing {expected}: {tokens}");
    }
}

#[test]
fn colons_inside_brackets_do_not_stack() {
    let error = expand(quote! { <view class="data-[size=sm]:[--card-spacing:--spacing(3)]" /> })
        .expect_err("arbitrary values are not in the vocabulary yet");
    let message = error.to_string();
    assert!(message.contains("unknown class token"), "{message}");
}

#[test]
fn text_layout_classes_lower_to_typed_declarations() {
    let expanded = expand(quote! {
        <text class="truncate line-clamp-2 underline tracking-wide break-words break-all whitespace-nowrap" />
    })
    .expect("text layout classes lower");
    let tokens = expanded.to_string();
    for expected in [
        "TextWrap",
        "TextOverflow",
        "LineClamp",
        "TextDecoration",
        "LetterSpacing",
        "LetterSpacingToken :: Wide",
        "OverflowWrap",
        "WordBreak",
        "TextWrapMode :: NoWrap",
    ] {
        assert!(tokens.contains(expected), "missing {expected}: {tokens}");
    }
}

#[test]
fn bad_line_clamps_report_their_diagnostic() {
    let error = expand(quote! { <text class="line-clamp-0" /> }).unwrap_err();
    assert!(
        error.to_string().contains("line clamp is outside 1..=32"),
        "{error}"
    );
    let error = expand(quote! { <text class="line-clamp-many" /> }).unwrap_err();
    assert!(
        error.to_string().contains("line clamp is a whole number"),
        "{error}"
    );
}

#[test]
fn bad_outline_steps_report_their_diagnostic() {
    let error = expand(quote! { <view class="outline-offset-5" /> }).unwrap_err();
    assert!(
        error.to_string().contains("unknown spacing step"),
        "{error}"
    );
    let error = expand(quote! { <view class="outline-radius-huge" /> }).unwrap_err();
    assert!(
        error.to_string().contains("unknown outline radius step"),
        "{error}"
    );
}

#[test]
fn class_errors_mark_the_bad_token_in_the_message() {
    let error = expand(quote! {
        <button class="p-2 nope gap-4">"Add"</button>
    })
    .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("unknown class token `nope` at 0-based character offset 4"),
        "{message}"
    );
    assert!(message.contains("^^^^"), "{message}");
    assert!(message.contains("p-2 nope gap-4"), "{message}");
}

#[test]
fn an_explicit_view_root_rewrites_generated_paths() {
    let expanded = expand(quote! {
        root = ::zenui_runtime;
        <view class="p-2" role="main" />
    })
    .expect("an explicit root lowers");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains(":: zenui_runtime :: view :: intrinsic_styled_element"),
        "{tokens}"
    );
    assert!(
        tokens.contains(":: zenui_runtime :: style :: vocabulary :: Intrinsic"),
        "{tokens}"
    );
    assert!(!tokens.contains(":: zenui ::"), "{tokens}");
}

#[test]
fn a_malformed_view_root_is_reported_at_its_tokens() {
    let error = expand(quote! { root = 42; <view /> }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`root` expects a path, e.g. `root = ::zenui;`"),
        "{error}"
    );
    let error = expand(quote! { root = ::zenui }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`root = <path>;` must end with `;` before the view body"),
        "{error}"
    );
}

#[test]
fn a_malformed_scope_prefix_names_a_sheet_path() {
    let error = expand(quote! { scope = 42; <view /> }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`scope` expects a path, e.g. `scope = MY_SHEET;`"),
        "{error}"
    );
    let error = expand(quote! { scope = SHEET }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("`scope = <path>;` must end with `;` before the view body"),
        "{error}"
    );
}

#[test]
fn raw_root_and_scope_prefixes_are_the_same_prefixes() {
    // `r#root` 与 `root`、`r#scope` 与 `scope` 各是同一个名字。
    for (plain, raw) in [
        (
            quote! { root = ::zenui_runtime; <view class="p-2" role="main" /> },
            quote! { r#root = ::zenui_runtime; <view class="p-2" role="main" /> },
        ),
        (
            quote! { scope = SHEET; <view class="card" /> },
            quote! { r#scope = SHEET; <view class="card" /> },
        ),
    ] {
        let plain = expand(plain).expect("a plain prefix lowers").to_string();
        let raw = expand(raw).expect("a raw prefix lowers").to_string();
        assert_eq!(plain, raw);
    }
    let item = quote! {
        pub fn Probe(value: String) -> MountResult<MountPlan> {
            view! { <text>{value}</text> }
        }
    };
    let plain = expand_component(quote! { root = ::zenui_runtime }, item.clone())
        .expect("a plain component root expands")
        .to_string();
    let raw = expand_component(quote! { r#root = ::zenui_runtime }, item)
        .expect("a raw component root expands")
        .to_string();
    assert_eq!(plain, raw);
    assert!(plain.contains(":: zenui_runtime :: MountResult"), "{plain}");
}

#[test]
fn component_accepts_an_explicit_root() {
    let expanded = expand_component(
        quote! { root = ::zenui_runtime },
        quote! {
            pub fn Probe(value: String) -> MountResult<MountPlan> {
                view! { <text>{value}</text> }
            }
        },
    )
    .expect("an explicit component root expands");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains(":: zenui_runtime :: MountResult"),
        "{tokens}"
    );
    assert!(
        tokens.contains(":: zenui_runtime :: MountError"),
        "{tokens}"
    );
    assert!(!tokens.contains(":: zenui ::"), "{tokens}");
}

#[test]
fn component_rejects_unknown_options_and_a_malformed_root() {
    let error = expand_component(
        quote! { palette = dark },
        quote! { fn Probe() -> MountResult<MountPlan> { view! {} } },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown `#[component]` option `palette`"),
        "{error}"
    );
    let error = expand_component(
        quote! { root = 42 },
        quote! { fn Probe() -> MountResult<MountPlan> { view! {} } },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("`root` expects a path"),
        "{error}"
    );
}

#[test]
fn component_docs_are_moved_to_the_generated_struct() {
    let expanded = expand_component(
        quote! {},
        quote! {
            /// A documented probe.
            pub fn Probe() -> MountResult<MountPlan> { view! {} }
        },
    )
    .expect("a documented component expands");
    let tokens = expanded.to_string();
    assert!(tokens.contains("A documented probe"), "{tokens}");
}

#[test]
fn a_component_class_lowers_to_a_static_class_list() {
    let expanded = expand(quote! { <Probe class="bg-accent p-2" /> })
        .expect("a component class literal expands");
    let tokens = expanded.to_string();
    assert!(tokens.contains("ClassList :: from_static"), "{tokens}");
    assert!(tokens.contains(". class ("), "{tokens}");
}

#[test]
fn a_component_class_literal_is_validated_and_an_expression_passes_through() {
    let error = expand(quote! { <Probe class="not-a-token" /> }).unwrap_err();
    assert!(
        error.to_string().contains("not-a-token"),
        "the diagnostic names the bad token: {error}"
    );
    let expanded = expand(quote! { <Probe class={classes} /> })
        .expect("an expression class expands; the type decides whether it is accepted");
    let tokens = expanded.to_string();
    assert!(tokens.contains(". class ("), "{tokens}");
    assert!(tokens.contains("classes"), "{tokens}");
    assert!(!tokens.contains("ClassList :: from_static"), "{tokens}");
}

#[test]
fn a_component_rejects_a_duplicate_class() {
    let error = expand(quote! { <Probe class="p-2" class="p-4" /> }).unwrap_err();
    assert_eq!(error.to_string(), "duplicate class attribute");
}

#[test]
fn optional_parameters_default_and_required_parameters_still_report_missing_props() {
    let expanded = expand_component(
        quote! {},
        quote! {
            pub fn Probe(
                label: String,
                #[optional] class: ClassList,
            ) -> MountResult<MountPlan> {
                view! { <text>{label}</text> }
            }
        },
    )
    .expect("an optional parameter expands");
    let tokens = expanded.to_string();
    assert!(tokens.contains("unwrap_or_default"), "{tokens}");
    assert!(tokens.contains("missing_prop"), "{tokens}");
    assert!(
        !tokens.contains("optional"),
        "the parameter attribute must not reach the generated signature: {tokens}"
    );
}

#[test]
fn unknown_parameter_attributes_are_rejected() {
    let error = expand_component(
        quote! {},
        quote! {
            fn Probe(#[bogus] label: String) -> MountResult<MountPlan> { view! {} }
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("only the `optional` attribute"),
        "{error}"
    );
}

#[test]
fn data_conditions_lower_to_typed_data_keys() {
    let expanded = expand(quote! { <view class="data-[size=lg]:w-4 data-slot:w-2" /> })
        .expect("data conditions expand");
    let tokens = expanded.to_string();
    assert!(tokens.contains("Layer :: Attr"), "{tokens}");
    assert!(tokens.contains("DataKey :: Size"), "{tokens}");
    assert!(tokens.contains("DataKey :: Slot"), "{tokens}");
    assert!(tokens.contains("Some (\"lg\")"), "{tokens}");
}

#[test]
fn unknown_data_conditions_are_rejected_at_expansion() {
    let error = expand(quote! { <view class="data-[nope]:w-4" /> }).unwrap_err();
    assert!(
        error.to_string().contains("unknown data attribute key"),
        "{error}"
    );
}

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
        tokens.contains("Sheet :: scope (& [\"card\" , \"footer\"])"),
        "两个块合成一张表，hook 按首次出现去重：{tokens}"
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
        error
            .to_string()
            .contains("nested rules are not supported inside a declaration block"),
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
    assert!(
        error.to_string().contains("unsupported at-rule `@layer`"),
        "{error}"
    );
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
            "Sheet :: interned_class_tokens (& [\"card\" , \"group\" , \"peer/sidebar\" , \"flex\"])"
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
    let error = expand(quote! { <view class="group flex p-44" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("`p-44` at 0-based character offset 11"),
        "{message}"
    );
    let expanded = expand(quote! { <view class="group peer/named flex" /> })
        .expect("markers are built in, not vocabulary tokens");
    let tokens = expanded.to_string();
    assert!(
        tokens
            .contains("Sheet :: interned_class_tokens (& [\"group\" , \"peer/named\" , \"flex\"])"),
        "{tokens}"
    );
    assert!(
        !tokens.contains("StyleDeclaration :: new (Property ::"),
        "标记不产生声明：{tokens}"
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
        !tokens.contains("static __ZENUI"),
        "节点块里不再声明 static：{tokens}"
    );
    assert_eq!(tokens.matches("& SHEET").count(), 2, "{tokens}");
    assert_eq!(
        tokens
            .matches("Sheet :: interned_class_tokens (& [\"card\"])")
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
        tokens.contains(
            ":: zenui :: view :: PlanNode :: in_scope (:: zenui :: view :: PlanNode :: \
             with_caller_sheet (:: zenui :: view :: component ("
        ),
        "{tokens}"
    );
    assert!(tokens.contains(". class ("), "{tokens}");
}
