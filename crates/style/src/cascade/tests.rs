use super::*;

static SCOPE: Sheet = Sheet::scope(&["card", "row"]);
static RECIPE: Sheet = Sheet::scope(&["btn"]);
static CALLER: Sheet = Sheet::class_tokens(&["flex", "gap-3"]);
static OTHER: Sheet = Sheet::class_tokens(&["block"]);

// `view!` 的展开期断言就在 const 上下文里读 sheet 的 hook 列表。
const _: () = assert!(SCOPE.declares_hook("card"));
const _: () = assert!(SCOPE.declares_hook("row"));
const _: () = assert!(!SCOPE.declares_hook("flex"));
const _: () = assert!(!CALLER.declares_hook("card"));
const _: () = assert!(!Sheet::EMPTY.declares_hook("card"));

/// 阶段契约的编译期断言：输入、输出与读取的外部状态。
fn assert_contract<S, I, O>()
where
    S: Stage<Input<'static> = I, Output = O>,
{
}

#[test]
fn stages_read_only_what_the_contract_allows() {
    assert_contract::<Parse, ParseInput<'static>, Sheet>();
    assert_contract::<Compose, ComposeInput, StyleSet>();
    assert_contract::<Resolve, ResolveInput<'static>, ComputedStyle>();
    assert_contract::<Animate, AnimateInput<'static>, ComputedStyle>();

    assert_eq!(Parse::READS, Reads::Nothing);
    assert_eq!(Compose::READS, Reads::Nothing);
    assert_eq!(Resolve::READS, Reads::ThemeAndEnvironment);
    assert_eq!(Animate::READS, Reads::Clock);
}

#[test]
fn origin_precedence_is_a_total_order_with_important_reversed() {
    let ascending = [
        (Origin::Base, Importance::Normal),
        (Origin::Components, Importance::Normal),
        (Origin::Utilities, Importance::Normal),
        (Origin::Inline, Importance::Normal),
        (Origin::Utilities, Importance::Important),
        (Origin::Components, Importance::Important),
        (Origin::Base, Importance::Important),
        (Origin::Inline, Importance::Important),
    ];
    let ranks: Vec<u8> = ascending
        .iter()
        .map(|(origin, importance)| origin.precedence(*importance))
        .collect();
    assert_eq!(ranks, (0..8).collect::<Vec<_>>());

    // 八个组合一个不漏：四个原点乘两种重要性，名次恰好是 0..8。
    let origins = [
        Origin::Base,
        Origin::Components,
        Origin::Utilities,
        Origin::Inline,
    ];
    let mut all: Vec<u8> = origins
        .iter()
        .flat_map(|origin| {
            [Importance::Normal, Importance::Important]
                .into_iter()
                .map(|importance| origin.precedence(importance))
        })
        .collect();
    all.sort_unstable();
    assert_eq!(all, (0..8).collect::<Vec<_>>());

    // normal 的层序：base < components < utilities < inline。
    let normal = [
        Origin::Base,
        Origin::Components,
        Origin::Utilities,
        Origin::Inline,
    ];
    for pair in normal.windows(2) {
        assert!(
            pair[0].precedence(Importance::Normal) < pair[1].precedence(Importance::Normal),
            "{:?} < {:?}",
            pair[0],
            pair[1],
        );
    }
    // important 的层序是 normal 的反转，inline 留在最上层。
    let important = [
        Origin::Utilities,
        Origin::Components,
        Origin::Base,
        Origin::Inline,
    ];
    for pair in important.windows(2) {
        assert!(
            pair[0].precedence(Importance::Important) < pair[1].precedence(Importance::Important),
            "{:?} < {:?}",
            pair[0],
            pair[1],
        );
    }
    for origin in [Origin::Base, Origin::Components, Origin::Utilities] {
        assert_eq!(
            origin.layer_rank(Importance::Important),
            2 - origin.layer_rank(Importance::Normal),
            "{origin:?}",
        );
    }
    assert_eq!(Origin::Inline.layer_rank(Importance::Normal), 3);
    assert_eq!(Origin::Inline.layer_rank(Importance::Important), 3);
    assert_eq!(Origin::Inline.precedence(Importance::Important), 7);
    // 全部 normal 声明低于全部 important 声明。
    for origin in origins {
        assert!(
            origin.precedence(Importance::Normal) < 4,
            "{origin:?} 的 normal 声明应在 important 之下",
        );
    }
}

#[test]
fn compose_layers_inputs_by_origin_without_merging() {
    let input = ComposeInput::new()
        .with_recipe(&RECIPE)
        .with_scope(&SCOPE)
        .with_caller(&CALLER)
        .with_inline(InlineDecl::new(Property::Width, StyleValue::Points(12)));
    let parts = input.into_parts();

    assert!(parts.base().is_empty());
    assert_eq!(
        parts.components(),
        [SheetRef::new(&RECIPE), SheetRef::new(&SCOPE)],
        "配方与作用域表都在 components 原点，配方在前",
    );
    assert_eq!(parts.utilities(), [SheetRef::new(&CALLER)]);
    assert_eq!(
        parts.inline(),
        [InlineDecl::new(Property::Width, StyleValue::Points(12))],
    );
}

