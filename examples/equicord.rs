use serde_json::{Value as Json, json};
use stardust::{Limits, Plugin, Program, Sandbox, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};

const ALL_METHODS: &[&str] = &[
    "host.audioNames",
    "host.audioOp",
    "host.audioType",
    "host.badgeOp",
    "host.callNative",
    "host.clearTimer",
    "host.cloudRequest",
    "host.dataStoreOp",
    "host.defineSettings",
    "host.dispatchLocal",
    "host.extensionOp",
    "host.fetch",
    "host.frecencyOp",
    "host.gatewayOpName",
    "host.generateId",
    "host.getSetting",
    "host.getUser",
    "host.iconNames",
    "host.image",
    "host.listCommands",
    "host.localSocketOp",
    "host.log",
    "host.memberDecoratorOp",
    "host.modalOp",
    "host.natives",
    "host.noticeOp",
    "host.notificationOp",
    "host.overlay",
    "host.pickFile",
    "host.pickFiles",
    "host.pluginInfo",
    "host.publishSurfaceProps",
    "host.readStorage",
    "host.readUpload",
    "host.registerCommand",
    "host.removeSurfaceProvider",
    "host.request",
    "host.requestId",
    "host.requestSurfaceRefresh",
    "host.restartTimer",
    "host.saveBytes",
    "host.saveFile",
    "host.sendBotMessage",
    "host.sendGateway",
    "host.setSetting",
    "host.setTimer",
    "host.settingsOp",
    "host.settingsTab",
    "host.soundpackMap",
    "host.soundpacks",
    "host.storeQuery",
    "host.styleOp",
    "host.subscribe",
    "host.surfaceClassesAvailable",
    "host.surfaceData",
    "host.syncOp",
    "host.takeCommandArgs",
    "host.takeUploadChunk",
    "host.unregisterCommand",
    "host.unsubscribe",
    "host.updateMessage",
    "host.userSettingsOp",
    "host.writeStorage",
    "host.zip",
];

#[derive(Default)]
struct MockHost {
    next_id: u32,
    settings: HashMap<String, Json>,
    storage: String,
    data_stores: HashMap<String, HashMap<String, Json>>,
}

