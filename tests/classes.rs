use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn fields_are_per_instance_and_methods_are_shared() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let value = vm
        .eval(
            r#"
 const Cache=class {
    values=[];
    constructor(n){this.n=n}
    add(v){this.values.push(v);return this.n+this.values.length}
 };
 const a=new Cache(40), b=new Cache(3);
 a.add(0);
 a.add(1)===42 && b.values.length===0 && a.add===b.add && a instanceof Cache
 "#,
        )
        .unwrap();
    assert_eq!(value, Value::Bool(true));
    assert_eq!(vm.eval("b.add(1)").unwrap(), Value::Number(4.));
}

#[test]
fn error_subclass_survives_throw_and_catch() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let value=vm.eval(r#"
 class Busy extends Error {constructor(reason){super(reason)}}
 let ok=false;
 try{throw new Busy("wait")}catch(e){ok=e instanceof Busy && e instanceof Error && e.message==="wait"}
 ok
 "#).unwrap();
    assert_eq!(value, Value::Bool(true));
}

#[test]
fn weak_entries_follow_live_keys() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("const key={};const m=new WeakMap();m.set(key,{n:42});")
        .unwrap();
    assert_eq!(vm.eval("m.get(key).n").unwrap(), Value::Number(42.));
    assert_eq!(
        vm.eval("m.delete(key) && !m.has(key)").unwrap(),
        Value::Bool(true)
    );
    assert!(matches!(vm.eval("m.set(1,2)"), Err(Error::Script(_))));
}

#[test]
fn raw_templates_and_swaps() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval(r#"const n=2;String.raw`\d{${n}}\s`"#).unwrap(),
        Value::String(r"\d{2}\s".into())
    );
    assert_eq!(
        vm.eval("const a=[1,2];[a[0],a[1]]=[a[1],a[0]];a[0]===2 && a[1]===1")
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn integer_prefixes_and_member_updates() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("parseInt(' -0x2az')===-42 && Number.parseInt('101x',2)===5 && Number.isNaN(parseInt('xyz'))").unwrap(),Value::Bool(true));
    assert_eq!(vm.eval("const items=[3];let index=0;const old=items[index++]++;old===3 && index===1 && --items[0]===3").unwrap(),Value::Bool(true));
}
