use ab_commands::{ActionContext, Command, Error, native_action, validate};
use serde::Deserialize;

#[test]
fn command_validators_reject_ambiguous_or_incomplete_arguments()
-> Result<(), Box<dyn std::error::Error>> {
    let now = "2026-11-02T12:00:00Z".parse()?;
    for (op, args, expected) in [
        (
            "messages.unknown",
            r#"{"id":"message"}"#,
            Some("unsupported"),
        ),
        ("messages.mark_read", r#"{"id":"message"}"#, None),
        (
            "reminders.create",
            r#"{"list_id":"list","title":"test","due":"2026-11-02","start":"2026-11-02T12:00:00Z"}"#,
            None,
        ),
        (
            "reminders.create",
            r#"{"list_id":"list","title":"test","due":"2026-02-29","start":""}"#,
            Some("invalid"),
        ),
        (
            "reminders.create",
            r#"{"list_id":"list","title":"test","start":"tomorrow"}"#,
            Some("invalid"),
        ),
        (
            "reminders.create",
            r#"{"list_id":"list","title":"test","due":"","start":""}"#,
            None,
        ),
        (
            "contacts.create",
            r#"{"birthday":{"month":1,"month":2,"day":3}}"#,
            Some("invalid"),
        ),
        (
            "contacts.create",
            r#"{"given_name":"Test","image":null}"#,
            None,
        ),
        (
            "iphone.alarm.list",
            r#"{"device_id":"iphone:"}"#,
            Some("invalid"),
        ),
    ] {
        let command = Command {
            id: "cmd_vector".into(),
            op: op.into(),
            args: serde_json::value::RawValue::from_string(args.into())?,
            expected_version: 0,
            wait_ms: 0,
        };
        assert_eq!(
            validate(&command, now).err().map(Error::code),
            expected,
            "{op} {args}"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Vector {
    command: Command,
    context: ActionContext,
    accepted: bool,
    code: String,
    message: String,
    action: Option<String>,
    prepare: Option<String>,
}
#[test]
fn go_validator_and_prepare_corpus() -> Result<(), Box<dyn std::error::Error>> {
    let rows: Vec<Vector> = serde_json::from_str(include_str!("../../vectors.json"))?;
    let now = "2026-11-02T12:00:00Z".parse()?;
    let mut errors = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let got = validate(&row.command, now);
        if got.is_ok() != row.accepted
            || got
                .as_ref()
                .err()
                .is_some_and(|e| e.code() != row.code || e.to_string() != row.message)
        {
            errors.push(format!(
                "{index} {} {} expected {} {} got {got:?}",
                row.command.op, row.command.args, row.accepted, row.code
            ));
        }
        if let Some(want) = &row.prepare {
            let ctx = ab_commands::PrepareContext {
                action: &row.context,
                principal: "token:fixture",
                request_hash: "hash_fixture",
                expected_state: None,
                expires_at: ab_wire::gojson::GoTime::parse("2030-01-01T00:00:00Z")?,
                owner_fence: 7,
            };
            assert_eq!(
                ab_commands::prepare(&row.command, &ctx)?,
                want.as_bytes(),
                "prepare {index}"
            );
        }
        if let Some(want) = &row.action {
            match native_action(&row.command, &row.context) {
                Ok(got) if got == want.as_bytes() => {}
                got => errors.push(format!("{index} action expected {want} got {got:?}")),
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} mismatches:\n{}",
        errors.len(),
        errors.into_iter().take(30).collect::<Vec<_>>().join("\n")
    );
    Ok(())
}
