use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn views_share_storage_across_calls() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("const bytes=new Uint8Array(8);const data=new DataView(bytes.buffer,1,6);data.setUint32(0,0x12345678);").unwrap();
    assert_eq!(
        vm.eval("bytes[1]===18 && bytes[4]===120 && data.getUint16(1,true)===0x5634")
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval("bytes[2]=255;data.getUint32(0)").unwrap(),
        Value::Number(0x12ff5678 as f64)
    );
    assert_eq!(
        vm.eval("const tail=bytes.subarray(-4);tail[0]=42;bytes[4]+tail.byteOffset")
            .unwrap(),
        Value::Number(46.)
    );
}

#[test]
fn signed_and_unsigned_views_and_overlapping_copies() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const signed=new Int32Array([-1,0]);const unsigned=new Uint32Array(signed.buffer);unsigned[1]=4294967295;unsigned[0]===4294967295 && signed[1]===-1").unwrap(),Value::Bool(true));
    assert_eq!(
        vm.eval("const b=new Uint8Array([1,2,3]);b.set(b.subarray(0,2),1);b[1]===1 && b[2]===2")
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval("new TextDecoder().decode(new TextEncoder().encode('abc').subarray(1))")
            .unwrap(),
        Value::String("bc".into())
    );
}

#[test]
fn ranges_and_allocations_are_bounded() {
    for code in [
        "new DataView(new ArrayBuffer(4),3,2)",
        "new Int32Array(new ArrayBuffer(5))",
        "new DataView(new ArrayBuffer(8),0,2).setUint32(0,1)",
        "new Uint8Array(2).set([1,2],1)",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert!(matches!(vm.eval(code), Err(Error::Script(_))), "{code}");
    }
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(
        vm.eval("new Uint32Array(100000000)"),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn typed_arrays_are_built_from_other_sources() {
    for (code, expected) in [
        (
            "Uint8Array.from([1,'2',300,-1,2.9,,NaN,null,true])",
            "1,2,44,255,2,0,0,0,1",
        ),
        ("Uint8Array.from({length:3,0:7,2:9})", "7,0,9"),
        ("Uint8Array.from({length:2,get 0(){return 4},1:5})", "4,5"),
        ("Uint8Array.from('12\u{1f600}3')", "1,2,0,3"),
        ("Uint8Array.from(new Set([3,1,3]))", "3,1"),
        ("Uint8Array.from(new Map([[1,2]]),e=>e[0]+e[1])", "3"),
        ("Uint8Array.from(new Uint16Array([1,256,515]))", "1,0,3"),
        ("Uint8Array.from(new Uint16Array([1,300]),x=>x/2)", "0,150"),
        (
            "Uint8Array.from('abc',(c,i)=>c.charCodeAt(0)+i)",
            "97,99,101",
        ),
        (
            "Uint8Array.from([1,2],function(x,i){return x*this.k+i},{k:10})",
            "10,21",
        ),
        ("Uint8Array.from([5],(...r)=>r.length)", "2"),
        ("Uint8Array.from({})", ""),
        ("Uint8Array.from([])", ""),
        ("Uint8Array.from({length:-1})", ""),
        ("Uint16Array.from([65537,2])", "1,2"),
        ("Int32Array.from([4294967295,2])", "-1,2"),
        ("Uint32Array.from([-1])", "4294967295"),
        (
            "const a=[1,2,3]; Uint8Array.from(a,x=>{a.length=0;a.push(9,9,9,9);return x})",
            "1,2,3",
        ),
        (
            "const s=new Set([1,2]); Uint8Array.from(s,x=>{s.add(x+10);return x})",
            "1,2",
        ),
        (
            "const v=new Uint8Array([1,2,3]); Uint8Array.from(v,x=>{v[2]=9;return x})",
            "1,2,3",
        ),
        (
            "const a=Object.freeze([1,2]); Uint8Array.from(a,x=>x+1)",
            "2,3",
        ),
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let (setup, call) = code.rsplit_once("; ").unwrap_or(("", code));
        let result = vm.eval(&format!(
            "{setup}; const out={call}; let text=''; for(let i=0;i<out.length;i++) text+=(i?',':'')+out[i]; text"
        ));
        assert!(
            matches!(&result, Ok(Value::String(s)) if s.as_str() == expected),
            "{code}: {result:?}"
        );
    }
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("const a=new Uint8Array([1]);const b=Uint8Array.from(a);a[0]=2;b[0]===1 && b.buffer!==a.buffer")
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn typed_array_sources_and_mappers_are_checked_and_bounded() {
    for code in [
        "Uint8Array.from(null)",
        "Uint8Array.from()",
        "Uint8Array.from([1],5)",
        "Uint8Array.from([1],null)",
        "Uint8Array.from([1n])",
        "Uint8Array.from([1],()=>{throw 1})",
        "const from=Uint8Array.from; from([1])",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        let result = vm.eval(code);
        assert!(
            matches!(result, Err(Error::Script(_))),
            "{code}: {result:?}"
        );
    }
    for (code, heap) in [
        ("Uint8Array.from({length:1e12})", true),
        ("Uint8Array.from([1],()=>{for(;;);})", false),
        ("const s='x'.repeat(100000); Uint8Array.from(s)", true),
        ("const a=[];a.length=200000; Uint8Array.from(a,x=>x)", true),
        (
            "Uint8Array.from([1],()=>{const a=[];for(;;)a.push('x'.repeat(1000)+a.length)})",
            true,
        ),
        ("const a=[];for(;;)a.push(Uint32Array.from([1,2,3]))", true),
    ] {
        let mut vm = Sandbox::new(Limits {
            heap_bytes: 1 << 20,
            ..Limits::default()
        })
        .unwrap();
        let result = vm.eval(code);
        assert!(
            matches!(
                (&result, heap),
                (Err(Error::HeapLimit), true) | (Err(Error::InstructionLimit), false)
            ),
            "{code}: {result:?}"
        );
    }
}
