use super::{Error, Heap, Kind, Value};
use regex::RegexBuilder;
use std::ops::Range;

impl Heap {
    pub(super) fn regexp(&mut self, args: &[Value]) -> Result<Value, Error> {
        let pattern = match args.first() {
            Some(Value::String(s)) if s.len() > 4096 => return Err(Error::HeapLimit),
            None | Some(Value::Undefined) => String::new(),
            Some(value) => value.text()?,
        };
        let flags = match args.get(1) {
            None | Some(Value::Undefined) => String::new(),
            Some(Value::String(s)) if s.len() <= 7 => s.clone(),
            _ => return Err(Error::Script("invalid regular expression flags".into())),
        };
        let canonical: String = "dgimsuy".chars().filter(|f| flags.contains(*f)).collect();
        if flags.len() != canonical.len() {
            return Err(Error::Script(
                "duplicate or unsupported regular expression flag".into(),
            ));
        }
        let object = self.alloc(Kind::Object)?;
        let test = self.alloc(Kind::RegexTest)?;
        self.put(object, "source", Value::String(pattern), false)?;
        self.put(object, "flags", Value::String(canonical), false)?;
        self.put(object, "test", Value::Ref(test), false)?;
        self.put(object, "lastIndex", Value::Number(0.0), true)?;
        Ok(Value::Ref(object))
    }

    pub(super) fn compile_regex(
        &self,
        receiver: &Value,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<(regex::Regex, String, usize), Error> {
        let (Value::String(pattern), Value::String(flags)) =
            (self.get(receiver, "source")?, self.get(receiver, "flags")?)
        else {
            return Err(Error::Script("expected regular expression".into()));
        };
        if pattern.len() > 4096 {
            return Err(Error::HeapLimit);
        }
        let cost = (pattern.len() as u64 + 1).saturating_mul(input.len() as u64 + 256);
        if cost > fuel.end - fuel.start {
            return Err(Error::InstructionLimit);
        }
        fuel.start += cost;

        let mut source = String::new();
        let mut chars = pattern.chars().peekable();
        let mut in_class = false;
        let mut after_dash = false;
        while let Some(ch) = chars.next() {
            let dash = in_class && ch == '-' && !after_dash;
            match ch {
                '\\' => match chars.next() {
                    Some('/') => source.push('/'),
                    Some('b') if in_class => source.push_str(r"\x08"),
                    Some('b') => source.push_str(r"(?-u:\b)"),
                    Some('B') => source.push_str(r"(?-u:\B)"),
                    Some('d') => source.push_str("[0-9]"),
                    Some('D') => source.push_str("[^0-9]"),
                    Some('w') => source.push_str("[a-zA-Z0-9_]"),
                    Some('W') => source.push_str("[^a-zA-Z0-9_]"),
                    Some(other) => source.extend(['\\', other]),
                    None => return Err(Error::Script("incomplete regex escape".into())),
                },
                '.' if !in_class && !flags.contains('s') => {
                    source.push_str(r"[^\r\n\x{2028}\x{2029}]")
                }
                '(' if !in_class && chars.peek() == Some(&'?') => {
                    chars.next();
                    if !matches!(chars.peek(), Some(':' | '=' | '!' | '<')) {
                        return Err(Error::Script("invalid regular expression group".into()));
                    }
                    source.push_str("(?");
                }
                '[' if !in_class => {
                    in_class = true;
                    let negated = chars.peek() == Some(&'^');
                    if negated {
                        chars.next();
                    }
                    if chars.peek() == Some(&']') {
                        chars.next();
                        in_class = false;
                        source.push_str(if negated { r"[\s\S]" } else { r"[^\s\S]" });
                    } else {
                        source.push_str(if negated { "[^" } else { "[" });
                    }
                }
                ']' if in_class => {
                    in_class = false;
                    source.push(ch);
                }
                '[' | '&' | '~' => source.extend(['\\', ch]),
                '-' if in_class && after_dash => source.push_str(r"\-"),
                _ => source.push(ch),
            }
            after_dash = dash;
        }
        let limit = (self.remaining / 2).min(1 << 20);
        let regex = RegexBuilder::new(&source)
            .size_limit(limit)
            .dfa_size_limit(limit)
            .nest_limit(64)
            .case_insensitive(flags.contains('i'))
            .multi_line(flags.contains('m'))
            .dot_matches_new_line(flags.contains('s'))
            .build()
            .map_err(|err| match err {
                regex::Error::CompiledTooBig(_) => Error::HeapLimit,
                _ => Error::Unsupported("regular expression syntax".into()),
            })?;

        Ok((regex, flags, pattern.len() + 1))
    }

    pub(super) fn regex_test(
        &mut self,
        receiver: &Value,
        args: &[Value],
        fuel: &mut Range<u64>,
    ) -> Result<Value, Error> {
        let Value::Ref(id) = receiver else {
            return Err(Error::Script("expected regular expression".into()));
        };
        let input = args.first().unwrap_or(&Value::Undefined).text()?;
        let (regex, flags, _) = self.compile_regex(receiver, &input, fuel)?;
        let sticky = flags.contains('y');
        if !sticky && !flags.contains('g') {
            return Ok(Value::Bool(regex.is_match(&input)));
        }

        let Value::Number(index) = self.get(receiver, "lastIndex")? else {
            return Err(Error::Script("expected numeric lastIndex".into()));
        };
        let index = index as usize;
        let mut units = 0;
        let mut start = 0;
        for ch in input.chars() {
            if units >= index {
                break;
            }
            units += ch.len_utf16();
            start += ch.len_utf8();
        }
        let found = (units == index)
            .then(|| regex.find_at(&input, start))
            .flatten()
            .filter(|m| !sticky || m.start() == start);
        let next = found.map_or(0, |m| input[..m.end()].encode_utf16().count());
        self.put(*id, "lastIndex", Value::Number(next as f64), true)?;
        Ok(Value::Bool(found.is_some()))
    }
}
