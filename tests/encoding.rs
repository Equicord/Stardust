use stardust::{Error, Limits, Sandbox, Value};

fn check(source: &str) {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval(source).unwrap(), Value::Bool(true), "{source}");
}

#[test]
fn base64_round_trips_latin1_text() {
    check(
        r#"["", "f", "fo", "foo", "\xff\xfe"].map(btoa).join() === ",Zg==,Zm8=,Zm9v,//4=" &&
        ["", "Zg==", "Zm8", " Zm9v\n", "//4=", "Zh=="].map(atob).join() === ",f,fo,foo,\xff\xfe,f" &&
        atob(btoa("caf\xe9")).length === 4 && btoa(12) === "MTI=""#,
    );
}

#[test]
fn invalid_base64_and_wide_text_can_be_caught() {
    check(
        r#"const fails = (fn, value) => {
            try { fn(value); return false; }
            catch (e) { return e instanceof Error && e.name === "InvalidCharacterError"; }
        };
        ["Z", "Zg=", "Z===", "====", "Zg==Zg==", "a-b_", "\u2713"].every(text => fails(atob, text)) &&
        fails(btoa, "\u2713") && fails(btoa, "\u{1f600}")"#,
    );
}

#[test]
fn base64_respects_limits() {
    let text = "aaaa".repeat(50000);
    for name in ["btoa", "atob"] {
        let source = format!("{name}({text:?}).length > 0");
        check(&source);
        let mut vm = Sandbox::new(Limits {
            instructions: 5000,
            ..Limits::default()
        })
        .unwrap();
        assert!(matches!(vm.eval(&source), Err(Error::InstructionLimit)));
    }
}
