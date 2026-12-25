use super::{Array, Error, Heap, Kind, Value};
use regex::RegexBuilder;
use regex_automata::{nfa::thompson, util::syntax};
use std::ops::Range;
use std::rc::Rc;

const LIMIT: usize = 1 << 20;
const CAPTURE_LIMIT: usize = 4 << 20;
pub(super) const RESERVE: usize = LIMIT * 2 + 8192;

#[derive(Clone)]
pub(super) struct Cached {
    pattern: String,
    flags: String,
    regex: Rc<regex::Regex>,
    weight: usize,
}

pub(super) struct Search {
    pub regex: Rc<regex::Regex>,
    pub flags: String,
    pub weight: usize,
    exclude: Option<Rc<regex::Regex>>,
}

impl Search {
    pub fn captures<'a>(
        &self,
        input: &'a str,
        mut start: usize,
        fuel: &mut Range<u64>,
    ) -> Result<Option<regex::Captures<'a>>, Error> {
        loop {
            let Some(groups) = self.regex.captures_at(input, start) else {
                return Ok(None);
            };
            let Some(exclude) = &self.exclude else {
                return Ok(Some(groups));
            };
            let index = groups.get(0).unwrap().start();
            let cost = (self.weight as u64).saturating_mul(input.len() as u64 + 1);
            if cost > fuel.end - fuel.start {
                return Err(Error::InstructionLimit);
            }
            fuel.start += cost;
            if !exclude.is_match(&input[..index]) {
                return Ok(Some(groups));
            }
            let Some(next) = input[index..].chars().next() else {
                return Ok(None);
            };
            start = index + next.len_utf8();
        }
    }
}

fn spend(fuel: &mut Range<u64>, pattern: &str, weight: usize, input: &str) -> Result<(), Error> {
    let cost = ((weight - pattern.len() - 1) as u64).saturating_mul(input.len() as u64 + 256);
    if cost > fuel.end - fuel.start {
        return Err(Error::InstructionLimit);
    }
    fuel.start += cost;
    Ok(())
}

