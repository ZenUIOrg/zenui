//! 字段 host 与表单模型的提交合成。

use zenui_behavior::field::{
    EnterPolicy, Field, FieldCommand, FieldEvent, FieldPoliteness, FieldTargets, FieldValueState,
    FormEntry, FormEvent, FormModel, FormOutcome,
};
use zenui_behavior::kernel::{BehaviorHost, FakeClock};

type Host = BehaviorHost<FieldCommand<&'static str>, FakeClock>;

#[test]
fn a_form_round_trip_rejects_then_accepts_after_the_submit_attempt() {
    let mut host = Host::new(FakeClock::new());
    let key = host
        .start(
            Field::new("email", FieldTargets::new().error("email-error"))
                .expect("distinct targets")
                .required(true),
        )
        .expect("start");
    let mut form = FormModel::<&'static str>::new();

    let sync = |host: &Host, form: &mut FormModel<&'static str>| {
        let state = host.state(&key).expect("field state");
        form.set_field(FormEntry::from_field("email", state));
    };

    // 提交前：必填空值已经让表单校验失败，但字段还没有可见错误。
    sync(&host, &mut form);
    assert!(!host.state(&key).expect("state").is_invalid());
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Rejected {
            invalid: vec!["email"]
        }
    );

    // 适配器向字段派发提交尝试：字段变无效并请求错误实时区域。
    let report = host.dispatch(&key, FieldEvent::SubmitAttempt);
    assert_eq!(
        report.commands(),
        &[FieldCommand::Announce {
            target: "email-error",
            politeness: FieldPoliteness::Assertive,
        }]
    );
    sync(&host, &mut form);
    assert!(host.state(&key).expect("state").is_invalid());
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Rejected {
            invalid: vec!["email"]
        }
    );

    // 填值后错误消失，提交通过；字段仍是同一个实例。
    host.dispatch(&key, FieldEvent::SetValue(FieldValueState::Filled));
    sync(&host, &mut form);
    assert!(!host.state(&key).expect("state").is_invalid());
    assert_eq!(
        form.apply(FormEvent::Submit),
        FormOutcome::Submitted {
            fields: vec!["email"]
        }
    );
}

#[test]
fn enter_policy_and_reset_keys_come_from_the_registered_entries() {
    let form = FormModel::with_entries([
        FormEntry::from_field(
            "single",
            &Field::new("control", FieldTargets::new())
                .expect("targets")
                .value(FieldValueState::Filled)
                .initial_state(),
        ),
        FormEntry::new("multiline").enter_policy(EnterPolicy::Ignore),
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
        form.apply(FormEvent::Reset),
        FormOutcome::Reset {
            fields: vec!["single", "multiline"]
        }
    );
}
