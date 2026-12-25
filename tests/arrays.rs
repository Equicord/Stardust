use serde_json::json;
use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
use std::time::Duration;

fn check(cases: &[(&str, &str)]) {
    for (code, expected) in cases {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert_eq!(
            vm.eval(code).unwrap(),
            Value::String((*expected).into()),
            "{code}"
        );
    }
}

#[test]
fn array_methods_handle_holes_ranges_and_order() {
    check(&[
        (
            r#"const a=[1,2,3]; a.push(4,5)+':'+a.pop()+':'+a.length+':'+[].pop()+':'+a.push()"#,
            "5:5:4:undefined:4",
        ),
        (
            r#"const a=[]; a[3000]=7; a.push(8); a.length+':'+a.pop()+':'+a.pop()+':'+a.length+':'+(2999 in a)"#,
            "3002:8:7:3000:false",
        ),
        (
            r#"const a=[]; a[3000]=7; const b=a.slice(2999); b.length+':'+(0 in b)+':'+b[1]+':'+a.slice(-1)[0]+':'+a.length"#,
            "2:false:7:7:3001",
        ),
        (
            r#"const a=[1,,3]; const b=a.slice(); (1 in b)+':'+b.length+':'+b.join('-')+':'+b.includes(undefined)"#,
            "false:3:1--3:true",
        ),
        (
            r#"const a=[0,1,2,3,4,5]; const r=a.splice(1,2,'x','y','z'); r.join()+':'+a.join()+':'+a.splice().length+':'+a.splice(-1).join()+':'+a.splice(1,undefined).length+':'+a.splice(NaN,1).join()+':'+a.join()"#,
            "1,2:0,x,y,z,3,4,5:0:5:0:0:x,y,z,3,4",
        ),
        (
            r#"const a=[1,2]; [a.slice(1.9).join(),a.slice(-1,-2).length,a.slice('1').join(),a.slice(0,Infinity).join(),a.slice(-Infinity).join()].join('|')"#,
            "2|0|2|1,2|1,2",
        ),
        (
            r#"[NaN].includes(NaN)+':'+[1,2,3].includes(1,-2)+':'+[1,2,3].includes(3,-1)+':'+[1].includes('1')+':'+[0].includes(-0)"#,
            "true:false:true:false:true",
        ),
        (
            r#"[1,null,undefined,'a',true,[2,[3]]].join('/')+':'+[1,2].join('')+':'+[1,2].join(undefined)+':'+[1,2].join(null)"#,
            "1///a/true/2,3:12:1,2:1null2",
        ),
        (
            r#"[1].concat(2,[3,[4]],'x').length+':'+[].concat([1,,2]).length+':'+(1 in [].concat([1,,2]))"#,
            "5:3:false",
        ),
        (
            r#"[10,9,1,undefined,'b','a',100].sort().join()+':'+['é','z','a'].sort().join('')+':'+['\u{10000}','\u{e000}'].sort()[0].length"#,
            "1,10,100,9,a,b,:azé:2",
        ),
        (
            r#"const a=[]; for(let i=0;i<300;i++) a.push({k:i%7,i}); a.sort((x,y)=>y.k-x.k); let ok=true; for(let i=1;i<300;i++) if(a[i-1].k<a[i].k||(a[i-1].k===a[i].k&&a[i-1].i>a[i].i)) ok=false; ok+':'+a.length"#,
            "true:300",
        ),
        (
            r#"[3,undefined,1].sort((a,b)=>a-b).join()+':'+[2,1].sort(()=>NaN).join()+':'+[1,2,3].sort((a,b)=>b>a).join()"#,
            "1,3,:2,1:1,2,3",
        ),
        (
            r#"const insertItem=1, sortable=2, nextEntry=3; [2,1].sort((a,b)=>a-b).join()"#,
            "1,2",
        ),
    ]);
}

