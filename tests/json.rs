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

fn limited(code: &str, limits: Limits) -> Result<Value, Error> {
    Sandbox::new(limits).unwrap().eval(code)
}

#[test]
fn stringify_drops_what_json_cannot_hold() {
    check(&[
        (
            "JSON.stringify({a:1,f(){},u:undefined,n:NaN,i:-Infinity,l:[()=>1,undefined,NaN,,-0],s:'a\"\\n\\u0001é'})",
            r#"{"a":1,"n":null,"i":null,"l":[null,null,null,null,0],"s":"a\"\n\u0001é"}"#,
        ),
        (
            "typeof JSON.stringify(()=>1)+typeof JSON.stringify(undefined)+typeof JSON.stringify({a:1},()=>undefined)+JSON.stringify(null)",
            "undefinedundefinedundefinednull",
        ),
        (
            "JSON.stringify([1e21,1e-7,0.1,123456789012345680000,5e-324,9007199254740991])",
            "[1e+21,1e-7,0.1,123456789012345680000,5e-324,9007199254740991]",
        ),
        (
            "JSON.stringify([new Map([[1,2]]),new Set([1]),/x/g,new WeakMap(),Promise.resolve(1),new Uint8Array([1,2]),new URLSearchParams('a=1')])",
            r#"[{},{},{},{},{},{"0":1,"1":2},{}]"#,
        ),
        (
            "JSON.stringify({b:1,2:1,a:{},1:[]},null,1)",
            "{\n \"1\": [],\n \"2\": 1,\n \"b\": 1,\n \"a\": {}\n}",
        ),
        (
            "let e=''; try{JSON.stringify({a:1n})}catch(x){e=x.message} e",
            "cannot convert BigInt to JSON",
        ),
    ]);
}

#[test]
fn stringify_calls_plugin_code() {
    check(&[
        (
            "JSON.stringify([new Date(5),new Date(NaN),new URL('https://a.b/c')])",
            r#"["1970-01-01T00:00:00.005Z",null,"https://a.b/c"]"#,
        ),
        (
            "class A{constructor(){this.x=1} toJSON(k){return {k,x:this.x}}} JSON.stringify({l:[new A()],o:{toJSON(k){return k}},n:{toJSON:1}})",
            r#"{"l":[{"k":"0","x":1}],"o":"o","n":{"toJSON":1}}"#,
        ),
        (
            "JSON.stringify({get a(){return this.b+1},b:2,get d(){return new Date(1)}})",
            r#"{"a":3,"b":2,"d":"1970-01-01T00:00:00.001Z"}"#,
        ),
        (
            "const f=()=>1; f.toJSON=()=>'fn'; const a=[1]; a.toJSON=()=>7; JSON.stringify([f,a])",
            r#"["fn",7]"#,
        ),
        (
            "JSON.stringify({a:1,b:[1,{c:2}],d:2},function(k,v){return k==='d' ? undefined : k==='c' ? Object.keys(this).join() : v})",
            r#"{"a":1,"b":[1,{"c":"c"}]}"#,
        ),
        (
            "JSON.stringify({1:1,b:{a:2,1:3},c:[{1:2}]},['c',1,'b','c'])",
            r#"{"c":[{"1":2}],"1":1,"b":{"1":3}}"#,
        ),
        (
            "const o={a:1,b:[1,2,{c:3}],c:{},d:[]}; const all=[2,'  ','abcdefghijklmno',20,0,-1,'',null,NaN].map(n=>JSON.stringify(o,null,n)===JSON.stringify(o,(k,v)=>v,n)); all.join()+JSON.stringify([1],null,20).length+JSON.stringify([1],(k,v)=>v,'  ')",
            "true,true,true,true,true,true,true,true,true15[\n  1\n]",
        ),
    ]);
}

#[test]
fn parse_revives_and_reports_errors() {
    check(&[
        (
            "JSON.stringify(JSON.parse('{\"a\":[1,2,{\"b\":3}],\"c\":4}',(k,v)=>k==='c'||k==='0' ? undefined : typeof v==='number' ? v+1 : v))",
            r#"{"a":[null,3,{"b":4}]}"#,
        ),
        (
            "const l=[]; JSON.parse('{\"a\":[1,{\"b\":2}],\"c\":null}',function(k,v){l.push(k+':'+Object.keys(this).join('')); return v}); l.join()",
            "0:01,b:b,1:01,a:ac,c:ac,:",
        ),
        (
            "['{','','01','[1,]','{\"a\":1} x','nul'].map(t=>{try{JSON.parse(t)}catch(e){return 'caught'}}).join()",
            "caught,caught,caught,caught,caught,caught",
        ),
        (
            "let e=0; for(const v of [undefined,{},()=>1,/x/]) try{JSON.parse(v)}catch(x){e++} e+':'+JSON.parse(null)+JSON.parse([1])",
            "4:null1",
        ),
        (
            "JSON.stringify(JSON.parse('[9.109e-31,1.602176634e-19,123456789012345678901,2.2250738585072011e-308]'))",
            "[9.109e-31,1.602176634e-19,123456789012345680000,2.225073858507201e-308]",
        ),
    ]);
}

