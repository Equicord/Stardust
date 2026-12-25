use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
mod support;

#[test]
fn coercion() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for js in [
        r#"isNaN("unknown") && !isNaN("1234") && isFinite("3") && !isFinite(undefined)"#,
        r#"const p=new URLSearchParams({method:"list",user:"a b"}); `/?${p}` === "/?method=list&user=a+b" && String(p) === p.toString()"#,
        r#"const a=[1,null,[2,3],{}]; a.push(a); String(a)==="1,,2,3,[object Object],""#,
        r#"const t="{custom, friend, nick} [{display}] (@{user})"; t.split(/(?<!,\s*)\s+/).join("|")==="{custom, friend, nick}|[{display}]|(@{user})""#,
        r#""a bb c".split(/(\s+)/,3).join("|")==="a| |bb" && "abcd".split(/(?:)/).join("-")==="a-b-c-d""#,
        r#""/emojis/123.png".match(/\/emojis\/(\d+?)\.(png|webp|gif)/)[1]==="123" && "aba".match(/a/g).length===2"#,
        r#"String(new URL("https://example.org"))==="https://example.org/""#,
    ] {
        assert_eq!(vm.eval(js).unwrap(), Value::Bool(true), "{js}");
    }
}

#[test]
fn coercion_is_bounded() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("let a=[1];for(let i=0;i<30;i++)a=[a,a];String(a)"),
        Err(Error::HeapLimit | Error::InstructionLimit | Error::Timeout)
    ));
}

#[test]
#[ignore = "requires Equicord-2 bundles"]
fn messages_with_nicknames_and_emoji_links() {
    let root = std::path::PathBuf::from(
        std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into()),
    );
    for (file, name) in [
        ("showMeYourName", "ShowMeYourName"),
        ("fakeNitro", "FakeNitro"),
    ] {
        let sandbox = support::equicord_full_sandbox(name, &[], &[]);
        let program = Program::compile(
            &std::fs::read_to_string(root.join(format!("dist/plugins/{file}.js"))).unwrap(),
        )
        .unwrap();
        let mut plugin =
            Plugin::load_with_settings(sandbox, &program, &json!({"name": name}), &json!({}))
                .unwrap();
        assert_eq!(plugin.call("ready", &[]).unwrap(), Value::Bool(true));
        plugin.call("begin", &[]).unwrap();
        for (content, bot) in [
            ("hello there", false),
            ("bot message", true),
            (
                "https://cdn.discordapp.com/emojis/12345678901234567.png",
                false,
            ),
        ] {
            let data = json!({
                "content": content,
                "channel_id": "4",
                "guild_id": "5",
                "author": {"id": "3", "bot": bot, "discriminator": "1234", "username": "name", "global_name": "display"},
                "member": {"nick": "nick"},
                "attachments": []
            });
            let result = plugin.call(
                "before",
                &[
                    Value::String("MESSAGE_CREATE".into()),
                    Value::String(data.to_string().into()),
                ],
            );
            assert!(result.is_ok(), "{name}: {result:?}");
        }
        plugin.call("stop", &[]).unwrap();
    }
}

#[test]
#[ignore = "requires Equicord-2 bundles"]
fn music_presence_encodes_the_query_before_fetch() {
    let root = std::path::PathBuf::from(
        std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into()),
    );
    let mut sandbox = support::equicord_full_sandbox(
        "MusicRichPresence",
        &[
            ("scrobblerBackend", json!("lastfm")),
            ("username", json!("test user")),
            ("apiKey", json!("fixture")),
        ],
        &["host.fetch"],
    );
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = called.clone();
    sandbox
        .register_json("host.fetch", move |args| {
            let url = args[1].as_str().unwrap();
            assert!(
                url.contains("user=test+user") && url.contains("api_key=fixture"),
                "{url}"
            );
            seen.set(true);
            Ok(json!(null))
        })
        .unwrap();
    let program = Program::compile(
        &std::fs::read_to_string(root.join("dist/plugins/musicRichPresence.js")).unwrap(),
    )
    .unwrap();
    let mut plugin = Plugin::load_with_settings(
        sandbox,
        &program,
        &json!({"name": "MusicRichPresence"}),
        &json!({}),
    )
    .unwrap();
    assert_eq!(plugin.call("ready", &[]).unwrap(), Value::Bool(true));
    plugin.call("begin", &[]).unwrap();
    assert!(called.get());
}
