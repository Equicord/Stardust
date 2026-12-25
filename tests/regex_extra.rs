use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn nul_escape_matches_nul_and_rejects_octal() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for code in [
        r"/\0/.test('\0')",
        r"!/\0/.test('0')",
        r"/[\0]/.test('\0')",
        r"!/[^\0-\xff]/.test('hello\0\xff')",
        r"/[^\0-\xff]/.test('hi😀')",
        r"/\\0/.test('\\0') && !/\\0/.test('\0')",
        r"'a\0b'.replace(/\0/g, ',') === 'a,b'",
    ] {
        assert_eq!(vm.eval(code).unwrap(), Value::Bool(true), "{code}");
    }
    assert!(matches!(
        vm.eval(r"/\01/.test('\x01')"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn anchored_unicode_class_repetition_matches_within_limits() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for code in [
        r"/^[-_\p{L}\p{N}]{1,32}$/u.test('hello_123-é日本')",
        r"/^[-_\p{L}\p{N}]{1,32}$/u.test('a'.repeat(32))",
        r"!/^[-_\p{L}\p{N}]{1,32}$/u.test('')",
        r"!/^[-_\p{L}\p{N}]{1,32}$/u.test('a'.repeat(33))",
        r"!/^[-_\p{L}\p{N}]{1,32}$/u.test('bad!name')",
        r"/^[-_\p{L}\p{N}]{0,32}$/u.test('')",
        r"/^\p{L}{2,4}$/u.test('αβγ')",
        r"!/^\p{L}{2,4}$/u.test('α')",
        r"/^[-_\p{L}\p{N}]{3}$/u.exec('é_1')[0] === 'é_1'",
        r"'café_1'.match(/^[-_\p{L}\p{N}]{1,32}$/u)[0] === 'café_1'",
        r"[...'café_1'.matchAll(/^[-_\p{L}\p{N}]{1,32}$/gu)].length === 1",
        r"'café'.replace(/^[-_\p{L}\p{N}]{1,32}$/u, 'ok') === 'ok'",
        r"const r=/^[-_\p{L}\p{N}]{1,32}$/gu; r.test('ab') && r.lastIndex === 2 && !r.test('ab') && r.lastIndex === 0",
        r"/^[a-z]{1,3}$/m.test('!\nab\n!')",
    ] {
        assert_eq!(vm.eval(code).unwrap(), Value::Bool(true), "{code}");
    }
}

#[test]
fn anchored_repetition_respects_bounds_and_limits() {
    let mut vm = Sandbox::new(Limits {
        heap_bytes: 2 << 20,
        ..Limits::default()
    })
    .unwrap();
    assert_eq!(
        vm.eval(r"/^[-_\p{L}\p{N}]{1,32}$/u.test('cmd_1')").unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval(r"/^[-_\p{L}\p{N}]{1,1000000}$/u.test('ok_1')")
            .unwrap(),
        Value::Bool(true)
    );
    assert!(matches!(
        vm.eval(r"/^[-_\p{L}\p{N}]{5,2}$/u.test('abc')"),
        Err(Error::Unsupported(_))
    ));
    let mut vm = Sandbox::new(Limits {
        instructions: 100_000,
        ..Limits::default()
    })
    .unwrap();
    assert!(matches!(
        vm.eval(r"/^[-_\p{L}\p{N}]{1,32}$/u.test('a'.repeat(50000))"),
        Err(Error::InstructionLimit)
    ));
}
