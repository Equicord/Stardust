use stardust::{Error, Limits, Sandbox, Value};

fn check(source: &str) {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval(source).unwrap(), Value::Bool(true), "{source}");
}

#[test]
fn compare_theme_names() {
    check(
        r#""nord".localeCompare("dracula") > 0 && "a".localeCompare("b") < 0 && "a".localeCompare("a") === 0"#,
    );
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("'a'.localeCompare('b', 'de')"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn utf16_positions() {
    check(
        r#"
        const s = "A🙂bc🙂";
        s.slice(1, 3) === "🙂" && s.substring(4, 3) === "b" &&
        s.indexOf("b", 2) === 3 && s.indexOf("🙂",2) === 5 &&
        s.lastIndexOf("🙂",2) === 1 && "aaa".lastIndexOf("aa",0) === 0 &&
        s.charCodeAt(1) === 55357 && s.at(-3) === "c" && s.endsWith("bc",5) &&
        !s.startsWith("b",2) && s.includes("🙂", 4)
    "#,
    );
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("'🙂'.slice(1)"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn split_replace_and_trim() {
    check(
        r#"
        const parts = "  hello,,world  ".trim().toUpperCase().split(",", 2);
        parts.length === 2 && parts[1] === "" && parts[0] === "HELLO" &&
        "abc".replace("b","$$$&$'") === "a$bcc" &&
        "AaA".toLowerCase().replaceAll("a", "b") === "bbb" &&
        "xy".repeat(2) === "xyxy" && "".split("").length === 0
    "#,
    );
}

#[test]
fn bounds_string_work() {
    let mut vm = Sandbox::new(Limits {
        instructions: 100,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("'x'.repeat(200)"),
        Err(Error::InstructionLimit)
    ));
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 16384,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("'xx'.repeat(1000000000)"),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn string_operations_keep_receiver_and_arguments_intact() {
    check(
        r#"const s = "a42b"; const key = "includes"; const re = /(42)/;
        s[key](42) && s.replace(42, "x") === "axb" && s.split(42)[1] === "b" &&
        re.test(s) && re.exec(s).input === s && s + s === "a42ba42b" && s === "a42b""#,
    );
}
