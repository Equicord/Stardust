use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};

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

fn rejected(cases: &[&str]) {
    for code in cases {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let result = vm.eval(code);
        assert!(
            matches!(result, Err(Error::Script(_))),
            "{code}: {result:?}"
        );
    }
}

#[test]
fn defines_data_properties() {
    check(&[
        (
            "const o={}; const r=Object.defineProperty(o,'x',{value:1,writable:true,enumerable:true,configurable:true}); o.x+=2; (r===o)+':'+o.x+':'+Object.keys(o).join()+':'+JSON.stringify(o)",
            "true:3:x:{\"x\":3}",
        ),
        (
            "const o={b:2}; Object.defineProperty(o,'a',{value:1}); let s=''; for(const k in o)s+=k; const {b,...r}=o; o.a+':'+s+':'+Object.keys(o).join()+':'+JSON.stringify(o)+':'+Object.keys({...o}).join()+':'+('a' in o)+':'+r.a+':'+Object.values(o).join()",
            "1:b:b:{\"b\":2}:b:true:undefined:2",
        ),
        (
            "const o={a:1}; Object.defineProperty(o,'a',{enumerable:false}); o.a=5; Object.defineProperty(o,'a',{writable:false}); let e=''; try{o.a=6}catch(x){e=x} o.a+':'+Object.keys(o).length+':'+e",
            "5:0:cannot assign to a",
        ),
        (
            "const o={}; Object.defineProperty(o,'a',{value:1,configurable:true}); Object.defineProperty(o,'a',{value:2}); o.a+''",
            "2",
        ),
        (
            "const o={}; Object.defineProperty(o,'a',{value:NaN}); Object.defineProperty(o,'a',{value:NaN,writable:false,enumerable:false}); Object.defineProperty(o,'a',{}); o.a+''",
            "NaN",
        ),
        (
            "const o={}; Object.defineProperty(o,'a',{value:1,writable:true}); Object.defineProperty(o,'a',{value:2}); o.a=o.a+1; Object.defineProperty(o,'a',{writable:false}); o.a+''",
            "3",
        ),
        (
            "function f(){} Object.defineProperty(f,'tag',{value:'t'}); Object.defineProperty(globalThis,'shared',{value:4,writable:true,enumerable:true,configurable:true}); shared+=1; f.tag+shared+globalThis.shared",
            "t55",
        ),
        (
            "const a=[1]; Object.defineProperty(a,'tag',{value:'t'}); Object.defineProperty(a,0,{value:5}); Object.defineProperty(a,2,{value:7,writable:true,enumerable:true,configurable:true}); a.join()+':'+a.tag+':'+Object.keys(a).join()+':'+a.length",
            "5,,7:t:0,2:3",
        ),
        (
            "const d={get value(){return 7},get enumerable(){return 1}}; const o=Object.defineProperty({},'x',d); o.x+Object.keys(o)[0]",
            "7x",
        ),
        (
            "const o={}; Object.defineProperty(o,undefined,{value:1}); o['undefined']+''",
            "1",
        ),
    ]);
}

#[test]
fn defines_accessors() {
    check(&[
        (
            "const o={n:1}; Object.defineProperty(o,'x',{get(){return this.n},set(v){this.n=v*2},configurable:true,enumerable:true}); const r=(o.x=4); o.x+=1; r+':'+o.x+':'+Object.keys(o).join()",
            "4:18:n,x",
        ),
        (
            "let n=0; Object.defineProperty(globalThis,'lazy',{get:()=>++n,configurable:true,enumerable:true}); lazy+':'+globalThis.lazy+':'+typeof lazy+':'+n",
            "1:2:number:3",
        ),
        (
            "let n=0; Object.defineProperty(globalThis,'both',{get(){return n},set(v){n=v+1}}); const r=(both=4); globalThis.both=both+1; r+':'+both",
            "4:7",
        ),
        (
            "Object.defineProperty(globalThis,'call',{get(){return x=>x+1}}); call(1)+''",
            "2",
        ),
        (
            "const o={}; Object.defineProperty(o,'x',{set(v){}}); let e=''; try{Object.defineProperty(o,'y',{get(){return 1}});o.y=2}catch(x){e=x} o.x+':'+e",
            "undefined:cannot assign to y",
        ),
        (
            "const o={}; Object.defineProperty(o,'x',{get(){return 1},configurable:true}); Object.defineProperty(o,'x',{set(v){this.v=v}}); o.x=3; const a=o.x+':'+o.v; Object.defineProperty(o,'x',{value:9}); let e; try{o.x=1}catch(x){e=x} a+':'+o.x+':'+e",
            "1:3:9:cannot assign to x",
        ),
        (
            "const o={get x(){return 1}}; Object.defineProperty(o,'x',{value:2,writable:true}); o.x=o.x+1; o.x+Object.keys(o).join()",
            "3x",
        ),
        (
            "const box={n:3}; function read(){return this.n} function write(v){this.n=v} const o=Object.defineProperty({},'x',{get:read.bind(box),set:write.bind(box)}); o.x=8; o.x+':'+box.n",
            "8:8",
        ),
        (
            "function f(){} const a=[1]; for(const t of [f,a]) Object.defineProperty(t,'x',{get(){return this===t},set(v){t.y=v}}); f.x=1; a.x=2; f.x+':'+a.x+':'+f.y+a.y",
            "true:true:12",
        ),
        (
            "function F(){this.n=2} Object.defineProperty(F.prototype,'x',{get(){return this.n}}); new F().x+''",
            "2",
        ),
        (
            "const o=Object.freeze(Object.defineProperty({},'x',{get(){return n},set(v){n=v}})); let n=1; o.x=5; o.x+''",
            "5",
        ),
        (
            "const o=Object.defineProperty({},'x',{get(){throw 'g'},set(v){throw 's'+v}}); let s=''; try{o.x}catch(e){s+=e} try{o.x=1}catch(e){s+=e} s",
            "gs1",
        ),
    ]);
}

