use stardust::{Limits, Sandbox, Value};

fn run(source: &str) -> Value {
    Sandbox::new(Limits::default())
        .unwrap()
        .eval(source)
        .unwrap()
}

#[test]
fn returns_pass_through_finally_and_skip_catch() {
    assert_eq!(
        run(
            "let x=0; function f(){try {try{return 2} catch {return 1} finally {x+=3}} finally {x*=2}} f()+x"
        ),
        Value::Number(8.)
    );
    assert_eq!(
        run("function f(){try {throw 2} catch(e){return e} finally {return 42}} f()"),
        Value::Number(42.)
    );
}

#[test]
fn throw_keeps_identity_and_cleanup_order() {
    let code = "let value={}, x=''; try {try {throw value} catch(e){x+='a';throw e} finally{x+='b'}} catch(e){if(e===value) x+='c'} finally{x+='d'} x";
    assert_eq!(run(code), Value::String("abcd".into()));
}

#[test]
fn loop_control_unwinds_correctly() {
    let code = "let x=''; for(const n of [1,2,3,4]){try{if(n===1) continue; if(n===3) break; x+=n}finally{x+='f'}} x";
    assert_eq!(run(code), Value::String("f2ff".into()));
    assert_eq!(
        run("let n=0; try {while(true){n++;break} n++;} finally {n*=2} n"),
        Value::Number(4.)
    );
}

#[test]
fn async_finalizer_preserves_result() {
    assert_eq!(
        run("async function f(){try{return 42} finally{await 1}} f()"),
        Value::Number(42.)
    );
}
