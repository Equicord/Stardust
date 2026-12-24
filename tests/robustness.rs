use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
use std::time::Duration;

fn sandbox() -> Sandbox {
    Sandbox::new(Limits {
        heap_bytes: 512 << 10,
        instructions: 25_000,
        ..Limits::default()
    })
    .unwrap()
}

#[test]
fn generated_expressions_match_integer_arithmetic() {
    let mut vm = sandbox();
    let mut state = 42u32;
    for _ in 0..512 {
        let mut value = 7i64;
        let mut expression = value.to_string();
        for _ in 0..12 {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let operand = i64::from(state % 11) + 1;
            let op = match (state >> 16) % 4 {
                0 => {
                    value += operand;
                    '+'
                }
                1 => {
                    value -= operand;
                    '-'
                }
                2 => {
                    value *= operand;
                    '*'
                }
                _ => {
                    value %= operand;
                    '%'
                }
            };
            expression = format!("({expression} {op} {operand})");
        }
        let program = Program::compile(&expression).unwrap();
        assert_eq!(
            vm.execute(&program).unwrap(),
            Value::Number(value as f64),
            "{expression}"
        );
    }
}

#[test]
fn mutated_scripts_compile_or_report_guest_errors() {
    for source in [
        "let a = [1,2,3]; a.map(x => x + 1)[0]",
        "const {x = 42} = {}; x",
        "function f(x){try { return x?.a } finally { x=0 }} f({a:2})",
        "for(let i=0;i<3;i++) { if(i===2)break; }",
        "async function run(){ return await Promise.resolve('ok') } run()",
        "let s = '🙂'; /abc/i.test(s)",
    ] {
        let mut accepted = 0;
        let mut rejected = 0;
        for (i, ch) in source.char_indices() {
            for edit in ["", ")", "☃", "\0"] {
                let mut input = source.to_owned();
                input.replace_range(i..i + ch.len_utf8(), edit);
                match Program::compile(&input) {
                    Ok(p) => {
                        let result = sandbox().execute(&p);
                        assert!(
                            !matches!(
                                result,
                                Err(Error::InvalidBytecode
                                    | Error::Closed
                                    | Error::InvalidLimits
                                    | Error::Host(_))
                            ),
                            "{input:?}: {result:?}"
                        );
                        accepted += 1;
                    }
                    Err(Error::Syntax(_) | Error::Unsupported(_)) => rejected += 1,
                    Err(e) => panic!("{input:?}: {e}"),
                }
            }
        }
        assert!(accepted > 0 && rejected > 0);
    }
}

#[test]
fn source_and_nesting_limits_leave_the_vm_usable() {
    let mut vm = sandbox();
    assert!(matches!(
        Program::compile(&" ".repeat(1024 * 1024 + 1)),
        Err(Error::HeapLimit)
    ));
    for depth in [64, 80, 96] {
        let source = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
        assert!(matches!(vm.eval(&source), Err(Error::Unsupported(_))));
    }
    assert_eq!(vm.eval("21*2").unwrap(), Value::Number(42.));
}

#[test]
fn transient_gateway_data_and_timers_are_collected() {
    let bundle = Program::compile(
        r#"
        let count=0;
        const cache=new WeakMap();
        definePlugin({
            gatewayBefore:{
                async UPDATE(data){
                    const b=new Uint8Array(8192);
                    b[0]=data.id;
                    cache.set(data,{b,data});
                    await 0;
                    const value=cache.get(data).b[0];
                    setTimeout(()=>{ count+=value },0);
                    return {value};
                }
            },
            count(){ return count }
        })
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(sandbox(), &bundle).unwrap();
    let mut sum = 0;
    let rounds = std::env::var("STARDUST_STRESS_ROUNDS")
        .map_or(2048, |s| s.parse::<u32>().unwrap().clamp(2048, 100_000));
    for id in 0..rounds {
        let event = json!({"id":id,"payload":"x".repeat(4096)});
        let value = id % 256;
        let timeout = Duration::from_secs(1);
        assert_eq!(
            plugin.before("UPDATE", &event, timeout).unwrap(),
            Some(json!({"value":value}))
        );
        let now = plugin.next_timer().unwrap();
        assert_eq!(plugin.poll_timers(now, timeout).unwrap(), 1);
        assert!(plugin.next_timer().is_none());
        sum += value;
    }
    assert_eq!(
        plugin.call("count", &[]).unwrap(),
        Value::Number(f64::from(sum))
    );
}

#[test]
fn retained_data_exhausts_a_fixed_budget() {
    let mut vm = sandbox();
    vm.eval("const retained=[]").unwrap();
    let allocate = Program::compile("retained.push(new Uint8Array(32768))").unwrap();
    for _ in 0..=16 {
        match vm.execute(&allocate) {
            Ok(_) => (),
            Err(Error::HeapLimit) => {
                assert!(matches!(vm.eval("0"), Err(Error::Closed)));
                return;
            }
            Err(e) => panic!("{e}"),
        }
    }
    panic!("retained buffers exceeded the guest heap");
}

#[test]
fn deeply_nested_source_is_rejected_without_overflowing_the_stack() {
    for unit in ["(", "[", "!", "a=>", "`${", "if(a);else ", "[("] {
        let source = unit.repeat(20_000);
        assert!(Program::compile(&source).is_err(), "{unit}");
    }
    let source = format!("{}42{}", "(".repeat(20_000), ")".repeat(20_000));
    assert_eq!(sandbox().eval(&source).unwrap(), Value::Number(42.));
}

#[test]
fn parentheses_keep_optional_chain_boundaries_and_receivers() {
    let mut vm = sandbox();
    assert_eq!(
        vm.eval("const o={n:3,f(){return this?.n}}; let t=0; try { (o.x?.y).z } catch(e) { t=1 } [o.x?.y.z===undefined,t,(o.f)(),(o?.f)(),(((o))).n,(0,o.f)()===undefined,(1+2)*3,(-2)**2].join()")
            .unwrap(),
        Value::String("true,1,3,3,3,true,9,4".into())
    );
}

#[test]
fn scope_exits_cannot_expand_a_program_without_limit() {
    let source = format!(
        "while(1){{{}{}{}}}",
        "{let a;".repeat(55),
        "break;".repeat(100_000),
        "}".repeat(55)
    );
    assert!(matches!(
        Program::compile(&source),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn json_conversion_is_charged_to_the_heap() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("let o={a:1}, a=[], b=[]; for(let i=0;i<500;i++)a.push(o); for(let i=0;i<350;i++)b.push(a); JSON.stringify(b).length"),
        Err(Error::HeapLimit)
    ));
    let mut vm = sandbox();
    assert_eq!(
        vm.eval(r#"let e=''; try { JSON.parse('{"a":1} x') } catch(x) { e='caught' } e + JSON.stringify(JSON.parse(' {"b":[1,null,"x"],"a":{"c":1.5},"a":true} '))"#)
            .unwrap(),
        Value::String(r#"caught{"a":true,"b":[1,null,"x"]}"#.into())
    );
}

#[test]
fn replaced_extra_hooks_run_after_the_plugin_hook() {
    let bundle = Program::compile(
        "globalThis.extraHooks={gatewayBefore:{X(){return 'old'}}};
        definePlugin({gatewayBefore:{X(){globalThis.extraHooks={gatewayBefore:{X(){return 'new'}}}}}})",
    )
    .unwrap();
    let mut plugin = Plugin::load(sandbox(), &bundle).unwrap();
    assert_eq!(
        plugin
            .before("X", &json!({}), Duration::from_secs(1))
            .unwrap(),
        Some(json!("new"))
    );
}
