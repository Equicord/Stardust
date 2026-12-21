use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
use std::time::Duration;

fn sandbox() -> Sandbox {
    Sandbox::new(Limits::default()).unwrap()
}

#[test]
fn bootstrap_objects_and_bindings_are_read_only() {
    let vm = sandbox().with_prelude(&Program::compile("function check() {return false}").unwrap());
    let code = Program::compile("function check() {return true} definePlugin({})").unwrap();
    assert!(matches!(Plugin::load(vm, &code), Err(Error::Script(_))));
    for source in [
        "Array.prototype = {}",
        "Array.from = 1",
        "Object.entries = 1",
        "String.raw = 1",
        "String.prototype.extra = 1",
        "Number.prototype.extra = 1",
        "Date.prototype.extra = 1",
        "Math.extra = 1",
        "JSON.extra = 1",
        "Intl.extra = 1",
        "function Error() {}",
        "globalThis.Map = 1",
        "var Set;",
        "function checkLocale() {}",
    ] {
        assert!(
            matches!(sandbox().eval(source), Err(Error::Script(_))),
            "{source}"
        );
    }
    let vm = sandbox()
        .with_prelude(&Program::compile("function check() {return [1].includes(2)}").unwrap());
    let code = Program::compile(
        "try { Array.prototype = {} } catch {} definePlugin({run(){return check()}})",
    )
    .unwrap();
    assert_eq!(
        Plugin::load(vm, &code).unwrap().call("run", &[]).unwrap(),
        Value::Bool(false)
    );
}

