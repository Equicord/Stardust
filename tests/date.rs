use stardust::{Error, Limits, Sandbox, Value};

#[test]
fn dates_round_trip_across_offsets_and_epochs() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("Date.UTC(1970, 0, 1) === Date.parse('1970-01-01T00:00Z')")
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        vm.eval("Date.parse('1970-01-01T05:30:00+05:30')").unwrap(),
        Value::Number(0.0)
    );
    assert_eq!(
        vm.eval("new Date(-1).toISOString()").unwrap(),
        Value::String("1969-12-31T23:59:59.999Z".into())
    );
    assert_eq!(
        vm.eval("new Date('2000-02-29').getUTCDate()").unwrap(),
        Value::Number(29.0)
    );
    assert_eq!(
        vm.eval("new Date(2024,1,30).toISOString()").unwrap(),
        Value::String("2024-03-01T00:00:00.000Z".into())
    );
    assert_eq!(
        vm.eval("new Date(2024,-1,1).getFullYear()").unwrap(),
        Value::Number(2023.0)
    );
    assert_eq!(
        vm.eval("new Date('2000-01-01T00:00:00.123456Z').getMilliseconds()")
            .unwrap(),
        Value::Number(123.0)
    );
    assert!(matches!(vm.eval("Date.now()").unwrap(),Value::Number(n) if n>0.0));
}

#[test]
fn invalid_dates_preserve_nan() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert!(matches!(vm.eval("Date.parse('not a date')").unwrap(),Value::Number(n) if n.is_nan()));
    assert!(
        matches!(vm.eval("new Date(Infinity).getTime()").unwrap(),Value::Number(n) if n.is_nan())
    );
    assert_eq!(vm.eval("new Date(NaN).toJSON()").unwrap(), Value::Null);
    assert!(matches!(
        vm.eval("new Date(NaN).toISOString()"),
        Err(Error::Script(_))
    ));
}

#[test]
fn dates_beyond_four_digit_years_format() {
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    assert_eq!(
        vm.eval("new Date(8.64e15).toISOString()").unwrap(),
        Value::String("+275760-09-13T00:00:00.000Z".into())
    );
    assert_eq!(
        vm.eval("new Date(-8.64e15).toISOString()").unwrap(),
        Value::String("-271821-04-20T00:00:00.000Z".into())
    );
    assert_eq!(
        vm.eval("new Date(1e15).getUTCFullYear()").unwrap(),
        Value::Number(33658.0)
    );
}
