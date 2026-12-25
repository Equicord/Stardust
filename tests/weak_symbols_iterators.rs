use stardust::{Error, Limits, Sandbox, Value};

fn vm() -> Sandbox {
    Sandbox::new(Limits::default()).unwrap()
}

#[test]
fn weak_set_weak_ref_and_finalization_registry_basics() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            const a = {};
            const b = {};
            const ws = new WeakSet([a]);
            const ok1 = ws instanceof WeakSet
                && Object.prototype.toString.call(ws) === "[object WeakSet]"
                && ws.has(a) && !ws.has(b)
                && ws.add(b) === ws && ws.has(b)
                && ws.delete(a) === true && ws.delete(a) === false
                && !ws.has(1) && !ws.has(Symbol()) && !ws.delete(null);

            const wr = new WeakRef(b);
            const ok2 = wr instanceof WeakRef
                && Object.prototype.toString.call(wr) === "[object WeakRef]"
                && wr.deref() === b;

            const fr = new FinalizationRegistry(() => {});
            const tok = {};
            fr.register(b, "held", tok);
            const ok3 = fr instanceof FinalizationRegistry
                && Object.prototype.toString.call(fr) === "[object FinalizationRegistry]"
                && fr.unregister(tok) === true
                && fr.unregister(tok) === false;

            const errs = [];
            for (const run of [
                () => ws.add(1),
                () => ws.add(Symbol()),
                () => new WeakRef(1),
                () => new WeakRef(Symbol()),
                () => new FinalizationRegistry(1),
                () => fr.register(1, "x"),
                () => fr.register(b, b),
                () => fr.register(b, "x", 1),
                () => fr.unregister(1),
                () => new WeakMap().set(Symbol(), 1),
            ]) {
                try { run(); errs.push(false); } catch (e) { errs.push(e instanceof TypeError); }
            }
            ok1 && ok2 && ok3 && errs.every(Boolean)
            "#
        )
        .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn weak_collections_release_dead_targets_and_fire_finalizers() {
    let mut s = Sandbox::new(Limits {
        heap_bytes: 256 << 10,
        ..Limits::default()
    })
    .unwrap();
    s.eval(
        r#"
        const log = [];
        const ws = new WeakSet();
        const wm = new WeakMap();
        const fr = new FinalizationRegistry(held => log.push(held));
        const live = { name: "live" };
        const liveRef = new WeakRef(live);
        let deadRef;
        const cancelToken = {};
        {
            const dead = { name: "dead" };
            const cancelled = { name: "cancelled" };
            ws.add(dead);
            ws.add(live);
            wm.set(dead, 1);
            deadRef = new WeakRef(dead);
            fr.register(dead, "freed-dead");
            fr.register(cancelled, "freed-cancelled", cancelToken);
            fr.register(live, "freed-live");
            fr.unregister(cancelToken);
        }
        function churn() {
            const junk = [];
            for (let i = 0; i < 300; i++) junk.push({ i });
        }
        0
        "#,
    )
    .unwrap();
    for _ in 0..8 {
        s.eval("churn()").unwrap();
    }
    assert_eq!(
        s.eval(
            r#"
            deadRef.deref() === undefined
                && liveRef.deref() === live
                && ws.has(live) === true
                && log.join(",") === "freed-dead"
            "#
        )
        .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn hostile_finalizers_respect_limits_and_survive_script_errors() {
    let mut throwing = Sandbox::new(Limits {
        heap_bytes: 256 << 10,
        ..Limits::default()
    })
    .unwrap();
    throwing
        .eval(
            r#"
            const seen = [];
            const fr = new FinalizationRegistry(v => {
                seen.push(v);
                if (v === "boom") throw new Error("ignored");
            });
            {
                const a = {};
                const b = {};
                fr.register(a, "boom");
                fr.register(b, "after");
            }
            function churn() {
                const junk = [];
                for (let i = 0; i < 300; i++) junk.push({ i });
            }
            0
            "#,
        )
        .unwrap();
    for _ in 0..8 {
        throwing.eval("churn()").unwrap();
    }
    assert_eq!(
        throwing.eval("seen.join(',')").unwrap(),
        Value::String("boom,after".into())
    );

    let mut looping = Sandbox::new(Limits {
        heap_bytes: 256 << 10,
        instructions: 200_000,
        ..Limits::default()
    })
    .unwrap();
    let mut hit = matches!(
        looping.eval(
            r#"
            const fr = new FinalizationRegistry(() => { while (true) {} });
            { const dead = {}; fr.register(dead, 1); }
            function churn() {
                const junk = [];
                for (let i = 0; i < 300; i++) junk.push({ i });
            }
            0
            "#,
        ),
        Err(Error::InstructionLimit)
    );
    for _ in 0..10 {
        if hit {
            break;
        }
        match looping.eval("churn()") {
            Err(Error::InstructionLimit) => {
                hit = true;
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("unexpected error: {e}"),
        }
    }
    assert!(hit);
}

#[test]
fn symbols_identity_registry_properties_and_coercion() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            const a = Symbol("desc");
            const b = Symbol("desc");
            const empty = Symbol();
            const g1 = Symbol.for("shared");
            const g2 = Symbol.for("shared");
            const basics = typeof a === "symbol"
                && a !== b && a != b && a === a && a == a
                && a != "Symbol(desc)" && a != null && a != undefined
                && !(a instanceof Symbol) && !(a instanceof Object)
                && Boolean(a) === true && !a === false
                && a.description === "desc" && empty.description === undefined
                && a.toString() === "Symbol(desc)" && String(a) === "Symbol(desc)"
                && String(empty) === "Symbol()" && a.valueOf() === a
                && Object.prototype.toString.call(a) === "[object Symbol]"
                && g1 === g2 && Symbol.keyFor(g1) === "shared" && Symbol.keyFor(a) === undefined;

            const o = { a: 1, [a]: 2, "\0sym:0": 99 };
            Object.defineProperty(o, b, { value: 3, enumerable: false });
            const props = o[a] === 2 && o[b] === 3 && o["\0sym:0"] === 99
                && (a in o) && (b in o) && Object.hasOwn(o, a) && o.hasOwnProperty(b)
                && Object.keys(o).join(",") === "a,\0sym:0"
                && JSON.stringify(o) === '{"a":1,"\\u0000sym:0":99}'
                && ({ ...o })[a] === 2 && ({ ...o })[b] === undefined;

            const { [a]: picked, ...rest } = o;
            const destruct = picked === 2 && rest[a] === undefined && rest.a === 1;

            const tagged = { [Symbol.toStringTag]: "Widget" };
            const tagOk = Object.prototype.toString.call(tagged) === "[object Widget]";

            const errs = [];
            for (const run of [
                () => new Symbol(),
                () => a + "",
                () => +a,
                () => `${a}`,
                () => Symbol(a),
                () => Symbol.for(a),
                () => Symbol.keyFor("shared"),
            ]) {
                try { run(); errs.push(false); } catch (e) { errs.push(e instanceof TypeError); }
            }
            [basics, props, destruct, tagOk, errs.join(",")].join("|")
            "#
        )
        .unwrap(),
        Value::String("true|true|true|true|true,true,true,true,true,true,true".into())
    );
}

