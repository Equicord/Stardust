use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn formats_member_counts() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("const f=new Intl.NumberFormat(); [0,-1234,9876543].map(f.format).join('|')")
            .unwrap(),
        Value::String("0|-1,234|9,876,543".into())
    );
}

#[test]
fn formats_utc_dates_and_parts() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    for (code, want) in [
        ("Intl.DateTimeFormat().resolvedOptions().timeZone", "UTC"),
        (
            "new Intl.DateTimeFormat('en-US',{timeZone:'UTC',year:'numeric',month:'2-digit',day:'2-digit'}).formatToParts(new Date(0)).find(p=>p.type==='month').value",
            "01",
        ),
        (
            "new Intl.DateTimeFormat('en-US',{timeZone:'UTC',timeZoneName:'short'}).format(0)",
            "1/1/1970, UTC",
        ),
        (
            "new Intl.DateTimeFormat('en-US',{timeZone:'UTC',hour:'numeric',minute:'2-digit',hour12:false}).format(0)",
            "00:00",
        ),
        (
            "new Intl.DateTimeFormat('en-US',{timeZone:'UTC',weekday:'long',year:'numeric',month:'long',day:'numeric',hour:'numeric',minute:'numeric',hour12:true}).format(0)",
            "Thursday, January 1, 1970 at 12:00 AM",
        ),
    ] {
        assert_eq!(vm.eval(code).unwrap(), Value::String(want.into()), "{code}");
    }
}

#[test]
fn unsupported_formats_fail_explicitly() {
    for code in [
        "Intl.NumberFormat('fr')",
        "Intl.NumberFormat('en',{style:'currency'})",
        "Intl.DateTimeFormat('en-US',{timeZone:'America/New_York'})",
        "Intl.DateTimeFormat('en',{month:'short'})",
        "Intl.DateTimeFormat().format(NaN)",
    ] {
        let mut vm = Sandbox::new(Limits::default()).unwrap();
        assert!(matches!(vm.eval(code), Err(Error::Script(_))), "{code}");
    }
}
