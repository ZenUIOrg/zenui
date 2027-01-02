//! `zenui::shadcn` 结构与分组原语（`Empty`、`Item`、`Marker`、`AspectRatio`、
//! `ButtonGroup`）经公开 facade 路径的契约测试。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::shadcn::{
    AspectRatio, Button, ButtonGroup, ButtonGroupOrientation, ButtonGroupSeparator,
    ButtonGroupText, Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia,
    EmptyMediaVariant, EmptyTitle, Item, ItemActions, ItemContent, ItemDescription, ItemFooter,
    ItemGroup, ItemHeader, ItemMedia, ItemMediaVariant, ItemSeparator, ItemSize, ItemTitle,
    ItemVariant, Marker, MarkerContent, MarkerIcon, MarkerVariant, button_group_variants_part,
    item_variants_part, marker_variants_part,
};
use zenui::ui::SeparatorOrientation;

use super::support::{element, snapshot};

fn attr_text<'a>(el: &'a SnapshotElement, name: &str) -> Option<&'a str> {
    el.attr(name).and_then(SnapshotAttr::as_text)
}

#[test]
fn empty_publishes_all_six_slots_and_media_variants() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Empty aria:label="EmptyRoot" class="border">
                    <EmptyHeader aria:label="EmptyHdr">
                        <EmptyMedia aria:label="EmptyIconMedia" variant={EmptyMediaVariant::Icon}>
                            <icon glyph={zenui::icons::FOLDER} />
                        </EmptyMedia>
                        <EmptyMedia aria:label="EmptyDefMedia" variant={EmptyMediaVariant::Default}>
                            <icon glyph={zenui::icons::CLOUD} />
                        </EmptyMedia>
                        <EmptyTitle aria:label="EmptyT">"No Items"</EmptyTitle>
                        <EmptyDescription aria:label="EmptyD">"Create one to begin."</EmptyDescription>
                    </EmptyHeader>
                    <EmptyContent aria:label="EmptyAct">
                        <Button>"Create"</Button>
                    </EmptyContent>
                </Empty>
            }
        })
        .expect("mount Empty");

    let snap = snapshot(&runtime);
    for (label, slot) in [
        ("EmptyRoot", "empty"),
        ("EmptyHdr", "empty-header"),
        ("EmptyIconMedia", "empty-icon"),
        ("EmptyDefMedia", "empty-icon"),
        ("EmptyT", "empty-title"),
        ("EmptyD", "empty-description"),
        ("EmptyAct", "empty-content"),
    ] {
        assert_eq!(attr_text(element(&snap, label), "data-slot"), Some(slot));
    }
    assert_eq!(
        attr_text(element(&snap, "EmptyIconMedia"), "data-variant"),
        Some("icon")
    );
    assert_eq!(
        attr_text(element(&snap, "EmptyDefMedia"), "data-variant"),
        Some("default")
    );
}

#[test]
fn item_publishes_all_ten_slots_variants_sizes_list_role_and_polymorphic_link() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let clicks = Rc::new(Cell::new(0u32));
    let clicks_a = Rc::clone(&clicks);
    let clicks_b = Rc::clone(&clicks);
    runtime
        .mount(move || {
            let clicks_a = Rc::clone(&clicks_a);
            let clicks_b = Rc::clone(&clicks_b);
            view! {
                <ItemGroup aria:label="IGroup">
                    <Item aria:label="IRow1" variant={ItemVariant::Outline} size={ItemSize::Default}>
                        <ItemHeader aria:label="IHdr">"Header"</ItemHeader>
                        <ItemMedia aria:label="IMediaIcon" variant={ItemMediaVariant::Icon}>
                            <icon glyph={zenui::icons::SHIELD} />
                        </ItemMedia>
                        <ItemContent aria:label="IContent">
                            <ItemTitle aria:label="ITitle">"Security"</ItemTitle>
                            <ItemDescription aria:label="IDesc">"2FA enabled."</ItemDescription>
                        </ItemContent>
                        <ItemActions aria:label="IAct">
                            <Button>"Manage"</Button>
                        </ItemActions>
                        <ItemFooter aria:label="IFtr">"Footer"</ItemFooter>
                    </Item>
                    <ItemSeparator aria:label="ISep" />
                    <Item
                        aria:label="IPolyLink"
                        variant={ItemVariant::Muted}
                        size={ItemSize::Xs}
                        on:click={move || clicks_a.set(clicks_a.get() + 1)}
                        render={|part| view! { <view role="link" tab-index={0} part={part} /> }}
                    >
                        <ItemMedia aria:label="IMediaImg" variant={ItemMediaVariant::Image}>
                            <image name="avatar" />
                        </ItemMedia>
                        <ItemContent>
                            <ItemTitle>"Clickable Row"</ItemTitle>
                        </ItemContent>
                    </Item>
                    <view
                        aria:label="IDirectPart"
                        role="link"
                        tab-index={0}
                        part={item_variants_part(ItemVariant::Default, ItemSize::Sm)}
                        on:click={move || clicks_b.set(clicks_b.get() + 1)}
                    >
                        "Direct Item"
                    </view>
                </ItemGroup>
            }
        })
        .expect("mount Item family");

    let snap = snapshot(&runtime);
    let group = element(&snap, "IGroup");
    assert_eq!(group.semantics().role(), Some(Role::List));
    assert_eq!(attr_text(group, "data-slot"), Some("item-group"));

    for (label, slot) in [
        ("IRow1", "item"),
        ("IHdr", "item-header"),
        ("IMediaIcon", "item-media"),
        ("IContent", "item-content"),
        ("ITitle", "item-title"),
        ("IDesc", "item-description"),
        ("IAct", "item-actions"),
        ("IFtr", "item-footer"),
        ("ISep", "item-separator"),
        ("IPolyLink", "item"),
        ("IMediaImg", "item-media"),
        ("IDirectPart", "item"),
    ] {
        assert_eq!(attr_text(element(&snap, label), "data-slot"), Some(slot));
    }

    assert_eq!(
        attr_text(element(&snap, "IRow1"), "data-variant"),
        Some("outline")
    );
    assert_eq!(
        attr_text(element(&snap, "IRow1"), "data-size"),
        Some("default")
    );
    assert_eq!(
        attr_text(element(&snap, "IMediaIcon"), "data-variant"),
        Some("icon")
    );
    assert_eq!(
        attr_text(element(&snap, "IMediaImg"), "data-variant"),
        Some("image")
    );
    assert_eq!(
        element(&snap, "ISep").semantics().role(),
        Some(Role::Separator)
    );
    assert_eq!(
        element(&snap, "ISep").semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(
        element(&snap, "IPolyLink").semantics().role(),
        Some(Role::Link)
    );
    assert_eq!(
        attr_text(element(&snap, "IDirectPart"), "data-size"),
        Some("sm")
    );

    runtime
        .click_label("IPolyLink")
        .expect("click poly link item");
    runtime
        .click_label("IDirectPart")
        .expect("click direct part item");
    assert_eq!(clicks.get(), 2);
}

