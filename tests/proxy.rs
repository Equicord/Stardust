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

#[test]
fn set_trap_controls_writes_and_returns_assigned_value() {
    check(&[
        (
            "const t={}; const log=[]; const h={set(target,key,value,receiver){log.push(key,value,target===t,receiver===p,this===h); target[key]=value*2; return 'ok'}}; const p=new Proxy(t,h); const r=(p.x=5); r+':'+t.x+':'+log.join()",
            "5:10:x,5,true,true,true",
        ),
        (
            "const t={a:1}; let e=''; for(const res of [false,0,'',null,undefined,NaN]) { const p=new Proxy(t,{set:()=>res}); try{p.a=2}catch(err){e+=err+';'} } e+t.a",
            "TypeError: cannot assign to a;TypeError: cannot assign to a;TypeError: cannot assign to a;TypeError: cannot assign to a;TypeError: cannot assign to a;TypeError: cannot assign to a;1",
        ),
        (
            "const t={n:2}; const p=new Proxy(t,{set(target,k,v){target[k]=v; return 1}}); const a=(p.n+=3); const b=p.n++; const c=(p.m??=9); [a,b,c,t.n,t.m].join()",
            "5,5,9,6,9",
        ),
        (
            "const t={a:1,set x(v){this.seen=v},get ro(){return 1}}; const p=new Proxy(t,{}); p.a=7; const r=(p.x=4); let e=''; try{p.ro=2}catch(err){e+=err} try{new Proxy(Object.freeze({a:1}),{}).a=2}catch(err){e+='|'+err} [r,t.a,t.seen,e].join()",
            "4,7,4,TypeError: cannot assign to ro|TypeError: cannot assign to a",
        ),
        (
            "const t={}; const inner=new Proxy(t,{set(target,k,v,r){target[k]=v; target.same=r===outer; return true}}); const outer=new Proxy(inner,{}); outer.k=3; t.k+':'+t.same",
            "3:true",
        ),
        (
            "const t={}; const p=new Proxy(t,{set:()=>0}); const q=new Proxy(t,{set(target,k,v,r){target[k]=v; return r===box}}); const box={}; [Reflect.set(p,'a',1),Reflect.set(q,'b',2,box),t.b].join()",
            "false,true,2",
        ),
        (
            "let e=''; try{new Proxy({},{set:5}).a=1}catch(err){e+=err} try{new Proxy({},{set(){throw 'boom'}}).a=1}catch(err){e+='|'+err} const t={}; new Proxy(t,{set:null}).a=9; e+':'+t.a",
            "TypeError: proxy trap set is not a function|boom:9",
        ),
    ]);
}

#[test]
fn has_trap_controls_in_operator() {
    check(&[
        (
            "const t={a:1}; const log=[]; const h={has(target,key){log.push(key,target===t,this===h); return key==='secret'?1:0}}; const p=new Proxy(t,h); ['secret' in p,'a' in p,Reflect.has(p,'secret'),Reflect.has(p,'a'),log.slice(0,3).join()].join()",
            "true,false,true,false,secret,true,true",
        ),
        (
            "class A { m(){} } const a=new A(); a.x=1; const p=new Proxy(new Proxy(a,{}),{has:null}); ['x' in p,'m' in p,'y' in p].join()",
            "true,true,false",
        ),
        (
            "let e=''; try{'a' in new Proxy({},{has:3})}catch(err){e+=err} try{'a' in new Proxy({},{has(){throw 'no'}})}catch(err){e+='|'+err} e",
            "TypeError: proxy trap has is not a function|no",
        ),
    ]);
}

