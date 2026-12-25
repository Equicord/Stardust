use serde_json::json;
use stardust::{
    Error, Limits, Sandbox, Value,
    worker::{PendingWorker, Worker},
};
use std::{path::Path, sync::mpsc, time::Duration};

const WORKER: &str = env!("CARGO_BIN_EXE_stardust-worker");
const LIMIT: Duration = Duration::from_secs(5);

fn vm() -> Sandbox {
    Sandbox::new(Limits::default()).unwrap()
}

#[test]
fn promise_finally_preserves_outcome_and_awaits_callback() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            (async () => {
                const log = [];
                const a = await Promise.resolve(42).finally((...args) => {
                    log.push("a:" + args.length);
                    return 99;
                });
                let b;
                try {
                    await Promise.reject("err").finally(() => {
                        log.push("b");
                        return Promise.resolve("ignored");
                    });
                } catch (e) {
                    b = e;
                }
                let c;
                try {
                    await Promise.resolve(1).finally(() => Promise.reject("override"));
                } catch (e) {
                    c = e;
                }
                let d;
                try {
                    await Promise.reject("first").finally(() => { throw "second"; });
                } catch (e) {
                    d = e;
                }
                const e = await Promise.resolve("ok").finally(123);
                const f = await Promise.resolve("slow").finally(() => ({
                    then(resolve) { log.push("thenable"); resolve("nope"); }
                }));
                return [a, b, c, d, e, f, log.join(",")].join("|");
            })()
            "#
        )
        .unwrap(),
        Value::String("42|err|override|second|ok|slow|a:0,b,thenable".into())
    );
    assert!(s.take_unhandled_rejections().is_empty());
}

#[test]
fn promise_all_all_settled_race_and_any() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            (async () => {
                const settled = await Promise.allSettled([
                    Promise.resolve(1),
                    Promise.reject("no"),
                    { then(r) { r(3); } },
                    4,
                ]);
                const emptySettled = await Promise.allSettled([]);
                const raced = await Promise.race([
                    new Promise(() => {}),
                    { then(r) { r("fast"); } },
                ]);
                let raceErr;
                try {
                    await Promise.race([Promise.reject("boom"), Promise.resolve(1)]);
                } catch (e) {
                    raceErr = e;
                }
                const anyOk = await Promise.any([
                    Promise.reject("a"),
                    { then(r) { r("win"); } },
                    Promise.reject("b"),
                ]);
                let anyErr;
                try {
                    await Promise.any([Promise.reject("x"), Promise.reject("y")]);
                } catch (e) {
                    anyErr = (e instanceof AggregateError) + ":" + e.errors.join(",");
                }
                let anyEmpty;
                try {
                    await Promise.any([]);
                } catch (e) {
                    anyEmpty = (e instanceof AggregateError) + ":" + e.errors.length;
                }
                const setAll = await Promise.all(new Set([Promise.resolve(10), 20]));
                const strAll = await Promise.all("ab");
                return [
                    settled.map(x => x.status + ":" + (x.value ?? x.reason)).join(","),
                    emptySettled.length,
                    raced,
                    raceErr,
                    anyOk,
                    anyErr,
                    anyEmpty,
                    setAll.join(","),
                    strAll.join(","),
                ].join("|");
            })()
            "#
        )
        .unwrap(),
        Value::String(
            "fulfilled:1,rejected:no,fulfilled:3,fulfilled:4|0|fast|boom|win|true:x,y|true:0|10,20|a,b"
                .into()
        )
    );
    assert!(s.take_unhandled_rejections().is_empty());
}

#[test]
fn promise_with_resolvers_and_identity() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            (async () => {
                const p = Promise.resolve(1);
                const same = Promise.resolve(p) === p;
                const a = Promise.withResolvers();
                a.resolve(7);
                const b = Promise.withResolvers();
                b.reject("nope");
                let caught;
                try { await b.promise; } catch (e) { caught = e; }
                return same + ":" + (await a.promise) + ":" + caught + ":" + Promise.withResolvers.length;
            })()
            "#
        )
        .unwrap(),
        Value::String("true:7:nope:0".into())
    );
    assert!(s.take_unhandled_rejections().is_empty());
}

