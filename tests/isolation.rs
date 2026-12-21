use serde_json::json;
use stardust::{
    Error, Limits, Plugin, Program, Sandbox, Value,
    files::{self, Permissions, Request},
};
use std::{cell::Cell, rc::Rc, sync::mpsc::sync_channel};

#[test]
fn shared_bytecode_keeps_host_grants_local() {
    let source = Program::compile(
        r#"
        definePlugin({
            write() { host.saveFile(1, "test.txt", "ok"); },
            grants() { return typeof host === "undefined" ? "none" : typeof host.pickFile; }
        });
    "#,
    )
    .unwrap();
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let (tx, rx) = sync_channel(2);
    files::install(
        &mut vm,
        Permissions {
            save_text: true,
            ..Permissions::default()
        },
        2,
        tx,
    )
    .unwrap();
    let mut writer = Plugin::load(vm, &source).unwrap();
    let mut reader = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &source).unwrap();
    assert_eq!(
        writer.call("grants", &[]).unwrap(),
        Value::String("undefined".into())
    );
    assert_eq!(
        reader.call("grants", &[]).unwrap(),
        Value::String("none".into())
    );
    assert!(reader.call("write", &[]).is_err());
    assert!(rx.try_recv().is_err());
    writer.call("write", &[]).unwrap();
    assert!(matches!(rx.try_recv(), Ok(Request::SaveText { id: 1, .. })));
}

#[test]
fn json_export_counts_every_copy_of_shared_data() {
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 32 << 10,
        ..Limits::default()
    })
    .unwrap();
    let called = Rc::new(Cell::new(false));
    let seen = called.clone();
    vm.register_json("host.send", move |_| {
        seen.set(true);
        Ok(json!(null))
    })
    .unwrap();
    let result =
        vm.eval("let a={s:'x'.repeat(2048)};let list=[a,a,a,a,a,a,a,a,a,a];host.send(list,list)");
    assert!(!called.get(), "{result:?}");
    assert!(matches!(result, Err(Error::HeapLimit)));
    assert!(matches!(vm.eval("1"), Err(Error::Closed)));
}

#[test]
fn host_references_are_not_portable() {
    let mut first = Sandbox::new(Limits::default()).unwrap();
    let local = first.eval("({private:true})").unwrap();
    assert_eq!(local, Value::Opaque);
    let program = Program::compile("definePlugin({run(v){return v.private}})").unwrap();
    let mut second = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &program).unwrap();
    assert!(matches!(
        second.call("run", std::slice::from_ref(&local)),
        Err(Error::Host(_))
    ));
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.register("host.read", move |_| Ok(local.clone()))
        .unwrap();
    assert!(matches!(vm.eval("host.read()"), Err(Error::Host(_))));
}

#[test]
fn callbacks_and_method_results_hide_heap_ids() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.register("inspect", |args| {
        assert_eq!(args.len(), 5);
        assert!(args[..4].iter().all(|arg| *arg == Value::Opaque));
        assert_eq!(args[4], Value::Bytes(vec![42]));
        Ok(Value::Bool(true))
    })
    .unwrap();
    assert_eq!(
        vm.eval("inspect({}, [], () => 1, globalThis, new Uint8Array([42]))")
            .unwrap(),
        Value::Bool(true)
    );
    let code = Program::compile("definePlugin({run(){return this}})").unwrap();
    let mut plugin = Plugin::load(vm, &code).unwrap();
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Opaque);
}

#[test]
fn caught_async_errors_cannot_revive_a_spent_budget() {
    let mut vm = Sandbox::new(Limits {
        instructions: 2000,
        ..Limits::default()
    })
    .unwrap();
    let result =
        vm.eval("async function run(){try{while(true) await 1}catch(e){return true}} run()");
    assert!(matches!(result, Err(Error::InstructionLimit)), "{result:?}");
    assert!(matches!(vm.eval("1"), Err(Error::Closed)));
}

#[test]
fn settings_and_event_exports_obey_the_guest_budget() {
    let vm = Sandbox::new(Limits {
        heap_bytes: 512 << 10,
        ..Limits::default()
    })
    .unwrap();
    let program = Program::compile(
        r#"
        const record = {s: 'x'.repeat(65536)};
        const records = [record,record,record,record,record,record,record,record];
        pluginSettings.current.records = records;
        definePlugin({gatewayBefore:{READY(){return records}}});
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &program).unwrap();
    assert!(matches!(plugin.settings(), Err(Error::HeapLimit)));
    assert!(matches!(
        plugin.before("READY", &json!({}), std::time::Duration::from_secs(1)),
        Err(Error::HeapLimit)
    ));
    assert!(matches!(
        plugin.after("READY", &json!({})),
        Err(Error::Closed)
    ));
}
