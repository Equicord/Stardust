use stardust::{Error, Sandbox, Value};

fn eval(source: &str) -> Result<Value, Error> {
    Sandbox::new(Default::default())?.eval(source)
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