#[test]
fn builtin_iterators_next_and_live_mutation() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            const m = new Map([["a", 1], ["b", 2], ["c", 3]]);
            const mk = m.keys();
            const first = mk.next();
            m.delete("b");
            m.set("d", 4);
            const restKeys = [...mk];
            const afterDone = mk.next();
            m.set("e", 5);
            const stillDone = mk.next();

            const st = new Set([10, 20]);
            const sv = st.values();
            const s1 = sv.next().value;
            const s2 = sv.next().value;
            const s3 = sv.next().done;

            const arr = ["x", "y"];
            const ae = arr.entries();
            const e0 = ae.next().value.join(":");
            const e1 = ae.next().value.join(":");
            const e2 = ae.next().done;

            const si = "a🙂b"[Symbol.iterator]();
            const chars = [si.next().value, si.next().value, si.next().value, si.next().done];

            const u = new URL("https://example.com/?k=1&m=2");
            const pe = u.searchParams.entries();
            const p0 = pe.next().value.join("=");
            const p1 = pe.next().value.join("=");
            const p2 = pe.next().done;
            const emptyParams = new URLSearchParams().entries().next().done;

            const t = new Uint16Array([5, 6]);
            const tVals = [...t.values()].join(",");
            const tKeys = [...t.keys()].join(",");

            [
                first.value, first.done, restKeys.join(","), afterDone.done, stillDone.done,
                s1, s2, s3, e0, e1, e2, chars.join("|"),
                p0, p1, p2, emptyParams, tVals, tKeys,
                Symbol.iterator in m, Symbol.iterator in st, Symbol.iterator in arr,
                Symbol.iterator in u.searchParams, Symbol.iterator in t,
            ].join(";")
            "#
        )
        .unwrap(),
        Value::String(
            "a;false;c,d;true;true;10;20;true;0:x;1:y;true;a|🙂|b|true;k=1;m=2;true;true;5,6;0,1;true;true;true;true;true"
                .into()
        )
    );
}

