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
fn object_literals_pair_getters_and_setters() {
    check(&[
        (
            "let v=1; const o={a:1,get x(){return v},set x(n){v=n*2},set y(n){v=n},get y(){return 'y'+v}}; o.x=5; const r=o.x+'|'; o.y=3; r+o.y+Object.keys(o)",
            "10|y3a,x,y",
        ),
        (
            "const o={set only(n){this.z=n}}; const r=(o.only=4); r+':'+o.z+o.only+('only' in o)",
            "4:4undefinedtrue",
        ),
        (
            "let runs=0; const k='x'; const o={a:1,get a(){return 2},get b(){return 1},b:3,set [k](v){runs++},[k]:7}; o.a+','+o.b+','+o.x+','+runs+Object.keys(o)",
            "2,3,7,0a,b,x",
        ),
        (
            "const state={n:1}; const o=Object.freeze({get x(){return state.n},set x(v){state.n=v},get ro(){return 1}}); o.x=9; let e=''; try{o.ro=2}catch(error){e=error} o.x+e",
            "9TypeError: cannot assign to ro",
        ),
        (
            "const o={n:1,get x(){return this.n},set x(v){this.n=v}}; o.x+=4; o.x++; o.x??=9; ''+o.x",
            "6",
        ),
    ]);
}

#[test]
fn classes_inherit_accessors() {
    check(&[
        (
            "class A{ constructor(){this.v=1} get x(){return this.v} set x(n){this.v=n+1} get ro(){return 1} } const a=new A(), b=new A(); a.x=5; let e; try{a.ro=2}catch(x){e=x} a.x+':'+b.x+Object.keys(a)+e",
            "6:1vTypeError: cannot assign to ro",
        ),
        (
            "function F(){} Object.defineProperty(F.prototype,'x',{get(){return this.q},set(v){this.q=v*2}}); Object.defineProperty(F.prototype,'c',{value:1}); const f=new F(); f.x=4; let e; try{f.c=2}catch(x){e=x} f.x+Object.keys(f)+e",
            "8qTypeError: cannot assign to c",
        ),
        (
            "class A{ x=5; set x(v){throw 'setter'} get x(){return 1} } const a=new A(); a.x=6; a.x+Object.keys(a)",
            "6x",
        ),
        (
            "const k='dyn'; class A{ [k](){return 1} static [k+'s'](){return 2} get [k+'g'](){return 3} 'quoted key'(){return 4} } const a=new A(); ''+a.dyn()+A.dyns()+a.dyng+a['quoted key']()",
            "1234",
        ),
    ]);
}

#[test]
fn classes_have_static_members() {
    check(&[
        (
            "class A{ static n=1; static m=A.n+1; static inc(){return ++this.n} static get two(){return this.n*2} static set two(v){this.n=v} static { const t=A.m; this.z=t*10 } static f=()=>this.n; x=5 } A.inc(); A.two=7; [A.n,A.m,A.two,A.z,A.f(),Object.keys(A),new A().x].join()",
            "7,2,14,20,7,n,m,z,f,5",
        ),
        (
            "var A = class _A { static instance = new _A(); static get(){return _A.instance} v=3 }; A.get().v+typeof _A",
            "3undefined",
        ),
        (
            "class A{ static self(){return A} } const B=A; (B.self()===B)+''+(new B() instanceof A)",
            "truetrue",
        ),
        (
            "let e=''; try{ class A{ static x=(()=>{throw 'init'})() } }catch(error){e=error} e",
            "init",
        ),
        (
            "let e=''; try{ const A=class B{ static x=(B=1) } }catch(error){e='refused'} const list=[class {static a=1}, class C{static b=C.name; static c=2}]; e+list[0].a+list[1].c",
            "refused12",
        ),
    ]);
}

#[test]
fn copies_hold_values_instead_of_accessors() {
    check(&[
        (
            "let n=0; const src={get a(){return ++n},b:2}; const c={...src}; const {b,...rest}=src; c.a+':'+c.a+rest.a+n+Object.getOwnPropertyDescriptor(c,'a').value",
            "1:1221",
        ),
        (
            "let n=0; const {a,...rest}={get a(){return ++n},get b(){return 'b'}}; n+rest.b",
            "1b",
        ),
        (
            "const o={get x(){return 1},...{x:2,y:3}}; o.x+':'+o.y+JSON.stringify(o)",
            "2:3{\"x\":2,\"y\":3}",
        ),
        (
            "let e=''; try{ ({...{get a(){throw 'mine'}}}) }catch(error){e=error} e",
            "mine",
        ),
        (
            "const src={get a(){delete this.b; return 1},b:2}; Object.keys({...src}).join()",
            "a",
        ),
    ]);
}

