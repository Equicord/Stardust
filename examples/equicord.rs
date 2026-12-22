use serde_json::{Value as Json, json};
use stardust::{Error, Limits, Plugin, Program, Sandbox, Storage, Value};
use std::{cell::RefCell, collections::BTreeMap, fs, path::PathBuf, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("pass the Equicord directory")?,
    );
    let bridge = root.join("crates/equicord-loader/src/bridge/stardust");
    let prelude = Program::compile(
        &(fs::read_to_string(bridge.join("fetch.js"))?
            + "\n"
            + &fs::read_to_string(bridge.join("prelude.js"))?
            + "\n"
            + &fs::read_to_string(bridge.join("optional.js"))?),
    )?;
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
            Sandbox::new(Limits::default())?
                .with_registration_budget(4_000_000)
                .with_prelude(&prelude),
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
                        | (_, "equicord.storage.get is not granted")
                        | (
                            "betterImageEditor",
                            "equicord.dataStore.createStore is not granted"
                        )
                ) =>
            {
                let mut sandbox = Sandbox::new(Limits::default())?
                    .with_registration_budget(4_000_000)
                    .with_prelude(&prelude);
                if reason == "equicord.storage.get is not granted" {
                    Storage::install(&mut sandbox, "{}".into(), 1024 * 1024)?;
                } else if name == "customSounds" {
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
        let mut sandbox = Sandbox::new(Limits::default())?
            .with_registration_budget(4_000_000)
            .with_prelude(&prelude);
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
        let owner = name.to_owned();
        let refreshes = RefCell::new(Vec::new());
        let entries = RefCell::new(BTreeMap::<(String, String, String), Json>::new());
        sandbox.register_json("host.extension", move |args| {
            let [Json::String(action), payload] = args else {
                return Err(Error::Host("invalid extension request".into()));
            };
            let slot = payload["slot"].as_str().unwrap_or("profile_section");
            let target = payload["target"].as_str().unwrap_or_default();
            let id = payload["id"].as_str().unwrap_or_default();
            let key = (slot.to_owned(), target.to_owned(), id.to_owned());
            let mut entries = entries.borrow_mut();
            match action.as_str() {
                "setHidden" => {
                    let Some(row) = entries.get_mut(&key) else {
                        return Ok(json!(false));
                    };
                    row["hidden"] = payload["hidden"].clone();
                    Ok(json!(true))
                }
                "refreshMembers" => {
                    refreshes.borrow_mut().push(payload["userId"].clone());
                    Ok(json!(true))
                }
                "owner" => Ok(json!(owner)),
                "register" | "addProfileSection" if !id.is_empty() => {
                    let entry = json!({
                        "owner": owner, "slot": slot, "target": target, "id": id,
                        "meta": payload["meta"], "hidden": false
                    });
                    entries.insert(key, entry);
                    Ok(json!(true))
                }
                "update" => {
                    let Some(row) = entries.get_mut(&key) else {
                        return Ok(json!(false));
                    };
                    if let (Some(meta), Some(patch)) =
                        (row["meta"].as_object_mut(), payload["meta"].as_object())
                    {
                        meta.extend(patch.clone());
                    }
                    Ok(json!(true))
                }
                "list" => Ok(Json::Array(
                    entries
                        .values()
                        .filter(|row| row["slot"] == slot && row["target"] == target)
                        .cloned()
                        .collect(),
                )),
                "unregister" | "removeProfileSection" => Ok(json!(entries.remove(&key).is_some())),
                _ => Err(Error::Host(format!(
                    "unsupported extension action {action}"
                ))),
            }
        })?;
        let owner = bundle
            .lines()
            .find_map(|line| line.strip_prefix("// @name "))
            .unwrap_or(name)
            .to_owned();
        sandbox.register_json("host.pluginName", move |_| Ok(json!(owner)))?;
        let settings = json!({"status":"online","theme":"dark"});
        sandbox.register_json("host.userSettings", move |args| match args {
            [Json::String(op)] if op == "getAll" => Ok(settings.clone()),
            [Json::String(op), Json::String(key)] if op == "get" => Ok(settings[key].clone()),
            [Json::String(op), Json::String(group), Json::String(key)] if op == "getSetting" => {
                Ok(settings[group][key].clone())
            }
            _ => Err(Error::Host("invalid settings request".into())),
        })?;
        sandbox.register_json("equicord.styles.listThemes", |_| {
            Ok(json!(["nord.theme.css", "dracula.theme.css"]))
        })?;
        let surfaces = RefCell::new(BTreeMap::new());
        sandbox.register_json("host.surface", move |args| {
            match args {
                [Json::String(action), _] if action == "available" => return Ok(json!(true)),
                [Json::String(action), Json::String(_)] if action == "data" => {
                    return Ok(json!({}));
                }
                [Json::String(action), Json::String(_)] if action == "refresh" => {
                    return Ok(Json::Null);
                }
                _ => {}
            }
            let [Json::String(action), Json::String(surface), id, props] = args else {
                return Err(Error::Host("invalid surface".into()));
            };
            let key = (surface.clone(), id.to_string());
            match action.as_str() {
                "publish" => {
                    surfaces.borrow_mut().insert(key, props.clone());
                }
                "remove" => {
                    surfaces.borrow_mut().remove(&key);
                }
                _ => return Err(Error::Host("unknown surface operation".into())),
            }
            Ok(json!(null))
        })?;
        let players = RefCell::new(BTreeMap::new());
        sandbox.register_json("host.audio", move |args| {
            let [Json::String(action), id, body] = args else {
                return Err(Error::Host("invalid audio request".into()));
            };
            let id = id.to_string();
            match action.as_str() {
                "load" => {
                    players.borrow_mut().insert(id, body.clone());
                }
                "delete" if players.borrow_mut().remove(&id).is_some() => {}
                _ => return Err(Error::Host("invalid offline audio action".into())),
            }
            Ok(json!(null))
        })?;
        let enabled = [name.to_owned()];
        sandbox.register_json("equicord.PluginManager.isPluginEnabled", move |args| {
            Ok(json!(
                enabled.iter().any(|n| args.first() == Some(&json!(n)))
            ))
        })?;
        let notifications = RefCell::new(Vec::new());
        sandbox.register_json("equicord.notifications.show", move |args| {
            let [msg] = args else {
                return Err(Error::Host("expected notification".into()));
            };
            let mut saved = notifications.borrow_mut();
            saved.push(msg.clone());
            Ok(json!(saved.len()))
        })?;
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
            let payload: Json =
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
        "{}/{total} completed start and stop with registration grants, {}/{total} with offline host grants",
        total - retried,
        total - failed
    );
    for (reason, names) in lifecycle {
        println!("{reason} ({})", names.join(", "));
    }
    if failed != 0 {
        return Err(format!("{failed} plugins failed offline startup or shutdown").into());
    }
    if !checks.is_empty() {
        return Err(format!("missing hook checks for {:?}", checks.keys()).into());
    }
    Ok(())
}