#[test]
fn user_defined_iterators_in_objects_classes_for_of_spread_and_collections() {
    let mut s = vm();
    assert_eq!(
        s.eval(
            r#"
            (async () => {
                class Range {
                    constructor(start, end) {
                        this.start = start;
                        this.end = end;
                    }
                    [Symbol.iterator]() {
                        let current = this.start;
                        const end = this.end;
                        return {
                            next() {
                                if (current < end) return { value: current++, done: false };
                                return { value: undefined, done: true };
                            }
                        };
                    }
                }
                const range = new Range(1, 5);
                const loop = [];
                for (const x of range) loop.push(x);
                const spread = [0, ...range, 5];
                const [first, second, ...tail] = range;
                const callSum = (...xs) => xs.reduce((a, b) => a + b, 0);
                const fromArr = Array.from(range, x => x * 2);
                const set = new Set(range);
                const pairs = {
                    [Symbol.iterator]() {
                        let i = 0;
                        const list = [["k1", 10], ["k2", 20]];
                        return {
                            next() {
                                return i < list.length
                                    ? { value: list[i++], done: false }
                                    : { done: true };
                            }
                        };
                    }
                };
                const map = new Map(pairs);
                const objs = [{ id: 1 }, { id: 2 }];
                const ws = new WeakSet({
                    [Symbol.iterator]() {
                        let i = 0;
                        return { next: () => i < objs.length ? { value: objs[i++], done: false } : { done: true } };
                    }
                });
                const promised = await Promise.all({
                    [Symbol.iterator]() {
                        let i = 0;
                        const list = [Promise.resolve(3), { then(r) { r(4); } }];
                        return { next: () => i < list.length ? { value: list[i++], done: false } : { done: true } };
                    }
                });

                // Exhausted iterator must not be stepped again in destructuring
                let nextCalls = 0;
                const shortIter = {
                    [Symbol.iterator]() {
                        return {
                            next() {
                                nextCalls++;
                                return nextCalls === 1 ? { value: "only", done: false } : { done: true };
                            }
                        };
                    }
                };
                const [s0, s1, s2, ...sRest] = shortIter;

                return [
                    loop.join(","),
                    spread.join(","),
                    first + ":" + second + ":" + tail.join(","),
                    callSum(...range),
                    fromArr.join(","),
                    [...set].join(","),
                    map.get("k1") + map.get("k2"),
                    ws.has(objs[0]) && ws.has(objs[1]),
                    promised.join(","),
                    [s0, s1 === undefined, s2 === undefined, sRest.length, nextCalls].join(":"),
                ].join("|");
            })()
            "#
        )
        .unwrap(),
        Value::String("1,2,3,4|0,1,2,3,4,5|1:2:3,4|10|2,4,6,8|1,2,3,4|30|true|3,4|only:true:true:0:2".into())
    );
}

#[test]
fn hostile_and_infinite_iterators_are_bounded() {
    let mut inf_loop = Sandbox::new(Limits {
        instructions: 5000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        inf_loop.eval(
            r#"
            const inf = { [Symbol.iterator]() { return { next() { return { value: 1, done: false }; } }; } };
            for (const x of inf) {}
            "#
        ),
        Err(Error::InstructionLimit)
    ));

    let mut inf_spread = Sandbox::new(Limits {
        heap_bytes: 64 << 10,
        instructions: 100_000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        inf_spread.eval(
            r#"
            const inf = { [Symbol.iterator]() { return { next() { return { value: "abcd", done: false }; } }; } };
            [...inf]
            "#
        ),
        Err(Error::HeapLimit | Error::InstructionLimit)
    ));

    let mut bad = vm();
    assert_eq!(
        bad.eval(
            r#"
            const cases = [
                () => { for (const x of 123) {} },
                () => { for (const x of {}) {} },
                () => { for (const x of { [Symbol.iterator]: 42 }) {} },
                () => { for (const x of { [Symbol.iterator]() { return 42; } }) {} },
                () => { for (const x of { [Symbol.iterator]() { return { next: 42 }; } }) {} },
                () => { for (const x of { [Symbol.iterator]() { return { next() { return 42; } }; } }) {} },
            ];
            cases.every(fn => { try { fn(); return false; } catch (e) { return e instanceof TypeError; } })
            "#
        )
        .unwrap(),
        Value::Bool(true)
    );
}
