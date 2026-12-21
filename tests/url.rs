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
