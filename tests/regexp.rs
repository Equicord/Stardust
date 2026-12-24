use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn repeated_patterns_keep_flags_positions_and_instruction_costs() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("const a = /x/g, b = /x/g; a.test('x') && b.test('x') && !a.test('x') && /x/i.test('X') && !/x/.test('X')").unwrap(),
        Value::Bool(true)
    );
    let mut vm = Sandbox::new(Limits {
        instructions: 1500,
        ..Limits::default()
    })
    .unwrap();
    assert_eq!(vm.eval("/abc/.test('abc')").unwrap(), Value::Bool(true));
    assert!(matches!(
        vm.eval("/abc/.test('abc') && /abc/.test('abc')"),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn replacement_callbacks_keep_captures_and_utf16_offsets() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(r#"'test_pack'.replace(/_/g, ' ').replace(/\b\w/g, c => c.toUpperCase())"#)
            .unwrap(),
        Value::String("Test Pack".into())
    );
    assert_eq!(vm.eval(r#"'😃a b'.replace(/(?<letter>[ab])(x)?/g, (m,c,x,i,s,g) => g.letter + i + s.length + typeof x)"#).unwrap(),Value::String("😃a25undefined b45undefined".into()));
    assert_eq!(
        vm.eval("'aba'.replaceAll('a', (m,i)=>i)").unwrap(),
        Value::String("0b2".into())
    );
}

#[test]
fn replacement_callbacks_share_the_instruction_limit() {
    let mut vm = Sandbox::new(Limits {
        instructions: 5000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("'a'.replace('a',()=>{while(true){}})"),
        Err(Error::InstructionLimit)
    ));
}

#[test]
fn expands_replacement_patterns() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for (source, expected) in [
        (
            "'fooBar2Baz'.replace(/([a-z0-9])([A-Z])/g, '$1 $2')",
            "foo Bar2 Baz",
        ),
        ("'a-b-c'.replaceAll(/-/g, ' ')", "a b c"),
        (
            "'abc'.replace(/(b)(x)?/, '$$:$&:$1:$2:$3:$10:$01:$0')",
            "a$:b:b::$3:b0:b:$0c",
        ),
        ("'abc'.replace(/b/, \"$`:$'\")", "aa:cc"),
        ("'aA'.replace(/(?<letter>a)/i, '$<letter>!')", "a!A"),
        ("'ab'.replace(/(?:)/g, '-')", "-a-b-"),
        ("'ab'.replace(/a*/g, '-')", "--b-"),
    ] {
        assert_eq!(
            vm.eval(source).unwrap(),
            Value::String(expected.into()),
            "{source}"
        );
    }
    assert!(matches!(
        vm.eval("'ab'.replaceAll(/a/, '')"),
        Err(Error::Script(_))
    ));
}

#[test]
fn replacement_tracks_last_index() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("let g=/a/g; g.lastIndex=1; 'aa'.replace(g, 'x') + g.lastIndex")
            .unwrap(),
        Value::String("xx0".into())
    );
    assert_eq!(
        vm.eval("let y=/a/y; y.lastIndex=2; '🦀ab'.replace(y, 'x') + y.lastIndex")
            .unwrap(),
        Value::String("🦀xb3".into())
    );
    assert_eq!(
        vm.eval("'ba'.replace(y, '') + y.lastIndex").unwrap(),
        Value::String("ba0".into())
    );
}

#[test]
fn bounds_replacement_work_and_output() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("'a'.repeat(2000).replace(/a/g, '')"),
        Err(Error::InstructionLimit)
    ));
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 256 << 10,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("'a'.repeat(30).replace(/a/g, 'x'.repeat(10000))"),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn matches_literals_and_constructors() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for source in [
        r"/^https?:\/\/example\.com\/\w+$/i.test('https://Example.com/file')",
        r"new RegExp('^abc$', 'i').test('ABC')",
        r"!(new RegExp('^abc$', 'i')).test('abc!')",
        r"!/\d/.test('١')",
        r"!/./.test('\r')",
        r"/./s.test('\r')",
    ] {
        assert_eq!(vm.eval(source).unwrap(), Value::Bool(true), "{source}");
    }
}

#[test]
fn tracks_utf16_indices_for_global_and_sticky() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("let r=/a/g; r.test('🦀a'); r.lastIndex").unwrap(),
        Value::Number(3.)
    );
    assert_eq!(vm.eval("r.test('🦀a')").unwrap(), Value::Bool(false));
    assert_eq!(vm.eval("r.lastIndex").unwrap(), Value::Number(0.));
    assert_eq!(
        vm.eval("let s=/a/y; s.test('ba')").unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        vm.eval("s.lastIndex=1; s.test('ba')").unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn rejects_unsupported_patterns_and_bounds_work() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("new RegExp('(?=x)').test('x')"),
        Err(Error::Unsupported(_))
    ));
    let mut vm = Sandbox::new(Limits {
        instructions: 100,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval("/abc/.test('abc')"),
        Err(Error::InstructionLimit)
    ));
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("new RegExp('x','ii')"),
        Err(Error::Script(_))
    ));
}

#[test]
fn exec_tracks_mentions_and_resets_after_a_miss() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(
            r#"const re = /<@!?(\d{17,20})>/g;
        const msg = "😃<@12345678901234567> <@!12345678901234568>";
        const a = re.exec(msg);
        const b = re.exec(msg);
        a.index === 2 && a.input === msg && a[1] === "12345678901234567" &&
        b[1] === "12345678901234568" && re.exec(msg) === null && re.lastIndex === 0"#
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval(
            r#"const r = /(?<word>a)(b)?/; r.lastIndex = 9;
        const m = r.exec("a"); m.groups.word === "a" && m[2] === undefined && r.lastIndex === 9"#
        )
        .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn counted_repetition_is_charged_by_compiled_size() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("/(?:[a-c]{0,60}){0,60}[d-f]/.test('abc'.repeat(7000))"),
        Err(Error::InstructionLimit)
    ));
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("new RegExp('()'.repeat(900)+'(?:[a-c]{0,90}){0,90}[d-f]').exec('abc'.repeat(60))"),
        Err(Error::HeapLimit)
    ));
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("/^<a?:\\w{2,32}:(\\d{17,20})>$/.exec('<a:wave:123456789012345678>')[1]")
            .unwrap(),
        Value::String("123456789012345678".into())
    );
}