#[test]
fn cycles_and_depth_can_be_caught() {
    let circular = "cannot convert a circular object to JSON";
    let deep = "JSON is nested too deeply";
    check(&[
        (
            "const o={}; o.o=[o]; let e; try{JSON.stringify(o)}catch(x){e=x.message} e",
            circular,
        ),
        (
            "const o={}; o.o=[o]; let e; try{JSON.stringify(o,(k,v)=>v)}catch(x){e=x.message} e",
            circular,
        ),
        (
            "const big='x'.repeat(1<<16), o={big}; o.o={a:{o}}; let e; try{JSON.stringify(o)}catch(x){e=x.message} e",
            circular,
        ),
        (
            "let o=1; for(let i=0;i<70;i++)o=[o]; let e; try{JSON.stringify(o)}catch(x){e=x.message} e",
            deep,
        ),
        (
            "const f=()=>({get a(){return f()}}); let e; try{JSON.stringify(f())}catch(x){e=x.message} e",
            deep,
        ),
        (
            "let e; try{JSON.stringify(1,()=>[1])}catch(x){e=x.message} e",
            deep,
        ),
        (
            "let e; try{JSON.parse('['.repeat(70)+']'.repeat(70))}catch(x){e=x.message} e",
            deep,
        ),
        (
            "let e; try{JSON.parse('[[1]]',function(k,v){if(k==='0')this[0]=[1],this[1]=[[1]]; return v})}catch(x){e=x} typeof e",
            "undefined",
        ),
        (
            "const o={a:1}; JSON.stringify([o,o,{o}])",
            r#"[{"a":1},{"a":1},{"o":{"a":1}}]"#,
        ),
    ]);
}

#[test]
fn callbacks_can_change_what_is_walked() {
    check(&[
        (
            "const o=[1,2,3]; JSON.stringify(o,(k,v)=>{if(k==='0')o.length=1; return v})",
            "[1,null,null]",
        ),
        (
            "const o={a:1,b:2}; JSON.stringify(o,(k,v)=>{if(k==='a'){o.b=undefined;o.c=3} return v})",
            r#"{"a":1}"#,
        ),
        (
            "const o={get a(){o.z=[JSON.stringify({y:1},(k,v)=>v)]; return 1}}; JSON.stringify(o)",
            r#"{"a":1}"#,
        ),
        (
            "JSON.stringify(JSON.parse('{\"a\":1,\"b\":{\"c\":1}}',function(k,v){if(k==='a')this.b=[5]; return v}))",
            r#"{"a":1,"b":[5]}"#,
        ),
        (
            "let e; try{JSON.parse('[1,2]',function(k,v){if(k==='0')this[1]=globalThis; return k==='1' ? v : undefined})}catch(x){e='caught'} e+typeof JSON+typeof Object",
            "caughtobjectfunction",
        ),
        (
            "let e=''; for(const o of [globalThis,JSON,/x/,new URL('https://a.b')]) try{JSON.removeField(o,'parse')}catch(x){e+='1'} e+typeof JSON.parse",
            "11function",
        ),
        (
            "let e; try{JSON.stringify({a:{}},()=>{throw 'mine'})}catch(x){e=x} e",
            "mine",
        ),
    ]);
}

#[test]
fn limits_hold() {
    let small = Limits {
        heap_bytes: 2 << 20,
        ..Limits::default()
    };
    let brief = Limits {
        instructions: 20_000,
        ..Limits::default()
    };
    let list = "const a=[]; for(let i=0;i<1000;i++)a.push(i); ";
    for call in [
        "JSON.stringify(a,(k,v)=>v)",
        "JSON.stringify({get a(){return a}})",
        "JSON.parse(JSON.stringify(a),(k,v)=>v)",
        "JSON.stringify(1,()=>{for(;;);})",
        "JSON.stringify({toJSON(){for(;;);}})",
    ] {
        let result = limited(&format!("{list}try{{{call}}}catch(e){{}}"), brief);
        assert!(
            matches!(result, Err(Error::InstructionLimit)),
            "{call}: {result:?}"
        );
    }
    for call in [
        "JSON.stringify(Array.from({length:9000},()=>'\\u0001'.repeat(50)))",
        "let o=[1,2,3,4]; for(let i=0;i<8;i++)o=[o,o,o,o]; JSON.stringify(o,null,'          ')",
        "const s='x'.repeat(100000); JSON.stringify(1,(k,v)=>k ? s : [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21])",
        "JSON.parse('['+'[],'.repeat(20000)+'1]')",
    ] {
        let result = limited(&format!("try{{{call}}}catch(e){{}}"), small);
        assert!(
            matches!(result, Err(Error::HeapLimit)),
            "{call}: {result:?}"
        );
    }
}

#[test]
fn keys_keep_their_order() {
    check(&[
        (
            "const o=JSON.parse('{\"b\":1,\"10\":1,\"a\":2,\"2\":1,\"b\":3,\"01\":1}'); Object.keys(o).join()+JSON.stringify(o)",
            r#"2,10,b,a,01{"2":1,"10":1,"b":3,"a":2,"01":1}"#,
        ),
        (
            "const o={}; for(let i=30;i>0;i--)o['k'+i]=i; Object.keys(JSON.parse(JSON.stringify(o))).join()===Object.keys(o).join() ? 'same' : 'differs'",
            "same",
        ),
    ]);
}

#[test]
fn keys_keep_their_order_across_the_host_boundary() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.register_json("host.echo", |args| {
        assert_eq!(
            args[0].to_string(),
            r#"{"1":0,"3":0,"b":1,"a":{"d":1,"c":2}}"#
        );
        Ok(serde_json::from_str(r#"{"z":1,"y":{"n":1,"m":2},"4":1}"#).unwrap())
    })
    .unwrap();
    assert_eq!(
        vm.eval("const r=host.echo({b:1,3:0,a:{d:1,c:2},1:0}); Object.keys(r).join()+Object.keys(r.y).join()")
            .unwrap(),
        Value::String("4,z,yn,m".into())
    );
    for value in ["{f(){}}", "new Date(0)", "new Map()", "1n"] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        vm.register_json("host.fail", |_| Ok(serde_json::Value::Null))
            .unwrap();
        let result = vm.eval(&format!("host.fail({value})"));
        assert!(
            matches!(result, Err(Error::Script(_))),
            "{value}: {result:?}"
        );
    }
}