#[test]
fn rejects_invalid_definitions() {
    rejected(&[
        "Object.defineProperty(1,'x',{value:1})",
        "Object.defineProperty(null,'x',{value:1})",
        "Object.defineProperty({},'x')",
        "Object.defineProperty({},'x',null)",
        "Object.defineProperty({},'x',1)",
        "Object.defineProperty({},'x',{get:1})",
        "Object.defineProperty({},'x',{set:null})",
        "Object.defineProperty({},'x',{get(){},value:1})",
        "Object.defineProperty({},'x',{set(){},writable:false})",
        "Object.defineProperty([],'length',{value:1})",
        "Object.defineProperty([],0,{value:1})",
        "Object.defineProperty([1],0,{enumerable:false})",
        "Object.defineProperty([],0,{get(){},enumerable:true,configurable:true})",
        "Object.defineProperty(new Uint8Array(1),0,{value:1})",
        "Object.defineProperty(new Proxy({},{}),'x',{value:1})",
    ]);
    for change in [
        "{value:2}",
        "{writable:true}",
        "{enumerable:true}",
        "{configurable:true}",
        "{get(){}}",
    ] {
        rejected(&[&format!(
            "const o=Object.defineProperty({{}},'x',{{value:1}}); Object.defineProperty(o,'x',{change})"
        )]);
    }
    for change in ["{get(){}}", "{set(){}}", "{value:1}", "{enumerable:true}"] {
        rejected(&[&format!(
            "const o=Object.defineProperty({{}},'x',{{get(){{}}}}); Object.defineProperty(o,'x',{change})"
        )]);
    }
}

#[test]
fn definitions_respect_frozen_objects_and_engine_globals() {
    rejected(&[
        "const o=Object.freeze({a:1}); Object.defineProperty(o,'b',{value:1})",
        "const o=Object.freeze({a:1}); Object.defineProperty(o,'a',{value:2})",
        "const o=Object.freeze({a:1}); Object.defineProperty(o,'a',{get(){}})",
        "const o=Object.freeze([1]); Object.defineProperty(o,0,{value:2})",
        "const o=Object.freeze([1]); Object.defineProperty(o,'x',{value:2})",
        "Object.defineProperty(Array.prototype,'map',{value:1})",
        "Object.defineProperty(Promise,'resolve',{value:1})",
        "const kept=1; Object.defineProperty(globalThis,'kept',{value:2})",
        "Object.defineProperty(globalThis,'runExecutor',{value:1})",
        "Object.defineProperty(globalThis,'applySetter',{get(){}})",
        "Object.defineProperty(globalThis,'Object',{value:1})",
        "Object.defineProperty(globalThis,'undefined',{value:1})",
        "Object.defineField({},'x',1)",
        "Object.defineField({},'x',{get:1})",
    ]);
    check(&[(
        "const o=Object.freeze({a:1}); Object.defineProperty(o,'a',{value:1}); let e; try{o.a=2}catch(x){e=x} o.a+':'+e+':'+Object.keys(o).join()",
        "1:cannot assign to a:a",
    )]);
    let bundle = Program::compile(
        "definePlugin({run(){Object.defineProperty(globalThis,'pluginSettings',{value:{current:1}})}})",
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &bundle).unwrap();
    assert!(matches!(plugin.call("run", &[]), Err(Error::Script(_))));
}

