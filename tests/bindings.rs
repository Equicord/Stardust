use stardust::{Limits, Sandbox, Value};

fn run(source: &str) -> Value {
    Sandbox::new(Limits::default())
        .unwrap()
        .eval(source)
        .unwrap()
}

#[test]
fn closures_keep_their_original_string_table() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("function make(value) { return { outer: { value }, label: 'first' }; }")
        .unwrap();
    assert_eq!(
        vm.eval("const other = { label: 'second' }; const result = make(42); result.label + result.outer.value + other.label")
            .unwrap(),
        Value::String("first42second".into())
    );
}

#[test]
fn nested_bindings_and_computed_keys() {
    assert_eq!(
        run("const key='x'; const {[key]:[a,,{n:b}], other=2} = {x:[10,0,{n:30}]}; a+b+other"),
        Value::Number(42.)
    );
    assert_eq!(run("const [a=2,,b=40]=[]; a+b"), Value::Number(42.));
    assert_eq!(
        run("let n=0; const {a,b}=(()=>{ n++; return {a:1,b:2}; })(); n+a+b"),
        Value::Number(4.)
    );
}

#[test]
fn defaults_are_lazy_and_only_replace_undefined() {
    assert_eq!(
        run(
            "let n=0; function f(a=++n,{b=a+1}={}){ return b; } f(null); f(false); f(0); f(undefined); n"
        ),
        Value::Number(1.)
    );
    assert_eq!(
        run("const f = ([a=40,b=a+2]=[]) => b; f()"),
        Value::Number(42.)
    );
    assert_eq!(run("const {a=42}={a:null}; a"), Value::Null);
}

#[test]
fn loop_and_catch_bindings() {
    assert_eq!(
        run("let total=0; for(const [a,{b=2}] of [[10,{}],[20,{b:10}]]) total+=a+b; total"),
        Value::Number(42.)
    );
    assert_eq!(
        run("let x; try{throw {data:[42]}}catch({data:[n]}){x=n} x"),
        Value::Number(42.)
    );
}

#[test]
fn rest_parameters_preserve_order() {
    assert_eq!(
        run("function f(a,...xs){ return a+xs[0]+xs[1]+xs.length; } f(10,20,10)"),
        Value::Number(42.)
    );
    assert_eq!(run("const f=(a,...xs)=>xs.length; f()"), Value::Number(0.));
}

#[test]
fn changing_call_arity_keeps_arguments_separate() {
    assert_eq!(
        run(
            "function f(a=2,...tail){return a+tail.length} const g=f.bind(null,10); f(1,2,3); g(...[4,5])+f()+f(26,1,2)"
        ),
        Value::Number(42.)
    );
}

#[test]
fn object_destructuring_assignment() {
    assert_eq!(
        run(
            "let body, contentType; const out = ({ body, contentType } = { body: 'hi', contentType: 'text/plain' }); `${body}|${contentType}|${out.body}`"
        ),
        Value::String("hi|text/plain|hi".into())
    );
    assert_eq!(
        run(
            "let a, b, c; const k = 'x'; const box = {}; ({ a = 10, [k]: b = 20, m: box.v = 12 } = { x: 20 }); a + b + box.v"
        ),
        Value::Number(42.)
    );
    assert_eq!(
        run("let calls = 0; let a; ({ a = ++calls } = { a: 0 }); `${a}:${calls}`"),
        Value::String("0:0".into())
    );
}