#[test]
fn descriptors_are_reported() {
    let show = "const d=(o,k)=>{const x=Object.getOwnPropertyDescriptor(o,k); return x&&[x.value,x.writable,x.enumerable,x.configurable,typeof x.get,typeof x.set].join()};";
    for (code, expected) in [
        ("d({a:1},'a')", "1,true,true,true,undefined,undefined"),
        ("''+d({},'a')", "undefined"),
        ("d([1],'0')", "1,true,true,true,undefined,undefined"),
        ("d([1],'length')", "1,true,false,false,undefined,undefined"),
        (
            "d(Object.freeze({a:1}),'a')",
            "1,false,true,false,undefined,undefined",
        ),
        (
            "d(Object.freeze([1]),0)",
            "1,false,true,false,undefined,undefined",
        ),
        (
            "d({get a(){return 1}},'a')",
            ",,true,true,function,undefined",
        ),
        (
            "d(new Uint8Array([7]),'0')",
            "7,true,true,true,undefined,undefined",
        ),
        (
            "const o=Object.defineProperties({},{a:{value:1,enumerable:true},b:{get(){return 2}}}); d(o,'a')+Object.keys(o)+Object.getOwnPropertyNames(o)+o.b",
            "1,false,true,false,undefined,undefinedaa,b2",
        ),
        (
            "Object.getOwnPropertyNames({b:1,2:1,1:1}).join()+Object.getOwnPropertyNames([4,5])",
            "1,2,b0,1,length",
        ),
        (
            "let e=''; for(const f of [()=>Object.getOwnPropertyDescriptor(1,'a'),()=>Object.getOwnPropertyNames(null),()=>Object.defineProperties({},{a:1,b:undefined}),()=>Object.defineProperties(1,{a:{}})]) try{f(); e+='ok;'}catch(error){e+='refused;'} e",
            "refused;refused;refused;refused;",
        ),
    ] {
        check(&[(&format!("{show}{code}"), expected)]);
    }
}

#[test]
fn reflect_reports_instead_of_throwing() {
    check(&[
        (
            "const o={v:1,get x(){return this.v}}; const r={v:5}; [Reflect.get(o,'x',r),Reflect.get(o,'x'),Reflect.set(r,'v',6),r.v,Reflect.set(Object.freeze({a:1}),'a',2),Reflect.has(o,'v'),Reflect.deleteProperty(o,'v'),Reflect.deleteProperty(Object.freeze({a:1}),'a')].join()",
            "5,1,true,6,false,true,true,false",
        ),
        (
            "const o={set x(v){this.got=v},get ro(){return 1}}, r={}; [Reflect.set(o,'x',4,r),r.got,o.got,Reflect.set(o,'ro',1),Reflect.set({},'k',3,r),r.k,Reflect.set({},'k',3,Object.freeze({}))].join()",
            "true,4,,false,true,3,false",
        ),
        (
            "const o={}; [Reflect.defineProperty(o,'a',{value:1}),Reflect.defineProperty(o,'a',{value:2}),Reflect.ownKeys(o),Reflect.getOwnPropertyDescriptor(o,'a').value,Reflect.defineProperty(Object.freeze({}),'a',{value:1})].join()",
            "true,false,a,1,false",
        ),
        (
            "const a=[1,2,3]; Reflect.set(a,'length',1)+''+a.length+Reflect.set(a,'4',5)+a.length",
            "true1true5",
        ),
        (
            "let e=''; for(const f of [()=>Reflect.get(1,'a'),()=>Reflect.set('s','a',1),()=>Reflect.ownKeys(undefined),()=>Reflect.deleteProperty(1,'a'),()=>Reflect.has(1,'a')]) try{f(); e+='ok;'}catch(error){e+='refused;'} e",
            "refused;refused;refused;refused;refused;",
        ),
    ]);
}

#[test]
fn accessors_are_bounded() {
    for code in [
        "const o={get x(){return this.x}}; o.x",
        "const o={set x(v){this.x=v}}; o.x=1",
        "class A{ set x(v){this.x=v} } new A().x=1",
        "const o={get x(){return {...o}}}; ({...o})",
        "const list=[]; for(;;) list.push({get a(){return 1},set a(v){}})",
        "const o={}; for(let i=0;;i++) Object.defineProperties(o,{['k'+i]:{get(){return 1}}})",
        "const o={}; for(let i=0;i<20000;i++) o['k'+i]=i; for(;;) Object.getOwnPropertyNames(o)",
        "const make=()=>class A{ static a=1; static b(){} get c(){return 1} }; const list=[]; for(;;) list.push(make())",
        "class A{ static x=(()=>{for(;;);})() }",
    ] {
        let limits = Limits {
            heap_bytes: 2 << 20,
            instructions: 1_000_000,
            ..Limits::default()
        };
        let result = Sandbox::new(limits).unwrap().eval(code);
        assert!(
            matches!(
                result,
                Err(Error::InstructionLimit | Error::HeapLimit | Error::StackLimit)
            ),
            "{code}: {result:?}"
        );
    }

    let limits = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    let mut vm = Sandbox::new(limits).unwrap();
    vm.eval("globalThis.kept={n:0,get a(){return this.n},set a(v){this.n+=v}}; globalThis.K=class{static s=2; static get t(){return this.s} set u(v){this.v=v}}; 0")
        .unwrap();
    for _ in 0..50 {
        vm.eval("for(let i=0;i<100;i++){ const o={get a(){return i},set a(v){kept.a=v}}; o.a=1; ({...o}) } 0")
            .unwrap();
    }
    let result = vm.eval("const k=new K(); k.u=3; ''+kept.a+K.t+k.v");
    assert!(
        matches!(&result, Ok(Value::String(s)) if s.as_str() == "500023"),
        "{result:?}"
    );
}
