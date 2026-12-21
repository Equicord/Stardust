use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Storage, Value};
use std::{cell::RefCell, collections::BTreeMap, fs, path::PathBuf, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("pass the Equicord directory")?,
    );
    let prelude = Program::compile(&fs::read_to_string(
        root.join("crates/equicord-loader/src/bridge/stardust/prelude.js"),
    )?)?;
    let mut lifecycle = BTreeMap::<String, Vec<String>>::new();
    let mut registered = 0;
    let mut granted = 0;
    let mut retried = 0;
    let mut total = 0;
    let mut checks=[
        ("alwaysAnimate", "USER_SETTINGS_UPDATE", json!({"animate_emoji":false,"animate_stickers":2}),json!({"animate_emoji":true,"animate_stickers":0})),
        ("experiments","READY", json!({"user":{"flags":16}}),json!({"user":{"flags":17}})),
        ("iLoveSpam","USER_UPDATE", json!({"flags":1048580,"public_flags":1048576}),json!({"flags":4,"public_flags":0})),
        ("disableCameras","READY",json!({"user":{"id":"me"},"guilds":[{"voice_states":[{"user_id":"me","self_video":true},{"user_id":"other","self_video":true}]}]}),json!({"user":{"id":"me"},"guilds":[{"voice_states":[{"user_id":"me","self_video":true},{"user_id":"other","self_video":false}]}]})),
    ].into_iter().map(|(name,event,input,output)|(name,(event,input,output))).collect::<BTreeMap<_,_>>();
    for entry in fs::read_dir(root.join("dist/plugins"))? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "js") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("invalid plugin filename")?;
        let bundle = fs::read_to_string(&path)?;
        total += 1;
        let program = Program::compile(&bundle).map_err(|e| format!("{name}: {e}"))?;
        let mut plugin = match Plugin::load(
            Sandbox::new(Limits::default())?.with_prelude(&prelude),
            &program,
        ) {
            Ok(plugin) => {
                registered += 1;
                plugin
            }
            Err(stardust::Error::Script(reason))
                if matches!(
                    (name, reason.as_str()),
                    ("customSounds", "equicord.audio.soundpacks is not granted")
                        | (
                            "betterImageEditor",
                            "equicord.dataStore.createStore is not granted"
                        )
                ) =>
            {
                let mut sandbox = Sandbox::new(Limits::default())?.with_prelude(&prelude);
                if name == "customSounds" {
                    sandbox
                        .register_json("equicord.audio.soundpacks", |_| Ok(json!(["test_pack"])))?;
                } else {
                    stardust::Storage::install_data_store(&mut sandbox, "{}".into(), 1024 * 1024)?;
                }
                let plugin = Plugin::load(sandbox, &program)?;
                granted += 1;
                println!("{name} registered with an offline grant");
                plugin
            }
            Err(e) => return Err(format!("{name}: {e}").into()),
        };
        if let Some((event, input, expected)) = checks.remove(name) {
            let timeout = Duration::from_millis(100);
            assert_eq!(
                plugin.before(event, &input, timeout)?,
                Some(expected.clone()),
                "{name}"
            );
            assert_eq!(
                plugin.before(event, &expected, timeout)?,
                None,
                "{name} changed the event twice"
            );
            println!("{name} passed");
        }

        if ["start", "stop"]
            .into_iter()
            .all(|method| plugin.call_optional(method, &[]).is_ok())
        {
            continue;
        }
        retried += 1;
        let mut sandbox = Sandbox::new(Limits::default())?.with_prelude(&prelude);
        Storage::install(&mut sandbox, "{}".into(), 1024 * 1024)?;
        Storage::install_data_store(&mut sandbox, "{}".into(), 1024 * 1024)?;
        sandbox.register_json("equicord.audio.soundpacks", |_| Ok(json!(["test_pack"])))?;
        sandbox.register_json("equicord.stores.me", |_| {
            Ok(json!({"id":"12345678912345678","username":"offline"}))
        })?;
        for store in [
            "guilds",
            "channels",
            "friends",
            "blocked",
            "cachedDmSummaries",
            "unreadChannels",
            "voiceChannelUsers",
        ] {
            sandbox.register_json(&format!("equicord.stores.{store}"), |_| Ok(json!([])))?;
        }
        sandbox.register_json("equicord.stores.status", |_| {
            Ok(json!({"status":"online","activities":[]}))
        })?;
        sandbox.register_json("equicord.stores.activeChannelId", |_| Ok(json!(null)))?;
        sandbox.register("equicord.stores.voiceState", |_| Ok(Value::Undefined))?;
        let plugin_name = name.to_owned();
        sandbox.register("host.log", move |args| {
            let [Value::String(level), Value::String(message)] = args else {
                return Err(Error::Host("expected log level and message".into()));
            };
            eprintln!(
                "{plugin_name} {level}: {:?}",
                message.chars().take(200).collect::<String>()
            );
            Ok(Value::Undefined)
        })?;
        let styles = RefCell::new(BTreeMap::<String, (String, bool)>::new());
        sandbox.register("host.styleOp", move |args| {
            let [Value::String(action), Value::String(body)] = args else {
                return Err(Error::Host("expected style action and payload".into()));
            };
            let payload: serde_json::Value =
                serde_json::from_str(body).map_err(|err| Error::Host(err.to_string()))?;
            let id = payload["id"]
                .as_str()
                .ok_or_else(|| Error::Host("missing style ID".into()))?;
            let ok = match action.as_str() {
                "register" => {
                    let css = payload["css"]
                        .as_str()
                        .ok_or_else(|| Error::Host("missing stylesheet".into()))?;
                    styles
                        .borrow_mut()
                        .insert(id.to_owned(), (css.to_owned(), true));
                    true
                }
                "setEnabled" => {
                    if let Some((_, enabled)) = styles.borrow_mut().get_mut(id) {
                        *enabled = payload["enabled"]
                            .as_bool()
                            .ok_or_else(|| Error::Host("missing enabled flag".into()))?;
                        true
                    } else {
                        false
                    }
                }
                "unregister" => styles.borrow_mut().remove(id).is_some(),
                _ => return Err(Error::Host("unsupported style action".into())),
            };
            Ok(Value::String(json!({"ok":ok}).to_string()))
        })?;
        let mut plugin = Plugin::load(sandbox, &program)?;
        for method in ["start", "stop"] {
            if let Err(error) = plugin.call_optional(method, &[]) {
                lifecycle
                    .entry(format!("{method}: {error}"))
                    .or_default()
                    .push(name.to_owned());
                break;
            }
        }
    }
    println!(
        "{registered}/{total} registered by default, {}/{total} with offline grants",
        registered + granted
    );
    let failed: usize = lifecycle.values().map(Vec::len).sum();
    println!(
        "{}/{total} completed start and stop with registration grants, {}/{total} with offline stores and styles",
        total - retried,
        total - failed
    );
    for (reason, names) in lifecycle {
        println!("{reason} ({})", names.join(", "));
    }
    if !checks.is_empty() {
        return Err(format!("missing hook checks for {:?}", checks.keys()).into());
    }
    Ok(())
}
