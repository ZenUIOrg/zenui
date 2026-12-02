//! 字段状态机与表单合成的单元测试。

use crate::kernel::{BehaviorHost, BehaviorKey, FakeClock};

use super::{
    EnterPolicy, Field, FieldCommand, FieldConfigError, FieldEvent, FieldPart, FieldPoliteness,
    FieldState, FieldTargets, FieldValueState, FormEntry, FormEvent, FormModel, FormOutcome,
};

type Host = BehaviorHost<FieldCommand<&'static str>, FakeClock>;
type Key = BehaviorKey<Field<&'static str>>;

fn start(host: &mut Host, field: Field<&'static str>) -> Key {
    host.start(field).expect("start field")
}

fn dispatch(host: &mut Host, key: &Key, event: FieldEvent) -> Vec<FieldCommand<&'static str>> {
    let report = host.dispatch(key, event);
    assert!(!report.is_stale(), "field key is stale: {event:?}");
    report.into_commands()
}

fn state(host: &Host, key: &Key) -> FieldState {
    *host.state(key).expect("field state")
}

fn announce(target: &'static str, politeness: FieldPoliteness) -> FieldCommand<&'static str> {
    FieldCommand::Announce { target, politeness }
}

#[test]
fn duplicate_targets_are_rejected_per_role_pair() {
    let cases = [
        (
            FieldTargets::new().label("shared"),
            FieldConfigError::DuplicateTarget {
                first: FieldPart::Control,
                second: FieldPart::Label,
            },
        ),
        (
            FieldTargets::new().error("shared"),
            FieldConfigError::DuplicateTarget {
                first: FieldPart::Control,
                second: FieldPart::Error,
            },
        ),
        (
            FieldTargets::new().label("label").description("label"),
            FieldConfigError::DuplicateTarget {
                first: FieldPart::Label,
                second: FieldPart::Description,
            },
        ),
        (
            FieldTargets::new().description("caption").error("caption"),
            FieldConfigError::DuplicateTarget {
                first: FieldPart::Description,
                second: FieldPart::Error,
            },
        ),
    ];
    for (targets, expected) in cases {
        assert_eq!(
            Field::new("shared", targets).expect_err("duplicate target"),
            expected
        );
    }
}

#[test]
fn distinct_or_missing_targets_are_accepted() {
    Field::new(
        "control",
        FieldTargets::new()
            .label("label")
            .description("description")
            .error("error"),
    )
    .expect("distinct targets");
    Field::new("control", FieldTargets::new()).expect("no optional targets");
    Field::new("control", FieldTargets::new().description("description")).expect("partial targets");
}

#[test]
fn initial_state_copies_configuration() {
    let field = Field::new("control", FieldTargets::new())
        .expect("field")
        .required(true)
        .read_only(true)
        .value(FieldValueState::Filled)
        .invalid(true);
    let initial = field.initial_state();
    assert!(initial.required());
    assert!(initial.is_read_only());
    assert!(!initial.is_disabled());
    assert!(initial.is_filled());
    assert!(initial.is_invalid());
    assert!(!initial.has_attempted());

    let mut host = Host::new(FakeClock::new());
    let key = start(&mut host, field);
    assert_eq!(state(&host, &key), initial);
}

#[test]
fn required_empty_is_invalid_only_after_a_submit_attempt() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new().error("error"))
            .expect("field")
            .required(true),
    );
    assert!(!state(&host, &key).is_invalid());

    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SubmitAttempt),
        vec![announce("error", FieldPoliteness::Assertive)]
    );
    assert!(state(&host, &key).is_invalid());
    assert!(state(&host, &key).has_attempted());

    // 填值清除必填无效，随后清空再次无效；每次可见性变化恰好一条播报。
    assert!(
        dispatch(
            &mut host,
            &key,
            FieldEvent::SetValue(FieldValueState::Filled)
        )
        .is_empty()
    );
    assert!(!state(&host, &key).is_invalid());
    assert_eq!(
        dispatch(
            &mut host,
            &key,
            FieldEvent::SetValue(FieldValueState::Empty)
        ),
        vec![announce("error", FieldPoliteness::Assertive)]
    );
    assert!(state(&host, &key).is_invalid());
}

