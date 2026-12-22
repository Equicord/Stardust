use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Storage, Value};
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
    for name in ["showMeYourName", "fakeNitro"] {
        let mut sandbox = support::equicord_sandbox().with_registration_budget(4_000_000);
        sandbox
            .register_json("host.pluginName", move |_| Ok(json!(name)))
            .unwrap();
        Storage::install(&mut sandbox, "{}".into(), 1024 * 1024).unwrap();
        Storage::install_data_store(&mut sandbox, "{}".into(), 1024 * 1024).unwrap();
        let program = Program::compile(
            &std::fs::read_to_string(root.join(format!("dist/plugins/{name}.js"))).unwrap(),
        )
        .unwrap();
        let mut plugin = Plugin::load(sandbox, &program).unwrap();
        plugin.call_optional("start", &[]).unwrap();
        for (content, bot) in [
            ("hello there", false),
            ("bot message", true),
            (
                "https://cdn.discordapp.com/emojis/12345678901234567.png",
                false,
            ),
        ] {
            let data = json!({"content":content,"channel_id":"4","guild_id":"5","author":{"id":"3","bot":bot,"discriminator":"1234","username":"name","global_name":"display"},"member":{"nick":"nick"},"attachments":[]});
            let result = plugin.before("MESSAGE_CREATE", &data, Limits::default().timeout);
            assert!(result.is_ok(), "{name}: {result:?}");
        }
    }
}

#[test]
#[ignore = "requires Equicord-2 bundles"]
fn music_presence_encodes_the_query_before_fetch() {
    let root = std::path::PathBuf::from(
        std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into()),
    );
    let mut sandbox = support::equicord_sandbox().with_registration_budget(4_000_000);
    sandbox
        .register_json("host.pluginName", |_| Ok(json!("MusicRichPresence")))
        .unwrap();
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = called.clone();
    sandbox
        .register_json("host.fetch", move |args| {
            let path = args[0]["path"].as_str().unwrap();
            assert!(
                path.contains("user=test+user") && path.contains("api_key=fixture"),
                "{path}"
            );
            seen.set(true);
            Ok(json!({"status":200,"headers":{},"body":"e30="}))
        })
        .unwrap();
    let program = Program::compile(
        &std::fs::read_to_string(root.join("dist/plugins/musicRichPresence.js")).unwrap(),
    )
    .unwrap();
    let mut plugin = Plugin::load_with_settings(
        sandbox,
        &program,
        &json!({"scrobblerBackend":"lastfm","username":"test user","apiKey":"fixture"}),
        &json!({}),
    )
    .unwrap();
    plugin.call_optional("start", &[]).unwrap();
    assert!(called.get());
}
