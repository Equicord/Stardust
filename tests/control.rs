use stardust::{Limits, Sandbox, Value};

fn run(source: &str) -> Value {
    Sandbox::new(Limits::default())
        .unwrap()
        .eval(source)
        .unwrap()
}

#[test]
fn switch_uses_strict_equality_and_stops_testing_after_match() {
    let code = r#"
        let tests = 0, result = "";
        switch (++tests) {
            case "1": result += "wrong"; break;
            default: result += "default";
            case 1: result += "hit";
            case ++tests: result += "fallthrough"; break;
            case 3: result += "wrong";
        }
        result + tests
    "#;
    assert_eq!(run(code), Value::String("hitfallthrough1".into()));
}

#[test]
fn default_falls_through_and_no_match_exits() {
    let code = r#"
        let n = 0;
        switch (1) { case 3: n += 1; default: n += 2; case 2: n += 4; }
        switch (0) { case 1: n += 8; }
        switch (0) {}
        n
    "#;
    assert_eq!(run(code), Value::Number(6.0));
}

#[test]
fn continue_exits_switch_and_unwinds_catch_handlers() {
    let code = r#"
        let total = 0;
        for (const n of [1,2,3]) {
            switch (n) {
                case 1: try { continue; } catch { total += 100; }
                case 2: { const temp = 10; total += temp; break; }
                default: while (true) { total += 20; break; }
            }
            total += 1;
        }
        total + typeof temp
    "#;
    assert_eq!(run(code), Value::String("32undefined".into()));
}

#[test]
fn logical_assignments_skip_stores_and_rhs() {
    let code = r#"
        const x = true, y = false, z = 0;
        let calls = 0;
        x ||= ++calls;
        y &&= ++calls;
        z ??= ++calls;
        let n;
        n ??= 2;
        n &&= 40;
        n + (calls ||= 2)
    "#;
    assert_eq!(run(code), Value::Number(42.0));
}

#[test]
fn logical_member_assignment_evaluates_reference_once() {
    let code = r#"
        let calls = 0;
        const item = { key: 2 };
        function target() { calls++; return item; }
        function key() { calls++; return "key"; }
        const a = (target()[key()] ||= 0);
        const b = (target()[key()] &&= 5);
        const c = (item.key ??= 9);
        a + b + c + calls + item.key
    "#;
    assert_eq!(run(code), Value::Number(21.0));
}
