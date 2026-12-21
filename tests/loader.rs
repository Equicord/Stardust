use serde_json::json;
use stardust::{
    Error, Limits, Plugin, Program, Sandbox,
    loader::{Loader, Verdict},
};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(1);

#[test]
fn loader_polls_local_timers_and_removes_failed_plugins() {
    let mut loader = Loader::default();
    loader.start("good",plugin("const s=pluginSettings.current;s.n=0;definePlugin({start(){setTimeout(()=>s.n++,0)}})")).unwrap();
    loader
        .start(
            "bad",
            plugin("definePlugin({start(){setTimeout(()=>{throw 'boom'},0)}})"),
        )
        .unwrap();
    let now = std::time::Instant::now();
    assert!(loader.next_timer().unwrap() <= now);
    let mut errors = vec![];
    assert_eq!(
        loader.poll_timers(now, TIMEOUT, |name, _| errors.push(name.to_owned())),
        1
    );
    assert_eq!(errors, ["bad"]);
    assert!(loader.next_timer().is_none());
    assert_eq!(loader.stop("good").unwrap(), json!({"n":1}));
    assert!(loader.stop("bad").is_err());
}

fn plugin(source: &str) -> Plugin {
    Plugin::load(
        Sandbox::new(Limits::default()).unwrap(),
        &Program::compile(source).unwrap(),
    )
    .unwrap()
}

#[test]
fn lifecycle_and_ordered_interception() {
    let mut loader = Loader::default();
    loader
        .start(
            "a",
            plugin(
                r#"
        const s = pluginSettings.current;
        definePlugin({
            start(){s.n = 2},
            gatewayBefore:{
                READY(d){d.count = s.n; return d},
                "*"(d,event){d.name = event; d.count += 1; return d}
            },
            gateway:{
                READY(d){s.n = d.count; d.count = 20},
                "*"(d){s.n += d.count}
            },
            stop(){s.n += 1}
        })
    "#,
            ),
        )
        .unwrap();
    loader
        .start(
            "b",
            plugin("definePlugin({gatewayBefore:{READY(d){d.count += d.count;return d}}})"),
        )
        .unwrap();
    let data = json!({"count":0});
    let expected = json!({"count":6,"name":"READY"});
    let answer = loader.before("READY", &data, TIMEOUT, |name, e| panic!("{name}: {e}"));
    assert_eq!(answer, Verdict::Replace(expected.clone()));
    loader.after("READY", &expected, |name, e| panic!("{name}: {e}"));
    assert_eq!(loader.stop("a").unwrap(), json!({"n":13}));
    loader.stop("b").unwrap();
    assert_eq!(
        loader.before("READY", &data, TIMEOUT, |_, _| panic!()),
        Verdict::Pass
    );
}

#[test]
fn drop_and_timeout_skip_remaining_hooks() {
    let mut loader = Loader::default();
    loader
        .start(
            "drop",
            plugin(r#"definePlugin({gatewayBefore:{READY(){return false},"*"(){throw 1}}})"#),
        )
        .unwrap();
    loader
        .start(
            "later",
            plugin("definePlugin({gatewayBefore:{READY(){throw 2}}})"),
        )
        .unwrap();
    let mut skipped = Vec::new();
    assert_eq!(
        loader.before("READY", &json!({}), Duration::ZERO, |name, error| {
            assert!(matches!(error, Error::Timeout));
            skipped.push(name.to_owned());
        }),
        Verdict::Pass
    );
    assert_eq!(skipped, ["drop", "later"]);
    assert_eq!(
        loader.before("READY", &json!({}), TIMEOUT, |_, _| panic!()),
        Verdict::Drop
    );
}

#[test]
fn expired_after_and_shutdown_report_every_skipped_hook() {
    let mut loader = Loader::default();
    for name in ["first", "second"] {
        loader
            .start(
                name,
                plugin("definePlugin({gateway:{READY(){throw 1}},stop(){throw 2}})"),
            )
            .unwrap();
    }
    let mut skipped = Vec::new();
    let mut report = |name: &str, error| {
        assert!(matches!(error, Error::Timeout));
        skipped.push(name.to_owned());
    };
    loader.after_with_timeout("READY", &json!({}), Duration::ZERO, &mut report);
    assert!(loader.stop_all(Duration::ZERO, report).is_empty());
    assert_eq!(skipped, ["first", "second", "first", "second"]);
    assert!(loader.stop_all(TIMEOUT, |_, _| panic!()).is_empty());
}

#[test]
fn shutdown_returns_settings_and_reports_failed_stops() {
    let mut loader = Loader::default();
    loader
        .start("bad", plugin("definePlugin({stop(){throw 1}})"))
        .unwrap();
    loader
        .start(
            "good",
            plugin("definePlugin({stop(){pluginSettings.current.done=true}})"),
        )
        .unwrap();
    let mut failed = Vec::new();
    let settings = loader.stop_all(TIMEOUT, |name, error| {
        assert!(matches!(error, Error::Script(_)));
        failed.push(name.to_owned());
    });
    assert_eq!(failed, ["bad"]);
    assert_eq!(settings.len(), 1);
    assert_eq!(settings["good"], json!({"done":true}));
}

#[test]
fn failures_remove_only_the_faulting_plugin() {
    let mut loader = Loader::default();
    assert!(
        loader
            .start("a", plugin("definePlugin({start(){throw 1}})"))
            .is_err()
    );
    loader
        .start(
            "a",
            plugin("definePlugin({gatewayBefore:{READY(){throw 1}}})"),
        )
        .unwrap();
    assert!(loader.start("a", plugin("definePlugin({})")).is_err());
    loader
        .start(
            "b",
            plugin("definePlugin({gatewayBefore:{READY(){return 42}}})"),
        )
        .unwrap();
    let mut errors = Vec::new();
    for _ in 0..2 {
        assert_eq!(
            loader.before("READY", &json!({}), TIMEOUT, |name, e| {
                assert!(matches!(e, Error::Script(_)));
                errors.push(name.to_owned());
            }),
            Verdict::Replace(json!(42))
        );
    }
    assert_eq!(errors, ["a"]);
}

#[test]
fn wildcard_subscriptions_respect_internal_events() {
    let mut loader = Loader::default();
    loader
        .start(
            "a",
            Plugin::load(
                Sandbox::new(Limits::default()).unwrap().with_prelude(
                    &Program::compile(r#"const eventWildcards={"internal:":null,"internal:out:":"internal:out:*"};"#).unwrap()
                ),
                &Program::compile(r#"definePlugin({gatewayBefore:{
        "*"(){return false},
        "internal:out:*"(data,event){return data+event}
    }})"#).unwrap(),
            ).unwrap(),
        )
        .unwrap();
    for (event, expected) in [
        ("internal:send", Verdict::Pass),
        (
            "internal:out:2",
            Verdict::Replace(json!("op:internal:out:2")),
        ),
        (
            "internal:out:*",
            Verdict::Replace(json!("op:internal:out:*")),
        ),
        ("MESSAGE_CREATE", Verdict::Drop),
    ] {
        assert_eq!(
            loader.before(event, &json!("op:"), TIMEOUT, |_, _| panic!()),
            expected
        );
    }
}
