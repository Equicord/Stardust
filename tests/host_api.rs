use serde_json::json;
use stardust::{Limits, Plugin, Program, Sandbox, Value};
use std::{cell::RefCell, rc::Rc};

mod support;
use support::equicord_sandbox;

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn logging_only_uses_the_explicit_sink() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let received = calls.clone();
    let mut vm = equicord_sandbox();
    vm.register("host.log", move |args| {
        received.borrow_mut().push(args.to_vec());
        Ok(Value::Undefined)
    })
    .unwrap();
    let code = Program::compile(
        r#"equicord.definePlugin({
            start() {
                equicord.log.warn("count", { n: 2 });
                equicord.log.error("failed");
            }
        });"#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &code).unwrap();
    plugin.call("begin", &[]).unwrap();
    assert_eq!(
        calls.borrow()[0],
        [
            Value::String("warn".into()),
            Value::String(r#"count {"n":2}"#.into())
        ]
    );
    assert_eq!(
        calls.borrow()[1],
        [
            Value::String("error".into()),
            Value::String("failed".into())
        ]
    );
    let mut denied = Plugin::load(equicord_sandbox(), &code).unwrap();
    assert!(denied.call("begin", &[]).is_err());
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn sensitive_host_calls_require_explicit_grants() {
    let mut sandbox = equicord_sandbox();
    let errors = Rc::new(RefCell::new(Vec::<String>::new()));
    let errs = errors.clone();
    sandbox
        .register_json("host.log", move |args| {
            if args.first().and_then(|v| v.as_str()) == Some("error") {
                errs.borrow_mut().push(
                    args.get(1)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned(),
                );
            }
            Ok(json!(null))
        })
        .unwrap();
    sandbox
        .register_json("host.storeQuery", |args| {
            assert_eq!(args[0], json!("me"));
            Ok(json!(r#"{"id":"local"}"#))
        })
        .unwrap();
    sandbox
        .register_json("host.subscribe", |_| Ok(json!(null)))
        .unwrap();
    let code = Program::compile(
        r#"
        equicord.definePlugin({
            gatewayBefore: {
                READ() { return equicord.stores.me().id; },
                SEND() { equicord.gateway.send(1, null); return "ok"; }
            }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(sandbox, &code).unwrap();
    plugin.call("begin", &[]).unwrap();
    assert_eq!(
        plugin
            .call(
                "before",
                &[Value::String("READ".into()), Value::String("{}".into())]
            )
            .unwrap(),
        Value::String(r#""local""#.into())
    );
    assert_eq!(
        plugin
            .call(
                "before",
                &[Value::String("SEND".into()), Value::String("{}".into())]
            )
            .unwrap(),
        Value::Undefined
    );
    assert!(
        errors
            .borrow()
            .iter()
            .any(|reason| reason.contains("sendGateway is not granted")),
        "expected sendGateway denial in {:?}",
        errors.borrow()
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn stylesheet_registration_returns_a_disposer() {
    let actions = Rc::new(RefCell::new(Vec::new()));
    let recorded = actions.clone();
    let mut sandbox = equicord_sandbox();
    sandbox
        .register("host.styleOp", move |args| {
            let [Value::String(action), Value::String(payload)] = args else {
                panic!("invalid style arguments")
            };
            recorded.borrow_mut().push((
                action.clone(),
                serde_json::from_str::<serde_json::Value>(payload).unwrap(),
            ));
            Ok(Value::String(r#"{"ok":true}"#.into()))
        })
        .unwrap();
    sandbox
        .register_json("host.log", |_| Ok(json!(null)))
        .unwrap();
    let code = Program::compile(
        r#"
        let dispose;
        equicord.definePlugin({
            start() { dispose = equicord.styles.register("one", "a{}"); },
            stop() { dispose(); }
        });
    "#,
    )
    .unwrap();
    let mut denied = Plugin::load(equicord_sandbox(), &code).unwrap();
    assert!(denied.call("begin", &[]).is_err());
    let mut plugin = Plugin::load(sandbox, &code).unwrap();
    plugin.call("begin", &[]).unwrap();
    plugin.call("stop", &[]).unwrap();
    assert_eq!(
        *actions.borrow(),
        vec![
            ("register".into(), json!({"id": "one", "css": "a{}"})),
            ("unregister".into(), json!({"id": "one"}))
        ]
    );
}

#[test]
fn collection_snapshots_follow_insertion_order() {
    let code = Program::compile(
        r#"
        definePlugin({run(){
            const obj={};
            const map=new Map([[obj,1],["a",2],[1,3]]);
            map.set("a",4);
            map.delete(obj);
            map.set(obj,5);
            const set=new Set(map.values());
            set.delete(3);
            set.add(3);
            let sum=0;
            map.forEach((v,k,m)=>{sum+=m.get(k)});
            return [...map.values()].join() === "4,3,5" && [...map.keys()][2]===obj && [...set.values()].join()==="4,5,3" && sum===12;
        }});
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &code).unwrap();
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Bool(true));
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn command_helpers_keep_false_and_preserve_labels() {
    let mut sandbox = equicord_sandbox();
    sandbox
        .register_json("host.subscribe", |_| Ok(json!(null)))
        .unwrap();
    let code = Program::compile(
        r#"
        const { prepareOption, findOption } = equicord.commands;
        equicord.definePlugin({
            gatewayBefore: {
                RUN() {
                    const opt = prepareOption({
                        name: "root",
                        description: "test",
                        options: [{ name: "child", displayName: "saved", choices: [{ name: "x" }] }]
                    });
                    return opt.displayName === "root"
                        && opt.options[0].displayName === "saved"
                        && opt.options[0].choices[0].displayName === "x"
                        && findOption([{ name: "a", value: false }], "a", true) === false
                        && findOption([], "a", 7) === 7;
                }
            }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(sandbox, &code).unwrap();
    plugin.call("begin", &[]).unwrap();
    assert_eq!(
        plugin
            .call(
                "before",
                &[Value::String("RUN".into()), Value::String("{}".into())]
            )
            .unwrap(),
        Value::String("true".into())
    );
}