#[test]
fn delete_property_trap_works_end_to_end() {
    check(&[
        (
            "const t={a:1,b:2}; const p=new Proxy(t,{deleteProperty(target,key){if(key==='a') return false; delete target[key]; return 1}}); let e=''; try{delete p.a}catch(err){e=err} [e,Reflect.deleteProperty(p,'a'),delete p.b,Reflect.deleteProperty(p,'b'),JSON.stringify(t)].join('|')",
            "TypeError: cannot delete a|false|true|true|{\"a\":1}",
        ),
        (
            "const seen=[]; const p=new Proxy([10,20],{deleteProperty(t,k){seen.push(typeof k,k); return delete t[k]}}); Reflect.deleteProperty(p,0); seen.join()+':'+(0 in p)",
            "string,0:false",
        ),
        (
            "const t=[1,2,3]; const p=new Proxy(t,{}); delete p[1]; let e=''; try{delete p.length}catch(err){e=err} [1 in t,t.length,e].join()",
            "false,3,TypeError: cannot delete length",
        ),
    ]);
}

#[test]
fn own_keys_and_descriptors_drive_reflection_and_copy() {
    check(&[
        (
            "const log=[]; const h={ownKeys(){log.push('own'); return ['a','b','c']}, getOwnPropertyDescriptor(_,k){log.push('d:'+k); if(k==='a') return {enumerable:true,configurable:true,value:1}; if(k==='b') return {enumerable:false,configurable:true,value:2}; return undefined}, get(_,k){log.push('g:'+k); return k.toUpperCase()}}; const p=new Proxy({},h); const keys=Object.keys(p); const entries=Object.entries(p); const vals=Object.values(p); const names=Object.getOwnPropertyNames(p); const own=Reflect.ownKeys(p); [keys.join(),entries.join(),vals.join(),names.join(),own.join(),Object.hasOwn(p,'a'),Object.hasOwn(p,'b'),Object.hasOwn(p,'c'),Object.getOwnPropertyDescriptor(p,'b').enumerable].join('|')",
            "a|a,A|A|a,b,c|a,b,c|true|true|false|false",
        ),
        (
            "let hasCalls=0; const p=new Proxy({},{ownKeys:()=>['a','b','c'],getOwnPropertyDescriptor:(_,k)=>k==='c'?undefined:{enumerable:true,configurable:true,value:1},get:(_,k)=>k+'!',has(){hasCalls++; return false}}); const copy={...p}; const {a,...rest}=p; let forIn=''; for(const k in p) forIn+=k; [JSON.stringify(copy),JSON.stringify(rest),forIn,hasCalls].join('|')",
            "{\"a\":\"a!\",\"b\":\"b!\"}|{\"b\":\"b!\"}|ab|0",
        ),
        (
            "const p=new Proxy({},{ownKeys:()=>({0:'x',1:'y',length:2}),getOwnPropertyDescriptor:(_,k)=>({enumerable:true,configurable:true,value:k})}); Object.keys(p).join()",
            "x,y",
        ),
        (
            "const p=new Proxy({a:1,b:2},{ownKeys:()=>['a','missing']}); Object.keys(p).join()+':'+Reflect.ownKeys(p).join()",
            "a:a,missing",
        ),
        (
            "const o={a:1}; Object.defineProperty(o,'h',{value:2,enumerable:false}); const p=new Proxy(new Proxy(o,{}),{}); [Object.keys(p).join(),Object.getOwnPropertyNames(p).join(),Object.getOwnPropertyDescriptor(p,'h').value,Object.hasOwn(p,'h')].join('|')",
            "a|a,h|2|true",
        ),
        (
            "let e=''; for(const f of [()=>Reflect.ownKeys(new Proxy({},{ownKeys:()=>1})),()=>Reflect.ownKeys(new Proxy({},{ownKeys:()=>[1]})),()=>Reflect.ownKeys(new Proxy({},{ownKeys:()=>['a','a']})),()=>Object.getOwnPropertyDescriptor(new Proxy({},{getOwnPropertyDescriptor:()=>5}),'a'),()=>Object.getOwnPropertyDescriptor(new Proxy({},{getOwnPropertyDescriptor:()=>({value:1,get(){}})}),'a'),()=>Object.getOwnPropertyDescriptor(new Proxy({},{getOwnPropertyDescriptor:()=>({value:1,configurable:false})}),'a'),()=>Object.getOwnPropertyDescriptor(new Proxy(Object.freeze({a:1}),{getOwnPropertyDescriptor:()=>undefined}),'a')]) try{f(); e+='ok;'}catch(err){e+='err;'} e",
            "err;err;err;err;err;err;err;",
        ),
    ]);
}

