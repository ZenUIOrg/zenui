use std::cell::RefCell;

use super::*;
use quote::quote;

mod scope_tests;

thread_local! {
    static RECORDED_SHEETS: RefCell<Vec<zenui_style::cascade::CompiledSheet>> =
        const { RefCell::new(Vec::new()) };
    static RECORDED_INLINES: RefCell<Vec<Vec<zenui_style::cascade::InlineDecl>>> =
        const { RefCell::new(Vec::new()) };
}

pub(crate) fn clear_recorded_ir() {
    RECORDED_SHEETS.with(|s| s.borrow_mut().clear());
    RECORDED_INLINES.with(|i| i.borrow_mut().clear());
}

pub(crate) fn record_emitted_sheet(sheet: zenui_style::cascade::CompiledSheet) {
    RECORDED_SHEETS.with(|s| s.borrow_mut().push(sheet));
}

pub(crate) fn record_emitted_inline(decls: Vec<zenui_style::cascade::InlineDecl>) {
    RECORDED_INLINES.with(|i| i.borrow_mut().push(decls));
}

pub(crate) fn decode_first_sheet_blob(stream: &TokenStream) -> zenui_style::cascade::CompiledSheet {
    let text = stream.to_string();
    assert!(
        text.contains("__z :: StaticSheet"),
        "expected StaticSheet IR in tokens: {text}"
    );
    RECORDED_SHEETS.with(|s| {
        s.borrow()
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("expected recorded StaticSheet for tokens: {text}"))
    })
}

pub(crate) fn decode_first_inline_blob(
    stream: &TokenStream,
) -> Vec<zenui_style::cascade::InlineDecl> {
    let text = stream.to_string();
    assert!(
        text.contains("__z :: StaticInlineDecls"),
        "expected StaticInlineDecls IR in tokens: {text}"
    );
    RECORDED_INLINES.with(|i| {
        i.borrow()
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("expected recorded StaticInlineDecls for tokens: {text}"))
    })
}