impl Heap {
    pub(super) fn string_search(
        &mut self,
        receiver: &Value,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<Search, Error> {
        let (Value::String(pattern), Value::String(flags)) =
            (self.get(receiver, "source")?, self.get(receiver, "flags")?)
        else {
            return Err(Error::Script("expected regular expression".into()));
        };
        let (source, exclude) = if let Some((prefix, tail)) =
            pattern.strip_prefix("(?<!").and_then(|s| s.split_once(')'))
        {
            let exclude = self.compile_pattern(&format!(r"(?:{prefix})\z"), &flags, input, fuel)?;
            (tail, Some(exclude))
        } else {
            (pattern.as_str(), None)
        };
        let (regex, mut weight) = self.compile_pattern(source, &flags, input, fuel)?;
        let exclude = exclude.map(|(exclude, extra)| {
            weight += extra;
            exclude
        });
        Ok(Search {
            regex,
            flags: flags.into(),
            weight,
            exclude,
        })
    }

    pub(super) fn regexp(&mut self, args: &[Value]) -> Result<Value, Error> {
        let pattern = match args.first() {
            Some(Value::String(s)) if s.len() > 4096 => return Err(Error::HeapLimit),
            None | Some(Value::Undefined) => "".into(),
            Some(value) => value.text()?,
        };
        let flags = match args.get(1) {
            None | Some(Value::Undefined) => "".into(),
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
        self.put(object, "flags", Value::String(canonical.into()), false)?;
        let exec = self.alloc(Kind::RegexExec)?;
        self.put(object, "exec", Value::Ref(exec), false)?;
        self.put(object, "test", Value::Ref(test), false)?;
        self.put(object, "lastIndex", Value::Number(0.0), true)?;
        self.hide_fields(object)?;
        self.node_mut(object)?
            .fields
            .configure("lastIndex", false, false);
        Ok(Value::Ref(object))
    }

    pub(super) fn compile_regex(
        &mut self,
        receiver: &Value,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<(Rc<regex::Regex>, String), Error> {
        let (Value::String(pattern), Value::String(flags)) =
            (self.get(receiver, "source")?, self.get(receiver, "flags")?)
        else {
            return Err(Error::Script("expected regular expression".into()));
        };
        let (regex, _) = self.compile_pattern(&pattern, &flags, input, fuel)?;
        Ok((regex, flags.into()))
    }

    fn compile_pattern(
        &mut self,
        pattern: &str,
        flags: &str,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<(Rc<regex::Regex>, usize), Error> {
        if pattern.len() > 4096 {
            return Err(Error::HeapLimit);
        }
        let cost = (pattern.len() as u64 + 1).saturating_mul(input.len() as u64 + 256);
        if cost > fuel.end - fuel.start {
            return Err(Error::InstructionLimit);
        }
        fuel.start += cost;

        if let Some(hit) = self
            .regexes
            .iter()
            .find(|r| r.pattern == pattern && r.flags == flags)
        {
            let (regex, weight) = (hit.regex.clone(), hit.weight);
            spend(fuel, pattern, weight, input)?;
            return Ok((regex, weight));
        }
        let capacity = (self.remaining / RESERVE).min(8);
        self.regexes.truncate(capacity.saturating_sub(1));
        let mut source = String::new();
        let mut chars = pattern.chars();
        let mut in_class = false;
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some('/') => source.push('/'),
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
                _ => {
                    if ch == '[' {
                        in_class = true;
                    }
                    if ch == ']' {
                        in_class = false;
                    }
                    source.push(ch);
                }
            }
        }
        let limit = (self.remaining / 2).min(LIMIT);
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

        let nfa = thompson::NFA::compiler()
            .syntax(
                syntax::Config::new()
                    .nest_limit(64)
                    .case_insensitive(flags.contains('i'))
                    .multi_line(flags.contains('m'))
                    .dot_matches_new_line(flags.contains('s')),
            )
            .configure(thompson::Config::new().nfa_size_limit(Some(limit)))
            .build(&source)
            .map_err(|_| Error::HeapLimit)?;
        let states = nfa.states().len();
        if states * nfa.group_info().slot_len() * 2 * size_of::<usize>() > CAPTURE_LIMIT {
            return Err(Error::HeapLimit);
        }
        let weight = (pattern.len() + 1).max(states / 16);
        let regex = Rc::new(regex);
        if capacity > 0 && flags.len() <= 7 {
            self.regexes.push_front(Cached {
                pattern: pattern.to_owned(),
                flags: flags.to_owned(),
                regex: regex.clone(),
                weight,
            });
        }
        spend(fuel, pattern, weight, input)?;
        Ok((regex, weight))
    }

    pub(super) fn regex_match(
        &mut self,
        receiver: &Value,
        args: &[Value],
        fuel: &mut Range<u64>,
        exec: bool,
    ) -> Result<Value, Error> {
        let Value::Ref(id) = receiver else {
            return Err(Error::Script("expected regular expression".into()));
        };
        let input = args.first().unwrap_or(&Value::Undefined).borrowed_text()?;
        let (regex, flags) = self.compile_regex(receiver, &input, fuel)?;
        let sticky = flags.contains('y');
        let stateful = sticky || flags.contains('g');
        let index = if stateful {
            let Value::Number(index) = self.get(receiver, "lastIndex")? else {
                return Err(Error::Script("expected numeric lastIndex".into()));
            };
            index as usize
        } else {
            0
        };
        let mut units = 0;
        let mut start = 0;
        for ch in input.chars() {
            if units >= index {
                break;
            }
            units += ch.len_utf16();
            start += ch.len_utf8();
        }
        let captures = (units == index && exec)
            .then(|| regex.captures_at(&input, start))
            .flatten();
        let found = if exec {
            captures.as_ref().and_then(|c| c.get(0))
        } else {
            (units == index)
                .then(|| regex.find_at(&input, start))
                .flatten()
        }
        .filter(|m| !sticky || m.start() == start);
        if stateful {
            let next = found.map_or(0, |m| input[..m.end()].encode_utf16().count());
            self.put(*id, "lastIndex", Value::Number(next as f64), true)?;
        }
        if !exec {
            return Ok(Value::Bool(found.is_some()));
        }
        let (Some(m), Some(captures)) = (found, captures) else {
            return Ok(Value::Null);
        };
        let index = input[..m.start()].encode_utf16().count();
        let result = self.match_result(&regex, &captures, index)?;
        self.put(result, "input", Value::String(input.into()), true)?;
        Ok(Value::Ref(result))
    }

    pub(super) fn match_result(
        &mut self,
        regex: &regex::Regex,
        captures: &regex::Captures,
        index: usize,
    ) -> Result<usize, Error> {
        let result = self.alloc(Kind::Array(Array::default()))?;
        self.put(result, "index", Value::Number(index as f64), true)?;
        let mut groups = Value::Undefined;
        for (i, name) in regex.capture_names().enumerate() {
            let value = captures
                .get(i)
                .map_or(Value::Undefined, |v| Value::String(v.as_str().into()));
            if let Some(name) = name {
                if matches!(groups, Value::Undefined) {
                    groups = Value::Ref(self.alloc(Kind::Object)?);
                }
                if let Value::Ref(group) = groups {
                    self.put(group, name, value.clone(), true)?;
                }
            }
            self.put_item(result, i, value)?;
        }
        self.put(result, "groups", groups, true)?;
        Ok(result)
    }
}
