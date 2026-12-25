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
fn object_helpers() {
    check(&[
        (
            "const o={}; [Object.is(NaN,NaN),Object.is(+0,-0),Object.is(-0,-0),Object.is(o,o),Object.is(o,{}),Object.is()].join()",
            "true,false,true,true,false,true",
        ),
        (
            "const a={x:1}; const b={y:2}; Object.defineProperty(b,'h',{value:9,enumerable:false}); Object.assign(a,null,undefined,123,'hi',b,{get z(){return 3}}); JSON.stringify(a)",
            r#"{"0":"h","1":"i","x":1,"y":2,"z":3}"#,
        ),
        (
            "const o=Object.create(null,{a:{value:1,enumerable:true},b:{value:2,enumerable:false},c:{get(){return this.a+this.b},enumerable:true}}); Object.keys(o).join()+':'+o.b+':'+o.c",
            "a,c:2:3",
        ),
        (
            "JSON.stringify(Object.create(null,123))+JSON.stringify(Object.create(null,''))",
            "{}{}",
        ),
        (
            "JSON.stringify(Object.fromEntries([['a',1],['b',2]]))+JSON.stringify(Object.fromEntries(new Map([['x',3]])))",
            r#"{"a":1,"b":2}{"x":3}"#,
        ),
        (
            "['Object.assign(null,{})','Object.assign(1,{})','Object.assign({},\"😀\")','Object.create({})','Object.create(null,null)','Object.create(null,\"a\")','Object.fromEntries([1])'].map(s=>{try{if(s==='Object.assign(null,{})')Object.assign(null,{});else if(s==='Object.assign(1,{})')Object.assign(1,{});else if(s==='Object.assign({},\"😀\")')Object.assign({},'😀');else if(s==='Object.create({})')Object.create({});else if(s==='Object.create(null,null)')Object.create(null,null);else if(s==='Object.create(null,\"a\")')Object.create(null,'a');else Object.fromEntries([1]);return 'ok'}catch(e){return 'caught'}}).join()",
            "caught,caught,caught,caught,caught,caught,caught",
        ),
    ]);
}

#[test]
fn array_and_typed_array_methods() {
    check(&[
        (
            "const a=[10,,30]; JSON.stringify([[...a.keys()],[...a.values()],[...a.entries()]])",
            "[[0,1,2],[10,null,30],[[0,10],[1,null],[2,30]]]",
        ),
        (
            "const a=[1,2,3,4]; const r=a.fill(9,1,-1); JSON.stringify(r)+(r===a)",
            "[1,9,9,4]true",
        ),
        (
            "const a=[1,2,3]; JSON.stringify(a.fill(0,2,1))+JSON.stringify(a.fill(5,-10,NaN))+JSON.stringify(a.fill(7,1,Infinity))",
            "[1,2,3][1,2,3][1,7,7]",
        ),
        (
            "const u=new Uint8Array(4); u.fill(257,1,3); const i=new Int32Array(3); i.fill(-5,0,2); [...u].join()+':'+[...i].join()",
            "0,1,1,0:-5,-5,0",
        ),
        (
            "const f=Object.freeze([1,2]); let e='ok'; try{f.fill(3)}catch(x){e='caught'} e+Object.freeze([]).fill(1).length",
            "caught0",
        ),
        (
            "const b=new ArrayBuffer(8); [ArrayBuffer.isView(new Uint8Array(b)),ArrayBuffer.isView(new Uint16Array(b)),ArrayBuffer.isView(new Uint32Array(b)),ArrayBuffer.isView(new Int32Array(b)),ArrayBuffer.isView(new DataView(b)),ArrayBuffer.isView(b),ArrayBuffer.isView([]),ArrayBuffer.isView(null),ArrayBuffer.isView('a')].join()",
            "true,true,true,true,true,false,false,false,false",
        ),
    ]);
}

#[test]
fn string_and_uri_helpers() {
    check(&[
        (
            "String.fromCharCode(65,66,65536+67,-1,NaN,0xD83D,0xDE00).length+':'+String.fromCharCode(65,0xD83D,0xDE00)",
            "7:A😀",
        ),
        (
            "String.fromCodePoint(65,0x1F600,-0)+'!'+'A😀'.codePointAt(1)+'!'+'A😀'.codePointAt(2)+'!'+'A😀'.codePointAt(9)",
            "A😀\0!128512!56832!undefined",
        ),
        (
            "'AbC'.toLocaleLowerCase()+':'+'AbC'.toLocaleUpperCase('en-US')",
            "abc:ABC",
        ),
        (
            "encodeURIComponent(\"a-_.!~*'()/?:@&=+$,# é😀\")",
            "a-_.!~*'()%2F%3F%3A%40%26%3D%2B%24%2C%23%20%C3%A9%F0%9F%98%80",
        ),
        (
            "encodeURI(\"https://a.b/c?x=1&y=2#é 😀\")",
            "https://a.b/c?x=1&y=2#%C3%A9%20%F0%9F%98%80",
        ),
        (
            "decodeURIComponent(encodeURIComponent(\"a/b?c=é😀%\"))",
            "a/b?c=é😀%",
        ),
        (
            "decodeURI('https://a.b/%2F%3f%23%20%C3%A9%3b')",
            "https://a.b/%2F%3f%23 é%3b",
        ),
        (
            "let n=0; for(const s of ['%','%2','%GG','%C0%AF','%ED%A0%80','%F4%90%80%80']) try{decodeURIComponent(s)}catch(e){n++} n+''",
            "6",
        ),
        (
            "let n=0; try{String.fromCharCode(0xD800)}catch(e){n++} try{String.fromCodePoint(0x110000)}catch(e){n++} try{String.fromCodePoint(1.5)}catch(e){n++} try{String.fromCodePoint(0xD800)}catch(e){n++} try{'a'.toLocaleLowerCase('tr')}catch(e){n++} n+''",
            "5",
        ),
    ]);
}

