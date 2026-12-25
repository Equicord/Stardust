use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};

mod support;
use support::equicord_sandbox;

#[test]
fn settings_tracking_follows_nested_aliases_and_timers() {
    let bundle = Program::compile(
        r#"
        const current = pluginSettings.current;
        const item = {n:1};
        current.list = [item];
        definePlugin({
            update(){item.n++},
            truncate(){current.list.length = 0},
            remove(){current.list = undefined},
            schedule(){setTimeout(()=>{current.list = [item]},1)}
        });
        "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    assert_eq!(
        plugin.take_settings_change().unwrap(),
        Some(json!({"list":[{"n":1}]}))
    );
    assert_eq!(plugin.take_settings_change().unwrap(), None);
    plugin.call("update", &[]).unwrap();
    assert_eq!(
        plugin.take_settings_change().unwrap(),
        Some(json!({"list":[{"n":2}]}))
    );
    plugin.call("truncate", &[]).unwrap();
    assert_eq!(
        plugin.take_settings_change().unwrap(),
        Some(json!({"list":[]}))
    );
    plugin.call("remove", &[]).unwrap();
    assert_eq!(plugin.take_settings_change().unwrap(), Some(json!({})));
    plugin.call("schedule", &[]).unwrap();
    assert_eq!(plugin.take_settings_change().unwrap(), None);
    plugin
        .poll_timers(
            plugin.next_timer().unwrap(),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
    assert_eq!(
        plugin.take_settings_change().unwrap(),
        Some(json!({"list":[{"n":2}]}))
    );
}

#[test]
fn subscriptions_follow_replaced_hook_maps() {
    let bundle = Program::compile(
        r#"
        let extraHooks = {gateway:{}};
        definePlugin({
            gatewayBefore:{OLD(){}},
            replace(){
                this.gatewayBefore = {NEW(){}};
                extraHooks = {gateway:{AFTER(){}}};
            }
        });
        "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    let (mut before, mut after) = (Vec::new(), Vec::new());
    assert!(
        plugin
            .refresh_subscriptions(&mut before, &mut after)
            .unwrap()
    );
    assert_eq!(before, ["OLD"]);
    assert!(
        !plugin
            .refresh_subscriptions(&mut before, &mut after)
            .unwrap()
    );
    plugin.call("replace", &[]).unwrap();
    assert!(
        plugin
            .refresh_subscriptions(&mut before, &mut after)
            .unwrap()
    );
    assert_eq!(before, ["NEW"]);
    assert_eq!(after, ["AFTER"]);
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn settings_and_events_are_scoped_to_the_plugin() {
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    let mut vm = equicord_sandbox();
    let store = Rc::new(RefCell::new(HashMap::from([(
        "plugins.current.saved".to_owned(),
        json!(2),
    )])));
    let s1 = store.clone();
    vm.register_json("host.getSetting", move |args| {
        let key = format!("plugins.current.{}", args[0].as_str().unwrap());
        Ok(s1
            .borrow()
            .get(&key)
            .map(|v| json!(v.to_string()))
            .unwrap_or(json!(null)))
    })
    .unwrap();
    let s2 = store.clone();
    vm.register_json("host.setSetting", move |args| {
        let key = format!("plugins.current.{}", args[0].as_str().unwrap());
        let val: serde_json::Value = serde_json::from_str(args[1].as_str().unwrap()).unwrap();
        s2.borrow_mut().insert(key, val);
        Ok(json!(true))
    })
    .unwrap();
    for (name, reply) in [
        ("host.subscribe", json!(null)),
        ("host.unsubscribe", json!(null)),
    ] {
        vm.register_json(name, move |_| Ok(reply.clone())).unwrap();
    }
    let bundle = Program::compile(
        r#"
        const settings = equicord.definePluginSettings({
            saved: { type: "number", default: 1 },
            count: { type: "number", default: 0 }
        });
        equicord.definePlugin({
            settings,
            gateway: {
                READY(data, event) {
                    if (event === "READY") settings.store.count += data.items.length;
                }
            }
        });
    "#,
    )
    .unwrap();
    let mut plugin =
        Plugin::load_with_settings(vm, &bundle, &json!({"name": "current"}), &json!({})).unwrap();
    assert_eq!(plugin.call("ready", &[]).unwrap(), Value::Bool(true));
    plugin.call("begin", &[]).unwrap();
    plugin
        .call(
            "after",
            &[Value::String("OTHER".into()), Value::String("{}".into())],
        )
        .unwrap();
    plugin
        .call(
            "after",
            &[
                Value::String("READY".into()),
                Value::String(r#"{"items":[1,2]}"#.into()),
            ],
        )
        .unwrap();
    assert_eq!(store.borrow().get("plugins.current.saved"), Some(&json!(2)));
    assert_eq!(store.borrow().get("plugins.current.count"), Some(&json!(2)));
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn imports_do_not_grant_host_access() {
    let mut vm = equicord_sandbox();
    let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let errs = errors.clone();
    vm.register_json("host.log", move |args| {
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
    vm.register_json("host.storeQuery", |_| Ok(json!(r#"{"id":"local"}"#)))
        .unwrap();
    vm.register_json("host.subscribe", |_| Ok(json!(null)))
        .unwrap();
    let bundle = Program::compile(
        r#"
        equicord.definePlugin({
            gatewayBefore: {
                READ() { return equicord.stores.me().id; },
                HIDE() { equicord.ui.setHidden("chat_button", "item", true); return "ok"; }
            }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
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
                &[Value::String("HIDE".into()), Value::String("{}".into())]
            )
            .unwrap(),
        Value::Undefined
    );
    assert!(
        errors
            .borrow()
            .iter()
            .any(|msg| msg.contains("extensionOp is not granted")),
        "expected extensionOp denial in {:?}",
        errors.borrow()
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn storage_round_trips_and_failed_writes_preserve_data() {
    use std::{cell::RefCell, rc::Rc};
    let mut vm = equicord_sandbox();
    let saved = Rc::new(RefCell::new(r#"{"old":42}"#.to_owned()));
    let r = saved.clone();
    vm.register_json("host.readStorage", move |_| Ok(json!(r.borrow().clone())))
        .unwrap();
    let w = saved.clone();
    vm.register_json("host.writeStorage", move |args| {
        let next = args[0].as_str().unwrap();
        if next.len() > 24 {
            return Err(Error::Host("quota exceeded".into()));
        }
        *w.borrow_mut() = next.to_owned();
        Ok(json!(true))
    })
    .unwrap();
    vm.register_json("host.subscribe", |_| Ok(json!(null)))
        .unwrap();
    let bundle = Program::compile(
        r#"
        const s = equicord.storage;
        equicord.definePlugin({
            gatewayBefore: {
                RUN() {
                    s.delete("old");
                    s.set("n", null);
                    return s.get("n", 1) === null && s.get("old", 2) === 2;
                },
                OVERFLOW() {
                    s.set("a", "12345678901234567890");
                }
            }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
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
    assert!(matches!(
        plugin.call(
            "before",
            &[Value::String("OVERFLOW".into()), Value::String("{}".into())]
        ),
        Err(Error::Host(_))
    ));
    assert_eq!(*saved.borrow(), r#"{"n":null}"#);
}

#[test]
fn maps_distinguish_types_and_object_identity() {
    let bundle = Program::compile(
        r#"
        definePlugin({run(){
            const a={}, b={};
            const m=new Map([[a,1],[b,2],[1,3],["1",4],[NaN,5],[NaN,6]]);
            if (m.size!==5 || m.get(1)!==3 || m.get("1")!==4 || m.get(NaN)!==6) return false;
            if (!m.delete(a) || m.has(a) || m.get(b)!==2 || !m.delete(1) || m.has(1)) return false;
            m.clear();
            return m.size===0 && !m.has(b) && !m.has("1");
        }});
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Bool(true));
}

#[test]
fn enumeration_and_conversions() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(
            r#"
        let keys="";
        for(const k in {z:0,10:1,2:0,a:2}) keys+=k;
        for(const i in [1,2]) keys+=i;
        keys
    "#
        )
        .unwrap(),
        Value::String("210za01".into())
    );
    assert_eq!(
        vm.eval("(-35).toString(36) + (255).toString(16)").unwrap(),
        Value::String("-zff".into())
    );
    assert_eq!(
        vm.eval("new TextDecoder().decode(new TextEncoder().encode('snow ☃'))")
            .unwrap(),
        Value::String("snow ☃".into())
    );
}

#[test]
fn plugin_globals_only_include_the_supplied_api() {
    let bundle =
        Program::compile("definePlugin({read(){return typeof equicord + '/' + typeof custom}})")
            .unwrap();
    let mut bare = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    assert_eq!(
        bare.call("read", &[]).unwrap(),
        Value::String("undefined/undefined".into())
    );
    let prelude = Program::compile("const custom = {};").unwrap();
    let mut hosted = Plugin::load(
        Sandbox::new(Limits::default())
            .unwrap()
            .with_prelude(&prelude),
        &bundle,
    )
    .unwrap();
    assert_eq!(
        hosted.call("read", &[]).unwrap(),
        Value::String("undefined/object".into())
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn surface_and_audio_callbacks_stop_after_disposal() {
    use std::{cell::RefCell, rc::Rc};
    let mut vm = equicord_sandbox();
    let calls = Rc::new(RefCell::new(Vec::new()));
    for (name, reply) in [
        ("host.publishSurfaceProps", json!(null)),
        ("host.removeSurfaceProvider", json!(null)),
        ("host.requestSurfaceRefresh", json!(null)),
        ("host.audioOp", json!(r#"{"ok":true}"#)),
        ("host.audioType", json!(null)),
        ("host.subscribe", json!(null)),
        ("host.unsubscribe", json!(null)),
        ("host.log", json!(null)),
    ] {
        let calls = calls.clone();
        vm.register_json(name, move |args| {
            calls.borrow_mut().push((name.to_owned(), args.to_vec()));
            Ok(reply.clone())
        })
        .unwrap();
    }
    let bundle = Program::compile(
        r#"
        let clicks = 0;
        let ended = 0;
        let dispose = null;
        const player = equicord.audio.createAudioPlayer("https://github.com/Equicord/Equibored/raw/main/sounds/test.mp3", {
            onEnded() { ended++; }
        });
        equicord.definePlugin({
            start() {
                dispose = equicord.SurfaceClasses.addSurfacePropsProvider("base", () => ({
                    onMouseDownCapture(e) { clicks++; e.preventDefault(); player.play(); }
                }));
            },
            gatewayBefore: {
                READ() { return clicks * 10 + ended; }
            },
            stop() { dispose?.(); player.delete(); }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    plugin.call("begin", &[]).unwrap();
    plugin
        .call(
            "surfaceFrame",
            &[
                Value::String(r#"{"width":800,"height":600}"#.into()),
                Value::String(r#"[{"id":"1","surface":"base"}]"#.into()),
            ],
        )
        .unwrap();
    assert_eq!(
        plugin
            .call(
                "surfaceEvent",
                &[
                    Value::Number(1.),
                    Value::String("onMouseDownCapture".into()),
                    Value::String("mousedown".into()),
                    Value::String("1".into()),
                    Value::String("{}".into()),
                    Value::Number(2.),
                    Value::Bool(true),
                ]
            )
            .unwrap(),
        Value::Number(3.)
    );
    plugin
        .call(
            "audioEvent",
            &[
                Value::Number(1.),
                Value::String("ended".into()),
                Value::String("{}".into()),
            ],
        )
        .unwrap();
    assert_eq!(
        plugin
            .call(
                "before",
                &[Value::String("READ".into()), Value::String("{}".into())]
            )
            .unwrap(),
        Value::String("11".into())
    );
    plugin.call("stop", &[]).unwrap();
    assert_eq!(
        plugin
            .call(
                "surfaceEvent",
                &[
                    Value::Number(1.),
                    Value::String("onMouseDownCapture".into()),
                    Value::String("mousedown".into()),
                    Value::String("1".into()),
                    Value::String("{}".into()),
                    Value::Number(2.),
                    Value::Bool(true),
                ]
            )
            .unwrap(),
        Value::Number(2.)
    );
    plugin
        .call(
            "audioEvent",
            &[
                Value::Number(1.),
                Value::String("ended".into()),
                Value::String("{}".into()),
            ],
        )
        .unwrap();
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|(m, _)| matches!(
                m.as_str(),
                "host.publishSurfaceProps" | "host.removeSurfaceProvider" | "host.audioOp"
            ))
            .map(|(m, _)| m.as_str())
            .collect::<Vec<_>>(),
        [
            "host.publishSurfaceProps",
            "host.publishSurfaceProps",
            "host.audioOp",
            "host.audioOp",
            "host.audioOp",
            "host.removeSurfaceProvider"
        ]
    );
}