#[test]
fn get_handler_and_callable_proxies() {
    check(&[
        (
            "const log=[]; const h=new Proxy({},{get(_,trap){log.push(trap); if(trap==='get') return (t,k)=>t[k]*10; if(trap==='set') return (t,k,v)=>{t[k]=v+1; return true}; if(trap==='has') return (t,k)=>k in t;}}); const t={a:2}; const p=new Proxy(t,h); p.b=4; [p.a,p.b,'b' in p,log.join()].join('|')",
            "20|50|true|set,get,get,has",
        ),
        (
            "const getTrap=new Proxy((t,k)=>t[k]+1,{}); const setTrap=new Proxy((t,k,v)=>{t[k]=v; return true},{apply(fn,self,args){args[2]*=3; return fn.bind(self)(...args)}}); const t={a:1}; const p=new Proxy(t,{get:getTrap,set:setTrap}); p.a=4; [typeof getTrap,typeof p,p.a,t.a].join()",
            "function,object,13,12",
        ),
        (
            "const f=new Proxy(function(x){return this.n+x},{apply(fn,self,args){return fn.bind(self)(args[0]*2)}}); const o={n:10,f}; const g=new Proxy((a,b)=>a+b,{}); let e=''; try{new Proxy({},{})()}catch(err){e=err} [typeof f,o.f(3),g(4,5),e].join()",
            "function,16,9,TypeError: not a function",
        ),
        (
            "const t={v:1,get x(){return this.v}}; const p=new Proxy(t,{}); const r={v:9}; [Reflect.get(p,'x',r),Reflect.get(new Proxy(t,{get:(t,k,rec)=>rec.v}),'x',r),p.x].join()",
            "9,9,1",
        ),
        (
            "let e=''; try{new Proxy({},{get:1}).a}catch(err){e=String(err)} e",
            "TypeError: proxy trap get is not a function",
        ),
    ]);
}

