use serde_json::json;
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
    let mut sandbox = support::equicord_sandbox().with_registration_budget(4_000_000);
    sandbox
        .register_json("host.pluginName", |_| Ok(json!("MessageLogger")))
        .unwrap();
    sandbox
        .register_json("host.styleOp", |_| Ok(json!("{}")))
        .unwrap();
    sandbox
        .register_json("equicord.PluginManager.isPluginEnabled", |_| {
            Ok(json!(false))
        })
        .unwrap();
    sandbox
        .register_json("host.extension", |_| Ok(json!(true)))
        .unwrap();
    let mut plugin = Plugin::load(sandbox, &Program::compile(&source).unwrap()).unwrap();
    plugin.call_optional("start", &[]).unwrap();
    plugin
        .after(
            "READY",
            &json!({"user":{"id":"1"},"guilds":[],"merged_members":[]}),
        )
        .unwrap();
    let limit = std::time::Duration::from_millis(500);
    plugin.before("MESSAGE_CREATE", &json!({"id":"2","channel_id":"3","author":{"id":"4"},"timestamp":"2026-01-01T00:00:00Z","content":"hello","attachments":[{"id":"5"}]}), limit).unwrap();
    let updated = plugin
        .before(
            "MESSAGE_UPDATE",
            &json!({"id":"2","channel_id":"3","attachments":[]}),
            limit,
        )
        .unwrap()
        .unwrap();
    assert_eq!(updated["attachments"], json!([{"id":"5"}]));
    plugin.call_optional("stop", &[]).unwrap();
}
