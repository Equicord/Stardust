use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
use std::time::Duration;

fn vm() -> Sandbox {
    Sandbox::new(Limits::default()).unwrap()
}

#[test]
fn continuations_run_in_order_with_captured_state() {
    let mut sandbox = vm();
    sandbox.eval("let order='';async function f(n){ order+=n; await 0; order+=n; await 0; order+=n; } f('a');f('b');order+='c'").unwrap();
    assert_eq!(
        sandbox.eval("order").unwrap(),
        Value::String("abcabab".into())
    );
    assert_eq!(
        sandbox
            .eval("async function add(n) {return 1 + await Promise.resolve(n)} add(41)")
            .unwrap(),
        Value::Number(42.)
    );
}

#[test]
fn rejected_jobs_resume_the_correct_catch_block() {
    let mut sandbox = vm();
    let result=sandbox.eval("async function fail(){await 0; throw 7} async function test(){try { return await fail(); } catch(e){return e*6}} test()").unwrap();
    assert_eq!(result, Value::Number(42.));
    assert_eq!(
        sandbox.eval("Promise.reject(6).catch(n=>n*7)").unwrap(),
        Value::Number(42.)
    );
    assert_eq!(
        sandbox.eval("Promise.reject('bad'); 0").unwrap(),
        Value::Number(0.)
    );
    assert_eq!(sandbox.take_unhandled_rejections(), vec!["bad"]);
    assert_eq!(sandbox.eval("1").unwrap(), Value::Number(1.));
}

#[test]
fn nested_jobs_share_fuel() {
    let mut sandbox = Sandbox::new(Limits {
        instructions: 1000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        sandbox.eval("async function f(){while(true) await 1} f()"),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn hooks_return_settled_values() {
    let code=Program::compile("definePlugin({ async start(){ return Promise.resolve(21).then(x=>2*x) }, gatewayBefore: {async READY(data){data.flag=await Promise.resolve(true);return data}} })").unwrap();
    let mut plugin = Plugin::load(vm(), &code).unwrap();
    assert_eq!(plugin.call("start", &[]).unwrap(), Value::Number(42.));
    assert_eq!(
        plugin
            .before("READY", &serde_json::json!({}), Duration::from_millis(100))
            .unwrap(),
        Some(serde_json::json!({"flag":true}))
    );
}

#[test]
fn executor_runs_immediately_and_only_settles_once() {
    let mut sandbox = vm();
    sandbox
        .eval(
            r#"
        let order = "";
        const p = new Promise((resolve, reject) => {
            order += "a";
            resolve(42);
            reject(3);
            throw 5;
        });
        p.then(value => order += value);
        order += "b";
    "#,
        )
        .unwrap();
    assert_eq!(sandbox.eval("order").unwrap(), Value::String("ab42".into()));
    assert_eq!(
        sandbox
            .eval("new Promise(() => { throw 21 }).catch(x => x*2)")
            .unwrap(),
        Value::Number(42.)
    );
}

#[test]
fn executor_adopts_promises_and_thenables() {
    assert_eq!(
        vm().eval("new Promise((resolve,reject)=>{resolve(Promise.resolve(42));reject(1)})")
            .unwrap(),
        Value::Number(42.)
    );
    assert_eq!(
        vm().eval("new Promise(resolve=>resolve({n:42, then(done){ done(this.n) }}))")
            .unwrap(),
        Value::Number(42.)
    );
    assert_eq!(
        vm().eval("let done; const p=new Promise(r=>done=r);done(p);p.catch(()=>42)")
            .unwrap(),
        Value::Number(42.)
    );
}

#[test]
fn continuations_survive_collection_between_calls() {
    let mut sandbox = vm();
    sandbox
        .eval(
            r#"
        let done, cancel, result;
        async function later() {
            const n = {value: 20};
            try {
                result = n.value + await new Promise(r => done = r);
                await new Promise((_, reject) => cancel = reject);
            } catch (e) {
                result += e;
            }
        }
        later();
        0
    "#,
        )
        .unwrap();
    sandbox.eval("done(20)").unwrap();
    sandbox.eval("cancel(2)").unwrap();
    assert_eq!(sandbox.eval("result").unwrap(), Value::Number(42.));
}

#[test]
fn executor_errors_and_limits_are_not_swallowed() {
    assert!(matches!(
        vm().eval("new Promise(42)"),
        Err(Error::Script(_))
    ));
    assert!(matches!(
        vm().eval("new Promise(()=>{})"),
        Err(Error::Script(_))
    ));
    let mut rejected = vm();
    assert_eq!(
        rejected
            .eval("new Promise((_,reject)=>reject('bad')); 0")
            .unwrap(),
        Value::Number(0.)
    );
    assert_eq!(rejected.take_unhandled_rejections(), vec!["bad"]);
    let mut sandbox = Sandbox::new(Limits {
        instructions: 1000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        sandbox.eval("new Promise(()=>{while(true){}})"),
        Err(Error::InstructionLimit)
    ));
}
