use stardust::{Error, Limits, Program, Sandbox, Value};

fn eval(code: &str) -> Value {
    Sandbox::new(Limits::default()).unwrap().eval(code).unwrap()
}

#[test]
fn stack_locals_survive_recursion_and_restore_the_caller() {
    assert_eq!(
        eval("function sum(n){var saved=n;return n ? sum(n-1)+saved : 0} 6+sum(8,99)"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("const o={n:40,f(x,y){var z=x;return this.n+z+(y??0)}}; o.f(2)"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function fail(x){throw x} function f(n){try {fail(n)} catch(x){return x+n}} f(21)"),
        Value::Number(42.)
    );
}

#[test]
fn parameter_slots_follow_shadowing_and_captured_writes() {
    assert_eq!(
        eval(
            "function f(x,y){var n=1;const add=()=>{n+=y;x++};{let y=50;add();n+=y}return n+x+y} f(1,2)"
        ),
        Value::Number(57.)
    );
    assert_eq!(
        eval("function f(x){var x; var y; y=x++;return typeof y+':'+y+':'+x} f(3)"),
        Value::String("number:3:4".into())
    );
    assert_eq!(
        eval(
            "const o={n:3,f(x,y=2,...args){var z=args[0];return this.n+x+y+z}}; o.f(5,undefined,7)"
        ),
        Value::Number(17.)
    );
}

#[test]
fn lookup_keeps_shadowing_as_a_scope_grows() {
    assert_eq!(
        eval("let x=1, y=2; { let x=3, a=0, b=0, c=0; y+=x; let d=0; x+=y; y+=x; } x+y"),
        Value::Number(14.0)
    );
}

#[test]
fn var_uses_function_scope_and_hoists_without_overwriting() {
    assert_eq!(eval("var a=1; { var a=2; } var a; a"), Value::Number(2.0));
    assert_eq!(
        eval(
            "function f(x){ if(false){var hidden=1} var x; return hidden===undefined && x===42 } f(42)"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        eval("let x=1; function f(){ {var x=3} return x; } f()+x"),
        Value::Number(4.0)
    );
    assert_eq!(
        eval("{var {n}={n:2}} for(var i of [3,4]){} n+i"),
        Value::Number(6.0)
    );
}

#[test]
fn loop_closures_capture_their_own_iteration() {
    assert_eq!(
        eval("let a=[];for(let i=0;i<3;i++){a[i]=()=>i} a[0]()+a[1]()+a[2]()"),
        Value::Number(3.0)
    );
    assert_eq!(
        eval("let a=[];for(var i=0;i<3;i++){a[i]=()=>i} a[0]()+a[1]()+a[2]()"),
        Value::Number(9.0)
    );
    assert_eq!(
        eval("let f; for(let i=0, start=()=>i;i<3;i++){f=start;continue} f()"),
        Value::Number(0.0)
    );
}

#[test]
fn nested_arrows_capture_the_nearest_receiver() {
    assert_eq!(
        eval("const a={n:42,read(){return ()=>()=>this.n}}; const b={n:0,f:a.read()}; b.f()()"),
        Value::Number(42.0)
    );
    assert_eq!(
        eval("class A { n=42; read(f=()=>this.n){return f()} } new A().read()"),
        Value::Number(42.0)
    );
}

#[test]
fn nested_blocks_keep_declarations_local_across_continue() {
    assert_eq!(
        eval(
            "let x=2; let n=0; for(let i=0;i<3;i++){{if(i===1){continue}} {function x(){return 20} n+=x()}} n+x"
        ),
        Value::Number(42.0)
    );
}

#[test]
fn duplicate_lexical_declarations_fail_before_execution() {
    for code in [
        "let n; let n;",
        "var x; const x=2",
        "let {a:x,b:x}={}",
        "if(false){let x; var x;}",
    ] {
        assert!(
            matches!(Program::compile(code), Err(Error::Syntax(_))),
            "{code}"
        );
    }
    assert_eq!(eval("let x=1;{let x=2} x"), Value::Number(1.0));
}
