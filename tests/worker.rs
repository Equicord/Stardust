use serde_json::json;
use stardust::{
    Error,
    loader::{Loader, Verdict},
    worker::Worker,
};
use std::{path::Path, time::Duration};

const WORKER: &str = env!("CARGO_BIN_EXE_stardust-worker");
const TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(unix)]
fn fixture(body: &str) -> Result<Worker, Error> {
    use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};
    let path = std::env::temp_dir().join(format!(
        "stardust-fixture-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut script = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o700)
        .open(&path)
        .unwrap();
    writeln!(script, "#!/bin/sh\nread -r load\n{body}").unwrap();
    drop(script);
    let result = Worker::start(&path, "", &json!({}), TIMEOUT);
    std::fs::remove_file(path).unwrap();
    result
}

#[cfg(unix)]
#[test]
fn mismatched_and_unsolicited_replies_close_worker() {
    assert!(matches!(
        fixture(r#"echo '{"id":2,"hooks":{"before":[],"after":[]}}'"#),
        Err(Error::Closed)
    ));
    let mut worker = fixture(
        r#"
        echo '{"id":1,"hooks":{"before":[],"after":[]}}'
        echo '{"id":2,"value":false}'
        read -r command
    "#,
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(matches!(
        worker.before("READY", &json!({}), TIMEOUT),
        Err(Error::Closed)
    ));
}

#[cfg(unix)]
#[test]
fn rejects_oversized_and_dense_replies() {
    for payload in [
        format!("\"{}\"", "x".repeat(1 << 20)),
        format!("[{}0]", "0,".repeat(33000)),
    ] {
        let body =
            format!(r#"echo '{{"id":1,"hooks":{{"before":[],"after":[]}},"value":{payload}}}'"#);
        assert!(matches!(fixture(&body), Err(Error::Closed)));
    }
}

#[cfg(unix)]
#[test]
fn worker_starts_in_empty_directory_and_cleans_up() {
    let worker = fixture(
        r#"
        test -z "$(/bin/ls -A)" || exit 1
        echo '{"id":1,"hooks":{"before":[],"after":[]}}'
        read -r command
        printf '{"id":2,"value":"%s"}\n' "$PWD"
    "#,
    )
    .unwrap();
    let cwd = worker.stop(TIMEOUT).unwrap();
    let cwd = Path::new(cwd.as_str().unwrap());
    assert!(
        cwd.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("stardust-")
    );
    assert!(!cwd.exists());
}

#[test]
fn timer_errors_are_reported_without_losing_state() {
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = Worker::start_with_host(
        Path::new(WORKER),
        r#"definePlugin({start(){
            setTimeout(()=>{throw 'broken timer'},0);
            setTimeout(()=>{for(;;);},0);
            setTimeout(()=>{pluginSettings.current.ok=true; host.done()},0)
        }})"#,
        &json!({}),
        TIMEOUT,
        "",
        &["host.done"],
        move |_, _| {
            tx.send(()).unwrap();
            Ok(json!(null))
        },
    )
    .unwrap();
    rx.recv_timeout(TIMEOUT).unwrap();
    assert!(worker.try_timer_error().unwrap().contains("broken timer"));
    let error = worker.try_timer_error().unwrap();
    assert!(error.contains("instruction limit") || error.contains("deadline"));
    assert_eq!(worker.stop(TIMEOUT).unwrap(), json!({"ok":true}));
}

#[test]
fn exhausted_timer_budget_defers_work_but_not_commands() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut worker = Worker::start_with_host(
        Path::new(WORKER),
        "definePlugin({start(){setTimeout(()=>host.slow(),0);setTimeout(()=>host.done(),0)}})",
        &json!({}),
        TIMEOUT,
        "",
        &["host.slow", "host.done"],
        move |method, _| {
            if method == "host.slow" {
                std::thread::sleep(Duration::from_millis(130));
            }
            tx.send(method.to_owned()).unwrap();
            Ok(json!(null))
        },
    )
    .unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "host.slow");
    worker
        .after("READY", &json!({}), Duration::from_millis(500))
        .unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(200)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "host.done");
}

#[test]
fn host_burst_is_cut_off_per_worker() {
    let (tx, rx) = std::sync::mpsc::channel();
    let result = Worker::start_with_host(
        Path::new(WORKER),
        "definePlugin({start(){for(let i=0;i<150;i++)host.report(i)}})",
        &json!({}),
        TIMEOUT,
        "",
        &["host.report"],
        move |_, _| {
            tx.send(()).unwrap();
            Ok(json!(null))
        },
    );
    assert!(matches!(result, Err(Error::Closed)));
    assert_eq!(rx.try_iter().count(), 128);
}

#[test]
fn dropping_worker_does_not_wait_for_blocked_callback() {
    let (tx, rx) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let worker = Worker::start_with_host(
        Path::new(WORKER),
        "definePlugin({start(){setTimeout(()=>host.wait(),0)}})",
        &json!({}),
        TIMEOUT,
        "",
        &["host.wait"],
        move |_, _| {
            tx.send(()).unwrap();
            let _ = wait.recv_timeout(TIMEOUT);
            Ok(json!(null))
        },
    )
    .unwrap();
    rx.recv_timeout(TIMEOUT).unwrap();
    let start = std::time::Instant::now();
    drop(worker);
    assert!(start.elapsed() < Duration::from_secs(1));
    release.send(()).unwrap();
}

