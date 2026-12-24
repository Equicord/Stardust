use serde_json::json;
use stardust::{
    Error,
    loader::{Loader, Verdict},
    worker::Worker,
};
use std::{path::Path, time::Duration};

const WORKER: &str = env!("CARGO_BIN_EXE_stardust-worker");
const TIMEOUT: Duration = Duration::from_secs(10);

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
fn startup_host_calls_preserve_escaped_names_and_nested_data() {
    let mut pending = stardust::worker::PendingWorker::spawn(Path::new(WORKER)).unwrap();
    let data = json!({"text":"line\n\"two\"", "values":[1, null, {"flag":true}]});
    pending.initial_before = Some(("READY".into(), data.clone()));
    let worker = pending
        .start_with_host(
            r#"definePlugin({gatewayBefore:{READY(d){return host['echo"\n'](d)}}})"#,
            &json!({}),
            TIMEOUT,
            "",
            &["host.echo\"\n"],
            |method, args| {
                assert_eq!(method, "host.echo\"\n");
                Ok(args[0].clone())
            },
        )
        .unwrap();
    assert_eq!(worker.startup_result, Some(data));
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

#[test]
fn event_frames_share_only_explicit_replacements() {
    let mut loader = Loader::default();
    for (name, handler) in [
        ("mutate", "d.n = 99"),
        ("replace", "d.n++; return d"),
        ("inspect", "if (d.n !== 2) throw 'stale input'; return d"),
    ] {
        let source = format!("definePlugin({{gatewayBefore:{{READY(d){{{handler}}}}}}})");
        let worker = Worker::start(Path::new(WORKER), &source, &json!({}), TIMEOUT).unwrap();
        loader.attach(name, worker).unwrap();
    }
    let input = json!({"n":1, "text":"a\nb"});
    assert_eq!(
        loader.before("READY", &input, TIMEOUT, |name, e| panic!("{name}: {e}")),
        Verdict::Replace(json!({"n":2, "text":"a\nb"}))
    );
    assert_eq!(input["n"], 1);
}

#[test]
fn overlapping_subscriptions_keep_first_active_order() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        r#"
        const extraHooks={gatewayBefore:{B(){},A(){},C(){}}};
        const hooks={A(){},B(){}};
        definePlugin({gatewayBefore:hooks,gateway:{MOVE(){hooks.A=undefined}}});
    "#,
        &json!({}),
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(worker.before_events, ["A", "B", "C"]);
    worker.after("MOVE", &json!({}), TIMEOUT).unwrap();
    assert_eq!(worker.before_events, ["B", "A", "C"]);
    worker.after("MOVE", &json!({}), TIMEOUT).unwrap();
    assert!(!worker.subscriptions_changed);
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::zombie_processes)]
fn hostile_source_stays_within_the_memory_limit() {
    use std::{
        io::{Read, Write},
        os::unix::process::ExitStatusExt,
        process::{Command, ExitStatus, Stdio},
    };
    let size = (1 << 20) - 64;
    let mut sources: Vec<_> = [
        "(",
        "[",
        "!",
        "- ",
        "a=>",
        "`${",
        "{",
        "a(",
        "a?a:",
        "if(a);else ",
        "x={a:",
        "()=>{",
    ]
    .iter()
    .map(|unit| unit.repeat(size / unit.len()))
    .collect();
    for (open, close) in [
        ("(", ")"),
        ("[", "]"),
        ("{", "}"),
        ("()=>{", "}"),
        ("`${", "}`"),
    ] {
        let depth = size / (open.len() + close.len());
        sources.push(format!("{}1{}", open.repeat(depth), close.repeat(depth)));
    }
    sources.push(format!("x=[{}]", "a=>a,".repeat(size / 5)));
    for source in sources {
        let mut child = Command::new(WORKER)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut frame = serde_json::to_vec(&json!(["load", source, [{}, [], ""]])).unwrap();
        frame.push(b'\n');
        child.stdin.take().unwrap().write_all(&frame).unwrap();
        let mut reply = String::new();
        let mut output = child.stdout.take().unwrap();
        output.read_to_string(&mut reply).unwrap();
        let mut status = 0;
        let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };
        let pid = child.id() as i32;
        assert_eq!(unsafe { libc::wait4(pid, &mut status, 0, &mut usage) }, pid);
        let form = &source[..12];
        assert!(
            usage.ru_maxrss <= 256 << 10,
            "{form} used {} KiB",
            usage.ru_maxrss
        );
        if reply.is_empty() {
            assert!(!ExitStatus::from_raw(status).success(), "{form}");
        } else {
            assert!(reply.starts_with(r#"{"error":"#), "{form} {reply}");
        }
    }
}

#[test]
fn large_source_loads() {
    let mut source = String::new();
    while source.len() < 1_000_000 {
        source += &format!(
            "function f{}(a,b){{const o={{a,b,list:[a,b]}};if(a>b)return o.list.map(v=>v*2+`${{a}}`.length);return o.a}}\n",
            source.len()
        );
    }
    source += "definePlugin({gatewayBefore:{READY(d){return {n:f0(d.n,2)}}}})";
    let mut worker = Worker::start(Path::new(WORKER), &source, &json!({}), TIMEOUT).unwrap();
    assert_eq!(
        worker.before("READY", &json!({"n":1}), TIMEOUT).unwrap(),
        Some(json!({"n":1}))
    );
}
