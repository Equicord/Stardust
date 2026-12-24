use serde_json::json;
use stardust::{Error, worker::Worker};
use std::{
    path::Path,
    sync::mpsc::sync_channel,
    time::{Duration, Instant},
};

#[test]
fn timeout_closes_worker_and_drop_waits_for_the_running_host_call() {
    let (entered, started) = sync_channel(1);
    let (release, gate) = sync_channel(1);
    let (write, writes) = sync_channel(1);
    let mut worker = Worker::start_with_host(
        Path::new(env!("CARGO_BIN_EXE_stardust-worker")),
        "definePlugin({gatewayBefore:{READY(){host.wait();host.wait()}}})",
        &json!({}),
        Duration::from_secs(10),
        "",
        &["host.wait"],
        move |_, _| {
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            write.send(()).unwrap();
            Ok(json!(null))
        },
    )
    .unwrap();
    let start = Instant::now();
    let result = worker.before("READY", &json!({}), Duration::from_millis(100));
    let elapsed = start.elapsed();
    assert!(matches!(result, Err(Error::Timeout)));
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    started.try_recv().unwrap();
    assert!(writes.try_recv().is_err());
    assert!(matches!(
        worker.after("READY", &json!({}), Duration::from_secs(1)),
        Err(Error::Closed)
    ));
    let (finished, dropped) = sync_channel(1);
    let cleanup = std::thread::spawn(move || {
        drop(worker);
        finished.send(()).unwrap();
    });
    assert!(dropped.recv_timeout(Duration::from_millis(50)).is_err());
    release.send(()).unwrap();
    dropped.recv_timeout(Duration::from_secs(2)).unwrap();
    writes.try_recv().unwrap();
    cleanup.join().unwrap();
    assert!(started.try_recv().is_err());
}

#[test]
fn timers_leave_the_core_idle_most_of_the_time() {
    let mut worker = Worker::start(
        Path::new(env!("CARGO_BIN_EXE_stardust-worker")),
        r#"
        let runs = 0;
        definePlugin({
            start() {
                const spin = () => {
                    const start = Date.now();
                    while (Date.now() - start < 20);
                    runs++;
                    setTimeout(spin, 0);
                };
                setTimeout(spin, 0);
            },
            runs() {return runs}
        })
        "#,
        &json!({}),
        Duration::from_secs(5),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    let runs = worker.call("runs", &[], Duration::from_secs(5)).unwrap();
    let runs = runs.as_f64().unwrap();
    assert!((2.0..20.0).contains(&runs), "{runs}");
}
