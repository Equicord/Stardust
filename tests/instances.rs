use stardust::{Error, Limits, Sandbox, Value};

fn eval(source: &str) -> Value {
    Sandbox::new(Limits::default())
        .unwrap()
        .eval(source)
        .unwrap_or_else(|error| panic!("{error}: {source}"))
}

fn text(source: &str) -> String {
    match eval(source) {
        Value::String(text) => text.to_string(),
        value => panic!("{value:?}: {source}"),
    }
}

fn caught(setup: &str, body: &str) -> String {
    text(&format!(
        "{setup};
        (() => {{ try {{ {body} }} catch (error) {{ return `${{error}}`; }} return 'no error'; }})()"
    ))
}

#[test]
fn every_builtin_supports_instanceof_and_constructor() {
    for (value, class) in [
        ("new Map()", "Map"),
        ("new Set()", "Set"),
        ("new WeakMap()", "WeakMap"),
        ("new Date(0)", "Date"),
        ("/a/", "RegExp"),
        ("new RegExp('a')", "RegExp"),
        ("Promise.resolve(1)", "Promise"),
        ("new Promise(() => {})", "Promise"),
        ("(async () => {})()", "Promise"),
        ("[]", "Array"),
        ("({})", "Object"),
        ("(() => {})", "Function"),
        ("parseInt", "Function"),
        ("Map", "Function"),
        ("class {}", "Function"),
        ("new ArrayBuffer(4)", "ArrayBuffer"),
        ("new DataView(new ArrayBuffer(4))", "DataView"),
        ("new Uint8Array(4)", "Uint8Array"),
        ("new Uint16Array(4)", "Uint16Array"),
        ("new Uint32Array(4)", "Uint32Array"),
        ("new Int32Array(4)", "Int32Array"),
        ("new URL('https://a.example/')", "URL"),
        ("new URLSearchParams('a=1')", "URLSearchParams"),
        ("new TypeError('a')", "TypeError"),
    ] {
        let source = format!(
            "const value = {value};
            [value instanceof {class}, value instanceof Object, value.constructor === {class},
                {class}.prototype.constructor === {class}, {class}.prototype.isPrototypeOf(value),
                value instanceof (class Other {{}})].join()"
        );
        assert_eq!(text(&source), "true,true,true,true,true,false", "{value}");
    }
}

#[test]
fn builtins_are_not_instances_of_each_other() {
    assert_eq!(
        text(
            "[new Map() instanceof Set, new Set() instanceof Map, [] instanceof Map,
                {} instanceof Array, {} instanceof Function, /a/ instanceof Date,
                new Uint8Array(1) instanceof Uint16Array, new Uint8Array(1).buffer instanceof ArrayBuffer,
                'a' instanceof String, 1 instanceof Number, null instanceof Object,
                Object.prototype instanceof Object, Map.prototype instanceof Map].join()"
        ),
        "false,false,false,false,false,false,false,true,false,false,false,false,false"
    );
}

#[test]
fn only_constructors_can_be_on_the_right() {
    for class in ["{}", "1", "undefined", "() => {}", "parseInt", "null"] {
        assert_eq!(
            caught(
                &format!("const classes = [{class}]"),
                "[] instanceof classes[0]"
            ),
            "TypeError: expected constructor",
            "{class}"
        );
    }
}

#[test]
fn object_to_string_names_the_type() {
    for (value, tag) in [
        ("[]", "Array"),
        ("{}", "Object"),
        ("null", "Null"),
        ("undefined", "Undefined"),
        ("1", "Number"),
        ("'a'", "String"),
        ("true", "Boolean"),
        ("new Date(0)", "Date"),
        ("/a/", "RegExp"),
        ("new Map()", "Map"),
        ("new Set()", "Set"),
        ("new RangeError('a')", "Error"),
        ("() => {}", "Function"),
        ("class {}", "Function"),
        ("Promise.resolve()", "Promise"),
        ("new Uint8Array(2)", "Uint8Array"),
        ("new ArrayBuffer(2)", "ArrayBuffer"),
        ("new URLSearchParams()", "URLSearchParams"),
        ("new (class A {})()", "Object"),
    ] {
        assert_eq!(
            text(&format!("Object.prototype.toString.call({value})")),
            format!("[object {tag}]")
        );
    }
}

#[test]
fn string_conversion_uses_the_type() {
    assert_eq!(
        text(
            "class Plain {}
            class Custom { toString() { return 'custom'; } }
            const convert = value => { try { return String(value); } catch (error) { return error.name; } };
            [{}, new Plain(), new Map(), new Set(), /a+/gi, [1, [2]], new TypeError('no'), new Custom()]
                .map(convert).join('|')"
        ),
        "[object Object]|[object Object]|[object Map]|[object Set]|/a+/gi|1,2|TypeError: no|TypeError"
    );
    assert_eq!(
        text(
            "[[1, 2].toString(), 'a'.toString(), true.toString(), /b/.toString(), {}.toString()].join('|')"
        ),
        "1,2|a|true|/b/|[object Object]"
    );
}

