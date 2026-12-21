use serde_json::json;
use stardust::{
    Error, Limits, Sandbox, Storage,
    files::{self, Permissions, Request},
    worker::Worker,
};
use std::{path::Path, sync::mpsc::sync_channel, time::Duration};

const WORKER: &str = env!("CARGO_BIN_EXE_stardust-worker");
const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn both_storage_interfaces_reject_invalid_snapshots() {
    for (install, method) in [
        (
            Storage::install as fn(&mut Sandbox, String, usize) -> _,
            "writeStorage",
        ),
        (Storage::install_data_store, "writeDataStore"),
    ] {
        for invalid in ["", "false", "[]", "{", r#"{"a":1}{}"#] {
            let mut vm = Sandbox::new(Limits::default()).unwrap();
            assert!(matches!(
                install(&mut vm, invalid.into(), 32),
                Err(Error::Host(_))
            ));
            let saved = install(&mut vm, "{}".into(), 32).unwrap();
            assert!(matches!(
                vm.eval(&format!("host.{method}('{invalid}')")),
                Err(Error::Host(_))
            ));
            assert_eq!(saved.snapshot(), "{}");
        }
    }
}

#[test]
fn save_permission_enforces_byte_count_and_queue_lifetime() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let (tx, rx) = sync_channel(1);
    files::install(
        &mut vm,
        Permissions {
            save_text: true,
            ..Default::default()
        },
        4,
        tx,
    )
    .unwrap();
    vm.eval("host.saveFile(1,'a.txt','🙂')").unwrap();
    assert!(matches!(rx.try_recv(), Ok(Request::SaveText { id: 1, .. })));
    assert!(matches!(
        vm.eval("host.saveFile(2,'b.txt','🙂x')"),
        Err(Error::Host(_))
    ));
    assert!(rx.try_recv().is_err());
    drop(rx);
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let (tx, rx) = sync_channel(1);
    files::install(
        &mut vm,
        Permissions {
            save_text: true,
            ..Default::default()
        },
        4,
        tx,
    )
    .unwrap();
    drop(rx);
    assert!(
        matches!(vm.eval("host.saveFile(3,'c.txt','')"), Err(Error::Host(reason)) if reason == "file service unavailable")
    );
}

#[test]
fn invalid_subscriptions_reject_worker_startup() {
    for event in ["", "invalid\0event", &"a".repeat(257)] {
        let key = serde_json::to_string(event).unwrap();
        let source = format!("definePlugin({{gateway:{{{key}(){{}}}}}})");
        assert!(matches!(
            Worker::start(Path::new(WORKER), &source, &json!({}), TIMEOUT),
            Err(Error::Closed)
        ));
    }
}

#[test]
fn failed_worker_leaves_other_sessions_and_restarts_independent() {
    let source = r#"
        const state=pluginSettings.current;
        definePlugin({ gatewayBefore:{
            STEP(data){state.n+=data.increment;return state.n},
            FAIL(){for(;;);}
        }})
    "#;
    let mut first = Worker::start(Path::new(WORKER), source, &json!({"n":0}), TIMEOUT).unwrap();
    let mut second = Worker::start(Path::new(WORKER), source, &json!({"n":1}), TIMEOUT).unwrap();
    let rounds = std::env::var("STARDUST_WORKER_ROUNDS")
        .map_or(128, |s| s.parse::<u32>().unwrap().clamp(128, 100_000));
    let input = json!({"increment":2,"payload":"x".repeat(2048)});
    for n in 1..=rounds {
        assert_eq!(
            first.before("STEP", &input, TIMEOUT).unwrap(),
            Some(json!(2 * n))
        );
        assert_eq!(
            second.before("STEP", &input, TIMEOUT).unwrap(),
            Some(json!(2 * n + 1))
        );
    }
    assert!(
        matches!(first.before("FAIL",&input,TIMEOUT),Err(Error::Script(s)) if s.contains("instruction limit"))
    );
    assert!(matches!(
        first.before("STEP", &input, TIMEOUT),
        Err(Error::Closed)
    ));
    let mut restarted = Worker::start(Path::new(WORKER), source, &json!({"n":0}), TIMEOUT).unwrap();
    assert_eq!(
        restarted.before("STEP", &input, TIMEOUT).unwrap(),
        Some(json!(2))
    );
    assert_eq!(
        second.before("STEP", &input, TIMEOUT).unwrap(),
        Some(json!(rounds * 2 + 3))
    );
    assert_eq!(second.stop(TIMEOUT).unwrap(), json!({"n":rounds*2+3}));
    assert_eq!(restarted.stop(TIMEOUT).unwrap(), json!({"n":2}));
}
