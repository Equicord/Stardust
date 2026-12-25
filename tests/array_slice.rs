use serde_json::{Value as Json, json};
use stardust::{Limits, Plugin, Program, Sandbox, Value};

mod support;

#[test]
fn slice_copies_ranges_without_filling_holes() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(
            r#"
        const input = [{x: 1}, , 3, 4];
        const copy = input.slice();
        copy[2] = 5;
        copy !== input && copy[0] === input[0] && !(1 in copy) && input[2] === 3 &&
        input.slice(-2.8, -1)[0] === 3 && input.slice(-99, 99).length === 4 &&
        input.slice(2, 1).length === 0 && input.slice(1, 2).length === 1 &&
        input.slice(undefined, undefined).length === 4 && input.slice(1, 0).length === 0
    "#
        )
        .unwrap(),
        Value::Bool(true)
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn message_logger_handles_attachments() {
    let root = std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into());
    let source = std::fs::read_to_string(
        std::path::PathBuf::from(root).join("dist/plugins/messageLogger.js"),
    )
    .unwrap();
    let sandbox = support::equicord_full_sandbox("MessageLogger", &[], &[]);
    let mut plugin = Plugin::load_with_settings(
        sandbox,
        &Program::compile(&source).unwrap(),
        &json!({"name": "MessageLogger"}),
        &json!({}),
    )
    .unwrap();
    assert_eq!(plugin.call("ready", &[]).unwrap(), Value::Bool(true));
    plugin.call("begin", &[]).unwrap();
    plugin
        .call(
            "after",
            &[
                Value::String("READY".into()),
                Value::String(r#"{"user":{"id":"1"},"guilds":[],"merged_members":[]}"#.into()),
            ],
        )
        .unwrap();
    plugin
        .call(
            "before",
            &[
                Value::String("MESSAGE_CREATE".into()),
                Value::String(
                    json!({
                        "id": "2",
                        "channel_id": "3",
                        "author": {"id": "4"},
                        "timestamp": "2026-01-01T00:00:00Z",
                        "content": "hello",
                        "attachments": [{"id": "5"}]
                    })
                    .to_string()
                    .into(),
                ),
            ],
        )
        .unwrap();
    let Value::String(updated) = plugin
        .call(
            "before",
            &[
                Value::String("MESSAGE_UPDATE".into()),
                Value::String(r#"{"id":"2","channel_id":"3","attachments":[]}"#.into()),
            ],
        )
        .unwrap()
    else {
        panic!("expected MESSAGE_UPDATE replacement");
    };
    let updated: Json = serde_json::from_str(&updated).unwrap();
    assert_eq!(updated["attachments"], json!([{"id": "5"}]));
    plugin.call("stop", &[]).unwrap();
}