#[test]
fn accessors_survive_collection() {
    let bundle = Program::compile(
        "const o={n:0};
        Object.defineProperty(o,'x',{get(){return this.n},set(v){this.n+=v}});
        Object.defineProperty(globalThis,'shared',{get:function(k){return k.n}.bind(null,{n:7}),configurable:true});
        definePlugin({
            churn(){let a; for(let i=0;i<3000;i++) a=[{i},'x'+i]; o.x=1; return o.x+shared},
            replace(){Object.defineProperty(globalThis,'shared',{get:()=>100}); return shared}
        })",
    )
    .unwrap();
    let limits = Limits {
        heap_bytes: 2 << 20,
        ..Limits::default()
    };
    let mut plugin = Plugin::load(Sandbox::new(limits).unwrap(), &bundle).unwrap();
    for n in 1..20 {
        assert_eq!(plugin.call_json("churn", &[]).unwrap(), json!(n + 7));
    }
    assert_eq!(plugin.call_json("replace", &[]).unwrap(), json!(100));
    assert_eq!(plugin.call_json("churn", &[]).unwrap(), json!(120));
}

#[test]
fn definitions_and_accessors_are_bounded() {
    let small = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    for code in [
        "const o={}; for(let i=0;;i++) Object.defineProperty(o,'k'+i,{value:i})",
        "const o={}; for(;;) Object.defineProperty(o,'x',{get(){},configurable:true})",
        "const s='x'.repeat(1000); const o={}; for(let i=0;;i++) Object.defineProperty(o,'k'+i,{value:s+i})",
    ] {
        let result = Sandbox::new(small).unwrap().eval(code);
        assert!(
            matches!(result, Err(Error::HeapLimit)),
            "{code}: {result:?}"
        );
    }
    for (code, stack) in [
        (
            "const o=Object.defineProperty({},'x',{get(){return this.x}}); o.x",
            true,
        ),
        (
            "const o=Object.defineProperty({},'x',{set(v){this.x=v}}); o.x=1",
            true,
        ),
        (
            "Object.defineProperty(globalThis,'x',{get(){return x}}); x",
            true,
        ),
        (
            "const o=Object.defineProperty({},'x',{get(){for(;;);}}); try{o.x}catch{}",
            false,
        ),
    ] {
        let result = Sandbox::new(Limits::default()).unwrap().eval(code);
        assert!(
            matches!(
                (&result, stack),
                (Err(Error::StackLimit), true) | (Err(Error::InstructionLimit), false)
            ),
            "{code}: {result:?}"
        );
    }
}

#[test]
fn has_own_checks_only_own_properties() {
    check(&[
        (
            "const o={a:undefined,get g(){throw 1}}; [Object.hasOwn(o,'a'),Object.hasOwn(o,'g'),Object.hasOwn(o,'b'),Object.hasOwn(o,'toString')].join()",
            "true,true,false,false",
        ),
        (
            "const a=[1,,3]; a[5000]=1; [0,1,'2',5000,5001,'length','map',-1].map(k=>Object.hasOwn(a,k)).join()",
            "true,false,true,true,false,true,false,false",
        ),
        (
            "[0,1,2,'length','slice'].map(k=>Object.hasOwn('h\u{e9}',k)).join()",
            "true,true,false,true,false",
        ),
        (
            "const v=new Uint8Array(2); [0,1,2,'length','set'].map(k=>Object.hasOwn(v,k)).join()",
            "true,true,false,false,false",
        ),
        (
            "function F(){this.a=1} F.prototype.b=2; F.c=3; const f=new F(); [Object.hasOwn(f,'a'),Object.hasOwn(f,'b'),Object.hasOwn(F,'c'),Object.hasOwn(1,'toFixed'),Object.hasOwn(new Map(),'size')].join()",
            "true,false,true,false,false",
        ),
        (
            "const o=Object.defineProperty({},'x',{value:1}); Object.defineProperty(globalThis,'y',{get(){throw 1}}); [Object.hasOwn(o,'x'),Object.hasOwn(globalThis,'y'),Object.hasOwn(globalThis,'z'),Object.hasOwn(new Proxy(o,{}),'x')].join()",
            "true,true,false,true",
        ),
    ]);
    rejected(&[
        "Object.hasOwn(null,'x')",
        "Object.hasOwn(undefined,'x')",
        "Object.hasOwn()",
    ]);
}
