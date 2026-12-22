use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn promise_all_preserves_order_and_observes_rejections() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("Promise.all([Promise.resolve(1), 2, Promise.resolve(3)]).then(xs=>xs.join())")
            .unwrap(),
        Value::String("1,2,3".into())
    );
    assert_eq!(
        vm.eval("Promise.all([]).then(xs=>xs.length)").unwrap(),
        Value::Number(0.)
    );
    assert_eq!(
        vm.eval("Promise.all([new Promise(()=>{}),Promise.reject('failed')]).catch(e=>e)")
            .unwrap(),
        Value::String("failed".into())
    );
}

#[test]
fn splice_preserves_order_and_returns_removed_items() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const a=[1,4,5];a.splice(1,0,2,3);const b=a.splice(-2,2,6);const i=a.findIndex(v=>v===3);i===2&&a.join()==='1,2,3,6'&&b.join()==='4,5'&&a.splice(0).length===4&&a.length===0").unwrap(),Value::Bool(true));
}

#[test]
fn fixed_digits_round_ties_away_from_zero() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("[(2.5).toFixed(),(-1.25).toFixed(1),(1.125).toFixed(2),(1.875).toFixed(2),(1.005).toFixed(2),(-0).toFixed(2)].join()").unwrap(),Value::String("3,-1.3,1.13,1.88,1.00,0.00".into()));
    assert!(matches!(vm.eval("(0).toFixed(101)"), Err(Error::Script(_))));
}

#[test]
fn padding_uses_utf16_and_limits() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("'7'.padStart(3,'0')+'🙂'.padEnd(5,'ab')").unwrap(),
        Value::String("007🙂aba".into())
    );
    assert!(matches!(
        vm.eval("'x'.padStart(1e10)"),
        Err(Error::HeapLimit)
    ));
}

#[test]
fn sort_is_stable_and_keeps_undefined_last() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const a=[12,21,22,11]; a.sort((x,y)=>x%10-y%10)===a && a.join()==='21,11,12,22' && [2,undefined,10,1].sort().join()==='1,10,2,' && [].sort().length===0").unwrap(),Value::Bool(true));
}

#[test]
fn membership_distinguishes_undefined_and_missing_keys() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const obj={saved:undefined}; 'saved' in obj && !('missing' in obj) && 'sort' in [] && 0 in [0]").unwrap(),Value::Bool(true));
    assert!(matches!(vm.eval("'key' in 1"), Err(Error::Script(_))));
}

#[test]
fn base64_preserves_view_bounds_and_binary_bodies() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("Uint8Array.fromBase64('AQD/Ag==').subarray(1,3).toBase64()")
            .unwrap(),
        Value::String("AP8=".into())
    );
    assert!(matches!(
        vm.eval("Uint8Array.fromBase64('!')"),
        Err(Error::Script(_))
    ));
}

#[test]
fn sparse_literals_preserve_holes_around_spreads() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const a=[,1,,...[2],,undefined,,];a.length===7 && Object.keys(a).join()==='1,3,5' && !(0 in a) && 5 in a").unwrap(),Value::Bool(true));
}

#[test]
fn unsigned_words_share_the_original_buffer() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("const Word=Uint16Array;const a=new Word([65535,65537]);const b=new Uint8Array(a.buffer);a[0]===65535 && a[1]===1 && b[2]===1 && b.length===4").unwrap(),Value::Bool(true));
}

#[test]
fn ordinary_constructors_share_methods() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(vm.eval("function Reader(n){this.n=n} Reader.prototype.read=function(){return this.n};const a=new Reader(7);a instanceof Reader && a.read()===7").unwrap(),Value::Bool(true));
}

#[test]
fn registration_budget_does_not_extend_callbacks() {
    let vm = Sandbox::new(Limits {
        instructions: 1000,
        ..Limits::default()
    })
    .unwrap()
    .with_registration_budget(100_000);
    let code = stardust::Program::compile(
        "function work(){let n=0;while(n<300)n++;}work();definePlugin({work});",
    )
    .unwrap();
    let mut plugin = stardust::Plugin::load(vm, &code).unwrap();
    assert!(matches!(
        plugin.call("work", &[]),
        Err(Error::InstructionLimit)
    ));
}
