use std::collections::HashSet;

use super::*;

/// 当前 intrinsic 标签，按登记表顺序。
const CURRENT_INTRINSICS: &[&str] = &[
    "view",
    "form",
    "text",
    "button",
    "checkbox",
    "text-input",
    "overlay",
    "icon",
    "image",
];

/// 本战役要求登记的角色。
const REQUIRED_ROLES: &[&str] = &[
    "presentation",
    "none",
    "button",
    "checkbox",
    "radio",
    "switch",
    "radiogroup",
    "combobox",
    "listbox",
    "option",
    "list",
    "listitem",
    "tablist",
    "tab",
    "tabpanel",
    "dialog",
    "alertdialog",
    "tooltip",
    "progressbar",
    "meter",
    "slider",
    "spinbutton",
    "separator",
    "group",
    "toolbar",
    "text",
    "textbox",
    "kbd",
    "searchbox",
    "heading",
    "status",
    "alert",
    "tree",
    "treeitem",
    "table",
    "grid",
    "row",
    "cell",
    "gridcell",
    "rowheader",
    "columnheader",
    "scrollview",
    "image",
    "link",
    "menubar",
    "menu",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "navigation",
    "region",
];

/// 渲染器当前读取的属性键。
const CURRENT_ATTRS: &[&str] = &[
    "value",
    "checked",
    "disabled",
    "inert",
    "persistent",
    "role",
    "id",
    "dir",
    "type",
    "name",
    "glyph",
    "mirror",
    "alt",
    "handle",
    "multiline",
    "rows",
    "placeholder",
    "password",
    "max-length",
    "tab-index",
    "access-key",
    "label",
    "pressed",
    "highlighted",
    "indeterminate",
    "selected",
    "multi-selectable",
    "expanded",
    "read-only",
    "invalid",
];

/// 类型化语义属性键。
const SEMANTIC_ATTRS: &[&str] = &[
    "required",
    "aria-disabled",
    "aria-hidden",
    "busy",
    "atomic",
    "has-popup",
    "current",
    "live",
    "auto-complete",
    "value-text",
    "pos-in-set",
    "set-size",
    "value-min",
    "value-max",
    "value-step",
    "level",
    "orientation",
    "labelled-by",
    "described-by",
    "error-message",
    "controls",
    "owns",
    "active-descendant",
    "anchor",
    "modal",
    "column-index",
    "column-count",
    "sort",
];

/// `overlay` intrinsic 的数据放置键，以及注册在它们之后的通用动效/命中键。
const OVERLAY_ATTRS: &[&str] = &[
    "open",
    "side",
    "align",
    "offset",
    "align-offset",
    "collision",
    "collision-padding",
    "arrow-padding",
    "anchor-x",
    "anchor-y",
    "frame",
    "slide-from",
    "hit-transparent",
    "anchor-facts",
];

/// `view!` 当前登记的事件名，按登记表顺序。
const CURRENT_EVENTS: &[&str] = &[
    "click",
    "click_capture",
    "click_bubble",
    "dblclick",
    "contextmenu",
    "contextmenu_capture",
    "contextmenu_bubble",
    "input",
    "change",
    "submit",
    "reset",
    "keydown",
    "keydown_capture",
    "keydown_bubble",
    "keyup",
    "keyup_capture",
    "keyup_bubble",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "compositionstart",
    "compositionupdate",
    "compositionend",
    "compositioncancel",
    "beforeinput",
    "copy",
    "paste",
    "cut",
    "selectionchange",
    "scroll",
    "scrollend",
    "resize",
    "pointerdown",
    "pointerdown_capture",
    "pointerdown_bubble",
    "pointermove",
    "pointermove_capture",
    "pointermove_bubble",
    "pointerup",
    "pointerup_capture",
    "pointerup_bubble",
    "pointercancel",
    "pointercancel_capture",
    "pointercancel_bubble",
    "pointerenter",
    "pointerleave",
    "lostpointercapture",
    "tap",
    "longpress",
    "panstart",
    "panmove",
    "panend",
    "pancancel",
    "pinchstart",
    "pinchmove",
    "pinchend",
    "pinchcancel",
    "wheel",
    "wheel_capture",
    "wheel_bubble",
    "anchorvisibility",
    "anchorlost",
    "windowhidden",
    "windowclosed",
    "enterfinished",
    "exitfinished",
];

