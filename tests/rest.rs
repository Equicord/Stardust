use stardust::{Error, Limits, Sandbox, Value};

fn run(source: &str) -> Value {
    Sandbox::new(Limits::default())
        .unwrap()
        .eval(source)
        .unwrap()
}

#[test]
fn computed_exclusions_run_once_and_preserve_key_order() {
    assert_eq!(
        run(
            "let n=0; const {[++n]:x,a:renamed,...r}={a:1,1:2,z:3,b:4}; n===1 && renamed===1 && x===2 && r.a===undefined && r[1]===undefined && Object.keys(r)[0]==='z' && r.b===4"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        run("const {a:{x,...rest},...other}={a:{x:1,y:2},z:40};rest.y+other.z"),
        Value::Number(42.)
    );
}

#[test]
fn invalid_rest_sources_raise_catchable_script_errors() {
    for pattern in ["[...tail]", "[first,...tail]"] {
        let code = format!(
            "let caught=false; try {{const {pattern}={{length:'bad'}}}} catch(e) {{caught=true}} caught"
        );
        assert_eq!(run(&code), Value::Bool(true));
    }
}

#[test]
fn array_rest_uses_remaining_items() {
    assert_eq!(
        run("const [a,,...rest]=[2,0,40]; a+rest[0]"),
        Value::Number(42.)
    );
    assert_eq!(
        run("const [x=42,...tail]=[]; x+tail.length"),
        Value::Number(42.)
    );
    assert_eq!(
        run("function f([,...ys]){return ys[0]} f(new Uint8Array([1,42]))"),
        Value::Number(42.)
    );
}

#[test]
fn spread_preserves_order_receiver_and_optional_short_circuit() {
    assert_eq!(
        run(
            "const obj={base:10, f(...a){return this.base+a[0]+a[1]+a[2]+a[3]}}; obj.f(2,...[10,10],...new Uint8Array([10]))"
        ),
        Value::Number(42.)
    );
    assert_eq!(
        run("let a=[40]; function sum(x,y){return x+y} sum(...a,a[0]=2)"),
        Value::Number(42.)
    );
    assert_eq!(
        run("let n=0; const missing=null; missing?.(...[++n]); n"),
        Value::Number(0.)
    );
    assert_eq!(run("new Uint8Array(...[[42]])[0]"), Value::Number(42.));
}

#[test]
fn sparse_rest_and_argument_spread_consume_fuel() {
    for source in [
        "const x=[];x[99999999]=1;const [a,...r]=x;",
        "const x=[];x[99999999]=1;(()=>0)(...x)",
    ] {
        let mut vm = Sandbox::new(Limits {
            instructions: 100,
            ..Default::default()
        })
        .unwrap();
        let result = vm.eval(source);
        assert!(
            matches!(result, Err(Error::InstructionLimit)),
            "{source} got {result:?}"
        );
    }
}
