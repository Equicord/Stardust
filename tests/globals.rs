use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};

const HELPERS: &[&str] = &[
    "__isPromise",
    "__wrapIterator",
    "accessorOf",
    "applyDelete",
    "applyGetter",
    "applyReplacements",
    "applySet",
    "applySetter",
    "arrayFallbacks",
    "arrayFrom",
    "canWrite",
    "checkLocale",
    "checkOptions",
    "completeDescriptor",
    "copyProperties",
    "dateFormat",
    "dateTime",
    "defineField",
    "defineKey",
    "deleteKey",
    "describeField",
    "digitOption",
    "drainInto",
    "drainIterator",
    "fieldNames",
    "fillCollection",
    "fireFinalizer",
    "fireTimer",
    "formatDate",
    "getIterator",
    "hasOwnField",
    "isObject",
    "nextEntry",
    "numberFormat",
    "parseJson",
    "proxyApply",
    "proxyDescribe",
    "proxyGet",
    "proxyHas",
    "proxyIterable",
    "proxyKeys",
    "proxyOwnKeys",
    "proxyParts",
    "proxySet",
    "proxyTargetValues",
    "proxyTrap",
    "proxyTyped",
    "proxyValues",
    "readDescriptor",
    "refuse",
    "removeField",
    "resolvePromise",
    "resolveThenable",
    "runExecutor",
    "setKey",
    "stepIterator",
    "stringifyJson",
    "toIndex",
    "toLen",
    "typeofGlobal",
    "unwrapProxy",
];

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

fn load(prelude: &str, plugin: &str) -> Result<Plugin, Error> {
    let vm = Sandbox::new(Limits::default())
        .unwrap()
        .with_prelude(&Program::compile(prelude).unwrap());
    Plugin::load(vm, &Program::compile(plugin).unwrap())
}

#[test]
fn engine_helpers_are_invisible() {
    for name in HELPERS {
        check(&[(
            &format!(
                "(typeof {name})+':'+('{name}' in globalThis)+':'+(Object.{name}===undefined)"
            ),
            "undefined:false:true",
        )]);
        for declaration in [
            format!("const {name}=1; ''+{name}"),
            format!("let {name}=0; {name}+=1; ''+{name}"),
            format!("function {name}(){{return 1}} ''+{name}()"),
            format!("class {name}{{value(){{return 1}}}} ''+new {name}().value()"),
        ] {
            check(&[(&declaration, "1")]);
        }
    }
}

#[test]
fn builtins_can_be_replaced() {
    check(&[
        (
            "setTimeout=()=>'mine'; setTimeout()+globalThis.setTimeout()",
            "minemine",
        ),
        (
            "const parseInt=()=>'mine'; function isNaN(){return 'too'} let URL=1; URL+=1; parseInt()+isNaN()+URL",
            "minetoo2",
        ),
        (
            "class Map { get(){return 'own'} } const m=new Map(); m.get()+(m instanceof Map)",
            "owntrue",
        ),
        (
            "function Date(x){this.x=x} new Date('own').x+(new Date(1) instanceof Date)",
            "owntrue",
        ),
        (
            "Object.defineProperty(globalThis,'setTimeout',{value:()=>'v',enumerable:false}); setTimeout()+Object.keys(globalThis).includes('setTimeout')",
            "vfalse",
        ),
        (
            "let runs=0; const define=(name,value)=>Object.defineProperty(globalThis,name,{value,enumerable:false}); Object.defineProperty(globalThis,'URL',{configurable:true,enumerable:false,get(){runs++; define('URL','lazy'); return 'lazy'}}); (typeof URL)+URL+URL+globalThis.URL+runs",
            "stringlazylazylazy1",
        ),
        (
            "Object.defineProperty(globalThis,'URL',{configurable:true,get(){throw 'read'}}); const URL='own'; URL",
            "own",
        ),
        ("Object.keys(globalThis).length+''", "0"),
        (
            "Object.defineProperty(globalThis,'x',{value:1}); let e=''; try{x=2}catch(error){e=String(error)} e",
            "TypeError: cannot assign to x",
        ),
        (
            "let e=''; for (const f of [()=>{undefined=1},()=>{NaN=1},()=>{Infinity=1}]) try{f()}catch(error){e+=error+';'} e",
            "TypeError: cannot assign to undefined;TypeError: cannot assign to NaN;TypeError: cannot assign to Infinity;",
        ),
    ]);
}

