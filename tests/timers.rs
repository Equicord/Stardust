use stardust::{Error, Limits, Plugin, Program, Sandbox, Value};
use std::time::Duration;

const BUDGET: Duration = Duration::from_secs(1);

#[test]
fn nested_timeouts_clamp_after_five_levels() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("function f(){setTimeout(f,0)} setTimeout(f,0)")
        .unwrap();
    let now = vm.next_timer().unwrap();
    for _ in 0..5 {
        assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 1);
    }
    assert_eq!(vm.next_timer(), Some(now + Duration::from_millis(4)));
    assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 0);
}

#[test]
fn each_callback_gets_fresh_fuel() {
    let mut vm = Sandbox::new(Limits {
        instructions: 10_000,
        ..Limits::default()
    })
    .unwrap();
    vm.eval("let n=0; for(let i=0;i<32;i++)setTimeout(()=>{for(let j=0;j<100;j++)n++},0)")
        .unwrap();
    let now = vm.next_timer().unwrap() + BUDGET;
    assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 32);
    assert_eq!(vm.eval("n").unwrap(), Value::Number(3200.));
}

fn plugin(code: &str) -> Plugin {
    Plugin::load(
        Sandbox::new(Limits::default()).unwrap(),
        &Program::compile(code).unwrap(),
    )
    .unwrap()
}

#[test]
fn callbacks_capture_state_and_keep_arguments_alive() {
    let mut plugin = plugin(
        r#"
        let count=0;
        function schedule(){
            const add = n=>{count+=n};
            setTimeout((data,fn)=>{fn(data.n);setTimeout(fn,0,2)},5,{n:40},add);
        }
        schedule();
        definePlugin({count(){return count}});
    "#,
    );
    let due = plugin.next_timer().unwrap();
    assert_eq!(
        plugin
            .poll_timers(due - Duration::from_millis(1), BUDGET)
            .unwrap(),
        0
    );
    assert_eq!(plugin.poll_timers(due, BUDGET).unwrap(), 1);
    assert_eq!(plugin.call("count", &[]).unwrap(), Value::Number(40.));
    assert_eq!(plugin.poll_timers(due, BUDGET).unwrap(), 1);
    assert_eq!(plugin.call("count", &[]).unwrap(), Value::Number(42.));
    assert!(plugin.next_timer().is_none());
}

#[test]
fn intervals_skip_missed_ticks_and_can_cancel_themselves() {
    let mut plugin = plugin(
        r#"
        let n=0;
        const id=setInterval(()=>{n++; if(n===2)clearTimeout(id)},0);
        const later=setTimeout(()=>{n=50},100);
        clearInterval(later);
        definePlugin({count(){return n}});
    "#,
    );
    let now = plugin.next_timer().unwrap() + Duration::from_secs(5);
    assert_eq!(plugin.poll_timers(now, BUDGET).unwrap(), 1);
    assert_eq!(
        plugin.next_timer().unwrap(),
        now + Duration::from_millis(10)
    );
    assert_eq!(plugin.poll_timers(now, BUDGET).unwrap(), 0);
    assert_eq!(
        plugin
            .poll_timers(now + Duration::from_millis(10), BUDGET)
            .unwrap(),
        1
    );
    assert_eq!(plugin.call("count", &[]).unwrap(), Value::Number(2.));
    assert!(plugin.next_timer().is_none());
}

#[test]
fn timer_order_and_cancellation_within_a_batch() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("let text='';setTimeout(()=>{text+='a';clearTimeout(id)},0);const id=setTimeout(()=>text+='b',0);setTimeout(()=>text+='c',0)").unwrap();
    let now = vm.next_timer().unwrap() + BUDGET;
    assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 2);
    assert_eq!(vm.eval("text").unwrap(), Value::String("ac".into()));
}

#[test]
fn timer_batches_and_callback_execution_are_bounded() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("for(let i=0;i<70;i++)setTimeout(()=>{},0)")
        .unwrap();
    let now = vm.next_timer().unwrap() + BUDGET;
    assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 64);
    assert_eq!(vm.poll_timers(now, BUDGET).unwrap(), 6);
    let mut vm = Sandbox::new(Limits {
        instructions: 1000,
        ..Limits::default()
    })
    .unwrap();
    vm.eval("setTimeout(()=>{for(;;);},0)").unwrap();
    let now = vm.next_timer().unwrap();
    assert!(matches!(
        vm.poll_timers(now, BUDGET),
        Err(Error::InstructionLimit)
    ));
    assert!(matches!(vm.poll_timers(now, BUDGET), Err(Error::Closed)));
}

#[test]
fn timers_settle_pending_jobs() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    vm.eval("let result=0;new Promise(resolve=>setTimeout(resolve,5,42)).then(v=>result=v);0")
        .unwrap();
    let now = vm.next_timer().unwrap();
    vm.poll_timers(now, BUDGET).unwrap();
    assert_eq!(vm.eval("result").unwrap(), Value::Number(42.));
}

#[test]
fn event_keys_do_not_run_getters() {
    let p = plugin("definePlugin({gatewayBefore:{READY(){},'*'(){},get OTHER(){throw 1}}})");
    assert_eq!(
        p.event_names("gatewayBefore").unwrap(),
        ["READY", "*", "OTHER"]
    );
    assert!(p.event_names("gateway").unwrap().is_empty());
    assert!(p.event_names("other").is_err());
}
