use serde_json::{Value as Json, json};
use stardust::{Limits, Program, Sandbox};
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

pub fn equicord_sandbox() -> Sandbox {
    let root =
        PathBuf::from(std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into()));
    let bridge = root.join("crates/equicord-loader/src/bridge");
    let adapter = std::fs::read_to_string(bridge.join("stardust/adapter.js")).unwrap();
    let prelude = std::fs::read_to_string(bridge.join("prelude.js")).unwrap();
    let source = format!("((__equicordPrelude) => {{\n{adapter}\n}})(\n{prelude}\n);");
    let prelude = Program::compile(&source).unwrap();
    let mut sandbox = Sandbox::new(Limits::default())
        .unwrap()
        .with_prelude(&prelude);
    sandbox
        .register_json("host.natives", |_| Ok(json!([])))
        .unwrap();
    sandbox
        .register_json("host.defineSettings", |_| Ok(json!(null)))
        .unwrap();
    sandbox
}

#[allow(dead_code)]
pub fn equicord_full_sandbox(
    owner: &str,
    initial_settings: &[(&str, Json)],
    skip: &[&str],
) -> Sandbox {
    let mut sandbox = equicord_sandbox().with_registration_budget(4_000_000);
    let mut map = HashMap::new();
    for (k, v) in initial_settings {
        map.insert(format!("plugins.{owner}.{k}"), v.clone());
    }
    let settings = Rc::new(RefCell::new(map));
    let storage = Rc::new(RefCell::new("{}".to_owned()));
    let next_id = Rc::new(RefCell::new(0u32));
    let owner = owner.to_owned();

    let methods = [
        "host.audioNames",
        "host.audioOp",
        "host.audioType",
        "host.badgeOp",
        "host.callNative",
        "host.clearTimer",
        "host.cloudRequest",
        "host.dataStoreOp",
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

    for method in methods {
        if skip.contains(&method) {
            continue;
        }
        let settings = settings.clone();
        let storage = storage.clone();
        let next_id = next_id.clone();
        let owner = owner.clone();
        sandbox
            .register_json(method, move |args| {
                let value = match method {
                    "host.audioNames" | "host.iconNames" | "host.soundpacks" => json!([]),
                    "host.soundpackMap" | "host.surfaceData" => json!("{}"),
                    "host.getSetting" => {
                        let key = args.first().and_then(Json::as_str).unwrap_or_default();
                        settings
                            .borrow()
                            .get(&format!("plugins.{owner}.{key}"))
                            .map(|v| json!(v.to_string()))
                            .unwrap_or(Json::Null)
                    }
                    "host.setSetting" => {
                        let key = args.first().and_then(Json::as_str).unwrap_or_default();
                        let raw = args.get(1).and_then(Json::as_str).unwrap_or("null");
                        if let Ok(v) = serde_json::from_str::<Json>(raw) {
                            settings
                                .borrow_mut()
                                .insert(format!("plugins.{owner}.{key}"), v);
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
                                if let Some(val) = settings.borrow().get(path) {
                                    json!({ "value": val })
                                } else if path == "plugins"
                                    || path == "uiElements"
                                    || path.starts_with("plugins.")
                                        && path.matches('.').count() == 1
                                {
                                    json!({ "node": true })
                                } else if path.ends_with(".enabled") {
                                    json!({ "value": false })
                                } else {
                                    json!({ "node": false })
                                }
                            }
                            "set" => {
                                settings
                                    .borrow_mut()
                                    .insert(path.to_owned(), payload["value"].clone());
                                json!(null)
                            }
                            "keys" | "stored" => json!({ "value": [] }),
                            _ => json!(null),
                        };
                        json!(res.to_string())
                    }
                    "host.readStorage" => json!(storage.borrow().clone()),
                    "host.writeStorage" => {
                        if let Some(s) = args.first().and_then(Json::as_str) {
                            *storage.borrow_mut() = s.to_owned();
                        }
                        json!(true)
                    }
                    "host.storeQuery" => {
                        let op = args.first().and_then(Json::as_str).unwrap_or_default();
                        let res = match op {
                            "me" => json!({ "id": "1", "username": "offline" }),
                            "guilds" | "channels" | "friends" | "blocked" | "cachedDmSummaries"
                            | "unreadChannels" | "voiceChannelUsers" | "messages" => json!([]),
                            "status" => json!({ "status": "online", "activities": [] }),
                            "windowFocused" => json!(false),
                            _ => json!(null),
                        };
                        json!(res.to_string())
                    }
                    "host.pluginInfo" => {
                        if args.first().is_none_or(Json::is_null) {
                            json!("[]")
                        } else {
                            json!("null")
                        }
                    }
                    "host.userSettingsOp" => json!(r#"{"value":null}"#),
                    "host.styleOp" | "host.extensionOp" | "host.dataStoreOp" => {
                        let op = args.first().and_then(Json::as_str).unwrap_or_default();
                        if method == "host.extensionOp" && op == "list" {
                            json!("[]")
                        } else if method == "host.styleOp" && op == "listThemes" {
                            json!(r#"{"value":[]}"#)
                        } else {
                            json!(r#"{"ok":true}"#)
                        }
                    }
                    "host.setTimer" | "host.requestId" => {
                        let mut id = next_id.borrow_mut();
                        *id += 1;
                        json!(*id)
                    }
                    "host.generateId" => {
                        let mut id = next_id.borrow_mut();
                        *id += 1;
                        json!(format!("id-{}", *id))
                    }
                    "host.listCommands" | "host.takeCommandArgs" => json!("[]"),
                    "host.surfaceClassesAvailable" => json!(true),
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
                    _ => json!(null),
                };
                Ok(value)
            })
            .unwrap();
    }
    sandbox
}
