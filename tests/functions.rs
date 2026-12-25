use stardust::{Error, Limits, Sandbox, Value};

fn check(source: &str) {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval(source).unwrap(), Value::Bool(true), "{source}");
}

fn caught(source: &str) -> String {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let source = format!(
        "let text = 'nothing thrown'; try {{ {source} }} catch (e) {{ text = String(e.message ?? e); }} text"
    );
    match vm.eval(&source).unwrap() {
        Value::String(text) => text.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn call_and_apply_set_the_receiver() {
    check(
        r#"
        function add(a, b) { return this.base + a + b; }
        const from = { base: 1 };
        const max = Math.max.apply(null, [3, 9, 4]);
        add.call(from, 2, 3) === 6 && add.apply(from, [2, 3]) === 6 && max === 9
            && [].slice.call([1, 2, 3], 1).length === 2
            && "abc".slice.call("hello", 1, 3) === "el"
            && (() => 5).call() === 5 && add.apply({ base: "x" }).includes("undefined")
        "#,
    );
}

#[test]
fn apply_takes_lists_and_nothing() {
    check(
        r#"
        const count = function () { return arguments.length; };
        count.apply(null) === 0 && count.apply(null, null) === 0 && count.apply(null, undefined) === 0
            && count.apply(null, new Uint8Array(4)) === 4
            && count.apply(null, { length: 2, 0: "a" }) === 2
            && count.apply(null, []) === 0
        "#,
    );
    assert_eq!(
        caught("(() => 1).apply(null, 5)"),
        "expected a list of arguments"
    );
    assert_eq!(
        caught("(() => 1).apply(null, { length: 1e9 })"),
        "too many arguments"
    );
}

#[test]
fn call_reaches_through_bound_functions() {
    check(
        r#"
        function pair(a, b) { return this.id + a + b; }
        const bound = pair.bind({ id: "x" }, "a");
        const invoke = pair.call.bind(pair);
        const has = Function.prototype.call.bind([].includes);
        bound.call({ id: "y" }, "b") === "xab" && bound.apply(null, ["c"]) === "xac"
            && invoke({ id: "z" }, 1, 2) === "z12" && has([1, 2], 2) && !has([1], 2)
        "#,
    );
}

#[test]
fn length_stops_at_the_first_default_or_rest() {
    check(
        r#"
        class Shape { constructor(a, b) {} area(x) {} }
        ((a, b, c) => 0).length === 3 && ((a, b = 1, c) => 0).length === 1
            && ((...all) => 0).length === 0 && (({ a }, [b]) => 0).length === 2
            && (function (a, ...rest) {}).length === 1 && (async (a, b) => 0).length === 2
            && Shape.length === 2 && new Shape().area.length === 1 && (class {}).length === 0
            && ((a, b, c) => 0).bind(null, 1).length === 2 && ((a) => 0).bind(null, 1, 2).length === 0
            && Math.max.length === 2 && [].push.length === 1 && parseInt.length === 2
        "#,
    );
}

#[test]
fn names_follow_declarations_and_assignments() {
    check(
        r#"
        function declared() {}
        const arrow = () => 0;
        let assigned; assigned = function () {};
        const object = { method() {}, field: () => 0, named: function own() {} };
        class Thing { run() {} handler = () => 0; }
        const { fallback = () => 0 } = {};
        const thing = new Thing();
        declared.name === "declared" && arrow.name === "arrow" && assigned.name === "assigned"
            && object.method.name === "method" && object.field.name === "field" && object.named.name === "own"
            && Thing.name === "Thing" && thing.run.name === "run" && thing.handler.name === "handler"
            && fallback.name === "fallback" && (() => 0).name === "" && (class Inner {}).name === "Inner"
            && declared.bind().name === "bound declared" && declared.bind().bind().name === "bound bound declared"
            && Math.max.name === "max" && [].map.name === "map" && "".slice.name === "slice" && Map.name === "Map"
        "#,
    );
}

#[test]
fn name_and_length_are_read_only() {
    assert_eq!(
        caught("const f = () => 0; f.name = 'x'"),
        "cannot assign to name"
    );
    assert_eq!(
        caught("const f = () => 0; f.length = 4"),
        "cannot assign to length"
    );
    check(
        r#"
        const f = a => 0;
        Object.defineProperty(f, "name", { value: "renamed" });
        f.name === "renamed" && f.bind().name === "bound renamed" && f.length === 1
            && "name" in f && Object.keys(f).length === 0
        "#,
    );
}

#[test]
fn arguments_hold_every_argument() {
    check(
        r#"
        function all(a) { return arguments.length + ":" + [...arguments].join(); }
        function nested() { return (() => arguments[1])(); }
        function shadowed(arguments) { return arguments; }
        function both(first, ...rest) { return arguments.length === 3 && rest.length === 2; }
        const object = { method() { return arguments[0]; } };
        class Holder { constructor() { this.count = arguments.length; } }
        async function later() { await null; return arguments[0]; }
        let seen; later("ok").then(value => { seen = value; });
        function loops() { let n = 0; for (const x of arguments) n += x; return n; }
        all(1, 2, 3) === "3:1,2,3" && all() === "0:" && nested(1, 2) === 2 && shadowed(7) === 7
            && both(1, 2, 3) && object.method("m") === "m" && new Holder(1, 2).count === 2
            && loops(1, 2, 3) === 6 && typeof arguments === "undefined"
            && [1, 2].map(function () { return arguments.length; }).join() === "3,3"
        "#,
    );
}

#[test]
fn recursion_works_in_named_expressions() {
    check(
        r#"
        const outer = function inner(n) { return n ? n * inner(n - 1) : 1; };
        outer(5) === 120 && typeof inner === "undefined"
        "#,
    );
}

#[test]
fn new_works_on_any_expression() {
    check(
        r#"
        const apis = () => ({ URL, Map, bytes: Uint8Array });
        const Alias = Map;
        const table = new Alias([[1, 2]]);
        function Point(x, y) { this.x = x; this.y = y; }
        Point.prototype.sum = function () { return this.x + this.y; };
        const Fixed = Point.bind(null, 40);
        class Box { constructor(v) { this.v = v; } }
        const classes = { Box };
        new (apis().URL)("https://a.b/c").pathname === "/c" && table.get(1) === 2
            && new (apis().bytes)(3).length === 3 && new Fixed(2).sum() === 42
            && new Fixed(2) instanceof Point && new Fixed(2) instanceof Fixed
            && new classes.Box(5).v === 5 && new (Box.bind(null, 6))().v === 6
            && new Point(1, 2).constructor === Point && new Box(1).constructor === Box
        "#,
    );
}

#[test]
fn new_rejects_what_is_not_a_constructor() {
    for source in [
        "new (() => 1)()",
        "new ({}.missing)()",
        "new (async function () {})()",
        "new parseInt('1')",
        "new 5()",
        "const f = () => 1; new (f.bind())()",
    ] {
        assert_eq!(caught(source), "not a constructor", "{source}");
    }
}

#[test]
fn a_replaced_prototype_only_affects_new_objects() {
    check(
        r#"
        function Animal() {}
        const first = new Animal();
        Animal.prototype = { legs: 4 };
        const second = new Animal();
        first.legs === undefined && second.legs === 4 && second instanceof Animal && !(first instanceof Animal)
        "#,
    );
}

#[test]
fn code_cannot_be_created_from_text() {
    assert_eq!(
        caught("Function('return 1')"),
        "functions cannot be created from text"
    );
    assert_eq!(
        caught("new Function('return 1')"),
        "functions cannot be created from text"
    );
    assert_eq!(
        caught("(() => 1).constructor('return 1')()"),
        "functions cannot be created from text"
    );
}

#[test]
fn bind_needs_a_function() {
    assert_eq!(
        caught("Function.prototype.bind.call({})"),
        "bind requires a function"
    );
    assert_eq!(caught("Function.prototype.call.call({})"), "not a function");
}

#[test]
fn hostile_calls_stay_limited() {
    let limits = Limits {
        instructions: 200_000,
        ..Limits::default()
    };
    for source in [
        "const list = []; const f = [].map.apply; const g = f.bind(f, f); list.push(g); while (true) { try { g(list) } catch {} }",
        "let f = () => 1; while (true) f = f.bind(null, 1);",
        "let f = () => 1; for (let i = 0; i < 5000; i++) f = f.bind(); while (true) f();",
        "const big = new Uint8Array(100000); const f = function () {}; while (true) try { f.apply(null, big) } catch {}",
        "function F() {} while (true) F.prototype = new F();",
    ] {
        let mut vm = Sandbox::new(limits).unwrap();
        assert!(
            matches!(
                vm.eval(source),
                Err(Error::InstructionLimit | Error::HeapLimit | Error::StackLimit)
            ),
            "{source}"
        );
    }
}

#[test]
fn long_chains_fail_without_ending_the_plugin() {
    assert_eq!(
        caught("let f = () => 1; for (let i = 0; i < 100; i++) f = f.bind(); f.name"),
        "too many nested bound functions"
    );
    assert_eq!(
        caught(
            "function F() {} for (let i = 0; i < 100; i++) F.prototype = new F(); new F().missing"
        ),
        "prototype chain is too long"
    );
    check("let f = () => 1; for (let i = 0; i < 5000; i++) f = f.bind(); f() === 1");
}

#[test]
fn arguments_are_charged() {
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 256 << 10,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("const kept = []; function keep() { kept.push(arguments); } while (true) keep(1, 2, 3, 4);"),
        Err(Error::HeapLimit)
    ));
}
