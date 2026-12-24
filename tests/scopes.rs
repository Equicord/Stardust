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

#[test]
fn lexical_slots_respect_mutability_and_nested_scopes() {
    assert_eq!(
        eval("function f(x){const k=x+1;let y=k*2;y+=x;return y}f(5)+f(6)"),
        Value::Number(37.)
    );
    assert_eq!(
        eval("function f(x){const k=x; k=3}let n=0;try{f(1)}catch(e){n=42}n"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function f(x){let y=x;{let y=0;y++}return y}f(42)"),
        Value::Number(42.)
    );
}

#[test]
fn captured_slots_read_current_values_and_respect_shadowing() {
    assert_eq!(
        eval("function f(x){let y=1;const read=()=>x+y;x++;y=20;return read}f(21)()"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function f(x){const read=()=>{let x=42;return x};return read}f(1)()"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function f(){const read=()=>x;let x=42;return read}f()()"),
        Value::Number(42.)
    );
}

#[test]
fn lexical_slots_after_branches_and_defaults() {
    assert_eq!(
        eval(
            "function f(n){if(n<0)return 0;while(n>2)n--;const x=n?20:1;let y=x+1;return y*2}f(-1)+f(5)"
        ),
        Value::Number(42.)
    );
    assert_eq!(
        eval("let x=20;function f(y=x){const x=22;return y+x}f()"),
        Value::Number(42.)
    );
    assert_eq!(
        eval(
            "function f(n){const read=()=>x;if(n)return 0;const x=42;return read()}f(true)+f(false)"
        ),
        Value::Number(42.)
    );
}

#[test]
fn register_binary_preserves_aliasing_fallback_and_branch_targets() {
    assert_eq!(
        eval("function f(x,y){x=x+y;y=x*y;return y} f(4,2)"),
        Value::Number(12.)
    );
    assert_eq!(
        eval("function f(x,y){x=x+y;return x} f('a','b')"),
        Value::String("ab".into())
    );
    assert_eq!(
        eval("function f(x,y){x=x+y;return x} f(...[40,2])"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function f(x,y){return (x || 0) + y} f(0,42)"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function f(x,y){return x<y ? x+y : x-y} f(40,2)"),
        Value::Number(38.)
    );
}

#[test]
fn register_moves_branches_and_arguments_keep_their_instruction_cost() {
    for (source, cost) in [
        ("function f(x,y){x=y;return x?x+2:1} f(1,40)", 17),
        ("function f(x){return x>1?x-1:0} f(43)", 15),
        (
            "function g(x,y){return x+y} function f(x,y){return g(x,y)} f(40,2)",
            18,
        ),
    ] {
        for instructions in [cost - 1, cost] {
            let result = Sandbox::new(Limits {
                instructions,
                ..Limits::default()
            })
            .unwrap()
            .eval(source);
            if instructions == cost {
                assert_eq!(result.unwrap(), Value::Number(42.));
            } else {
                assert!(matches!(result, Err(Error::InstructionLimit)));
            }
        }
    }
}

#[test]
fn register_loads_keep_fallbacks_and_jump_targets() {
    assert_eq!(
        eval("function f(x,y){x=y;return x?x+2:0} f(1,'4')"),
        Value::String("42".into())
    );
    assert_eq!(
        eval("function f(x,y){return x<2?x:y} f(...[2,42])"),
        Value::Number(42.)
    );
    assert_eq!(
        eval("function g(a,b){return a+b} function f(x,y){return g(x||40,y)} f(0,2)"),
        Value::Number(42.)
    );
}

#[test]
fn closures_capture_each_loop_iteration() {
    for (source, expected) in [
        (
            "const f=[];for(let i=0;i<3;i++)f.push(()=>i);f.map(g=>g()).join()",
            "0,1,2",
        ),
        (
            "const f=[];for(let i=0;i<4;i++){if(i===1)continue;f.push(()=>i);i+=0}f.map(g=>g()).join()",
            "0,2,3",
        ),
        (
            "function r(){const f=[];for(let i=0;i<3;i++){f.push(()=>i++)}f[0]();return f.map(g=>g())}r().join()",
            "1,1,2",
        ),
        (
            "function r(){const f=[];for(const x of [1,2,3,4]){const y=x*2;if(x===2)continue;if(x===4)break;f.push(()=>x+y)}const z=9;return [...f.map(g=>g()),(()=>z)()]}r().join()",
            "3,9,9",
        ),
        (
            "function r(){let out=[];for(const a of [1,2]){let k=a;const f=()=>k;for(const b of [3,4]){const h=()=>b+k;if(b===4)break;out.push(h())}out.push(f())}return out}r().join()",
            "4,1,5,2",
        ),
        (
            "function r(){let out=[];for(let i=0;i<3;i++){switch(i){case 1:{const q=i;out.push((()=>q)());continue}default:let w=i;out.push((()=>w+10)())}out.push(i)}return out}r().join()",
            "10,0,1,12,2",
        ),
    ] {
        assert_eq!(eval(source), Value::String(expected.into()), "{source}");
    }
}

#[test]
fn variables_cannot_be_read_before_their_declaration() {
    for source in [
        "function f(){x;let x=1}f()",
        "function f(){x=2;let x=1}f()",
        "function f(){let x=x+1}f()",
        "function f(){typeof x;let x=1}f()",
        "function f(){const g=()=>x;g();let x=1}f()",
        "function f(){const g=()=>{x=2};g();let x=1}f()",
        "function f(n){switch(n){case 0:let x=1;break;case 1:return x}}f(1)",
        "function f(n){switch(n){case 0:let x=1;break;case 1:x=3}}f(1)",
        "const x=1;function f(){{x;const x=2}}f()",
    ] {
        let error = Sandbox::new(Limits::default())
            .unwrap()
            .eval(source)
            .unwrap_err();
        assert!(
            matches!(&error, Error::Script(m) if m == "x is not defined"),
            "{source}: {error:?}"
        );
    }
    for source in [
        "function f(){const x=1;x=2}f()",
        "function f(){const x=1;(()=>{x=2})()}f()",
        "function f(){for(const x=0;x<2;x++);}f()",
    ] {
        let error = Sandbox::new(Limits::default())
            .unwrap()
            .eval(source)
            .unwrap_err();
        assert!(
            matches!(&error, Error::Script(m) if m == "cannot assign to x"),
            "{source}: {error:?}"
        );
    }
}

#[test]
fn registers_survive_await_try_and_getters() {
    for (source, expected) in [
        (
            "async function f(a,...r){let s=a;for(let i=0;i<r.length;i++){const v=await r[i];s+=v;try{if(i===1)throw i;s+='.'}catch(e){s+=await e}finally{s+='!'}}const g=()=>s+a;return g()}f('a','b','c',Promise.resolve('d'))",
            "ab.!c1!d.!a",
        ),
        (
            "function f(a,a){let b=a;{let b=a+1;{let c=b;a=c}}return [a,b].join()}f(1,2)",
            "3,2",
        ),
        (
            "function f(x){const o={get v(){return x},m(){return this.v+x}};x=o.m();return o.v}f('a')",
            "aa",
        ),
        (
            "function f(){let s='';for(const x of ['a','b','c']){try{if(x==='b')continue;s+=x;if(x==='c')return s+x}finally{s+='-'}}}f()",
            "a--cc",
        ),
        (
            "function f(s){const t=s;s+='x';s+=s;s=t+s;return s+t}f('a')",
            "aaxaxa",
        ),
        (
            "function f(a=1,{b}={b:a+1},[c]=[b+1]){let d=a+b+c;var a;return [a,b,c,d,()=>d].slice(0,4).join()}f()",
            "1,2,3,6",
        ),
    ] {
        assert_eq!(eval(source), Value::String(expected.into()), "{source}");
    }
}