#[test]
fn array_proxies_support_indexing_iteration_methods_and_json() {
    check(&[
        (
            "const a=[1,2,3]; const p=new Proxy(a,{}); const q=new Proxy(p,{}); [Array.isArray(p),Array.isArray(q),Array.isArray(new Proxy({},{}))].join()",
            "true,true,false",
        ),
        (
            "const a=[1,2,3]; const p=new Proxy(a,{}); p[1]=20; p.length=2; [p[0],p[1],p[2],p.length,a.join()].join('|')",
            "1|20||2|1,20",
        ),
        (
            "const log=[]; const a=[1,2,3]; const p=new Proxy(a,{get(t,k,r){log.push(k); return Reflect.get(t,k,r)}}); const spread=[...p]; let sum=0; for(const x of p) sum+=x; const [first,...rest]=p; const fn=(x,y,z)=>x+y+z; const from=Array.from(p,x=>x*2); const u8=new Uint8Array(p); const u8f=Uint8Array.from(p); [spread.join(),sum,first,rest.join(),fn(...p),from.join(),u8.join?u8.join():[...u8].join(),[...u8f].join(),log.includes('0')].join('|')",
            "1,2,3|6|1|2,3|6|2,4,6|1,2,3|1,2,3|true",
        ),
        (
            "const writes=[]; const a=[1]; const p=new Proxy(a,{set(t,k,v){writes.push(k+'='+v); t[k]=v; return true},deleteProperty(t,k){writes.push('del:'+k); return delete t[k]}}); const len=p.push(2,3); const popped=p.pop(); const shifted=p.shift(); const ulen=p.unshift(9); const removed=p.splice(1,1,7,8); p.reverse(); [len,popped,shifted,ulen,removed.join(),a.join(),writes.includes('length=3'),writes.includes('del:2')].join('|')",
            "3|3|1|2|2|8,7,9|true|true",
        ),
        (
            "const a=[3,1,4,1,5]; const p=new Proxy(a,{}); p.sort((x,y)=>x-y); const e=new Proxy([],{}); e.sort(); const c1=p.concat([9]); const c2=[0].concat(p); const f1=new Proxy([[1],[2]],{}).flat(); const f2=[[0],new Proxy([1,new Proxy([2],{})],{})].flat(2); [a.join(),p.indexOf(1),p.lastIndexOf(1),p.includes(4),p.slice(1,4).join(),p.map(x=>x*2).join(),p.filter(x=>x>2).join(),p.reduce((s,x)=>s+x,0),p.find(x=>x>3),p.findLast(x=>x>3),p.findIndex(x=>x===4),p.some(x=>x===5),p.every(x=>x>0),p.at(-1),p.join('-'),c1.join(),c2.join(),f1.join(),f2.join()].join('|')",
            "1,1,3,4,5|0|1|true|1,3,4|2,2,6,8,10|3,4,5|14|4|5|3|true|true|5|1-1-3-4-5|1,1,3,4,5,9|0,1,1,3,4,5|1,2|0,1,2",
        ),
        (
            "const s=new Set(new Proxy([1,2,2,3],{})); const m=new Map(new Proxy([['a',1],['b',2]],{})); const ps=new Proxy(s,{}); const pm=new Proxy(m,{}); [[...ps].join(),[...pm].join(),m.get('b')].join('|')",
            "1,2,3|a,1,b,2|2",
        ),
        (
            "const a=[1,,3]; const p=new Proxy(a,{}); const p2=new Proxy({x:1,y:undefined,z:new Proxy([10,20],{get(t,k){return k==='0'?99:t[k]}})},{}); const pj=new Proxy({a:1},{get(t,k){return k==='toJSON'?()=>({ok:2}):t[k]}}); const pf=new Proxy(()=>1,{}); [JSON.stringify(p),JSON.stringify(p2),JSON.stringify(pj),String(JSON.stringify(pf)),JSON.stringify({...p})].join('|')",
            "[1,null,3]|{\"x\":1,\"z\":[99,20]}|{\"ok\":2}|undefined|{\"0\":1,\"2\":3}",
        ),
    ]);
}

#[test]
fn live_settings_nested_proxy_pattern() {
    check(&[(
        "
        let saved = [];
        const root = { a: [1], items: [{ v: 1 }] };
        const proxies = new WeakMap();
        const save = () => { saved.push(JSON.stringify(root)); return true; };
        const wrap = value => {
            if (value === null || typeof value !== 'object') return value;
            if (!proxies.has(value)) {
                proxies.set(value, new Proxy(value, {
                    get: (t, k) => wrap(t[k]),
                    set(t, k, v) { t[k] = v; return save(); },
                    deleteProperty(t, k) { delete t[k]; return save(); },
                }));
            }
            return proxies.get(value);
        };
        const p = wrap(root);
        p.a.push(2);
        p.b = 3;
        for (const item of p.items) item.v = 9;
        delete p.b;
        saved.length + ':' + JSON.stringify(p)
        ",
        "5:{\"a\":[1,2],\"items\":[{\"v\":9}]}",
    )]);
}

