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
fn properties_are_removed() {
    check(&[
        (
            "const o={a:1,b:2,c:3}; (delete o.b)+Object.keys(o).join()+('b' in o)+o.b+Object.hasOwn(o,'b')",
            "truea,cfalseundefinedfalse",
        ),
        (
            "const o={a:1,'b c':2,7:3}; const k='b '; delete o[k+'c']; delete o[7]; delete o['a']; Object.keys(o).length+''",
            "0",
        ),
        (
            "const o={a:1}; (delete o.b)+''+(delete o.a)+(delete o.a)",
            "truetruetrue",
        ),
        (
            "const o={a:1,b:2}; delete o.a; o.a=3; Object.keys(o).join()+o.a",
            "b,a3",
        ),
        (
            "const o={}; for(let i=0;i<40;i++) o['k'+i]=i; for(let i=0;i<40;i+=2) delete o['k'+i]; let s=0; for(const k in o) s+=o[k]; s+':'+Object.keys(o).length+o.k1+o.k39+o.k2+('k20' in o)",
            "400:20139undefinedfalse",
        ),
        (
            "const o={deep:{list:[{x:1,y:2}]}}; let n=0; delete o.deep.list[n++].x; n+JSON.stringify(o)",
            "1{\"deep\":{\"list\":[{\"y\":2}]}}",
        ),
        (
            "let runs=0; const o={get a(){runs++; return 1}}; delete o.a; o.a=5; runs+':'+o.a",
            "0:5",
        ),
        (
            "class Box { x=1; get(){return this.x} } const b=new Box(); delete b.x; const f=()=>1; f.tag=2; delete f.tag; b.get()+':'+f.tag+(delete b.get)+typeof b.get",
            "undefined:undefinedtruefunction",
        ),
        (
            "globalThis.extra=1; delete globalThis.extra; (typeof extra)+(typeof globalThis.extra)",
            "undefinedundefined",
        ),
        (
            "const setTimeout2=setTimeout; delete globalThis.setTimeout; (typeof setTimeout)+typeof setTimeout2",
            "undefinedfunction",
        ),
    ]);
}

#[test]
fn optional_chains_short_circuit() {
    check(&[
        (
            "let runs=0; const o=undefined; const key=()=>{runs++; return 'x'}; (delete o?.a)+''+(delete o?.a.b.c)+(delete o?.[key()])+(delete o?.a[key()])+runs",
            "truetruetruetrue0",
        ),
        (
            "const o={a:{b:1,c:2}}; delete o?.a?.b; delete o.a?.['c']; JSON.stringify(o)",
            "{\"a\":{}}",
        ),
        (
            "const o={f(){return this.a}, a:{b:1}}; (delete o.f?.().b)+JSON.stringify(o.a)+(delete o.g?.().b)",
            "true{}true",
        ),
        (
            "const o={a:{b:1}}; delete (o?.a).b; let e=''; try{ delete (o?.x).b }catch(error){e='threw'} JSON.stringify(o)+e",
            "{\"a\":{}}threw",
        ),
        (
            "let e=''; try{ delete undefined.x }catch(error){e+='a'} try{ const n=null; delete n['x'] }catch(error){e+='b'} e",
            "ab",
        ),
    ]);
}

#[test]
fn values_that_are_not_references_are_evaluated() {
    check(&[(
        "let n=0; const f=()=>{n++; return {a:1}}; (delete f())+''+(delete 1)+(delete (n++,2))+(delete f?.())+n",
        "truetruetruetrue3",
    )]);
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(vm.eval("let x=1; delete x").is_err());
}

#[test]
fn array_elements_become_holes() {
    check(&[
        (
            "const a=[1,2,3]; (delete a[1])+':'+a.length+a[1]+(1 in a)+Object.keys(a).join()+a.join('-')",
            "true:3undefinedfalse0,21--3",
        ),
        (
            "const a=[1,2,3]; delete a[2]; let n=0; a.push(4); a.length+':'+a.join()",
            "4:1,2,,4",
        ),
        (
            "const a=[]; a[5000]=1; a[5000]=2; delete a[5000]; a.length+':'+(5000 in a)+(delete a[9])+(delete a['x'])",
            "5001:falsetruetrue",
        ),
        (
            "const a=[1]; a.tag='x'; delete a.tag; delete a['0']; a.length+Object.keys(a).join()+a.tag+a[0]",
            "1undefinedundefined",
        ),
        ("const a=[3,1,2]; delete a[0]; a.sort(); a.join()", "1,2,"),
        (
            "let e=''; try{ delete [].length }catch(error){e=String(error)} e",
            "TypeError: cannot delete length",
        ),
    ]);
}

#[test]
fn locked_properties_stay() {
    check(&[
        (
            "const o=Object.freeze({a:1}), a=Object.freeze([1]); let e=''; for (const f of [()=>delete o.a,()=>delete a[0],()=>delete a.length]) try{f()}catch(error){e+=error+';'} e+(delete o.b)+(delete a[4])+o.a+a[0]",
            "TypeError: cannot delete a;TypeError: cannot delete 0;TypeError: cannot delete length;truetrue11",
        ),
        (
            "const o={}; Object.defineProperty(o,'a',{value:1}); Object.defineProperty(o,'b',{value:2,configurable:true}); let e=''; try{delete o.a}catch(error){e=error} e+(delete o.b)+o.a+o.b",
            "TypeError: cannot delete atrue1undefined",
        ),
        (
            "let e=''; for (const f of [()=>delete globalThis.undefined,()=>delete Object.keys,()=>delete Array.prototype.map,()=>delete (()=>1).bind]) try{f(); e+='ok;'}catch(error){e+=error+';'} e+[1].map(x=>x+1).join()+Object.keys({z:1})",
            "TypeError: cannot delete undefined;TypeError: cannot delete keys;TypeError: cannot delete map;ok;2z",
        ),
        (
            "function F(){} F.prototype.x=1; let e=''; try{delete F.prototype}catch(error){e=error} e+new F().x",
            "TypeError: cannot delete prototype1",
        ),
        (
            "let e=''; for (const f of [()=>delete 'abc'[1],()=>delete 'abc'.length,()=>delete 'abc'[3],()=>delete (5).x,()=>delete true.y]) try{f(); e+='ok;'}catch(error){e+=error+';'} e",
            "TypeError: cannot delete 1;TypeError: cannot delete length;ok;ok;ok;",
        ),
    ]);
}