#[test]
fn maps_and_sets_follow_insertion_order() {
    check(&[
        (
            r#"const m=new Map([[NaN,1],[-0,2]]); m.get(NaN)+':'+m.get(0)+':'+m.has(null)+':'+m.size+':'+m.delete(NaN)+':'+m.delete(NaN)+':'+m.size"#,
            "1:2:false:2:true:false:1",
        ),
        (
            r#"const m=new Map([['a',1],['b',2],['c',3]]); let s=''; m.forEach((v,k)=>{s+=k+v; if(k==='a'){m.delete('b');m.set('d',4)}}); s"#,
            "a1c3d4",
        ),
        (
            r#"const m=new Map([['a',1]]); m.set('a',2).set('b',3); let s=''; for(const [k,v] of m) s+=k+v; m.clear(); s+':'+m.size+':'+m.get('a')"#,
            "a2b3:0:undefined",
        ),
        (
            r#"const s=new Set('hello'); let t=''; for(const x of s) t+=x; t+':'+s.size+':'+[...s].length+':'+new Set(s).size+':'+new Set([1,1,'1']).size+':'+Array.from(s).join('')"#,
            "helo:4:4:4:2:helo",
        ),
        (
            r#"const s=new Set([1,2]); let t=''; s.forEach((a,b,c)=>{t+=a+b; t+=c===s}); t"#,
            "2true4true",
        ),
        (
            r#"const m=new Map(new Map([[1,{a:5}]])); m.get(1).a+':'+new Map(null).size+':'+new Set(undefined).size+':'+typeof Map+':'+typeof m"#,
            "5:0:0:function:object",
        ),
        (
            r#"const k={}; const f=()=>1; const m=new Map([[k,1],[f,2]]); m.get(k)+m.get(f)+':'+m.get({})"#,
            "3:undefined",
        ),
    ]);
}

#[test]
fn frozen_arrays_reject_native_changes() {
    for call in [
        "push(1)",
        "pop()",
        "splice(0,1)",
        "sort()",
        "shift()",
        "unshift(1)",
        "reverse()",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert!(matches!(
            vm.eval(&format!("Object.freeze([2,1]).{call}")),
            Err(Error::Script(_))
        ));
    }
}

#[test]
fn native_collections_stay_within_the_limits() {
    let limits = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    for code in [
        "const m=new Map();for(let i=0;;i++)m.set(i,i)",
        "const s=new Set();for(let i=0;;i++)s.add('k'+i)",
        "let a=[1];for(;;)a=a.concat(a)",
        "const a=[];a.length=4000000;a.slice()",
        "const a=['x'.repeat(1000)];for(;;){a.push(a[0]);a.join()}",
    ] {
        let error = Sandbox::new(limits).unwrap().eval(code).unwrap_err();
        assert!(
            matches!(error, Error::HeapLimit | Error::InstructionLimit),
            "{code}: {error:?}"
        );
    }
    let mut vm = Sandbox::new(limits).unwrap();
    vm.eval("const m=new Map();for(let i=0;i<5000;i++){m.set(i,i);m.delete(i)}m.size")
        .unwrap();
}

#[test]
fn map_contents_survive_collection() {
    let program = Program::compile(
        r#"
        const map = new Map();
        const key = {};
        definePlugin({
            fill() { map.set(key, { list: [1, 2] }); map.set("k", { n: 3 }); },
            read() { return map.get(key).list[1] + map.get("k").n; },
            drop() { map.clear(); return map.size; }
        });
    "#,
    )
    .unwrap();
    let mut plugin = Plugin::load(Sandbox::new(Limits::default()).unwrap(), &program).unwrap();
    plugin.call("fill", &[]).unwrap();
    for _ in 0..3 {
        assert_eq!(plugin.call("read", &[]).unwrap(), Value::Number(5.0));
    }
    assert_eq!(plugin.call("drop", &[]).unwrap(), Value::Number(0.0));
}

#[test]
fn state_survives_many_messages_and_garbage_is_reclaimed() {
    let program = Program::compile(
        "let count=0,last;const seen=new Map();definePlugin({gatewayBefore:{E(d){
            count++;const junk=[];for(let i=0;i<200;i++)junk.push({i});
            const old=last;last={count,junk,before:old&&old.count};seen.set(count%7,last);
            return {count,before:last.before,size:seen.size,first:seen.get(count%7).junk[199].i};
        }}})",
    )
    .unwrap();
    let limits = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    let mut plugin = Plugin::load(Sandbox::new(limits).unwrap(), &program).unwrap();
    for count in 1..500 {
        let answer = plugin
            .before("E", &json!({}), Duration::from_secs(1))
            .unwrap()
            .unwrap();
        assert_eq!(answer["count"], json!(count));
        assert_eq!(answer["size"], json!(count.min(7)));
        assert_eq!(answer["first"], json!(199));
    }
}