#[test]
fn string_property_scans_consume_fuel() {
    let text = "é".repeat(256);
    for key in [".length", "[255]"] {
        let mut vm = Sandbox::new(Limits {
            instructions: 100,
            ..Limits::default()
        })
        .unwrap();
        assert!(matches!(
            vm.eval(&format!("'{text}'{key}")),
            Err(Error::InstructionLimit)
        ));
    }
    let mut vm = Sandbox::new(Limits {
        instructions: 100,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("new Uint8Array(16).set('1234567890123456')"),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn dispatch_shares_fuel_across_matching_hooks() {
    let vm = Sandbox::new(Limits {
        instructions: 1000,
        ..Limits::default()
    })
    .unwrap();
    let code = Program::compile(
        "function work(){for(let i=0;i<45;i++);} definePlugin({gateway:{READY:work,'*':work}})",
    )
    .unwrap();
    let mut plugin = Plugin::load(vm, &code).unwrap();
    plugin.after("OTHER", &json!({})).unwrap();
    assert!(matches!(
        plugin.after("READY", &json!({})),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn separate_globals_and_no_ambient_host() {
    let mut first = sandbox();
    first.eval("globalThis.secret = 42").unwrap();
    assert_eq!(first.eval("secret").unwrap(), Value::Number(42.));
    let mut second = sandbox();
    for name in [
        "secret",
        "require",
        "process",
        "fetch",
        "Deno",
        "std",
        "os",
        "WebSocket",
        "host",
        "eval",
        "Function",
    ] {
        assert_eq!(
            second.eval(&format!("typeof {name}")).unwrap(),
            Value::String("undefined".into())
        );
    }
}

#[test]
fn compiled_plugins_keep_separate_closures_and_receivers() {
    let program = Program::compile(
        "let n = 0; definePlugin({ base: 2, add(x) { n += x; return this.base + n } })",
    )
    .unwrap();
    let mut a = Plugin::load(sandbox(), &program).unwrap();
    let mut b = Plugin::load(sandbox(), &program).unwrap();
    drop(program);
    for (plugin, input, expected) in [(&mut a, 40., 42.), (&mut b, 0., 2.)] {
        assert_eq!(
            plugin.call("add", &[Value::Number(input)]).unwrap(),
            Value::Number(expected)
        );
    }
    assert_eq!(
        a.call("add", &[Value::Number(1.)]).unwrap(),
        Value::Number(43.)
    );
}

#[test]
fn variables_branching_and_loops() {
    let code =
        "function sum(n) { let s=0; for(let i=0;i<n;i++) { if(i%2===0) s+=i; } return s; } sum(6)";
    assert_eq!(sandbox().eval(code).unwrap(), Value::Number(6.));
    assert_eq!(
        sandbox().eval("const f = x => y => x+y; f(2)(40)").unwrap(),
        Value::Number(42.)
    );
    assert_eq!(
        sandbox().eval("const obj={n:1}; obj.n+=2; obj.n").unwrap(),
        Value::Number(3.)
    );
    assert!(sandbox().eval("const x=2; x=3").is_err());
}

#[test]
fn instruction_and_time_limits_close_the_vm() {
    let mut vm = Sandbox::new(Limits {
        instructions: 100,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("while(true) {}"),
        Err(Error::InstructionLimit)
    ));
    assert!(matches!(vm.eval("1"), Err(Error::Closed)));
    let program = Program::compile("definePlugin({ run(){for(;;){} } })").unwrap();
    let mut plugin = Plugin::load(sandbox(), &program).unwrap();
    assert!(matches!(
        plugin.call_with_timeout(Duration::from_nanos(1), "run", &[]),
        Err(Error::Timeout)
    ));
    assert!(matches!(plugin.call("run", &[]), Err(Error::Closed)));
}

#[test]
fn heap_and_stack_limits() {
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 8192,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("let s='ab'; while(true) s+=s"),
        Err(Error::HeapLimit)
    ));
    assert!(matches!(
        sandbox().eval("new Uint8Array(1e10)"),
        Err(Error::HeapLimit)
    ));
    assert!(matches!(
        sandbox().eval("function f(){return f()} f()"),
        Err(Error::StackLimit)
    ));
}

#[test]
fn host_calls_and_arguments_are_explicit() {
    let mut vm = sandbox();
    vm.register("host.echo", |args| Ok(args[0].clone()))
        .unwrap();
    let mut plugin = Plugin::load(
        vm,
        &Program::compile("definePlugin({ run(x){return host.echo(x)} })").unwrap(),
    )
    .unwrap();
    let input = Value::String("'); throw 1; //".into());
    assert_eq!(
        plugin.call("run", std::slice::from_ref(&input)).unwrap(),
        input
    );
}

#[test]
fn unsupported_code_never_runs() {
    let mut vm = sandbox();
    vm.register("host.fail", |_| panic!("unexpected call"))
        .unwrap();
    assert!(matches!(
        vm.eval("host.fail(); function* f(){}"),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(vm.eval("let = ;"), Err(Error::Syntax(_))));
    assert!(matches!(
        Plugin::load(vm, &Program::compile("1").unwrap()),
        Err(Error::MissingPlugin)
    ));
}

#[test]
fn gateway_before_uses_structured_data() {
    let program=Program::compile("definePlugin({gatewayBefore:{ READY(data){ data.nested[0].flag = true; return data; }, CANCEL(){return false}, SKIP(){} }})").unwrap();
    let mut plugin = Plugin::load(sandbox(), &program).unwrap();
    let timeout = Duration::from_millis(100);
    let input = json!({"nested":[{"flag":false}],"text":"throw 'x'"});
    assert_eq!(
        plugin.before("READY", &input, timeout).unwrap(),
        Some(json!({"nested":[{"flag":true}],"text":"throw 'x'"}))
    );
    assert_eq!(
        plugin.before("CANCEL", &input, timeout).unwrap(),
        Some(json!(false))
    );
    assert_eq!(plugin.before("SKIP", &input, timeout).unwrap(), None);
    assert_eq!(plugin.before("OTHER", &input, timeout).unwrap(), None);
}

#[test]
fn freezes_properties_and_preserves_permission_bits() {
    assert!(sandbox().eval("const a=Object.freeze({}); a.b=1").is_err());
    assert_eq!(
        sandbox()
            .eval("const {p}=Object.freeze({p:1n<<46n}); p|1n")
            .unwrap(),
        Value::BigInt((1 << 46) | 1)
    );
}

#[test]
fn catch_unwinds_calls_but_cannot_reset_fuel() {
    assert_eq!(
        sandbox()
            .eval("function fail(){throw {n:42}} let x; try {fail()} catch(e){x=e.n} x")
            .unwrap(),
        Value::Number(42.)
    );
    assert_eq!(sandbox().eval("function f(){try{return 1}catch{return 2}} let x=f(); try {missing()} catch {x+=1} x").unwrap(),Value::Number(2.));
    let mut vm = Sandbox::new(Limits {
        instructions: 500,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("try {while(true){try {throw 0} catch {}}} catch {}"),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn nested_loop_control_restores_scopes() {
    let mut vm = sandbox();
    assert_eq!(vm.eval("let n=0; for(const x of [1,2,3,4]) {try { if(x===2)continue; if(x===4)break; n+=x; } catch {n=-1} } n").unwrap(), Value::Number(4.));
    assert_eq!(
        vm.eval("while(true){for(let i=0;i<3;i++){ if(i===1)continue; n+=i; } break;} n")
            .unwrap(),
        Value::Number(6.)
    );
}

#[test]
fn plugin_collections_keep_state() {
    let program=Program::compile("const s = new Set([2,2,3]); const m = new Map([[2,40]]); definePlugin({run(){if(s.has(3))return m.get(2)+s.size}})").unwrap();
    let mut plugin = Plugin::load(sandbox(), &program).unwrap();
    assert_eq!(plugin.call("run", &[]).unwrap(), Value::Number(42.));
}

#[test]
fn rejected_host_calls_cannot_be_caught_by_scripts() {
    let mut vm = sandbox();
    vm.register("host.deny", |_| Err(Error::Host("denied".into())))
        .unwrap();
    assert!(matches!(
        vm.eval("try { host.deny() } catch {}"),
        Err(Error::Host(_))
    ));
    assert!(matches!(vm.eval("1"), Err(Error::Closed)));
}

#[test]
fn cyclic_event_results_are_bounded() {
    let program =
        Program::compile("definePlugin({gatewayBefore:{ TEST(x) {x.cycle=x;return x} }})").unwrap();
    let mut plugin = Plugin::load(sandbox(), &program).unwrap();
    assert!(matches!(
        plugin.before("TEST", &json!({}), Duration::from_millis(100)),
        Err(Error::StackLimit)
    ));
    assert!(matches!(plugin.call("start", &[]), Err(Error::Closed)));
}

#[test]
fn bytecode_held_by_closures_counts_toward_the_heap() {
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 32 << 10,
        ..Limits::default()
    })
    .unwrap();
    let mut limit_hit = false;
    for n in 0..10 {
        let program =
            Program::compile(&format!("function f{n}(){{return '{}'}}", "x".repeat(6000))).unwrap();
        match vm.execute(&program) {
            Ok(_) => assert!(n < 6),
            Err(Error::HeapLimit) => {
                limit_hit = true;
                break;
            }
            Err(e) => panic!("{e}"),
        }
    }
    assert!(limit_hit);
}
