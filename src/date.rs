use super::{Error, Heap, Kind, Value};
use time::{Date, Month, OffsetDateTime, format_description::well_known::Rfc3339};

fn now() -> f64 {
    OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as f64
}

fn parse(input: &str) -> f64 {
    if input.len() > 64 {
        return f64::NAN;
    }
    let mut text = input.trim().to_owned();
    match text.len() {
        4 => text.push_str("-01-01T00:00:00Z"),
        7 => text.push_str("-01T00:00:00Z"),
        10 => text.push_str("T00:00:00Z"),
        16 => text.push_str(":00Z"),
        _ if matches!(text.as_bytes().get(16), Some(b'Z' | b'z' | b'+' | b'-'))
            && text.is_char_boundary(16) =>
        {
            text.insert_str(16, ":00")
        }
        _ => {}
    }
    if text.len() >= 19
        && !text.as_bytes()[19..]
            .iter()
            .any(|c| matches!(c, b'+' | b'-' | b'Z' | b'z'))
    {
        text.push('Z');
    }
    OffsetDateTime::parse(&text, &Rfc3339).map_or(f64::NAN, |date| {
        date.unix_timestamp_nanos().div_euclid(1_000_000) as f64
    })
}

fn components(args: &[Value]) -> f64 {
    if args.is_empty() {
        return f64::NAN;
    }
    let mut parts = [0i64, 0, 1, 0, 0, 0, 0];
    for (part, arg) in parts.iter_mut().zip(args) {
        let Value::Number(n) = arg else {
            return f64::NAN;
        };
        if !n.is_finite() || n.abs() > 8.64e15 {
            return f64::NAN;
        }
        *part = n.trunc() as i64;
    }
    let [mut year, month, day, hour, minute, second, ms] = parts;
    if (0..=99).contains(&year) {
        year += 1900;
    }
    let Ok(year) = i32::try_from(year + month.div_euclid(12)) else {
        return f64::NAN;
    };
    let Ok(month) = Month::try_from((month.rem_euclid(12) + 1) as u8) else {
        return f64::NAN;
    };
    let Ok(date) = Date::from_calendar_date(year, month, 1) else {
        return f64::NAN;
    };
    let offset = (((((day - 1) as i128 * 24 + hour as i128) * 60 + minute as i128) * 60
        + second as i128)
        * 1000)
        + ms as i128;
    let result = date.midnight().assume_utc().unix_timestamp_nanos() / 1_000_000 + offset;
    if result.abs() > 8_640_000_000_000_000 {
        return f64::NAN;
    }
    result as f64
}

impl Heap {
    pub(super) fn date_prototype(&mut self) -> Result<Value, Error> {
        let prototype = self.alloc(Kind::Object)?;
        for method in [
            "getTime",
            "valueOf",
            "toISOString",
            "toJSON",
            "getTimezoneOffset",
            "getFullYear",
            "getMonth",
            "getDate",
            "getDay",
            "getHours",
            "getMinutes",
            "getSeconds",
            "getMilliseconds",
            "getUTCFullYear",
            "getUTCMonth",
            "getUTCDate",
            "getUTCDay",
            "getUTCHours",
            "getUTCMinutes",
            "getUTCSeconds",
            "getUTCMilliseconds",
        ] {
            let id = self.alloc(Kind::DateMethod(method))?;
            self.put(prototype, method, Value::Ref(id), false)?;
        }
        Ok(Value::Ref(prototype))
    }

    pub(super) fn date(&mut self, args: &[Value]) -> Result<Value, Error> {
        let millis = match args {
            [] => now(),
            [Value::Null] => 0.0,
            [Value::Bool(value)] => u8::from(*value) as f64,
            [Value::Number(n)] if n.abs() <= 8.64e15 => n.trunc(),
            [Value::Undefined | Value::Number(_)] => f64::NAN,
            [Value::String(text)] => parse(text),
            [Value::Ref(id)] if let Kind::DateValue(ts) = self.node(*id)?.kind => ts,
            [_] => return Err(Error::Script("invalid date argument".into())),
            _ => components(args),
        };
        Ok(Value::Ref(self.alloc(Kind::DateValue(millis))?))
    }

    pub(super) fn date_method(
        &mut self,
        method: &str,
        receiver: &Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        match method {
            "now" => return Ok(Value::Number(now())),
            "parse" => {
                return Ok(Value::Number(match args.first() {
                    Some(Value::String(text)) => parse(text),
                    _ => f64::NAN,
                }));
            }
            "UTC" => return Ok(Value::Number(components(args))),
            _ => {}
        }
        let Value::Ref(id) = receiver else {
            return Err(Error::Script("expected a Date".into()));
        };
        let Kind::DateValue(millis) = self.node(*id)?.kind else {
            return Err(Error::Script("expected a Date".into()));
        };
        if matches!(method, "valueOf" | "getTime") {
            return Ok(Value::Number(millis));
        }
        if millis.is_nan() {
            return match method {
                "toISOString" => Err(Error::Script("invalid time value".into())),
                "toJSON" => Ok(Value::Null),
                _ => Ok(Value::Number(f64::NAN)),
            };
        }
        let date = OffsetDateTime::from_unix_timestamp_nanos(millis as i128 * 1_000_000)
            .map_err(|_| Error::Unsupported("date outside supported calendar range".into()))?;
        if matches!(method, "toISOString" | "toJSON") {
            let year = date.year();
            let year = if (0..=9999).contains(&year) {
                format!("{year:04}")
            } else {
                format!("{year:+07}")
            };
            return Ok(Value::String(
                format!(
                    "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
                    date.month() as u8,
                    date.day(),
                    date.hour(),
                    date.minute(),
                    date.second(),
                    date.millisecond()
                )
                .into(),
            ));
        }
        let field = method
            .strip_prefix("getUTC")
            .or_else(|| method.strip_prefix("get"));
        Ok(Value::Number(match field {
            Some("FullYear") => date.year() as f64,
            Some("Month") => date.month() as u8 as f64 - 1.0,
            Some("Date") => date.day() as f64,
            Some("Day") => date.weekday().number_days_from_sunday() as f64,
            Some("Hours") => date.hour() as f64,
            Some("Minutes") => date.minute() as f64,
            Some("Seconds") => date.second() as f64,
            Some("Milliseconds") => date.millisecond() as f64,
            Some("TimezoneOffset") => 0.0,
            _ => return Err(Error::Unsupported(method.into())),
        }))
    }
}