#[test]
fn combinators_reject_on_non_iterable_and_thenables_work_with_await() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            (async () => {
                const errs = [];
                for (const fn of [Promise.all, Promise.allSettled, Promise.race, Promise.any]) {
                    try { await fn(null); } catch (e) { errs.push(e instanceof TypeError); }
                }
                const a = await { then(resolve) { resolve({ then(r) { r(21); } }); } };
                async function retThenable() { return { then(resolve) { resolve(21); } }; }
                const b = await retThenable();
                const proxy = new Proxy({ value: 5 }, {
                    get(target, key) { return target[key]; }
                });
                async function retProxy() { return proxy; }
                const c = (await retProxy()).value;
                const plain = await { then: 42 };
                return errs.join(",") + "|" + (a + b) + "|" + c + "|" + plain.then;
            })()
            "#
        )
        .unwrap(),
        Value::String("true,true,true,true|42|5|42".into())
    );
    assert!(s.take_unhandled_rejections().is_empty());
}

#[test]
fn unhandled_rejections_are_reported_without_closing_the_sandbox() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            Promise.reject(new TypeError("first"));
            Promise.reject("second");
            const handled = Promise.reject("handled");
            handled.catch(() => {});
            123
            "#
        )
        .unwrap(),
        Value::Number(123.)
    );
    assert_eq!(
        s.take_unhandled_rejections(),
        vec!["TypeError: first", "second"]
    );
    assert!(s.take_unhandled_rejections().is_empty());
    assert_eq!(s.eval("40 + 2").unwrap(), Value::Number(42.));
}

#[test]
fn worker_reports_unhandled_rejections_and_stays_alive() {
    let mut worker = Worker::start(
        Path::new(WORKER),
        r#"
        definePlugin({
            start() { Promise.reject(new RangeError("at start")); },
            ping() { Promise.reject("in call"); return "ok"; },
            alive() { return 42; }
        })
        "#,
        &json!({}),
        LIMIT,
    )
    .unwrap();
    assert_eq!(
        worker.take_unhandled_rejections(),
        vec!["RangeError: at start"]
    );
    assert_eq!(worker.call("ping", &[], LIMIT).unwrap(), json!("ok"));
    assert_eq!(worker.take_unhandled_rejections(), vec!["in call"]);
    assert_eq!(worker.call("alive", &[], LIMIT).unwrap(), json!(42));
    assert!(worker.take_unhandled_rejections().is_empty());
    worker.stop(LIMIT).unwrap();
}

#[test]
fn worker_streams_unhandled_rejections_from_timers() {
    let (tx, rx) = mpsc::channel();
    let mut pending = PendingWorker::spawn(Path::new(WORKER)).unwrap();
    pending.on_rejection = Some(Box::new(move |reason| {
        let _ = tx.send(reason.to_owned());
    }));
    let mut worker = pending
        .start_with_host(
            r#"
            definePlugin({
                start() { setTimeout(() => { Promise.reject("from timer"); }, 15); },
                alive() { return "still here"; }
            })
            "#,
            &json!({}),
            LIMIT,
            "",
            &[],
            |_, _| panic!("unexpected host call"),
        )
        .unwrap();
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), "from timer");
    assert_eq!(
        worker.call("alive", &[], LIMIT).unwrap(),
        json!("still here")
    );
    worker.stop(LIMIT).unwrap();
}

#[test]
fn hostile_promises_respect_limits_and_bounds() {
    let mut cyclic = Sandbox::new(Limits {
        instructions: 5000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        cyclic.eval("const t = { then(r) { r(t); } }; Promise.resolve(t)"),
        Err(Error::InstructionLimit)
    ));

    let mut spam = vm();
    assert_eq!(
        spam.eval("for (let i = 0; i < 100; i++) Promise.reject('x'.repeat(2000)); 1")
            .unwrap(),
        Value::Number(1.)
    );
    let rejections = spam.take_unhandled_rejections();
    assert_eq!(rejections.len(), 64);
    assert!(rejections.iter().all(|r| r.len() == 1024));

    let mut reentrant = vm();
    assert_eq!(
        reentrant
            .eval(
                r#"
                (async () => {
                    let count = 0;
                    const bad = { then(resolve) { count++; resolve(1); resolve(2); throw "late"; } };
                    const res = await Promise.all([bad, bad]);
                    return res.join(",") + ":" + count;
                })()
                "#
            )
            .unwrap(),
        Value::String("1,1:2".into())
    );
    assert!(reentrant.take_unhandled_rejections().is_empty());

    let mut self_res = vm();
    assert_eq!(
        self_res
            .eval(
                r#"
                (async () => {
                    let p;
                    p = Promise.resolve(1).then(() => p);
                    try { await p; return "ok"; } catch (e) { return e instanceof TypeError; }
                })()
                "#
            )
            .unwrap(),
        Value::Bool(true)
    );
}
