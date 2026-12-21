use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox};
use std::time::Duration;

#[test]
fn gateway_arrays_keep_nested_edits_and_sparse_indices() {
    let bundle = Program::compile(
        r#"definePlugin({gatewayBefore:{READY(data){
            data[0].names[1] = "new";
            data[3] = data[0];
            return data;
        }}})"#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    let data = json!([{"names":["old","old"]}]);
    let updated = json!({"names":["old","new"]});
    assert_eq!(
        plugin
            .before("READY", &data, Duration::from_secs(1))
            .unwrap(),
        Some(json!([updated, null, null, updated]))
    );
}

#[test]
fn gateway_fields_and_sparse_exports_are_bounded() {
    let bundle = Program::compile(
        "definePlugin({gatewayBefore:{READY(data){data[1000000] = 1;return data}}})",
    )
    .unwrap();
    for data in [json!(vec![0; 2048]), json!([])] {
        let vm = Sandbox::new(Limits {
            heap_bytes: 128 << 10,
            ..Limits::default()
        })
        .unwrap();
        let mut plugin = Plugin::load(vm, &bundle).unwrap();
        assert!(matches!(
            plugin.before("READY", &data, Duration::from_secs(1)),
            Err(Error::HeapLimit)
        ));
    }
}