impl MockHost {
    fn call(&mut self, owner: &str, method: &str, args: &[Json]) -> Json {
        match method {
            "host.natives" | "host.audioNames" | "host.iconNames" | "host.soundpacks" => json!([]),
            "host.soundpackMap" => json!("{}"),
            "host.audioType" => json!(null),
            "host.getSetting" => {
                let key = args.first().and_then(Json::as_str).unwrap_or_default();
                let full = format!("plugins.{owner}.{key}");
                self.settings
                    .get(&full)
                    .map(|v| json!(v.to_string()))
                    .unwrap_or(Json::Null)
            }
            "host.setSetting" => {
                let key = args.first().and_then(Json::as_str).unwrap_or_default();
                let raw = args.get(1).and_then(Json::as_str).unwrap_or("null");
                if let Ok(val) = serde_json::from_str::<Json>(raw) {
                    self.settings.insert(format!("plugins.{owner}.{key}"), val);
                }
                json!(true)
            }
            "host.settingsOp" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let payload: Json = args
                    .get(1)
                    .and_then(Json::as_str)
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let path = payload["path"].as_str().unwrap_or_default();
                let res = match op {
                    "get" => {
                        if let Some(val) = self.settings.get(path) {
                            json!({ "value": val })
                        } else if path == "plugins"
                            || path == "uiElements"
                            || path.starts_with("plugins.") && path.matches('.').count() == 1
                        {
                            json!({ "node": true })
                        } else if path.ends_with(".enabled") {
                            json!({ "value": false })
                        } else {
                            json!({ "node": false })
                        }
                    }
                    "set" => {
                        self.settings
                            .insert(path.to_owned(), payload["value"].clone());
                        json!(null)
                    }
                    "delete" => {
                        self.settings.remove(path);
                        json!(null)
                    }
                    "keys" | "stored" => json!({ "value": [] }),
                    _ => json!(null),
                };
                json!(res.to_string())
            }
            "host.readStorage" => json!(if self.storage.is_empty() {
                "{}"
            } else {
                &self.storage
            }),
            "host.writeStorage" => {
                if let Some(s) = args.first().and_then(Json::as_str) {
                    self.storage = s.to_owned();
                }
                json!(true)
            }
            "host.dataStoreOp" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let payload: Json = args
                    .get(1)
                    .and_then(Json::as_str)
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let store = payload["store"].as_str().unwrap_or("default").to_owned();
                let map = self.data_stores.entry(store).or_default();
                let res = match op {
                    "get" => {
                        json!({ "value": map.get(payload["key"].as_str().unwrap_or_default()).cloned() })
                    }
                    "set" => {
                        map.insert(
                            payload["key"].as_str().unwrap_or_default().to_owned(),
                            payload["value"].clone(),
                        );
                        json!({ "ok": true })
                    }
                    "del" => {
                        map.remove(payload["key"].as_str().unwrap_or_default());
                        json!({ "ok": true })
                    }
                    "keys" => json!({ "keys": map.keys().collect::<Vec<_>>() }),
                    "entries" => json!({ "entries": map.iter().collect::<Vec<_>>() }),
                    "clear" => {
                        map.clear();
                        json!({ "ok": true })
                    }
                    _ => json!({ "ok": true }),
                };
                json!(res.to_string())
            }
            "host.storeQuery" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let res = match op {
                    "me" => json!({ "id": "12345678912345678", "username": "offline" }),
                    "guilds" | "channels" | "friends" | "blocked" | "cachedDmSummaries"
                    | "unreadChannels" | "voiceChannelUsers" | "messages" => json!([]),
                    "status" => json!({ "status": "online", "activities": [] }),
                    "windowFocused" => json!(false),
                    _ => json!(null),
                };
                json!(res.to_string())
            }
            "host.userSettingsOp" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let res = match op {
                    "getAll" => json!({ "value": { "status": "online", "theme": "dark" } }),
                    _ => json!({ "value": null }),
                };
                json!(res.to_string())
            }
            "host.styleOp" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let res = match op {
                    "listThemes" => json!({ "value": ["nord.theme.css"] }),
                    "getQuickCss" | "readTheme" => json!({ "value": "" }),
                    _ => json!({ "ok": true }),
                };
                json!(res.to_string())
            }
            "host.extensionOp" => {
                let op = args.first().and_then(Json::as_str).unwrap_or_default();
                let res = match op {
                    "list" => json!([]),
                    _ => json!({ "ok": true }),
                };
                json!(res.to_string())
            }
            "host.setTimer" | "host.requestId" => {
                self.next_id += 1;
                json!(self.next_id)
            }
            "host.generateId" => {
                self.next_id += 1;
                json!(format!("id-{}", self.next_id))
            }
            "host.listCommands" | "host.takeCommandArgs" => json!("[]"),
            "host.pluginInfo" => {
                if args.first().is_none_or(Json::is_null) {
                    json!("[]")
                } else {
                    json!("null")
                }
            }
            "host.surfaceClassesAvailable" => json!(true),
            "host.surfaceData" => json!("{}"),
            "host.gatewayOpName" => json!(null),
            "host.badgeOp"
            | "host.memberDecoratorOp"
            | "host.noticeOp"
            | "host.notificationOp"
            | "host.modalOp"
            | "host.frecencyOp"
            | "host.syncOp"
            | "host.audioOp"
            | "host.localSocketOp"
            | "host.callNative"
            | "host.sendGateway"
            | "host.sendBotMessage"
            | "host.updateMessage" => json!("{}"),
            "host.takeUploadChunk" | "host.zip" => json!(""),
            "host.publishSurfaceProps" => json!(null),
            _ => json!(null),
        }
    }
}

