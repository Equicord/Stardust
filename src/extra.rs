use super::{
    Array, Error, Heap, ITEM_BYTES, Kind, Native, Value,
    arrays::{dense, position, receiver},
    collections::spend,
    properties::same,
};
use std::cell::Cell;
use std::fmt::Write;
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;

const NATIVES: &[(&str, &str, Native)] = &[
    ("Object", "is", is),
    ("ArrayBuffer", "isView", is_view),
    ("String", "fromCharCode", from_char_code),
    ("String", "fromCodePoint", from_code_point),
    ("String.prototype", "matchAll", match_all),
    ("Number", "isSafeInteger", is_safe_integer),
    ("globalThis", "encodeURI", encode_uri),
    ("globalThis", "encodeURIComponent", encode_component),
    ("globalThis", "decodeURI", decode_uri),
    ("globalThis", "decodeURIComponent", decode_component),
    ("Math", "random", random),
    ("Math", "hypot", hypot),
    ("Math", "atan2", atan2),
    ("Math", "tan", |_, _, args, _| math(args, f64::tan)),
    ("Math", "atan", |_, _, args, _| math(args, f64::atan)),
    ("Math", "exp", |_, _, args, _| math(args, f64::exp)),
    ("Math", "log", |_, _, args, _| math(args, f64::ln)),
    ("Math", "log2", |_, _, args, _| math(args, f64::log2)),
    ("Math", "log10", |_, _, args, _| math(args, f64::log10)),
    ("Math", "log1p", |_, _, args, _| math(args, f64::ln_1p)),
    ("Math", "sign", |_, _, args, _| {
        math(args, |n| if n == 0. { n } else { n.signum() })
    }),
];

const CONSTANTS: &[(&str, &str, f64)] = &[
    ("Math", "PI", std::f64::consts::PI),
    ("Math", "E", std::f64::consts::E),
    ("Number", "EPSILON", f64::EPSILON),
    ("Number", "MAX_SAFE_INTEGER", 9007199254740991.),
    ("Number", "MIN_SAFE_INTEGER", -9007199254740991.),
];

pub(super) const ARRAY: &[(&str, Native)] = &[
    ("entries", entries),
    ("keys", keys),
    ("values", values),
    ("fill", fill),
];

const UNRESERVED: &str = "-_.!~*'()";
const RESERVED: &str = ";/?:@&=+$,#";

impl Heap {
    pub(super) fn extra(&mut self) -> Result<(), Error> {
        for (owner, name, native) in NATIVES {
            let func = self.alloc(Kind::Native(*native, None))?;
            self.install_global(owner, name, Value::Ref(func))?;
        }
        let float = self.alloc(Kind::Native(parse_float, None))?;
        self.install_global("globalThis", "parseFloat", Value::Ref(float))?;
        self.install_global("Number", "parseFloat", Value::Ref(float))?;
        for (owner, name, value) in CONSTANTS {
            self.install_global(owner, name, Value::Number(*value))?;
        }
        Ok(())
    }

    fn install_global(&mut self, owner: &str, name: &str, value: Value) -> Result<(), Error> {
        let mut target = Value::Ref(0);
        for part in owner.split('.') {
            target = self.get(&target, part)?;
        }
        let Value::Ref(id) = target else {
            return Err(Error::InvalidBytecode);
        };
        self.put(id, name, value, false)
    }
}

fn catchable(err: Error) -> Error {
    match err {
        Error::Unsupported(text) => Error::Script(text),
        err => err,
    }
}

fn number(value: Option<&Value>) -> Result<f64, Error> {
    value.map_or(Ok(f64::NAN), Value::number).map_err(catchable)
}

fn text(heap: &Heap, args: &[Value], fuel: &mut Range<u64>) -> Result<String, Error> {
    let value = args.first().unwrap_or(&Value::Undefined);
    if let Value::String(s) = value {
        spend(fuel, s.len())?;
    }
    let out = heap.string_value(value, fuel).map_err(catchable)?;
    if !matches!(value, Value::String(_)) {
        spend(fuel, out.len())?;
    }
    Ok(out)
}

fn math(args: &[Value], f: fn(f64) -> f64) -> Result<Value, Error> {
    Ok(Value::Number(f(number(args.first())?)))
}

fn atan2(_: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    Ok(Value::Number(
        number(args.first())?.atan2(number(args.get(1))?),
    ))
}

fn hypot(_: &mut Heap, _: &Value, args: &[Value], fuel: &mut Range<u64>) -> Result<Value, Error> {
    spend(fuel, args.len())?;
    let mut result = 0f64;
    for value in args {
        result = result.hypot(number(Some(value))?);
    }
    Ok(Value::Number(result))
}

