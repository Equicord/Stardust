use stardust::{Error, Limits, Sandbox, Value};

fn check(cases: &[(&str, &str)]) {
    for (code, expected) in cases {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let result = vm.eval(code);
        assert!(
            matches!(&result, Ok(Value::String(s)) if s.as_str() == *expected),
            "{code}: {result:?}"
        );
    }
}

#[test]
fn date_locale_formatting() {
    check(&[
        ("new Date(0).toLocaleString()", "1/1/1970, 12:00:00 AM"),
        ("new Date(0).toLocaleDateString()", "1/1/1970"),
        ("new Date(0).toLocaleTimeString()", "12:00:00 AM"),
        (
            "new Date(Date.UTC(2024, 0, 5, 13, 4, 9)).toLocaleString('en-US')",
            "1/5/2024, 1:04:09 PM",
        ),
        (
            "new Date(Date.UTC(2024, 0, 5, 13, 4, 9)).toLocaleDateString('en', { year: 'numeric', month: '2-digit', day: '2-digit' })",
            "01/05/2024",
        ),
        (
            "new Date(Date.UTC(2024, 0, 5, 13, 4, 9)).toLocaleTimeString(['en-US'], { hour: '2-digit', minute: '2-digit', hour12: false })",
            "13:04",
        ),
        (
            "new Date(0).toLocaleTimeString('en-US', { timeZone: 'UTC', hour: 'numeric', minute: '2-digit', timeZoneName: 'shortOffset' })",
            "12:00 AM GMT",
        ),
        (
            "new Date(NaN).toLocaleString('fr') + '|' + new Date(NaN).toLocaleDateString() + '|' + new Date(NaN).toLocaleTimeString()",
            "Invalid Date|Invalid Date|Invalid Date",
        ),
        (
            "const o = { timeZone: 'UTC' }; new Date(0).toLocaleDateString('en-US', o); Object.keys(o).join()",
            "timeZone",
        ),
    ]);
}

#[test]
fn number_locale_formatting() {
    check(&[
        ("(0).toLocaleString()", "0"),
        ("(-0).toLocaleString('en-US')", "-0"),
        (
            "(-0).toLocaleString('en-US', { minimumFractionDigits: 2 })",
            "-0.00",
        ),
        ("(1234567).toLocaleString()", "1,234,567"),
        ("(1234.56789).toLocaleString('en-US')", "1,234.568"),
        (
            "(1234.567891234).toLocaleString('en-US', { maximumFractionDigits: 8 })",
            "1,234.56789123",
        ),
        (
            "(1234).toLocaleString('en-US', { maximumFractionDigits: 8 })",
            "1,234",
        ),
        (
            "(12.3).toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 4 })",
            "12.30",
        ),
        (
            "(1234.6).toLocaleString('en-US', { maximumFractionDigits: 0 })",
            "1,235",
        ),
        (
            "(1234567.5).toLocaleString('en-US', { useGrouping: false })",
            "1234567.5",
        ),
        (
            "(-0.004).toLocaleString('en-US', { maximumFractionDigits: 2 })",
            "-0",
        ),
        (
            "(NaN).toLocaleString() + '|' + (Infinity).toLocaleString() + '|' + (-Infinity).toLocaleString()",
            "NaN|∞|-∞",
        ),
    ]);
}

#[test]
fn invalid_options_receivers_and_limits() {
    for code in [
        "new Date(0).toLocaleString('fr')",
        "new Date(0).toLocaleString('en-US', null)",
        "new Date(0).toLocaleDateString('en-US', { month: 'short' })",
        "new Date(0).toLocaleTimeString('en-US', { second: '2-digit' })",
        "Date.prototype.toLocaleString.bind({})()",
        "Date.prototype.toLocaleDateString.bind(0)()",
        "Date.prototype.toLocaleTimeString.bind(null)()",
        "(1).toLocaleString('de')",
        "(1).toLocaleString('en-US', null)",
        "(1).toLocaleString('en-US', { style: 'currency' })",
        "(1).toLocaleString('en-US', { maximumFractionDigits: 21 })",
        "(1).toLocaleString('en-US', { maximumFractionDigits: -1 })",
        "(1).toLocaleString('en-US', { minimumFractionDigits: 5, maximumFractionDigits: 2 })",
        "(1).toLocaleString('en-US', { useGrouping: 'always' })",
        "(1e25).toLocaleString()",
        "Number.prototype.toLocaleString.bind('123')()",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert!(
            matches!(vm.eval(code), Err(Error::Script(_))),
            "{code}: expected catchable error"
        );
    }

    let brief = Limits {
        instructions: 5_000,
        ..Limits::default()
    };
    let result = Sandbox::new(brief).unwrap().eval(
        "try { (1).toLocaleString('en-US', { get maximumFractionDigits() { for (;;) {} } }); } catch (e) {}",
    );
    assert!(
        matches!(result, Err(Error::InstructionLimit)),
        "hostile getter: {result:?}"
    );
}
