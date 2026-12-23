use super::*;
use quote::quote;

mod scope_tests;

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
        message.contains("invalid CSS value for `style:height`"),
        "{message}"
    );

    let ok_css_height = expand(quote! { <view style:height="120px" /> })
        .expect("valid CSS literal on style:height lowers");
    assert!(
        ok_css_height.to_string().contains("with_css_style"),
        "{ok_css_height}"
    );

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

    let ok_css_color = expand(quote! { <view style:color="red" /> })
        .expect("valid CSS literal on style:color lowers");
    assert!(
        ok_css_color.to_string().contains("with_css_style"),
        "{ok_css_color}"
    );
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
        message.contains("invalid CSS value for `style:max-height`"),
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
    // Tailwind 4.3.5 支持带括号任意属性与主题函数；括号内的冒号不拆分为变体前缀。
    let expanded = expand(quote! { <view class="data-[size=sm]:[--card-spacing:--spacing(3)]" /> })
        .expect("Tailwind 4.3.5 arbitrary property with bracketed data variant lowers");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_lowered_class"),
        "{tokens}"
    );
    assert!(tokens.contains("--card-spacing"), "{tokens}");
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
    // `line-clamp-0` 落入 Tailwind 4.3.5 路径，由 CapabilityMatrix::CURRENT 校验 `-webkit-line-clamp` 须为正整数；
    // 非数字后缀 `line-clamp-many` 报告未知 class token。
    let error = expand(quote! { <text class="line-clamp-0" /> }).unwrap_err();
    assert!(
        error.to_string().contains("not supported in S01")
            && error.to_string().contains("positive integer"),
        "{error}"
    );
    let error = expand(quote! { <text class="line-clamp-many" /> }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown class token `line-clamp-many`"),
        "{error}"
    );
}

#[test]
fn bad_outline_steps_report_their_diagnostic() {
    // Tailwind 4.3.5 开放间距步进：`outline-offset-5` 是合法工具类；非数字步进仍报未知 token。
    let expanded = expand(quote! { <view class="outline-offset-5" /> })
        .expect("Tailwind 4.3.5 numeric outline-offset lowers");
    assert!(
        expanded
            .to_string()
            .contains("Sheet :: interned_lowered_class"),
        "{expanded}"
    );
    let error = expand(quote! { <view class="outline-radius-huge" /> }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown class token `outline-radius-huge`"),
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
fn open_data_conditions_lower_through_tailwind_4() {
    let expanded = expand(quote! { <view class="data-[nope]:w-4" /> })
        .expect("Tailwind 4.3.5 accepts arbitrary data-[...] variants");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_lowered_class"),
        "{tokens}"
    );
    assert!(tokens.contains("[data-nope]"), "{tokens}");
}
