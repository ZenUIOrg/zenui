//! 字段语义在公共测试宿主上的关系与 UIA 投影。
//!
//! 用例只经 facade 的 `zenui::ui::behavior::field` 构造字段目标，用普通
//! intrinsic 绑定同一组语义；辅助功能树由测试宿主从已提交快照与场景派生。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotAttr};
use zenui::ui::behavior::field::{Field, FieldTargets};
use zenui::{WindowSpec, view};
use zenui_render::LiveRegion;
use zenui_test::TestApp;

fn id_of(snapshot: &PresentationSnapshot, id: &str) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.attr("id").and_then(SnapshotAttr::as_text) == Some(id))
        .unwrap_or_else(|| panic!("committed node `{id}`"))
        .id()
}

#[test]
fn a_field_projects_relations_and_form_properties_into_the_accessibility_tree() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_cx| {
            // 字段行为不写属性：适配器把它的目标与状态投影成下面的语义绑定。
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
            .expect("distinct field targets")
            .required(true)
            .invalid(true);
            let initial = field.initial_state();
            view! {
                <view>
                    <text ref={label} id="email-label">"Email address"</text>
                    <text ref={description} id="email-description">"We never share it."</text>
                    <text-input
                        ref={control}
                        id="email-control"
                        labelled-by={label}
                        described-by={description}
                        required={once(initial.required())}
                        invalid={once(initial.is_invalid())}
                    />
                    <text ref={error} id="email-error" role="alert">"Enter an email address"</text>
                    <text-input id="readonly-control" read-only={true} />
                    <button id="disabled-control" disabled={true}>"Disabled"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let (control, label, description, error, readonly, disabled) = {
        let snapshot = win.snapshot().expect("snapshot");
        let control = id_of(&snapshot, "email-control");
        let semantics = snapshot.node(control).expect("control").semantics();
        let relations = semantics.relations().expect("relations");
        assert_eq!(
            relations.labelled_by(),
            Some(id_of(&snapshot, "email-label"))
        );
        assert_eq!(
            relations.described_by(),
            Some(id_of(&snapshot, "email-description"))
        );
        (
            control,
            id_of(&snapshot, "email-label"),
            id_of(&snapshot, "email-description"),
            id_of(&snapshot, "email-error"),
            id_of(&snapshot, "readonly-control"),
            id_of(&snapshot, "disabled-control"),
        )
    };
    assert_ne!(label, description);

    let a11y = win.a11y().expect("accessibility tree");
    let control = a11y.node(control).expect("control node");
    assert_eq!(
        control.name(),
        "Email address",
        "the labelled-by target supplies the UIA name"
    );
    assert_eq!(
        control.help_text(),
        Some("We never share it."),
        "the described-by target supplies UIA HelpText"
    );
    assert!(control.required(), "required maps to IsRequiredForForm");
    assert_eq!(
        control.invalid(),
        Some(true),
        "invalid maps to IsDataValidForForm= false"
    );

    let error = a11y.node(error).expect("error node");
    assert_eq!(
        error.live_region(),
        Some(LiveRegion::Assertive),
        "a field error announces through the alert live region"
    );
    assert_eq!(error.live_text(), Some("Enter an email address"));

    let readonly = a11y.node(readonly).expect("readonly node");
    assert!(readonly.is_read_only());
    assert_eq!(
        readonly.invalid(),
        None,
        "read-only is not invalid by itself"
    );

    assert!(
        !a11y.node(disabled).expect("disabled node").enabled(),
        "disabled controls are not enabled"
    );
}