#[test]
fn parse_float_and_math_and_numbers() {
    check(&[
        (
            "(Number.parseFloat===parseFloat)+':'+[parseFloat('  \\ufeff-3.25e2px'),parseFloat('+Infinity!'),parseFloat('-Infinity'),parseFloat('1.'),parseFloat('.5'),parseFloat('1e'),parseFloat('1e+x'),parseFloat('0x10'),parseFloat('1_000'),parseFloat('.e1'),parseFloat('abc')].join()",
            "true:-325,Infinity,-Infinity,1,0.5,1,1,0,1,NaN,NaN",
        ),
        (
            "Object.is(parseFloat('-0'),-0)+':'+Object.is(parseFloat(-0),0)",
            "true:true",
        ),
        (
            "[Number.isSafeInteger(Number.MAX_SAFE_INTEGER),Number.isSafeInteger(Number.MIN_SAFE_INTEGER),Number.isSafeInteger(Number.MAX_SAFE_INTEGER+1),Number.isSafeInteger(1.5),Number.isSafeInteger('1'),Number.EPSILON>0].join()",
            "true,true,false,false,false,true",
        ),
        (
            "[Math.hypot(3,4),Math.atan2(0,-1)===Math.PI,Math.round(Math.log(Math.E)),Math.log2(8),Math.log10(1000),Math.sign(-5),Object.is(Math.sign(-0),-0),Math.round(Math.exp(0)),Math.round(Math.log1p(0)),Math.round(Math.tan(0)),Math.round(Math.atan(0))].join()",
            "5,true,1,3,3,-1,true,1,0,0,0",
        ),
    ]);

    let mut seen = Vec::new();
    for _ in 0..3 {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let Value::Number(a) = vm.eval("Math.random()").unwrap() else {
            panic!("expected number");
        };
        let Value::Number(b) = vm.eval("Math.random()").unwrap() else {
            panic!("expected number");
        };
        assert!((0.0..1.0).contains(&a) && (0.0..1.0).contains(&b));
        assert_ne!(a, b);
        seen.push(a);
    }
    assert!(seen.windows(2).any(|w| w[0] != w[1]));
}

#[test]
fn match_all_semantics() {
    check(&[
        (
            "const r=/(?<ch>[ab])(\\d)?/g; r.lastIndex=2; const all=[...'😀a1b'.matchAll(r)]; all.map(m=>m[0]+'@'+m.index+':'+m.groups.ch+':'+m[2]+':'+m.input).join('|')+'#'+r.lastIndex",
            "a1@2:a:1:😀a1b|b@4:b:undefined:😀a1b#2",
        ),
        (
            "const r=/a/g; r.lastIndex=-5; const x=[...'aba'.matchAll(r)].length; r.lastIndex=NaN; const y=[...'aba'.matchAll(r)].length; r.lastIndex=99; const z=[...'aba'.matchAll(r)].length; [x,y,z].join()",
            "2,2,0",
        ),
        (
            "const r=/a/gy; r.lastIndex=1; [...'baab'.matchAll(r)].map(m=>m.index).join()+':'+r.lastIndex",
            "1,2:1",
        ),
        (
            "[...'ab'.matchAll(/(?:)/g)].map(m=>m.index).join()+':'+[...'a,b'.matchAll(['a','b'])].length+':'+[...'ab'.matchAll()].length",
            "0,1,2:1:3",
        ),
        (
            "let e='ok'; try{'abc'.matchAll(/a/)}catch(x){e='caught'} e",
            "caught",
        ),
    ]);
}

#[test]
fn hostile_limits_hold() {
    let brief = Limits {
        instructions: 5_000,
        ..Limits::default()
    };
    let small = Limits {
        heap_bytes: 512 << 10,
        ..Limits::default()
    };
    for code in [
        "const a=[]; a.length=100000; a.fill(1)",
        "const a=[]; a.length=100000; [...a.keys()]",
        "const u=new Uint8Array(100000); u.fill(1)",
        "encodeURIComponent('a'.repeat(20000))",
        "decodeURIComponent('%20'.repeat(10000))",
        "parseFloat([' '.repeat(20000)])",
        "'a'.repeat(5000).matchAll(/a/g)",
    ] {
        let result = limited(&format!("try{{{code}}}catch(e){{}}"), brief);
        assert!(
            matches!(result, Err(Error::InstructionLimit | Error::HeapLimit)),
            "{code}: {result:?}"
        );
    }
    for code in [
        "encodeURIComponent('😀'.repeat(80000))",
        "const a=Array.from({length:30000},()=>0x20AC); String.fromCharCode(...a)",
        "const a=Array.from({length:30000},()=>0x1F600); String.fromCodePoint(...a)",
        "const a=Array.from({length:20000},(_,i)=>i); [...a.entries()]",
        "'a'.repeat(10000).matchAll(/a/g)",
    ] {
        let result = limited(&format!("try{{{code}}}catch(e){{}}"), small);
        assert!(
            matches!(result, Err(Error::HeapLimit | Error::InstructionLimit)),
            "{code}: {result:?}"
        );
    }
}