fn random(_: &mut Heap, _: &Value, _: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    thread_local! {
        static STATE: Cell<u64> = Cell::new(RandomState::new().hash_one(0));
    }
    let state = STATE.get().wrapping_add(0x9e3779b97f4a7c15);
    STATE.set(state);
    let mut bits = (state ^ (state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
    bits ^= bits >> 31;
    Ok(Value::Number((bits >> 11) as f64 / (1u64 << 53) as f64))
}

fn is(_: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Undefined);
    Ok(Value::Bool(same(arg(0), arg(1))))
}

fn is_view(heap: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    Ok(Value::Bool(match args.first() {
        Some(Value::Ref(id)) => matches!(heap.node(*id)?.kind, Kind::View(_)),
        _ => false,
    }))
}

fn is_safe_integer(
    _: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    Ok(Value::Bool(
        matches!(args.first(), Some(Value::Number(n)) if n.fract() == 0. && n.abs() <= 9007199254740991.),
    ))
}

fn from_char_code(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    spend(fuel, args.len())?;
    if args.len().saturating_mul(2) > heap.remaining {
        return Err(Error::HeapLimit);
    }
    let units = args
        .iter()
        .map(|value| Ok((number(Some(value))?.trunc() % 65536.) as i32 as u16))
        .collect::<Result<Vec<_>, Error>>()?;
    let mut text = String::new();
    for ch in char::decode_utf16(units) {
        let ch = ch.map_err(|_| Error::Script("unpaired surrogate".into()))?;
        if text.len() + ch.len_utf8() > heap.remaining {
            return Err(Error::HeapLimit);
        }
        text.push(ch);
    }
    Ok(Value::String(text.into()))
}

fn from_code_point(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    spend(fuel, args.len())?;
    let mut text = String::new();
    for value in args {
        let point = number(Some(value))?;
        if point.fract() != 0. || !(0. ..=1114111.).contains(&point) {
            return Err(Error::Script("invalid code point".into()));
        }
        let ch = char::from_u32(point as u32)
            .ok_or_else(|| Error::Script("unpaired surrogate".into()))?;
        if text.len() + ch.len_utf8() > heap.remaining {
            return Err(Error::HeapLimit);
        }
        text.push(ch);
    }
    Ok(Value::String(text.into()))
}

fn parse_float(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    if let Some(Value::Number(n)) = args.first() {
        return Ok(Value::Number(if *n == 0. { 0. } else { *n }));
    }
    let input = text(heap, args, fuel)?;
    let input = input.trim_start_matches(super::strings::whitespace);
    let unsigned = input.strip_prefix(['+', '-']).unwrap_or(input);
    let sign = input.len() - unsigned.len();
    if unsigned.starts_with("Infinity") {
        return Ok(Value::Number(if input.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }));
    }
    let digits = |from: usize| {
        input.as_bytes()[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut end = sign + digits(sign);
    if input[end..].starts_with('.') {
        end += 1 + digits(end + 1);
    }
    if input[end..].starts_with(['e', 'E']) {
        let start = end + 1 + usize::from(input[end + 1..].starts_with(['+', '-']));
        let count = digits(start);
        if count > 0 {
            end = start + count;
        }
    }
    Ok(Value::Number(input[..end].parse().unwrap_or(f64::NAN)))
}

fn encode(
    heap: &Heap,
    args: &[Value],
    fuel: &mut Range<u64>,
    reserved: &str,
) -> Result<Value, Error> {
    let input = text(heap, args, fuel)?;
    if input.len().saturating_mul(3) > heap.remaining {
        return Err(Error::HeapLimit);
    }
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || UNRESERVED.contains(ch) || reserved.contains(ch) {
            out.push(ch);
        } else {
            write!(out, "%{byte:02X}").map_err(|_| Error::HeapLimit)?;
        }
    }
    Ok(Value::String(out.into()))
}

fn encode_uri(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    encode(heap, args, fuel, RESERVED)
}

fn encode_component(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    encode(heap, args, fuel, "")
}

fn decode(
    heap: &Heap,
    args: &[Value],
    fuel: &mut Range<u64>,
    reserved: &str,
) -> Result<Value, Error> {
    let malformed = || Error::Script("URI malformed".into());
    let input = text(heap, args, fuel)?;
    if input.len() > heap.remaining {
        return Err(Error::HeapLimit);
    }
    let mut out = Vec::with_capacity(input.len());
    let mut rest = input.as_bytes();
    while let [byte, tail @ ..] = rest {
        rest = tail;
        if *byte != b'%' {
            out.push(*byte);
            continue;
        }
        let [high, low, tail @ ..] = rest else {
            return Err(malformed());
        };
        let digit = |b: u8| (b as char).to_digit(16).ok_or_else(malformed);
        let decoded = (digit(*high)? * 16 + digit(*low)?) as u8;
        if reserved.contains(decoded as char) {
            out.extend([b'%', *high, *low]);
        } else {
            out.push(decoded);
        }
        rest = tail;
    }
    let text = String::from_utf8(out).map_err(|_| malformed())?;
    Ok(Value::String(text.into()))
}

fn decode_uri(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    decode(heap, args, fuel, RESERVED)
}

fn decode_component(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    decode(heap, args, fuel, "")
}

fn entries(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.len;
    spend(fuel, len)?;
    if len > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    let mut items = Vec::with_capacity(len);
    for index in 0..len {
        let pair = vec![
            Some(Value::Number(index as f64)),
            Some(heap.item(this, index)?),
        ];
        items.push(Some(heap.new_array(pair)?));
    }
    heap.new_array(items)
}

fn keys(heap: &mut Heap, this: &Value, _: &[Value], fuel: &mut Range<u64>) -> Result<Value, Error> {
    let id = receiver(heap, this)?;
    let len = heap.array(id)?.len;
    spend(fuel, len)?;
    if len > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    heap.new_array((0..len).map(|i| Some(Value::Number(i as f64))).collect())
}

fn values(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.len;
    spend(fuel, len)?;
    if len > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    let mut items = heap.array(id)?.items.clone();
    for item in &mut items {
        item.get_or_insert(Value::Undefined);
    }
    heap.new_array(items)
}

fn fill(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = receiver(heap, this)?;
    let len = heap.array(id)?.len;
    let value = args.first().unwrap_or(&Value::Undefined);
    let first = position(args.get(1), len).map_err(catchable)?;
    let last = match args.get(2) {
        None | Some(Value::Undefined) => len,
        end => position(end, len).map_err(catchable)?,
    };
    spend(fuel, last.saturating_sub(first))?;
    for index in first..last {
        heap.put_item(id, index, value.clone())?;
    }
    Ok(this.clone())
}

fn match_all(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::String(input) = this else {
        return Err(Error::Script("expected a string".into()));
    };
    let arg = args.first().unwrap_or(&Value::Undefined);
    let pattern = if let Value::Ref(_) = arg
        && let Value::Ref(test) = heap.get(arg, "test")?
        && matches!(heap.node(test)?.kind, Kind::RegexTest)
    {
        arg.clone()
    } else {
        let source = if matches!(arg, Value::Undefined) {
            Value::Undefined
        } else {
            Value::String(text(heap, args, fuel)?.into())
        };
        heap.regexp(&[source, Value::String("g".into())])?
    };
    let search = heap.string_search(&pattern, input, fuel)?;
    if !search.flags.contains('g') {
        return Err(Error::Script("matchAll needs a global regex".into()));
    }
    let from = match number(Some(&heap.get(&pattern, "lastIndex")?))? {
        n if n > 0.0 => n.trunc(),
        _ => 0.0,
    };
    let result = heap.alloc(Kind::Array(Array::default()))?;
    let (mut start, mut units) = (0, 0);
    for ch in input.chars() {
        if units as f64 >= from {
            break;
        }
        units += ch.len_utf16();
        start += ch.len_utf8();
    }
    if from > units as f64 {
        return Ok(Value::Ref(result));
    }
    let mut counted = start;
    while let Some(groups) = search.captures(input, start, fuel)? {
        let found = groups.get(0).unwrap();
        if search.flags.contains('y') && found.start() != start {
            break;
        }
        units += input[counted..found.start()].encode_utf16().count();
        counted = found.start();
        let item = heap.match_result(&search.regex, &groups, units)?;
        heap.put(item, "input", this.clone(), true)?;
        heap.append(&Value::Ref(result), &Value::Ref(item))?;
        start = found.end();
        if found.is_empty() {
            let Some(ch) = input[start..].chars().next() else {
                break;
            };
            if ch.len_utf16() > 1 && !search.flags.contains('u') {
                return Err(Error::Script("unpaired surrogate".into()));
            }
            start += ch.len_utf8();
        }
        spend(fuel, search.weight.saturating_mul(input.len() - start + 1))?;
    }
    Ok(Value::Ref(result))
}