#[test]
fn proxies_survive_gc_and_replaced_globals() {
    let bundle = Program::compile(
        "
        const target = [1, 2];
        const handler = {
            get(t, k, r) { return k === 'extra' ? t.length : Reflect.get(t, k, r); },
            set(t, k, v) { t[k] = v; return true; },
            has(t, k) { return k === 'extra' || k in t; },
            ownKeys(t) { return Reflect.ownKeys(t); },
            getOwnPropertyDescriptor(t, k) { return Reflect.getOwnPropertyDescriptor(t, k); },
        };
        const p = new Proxy(target, handler);
        definePlugin({
            step(n) {
                let junk;
                for (let i = 0; i < 2000; i++) junk = [{ i }, 'x' + i];
                p.push(n);
                return JSON.stringify([p.extra, 'extra' in p, p.slice(-2)]);
            }
        });
        ",
    )
    .unwrap();
    let limits = Limits {
        heap_bytes: 2 << 20,
        ..Limits::default()
    };
    let mut plugin = Plugin::load(Sandbox::new(limits).unwrap(), &bundle).unwrap();
    for i in 1..15 {
        let out = plugin.call_json("step", &[json!(i)]).unwrap();
        let expected = format!(
            "[{},true,[{},{}]]",
            i + 2,
            if i == 1 { 2 } else { i - 1 },
            i
        );
        assert_eq!(out, json!(expected));
    }

    check(&[(
        "
        const R = Reflect, O = Object, J = JSON;
        const a = [1, 2];
        const p = new Proxy(a, { set(t, k, v) { t[k] = v; return true; } });
        for (const name of ['Array','Object','Set','Map','Math','Number','String','JSON','Reflect','Proxy']) globalThis[name] = undefined;
        p.push(3);
        const s = J.stringify(p);
        s + ':' + O.keys(p).join() + ':' + R.has(p, '0')
        ",
        "[1,2,3]:0,1,2:true",
    )]);
}

#[test]
fn hostile_proxies_are_bounded() {
    for code in [
        "const p=new Proxy({},{get(t,k,r){return r[k]}}); p.a",
        "const p=new Proxy({},{set(t,k,v,r){r[k]=v; return true}}); p.a=1",
        "const p=new Proxy({},{has(t,k){return k in p}}); 'a' in p",
        "const p=new Proxy({},{ownKeys(){return Reflect.ownKeys(p)}}); Reflect.ownKeys(p)",
        "const p=new Proxy({},{getOwnPropertyDescriptor(t,k){return Object.getOwnPropertyDescriptor(p,k)}}); Object.getOwnPropertyDescriptor(p,'a')",
        "const p=new Proxy(()=>{},{apply(f,s,a){return p(...a)}}); p(1)",
        "const h=new Proxy({},{get(t,k){return h[k]}}); new Proxy({},h).a",
        "const h=new Proxy(()=>{},{get(){return h},apply(f,s,a){return h(...a)}}); new Proxy({},h).a",
        "const p=new Proxy({},{ownKeys:()=>new Proxy([],{get:(t,k)=>k==='length'?1e9:'k'+k})}); Reflect.ownKeys(p)",
        "const p=new Proxy([],{get:(t,k)=>k==='length'?1e9:1}); [...p]",
        "const p=new Proxy([],{get:(t,k)=>k==='length'?1e9:1}); JSON.stringify(p)",
        "const p=new Proxy([1],{get(t,k){if(k==='length') return t.push(1); return t[k]}}); for(const x of p){}",
        "let p={}; for(let i=0;i<2000;i++) p=new Proxy(p,{}); typeof p",
        "let p=[]; for(let i=0;i<100000;i++) p=new Proxy(p,{}); Array.isArray(p)",
        "const p=new Proxy({},{get(){for(;;);}}); try{p.a}catch{}",
        "const list=[]; for(;;) list.push(new Proxy({},{}))",
    ] {
        let limits = Limits {
            heap_bytes: 2 << 20,
            instructions: 500_000,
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

    check(&[(
        "const t={}; const p=new Proxy(t,{get:()=>p,ownKeys:()=>['a'],getOwnPropertyDescriptor:()=>({enumerable:true,configurable:true,value:p})}); let e=''; try{JSON.stringify(p)}catch(err){e=err.message} e",
        "cannot convert a circular object to JSON",
    )]);
    check(&[(
        "const h={get:(t,k)=>k==='a'?new Proxy({},h):undefined,ownKeys:()=>['a'],getOwnPropertyDescriptor:()=>({enumerable:true,configurable:true,value:1})}; let e=''; try{JSON.stringify(new Proxy({},h))}catch(err){e=err.message} e",
        "JSON is nested too deeply",
    )]);
    check(&[(
        "const a=[1,2,3]; const p=new Proxy(a,{get(t,k){if(k==='0') t.length=1; return t[k]}}); [...p].join()",
        "1",
    )]);
}
