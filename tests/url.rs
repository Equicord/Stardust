use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn parses_relative_urls_and_updates_parameters() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let value=vm.eval("const url=new URL('../a?x=1&x=2&z=3#here','https://example.org/path/dir/'); const p=url.searchParams; p.set('x','a+b'); p.delete('z'); p.append('y','a b'); url.hostname='test.invalid'; url.href").unwrap();
    assert_eq!(
        value,
        Value::String("https://test.invalid/path/a?x=a%2Bb&y=a+b#here".into())
    );
    assert_eq!(
        vm.eval("url.search='?other=ok'; p.get('other')").unwrap(),
        Value::String("ok".into())
    );
    assert_eq!(
        vm.eval("URL.parse('bad')===null && !URL.canParse('bad')")
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn form_encoding_and_repeated_names() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const p=new URLSearchParams({text:'hello world'}); p.append('text','a/b'); p.toString()").unwrap(),Value::String("text=hello+world&text=a%2Fb".into()));
    assert_eq!(
        vm.eval("p.getAll('text')[1]").unwrap(),
        Value::String("a/b".into())
    );
    assert_eq!(
        vm.eval("p.delete('text','a/b'); p.size===1 && p.has('text','hello world')")
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn urls_are_bounded() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let source = format!("new URL('https://example.org/{}')", "a".repeat(65536));
    assert!(matches!(vm.eval(&source), Err(Error::HeapLimit)));
}

#[test]
fn credentials_are_hidden_and_json_uses_href() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("var u=new URL('https://user:s3cret@h/p')").unwrap();
    for (src, want) in [
        (
            "!Object.keys(u).includes('username') && !Object.keys(u).includes('password')",
            Value::Bool(true),
        ),
        (
            "({...u}).password===undefined && ({...u}).username===undefined",
            Value::Bool(true),
        ),
        (
            "JSON.stringify(u)",
            Value::String("\"https://user:s3cret@h/p\"".into()),
        ),
        (
            "JSON.stringify({u})",
            Value::String("{\"u\":\"https://user:s3cret@h/p\"}".into()),
        ),
        (
            "u.username==='user' && u.password==='s3cret'",
            Value::Bool(true),
        ),
        (
            "u.password='x'; u.href.includes(':x@') && u.password==='x'",
            Value::Bool(true),
        ),
    ] {
        assert_eq!(vm.eval(src).unwrap(), want, "{src}");
    }
}
