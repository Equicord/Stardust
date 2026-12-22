use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Storage, Value};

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
    let bundle = Program::compile(r#"
        equicord.migrateSettingsFromPlugin("current", "legacy", "saved", "old");
        equicord.migratePluginSetting("current", "renamed", "old");
        const settings = equicord.definePluginSettings({saved:{default:1},count:{default:0}}).withPrivateSettings();
        definePlugin({gateway:{READY(data, event) {
            if (event === "READY") settings.store.count += data.items.length;
        }}});
    "#).unwrap();
    let mut plugin = Plugin::load_with_settings(
        equicord_sandbox(),
        &bundle,
        &json!({"saved":2}),
        &json!({"legacy":{"saved":3,"old":4,"unused":5}}),
    )
    .unwrap();
    plugin.after("OTHER", &json!({})).unwrap();
    plugin.after("READY", &json!({"items":[1,2]})).unwrap();
    assert_eq!(
        plugin.settings().unwrap(),
        json!({"saved":2,"renamed":4,"count":2})
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn imports_do_not_grant_host_access() {
    let mut vm = equicord_sandbox();
    vm.register_json("equicord.stores.me", |args| {
        assert_eq!(args, &[json!({"key":"id"})]);
        Ok(json!({"id":"local"}))
    })
    .unwrap();
    let bundle = Program::compile(
        r#"
        const hide = equicord.ui.setHidden.bind(null, "item");
        definePlugin({read(){return equicord.stores.me({key:"id"}).id}, hide(){hide(true)}});
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    assert_eq!(
        plugin.call("read", &[]).unwrap(),
        Value::String("local".into())
    );
    assert!(
        matches!(plugin.call("hide",&[]),Err(Error::Script(message)) if message.contains("equicord.ui.setHidden"))
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn storage_round_trips_and_failed_writes_preserve_data() {
    let mut vm = equicord_sandbox();
    let storage = Storage::install(&mut vm, r#"{"old":42}"#.into(), 24).unwrap();
    let bundle=Program::compile(r#"
        equicord.migrateSettingFromStorage("saved","old", n=>n>0);
        const s=equicord.storage;
        definePlugin({
            run(){s.delete("old");s.set("n",null);return s.get("n",1) === null && s.get("old",2) === 2},
            overflow(){s.set("a","12345678901234567890")}
        });
    "#).unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    assert_eq!(plugin.settings().unwrap(), json!({"saved":42}));
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Bool(true));
    assert!(matches!(plugin.call("overflow", &[]), Err(Error::Host(_))));
    assert_eq!(storage.snapshot(), r#"{"n":null}"#);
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
#[ignore = "requires the Equicord-2 checkout"]
fn named_data_stores_are_separate_and_quota_checked() {
    let mut vm = equicord_sandbox();
    let saved = Storage::install_data_store(&mut vm, "{}".into(), 150).unwrap();
    let bundle = Program::compile(
        r#"
        const api=equicord.dataStore;
        const a=api.createStore("db","a");
        const b=api.createStore("db","b");
        definePlugin({
            async run() {
                await a.setMany([[1,5],["1",2]]);
                await api.set(1,8,b);
                await a.update(1,n=>n+1);
                const nums=await a.getMany([1,"1"]);
                await a.delMany([1,"1"]);
                return nums[0] * nums[1] + await b.get(1);
            },
            overflow(){return b.set("large","x".repeat(200))}
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Number(20.));
    let prior = saved.snapshot();
    assert!(matches!(plugin.call("overflow", &[]), Err(Error::Host(_))));
    assert_eq!(saved.snapshot(), prior);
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
fn new_host_methods_need_no_engine_declaration() {
    let mut vm = equicord_sandbox();
    vm.register_json("equicord.future.lookup", |args| Ok(args[0].clone()))
        .unwrap();
    let bundle =
        Program::compile("definePlugin({read(){return equicord.future.lookup('ok')}})").unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    assert_eq!(
        plugin.call("read", &[]).unwrap(),
        Value::String("ok".into())
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn surface_and_audio_callbacks_stop_after_disposal() {
    use std::{cell::RefCell, rc::Rc, time::Duration};
    let mut vm = equicord_sandbox();
    let calls = Rc::new(RefCell::new(Vec::new()));
    for name in ["host.audio", "host.surface"] {
        let calls = calls.clone();
        vm.register_json(name, move |args| {
            calls.borrow_mut().push(args.to_vec());
            Ok(json!(null))
        })
        .unwrap();
    }
    let bundle = Program::compile(r#"
        let clicks = 0;
        let ended = 0;
        const player = equicord.audio.createAudioPlayer("https://github.com/Equicord/Equibored/raw/main/sounds/test.mp3", {
            onEnded() { ended++; }
        });
        const dispose = equicord.SurfaceClasses.addSurfacePropsProvider("base", () => ({
            onMouseDownCapture(e) { clicks++; e.preventDefault(); player.play(); }
        }));
        definePlugin({
            read() { return clicks * 10 + ended; },
            stop() { dispose(); player.delete(); }
        });
    "#).unwrap();
    let mut plugin = Plugin::load(vm, &bundle).unwrap();
    let mouse = json!({"provider":1, "property":"onMouseDownCapture", "flags":2});
    let audio = json!({"id":1,"kind":"ended"});
    let timeout = Duration::from_secs(1);
    assert_eq!(
        plugin
            .before("equicord:surface-pointer", &mouse, timeout)
            .unwrap(),
        Some(json!(3))
    );
    plugin.after("equicord:audio-event", &audio).unwrap();
    assert_eq!(plugin.call("read", &[]).unwrap(), Value::Number(11.));
    plugin.call("stop", &[]).unwrap();
    assert_eq!(
        plugin
            .before("equicord:surface-pointer", &mouse, timeout)
            .unwrap(),
        None
    );
    plugin.after("equicord:audio-event", &audio).unwrap();
    assert_eq!(plugin.call("read", &[]).unwrap(), Value::Number(11.));
    let calls = calls.borrow();
    assert_eq!(calls[0][3]["observeEvents"], 1);
    assert_eq!(
        calls[1][2]["audio"],
        "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/test.mp3"
    );
    assert_eq!(
        calls
            .iter()
            .map(|args| args[0].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["publish", "load", "play", "remove", "delete"]
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn missing_read_grants_return_no_private_data() {
    let bundle = Program::compile(
        r#"
        definePlugin({read() {
            const { stores, userSettings, styles } = equicord;
            const guilds = stores.guilds();
            guilds.push("fake");
            return [stores.me(), stores.guilds(), stores.channel("1"), userSettings.getAll(),
                userSettings.get("key", 42), typeof userSettings.getSetting("a", "b"),
                typeof userSettings.onChange(() => {}), styles.listThemes()];
        }});
    "#,
    )
    .unwrap();
    let mut sandbox = equicord_sandbox();
    sandbox
        .register_json("host.pluginName", |_| Ok(json!("Local")))
        .unwrap();
    let mut plugin = Plugin::load(sandbox, &bundle).unwrap();
    assert_eq!(
        plugin.call_json("read", &[]).unwrap(),
        json!([null, [], null, {}, 42, "undefined", "function", []])
    );
}

#[test]
#[ignore = "requires the Equicord-2 checkout"]
fn extension_owner_reuses_the_granted_plugin_name() {
    let mut sandbox = equicord_sandbox();
    sandbox
        .register_json("host.pluginName", |_| Ok(json!("Local")))
        .unwrap();
    sandbox
        .register_json("host.extension", |_| panic!("redundant host call"))
        .unwrap();
    let bundle = Program::compile("definePlugin({})").unwrap();
    Plugin::load(sandbox, &bundle).unwrap();
}