#[test]
fn the_engine_keeps_its_own_builtins() {
    let replaced = "for (const name of ['Array','String','Number','Object','Math','Map','Set','Promise','Date','RegExp','Error','JSON','Uint8Array']) globalThis[name]=undefined;";
    for (code, expected) in [
        ("const text='a-b'.replace(/-/g,()=>'+'); text", "a+b"),
        (
            "const f=Array.from, u=Uint8Array; Array.from=()=>[9]; REPLACED const v=u.from([1,2],x=>x+1); v[0]+','+v[1]+f([3]).join()",
            "2,33",
        ),
        (
            "const intl=Intl; REPLACED intl.NumberFormat('en-US').format(1234)+[1,2].map(x=>x+1).slice(1).join()+' x '.trim()+(5).toFixed(1)",
            "1,2343x5.0",
        ),
        (
            "const map=new Map([['a',1]]); REPLACED let s=''; map.forEach((v,k)=>{s+=k+v}); s",
            "a1",
        ),
        (
            "const O=Object; REPLACED const o={}; O.defineProperty(o,'x',{get(){return 4}}); o.x+O.entries({a:1}).join()",
            "4a,1",
        ),
        (
            "class Mine extends Error { constructor(m){super(m)} } const E=Error; REPLACED ''+(new Mine('x') instanceof E)",
            "true",
        ),
    ] {
        check(&[(&code.replace("REPLACED", replaced), expected)]);
    }

    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval(&format!(
        "const later=setTimeout, promise=Promise.resolve('promise'); {replaced} let seen=''; setTimeout=clearTimeout=undefined; later(value=>{{seen+=value}},0,'timer'); promise.then(value=>{{seen+=value}})"
    ))
    .unwrap();
    let now = std::time::Instant::now() + std::time::Duration::from_millis(5);
    vm.poll_timers(now, std::time::Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        vm.eval("seen").unwrap(),
        Value::String("promisetimer".into())
    );
}

#[test]
fn plugins_redefine_what_a_prelude_replaced() {
    let prelude = "
        const define=(name,value)=>Object.defineProperty(globalThis,name,{value,enumerable:false,writable:true,configurable:true});
        define('setTimeout',()=>'prelude');
        Object.defineProperty(globalThis,'URL',{configurable:true,enumerable:false,get(){define('URL','lazy');return URL}});
        const locked='prelude';";
    let mut plugin = load(
        prelude,
        "const seen=setTimeout()+URL; { const setTimeout=()=>'plugin'; definePlugin({read(){return seen+setTimeout()}}) }",
    )
    .unwrap();
    assert_eq!(
        plugin.call("read", &[]).unwrap(),
        Value::String("preludelazyplugin".into())
    );
    for (code, message) in [
        ("const locked=1;", "cannot assign to locked"),
        ("locked=1;", "cannot assign to locked"),
    ] {
        let result = load(prelude, code).map(|_| ());
        assert!(
            matches!(&result, Err(Error::Script(m)) if m == message),
            "{code}: {result:?}"
        );
    }
}

#[test]
fn the_host_keeps_reading_its_own_settings() {
    let vm = Sandbox::new(Limits::default()).unwrap();
    let bundle = Program::compile(
        "const real=pluginSettings; real.current.x=2; pluginSettings={current:{x:99}}; let caught=''; try{real.current={x:98}}catch(e){caught=String(e)} const define=definePlugin; definePlugin=1; define({read(){return caught}})",
    )
    .unwrap();
    let mut plugin = Plugin::load_with_settings(vm, &bundle, &json!({"x": 1}), &json!({})).unwrap();
    assert_eq!(plugin.settings().unwrap(), json!({"x": 2}));
    assert_eq!(
        plugin.take_settings_change().unwrap(),
        Some(json!({"x": 2}))
    );
    assert_eq!(
        plugin.call("read", &[]).unwrap(),
        Value::String("TypeError: cannot assign to current".into())
    );
}

#[test]
fn host_functions_stay_locked() {
    for code in [
        "host=1",
        "host.read=1",
        "const host=1",
        "function host(){}",
        "Object.defineProperty(globalThis,'host',{value:1})",
        "Object.defineProperty(host,'read',{get(){return 1}})",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        vm.register("host.read", |_| Ok(Value::Number(1.0)))
            .unwrap();
        assert!(matches!(vm.eval(code), Err(Error::Script(_))), "{code}");
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        vm.register("host.read", |_| Ok(Value::Number(1.0)))
            .unwrap();
        assert_eq!(
            vm.eval(&format!("try{{{code}}}catch{{}} globalThis.host.read()"))
                .unwrap(),
            Value::Number(1.0),
            "{code}"
        );
    }
}

#[test]
fn replaced_globals_stay_bounded() {
    let mut vm = Sandbox::new(Limits {
        instructions: 5000,
        ..Limits::default()
    })
    .unwrap();
    let result = vm
        .eval("Object.defineProperty(globalThis,'URL',{configurable:true,get(){return URL}}); URL");
    assert!(
        matches!(result, Err(Error::InstructionLimit | Error::StackLimit)),
        "{result:?}"
    );

    let mut vm = Sandbox::new(Limits {
        heap_bytes: 64 << 10,
        ..Limits::default()
    })
    .unwrap();
    let result = vm.eval("let i=0; while(true) globalThis['k'+i++]='x'.repeat(100)");
    assert!(matches!(result, Err(Error::HeapLimit)), "{result:?}");

    let mut first = Sandbox::new(Limits::default()).unwrap();
    first.eval("setTimeout=1; Object.leak=1").unwrap();
    let mut second = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        second.eval("typeof setTimeout+typeof Object.leak").unwrap(),
        Value::String("functionundefined".into())
    );
}
