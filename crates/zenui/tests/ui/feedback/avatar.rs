//! `Avatar` 的无样式部件原语（`zenui::ui`）与 nova 6 部件皮肤家族（`zenui::shadcn`）。

use zenui::prelude::*;
use zenui::shadcn::{
    Avatar as ShadcnAvatar, AvatarBadge, AvatarFallback as ShadcnAvatarFallback, AvatarGroup,
    AvatarGroupCount, AvatarImage as ShadcnAvatarImage, AvatarSize,
};
use zenui::style::cascade::DisplayVal;
use zenui::ui::{
    Avatar as UiAvatar, AvatarContext, AvatarFallback as UiAvatarFallback,
    AvatarImage as UiAvatarImage, AvatarLoadingStatus, avatar_initials,
};

use super::support::{children, direct_text, element, resolved, snapshot, width};

fn attr_text<'a>(el: &'a SnapshotElement, name: &str) -> Option<&'a str> {
    el.attr(name).and_then(SnapshotAttr::as_text)
}

#[test]
fn unstyled_avatar_switches_between_loading_loaded_error_and_loaded_with_zero_visual_styles() {
    #[component]
    fn ReactiveAvatar() -> MountResult<MountPlan> {
        let status = signal(AvatarLoadingStatus::Loading);
        view! {
            <view>
                <UiAvatar aria:label="UiRoot" status={status}>
                    <UiAvatarImage src="grace-avatar" alt="Grace Hopper" status={status} />
                    <UiAvatarFallback aria:label="UiFallback" status={status}>
                        {once(avatar_initials("Grace Hopper"))}
                    </UiAvatarFallback>
                </UiAvatar>
                <button aria:label="mark-loaded" on:click={move || status.set(AvatarLoadingStatus::Loaded)}>"loaded"</button>
                <button aria:label="mark-error" on:click={move || status.set(AvatarLoadingStatus::Error)}>"error"</button>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <ReactiveAvatar /> })
        .expect("mount reactive avatar");

    // 初始 Loading：图像隐藏且 aria-hidden="true"，回退可见显示 "GH"，根零视觉样式。
    let snap = snapshot(&runtime);
    let root = element(&snap, "UiRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("loading"));
    let root_style = resolved(root);
    assert_eq!(
        root_style.paint.background_color.alpha(),
        0,
        "unstyled ui::Avatar root must carry zero visual background"
    );
    assert_eq!(
        root_style.layout.border_width.top.to_f64_px(),
        0.0,
        "unstyled ui::Avatar root must carry zero border"
    );
    let kids = children(root);
    assert_eq!(kids.len(), 2);
    let img = kids[0];
    let fb = kids[1];
    assert_eq!(img.tag(), "image");
    assert_eq!(
        attr_text(img, "name"),
        Some(""),
        "non-Loaded AvatarImage withholds registry key so Scene does not fail with UnknownImage before load"
    );
    assert_eq!(img.label(), Some("Grace Hopper"));
    assert_eq!(img.semantics().state(SnapshotState::AriaHidden), Some(true));
    assert_eq!(resolved(img).layout.display, DisplayVal::None);
    assert_eq!(fb.semantics().state(SnapshotState::AriaHidden), Some(false));
    assert_ne!(resolved(fb).layout.display, DisplayVal::None);
    assert_eq!(direct_text(fb).as_deref(), Some("GH"));

    // 切到 Loaded：图像显露且非 aria-hidden，回退隐藏且 aria-hidden="true"。
    runtime.click_label("mark-loaded").expect("mark loaded");
    let snap = snapshot(&runtime);
    let root = element(&snap, "UiRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("loaded"));
    let kids = children(root);
    assert_eq!(attr_text(kids[0], "name"), Some("grace-avatar"));
    assert_eq!(
        kids[0].semantics().state(SnapshotState::AriaHidden),
        Some(false)
    );
    assert_ne!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_eq!(
        kids[1].semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(resolved(kids[1]).layout.display, DisplayVal::None);

    // 切到 Error：重新隐藏图像、恢复回退。
    runtime.click_label("mark-error").expect("mark error");
    let snap = snapshot(&runtime);
    let root = element(&snap, "UiRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("error"));
    let kids = children(root);
    assert_eq!(
        kids[0].semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_eq!(
        kids[1].semantics().state(SnapshotState::AriaHidden),
        Some(false)
    );
    assert_ne!(resolved(kids[1]).layout.display, DisplayVal::None);

    // 再次恢复 Loaded：稳定节点复用允许任意次数来回切换。
    runtime.click_label("mark-loaded").expect("recover loaded");
    let snap = snapshot(&runtime);
    let root = element(&snap, "UiRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("loaded"));
    let kids = children(root);
    assert_eq!(attr_text(kids[0], "name"), Some("grace-avatar"));
    assert_eq!(
        kids[0].semantics().state(SnapshotState::AriaHidden),
        Some(false)
    );
    assert_ne!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_eq!(resolved(kids[1]).layout.display, DisplayVal::None);
}

#[test]
fn shadcn_avatar_six_part_family_publishes_slots_sizes_badge_and_group() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <AvatarGroup aria:label="TeamGroup">
                    <ShadcnAvatar aria:label="AvSm" size={AvatarSize::Sm}>
                        <ShadcnAvatarImage src="ada" alt="Ada" />
                        <ShadcnAvatarFallback>"AL"</ShadcnAvatarFallback>
                        <AvatarBadge aria:label="BadgeSm" />
                    </ShadcnAvatar>
                    <ShadcnAvatar aria:label="AvDef" size={AvatarSize::Default}>
                        <ShadcnAvatarImage src="grace" alt="Grace" />
                        <ShadcnAvatarFallback>"GH"</ShadcnAvatarFallback>
                    </ShadcnAvatar>
                    <ShadcnAvatar aria:label="AvLg" size={AvatarSize::Lg}>
                        <ShadcnAvatarFallback status={AvatarLoadingStatus::Error}>"LT"</ShadcnAvatarFallback>
                    </ShadcnAvatar>
                    <AvatarGroupCount aria:label="GroupMore">"+5"</AvatarGroupCount>
                </AvatarGroup>
            }
        })
        .expect("mount shadcn avatar group");

    let snap = snapshot(&runtime);
    assert_eq!(
        attr_text(element(&snap, "TeamGroup"), "data-slot"),
        Some("avatar-group")
    );
    assert_eq!(
        attr_text(element(&snap, "GroupMore"), "data-slot"),
        Some("avatar-group-count")
    );
    assert_eq!(
        attr_text(element(&snap, "BadgeSm"), "data-slot"),
        Some("avatar-badge")
    );

    for (label, expected_size, expected_px) in [
        ("AvSm", "sm", 24.0),
        ("AvDef", "default", 32.0),
        ("AvLg", "lg", 40.0),
    ] {
        let av = element(&snap, label);
        assert_eq!(attr_text(av, "data-slot"), Some("avatar"));
        assert_eq!(attr_text(av, "data-size"), Some(expected_size));
        assert_eq!(width(av), Some(px(expected_px)));
    }
}

#[test]
fn avatar_read_erased_source_and_fnonce_render_track_all_four_states() {
    struct NonCloneToken(&'static str);

    #[component]
    fn ReadDrivenAvatar() -> MountResult<MountPlan> {
        let status_sig = signal(AvatarLoadingStatus::Idle);
        let read_status: Read<AvatarLoadingStatus> = Read::from(status_sig);
        let ctx = AvatarContext::new(read_status);
        let img_ctx = ctx.clone();
        let fb_ctx = ctx.clone();
        let img_tok = NonCloneToken("img-once");
        let fb_tok = NonCloneToken("fb-once");
        view! {
            <view>
                <UiAvatar aria:label="ReadRoot" status={ctx}>
                    <UiAvatarImage
                        src="read-ada"
                        alt="Read Ada"
                        status={img_ctx}
                        render={move |part| {
                            let tag = img_tok.0;
                            view! { <image data:once-tag={tag} part={part} /> }
                        }}
                    />
                    <UiAvatarFallback
                        aria:label="ReadFb"
                        status={fb_ctx}
                        render={move |part| {
                            let tag = fb_tok.0;
                            view! { <view data:once-tag={tag} part={part} /> }
                        }}
                    >
                        "RA"
                    </UiAvatarFallback>
                </UiAvatar>
                <button aria:label="to-loading" on:click={move || status_sig.set(AvatarLoadingStatus::Loading)}>"loading"</button>
                <button aria:label="to-loaded" on:click={move || status_sig.set(AvatarLoadingStatus::Loaded)}>"loaded"</button>
                <button aria:label="to-error" on:click={move || status_sig.set(AvatarLoadingStatus::Error)}>"error"</button>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <ReadDrivenAvatar /> })
        .expect("mount read-driven avatar");

    let snap = snapshot(&runtime);
    let root = element(&snap, "ReadRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("idle"));
    let kids = children(root);
    assert_eq!(attr_text(kids[0], "data-once-tag"), Some("img-once"));
    assert_eq!(attr_text(kids[1], "data-once-tag"), Some("fb-once"));
    assert_eq!(attr_text(kids[0], "name"), Some(""));
    assert_eq!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_ne!(resolved(kids[1]).layout.display, DisplayVal::None);

    runtime.click_label("to-loading").expect("loading");
    assert_eq!(
        attr_text(
            element(&snapshot(&runtime), "ReadRoot"),
            "data-loading-status"
        ),
        Some("loading")
    );

    runtime.click_label("to-loaded").expect("loaded");
    let snap = snapshot(&runtime);
    let root = element(&snap, "ReadRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("loaded"));
    let kids = children(root);
    assert_eq!(attr_text(kids[0], "name"), Some("read-ada"));
    assert_eq!(
        kids[0].semantics().state(SnapshotState::AriaHidden),
        Some(false)
    );
    assert_ne!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_eq!(
        kids[1].semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(resolved(kids[1]).layout.display, DisplayVal::None);

    runtime.click_label("to-error").expect("error");
    let snap = snapshot(&runtime);
    let root = element(&snap, "ReadRoot");
    assert_eq!(attr_text(root, "data-loading-status"), Some("error"));
    let kids = children(root);
    assert_eq!(attr_text(kids[0], "name"), Some(""));
    assert_eq!(resolved(kids[0]).layout.display, DisplayVal::None);
    assert_ne!(resolved(kids[1]).layout.display, DisplayVal::None);

    runtime.click_label("to-loaded").expect("loaded again");
    let snap = snapshot(&runtime);
    let kids = children(element(&snap, "ReadRoot"));
    assert_eq!(attr_text(kids[0], "name"), Some("read-ada"));
    assert_ne!(resolved(kids[0]).layout.display, DisplayVal::None);
}

#[test]
fn avatar_image_rejects_blank_src_and_initials_handles_cjk_and_latin() {
    assert_eq!(avatar_initials("Ada Lovelace"), "AL");
    assert_eq!(avatar_initials("Grace"), "G");
    assert_eq!(avatar_initials("林徽因"), "林");
    assert_eq!(avatar_initials("张 伟"), "张伟");
    assert_eq!(avatar_initials("ß"), "SS");
    assert_eq!(avatar_initials("a ß"), "AS");
    assert_eq!(avatar_initials("   "), "");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let err = runtime
        .mount(|| view! { <UiAvatarImage src="   " /> })
        .expect_err("blank src must be rejected");
    assert!(
        matches!(err, MountError::Component("AvatarImage")),
        "{err:?}"
    );
}