#[test]
fn marker_aspect_ratio_and_button_group_publish_contracts_and_reject_invalid_ratio() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-col gap-3">
                    <Marker aria:label="MDef" variant={MarkerVariant::Default}>
                        <MarkerIcon aria:label="MIcon"><icon glyph={zenui::icons::STAR} /></MarkerIcon>
                        <MarkerContent aria:label="MContent">"Default marker"</MarkerContent>
                    </Marker>
                    <Marker aria:label="MSep" variant={MarkerVariant::Separator}>
                        <MarkerContent>"Or continue with"</MarkerContent>
                    </Marker>
                    <view aria:label="MDirect" part={marker_variants_part(MarkerVariant::Border)}>
                        "Bordered"
                    </view>

                    <AspectRatio aria:label="ArDefault" class="w-40" />
                    <AspectRatio aria:label="Ar16x9" ratio={16.0 / 9.0} class="w-80" />

                    <ButtonGroup aria:label="BgHoriz">
                        <ButtonGroupText aria:label="BgText">"https://"</ButtonGroupText>
                        <Button>"Go"</Button>
                        <ButtonGroupSeparator aria:label="BgSep" />
                        <Button>"More"</Button>
                    </ButtonGroup>
                    <ButtonGroup aria:label="BgVert" orientation={ButtonGroupOrientation::Vertical}>
                        <Button>"Up"</Button>
                        <ButtonGroupSeparator
                            aria:label="BgSepDecor"
                            orientation={SeparatorOrientation::Horizontal}
                            decorative={true}
                        />
                        <Button>"Down"</Button>
                    </ButtonGroup>
                    <view aria:label="BgDirect" part={button_group_variants_part(ButtonGroupOrientation::Horizontal)} />
                </view>
            }
        })
        .expect("mount marker, aspect ratio, and button group");

    let snap = snapshot(&runtime);
    assert_eq!(
        attr_text(element(&snap, "MDef"), "data-slot"),
        Some("marker")
    );
    assert_eq!(
        attr_text(element(&snap, "MDef"), "data-variant"),
        Some("default")
    );
    assert_eq!(
        attr_text(element(&snap, "MSep"), "data-variant"),
        Some("separator")
    );
    assert_eq!(
        attr_text(element(&snap, "MDirect"), "data-variant"),
        Some("border")
    );
    assert_eq!(
        element(&snap, "MIcon")
            .semantics()
            .state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(
        attr_text(element(&snap, "MContent"), "data-slot"),
        Some("marker-content")
    );

    assert_eq!(
        attr_text(element(&snap, "ArDefault"), "data-slot"),
        Some("aspect-ratio")
    );
    assert_eq!(
        attr_text(element(&snap, "Ar16x9"), "data-slot"),
        Some("aspect-ratio")
    );

    let bg_h = element(&snap, "BgHoriz");
    assert_eq!(bg_h.semantics().role(), Some(Role::Group));
    assert_eq!(attr_text(bg_h, "data-slot"), Some("button-group"));
    assert_eq!(attr_text(bg_h, "data-orientation"), Some("horizontal"));
    assert_eq!(
        attr_text(element(&snap, "BgText"), "data-slot"),
        Some("button-group-text")
    );
    let bg_sep = element(&snap, "BgSep");
    assert_eq!(
        attr_text(bg_sep, "data-slot"),
        Some("button-group-separator")
    );
    assert_eq!(bg_sep.semantics().role(), Some(Role::Separator));
    assert_eq!(
        bg_sep.semantics().orientation(),
        Some(SnapshotOrientation::Vertical),
        "ButtonGroupSeparator defaults to vertical orientation"
    );
    assert_eq!(
        element(&snap, "BgSepDecor").semantics().role(),
        Some(Role::Spacer)
    );
    assert_eq!(
        attr_text(element(&snap, "BgVert"), "data-orientation"),
        Some("vertical")
    );
    assert_eq!(
        element(&snap, "BgDirect").semantics().role(),
        Some(Role::Group)
    );

    // AspectRatio 非法比例必须在挂载期显式报错。
    for bad_ratio in [0.0, -1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut rt = Runtime::with_clock(FakeClock::new());
        let err = rt
            .mount(move || view! { <AspectRatio ratio={bad_ratio} /> })
            .expect_err("non-positive or non-finite ratio must fail");
        assert!(
            matches!(err, MountError::Component("AspectRatio")),
            "ratio={bad_ratio} -> {err:?}"
        );
    }
}
