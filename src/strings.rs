use super::{Array, Error, Heap, Kind, Value, payload};
use std::ops::Range;

pub(super) const METHODS: &[&str] = &[
    "localeCompare",
    "toLowerCase",
    "toUpperCase",
    "trim",
    "trimStart",
    "trimEnd",
    "includes",
    "startsWith",
    "endsWith",
    "indexOf",
    "lastIndexOf",
    "slice",
    "substring",
    "split",
    "match",
    "replace",
    "replaceAll",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "toLocaleLowerCase",
    "toLocaleUpperCase",
    "at",
    "repeat",
    "padStart",
    "padEnd",
];

fn spend(fuel: &mut Range<u64>, bytes: usize) -> Result<(), Error> {
    if bytes as u64 > fuel.end - fuel.start {
        return Err(Error::InstructionLimit);
    }
    fuel.start += bytes as u64;
    Ok(())
}

fn boundary(text: &str, units: usize) -> (usize, bool) {
    let mut offset = 0;
    for (i, ch) in text.char_indices() {
        if offset >= units {
            return (i, offset == units);
        }
        offset += ch.len_utf16();
    }
    (text.len(), offset == units)
}

pub(super) fn whitespace(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

impl Heap {
    pub(super) fn string_method(
        &mut self,
        method: &str,
        receiver: &Value,
        args: &[Value],
        fuel: &mut Range<u64>,
    ) -> Result<Value, Error> {
        let Value::String(s) = receiver else {
            return Err(Error::Script("expected a string".into()));
        };
        spend(fuel, s.len())?;
        for arg in args.iter().take(2) {
            spend(fuel, payload(arg))?;
        }
        let arg = |i: usize| args.get(i).unwrap_or(&Value::Undefined);
        let len = s.encode_utf16().count();
        let position = |i: usize, default: usize, relative: bool| -> Result<usize, Error> {
            if arg(i) == &Value::Undefined {
                return Ok(default);
            }
            let index = arg(i).number()?.trunc();
            if index < 0. && relative {
                return Ok(len.saturating_sub((-index) as usize));
            }
            Ok((index as usize).min(len))
        };
        let surrogate = || Error::Unsupported("unpaired surrogate".into());
        let text = match method {
            "trim" => s.trim_matches(whitespace).to_owned(),
            "trimStart" => s.trim_start_matches(whitespace).to_owned(),
            "trimEnd" => s.trim_end_matches(whitespace).to_owned(),
            "localeCompare" => {
                if args.iter().skip(1).any(|v| !matches!(v, Value::Undefined)) {
                    return Err(Error::Unsupported("locale-specific collation".into()));
                }
                return Ok(Value::Number(s.cmp(&arg(0).text()?) as i8 as f64));
            }
            "toLowerCase" => s.to_lowercase(),
            "toUpperCase" => s.to_uppercase(),
            "toLocaleLowerCase" | "toLocaleUpperCase" => {
                match arg(0) {
                    Value::Undefined => {}
                    Value::String(locale) if matches!(locale.as_str(), "en" | "en-US") => {}
                    _ => return Err(Error::Script("unsupported locale".into())),
                }
                if method == "toLocaleLowerCase" {
                    s.to_lowercase()
                } else {
                    s.to_uppercase()
                }
            }
            "codePointAt" => {
                let index = arg(0)
                    .number()
                    .map_err(|err| match err {
                        Error::Unsupported(s) => Error::Script(s),
                        err => err,
                    })?
                    .trunc();
                if index < 0. {
                    return Ok(Value::Undefined);
                }
                let units = s.encode_utf16().skip(index as usize);
                return Ok(match char::decode_utf16(units).next() {
                    None => Value::Undefined,
                    Some(Ok(ch)) => Value::Number(u32::from(ch).into()),
                    Some(Err(err)) => Value::Number(err.unpaired_surrogate().into()),
                });
            }
            "charCodeAt" | "charAt" | "at" => {
                let raw = arg(0).number()?.trunc();
                let index = if method == "at" && raw < 0. {
                    len as f64 + raw
                } else {
                    raw
                };
                let unit = if index < 0. {
                    None
                } else {
                    s.encode_utf16().nth(index as usize)
                };
                if method == "charCodeAt" {
                    return Ok(Value::Number(unit.map_or(f64::NAN, f64::from)));
                }
                match unit {
                    Some(unit) => char::from_u32(unit.into())
                        .ok_or_else(surrogate)?
                        .to_string(),
                    None if method == "at" => return Ok(Value::Undefined),
                    None => String::new(),
                }
            }
            "slice" | "substring" => {
                let relative = method == "slice";
                let mut start = position(0, 0, relative)?;
                let mut end = position(1, len, relative)?;
                if !relative && start > end {
                    std::mem::swap(&mut start, &mut end);
                }
                if start >= end {
                    return Ok(Value::String("".into()));
                }
                let (a, true) = boundary(s, start) else {
                    return Err(surrogate());
                };
                let (b, true) = boundary(s, end) else {
                    return Err(surrogate());
                };
                s[a..b].to_owned()
            }
            "includes" | "startsWith" | "endsWith" | "indexOf" | "lastIndexOf" => {
                let needle = arg(0).borrowed_text()?;
                let pos = if method == "lastIndexOf" && arg(1).number()?.is_nan() {
                    len
                } else {
                    position(1, if method == "endsWith" { len } else { 0 }, false)?
                };
                if needle.is_empty() {
                    return Ok(if matches!(method, "indexOf" | "lastIndexOf") {
                        Value::Number(pos as f64)
                    } else {
                        Value::Bool(true)
                    });
                }
                let (byte, exact) = boundary(s, pos);
                return Ok(match method {
                    "startsWith" => Value::Bool(exact && s[byte..].starts_with(needle.as_ref())),
                    "endsWith" => Value::Bool(exact && s[..byte].ends_with(needle.as_ref())),
                    "includes" => Value::Bool(s[byte..].contains(needle.as_ref())),
                    "indexOf" => Value::Number(
                        s[byte..]
                            .find(needle.as_ref())
                            .map_or(-1., |n| s[..byte + n].encode_utf16().count() as f64),
                    ),
                    _ => {
                        let upper = if exact { byte } else { byte - 1 };
                        let end = s.floor_char_boundary(upper + needle.len());
                        let index = s[..end].rfind(needle.as_ref());
                        Value::Number(index.map_or(-1., |i| s[..i].encode_utf16().count() as f64))
                    }
                });
            }
            "padStart" | "padEnd" => {
                let count = (arg(0).number()? as usize).saturating_sub(len);
                if count == 0 {
                    return Ok(receiver.clone());
                }
                let fill = if matches!(arg(1), Value::Undefined) {
                    " ".to_owned()
                } else {
                    arg(1).text()?.into()
                };
                if fill.is_empty() {
                    return Ok(receiver.clone());
                }
                let units = fill.encode_utf16().count();
                let (tail, exact) = boundary(&fill, count % units);
                if !exact {
                    return Err(surrogate());
                }
                let bytes = fill
                    .len()
                    .checked_mul(count / units)
                    .and_then(|n| n.checked_add(tail))
                    .and_then(|n| n.checked_add(s.len()))
                    .ok_or(Error::HeapLimit)?;
                if bytes > self.remaining {
                    return Err(Error::HeapLimit);
                }
                spend(fuel, bytes)?;
                let mut result = String::with_capacity(bytes);
                if method == "padEnd" {
                    result.push_str(s)
                }
                for _ in 0..count / units {
                    result.push_str(&fill)
                }
                result.push_str(&fill[..tail]);
                if method == "padStart" {
                    result.push_str(s)
                }
                result
            }
            "repeat" => {
                let count = arg(0).number()?.trunc();
                if count < 0. || count.is_infinite() {
                    return Err(Error::Script("invalid repeat count".into()));
                }
                let bytes = s
                    .len()
                    .checked_mul(count as usize)
                    .ok_or(Error::HeapLimit)?;
                if bytes > self.remaining {
                    return Err(Error::HeapLimit);
                }
                spend(fuel, bytes)?;
                if bytes == 0 {
                    String::new()
                } else {
                    s.repeat(count as usize)
                }
            }
            "match" => {
                let pattern = if matches!(arg(0), Value::Ref(_)) {
                    arg(0).clone()
                } else {
                    self.regexp(args.get(..1).unwrap_or_default())?
                };
                if !matches!(self.get(&pattern,"flags")?, Value::String(flags) if flags.contains('g'))
                {
                    return self.regex_match(&pattern, std::slice::from_ref(receiver), fuel, true);
                }
                let search = self.string_search(&pattern, s, fuel)?;
                let Value::Ref(re) = pattern else {
                    return Err(Error::InvalidBytecode);
                };
                self.put(re, "lastIndex", Value::Number(0.), true)?;
                let id = self.alloc(Kind::Array(Array::default()))?;
                let array = Value::Ref(id);
                let mut start = 0;
                let mut any = false;
                while let Some(groups) = search.captures(s, start, fuel)? {
                    let m = groups.get(0).unwrap();
                    if search.flags.contains('y') && m.start() != start {
                        break;
                    }
                    self.append(&array, &Value::String(m.as_str().into()))?;
                    any = true;
                    start = m.end();
                    if m.is_empty() {
                        let Some(ch) = s[start..].chars().next() else {
                            break;
                        };
                        if ch.len_utf16() > 1 && !search.flags.contains('u') {
                            return Err(surrogate());
                        }
                        start += ch.len_utf8();
                    }
                    spend(fuel, search.weight.saturating_mul(s.len() - start + 1))?;
                }
                return Ok(if any { array } else { Value::Null });
            }
            "split" => {
                let limit = if arg(1) == &Value::Undefined {
                    u32::MAX
                } else {
                    (arg(1).number()?.trunc() % 4294967296.) as i64 as u32
                } as usize;
                let id = self.alloc(Kind::Array(Array::default()))?;
                let array = Value::Ref(id);
                if limit == 0 {
                    return Ok(array);
                }
                if let Value::Ref(_) = arg(0)
                    && let Value::Ref(test) = self.get(arg(0), "test")?
                    && matches!(self.node(test)?.kind, Kind::RegexTest)
                {
                    let search = self.string_search(arg(0), s, fuel)?;
                    let mut from = 0;
                    let mut start = 0;
                    let mut count = 0;
                    while let Some(groups) = search.captures(s, start, fuel)? {
                        let m = groups.get(0).unwrap();
                        if s.is_empty() {
                            return Ok(array);
                        }
                        if m.is_empty() && m.start() == s.len() {
                            break;
                        }
                        if m.end() != from {
                            self.append(&array, &Value::String(s[from..m.start()].into()))?;
                            count += 1;
                            if count == limit {
                                return Ok(array);
                            }
                            for capture in groups.iter().skip(1) {
                                self.append(
                                    &array,
                                    &capture.map_or(Value::Undefined, |v| {
                                        Value::String(v.as_str().into())
                                    }),
                                )?;
                                count += 1;
                                if count == limit {
                                    return Ok(array);
                                }
                            }
                            from = m.end();
                        }
                        start = m.end();
                        if m.is_empty() {
                            let Some(ch) = s[start..].chars().next() else {
                                break;
                            };
                            if ch.len_utf16() > 1 && !search.flags.contains('u') {
                                return Err(surrogate());
                            }
                            start += ch.len_utf8();
                        }
                        spend(fuel, search.weight.saturating_mul(s.len() - start + 1))?;
                    }
                    self.append(&array, &Value::String(s[from..].into()))?;
                } else if arg(0) == &Value::Undefined {
                    self.append(&array, receiver)?;
                } else {
                    let sep = arg(0).borrowed_text()?;
                    if sep.is_empty() {
                        for unit in s.encode_utf16().take(limit) {
                            let ch = char::from_u32(unit.into()).ok_or_else(surrogate)?;
                            self.append(&array, &Value::String(ch.to_string().into()))?;
                        }
                    } else {
                        for part in s.split(sep.as_ref()).take(limit) {
                            self.append(&array, &Value::String(part.into()))?;
                        }
                    }
                }
                return Ok(array);
            }
            "replace" | "replaceAll" => {
                let callback =
                    matches!(arg(1), Value::Ref(_)) && self.type_of(arg(1))? == "function";
                let parts = if callback {
                    Some(self.import(&serde_json::json!([]), 0)?)
                } else {
                    None
                };
                let replacement = if callback {
                    String::new()
                } else {
                    arg(1).text()?.into()
                };
                let limit = self.remaining;
                let mut out = String::new();
                let mut push = |part: &str, fuel: &mut Range<u64>| -> Result<(), Error> {
                    if part.len() > limit - out.len() {
                        return Err(Error::HeapLimit);
                    }
                    spend(fuel, part.len())?;
                    out.push_str(part);
                    Ok(())
                };
                let mut from = 0;
                let mut offset = 0;
                let mut expand = |i: usize,
                                  matched: &str,
                                  groups: Option<&regex::Captures<'_>>,
                                  names: Option<&regex::Regex>,
                                  heap: &mut Heap,
                                  fuel: &mut Range<u64>|
                 -> Result<(), Error> {
                    if let Some(parts) = &parts {
                        let prefix = &s[from..i];
                        heap.append(parts, &Value::String(prefix.into()))?;
                        offset += prefix.encode_utf16().count();
                        let args = heap.import(&serde_json::json!([]), 0)?;
                        heap.append(&args, &Value::String(matched.into()))?;
                        let capture = |m: Option<regex::Match<'_>>| {
                            m.map_or(Value::Undefined, |m| Value::String(m.as_str().into()))
                        };
                        if let Some(groups) = groups {
                            spend(fuel, groups.len())?;
                            for group in groups.iter().skip(1) {
                                heap.append(&args, &capture(group))?;
                            }
                        }
                        heap.append(&args, &Value::Number(offset as f64))?;
                        heap.append(&args, receiver)?;
                        if let (Some(names), Some(groups)) = (names, groups) {
                            let obj = heap.alloc(Kind::Object)?;
                            for name in names.capture_names().flatten() {
                                heap.put(obj, name, capture(groups.name(name)), true)?;
                            }
                            heap.append(&args, &Value::Ref(obj))?;
                        }
                        heap.append(parts, &args)?;
                        offset += matched.encode_utf16().count();
                        from = i + matched.len();
                        return Ok(());
                    }
                    let mut named = names.is_some();
                    push(&s[from..i], fuel)?;
                    from = i + matched.len();
                    let mut rest = &replacement[..];
                    spend(fuel, rest.len())?;
                    while let Some((prefix, tail)) = rest.split_once('$') {
                        push(prefix, fuel)?;
                        let token = match (tail.as_bytes().first(), groups) {
                            (Some(b'$'), _) => "$",
                            (Some(b'&'), _) => matched,
                            (Some(b'`'), _) => &s[..i],
                            (Some(b'\''), _) => &s[from..],
                            (Some(b'0'..=b'9'), Some(groups)) => {
                                let mut index = (tail.as_bytes()[0] - b'0') as usize;
                                let mut digits = 1;
                                if let Some(second @ b'0'..=b'9') = tail.as_bytes().get(1) {
                                    let pair = index * 10 + (second - b'0') as usize;
                                    if pair < groups.len() {
                                        index = pair;
                                        digits = 2;
                                    }
                                }
                                if index == 0 || index >= groups.len() {
                                    push("$", fuel)?;
                                    rest = tail;
                                } else {
                                    push(groups.get(index).map_or("", |m| m.as_str()), fuel)?;
                                    rest = &tail[digits..];
                                }
                                continue;
                            }
                            (Some(b'<'), Some(groups)) if named => {
                                let Some((name, suffix)) = tail[1..].split_once('>') else {
                                    named = false;
                                    push("$", fuel)?;
                                    rest = tail;
                                    continue;
                                };
                                push(groups.name(name).map_or("", |m| m.as_str()), fuel)?;
                                rest = suffix;
                                continue;
                            }
                            _ => {
                                push("$", fuel)?;
                                rest = tail;
                                continue;
                            }
                        };
                        push(token, fuel)?;
                        rest = &tail[1..];
                    }
                    push(rest, fuel)?;
                    Ok(())
                };
                if let Value::Ref(id) = arg(0)
                    && let Value::Ref(test) = self.get(arg(0), "test")?
                    && matches!(self.node(test)?.kind, Kind::RegexTest)
                {
                    let search = self.string_search(arg(0), s, fuel)?;
                    let (regex, flags, weight) = (&search.regex, &search.flags, search.weight);
                    let global = flags.contains('g');
                    let sticky = flags.contains('y');
                    if !global && method == "replaceAll" {
                        return Err(Error::Script(
                            "replaceAll requires a global regular expression".into(),
                        ));
                    }
                    let named = regex.capture_names().any(|name| name.is_some());
                    let mut start = 0;
                    if global {
                        self.put(*id, "lastIndex", Value::Number(0.), true)?;
                    } else if sticky {
                        let Value::Number(index) = self.get(arg(0), "lastIndex")? else {
                            return Err(Error::Script("expected numeric lastIndex".into()));
                        };
                        let (offset, exact) = boundary(s, index as usize);
                        start = if exact { offset } else { s.len() + 1 };
                    }
                    let mut next = 0;
                    while start <= s.len() {
                        let Some(groups) = search.captures(s, start, fuel)? else {
                            break;
                        };
                        let matched = groups.get(0).unwrap();
                        if sticky && matched.start() != start {
                            break;
                        }
                        expand(
                            matched.start(),
                            matched.as_str(),
                            Some(&groups),
                            named.then_some(regex),
                            self,
                            fuel,
                        )?;
                        if !global {
                            next = matched.end();
                            break;
                        }
                        start = matched.end();
                        if matched.is_empty() {
                            let Some(ch) = s[start..].chars().next() else {
                                break;
                            };
                            if ch.len_utf16() > 1 && !flags.contains('u') {
                                return Err(surrogate());
                            }
                            start += ch.len_utf8();
                        }
                        spend(fuel, weight.saturating_mul(s.len() - start + 1))?;
                    }
                    if sticky && !global {
                        self.put(
                            *id,
                            "lastIndex",
                            Value::Number(s[..next].encode_utf16().count() as f64),
                            true,
                        )?;
                    }
                } else {
                    let needle = arg(0).borrowed_text()?;
                    if method == "replaceAll" && needle.is_empty() && len != s.chars().count() {
                        return Err(surrogate());
                    }
                    for (i, matched) in s.match_indices(needle.as_ref()) {
                        expand(i, matched, None, None, self, fuel)?;
                        if method == "replace" {
                            break;
                        }
                    }
                }
                if let Some(parts) = parts {
                    self.append(&parts, &Value::String(s[from..].into()))?;
                    return Ok(parts);
                }
                push(&s[from..], fuel)?;
                out
            }
            _ => return Err(Error::InvalidBytecode),
        };
        Ok(Value::String(text.into()))
    }
}