fn prelude_source(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let bridge = root.join("crates/equicord-loader/src/bridge");
    let adapter = fs::read_to_string(bridge.join("stardust/adapter.js"))?;
    let prelude = fs::read_to_string(bridge.join("prelude.js"))?;
    Ok(format!(
        "((__equicordPrelude) => {{\n{adapter}\n}})(\n{prelude}\n);"
    ))
}

fn manifest_for(name: &str, bundle: &str) -> Json {
    let plugin_name = bundle
        .lines()
        .find_map(|line| line.strip_prefix("// @name "))
        .unwrap_or(name);
    json!({ "name": plugin_name })
}

fn train_worker(
    root: &Path,
    prelude: &str,
    worker_exe: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let cases = [
        (
            "iLoveSpam",
            "USER_UPDATE",
            json!({"flags": 1048580, "public_flags": 1048576}),
            json!({"flags": 4, "public_flags": 0}),
        ),
        (
            "experiments",
            "READY",
            json!({"user": {"flags": 16}}),
            json!({"user": {"flags": 17}}),
        ),
        (
            "imageLink",
            "MESSAGE_CREATE",
            json!({
                "content": "https://example.invalid/image.png",
                "embeds": [{"type": "image", "url": "https://example.invalid/image.png"}],
                "attachments": [],
                "author": {"id": "1"}
            }),
            json!(null),
        ),
    ];

    for (name, event, payload, expected) in cases {
        let source = fs::read_to_string(root.join(format!("dist/plugins/{name}.js")))?;
        let manifest = manifest_for(name, &source);
        let owner = manifest["name"].as_str().unwrap_or(name).to_owned();
        let mut host = MockHost::default();
        let mut child = Command::new(worker_exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());

        let mut exchange = |req: Json| -> Result<Json, Box<dyn std::error::Error>> {
            serde_json::to_writer(&mut stdin, &req)?;
            writeln!(stdin)?;
            stdin.flush()?;
            loop {
                let mut line = String::new();
                if stdout.read_line(&mut line)? == 0 {
                    return Err(format!("worker closed unexpectedly during {name}").into());
                }
                let msg: Json = serde_json::from_str(&line)?;
                if let Some(method) = msg["call"].as_str() {
                    let args = msg["args"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let reply = host.call(&owner, method, args);
                    serde_json::to_writer(&mut stdin, &("reply", true, reply))?;
                    writeln!(stdin)?;
                    stdin.flush()?;
                    continue;
                }
                if msg.get("settings").is_some() || msg.get("rejection").is_some() {
                    continue;
                }
                if let Some(err) = msg["error"].as_str() {
                    return Err(format!("{name}: worker error: {err}").into());
                }
                return Ok(msg.get("value").cloned().unwrap_or(Json::Null));
            }
        };

        exchange(json!(["load", source, [manifest, ALL_METHODS, prelude]]))?;
        let ready = exchange(json!(["call", "ready", []]))?;
        if ready != Json::Bool(true) {
            return Err(format!("{name}: ready returned {ready}").into());
        }
        exchange(json!(["call", "begin", []]))?;
        let data = payload.to_string();
        for i in 0..1000 {
            let answer = exchange(json!(["call", "before", [event, data]]))?;
            if i == 0 && !expected.is_null() {
                let parsed: Json = serde_json::from_str(
                    answer
                        .as_str()
                        .ok_or_else(|| format!("{name}: expected replacement JSON"))?,
                )?;
                if parsed != expected {
                    return Err(
                        format!("{name}: unexpected output {parsed}, expected {expected}").into(),
                    );
                }
            }
        }
        exchange(json!(["stop"]))?;
        drop(stdin);
        let status = child.wait()?;
        if !status.success() {
            return Err(format!("{name}: worker exited with {status}").into());
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("pass the Equicord directory")?,
    );
    let worker_exe = std::env::args_os().nth(2).map(PathBuf::from);
    let prelude_src = prelude_source(&root)?;
    let prelude = Program::compile(&prelude_src)?;
    let mut lifecycle = BTreeMap::<String, Vec<String>>::new();
    let mut total = 0;
    let mut checks: BTreeMap<_, _> = [
        (
            "experiments",
            "READY",
            json!({"user": {"flags": 16}}),
            json!({"user": {"flags": 17}}),
        ),
        (
            "iLoveSpam",
            "USER_UPDATE",
            json!({"flags": 1048580, "public_flags": 1048576}),
            json!({"flags": 4, "public_flags": 0}),
        ),
        (
            "disableCameras",
            "READY",
            json!({"user": {"id": "me"}, "guilds": [{"voice_states": [{"user_id": "me", "self_video": true}, {"user_id": "other", "self_video": true}]}]}),
            json!({"user": {"id": "me"}, "guilds": [{"voice_states": [{"user_id": "me", "self_video": true}, {"user_id": "other", "self_video": false}]}]}),
        ),
    ]
    .into_iter()
    .map(|(name, event, input, output)| (name, (event, input, output)))
    .collect();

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
        let manifest = manifest_for(name, &bundle);
        let owner = manifest["name"].as_str().unwrap_or(name).to_owned();
        total += 1;
        let program = Program::compile(&bundle).map_err(|e| format!("{name}: {e}"))?;
        let mut sandbox = Sandbox::new(Limits::default())?
            .with_registration_budget(4_000_000)
            .with_prelude(&prelude);
        let state = Rc::new(RefCell::new(MockHost::default()));
        for &method in ALL_METHODS {
            let state = state.clone();
            let owner = owner.clone();
            sandbox.register_json(method, move |args| {
                Ok(state.borrow_mut().call(&owner, method, args))
            })?;
        }
        let mut plugin = Plugin::load_with_settings(sandbox, &program, &manifest, &json!({}))
            .map_err(|e| format!("{name}: {e}"))?;
        if plugin.call("ready", &[])? != Value::Bool(true) {
            lifecycle
                .entry("never called definePlugin".to_owned())
                .or_default()
                .push(name.to_owned());
            continue;
        }
        if let Err(error) = plugin.call("begin", &[]) {
            lifecycle
                .entry(format!("start: {error}"))
                .or_default()
                .push(name.to_owned());
            continue;
        }
        if let Some((event, input, expected)) = checks.remove(name) {
            let out = plugin.call(
                "before",
                &[
                    Value::String(event.into()),
                    Value::String(input.to_string().into()),
                ],
            )?;
            let Value::String(text) = out else {
                return Err(format!("{name}: expected replacement string, got {out:?}").into());
            };
            let parsed: Json = serde_json::from_str(&text)?;
            assert_eq!(parsed, expected, "{name}");
            let second = plugin.call(
                "before",
                &[
                    Value::String(event.into()),
                    Value::String(expected.to_string().into()),
                ],
            )?;
            assert_eq!(second, Value::Undefined, "{name} changed the event twice");
            println!("{name} passed");
        }
        if let Err(error) = plugin.call("stop", &[]) {
            lifecycle
                .entry(format!("stop: {error}"))
                .or_default()
                .push(name.to_owned());
        }
    }

    let failed: usize = lifecycle.values().map(Vec::len).sum();
    println!(
        "{}/{total} plugins completed start and stop",
        total - failed
    );
    for (reason, names) in lifecycle {
        println!("{reason} ({})", names.join(", "));
    }
    if failed != 0 {
        return Err(format!("{failed} plugins failed startup or shutdown").into());
    }
    if !checks.is_empty() {
        return Err(format!("missing hook checks for {:?}", checks.keys()).into());
    }
    if let Some(worker_exe) = worker_exe {
        train_worker(&root, &prelude_src, &worker_exe)?;
        println!("worker training passed");
    }
    Ok(())
}
