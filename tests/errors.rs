use stardust::{Error, Limits, Sandbox, Value};

fn text(source: &str) -> String {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    match vm.eval(source) {
        Ok(Value::String(text)) => text.to_string(),
        other => panic!("{source}: {other:?}"),
    }
}

fn check(source: &str) {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval(source).unwrap(), Value::Bool(true), "{source}");
}

fn uncaught(source: &str) -> String {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval(source).unwrap_err().to_string()
}

#[test]
fn every_error_class_has_the_usual_shape() {
    check(
        r#"
        const classes = { Error, TypeError, RangeError, SyntaxError, ReferenceError, EvalError, URIError };
        Object.keys(classes).every(name => {
            const e = new classes[name]("boom", { cause: 7 });
            const plain = classes[name]();
            return e instanceof classes[name] && e instanceof Error && e.name === name
                && e.message === "boom" && e.cause === 7 && typeof e.stack === "string"
                && String(e) === name + ": boom" && `${e}` === name + ": boom" && e + "" === e.toString()
                && plain instanceof classes[name] && plain.message === "" && String(plain) === name
                && !("cause" in plain) && !Object.hasOwn(plain, "message")
                && classes[name].name === name && e.constructor === classes[name]
                && Object.keys(e).length === 0;
        }) && !(new Error("x") instanceof TypeError) && !({} instanceof Error)
        "#,
    );
}

#[test]
fn messages_are_strings() {
    assert_eq!(
        text(
            "[new Error(5).message, new Error(null).message, new Error(undefined).message, new Error([1,2]).message].join('|')"
        ),
        "5|null||1,2"
    );
    assert_eq!(
        text(
            "const e = new Error('a'); e.name = ''; const s = String(e); e.message = ''; e.name = 'N'; s + '|' + e"
        ),
        "a|N"
    );
}

#[test]
fn aggregate_errors_keep_their_list() {
    check(
        r#"
        const e = new AggregateError([new Error("a"), 2], "both", { cause: "c" });
        e.errors.length === 2 && e.errors[1] === 2 && e.message === "both" && e.cause === "c"
            && String(e) === "AggregateError: both" && e instanceof Error
        "#,
    );
}

#[test]
fn classes_extend_errors() {
    check(
        r#"
        class HttpError extends Error {
            retry = true;
            constructor(status, options) { super("status " + status, options); this.name = "HttpError"; this.status = status; }
            describe() { return this.name + this.status; }
        }
        class Missing extends HttpError {
            describe() { return "missing " + super.describe(); }
        }
        class Plain extends TypeError {}
        const e = new Missing(404, { cause: 1 }), p = new Plain("p");
        let caught;
        try { throw e; } catch (error) { caught = error; }
        caught === e && e instanceof Missing && e instanceof HttpError && e instanceof Error
            && !(e instanceof TypeError) && String(e) === "HttpError: status 404" && e.retry && e.cause === 1
            && e.describe() === "missing HttpError404" && e.constructor === Missing
            && p instanceof TypeError && p.name === "TypeError" && p.message === "p" && Plain.name === "Plain"
        "#,
    );
}

#[test]
fn classes_extend_classes_and_functions() {
    check(
        r#"
        const log = [];
        class A {
            tag = "a";
            constructor(...args) { log.push("A" + args.join("")); this.args = args; }
            who() { return "A"; }
            self() { return this; }
        }
        A.shared = 5;
        class B extends A {
            tag = "b" + this.tag;
            read = () => this.tag;
            constructor(x) { const go = () => super(x, 2); go(); log.push("B"); }
            who() { return "B" + super.who() + super["who"](); }
        }
        const C = class extends B {};
        function Old(n) { this.n = n; }
        Old.prototype.twice = function () { return this.n * 2; };
        class New extends Old { constructor() { super(21); } }
        class Swap extends (class { constructor() { return { swapped: 1 }; } }) { extra = 2; }
        const c = new C(1), s = new Swap();
        log.join() === "A12,B" && c.tag === "ba" && c.read() === "ba" && c.who() === "BAA"
            && c.self() === c && c instanceof A && c.args.length === 2 && C.shared === 5
            && C.name === "C" && B.length === 1 && new New().twice() === 42 && s.swapped === 1 && s.extra === 2
            && Object.keys(c).join() === "tag,args,read"
        "#,
    );
}

#[test]
fn unusable_parents_are_catchable() {
    for (parent, message) in [
        ("Map", "cannot extend Map"),
        ("(() => 1)", "cannot extend "),
        ("null", "expected a class to extend"),
        ("({})", "expected a class to extend"),
    ] {
        assert_eq!(
            text(&format!(
                "let m = ''; try {{ class X extends {parent} {{}} }} catch (e) {{ m = e.message; }} m"
            )),
            message
        );
    }
    for source in [
        "class A { constructor() { super(); } }",
        "class A { m() { return super.x; } }",
        "class A {} class B extends A { m() { super(); } }",
        "class A {} class B extends A { m() { class C { n() { return super.m(); } } } }",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert!(
            matches!(
                vm.eval(source),
                Err(Error::Unsupported(_) | Error::Syntax(_))
            ),
            "{source}"
        );
    }
}

