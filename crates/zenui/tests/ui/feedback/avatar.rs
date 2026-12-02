//! `Avatar` 的首字母回退、图像叶、图标回退、尺寸与名称。

use zenui::prelude::*;
use zenui::style::ObjectFit;
use zenui::style::token::{SpacingToken, TokenId};
use zenui::ui::{Avatar, AvatarFit, AvatarOptions, AvatarSize};

use super::support::{children, direct_text, element, snapshot, style};

#[test]
fn an_avatar_without_an_image_derives_initials_and_publishes_an_image_name() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <Avatar
                    name="Ada Lovelace"
                    options={AvatarOptions::default().size(AvatarSize::Large)}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let avatar = element(&presenting, "Ada Lovelace");
    assert_eq!(avatar.semantics().role(), Some(Role::Image));
    assert_eq!(avatar.label(), Some("Ada Lovelace"));
    assert!(
        children(avatar).is_empty(),
        "initials are a direct text leaf, not a nested element"
    );
    assert_eq!(direct_text(avatar).as_deref(), Some("AL"));
    assert_eq!(
        style(avatar, Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(SpacingToken::Step10))),
        "large avatars are 40 points"
    );
    assert_eq!(
        style(avatar, Property::FontSize),
        Some(StyleValue::Token(TokenId::FontSize(
            zenui::style::token::FontSizeToken::Base
        )))
    );
}

#[test]
fn an_image_avatar_composes_a_decorative_image_leaf_with_its_fit() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <Avatar
                    name="Grace"
                    options={AvatarOptions::default()
                        .image("grace-avatar")
                        .fit(AvatarFit::Contain)}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let avatar = element(&presenting, "Grace");
    let image = children(avatar);
    assert_eq!(image.len(), 1);
    assert_eq!(image[0].tag(), "image");
    assert_eq!(
        image[0].attr("name").and_then(|attr| attr.as_text()),
        Some("grace-avatar"),
        "the component publishes the registry name and decodes nothing"
    );
    assert_eq!(image[0].label(), None, "the container owns the name");
    assert_eq!(
        style(image[0], Property::ObjectFit),
        Some(StyleValue::ObjectFit(ObjectFit::Contain))
    );
}

#[test]
fn an_explicit_icon_fallback_replaces_initials() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <Avatar
                    name="Team"
                    options={AvatarOptions::default().fallback_icon("eye")}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let avatar = element(&presenting, "Team");
    let fallbacks = children(avatar);
    assert_eq!(fallbacks.len(), 1);
    assert_eq!(fallbacks[0].tag(), "icon");
    assert_eq!(
        fallbacks[0].attr("name").and_then(|attr| attr.as_text()),
        Some("eye")
    );
    assert_eq!(
        fallbacks[0].label(),
        None,
        "the fallback icon is decorative"
    );
}

#[test]
fn an_empty_name_or_empty_image_key_is_rejected() {
    let mut runtime = Runtime::new();
    let error = runtime
        .mount(|| {
            view! { <Avatar name="  " options={AvatarOptions::default()} /> }
        })
        .expect_err("an unnamed avatar is not an image");
    assert!(
        matches!(error, MountError::Component("Avatar")),
        "{error:?}"
    );

    let mut runtime = Runtime::new();
    let error = runtime
        .mount(|| {
            view! {
                <Avatar name="Grace" options={AvatarOptions::default().image(" ")} />
            }
        })
        .expect_err("an empty image key is not a scene key");
    assert!(
        matches!(error, MountError::Component("Avatar")),
        "{error:?}"
    );
}