#[test]
fn explicit_invalid_survives_value_changes_until_cleared() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new()).expect("field"),
    );
    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(true)),
        Vec::new(),
        "without an error target there is no announcement"
    );
    assert!(state(&host, &key).is_invalid());
    assert!(
        dispatch(
            &mut host,
            &key,
            FieldEvent::SetValue(FieldValueState::Filled)
        )
        .is_empty()
    );
    assert!(
        state(&host, &key).is_invalid(),
        "a validator failure is not cleared by filling the value"
    );
    assert!(dispatch(&mut host, &key, FieldEvent::SetInvalid(false)).is_empty());
    assert!(!state(&host, &key).is_invalid());
}

#[test]
fn disabled_suppresses_validation_and_announcement_but_read_only_does_not() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new().error("error"))
            .expect("field")
            .required(true),
    );
    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SubmitAttempt),
        vec![announce("error", FieldPoliteness::Assertive)]
    );
    assert!(state(&host, &key).is_invalid());
    assert!(dispatch(&mut host, &key, FieldEvent::SetDisabled(true)).is_empty());
    assert!(
        !state(&host, &key).is_invalid(),
        "a disabled field is valid"
    );
    assert!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(true)).is_empty(),
        "an invalid result while disabled does not announce"
    );
    assert!(!state(&host, &key).is_invalid());

    // 重新启用时错误再次可见：状态保留，恰好一条播报。
    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SetDisabled(false)),
        vec![announce("error", FieldPoliteness::Assertive)]
    );
    assert!(state(&host, &key).is_invalid());

    // 只读不等于禁用：校验与播报保持。
    assert!(dispatch(&mut host, &key, FieldEvent::SetReadOnly(true)).is_empty());
    assert!(state(&host, &key).is_read_only());
    assert!(state(&host, &key).is_invalid());
}

#[test]
fn announcements_fire_once_per_visibility_edge_and_follow_politeness() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new().error("error"))
            .expect("field")
            .error_politeness(FieldPoliteness::Polite),
    );
    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(true)),
        vec![announce("error", FieldPoliteness::Polite)]
    );
    assert!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(true)).is_empty(),
        "repeating an already visible error is not a new announcement"
    );
    assert!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(false)).is_empty(),
        "hiding the error is not an announcement"
    );
    assert_eq!(
        dispatch(&mut host, &key, FieldEvent::SetInvalid(true)),
        vec![announce("error", FieldPoliteness::Polite)],
        "a new visibility edge announces again"
    );
}

#[test]
fn reset_restores_the_construction_state_without_announcing() {
    let field = Field::new("control", FieldTargets::new().error("error"))
        .expect("field")
        .required(true)
        .read_only(true)
        .value(FieldValueState::Filled)
        .invalid(true);
    let initial = field.initial_state();
    let mut host = Host::new(FakeClock::new());
    let key = start(&mut host, field);

    dispatch(
        &mut host,
        &key,
        FieldEvent::SetValue(FieldValueState::Empty),
    );
    dispatch(&mut host, &key, FieldEvent::SetRequired(false));
    dispatch(&mut host, &key, FieldEvent::SetDisabled(true));
    dispatch(&mut host, &key, FieldEvent::SetReadOnly(false));
    dispatch(&mut host, &key, FieldEvent::SubmitAttempt);
    assert_ne!(state(&host, &key), initial);

    assert!(
        dispatch(&mut host, &key, FieldEvent::Reset).is_empty(),
        "reset never announces"
    );
    assert_eq!(state(&host, &key), initial);
}

#[test]
fn unchanged_events_stay_without_commands() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new().error("error"))
            .expect("field")
            .required(true)
            .value(FieldValueState::Filled),
    );
    for event in [
        FieldEvent::SetRequired(true),
        FieldEvent::SetDisabled(false),
        FieldEvent::SetReadOnly(false),
        FieldEvent::SetValue(FieldValueState::Filled),
        FieldEvent::SetInvalid(false),
    ] {
        assert!(
            dispatch(&mut host, &key, event).is_empty(),
            "{event:?} changes nothing"
        );
    }
}

