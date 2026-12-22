use stardust::{Error, Sandbox, Value};

fn eval(source: &str) -> Result<Value, Error> {
    Sandbox::new(Default::default())?.eval(source)
}

#[test]
fn short_circuit_paths_retain_instruction_costs() {
    for (source, cost) in [
        ("true || 7", 4),
        ("false && 7", 4),
        ("null ?? 7", 6),
        ("null?.x", 7),
    ] {
        for instructions in [cost - 1, cost] {
            let mut vm = Sandbox::new(stardust::Limits {
                instructions,
                ..Default::default()
            })
            .unwrap();
            let result = vm.eval(source);
            if instructions == cost {
                result.unwrap();
            } else {
                assert!(matches!(result, Err(Error::InstructionLimit)), "{source}");
            }
        }
    }
}

#[test]
fn short_circuits_keys_arguments_and_remaining_chain() {
    for expression in [
        "null?.[n++].missing(n++)",
        "({}).missing?.(n++).x",
        "null?.x[n++]?.(n++)",
        "((null)?.x)?.(n++)",
        "undefined?.(n++).x",
    ] {
        let source = format!("let n=0; const x={expression}; x === undefined && n === 0");
        assert_eq!(eval(&source).unwrap(), Value::Bool(true), "{expression}");
    }
}

#[test]
fn method_receiver_survives_optional_calls_and_groups() {
    for expression in [
        "a?.[key]?.(2)",
        "(a?.add)(2)",
        "(a.add)?.(2)",
        "a?.make().add?.(2)",
        "a.make?.()?.[key](2)",
    ] {
        let source = format!(
            "const key='add'; const a={{x:40,add(n){{return this.x+n}},make(){{return this}}}}; {expression}"
        );
        assert_eq!(eval(&source).unwrap(), Value::Number(42.), "{expression}");
    }
}

#[test]
fn named_reads_keep_getters_and_proxy_keys() {
    assert_eq!(
        eval("const a={n:40,get f(){return function(x){return this.n+x}}}; a?.f?.(2)").unwrap(),
        Value::Number(42.)
    );
    assert_eq!(
        eval("const p = new Proxy({x:42}, {get(t,k){return t[k]}}); p.x").unwrap(),
        Value::Number(42.)
    );
}

#[test]
fn callee_is_read_once_before_arguments() {
    let source = "let n=0; const a={x:40,add(x){return this.x+x}};
        function get(){n++; return a}
        function arg(){a.add=()=>0;return 1}
        get()['add'](arg())+n";
    assert_eq!(eval(source).unwrap(), Value::Number(42.));
}

#[test]
fn optional_scope_ends_at_group_and_does_not_hide_errors() {
    for expression in ["(null?.x).y", "({})?.x.y", "missing?.()", "false?.()"] {
        assert!(
            matches!(eval(expression), Err(Error::Script(_))),
            "{expression}"
        );
    }
}
