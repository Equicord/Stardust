use serde_json::json;
use stardust::{Error, worker::Worker};
use std::{path::Path, time::Duration};

const WORKER: &str = env!("CARGO_BIN_EXE_stardust-worker");
const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn named_calls_await_jobs_and_timers_in_the_same_session() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        r#"
        definePlugin({
            n: 0,
            async sum(data, extra) {
                const x = await Promise.resolve(data.x);
                this.n += await new Promise(resolve => setTimeout(resolve, 5, x + extra));
                return {n:this.n, list:data.list};
            },
            greeting() {return new Promise(resolve=>setTimeout(()=>resolve("ready"),1))},
            clear() {this.n = 0}
        })
        "#,
        &json!({}),
        LIMIT,
    )
    .unwrap();
    for expected in [5, 10] {
        let args = [
            json!({"x":3,"list":[null,true,{"nested":"hello"}]}),
            json!(2),
        ];
        assert_eq!(
            worker.call("sum", &args, LIMIT).unwrap(),
            json!({"n":expected,"list":args[0]["list"]})
        );
    }
    assert_eq!(worker.call("greeting", &[], LIMIT).unwrap(), "ready");
    assert!(worker.call("clear", &[], LIMIT).unwrap().is_null());
    worker.stop(LIMIT).unwrap();
}

#[test]
fn binary_calls_preserve_view_offsets_and_raw_buffers() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        r#"
        definePlugin({
            async view(data) {return await Promise.resolve(data.subarray(1,4))},
            all(data) {return data.buffer}
        })
    "#,
        &json!({}),
        LIMIT,
    )
    .unwrap();
    let bytes = [10, 0, 255, 54, 2];
    assert_eq!(
        worker.call_bytes("view", &bytes, LIMIT).unwrap(),
        bytes[1..4]
    );
    assert_eq!(
        worker.call_bytes("all", &[], LIMIT).unwrap(),
        Vec::<u8>::new()
    );
    let data = vec![0x80; 1 << 18];
    assert_eq!(worker.call_bytes("all", &data, LIMIT).unwrap(), data);
}

#[test]
fn missing_methods_and_rejected_promises_close_the_worker() {
    for (method, reason) in [("missing", "missing method"), ("fail", "nope")] {
        let mut worker = Worker::start(
            Path::new(WORKER),
            "definePlugin({async fail(){await Promise.reject('nope')}})",
            &json!({}),
            LIMIT,
        )
        .unwrap();
        assert!(
            matches!(worker.call(method,&[],LIMIT),Err(Error::Script(s)) if s.contains(reason))
        );
        assert!(matches!(
            worker.call(method, &[], LIMIT),
            Err(Error::Closed)
        ));
    }
}

#[test]
fn the_call_deadline_also_covers_timer_waits() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        "definePlugin({later(){return new Promise(resolve=>setTimeout(resolve,1000))}})",
        &json!({}),
        LIMIT,
    )
    .unwrap();
    assert!(matches!(
        worker.call("later", &[], Duration::from_millis(20)),
        Err(Error::Timeout)
    ));
    assert!(matches!(
        worker.call("later", &[], LIMIT),
        Err(Error::Closed)
    ));
}

#[test]
fn vm_timeout_reaches_the_caller() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        "definePlugin({later(){return new Promise(resolve=>setTimeout(resolve,60000))}})",
        &json!({}),
        LIMIT,
    )
    .unwrap();
    assert!(matches!(
        worker.call("later", &[], LIMIT),
        Err(Error::Timeout)
    ));
}

#[test]
fn startup_event_runs_once_after_start() {
    let mut pending = stardust::worker::PendingWorker::spawn(Path::new(WORKER)).unwrap();
    pending.initial_before = Some(("definitions".into(), json!({"n": 2})));
    let mut worker = pending.start_with_host(
        r#"let n; definePlugin({start(){n = 3}, gatewayBefore:{definitions(data){ n += data.n; return {n}; }}})"#,
        &json!({}), LIMIT, "", &[], |_, _| panic!("unexpected host call"),
    ).unwrap();
    assert_eq!(worker.startup_result.take(), Some(json!({"n":5})));
    assert_eq!(
        worker
            .before("definitions", &json!({"n":1}), LIMIT)
            .unwrap(),
        Some(json!({"n":6}))
    );
}

#[test]
fn settings_updates_cover_commands_timers_and_shutdown() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut pending = stardust::worker::PendingWorker::spawn(Path::new(WORKER)).unwrap();
    pending.on_settings = Some(Box::new(move |changed, removed| {
        tx.send(json!([changed, removed])).unwrap();
    }));
    let mut worker = pending
        .start_with_host(
            r#"const s = pluginSettings.current;
        s.added = "ok";
        definePlugin({
            start(){ s.counter++; setTimeout(()=>{ s.counter++; }, 25); },
            remove(){ s.counter = undefined; },
            stop(){ s.finished = true; }
        })"#,
            &json!({"counter":1}),
            LIMIT,
            "",
            &[],
            |_, _| panic!("unexpected host call"),
        )
        .unwrap();
    assert_eq!(
        rx.recv_timeout(LIMIT).unwrap(),
        json!([{"counter":2,"added":"ok"},[]])
    );
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), json!([{"counter":3},[]]));
    worker.call("remove", &[], LIMIT).unwrap();
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), json!([{}, ["counter"]]));
    worker.stop(LIMIT).unwrap();
    assert_eq!(
        rx.recv_timeout(LIMIT).unwrap(),
        json!([{"finished":true},[]])
    );
}