#[test]
fn empty_form_submits_with_no_fields() {
    let form = FormModel::<&'static str>::new();
    assert!(form.is_empty());
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Submitted { fields: Vec::new() }
    );
}

#[test]
fn submit_accepts_valid_fields_and_skips_disabled_ones() {
    let form = FormModel::with_entries([
        FormEntry::new("name")
            .required(true)
            .value(FieldValueState::Filled),
        FormEntry::new("note"),
        FormEntry::new("locked").disabled(true),
    ]);
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Submitted {
            fields: vec!["name", "note"]
        }
    );
}

#[test]
fn submit_rejects_required_empty_and_explicit_invalid_in_registration_order() {
    let form = FormModel::with_entries([
        FormEntry::new("first"),
        FormEntry::new("second").required(true),
        FormEntry::new("third").invalid(true),
        FormEntry::new("disabled").required(true).disabled(true),
    ]);
    let outcome = form.apply(FormEvent::Submit);
    assert_eq!(
        outcome,
        FormOutcome::Rejected {
            invalid: vec!["second", "third"]
        }
    );
    assert_eq!(outcome.first_invalid(), Some(&"second"));
    assert!(!outcome.is_submitted());
}

#[test]
fn enter_policy_is_per_field_and_unknown_keys_do_not_submit() {
    let form = FormModel::with_entries([
        FormEntry::new("single"),
        FormEntry::new("multiline").enter_policy(EnterPolicy::Ignore),
        FormEntry::new("disabled").disabled(true),
    ]);
    assert_eq!(
        form.apply(FormEvent::Enter { key: "single" }),
        FormOutcome::Enter { submit: true }
    );
    assert_eq!(
        form.apply(FormEvent::Enter { key: "multiline" }),
        FormOutcome::Enter { submit: false }
    );
    assert_eq!(
        form.apply(FormEvent::Enter { key: "disabled" }),
        FormOutcome::Enter { submit: false }
    );
    assert_eq!(
        form.apply(FormEvent::Enter { key: "missing" }),
        FormOutcome::Enter { submit: false }
    );
}

#[test]
fn reset_and_cancel_return_every_registered_key_in_order() {
    let form = FormModel::with_entries([
        FormEntry::new("a"),
        FormEntry::new("b").disabled(true),
        FormEntry::new("c"),
    ]);
    assert_eq!(
        form.apply(FormEvent::Reset),
        FormOutcome::Reset {
            fields: vec!["a", "b", "c"]
        }
    );
    assert_eq!(
        form.apply(FormEvent::Cancel),
        FormOutcome::Cancelled {
            fields: vec!["a", "b", "c"]
        }
    );
}

#[test]
fn set_field_replaces_in_place_and_remove_field_keeps_the_rest() {
    let mut form = FormModel::with_entries([FormEntry::new("a"), FormEntry::new("b")]);
    assert!(form.set_field(FormEntry::new("a").invalid(true)));
    assert_eq!(form.fields()[0].key(), &"a");
    assert!(form.fields()[0].is_invalid());
    assert_eq!(form.len(), 2);
    assert!(!form.set_field(FormEntry::new("c")));
    assert_eq!(
        form.fields().iter().map(FormEntry::key).collect::<Vec<_>>(),
        vec![&"a", &"b", &"c"]
    );
    assert!(form.remove_field(&"b"));
    assert!(!form.remove_field(&"b"));
    assert_eq!(form.field(&"a").map(FormEntry::key), Some(&"a"));
}

#[test]
fn entry_from_field_copies_the_effective_summary() {
    let mut host = Host::new(FakeClock::new());
    let key = start(
        &mut host,
        Field::new("control", FieldTargets::new())
            .expect("field")
            .required(true)
            .value(FieldValueState::Empty),
    );
    dispatch(&mut host, &key, FieldEvent::SubmitAttempt);
    let summary = state(&host, &key);
    let entry = FormEntry::from_field("control", &summary);
    assert!(entry.is_required());
    assert!(entry.is_invalid());
    assert_eq!(entry.value_state(), FieldValueState::Empty);
    assert!(!entry.is_disabled());
    assert_eq!(entry.enter(), EnterPolicy::Submit);
}