#[test]
fn collections_and_typed_arrays_keep_their_contents() {
    check(&[
        (
            "const m=new Map([['a',1]]); m.a=2; delete m.a; m.get('a')+':'+m.a+(delete m.size)+m.size",
            "1:undefinedtrue1",
        ),
        (
            "const w=new WeakMap(), k={}; w.set(k,1); w.x=1; delete w.x; w.get(k)+':'+w.x",
            "1:undefined",
        ),
        (
            "const u=new Uint8Array([1,2]); let e=''; try{delete u[1]}catch(error){e=error} e+(delete u[2])+(delete u['x'])+u[1]",
            "TypeError: cannot delete 1truetrue2",
        ),
        (
            "const u=new URL('https://a.b/c'); let e=''; try{delete u.href}catch(error){e=error} e+u.href",
            "TypeError: cannot delete hrefhttps://a.b/c",
        ),
        (
            "const r=/a/g; let e=''; try{delete r.lastIndex}catch(error){e=error} e+r.test('a')+r.lastIndex",
            "TypeError: cannot delete lastIndextrue1",
        ),
    ]);
}

#[test]
fn proxies_run_the_delete_trap() {
    check(&[
        (
            "const t={a:1,b:2}; const seen=[]; const h={deleteProperty(target,key){seen.push(key,target===t,this===h); delete target[key]; return true}}; const p=new Proxy(t,h); (delete p.a)+JSON.stringify(t)+seen.join()",
            "true{\"b\":2}a,true,true",
        ),
        (
            "const t={a:1}; const p=new Proxy(new Proxy(t,{}),{get:()=>7}); (delete p.a)+JSON.stringify(t)",
            "true{}",
        ),
        (
            "const t={a:1}; let e=''; for (const result of [false,0,undefined,'']) { const p=new Proxy(t,{deleteProperty:()=>result}); try{delete p.a}catch(error){e+=error+';'} } e+t.a",
            "TypeError: cannot delete a;TypeError: cannot delete a;TypeError: cannot delete a;TypeError: cannot delete a;1",
        ),
        (
            "let e=''; try{delete new Proxy(Object.freeze({a:1}),{}).a}catch(error){e+=error} try{delete new Proxy({a:1},{deleteProperty:5}).a}catch(error){e+=error} try{delete new Proxy({a:1},{deleteProperty(){throw 'mine'}}).a}catch(error){e+=error} e",
            "TypeError: cannot delete aTypeError: proxy trap deleteProperty is not a functionmine",
        ),
        (
            "const log=[]; const h=new Proxy({},{get(t,k){log.push(k); return (target,key)=>{delete target[key]; return 1}}}); const t={a:1}; delete new Proxy(t,h).a; log.join()+JSON.stringify(t)",
            "deleteProperty{}",
        ),
    ]);
}

#[test]
fn enumeration_skips_deleted_keys() {
    check(&[
        (
            "const o={a:1,b:2,c:3,d:4}; let s=''; for(const k in o){s+=k; delete o.b; delete o[k]; delete o.d} s+Object.keys(o).length",
            "ac0",
        ),
        (
            "const a=[1,2,3]; let s=''; for(const k in a){s+=k; delete a[1]} s",
            "02",
        ),
        (
            "const f=()=>{for(const k in {a:1,b:2}){ if(k==='b') return k }}; let s=''; for(const k in {x:1,y:2}){ if(k==='y') break; s+=k; for(const j in {q:1}) s+=j } s+f()",
            "xqb",
        ),
    ]);
}

#[test]
fn deletion_is_bounded() {
    let limits = Limits {
        instructions: 100_000,
        ..Limits::default()
    };
    let mut vm = Sandbox::new(limits).unwrap();
    let result = vm.eval(
        "const o={}; for(let i=0;i<2000;i++) o['k'+i]=i; for(let i=0;i<2000;i++) delete o['k'+i]; 1",
    );
    assert!(matches!(result, Err(Error::InstructionLimit)), "{result:?}");

    for code in [
        "const h={}; h.deleteProperty=(t,k)=>delete p[k]; const p=new Proxy({a:1},h); delete p.a",
        "let p={a:1}; for(;;) p=new Proxy(p,{})",
        "const h={get:()=>undefined}; let p=new Proxy({a:1},h); for(let i=0;i<100000;i++) p=new Proxy(p,{}); for(;;) delete p.a",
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
    let result = vm.eval(
        "const o={}, a=[]; for(let i=0;i<20000;i++){ o.key=i; delete o.key; a[0]=i; delete a[0] } Object.keys(o).length+':'+a.length",
    );
    assert!(
        matches!(&result, Ok(Value::String(s)) if s.as_str() == "0:1"),
        "{result:?}"
    );
    let result = vm.eval("const held=[]; for(;;){ const v='z'.repeat(1000)+held.length; held.push(v); const t={v}; delete t.v; }");
    assert!(matches!(result, Err(Error::HeapLimit)), "{result:?}");
}
