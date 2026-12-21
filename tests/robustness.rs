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
        let source = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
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

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn deep_nesting_is_rejected_without_exhausting_the_stack() {
    let units = [
        "[",
        "{",
        "(",
        "({a:",
        "${",
        "!",
        "-",
        "- ",
        "~",
        "typeof ",
        "new ",
        "...[",
        "a=",
        "a?a:",
        "x=>",
        "a**",
        "if(1)",
        "if(1){}else ",
        "L:",
        "await ",
    ];
    on_small_stack(move || {
        for depth in [10_000, 100_000] {
            for unit in units {
                let body = unit.repeat(depth);
                let source = if unit == "${" {
                    format!("`{body}1")
                } else {
                    format!("{body}1")
                };
                let result = Program::compile(&source);
                assert!(
                    match result {
                        Err(Error::HeapLimit) => source.len() > 1 << 20,
                        Err(Error::Unsupported(_)) => true,
                        _ => false,
                    },
                    "{unit:?} x {depth}: {result:?}"
                );
            }
        }
    });
}

#[test]
fn ambiguous_slashes_cannot_hide_nesting() {
    let deep = "(".repeat(50_000);
    on_small_stack(move || {
        for prefix in [
            "x = {} / ",
            "if (a) {} /\"/; ",
            "a = await / ",
            "function f(){} /'/; ",
            "x = a\n/ ",
            "<!-- \"\n",
            "-->'\n",
            "x\n-->\n",
        ] {
            let result = Program::compile(&format!("{prefix}{deep}"));
            assert!(
                matches!(result, Err(Error::Unsupported(_))),
                "{prefix:?}: {result:?}"
            );
        }
        for chain in ["if (a) x; else ", "if (a) x, y; else "] {
            let result = Program::compile(&format!("{}1", chain.repeat(20_000)));
            assert!(
                matches!(result, Err(Error::Unsupported(_))),
                "{chain:?}: {result:?}"
            );
        }
    });
}

#[test]
fn brackets_inside_literals_and_comments_do_not_count() {
    let open = "([{".repeat(400);
    let tick = '`';
    let source = format!(
        r#"
        // {open}
        /* {open}
           {open} */
        const s = "{open}" + '{open}' + {tick}{open}${{"{open}".length}}{open}{tick};
        const re = /[([{{]{{1}}\(\[\{{/g;
        let n = 0;
        if (s.length) {{}} /\(/.test("(") && n++;
        const half = (s.length) / 2 / 1;
        n += [re.test("(([{{"), half > 0].filter(Boolean).length;
        n
        "#
    );
    on_small_stack(move || {
        let program = Program::compile(&source).unwrap();
        assert_eq!(sandbox().execute(&program).unwrap(), Value::Number(3.));
    });
}

#[test]
fn long_flat_programs_still_compile() {
    let statements = "if (x) { x = x + 1 } else if (y) { y = !y }\nx = -x;\n".repeat(100);
    let source = format!("let x = 1, y = false;\n{statements}x");
    on_small_stack(move || {
        let program = Program::compile(&source).unwrap();
        assert_eq!(sandbox().execute(&program).unwrap(), Value::Number(1.));
    });
}