#[test]
fn array_searches_match_browsers() {
    check(&[
        (
            r#"const a=[1,2,1,NaN,'1']; [a.indexOf(1),a.indexOf(1,1),a.indexOf(1,-3),a.indexOf(1,-99),a.indexOf(1,9),a.indexOf('1'),a.indexOf(NaN),a.indexOf(7),[].indexOf()].join()"#,
            "0,2,2,0,-1,4,-1,-1,-1",
        ),
        (
            r#"const a=[1,2,1,2]; [a.lastIndexOf(1),a.lastIndexOf(2,2),a.lastIndexOf(2,-2),a.lastIndexOf(1,-9),a.lastIndexOf(1,Infinity),a.lastIndexOf(1,undefined),a.lastIndexOf(2,undefined),a.lastIndexOf(1,-4),[].lastIndexOf(1)].join()"#,
            "2,1,1,-1,2,0,-1,0,-1",
        ),
        (
            r#"const a=[,undefined,,]; const b=[]; b[3000]=5; const o={}; [a.indexOf(undefined),a.lastIndexOf(undefined),[,].indexOf(),b.indexOf(5),b.lastIndexOf(5),b.indexOf(undefined),[{},o].indexOf(o)].join()"#,
            "1,1,-1,3000,3000,-1,1",
        ),
        (
            r#"const a=[1,2,3]; [a.at(0),a.at(-1),a.at(1.9),a.at('1'),a.at(),a.at(NaN)].join()+':'+a.at(3)+':'+a.at(-4)"#,
            "1,3,2,2,1,1:undefined:undefined",
        ),
        (
            r#"const seen=[]; const v=[1,2,3,4].findLast((v,i,all)=>{seen.push(i+all.length);return v<3}); v+':'+seen.join()+':'+[1].findLast(v=>v>1)"#,
            "2:7,6,5:undefined",
        ),
    ]);
}

#[test]
fn array_reordering_and_flattening_match_browsers() {
    check(&[
        (
            r#"const a=[1,2,3]; [a.shift(),a.length,a.join(''),a.unshift(8,9),a.join(''),a.unshift(),[].shift()===undefined,[].unshift(1)].join()"#,
            "1,2,23,4,8923,4,true,1",
        ),
        (
            r#"const a=[,1]; const first=a.shift(); const b=[]; b[3000]=5; b.shift(); b.unshift('x'); first+':'+a.length+':'+b.length+':'+b[0]+':'+b[3000]+':'+(1 in b)"#,
            "undefined:1:3001:x:5:false",
        ),
        (
            r#"const a=[1,2,,4]; const b=a.reverse(); (a===b)+':'+b.join('-')+':'+(1 in b)+':'+(2 in b)+':'+[].reverse().length"#,
            "true:4--2-1:false:true:0",
        ),
        (
            r#"const a=[1,[2,[3,[4]]],,[[]]]; [a.flat().length,a.flat(0).length,a.flat(2).length,a.flat(Infinity).join(''),a.flat(NaN).length,a.flat(-1).length,a.flat(undefined).length,a.length].join()"#,
            "4,3,4,1234,3,3,4,4",
        ),
        (
            r#"[1,2].flatMap((v,i)=>[v,[i]]).length+':'+[1,2,3].flatMap(v=>v===2?[]:v).join()+':'+['a b','c'].flatMap(s=>s.split(' ')).join()"#,
            "4:1,3:a,b,c",
        ),
        (
            r#"const a=[]; a.push(a); let caught=false; try{a.flat(3).length}catch(e){caught=true} caught+':'+a.flat(3).length"#,
            "false:1",
        ),
    ]);
}