#[test]
fn engine_errors_are_error_objects() {
    for (source, expected) in [
        ("undefined.x", "TypeError: cannot read x"),
        ("(5)()", "TypeError: not a function"),
        ("missing", "ReferenceError: missing is not defined"),
        ("const c = 1; c = 2", "TypeError: cannot assign to c"),
        ("[].length = -1", "RangeError: invalid array length"),
        ("JSON.parse('{')", "SyntaxError"),
        ("new RegExp('a', 'zz')", "SyntaxError"),
        ("(5).toString(99)", "RangeError"),
        ("new Date(NaN).toISOString()", "RangeError"),
        ("new URL('::')", "TypeError: invalid URL"),
        ("({}) + 1n - ({})", "TypeError"),
        (
            "(function f() { return f() + 1; })()",
            "RangeError: stack limit exceeded",
        ),
    ] {
        let caught = text(&format!(
            "let r = ''; try {{ {source} }} catch (e) {{ r = e instanceof Error ? String(e) : 'not an error'; }} r"
        ));
        assert!(caught.starts_with(expected), "{source}: {caught}");
    }
}

#[test]
fn rejections_carry_error_objects() {
    check(
        r#"
        async function test() {
            const seen = [];
            await (async () => { null.x; })().catch(e => seen.push(e));
            await new Promise(() => { missing; }).catch(e => seen.push(e));
            return seen[0] instanceof TypeError && seen[1] instanceof ReferenceError;
        }
        test()
        "#,
    );
}

#[test]
fn uncaught_errors_stay_readable() {
    assert_eq!(uncaught("null.x"), "cannot read x");
    assert_eq!(uncaught("throw new Error('boom')"), "Error: boom");
    assert_eq!(uncaught("throw 'plain'"), "plain");
    assert_eq!(uncaught("throw { a: 1 }"), "uncaught exception");
    assert_eq!(
        uncaught("class Bad extends Error {} async function f() { throw new Bad('late'); } f()"),
        "Error: late"
    );
    assert_eq!(
        uncaught("const e = new Error('a'); e.message = e; throw e"),
        "uncaught exception"
    );
}

#[test]
fn plugins_can_replace_the_error_globals() {
    check(
        "class TypeError extends Error { constructor(m) { super(m); this.name = 'Mine'; } } String(new TypeError('x')) === 'Mine: x'",
    );
}

#[test]
fn attacks_stay_bounded() {
    let run = |source: &str, heap: usize, instructions: u64| {
        let mut vm = Sandbox::new(Limits {
            heap_bytes: heap,
            instructions,
            ..Limits::default()
        })
        .unwrap();
        vm.eval(source)
    };
    assert!(matches!(
        run(
            "const all = []; while (true) try { null.x; } catch (e) { all.push(e); }",
            1 << 20,
            10_000_000
        ),
        Err(Error::HeapLimit)
    ));
    assert!(matches!(
        run("while (true) try { null.x; } catch {}", 1 << 20, 20_000),
        Err(Error::InstructionLimit | Error::HeapLimit)
    ));
    assert!(matches!(
        run(
            "function f() { try { f(); } catch { f(); } } f()",
            1 << 20,
            100_000
        ),
        Err(Error::InstructionLimit | Error::HeapLimit | Error::StackLimit)
    ));
    assert!(matches!(
        run(
            "let e = new Error('x'); for (let i = 0; i < 40; i++) { const n = new Error('y'); n.name = e; n.message = e; e = n; } String(e)",
            1 << 20,
            200_000
        ),
        Err(Error::InstructionLimit | Error::HeapLimit | Error::StackLimit)
    ));
    assert_eq!(
        text(
            "const e = new Error('x'); e.message = e; let r = ''; try { String(e); } catch (x) { r = x.name; } r"
        ),
        "RangeError"
    );
    assert!(matches!(
        run(
            "let C = class {}; let i = 0; while (true) { C = class extends C {}; new C(); }",
            4 << 20,
            1_000_000
        ),
        Err(Error::StackLimit | Error::Script(_) | Error::HeapLimit | Error::InstructionLimit)
    ));
}

#[test]
fn errors_and_subclasses_survive_collection() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("let Sub; { class Base extends TypeError { kind() { return 'base'; } } Sub = class extends Base { extra = 1; }; }")
        .unwrap();
    for _ in 0..4 {
        vm.eval("let junk = []; for (let i = 0; i < 500; i++) junk.push({ i }); junk = null; 1")
            .unwrap();
    }
    assert_eq!(
        vm.eval("const e = new Sub('m', { cause: {} }); e.kind() + e.extra + e")
            .unwrap(),
        Value::String("base1TypeError: m".into())
    );
}
