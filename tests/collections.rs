use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn spread_preserves_evaluation_order() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(
            r#"
        const a = [2,3];
        const b = [1, ...a, 4, ...new Uint8Array([5]), ..."👋!"];
        a[0] = 99;
        b.length === 7 && b[1] === 2 && b[3] === 4 && b[4] === 5 && b[5] === "👋" && b[6] === "!"
    "#
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(vm.eval(r#"
        let i = 0;
        const original = Object.freeze({name: "original", a: 4});
        const changed = { a: 1, ...original, ...undefined, ...null, [i++]: i, ["na" + "me"]: "changed" };
        changed[0] === 1 && i === 1 && changed.name === "changed" && changed.a === 4 && original.name === "original"
    "#).unwrap(),Value::Bool(true));
}

#[test]
fn object_spread_copies_indices_but_not_array_length() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let result = vm
        .eval(
            r#"
        const data = {...[1,2,3], ..."ab", ...new Uint8Array([9])};
        data[0] === 9 && data[1] === "b" && data[2] === 3 && data.length === undefined
    "#,
        )
        .unwrap();
    assert_eq!(result, Value::Bool(true));
    assert!(matches!(vm.eval("[...{}]"), Err(Error::Script(_))));
}

#[test]
fn spread_obeys_heap_and_instruction_limits() {
    let mut vm = Sandbox::new(Limits {
        instructions: 200,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("let a=[]; a[1000000000] = 1; [...a]"),
        Err(Error::InstructionLimit)
    ));
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 8192,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("[...new Uint8Array(512)]"),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn iterate_collections_and_truncate_arrays() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(
            r#"
        const m = new Map([["one",1],["two",2]]);
        const s = new Set(["a","b","a"]);
        let result = "";
        for (const [key, value] of m) result += key + value;
        for (const item of s) result += item;
        const a = [...s];
        result === "one1two2ab" && a.pop() === "b" && a.length === 1 && a[1] === undefined
    "#
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval("const [first, second] = '🙂b'; first==='🙂' && second==='b'")
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn old_objects_retain_new_references_across_collections() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("const root={}; const key={}; const weak=new WeakMap(); function read(){return root.child.n+weak.get(key).n} 0").unwrap();
    vm.eval("root.child={n:40}; weak.set(key,{n:2}); 0")
        .unwrap();
    for _ in 0..5 {
        vm.eval("({temporary:[1,2,3]}); 0").unwrap();
    }
    assert_eq!(vm.eval("read()").unwrap(), Value::Number(42.));
}

#[test]
fn repeated_spread_calls_release_each_temporary_once() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("function sum(x,y){return x.n+y.n} function f(n){let a={n};let b={n:42-n};sum(...[a,b]);return sum(...[b,a])} 0").unwrap();
    let program = stardust::Program::compile("f(17)").unwrap();
    for _ in 0..100 {
        assert_eq!(vm.execute(&program).unwrap(), Value::Number(42.));
    }
}

#[test]
fn far_indexes_stay_sparse() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for (source, expected) in [
        ("let a=[1]; a[500000]=2; a.length", "500001"),
        ("a[500000]+a[0]", "3"),
        ("String(a[499999])", "undefined"),
        ("a[70000]=5; Object.keys(a).join()", "0,70000,500000"),
        ("a[500000]=7; a[500000]", "7"),
        ("[500000 in a, 4 in a, 0 in a].join()", "true,false,true"),
        ("a.length=100000; Object.keys(a).join()", "0,70000"),
        ("a.push(9); a.length + ':' + a[100000]", "100001:9"),
        ("a.length=2; a.push(3); a.join()", "1,,3"),
    ] {
        assert_eq!(
            vm.eval(&format!("{source} + ''")).unwrap(),
            Value::String(expected.into()),
            "{source}"
        );
    }
}