#[test]
fn array_methods_stay_within_limits() {
    let small = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    let run = |code: &str, limits| Sandbox::new(limits).unwrap().eval(code).unwrap_err();
    let error = run("const a=[];a.push(a);a.flat(Infinity)", Limits::default());
    assert!(matches!(error, Error::StackLimit), "{error:?}");
    let error = run(
        "let a=[];for(let i=0;i<40;i++)a=[a,a];a.flat(Infinity)",
        Limits::default(),
    );
    assert!(matches!(error, Error::InstructionLimit), "{error:?}");
    for code in [
        "let a=[1,1];for(let i=0;i<17;i++)a=[a,a];a.flat(Infinity)",
        "const a=[1];for(;;)a.unshift(...a)",
    ] {
        let error = run(code, small);
        assert!(matches!(error, Error::HeapLimit), "{code}: {error:?}");
    }
}

#[test]
fn array_callbacks_keep_their_behaviour() {
    check(&[
        (
            r#"const a=[1,2]; let n=0; a.forEach(()=>{n++;a.push(0)}); const b=[1,2,3]; const r=b.map(x=>{b.length=1;return x}); n+':'+a.length+':'+r.length+':'+r[2]"#,
            "2:4:3:undefined",
        ),
        (
            r#"const a=[1,2,3]; const r=a.filter(x=>{Object.freeze(a);return x>1}); r.push(4); r.join()+':'+a.length"#,
            "2,3,4:3",
        ),
        (
            r#"let n=0; const r=[1,,3].map(x=>{n++;return x}); const a=[]; a[3000]=7; n+':'+r.length+':'+a.findIndex(x=>x)+':'+a.findLast(x=>x)+':'+a.filter(x=>x).length+':'+a.reduce((p,x)=>x?p+x:p,0)"#,
            "3:3:3000:7:1:7",
        ),
        (
            r#"let s=''; for(const m of ['map','forEach','find','some','sort']) try{[2,1][m](x=>{throw m})}catch(e){s+=e+','} try{[1].map(5)}catch(e){s+=e} try{[].reduce((a,b)=>a)}catch(e){s+=','+e.message} s+','+[].map(5).length"#,
            "map,forEach,find,some,sort,TypeError: not a function,empty reduction,0",
        ),
        (
            r#"const a=[7]; a.map((...r)=>r.length+':'+r[1]+':'+(r[2]===a))[0]+':'+a.reduce((...r)=>r.length+':'+r[2]+':'+(r[3]===a),0)"#,
            "3:0:true:4:0:true",
        ),
        (
            r#"let s=''; const a=[1,2,3]; const f=x=>{s+=x;return x===2}; [a.find(f),a.findIndex(f),a.findLast(f),a.some(f),a.every(f),a.forEach(f),a.reduce((p,x)=>p+x),a.reduce((p,x)=>p+x,undefined)].join('|')+'|'+s"#,
            "2|1|2|true|false||6|NaN|121232121123",
        ),
        (
            r#"const add=(p,x)=>p+x; class A{} let s=''; try{[1].map(A)}catch(e){s='threw'} [1,null].map(String).join('-')+':'+[0,1,'',2].filter(Boolean).join()+':'+['1','2','3'].map(parseInt).join()+':'+[1,2].map(add.bind(null,5)).join()"#,
            "1-null:1,2:1,NaN,NaN:6,7",
        ),
        (
            r#"[1,2].map(x=>[1,2].map(y=>[3,1,2].sort((a,b)=>a-b).reduce((p,q)=>p*10+q,x*y)).join()).join('|')+':'+[1,2].flatMap(x=>[x,[x]]).length"#,
            "1123,2123|2123,4123:4",
        ),
        (
            r#"function f(){ let k=10; const up=()=>{k++}; return [1,2,3].map(x=>{ up(); { let t=x; const g=()=>t; return ()=>g()+k; } }).map(g=>g()).join(); } f()"#,
            "14,15,16",
        ),
        (
            r#"const o={length:2,0:'a',1:'b',map:[].map,filter:[].filter}; o.map(x=>x+x).join()+':'+o.filter(x=>x==='b').join()"#,
            "aa,bb:b",
        ),
    ]);
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    let code = "async function f(){let s=0;for(const p of [1,2,3].map(async x=>{await 0;return x*2}))s+=await p;return s} f()";
    assert_eq!(vm.eval(code).unwrap(), Value::Number(12.0));
}

