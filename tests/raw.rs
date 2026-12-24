use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox};

fn plugin(source: &str, limits: Limits) -> Plugin {
    Plugin::load(
        Sandbox::new(limits).unwrap(),
        &Program::compile(source).unwrap(),
    )
    .unwrap()
}

#[test]
fn raw_events_preserve_key_order_and_hook_isolation() {
    let mut plugin = plugin(
        r#"definePlugin({gatewayBefore:{
            READY(d){d.z=100},
            "*"(d){return [Object.keys(d),d]}
        }})"#,
        Limits::default(),
    );
    let data = br#"{"z":1,"b":[null,true,"hello\n",-2,2.5],"z":3,"a":{}}"#;
    assert_eq!(
        plugin.dispatch_raw("READY", data, true).unwrap(),
        Some(json!([["a", "b", "z"],{"z":3,"b":[null,true,"hello\n",-2,2.5],"a":{}}]))
    );
}

#[test]
fn raw_events_respect_depth_and_heap_limits() {
    let source = "definePlugin({gateway:{READY(d){}}})";
    let mut p = plugin(source, Limits::default());
    let deep = format!("{}null{}", "[".repeat(65), "]".repeat(65));
    assert!(matches!(
        p.dispatch_raw("READY", deep.as_bytes(), false),
        Err(Error::StackLimit)
    ));
    let mut p = plugin(
        source,
        Limits {
            heap_bytes: 1 << 20,
            ..Limits::default()
        },
    );
    let large = format!("[{}true]", "false,".repeat(1 << 16));
    assert!(matches!(
        p.dispatch_raw("READY", large.as_bytes(), false),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn raw_events_reject_trailing_tokens_even_without_a_handler() {
    for name in ["READY", "OTHER"] {
        let mut p = plugin("definePlugin({gateway:{READY(d){}}})", Limits::default());
        assert!(matches!(
            p.dispatch_raw(name, b"true,false", false),
            Err(Error::Closed)
        ));
    }
}
