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