#[test]
fn unsupported_events_are_rejected() {
    let error = expand(quote! { <button on:touchforcechange={move || {}} /> }).unwrap_err();
    assert_eq!(error.to_string(), "unknown event `touchforcechange`");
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
    assert!(tokens.contains("intrinsic_element"), "{tokens}");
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
    let error = expand(quote! { <view aria:bogus="true" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("unknown aria attribute `aria:bogus`"),
        "{message}"
    );
    assert!(message.contains("aria:label"), "{message}");
    assert!(message.contains("aria:disabled"), "{message}");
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
    .expect("a ref with Tailwind class uses intrinsic_element_with_ref + caller sheet");
    let tokens = expanded.to_string();
    assert!(tokens.contains("intrinsic_element_with_ref"), "{tokens}");
    assert!(tokens.contains("with_caller_sheet"), "{tokens}");
}

#[test]
fn duplicate_refs_and_literal_refs_are_rejected_while_component_refs_forward() {
    let error = expand(quote! {
        <view ref={first} ref={second} />
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "duplicate ref attribute");

    let dup_comp = expand(quote! {
        <Widget ref={first} ref={second} />
    })
    .unwrap_err();
    assert_eq!(dup_comp.to_string(), "duplicate ref attribute");

    let comp_ref = expand(quote! {
        <Widget ref={handle} />
    })
    .expect("component ref forwards via PartContext::apply_overrides_to");
    let tokens = comp_ref.to_string();
    assert!(tokens.contains("apply_overrides_to"), "{tokens}");
    assert!(tokens.contains(". bind (handle)"), "{tokens}");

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
fn style_literals_validate_css_and_reject_non_string_literals() {
    let error = expand(quote! { <view style:height="tall" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("invalid CSS value for `style:height`"),
        "{message}"
    );

    let ok_css_height = expand(quote! { <view style:height="120px" /> })
        .expect("valid CSS literal on style:height lowers");
    assert!(
        ok_css_height
            .to_string()
            .contains("with_inline_decls_result")
            && ok_css_height
                .to_string()
                .contains("from_static_decls_cached"),
        "{ok_css_height}"
    );

    let error = expand(quote! { <view style:width=12 /> }).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("not an integer literal"), "{message}");

    let error = expand(quote! { <view style:opacity=-1.0 /> }).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("not a float literal"), "{message}");

    let ok_css_color = expand(quote! { <view style:color="red" /> })
        .expect("valid CSS literal on style:color lowers");
    assert!(
        ok_css_color
            .to_string()
            .contains("with_inline_decls_result")
            && ok_css_color
                .to_string()
                .contains("from_static_decls_cached"),
        "{ok_css_color}"
    );

    let ordered_after_dynamic =
        expand(quote! { <view style:height={px(120.0)} style:color="red" /> })
            .expect("static literal after dynamic style preserves source order");
    assert!(
        ordered_after_dynamic.to_string().contains("with_css_style")
            && ordered_after_dynamic.to_string().contains("\"color\""),
        "{ordered_after_dynamic}"
    );

    let blank_after_dynamic =
        expand(quote! { <view style:height={px(120.0)} style:padding="   " /> })
            .expect("whitespace-only static literal after dynamic style is omitted");
    assert!(
        !blank_after_dynamic.to_string().contains("\"padding\""),
        "{blank_after_dynamic}"
    );
}

#[test]
fn max_size_styles_lower_to_css_style() {
    let expanded = expand(quote! {
        <view style:max-height={px(120.0)} style:max-width={px(240.0)} />
    })
    .expect("max-size styles lower");
    let tokens = expanded.to_string();
    assert!(tokens.contains("with_css_style"), "{tokens}");
    assert!(tokens.contains("\"max-height\""), "{tokens}");
    assert!(tokens.contains("\"max-width\""), "{tokens}");

    let error = expand(quote! { <view style:max-height="tall" /> }).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("invalid CSS value for `style:max-height`"),
        "{message}"
    );
}

#[test]
fn stacking_and_outline_classes_lower_through_tailwind_4() {
    let expanded = expand(quote! {
        <view class="absolute z-50 focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 rounded-lg" />
    })
    .expect("Tailwind 4.3.5 stacking and outline classes lower");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let sheet = decode_first_sheet_blob(&expanded);
    assert!(sheet.rule_count() >= 5);
    assert!(
        sheet
            .relation_deps()
            .self_states
            .contains(zenui_style::cascade::PseudoStateFlags::FOCUS_VISIBLE)
    );
    let env = zenui_style::cascade::Environment::new();
    let resolved = zenui_style::cascade::Resolve::resolve_layers(
        &zenui_style::cascade::StyleLayers {
            utilities: &[&sheet],
            ..zenui_style::cascade::StyleLayers::EMPTY
        },
        &zenui_style::cascade::Facts::standalone(
            zenui_style::cascade::NodeFacts::new("view").with_classes([
                "absolute",
                "z-50",
                "focus-visible:outline-2",
                "focus-visible:outline-ring",
                "outline-offset-2",
                "rounded-lg",
            ]),
        ),
        &zenui_style::cascade::Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve stacking and outline sheet");
    assert_eq!(
        resolved.layout.position,
        zenui_style::cascade::PositionVal::Absolute
    );
    assert_eq!(
        resolved.layout.z_index,
        zenui_style::cascade::ZIndexVal::Integer(50)
    );
    assert_eq!(
        resolved.paint.outline_offset,
        zenui_style::cascade::FixedPx::from_px_i32(2)
    );
}

#[test]
fn stacked_and_data_variant_classes_lower_through_tailwind_4() {
    let expanded = expand(quote! {
        <view class="dark:hover:bg-accent data-[size=lg]:w-4 data-open:opacity-100" />
    })
    .expect("stacked dark:hover and data-* conditions lower through Tailwind 4.3.5");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let sheet = decode_first_sheet_blob(&expanded);
    assert!(sheet.rule_count() >= 3);
    assert!(
        sheet
            .relation_deps()
            .self_states
            .contains(zenui_style::cascade::PseudoStateFlags::HOVER)
    );
    let env = zenui_style::cascade::Environment::new();
    let resolved = zenui_style::cascade::Resolve::resolve_layers(
        &zenui_style::cascade::StyleLayers {
            utilities: &[&sheet],
            ..zenui_style::cascade::StyleLayers::EMPTY
        },
        &zenui_style::cascade::Facts::standalone(
            zenui_style::cascade::NodeFacts::new("view")
                .with_classes([
                    "dark:hover:bg-accent",
                    "data-[size=lg]:w-4",
                    "data-open:opacity-100",
                ])
                .with_attr("data-size", "lg")
                .with_attr("data-open", ""),
        ),
        &zenui_style::cascade::Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve data-* sheet");
    assert_eq!(
        resolved.layout.width,
        zenui_style::cascade::SizeValue::Length(zenui_style::cascade::LengthPercentage::Px(
            zenui_style::cascade::FixedPx::from_px_i32(16),
        ))
    );
    assert_eq!(
        resolved.paint.opacity,
        zenui_style::cascade::FixedFactor::ONE
    );
}

#[test]
fn colons_inside_brackets_do_not_stack() {
    // Tailwind 4.3.5 支持带括号任意属性与主题函数；括号内的冒号不拆分为变体前缀。
    let expanded = expand(quote! { <view class="data-[size=sm]:[--card-spacing:--spacing(3)]" /> })
        .expect("Tailwind 4.3.5 arbitrary property with bracketed data variant lowers");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let sheet = decode_first_sheet_blob(&expanded);
    assert!(sheet.rule_count() >= 1);
    let env = zenui_style::cascade::Environment::new();
    let resolved = zenui_style::cascade::Resolve::resolve_layers(
        &zenui_style::cascade::StyleLayers {
            utilities: &[&sheet],
            ..zenui_style::cascade::StyleLayers::EMPTY
        },
        &zenui_style::cascade::Facts::standalone(
            zenui_style::cascade::NodeFacts::new("view")
                .with_classes(["data-[size=sm]:[--card-spacing:--spacing(3)]"])
                .with_attr("data-size", "sm"),
        ),
        &zenui_style::cascade::Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve arbitrary property sheet");
    let card_spacing = zenui_style::cascade::CustomPropId::lookup_existing("--card-spacing")
        .expect("--card-spacing custom property must be interned");
    assert!(
        resolved
            .custom
            .as_ref()
            .is_some_and(|c| c.values.contains_key(&card_spacing)),
        "lowered sheet must define --card-spacing under data-size=sm"
    );
}

#[test]
fn text_layout_classes_lower_through_tailwind_4() {
    let expanded = expand(quote! {
        <text class="truncate line-clamp-2 underline tracking-wide break-words break-all whitespace-nowrap" />
    })
    .expect("text layout classes lower");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let sheet = decode_first_sheet_blob(&expanded);
    assert!(sheet.rule_count() >= 6);
    let env = zenui_style::cascade::Environment::new();
    let resolved = zenui_style::cascade::Resolve::resolve_layers(
        &zenui_style::cascade::StyleLayers {
            utilities: &[&sheet],
            ..zenui_style::cascade::StyleLayers::EMPTY
        },
        &zenui_style::cascade::Facts::standalone(
            zenui_style::cascade::NodeFacts::new("text").with_classes([
                "truncate",
                "line-clamp-2",
                "underline",
                "tracking-wide",
                "break-words",
                "break-all",
                "whitespace-nowrap",
            ]),
        ),
        &zenui_style::cascade::Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve text layout sheet");
    assert_eq!(resolved.text.line_clamp, 2);
    assert_eq!(
        resolved.text.text_overflow,
        zenui_style::cascade::TextOverflowVal::Ellipsis
    );
    assert_eq!(
        resolved.text.text_wrap_mode,
        zenui_style::cascade::TextWrapModeVal::Nowrap
    );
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
            .contains("Sheet :: interned_static_sheet"),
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
        tokens.contains(":: zenui_runtime :: view :: intrinsic_element"),
        "{tokens}"
    );
    assert!(
        tokens.contains(":: zenui_runtime :: style :: cascade :: Sheet :: interned_static_sheet"),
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
fn a_component_class_lowers_to_a_static_sheet() {
    let expanded = expand(quote! { <Probe class="bg-accent p-2" /> })
        .expect("a component class literal expands");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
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
    assert!(!tokens.contains("ClassList"), "{tokens}");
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
                #[optional] class: ClassInput,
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
fn open_data_conditions_lower_through_tailwind_4() {
    let expanded = expand(quote! { <view class="data-[nope]:w-4" /> })
        .expect("Tailwind 4.3.5 accepts arbitrary data-[...] variants");
    let tokens = expanded.to_string();
    assert!(
        tokens.contains("Sheet :: interned_static_sheet"),
        "{tokens}"
    );
    let sheet = decode_first_sheet_blob(&expanded);
    assert_eq!(sheet.rule_count(), 1);
}

#[test]
fn modal_literal_is_validated_at_compile_time_and_style_prop_blocks_smuggling() {
    for valid in [
        "true",
        "full",
        "trap-focus",
        "Trap-Focus",
        "pointer",
        "false",
        "none",
    ] {
        expand(quote! { <view role="dialog" modal=#valid /> })
            .unwrap_or_else(|e| panic!("valid modal={valid:?} must expand: {e}"));
    }
    let bad_modal = expand(quote! { <view role="dialog" modal="bogus" /> })
        .expect_err("unknown modal literal must be rejected at compile time");
    assert!(
        bad_modal.to_string().contains("invalid modal mode"),
        "{bad_modal}"
    );

    let smuggled = expand(quote! { <view style:width="10px; background-color: red" /> })
        .expect_err("semicolon declaration smuggling in style:<prop> must be rejected");
    assert!(
        smuggled.to_string().contains("invalid CSS value"),
        "{smuggled}"
    );
}

#[test]
fn layer1_assert_target_caps_emitted_for_app_root_and_skipped_for_library_root() {
    use zenui_style::cascade::CapabilityFlags;

    // 1. 零能力位静态样式不发射 `assert_target_caps`。
    let minimal = expand(quote! { <view class="flex p-4 gap-2 rounded-md" /> })
        .expect("minimal class expands");
    assert!(
        !minimal.to_string().contains("assert_target_caps"),
        "zero-cap class must not emit assert_target_caps: {minimal}"
    );

    // 2. 应用根下 `class`、`style="..."`、`style:*="literal"`、动态后的字面 `style:*`、`recipe!` 与 `css!`
    //    均发射精确的 Layer-1 编译期 `const` 能力断言。
    let grid_class = expand(quote! { <view class="grid grid-cols-2" /> }).expect("grid class");
    let grid_bits = CapabilityFlags::CSS_GRID.bits();
    assert!(
        grid_class
            .to_string()
            .contains(&format!("assert_target_caps :: < {grid_bits}u32 >")),
        "grid class must emit CSS_GRID const assert: {grid_class}"
    );

    let shadow_style =
        expand(quote! { <view style="box-shadow: 0 2px 4px black" /> }).expect("shadow style");
    let shadow_bits = CapabilityFlags::SHADOWS.bits();
    assert!(
        shadow_style
            .to_string()
            .contains(&format!("assert_target_caps :: < {shadow_bits}u32 >")),
        "raw style must emit SHADOWS const assert: {shadow_style}"
    );

    let literal_prop = expand(quote! { <view style:filter="blur(4px)" /> }).expect("filter prop");
    let effects_bits = CapabilityFlags::EFFECTS.bits();
    assert!(
        literal_prop
            .to_string()
            .contains(&format!("assert_target_caps :: < {effects_bits}u32 >")),
        "literal style:* must emit EFFECTS const assert: {literal_prop}"
    );

    let trailing_prop =
        expand(quote! { <view style:opacity={sig} style:box-shadow="0 1px 2px black" /> })
            .expect("trailing literal style:*");
    assert!(
        trailing_prop
            .to_string()
            .contains(&format!("assert_target_caps :: < {shadow_bits}u32 >")),
        "trailing literal style:* after dynamic style:* must still emit SHADOWS const assert: {trailing_prop}"
    );

    let recipe_out = expand_recipe(quote! { "shadow-sm transition-opacity" }).expect("recipe!");
    let recipe_bits = CapabilityFlags::SHADOWS
        .union(CapabilityFlags::MOTION)
        .bits();
    assert!(
        recipe_out
            .to_string()
            .contains(&format!("assert_target_caps :: < {recipe_bits}u32 >")),
        "recipe! must emit combined SHADOWS|MOTION const assert: {recipe_out}"
    );

    let comp_css = expand_component(
        quote! {},
        quote! {
            fn GridCard() -> MountResult<MountPlan> {
                css! { .card { display: grid; } }
                view! { <view class="card" /> }
            }
        },
    )
    .expect("component css!");
    assert!(
        comp_css
            .to_string()
            .contains(&format!("assert_target_caps :: < {grid_bits}u32 >")),
        "#[component] css! must emit CSS_GRID const assert: {comp_css}"
    );

    // 3. 内部库根 `::zenui_runtime` 跳过 Layer-1 断言，避免未挂载的库组件阻断 `minimal` 应用编译。
    let lib_recipe =
        expand_recipe(quote! { root = ::zenui_runtime; "shadow-sm transition-opacity" })
            .expect("library recipe!");
    assert!(
        !lib_recipe.to_string().contains("assert_target_caps"),
        "library root ::zenui_runtime must skip Layer-1 assert_target_caps: {lib_recipe}"
    );

    let lib_view = expand(quote! { root = ::zenui_runtime; <view class="grid shadow-md" /> })
        .expect("library view!");
    assert!(
        !lib_view.to_string().contains("assert_target_caps"),
        "library root view! must skip Layer-1 assert_target_caps: {lib_view}"
    );
}
