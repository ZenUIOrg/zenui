//! 字段关系目标在已提交快照里的解析与失效。

#![allow(unused_braces)]

use zenui_behavior::field::{Field, FieldConfigError, FieldPart, FieldTargets};
use zenui_macro::view;
use zenui_presentation::{PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotState};
use zenui_runtime::{Runtime, element_ref, signal};
use zenui_style::vocabulary::{AttrKey, Role};

fn element_by_id<'a>(snapshot: &'a PresentationSnapshot, id: &str) -> &'a SnapshotElement {
    snapshot
        .elements()
        .find(|element| element.attr("id").and_then(SnapshotAttr::as_text) == Some(id))
        .unwrap_or_else(|| panic!("committed node `{id}`"))
}

#[test]
fn field_relations_resolve_to_committed_node_ids() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let control = element_ref();
            let label = element_ref();
            let description = element_ref();
            let error = element_ref();
            let field = Field::new(
                control,
                FieldTargets::new()
                    .label(label)
                    .description(description)
                    .error(error),
            )
            .expect("distinct targets");

            let relations: Vec<_> = field
                .targets()
                .relations()
                .map(|(key, target)| (key, *target))
                .collect();
            assert_eq!(
                relations,
                vec![
                    (AttrKey::LabelledBy, label),
                    (AttrKey::DescribedBy, description)
                ],
                "the projection matches the configured roles"
            );
            assert_eq!(*field.control(), control);
            assert_eq!(field.targets().error_target(), Some(&error));

            view! {
                root = ::zenui_runtime;
                <view>
                    <text ref={label} id="email-label">"Email address"</text>
                    <view ref={description} id="email-description">
                        <text>"We never share it."</text>
                    </view>
                    <text-input
                        ref={control}
                        id="email-control"
                        labelled-by={label}
                        described-by={description}
                        required={true}
                        invalid={true}
                    />
                    <text ref={error} id="email-error" role="alert">"Enter an email address"</text>
                </view>
            }
        })
        .expect("mount");

    let snapshot = runtime.presentation().expect("snapshot");
    let control = element_by_id(&snapshot, "email-control");
    let label = element_by_id(&snapshot, "email-label");
    let description = element_by_id(&snapshot, "email-description");
    let error = element_by_id(&snapshot, "email-error");

    let semantics = control.semantics();
    let relations = semantics.relations().expect("relations");
    assert_eq!(relations.labelled_by(), Some(label.id()));
    assert_eq!(relations.described_by(), Some(description.id()));
    assert_eq!(semantics.state(SnapshotState::Required), Some(true));
    assert_eq!(semantics.state(SnapshotState::Invalid), Some(true));
    assert_eq!(error.semantics().role(), Some(Role::Alert));

    let ids = [control.id(), label.id(), description.id(), error.id()];
    for (index, left) in ids.iter().enumerate() {
        for right in &ids[index + 1..] {
            assert_ne!(left, right, "each field role commits a distinct NodeId");
        }
    }
}

#[test]
fn unbound_targets_publish_no_relation_and_still_mount() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let label = element_ref();
            view! {
                root = ::zenui_runtime;
                <view>
                    <text-input id="control" labelled-by={label} />
                </view>
            }
        })
        .expect("an unbound relation target is allowed to mount");

    let snapshot = runtime.presentation().expect("snapshot");
    let control = element_by_id(&snapshot, "control");
    assert_eq!(
        control
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by()),
        None,
        "an unbound target publishes no relation instead of falling back"
    );
}

#[test]
fn rebinding_a_target_after_remount_updates_the_relation_identity() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let label = element_ref();
            let shown = signal(true);
            view! {
                root = ::zenui_runtime;
                <view>
                    <Show when={shown}>
                        <text ref={label} id="live-label">"Live"</text>
                    </Show>
                    <text-input id="control" labelled-by={label} />
                    <button aria:label="toggle" on:click={move || shown.set(!shown.get())}>
                        "Toggle"
                    </button>
                </view>
            }
        })
        .expect("mount");

    let first = {
        let snapshot = runtime.presentation().expect("snapshot");
        element_by_id(&snapshot, "live-label").id()
    };
    let relation = |runtime: &Runtime| {
        let snapshot = runtime.presentation().expect("snapshot");
        element_by_id(&snapshot, "control")
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by())
    };
    assert_eq!(relation(&runtime), Some(first));

    runtime.click_label("toggle").expect("hide the label");
    assert_eq!(
        relation(&runtime),
        None,
        "an unmounted target is not published"
    );

    runtime.click_label("toggle").expect("show the label");
    let second = {
        let snapshot = runtime.presentation().expect("snapshot");
        element_by_id(&snapshot, "live-label").id()
    };
    assert_ne!(first, second, "remounting commits a new node identity");
    assert_eq!(
        relation(&runtime),
        Some(second),
        "the relation follows the current binding, not the old node"
    );
}

#[test]
fn duplicate_roles_are_rejected_with_real_element_refs() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let control = element_ref();
            let error = Field::new(control, FieldTargets::new().label(control))
                .expect_err("the control cannot also be the label");
            assert_eq!(
                error,
                FieldConfigError::DuplicateTarget {
                    first: FieldPart::Control,
                    second: FieldPart::Label,
                }
            );
            view! {
                root = ::zenui_runtime;
                <view><text>"duplicate"</text></view>
            }
        })
        .expect("mount");
}