#[test]
fn style_sets_intern_by_content_and_compare_by_handle() {
    let parts = || {
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .into_parts()
    };
    let first = StyleSet::intern(parts());
    let second = StyleSet::intern(parts());
    assert_eq!(first, second);
    assert_eq!(first.parts(), parts());

    let with_extra = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_caller(&CALLER)
            .with_caller(&OTHER)
            .into_parts(),
    );
    assert_ne!(first, with_extra);
    assert_eq!(with_extra.parts().utilities().len(), 2);

    // 同一原点内的重复 sheet 只留一份；跨原点不合并。
    let duplicated = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&SCOPE)
            .with_scope(&SCOPE)
            .with_caller(&SCOPE)
            .into_parts(),
    );
    assert_eq!(duplicated.parts().components(), [SheetRef::new(&SCOPE)]);
    assert_eq!(duplicated.parts().utilities(), [SheetRef::new(&SCOPE)]);

    assert!(StyleSet::EMPTY.is_empty());
    assert_eq!(StyleSet::intern(StyleSetParts::new()), StyleSet::EMPTY);
    assert!(!first.is_empty());
    assert_eq!(Compose::run(ComposeInput::new()), StyleSet::EMPTY);
}

#[test]
fn sheets_carry_their_source_and_hooks() {
    assert!(SCOPE.is_scope());
    assert_eq!(SCOPE.tokens(), None);
    assert_eq!(SCOPE.hooks(), ["card", "row"]);
    assert!(!CALLER.is_scope());
    assert_eq!(CALLER.tokens(), Some(&["flex", "gap-3"][..]));
    assert!(CALLER.hooks().is_empty());
    assert!(Sheet::EMPTY.is_scope());
    assert!(Sheet::EMPTY.hooks().is_empty());
}

#[test]
fn sheet_refs_compare_by_identity_not_by_hook_list() {
    static COPY: Sheet = Sheet::scope(&["card", "row"]);
    assert_ne!(SheetRef::new(&SCOPE), SheetRef::new(&COPY));
    assert_eq!(SheetRef::new(&SCOPE), SheetRef::new(&SCOPE));
    assert!(std::ptr::eq(SheetRef::new(&SCOPE).sheet(), &SCOPE));
}

#[test]
fn class_token_sheets_intern_by_content() {
    let first = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let second = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let other = Sheet::interned_class_tokens(&["flex"]);
    assert!(std::ptr::eq(first, second));
    assert!(!std::ptr::eq(first, other));
    assert_eq!(first.tokens(), Some(&["flex", "gap-3"][..]));
    assert_eq!(SheetRef::new(first), SheetRef::new(second));
    assert_ne!(SheetRef::new(first), SheetRef::new(other));
    // 当前的限制：驻留按书写顺序比较，顺序不同就是两张表；步骤 1 的规范化
    // 会消除这个差别。
    let reordered = Sheet::interned_class_tokens(&["gap-3", "flex"]);
    assert!(!std::ptr::eq(first, reordered));
}

#[test]
fn distinct_scope_sheets_with_the_same_hooks_stay_two_component_sheets() {
    static COPY: Sheet = Sheet::scope(&["card", "row"]);
    let set = StyleSet::intern(
        ComposeInput::new()
            .with_scope(&COPY)
            .with_scope(&SCOPE)
            .into_parts(),
    );
    assert_eq!(
        set.parts().components(),
        [SheetRef::new(&COPY), SheetRef::new(&SCOPE)],
    );
}

#[test]
fn resolve_and_animate_inputs_expose_the_contract_fields() {
    let facts = Facts { _private: () };
    let inherited = Inherited { _private: () };
    let environment = Environment { _private: () };
    let resolve = ResolveInput::new(
        StyleSet::EMPTY,
        &facts,
        &inherited,
        &environment,
        ThemeGeneration::new(3),
    );
    assert_eq!(resolve.style_set(), StyleSet::EMPTY);
    assert_eq!(resolve.theme().get(), 3);
    assert!(std::ptr::eq(resolve.facts(), &facts));
    assert!(std::ptr::eq(resolve.inherited(), &inherited));
    assert!(std::ptr::eq(resolve.environment(), &environment));

    let from = ComputedStyle { _private: () };
    let to = ComputedStyle { _private: () };
    let animate = AnimateInput::new(&from, &to, Clock::from_millis(16));
    assert!(std::ptr::eq(animate.from(), &from));
    assert!(std::ptr::eq(animate.to(), &to));
    assert_eq!(animate.clock().millis(), 16);
    assert_eq!(ThemeGeneration::INITIAL.get(), 0);
}