#[test]
fn dates_do_not_fall_back_to_the_object_text() {
    assert_eq!(
        text(
            "const convert = date => { try { return date.toString(); } catch { return '1970'; } };
            convert(new Date(0)).includes('1970') ? 'ok' : 'wrong'"
        ),
        "ok"
    );
}

#[test]
fn own_properties() {
    assert_eq!(
        text(
            "const has = Object.prototype.hasOwnProperty;
            class A { constructor() { this.own = 1; } method() {} }
            const a = new A();
            [has.call({ a: 1 }, 'a'), has.call({ a: 1 }, 'b'), has.call([1], 0), has.call([1], 'length'),
                a.hasOwnProperty('own'), a.hasOwnProperty('method'), {}.hasOwnProperty('hasOwnProperty'),
                'toString' in {}, Object.hasOwn({}, 'toString'), {}.missing === undefined].join()"
        ),
        "true,false,true,true,true,false,false,true,false,true"
    );
    assert_eq!(
        caught("", "Object.prototype.hasOwnProperty.call(null, 'a')"),
        "TypeError: expected object"
    );
}

#[test]
fn inherited_members_stay_out_of_enumeration() {
    assert_eq!(
        text(
            "const seen = [];
            for (const key in { a: 1 }) seen.push(key);
            for (const key in new Map()) seen.push(key);
            seen.push(...Object.keys(new (class { b = 1; })()));
            seen.join() + JSON.stringify({ ...{}, c: 1 })"
        ),
        "a,b{\"c\":1}"
    );
}

#[test]
fn own_members_win_over_inherited_ones() {
    assert_eq!(
        text(
            "const data = { constructor: 'c', toString: undefined };
            data.valueOf = 3;
            const settings = JSON.parse('{\"constructor\":1}');
            [data.constructor, data.toString, data.valueOf, settings.constructor].join()"
        ),
        "c,,3,1"
    );
}

#[test]
fn objects_and_arrays_can_be_constructed() {
    assert_eq!(
        text(
            "const same = {};
            [typeof Object, typeof Array, Object.name, Array.name, new Array(3).length, Array(2).length,
                Array(1, 2, 3).join('-'), new Array('a').join(), new Array().length,
                new Object(same) === same, Object.keys(new Object()).length, typeof Object(null)].join()"
        ),
        "function,function,Object,Array,3,2,1-2-3,a,0,true,0,object"
    );
    for source in [
        "new Array(-1)",
        "Array(1.5)",
        "Array(2 ** 32)",
        "new Array(NaN)",
    ] {
        assert_eq!(caught("", source), "RangeError: invalid array length");
    }
}

#[test]
fn builtin_prototypes_cannot_be_changed() {
    assert_eq!(
        text(
            "const failed = [];
            for (const change of [
                () => { Object.prototype.polluted = 1; },
                () => { Object.prototype.toString = () => 'x'; },
                () => { Object.defineProperty(Object.prototype, 'polluted', { value: 1 }); },
                () => { Object.prototype = {}; },
            ]) try { change(); failed.push(false); } catch { failed.push(true); }
            failed.push({}.polluted === undefined, String({}));
            failed.join()"
        ),
        "true,true,true,true,true,[object Object]"
    );
}

#[test]
fn proxies_are_instances_of_their_target_class() {
    assert_eq!(
        text(
            "class A {}
            [new Proxy(new A(), {}) instanceof A, new Proxy({}, {}) instanceof A].join()"
        ),
        "true,false"
    );
    assert_eq!(
        caught(
            "let nested = {};
            for (let i = 0; i < 5000; i++) nested = new Proxy(nested, {});",
            "nested instanceof Map"
        ),
        "RangeError: prototype chain is too long"
    );
}

#[test]
fn huge_arrays_and_long_texts_stay_bounded() {
    let limits = Limits {
        heap_bytes: 1 << 20,
        instructions: 200_000,
        ..Limits::default()
    };
    let run = |source: &str| Sandbox::new(limits).unwrap().eval(source);
    assert!(run("new Array(4294967295).length").is_ok());
    for source in [
        "String(new Array(4294967295))",
        "new Array(4294967295).toString()",
        "const a = []; while (true) a.push(new Object());",
        "const a = []; while (true) a.push(/a/);",
        "const a = []; while (true) a.push(Array(1, 2, 3));",
        "let a = 'a'; while (true) a = [a, a].toString();",
        "while (true) Object.prototype.toString.call([]);",
    ] {
        assert!(
            matches!(
                run(source),
                Err(Error::HeapLimit | Error::InstructionLimit | Error::Timeout)
            ),
            "{source}"
        );
    }
    let cycle = "const a = []; a.push(a, 1); a.toString()";
    assert_eq!(run(cycle).unwrap(), Value::String(",1".into()));
}
