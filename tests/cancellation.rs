use serde_json::json;
use stardust::{Error, worker::Worker};
use std::{path::Path, sync::mpsc::sync_channel, thread, time::Duration};

const EXE: &str = env!("CARGO_BIN_EXE_stardust-worker");
const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn cancel_wakes_the_caller_but_drop_waits_for_the_host() {
    let (entered, started) = sync_channel(1);
    let (release, gate) = sync_channel(1);
    let mut worker = Worker::start_with_host(
        Path::new(EXE),
        "definePlugin({wait(){host.wait();host.wait()}})",
        &json!({}),
        TIMEOUT,
        "",
        &["host.wait"],
        move |_, _| {
            entered.send(()).unwrap();
            gate.recv_timeout(TIMEOUT).unwrap();
            Ok(json!(null))
        },
    )
    .unwrap();
    let handle = worker.cancellation_handle();
    let (reply, result) = sync_channel(1);
    let (finished, dropped) = sync_channel(1);
    let run = thread::spawn(move || {
        reply.send(worker.call("wait", &[], TIMEOUT)).unwrap();
        assert!(matches!(
            worker.after("NEXT", &json!({}), TIMEOUT),
            Err(Error::Closed)
        ));
        drop(worker);
        finished.send(()).unwrap();
    });
    started.recv_timeout(TIMEOUT).unwrap();
    handle.cancel();
    assert!(matches!(
        result.recv_timeout(Duration::from_secs(2)),
        Ok(Err(Error::Closed))
    ));
    assert!(dropped.recv_timeout(Duration::from_millis(50)).is_err());
    release.send(()).unwrap();
    dropped.recv_timeout(TIMEOUT).unwrap();
    run.join().unwrap();
    assert!(started.try_recv().is_err());
}

#[test]
fn a_pending_call_cannot_outlive_its_deadline() {
    let source =
        "definePlugin({wait(){return new Promise(resolve=>setTimeout(()=>resolve(1),1000))}})";
    let mut worker = Worker::start(Path::new(EXE), source, &json!({}), TIMEOUT).unwrap();
    assert!(matches!(
        worker.call("wait", &[], Duration::from_millis(100)),
        Err(Error::Timeout)
    ));
    assert!(matches!(
        worker.call("wait", &[], TIMEOUT),
        Err(Error::Closed)
    ));
}

#[test]
fn stale_handles_do_not_cancel_replacements() {
    let source = "definePlugin({gatewayBefore:{PING(){return 42}}})";
    let mut first = Worker::start(Path::new(EXE), source, &json!({}), TIMEOUT).unwrap();
    let handle = first.cancellation_handle();
    handle.clone().cancel();
    assert!(matches!(
        first.before("PING", &json!({}), TIMEOUT),
        Err(Error::Closed)
    ));
    drop(first);
    let mut second = Worker::start(Path::new(EXE), source, &json!({}), TIMEOUT).unwrap();
    handle.cancel();
    assert_eq!(
        second.before("PING", &json!({}), TIMEOUT).unwrap(),
        Some(json!(42))
    );
    second.stop(TIMEOUT).unwrap();
}