#[test]
fn host_callback_deadline_precedes_long_request_timeout() {
    let (release, wait) = std::sync::mpsc::channel();
    let start = std::time::Instant::now();
    let result = Worker::start_with_host(
        Path::new(WORKER),
        "definePlugin({start(){host.wait()}})",
        &json!({}),
        TIMEOUT,
        "",
        &["host.wait"],
        move |_, _| {
            let _ = wait.recv_timeout(TIMEOUT);
            Ok(json!(null))
        },
    );
    assert!(matches!(result, Err(Error::Closed | Error::Script(_))));
    assert!(start.elapsed() < Duration::from_secs(5));
    release.send(()).unwrap();
}

#[test]
fn oversize_frame_closes_the_worker() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        "definePlugin({gatewayBefore:{READY(){}},gateway:{OTHER(){}}})",
        &json!({}),
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(worker.before_events, ["READY"]);
    assert_eq!(worker.after_events, ["OTHER"]);
    let data = serde_json::Value::String("x".repeat(stardust::worker::MAX_FRAME));
    assert!(matches!(
        worker.before("READY", &data, TIMEOUT),
        Err(Error::HeapLimit)
    ));
    assert!(matches!(
        worker.after("OTHER", &json!({}), TIMEOUT),
        Err(Error::Closed)
    ));
}

#[test]
fn isolated_hooks_share_only_their_own_state() {
    let source = r#"
        const s=pluginSettings.current;
        definePlugin({
            start(){s.n++},
            gatewayBefore:{READY(d){d.n+=s.n;return d},DROP(){return false}},
            gateway:{READY(d){s.n+=d.n}},
            stop(){s.n++}
        });
    "#;
    let mut loader = Loader::default();
    for (name, n) in [("one", 1), ("two", 2)] {
        loader
            .attach(
                name,
                Worker::start(Path::new(WORKER), source, &json!({"n":n}), TIMEOUT).unwrap(),
            )
            .unwrap();
    }
    let data = json!({"n":0});
    assert_eq!(
        loader.before("READY", &data, TIMEOUT, |_, e| panic!("{e}")),
        Verdict::Replace(json!({"n":5}))
    );
    assert_eq!(
        loader.before("DROP", &data, TIMEOUT, |_, e| panic!("{e}")),
        Verdict::Drop
    );
    loader.after("READY", &json!({"n":5}), |_, e| panic!("{e}"));
    assert_eq!(loader.stop("one").unwrap(), json!({"n":8}));
    assert_eq!(loader.stop("two").unwrap(), json!({"n":9}));
}

#[test]
fn expired_worker_does_not_serve_later_events() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        "definePlugin({gatewayBefore:{LOOP(){for(;;);}}})",
        &json!({}),
        TIMEOUT,
    )
    .unwrap();
    assert!(matches!(
        worker.before("LOOP", &json!({}), Duration::from_millis(1)),
        Err(Error::Timeout)
    ));
    assert!(matches!(
        worker.before("NEXT", &json!({}), TIMEOUT),
        Err(Error::Closed)
    ));
}

#[test]
fn startup_errors_propagate() {
    assert!(
        matches!(Worker::start(Path::new(WORKER),"definePlugin({start(){throw 'failed startup'}})",&json!({}),TIMEOUT),Err(Error::Script(message)) if message.contains("failed startup"))
    );
}

#[test]
fn worker_calls_only_granted_methods_and_delivers_idle_timers() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut worker = Worker::start_with_host(
        Path::new(WORKER),
        r#"
        const init=custom.nested.lookup();
        definePlugin({
            start(){setTimeout(()=>host.report(init.id),10)},
            gatewayBefore:{
                READY(){return custom.nested.lookup()},
                DENIED(){return custom.nested.denied()}
            }
        })
    "#,
        &json!({}),
        TIMEOUT,
        r#"if (!custom.nested.denied) custom.nested.denied = () => { throw "not granted" };"#,
        &["custom.nested.lookup", "host.report"],
        move |method, args| match method {
            "custom.nested.lookup" => Ok(json!({"id":"test"})),
            "host.report" => {
                tx.send(args.to_vec()).unwrap();
                Ok(json!(null))
            }
            _ => panic!("ungranted method"),
        },
    )
    .unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), vec![json!("test")]);
    assert_eq!(
        worker.before("READY", &json!({}), TIMEOUT).unwrap(),
        Some(json!({"id":"test"}))
    );
    assert!(
        matches!(worker.before("DENIED",&json!({}),TIMEOUT),Err(Error::Script(message)) if message.contains("not granted"))
    );
}

#[test]
fn subscriptions_refresh_after_gateway_changes() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        r#"
        const extraHooks={gatewayBefore:{}};
        definePlugin({ gateway:{
            ENABLE(){extraHooks.gatewayBefore.UPDATE=d=>({n:d.n+1})},
            DISABLE(){extraHooks.gatewayBefore.UPDATE=undefined}
        }});
    "#,
        &json!({}),
        TIMEOUT,
    )
    .unwrap();
    assert!(worker.before_events.is_empty());
    worker.after("ENABLE", &json!({}), TIMEOUT).unwrap();
    assert!(worker.subscriptions_changed);
    assert_eq!(worker.before_events, ["UPDATE"]);
    assert_eq!(
        worker.before("UPDATE", &json!({"n":1}), TIMEOUT).unwrap(),
        Some(json!({"n":2}))
    );
    worker.after("DISABLE", &json!({}), TIMEOUT).unwrap();
    assert!(worker.before_events.is_empty());
    assert_eq!(
        worker.before("UPDATE", &json!({"n":1}), TIMEOUT).unwrap(),
        None
    );
}