#[test]
fn sort_keeps_every_item_with_any_comparator() {
    for length in [0, 1, 2, 63, 64, 65, 128, 129, 200, 257] {
        for compare in [
            "(x,y)=>x.k-y.k",
            "()=>-1",
            "()=>1",
            "()=>NaN",
            "()=>'-1'",
            "()=>(n=(n*31+7)%101)-50",
            "(x,y)=>{if(n++<3)a.push({k:0,i:-1});return x.k-y.k}",
        ] {
            let code = format!(
                "let n=1;const a=[];for(let i=0;i<{length};i++)a.push({{k:i*37%11,i}});
                a.sort({compare});const seen=new Set();let ordered=true;
                for(let i=0;i<{length};i++){{seen.add(a[i].i);
                if(i&&(a[i-1].k-a[i].k||a[i-1].i-a[i].i)>0)ordered=false}}
                seen.size+':'+ordered"
            );
            let mut vm = Sandbox::new(Limits::default()).unwrap();
            let Value::String(result) = vm.eval(&code).unwrap() else {
                panic!("{code}");
            };
            assert!(
                result.starts_with(&format!("{length}:")),
                "{code}: {result:?}"
            );
            if compare.contains("x.k-y.k") {
                assert!(result.ends_with(":true"), "{code}: {result:?}");
            }
        }
    }
}

#[test]
fn array_callbacks_stay_within_limits() {
    let limits = Limits {
        instructions: u64::MAX / 4,
        timeout: Duration::from_millis(50),
        ..Limits::default()
    };
    for code in [
        "const a=[];a.length=4000000000;a.forEach(x=>x)",
        "const a=[];a.length=4000000000;a.some(Boolean)",
        "const a=[1,2,3];for(;;)a.map(x=>a.every(y=>y))",
        "const a=[];for(let i=0;i<1000;i++)a.push(i);for(;;)a.sort((x,y)=>y-x)",
    ] {
        let start = std::time::Instant::now();
        let error = Sandbox::new(limits).unwrap().eval(code).unwrap_err();
        assert!(matches!(error, Error::Timeout), "{code}: {error:?}");
        assert!(start.elapsed() < Duration::from_secs(1), "{code}");
    }
    for code in [
        "const a=[];a.length=4000000000;try{a.forEach(x=>x)}catch(e){}",
        "const a=[];a.length=4000000000;try{a.findLast(Boolean)}catch(e){}",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let error = vm.eval(code).unwrap_err();
        assert!(
            matches!(error, Error::InstructionLimit),
            "{code}: {error:?}"
        );
    }
    let small = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    for code in [
        "const a=[];a.length=100000;a.map(x=>x)",
        "const a=[];for(let i=0;i<1000;i++)a.push(i);a.map(x=>a.map(y=>y))",
    ] {
        let error = Sandbox::new(small).unwrap().eval(code).unwrap_err();
        assert!(matches!(error, Error::HeapLimit), "{code}: {error:?}");
    }
    for code in [
        "const f=x=>[x].map(f);f(1)",
        "const f=()=>[2,1].sort(f);f()",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let error = vm.eval(code).unwrap_err();
        assert!(matches!(error, Error::StackLimit), "{code}: {error:?}");
    }
}

#[test]
fn array_callbacks_survive_collection() {
    let program = Program::compile(
        "let kept=[];definePlugin({
            async run(){
                const jobs=[3,1,2].map(async x=>{const o={x};await 0;return [o].map(v=>v.x)[0]});
                const junk=Array.from({length:300},(_,i)=>({i}));
                kept=junk.filter(v=>v.i%100===0).sort((a,b)=>b.i-a.i);
                let sum=0;for(const job of jobs)sum+=await job;
                return sum;
            },
            read(){return kept.reduce((p,v)=>p*1000+v.i,0)}
        })",
    )
    .unwrap();
    let limits = Limits {
        heap_bytes: 1 << 20,
        ..Limits::default()
    };
    let mut plugin = Plugin::load(Sandbox::new(limits).unwrap(), &program).unwrap();
    for _ in 0..200 {
        assert_eq!(plugin.call("run", &[]).unwrap(), Value::Number(6.0));
        assert_eq!(
            plugin.call("read", &[]).unwrap(),
            Value::Number(200100000.0)
        );
    }
}