fn names_of<T: Copy>(entries: &'static [VocabularyEntry<T>]) -> Vec<&'static str> {
    entries.iter().map(|entry| entry.name()).collect()
}

fn entries_of<T: Copy>(
    entries: &'static [VocabularyEntry<T>],
) -> Vec<(&'static str, &'static [&'static str])> {
    entries
        .iter()
        .map(|entry| (entry.name(), entry.aliases()))
        .collect()
}

/// 一个词汇域内 canonical 名称与旧名称都不重复，别名也不重复 canonical 名称。
fn assert_unique_names(entries: &[(&'static str, &'static [&'static str])]) {
    let mut seen = HashSet::new();
    for &(name, aliases) in entries {
        assert!(!name.is_empty(), "empty vocabulary name");
        assert!(seen.insert(name), "duplicate vocabulary name `{name}`");
        for &alias in aliases {
            assert_ne!(alias, name, "alias repeats canonical name `{name}`");
            assert!(
                seen.insert(alias),
                "duplicate vocabulary name or alias `{alias}`"
            );
        }
    }
}

#[test]
fn intrinsic_names_round_trip_through_the_registry() {
    assert_eq!(names_of_intrinsics(), CURRENT_INTRINSICS);
    for entry in INTRINSICS {
        assert_eq!(entry.intrinsic().name(), entry.name());
        assert_eq!(Intrinsic::from_name(entry.name()), Ok(entry.intrinsic()));
        assert_eq!(entry.intrinsic().descriptor(), entry);
        assert!(entry.aliases().is_empty());
    }
}

#[test]
fn intrinsic_content_matches_the_scene_leaf_set() {
    let leaves = INTRINSICS
        .iter()
        .filter(|entry| entry.content() == IntrinsicContent::Leaf)
        .map(|entry| entry.intrinsic())
        .collect::<Vec<_>>();
    assert_eq!(
        leaves,
        [Intrinsic::TextInput, Intrinsic::Icon, Intrinsic::Image]
    );
    for entry in INTRINSICS {
        let intrinsic = entry.intrinsic();
        assert_eq!(intrinsic.content(), entry.content());
        assert_eq!(
            intrinsic.is_leaf(),
            entry.content() == IntrinsicContent::Leaf
        );
        assert_eq!(
            intrinsic.is_container(),
            entry.content() == IntrinsicContent::Container
        );
    }
}

#[test]
fn role_names_are_unique_and_round_trip() {
    let mut expected = REQUIRED_ROLES.to_vec();
    expected.extend(["main", "spacer"]);
    assert_eq!(names_of(ROLES), expected);
    for entry in ROLES {
        assert_eq!(Role::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
        assert_eq!(entry.value().descriptor(), entry);
        for &alias in entry.aliases() {
            assert_eq!(Role::from_name(alias), Ok(entry.value()));
        }
    }
    assert_eq!(Role::from_name("img"), Ok(Role::Image));
}

#[test]
fn current_and_semantic_attributes_are_registered() {
    let mut expected = CURRENT_ATTRS.to_vec();
    expected.extend(SEMANTIC_ATTRS);
    expected.extend(OVERLAY_ATTRS);
    assert_eq!(names_of(ATTR_KEYS), expected);
    for entry in ATTR_KEYS {
        assert_eq!(AttrKey::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
        assert_eq!(entry.value().descriptor(), entry);
    }
}

#[test]
fn data_and_semantic_attribute_keys_partition_the_registry() {
    let data = [
        "value",
        "checked",
        "disabled",
        "inert",
        "persistent",
        "id",
        "dir",
        "type",
        "name",
        "glyph",
        "mirror",
        "alt",
        "handle",
        "multiline",
        "rows",
        "placeholder",
        "password",
        "max-length",
        "tab-index",
        "access-key",
        "open",
        "side",
        "align",
        "offset",
        "align-offset",
        "collision",
        "collision-padding",
        "arrow-padding",
        "anchor-x",
        "anchor-y",
        "frame",
        "slide-from",
        "hit-transparent",
        "anchor-facts",
    ];
    let semantic = [
        "role",
        "label",
        "pressed",
        "highlighted",
        "indeterminate",
        "selected",
        "multi-selectable",
        "expanded",
        "read-only",
        "required",
        "invalid",
        "aria-disabled",
        "aria-hidden",
        "busy",
        "atomic",
        "has-popup",
        "current",
        "live",
        "auto-complete",
        "value-text",
        "pos-in-set",
        "set-size",
        "value-min",
        "value-max",
        "value-step",
        "level",
        "orientation",
        "labelled-by",
        "described-by",
        "error-message",
        "controls",
        "owns",
        "active-descendant",
        "anchor",
        "modal",
        "column-index",
        "column-count",
        "sort",
    ];
    for entry in ATTR_KEYS {
        let name = entry.name();
        let key = entry.value();
        assert_eq!(
            key.is_data(),
            data.contains(&name),
            "`{name}` data classification"
        );
        assert_eq!(
            key.is_semantic(),
            semantic.contains(&name),
            "`{name}` semantic classification"
        );
        assert_ne!(key.is_data(), key.is_semantic(), "`{name}` has one kind");
    }
}

#[test]
fn aria_attribute_aliases_resolve_to_their_typed_key() {
    assert_eq!(AttrKey::from_name("aria:label"), Ok(AttrKey::Label));
    assert_eq!(AttrKey::from_name("aria:pressed"), Ok(AttrKey::Pressed));
    assert_eq!(
        AttrKey::from_name("aria:disabled"),
        Ok(AttrKey::AriaDisabled)
    );
    assert_eq!(AttrKey::from_name("aria:hidden"), Ok(AttrKey::AriaHidden));
    assert_eq!(AttrKey::from_name("aria:haspopup"), Ok(AttrKey::HasPopup));
    assert_eq!(AttrKey::from_name("aria:current"), Ok(AttrKey::Current));
    assert_eq!(AttrKey::from_name("aria:live"), Ok(AttrKey::Live));
    assert_eq!(AttrKey::from_name("aria:atomic"), Ok(AttrKey::Atomic));
    assert_eq!(AttrKey::from_name("aria:busy"), Ok(AttrKey::Busy));
    assert_eq!(AttrKey::from_name("aria:checked"), Ok(AttrKey::Checked));
    assert_eq!(AttrKey::from_name("aria:expanded"), Ok(AttrKey::Expanded));
    assert_eq!(AttrKey::from_name("aria:modal"), Ok(AttrKey::Modal));
    assert_eq!(AttrKey::Label.name(), "label");
    assert_eq!(AttrKey::Pressed.name(), "pressed");
    assert!(AttrKey::from_name("aria:bogus").is_err());
    assert!(AttrKey::from_name("aria:").is_err());
}

#[test]
fn access_key_text_normalizes_to_one_character_and_matches_ascii_case_insensitively() {
    assert_eq!(access_key_character("s"), Some('s'));
    assert_eq!(access_key_character("  S "), Some('S'));
    assert_eq!(access_key_character(""), None);
    assert_eq!(access_key_character("   "), None);
    assert_eq!(access_key_character("save"), None);
    assert!(access_key_matches('S', 's'));
    assert!(access_key_matches('1', '1'));
    assert!(!access_key_matches('s', 't'));
    assert!(!access_key_matches('é', 'É'), "non-ASCII is exact");
}

#[test]
fn event_names_are_closed_and_round_trip() {
    assert_eq!(names_of(EVENT_KEYS), CURRENT_EVENTS);
    for entry in EVENT_KEYS {
        assert_eq!(EventKey::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
        assert_eq!(entry.value().descriptor(), entry);
        assert!(entry.aliases().is_empty());
    }
    assert!(EventKey::from_name("touchforcechange").is_err());
    assert!(
        EventKey::from_name("on:click").is_err(),
        "the `on:` prefix belongs to attribute syntax"
    );
}

#[test]
fn unknown_names_report_their_domain_and_text() {
    let cases = [
        (
            VocabularyKind::Intrinsic,
            Intrinsic::from_name("canvas").expect_err("unknown intrinsic"),
            "unknown intrinsic `canvas`",
        ),
        (
            VocabularyKind::Role,
            Role::from_name("marquee").expect_err("unknown role"),
            "unknown role `marquee`",
        ),
        (
            VocabularyKind::Attribute,
            AttrKey::from_name("tooltip").expect_err("unknown attribute"),
            "unknown attribute `tooltip`",
        ),
        (
            VocabularyKind::Event,
            EventKey::from_name("touchforcechange").expect_err("unknown event"),
            "unknown event `touchforcechange`",
        ),
        (
            VocabularyKind::PlacementSide,
            PlacementSide::from_name("middle").expect_err("unknown side"),
            "unknown placement side `middle`",
        ),
        (
            VocabularyKind::PlacementAlign,
            PlacementAlign::from_name("middle").expect_err("unknown align"),
            "unknown placement align `middle`",
        ),
        (
            VocabularyKind::CollisionPolicy,
            CollisionPolicy::from_name("slide").expect_err("unknown policy"),
            "unknown collision policy `slide`",
        ),
    ];
    for (kind, error, message) in cases {
        assert_eq!(error.kind(), kind);
        assert_eq!(error.to_string(), message);
        assert!(!error.name().is_empty());
    }
}

#[test]
fn lookup_is_case_sensitive_and_rejects_empty_names() {
    assert_eq!(Intrinsic::from_name("").expect_err("empty").name(), "");
    assert_eq!(Role::from_name("").expect_err("empty").name(), "");
    assert_eq!(AttrKey::from_name("").expect_err("empty").name(), "");
    assert_eq!(EventKey::from_name("").expect_err("empty").name(), "");
    assert!(Intrinsic::from_name("View").is_err());
    assert!(Role::from_name("Dialog").is_err());
    assert!(AttrKey::from_name("VALUE").is_err());
    assert!(EventKey::from_name("Click").is_err());
    assert!(PlacementSide::from_name("Bottom").is_err());
    assert!(PlacementAlign::from_name("Center").is_err());
}

#[test]
fn placement_vocabulary_round_trips_and_sides_flip() {
    for entry in PLACEMENT_SIDES {
        assert_eq!(PlacementSide::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
        assert_eq!(entry.value().opposite().opposite(), entry.value());
    }
    assert_eq!(
        PlacementSide::Start.resolve(crate::Direction::Ltr),
        PlacementSide::Left
    );
    assert_eq!(
        PlacementSide::Start.resolve(crate::Direction::Rtl),
        PlacementSide::Right
    );
    assert_eq!(
        PlacementSide::End.resolve(crate::Direction::Ltr),
        PlacementSide::Right
    );
    assert_eq!(
        PlacementSide::End.resolve(crate::Direction::Rtl),
        PlacementSide::Left
    );
    assert_eq!(
        PlacementSide::InlineStart.resolve(crate::Direction::Rtl),
        PlacementSide::Right
    );
    assert_eq!(
        PlacementSide::InlineEnd.resolve(crate::Direction::Rtl),
        PlacementSide::Left
    );
    assert!(PlacementSide::Start.is_logical());
    assert!(PlacementSide::InlineEnd.is_logical());
    assert!(!PlacementSide::Left.is_logical());
    for entry in PLACEMENT_ALIGNS {
        assert_eq!(PlacementAlign::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
    }
    for entry in COLLISION_POLICIES {
        assert_eq!(CollisionPolicy::from_name(entry.name()), Ok(entry.value()));
        assert_eq!(entry.value().name(), entry.name());
    }
    assert!(CollisionPolicy::default() == CollisionPolicy::Flip);
}

#[test]
fn registry_tables_have_unique_names_and_aliases() {
    assert_unique_names(&names_of_intrinsics_with_aliases());
    assert_unique_names(&entries_of(ROLES));
    assert_unique_names(&entries_of(ATTR_KEYS));
    assert_unique_names(&entries_of(EVENT_KEYS));
}

#[test]
fn registry_iteration_is_deterministic_and_non_empty() {
    let first = names_of(ROLES);
    let second = names_of(ROLES);
    assert_eq!(first, second);
    assert_eq!(INTRINSICS.len(), CURRENT_INTRINSICS.len());
    assert_eq!(ROLES.len(), REQUIRED_ROLES.len() + 2);
    assert_eq!(
        ATTR_KEYS.len(),
        CURRENT_ATTRS.len() + SEMANTIC_ATTRS.len() + OVERLAY_ATTRS.len()
    );
    assert_eq!(EVENT_KEYS.len(), CURRENT_EVENTS.len());
    assert!(!names_of(ATTR_KEYS).is_empty());
    assert!(!names_of(EVENT_KEYS).is_empty());
}

fn names_of_intrinsics() -> Vec<&'static str> {
    INTRINSICS.iter().map(|entry| entry.name()).collect()
}

fn names_of_intrinsics_with_aliases() -> Vec<(&'static str, &'static [&'static str])> {
    INTRINSICS
        .iter()
        .map(|entry| (entry.name(), entry.aliases()))
        .collect()
}

#[test]
fn modal_mode_parse_attr_handles_aliases_case_and_rejects_unknown() {
    assert_eq!(ModalMode::parse_attr("true"), Some(ModalMode::Full));
    assert_eq!(ModalMode::parse_attr("full"), Some(ModalMode::Full));
    assert_eq!(ModalMode::parse_attr(" FULL "), Some(ModalMode::Full));
    assert_eq!(
        ModalMode::parse_attr("trap-focus"),
        Some(ModalMode::TrapFocus)
    );
    assert_eq!(
        ModalMode::parse_attr("Trap-Focus"),
        Some(ModalMode::TrapFocus)
    );
    assert_eq!(ModalMode::parse_attr("pointer"), Some(ModalMode::Pointer));
    assert_eq!(ModalMode::parse_attr(" POINTER "), Some(ModalMode::Pointer));
    assert_eq!(ModalMode::parse_attr("false"), Some(ModalMode::None));
    assert_eq!(ModalMode::parse_attr("none"), Some(ModalMode::None));
    assert_eq!(ModalMode::parse_attr("NONE"), Some(ModalMode::None));
    assert_eq!(ModalMode::parse_attr(""), None);
    assert_eq!(ModalMode::parse_attr("bogus"), None);
}
