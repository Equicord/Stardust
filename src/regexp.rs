use super::{Array, Error, Heap, Kind, REGEXP, Value};
use regex::RegexBuilder;
use regex_automata::{nfa::thompson, util::syntax};
use std::ops::Range;
use std::rc::Rc;

const LIMIT: usize = 1 << 20;
const CAPTURE_LIMIT: usize = 4 << 20;
pub(super) const RESERVE: usize = LIMIT * 2 + 8192;

#[derive(Clone, Copy)]
struct Bounds {
    min: usize,
    max: Option<usize>,
}

impl Bounds {
    fn allows(self, input: &str, start: usize) -> bool {
        if start != 0 || input.len() < self.min {
            return false;
        }
        if let Some(max) = self.max
            && input.len() > max.saturating_mul(4)
        {
            return false;
        }
        let count = input.chars().count();
        count >= self.min && self.max.is_none_or(|max| count <= max)
    }
}

fn single_class(atom: &str) -> bool {
    if let Some(body) = atom.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut chars = body.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' if chars.next().is_none() => return false,
                ']' => return false,
                _ => {}
            }
        }
        return !body.is_empty();
    }
    if let Some(body) = atom
        .strip_prefix(r"\p{")
        .or_else(|| atom.strip_prefix(r"\P{"))
        .and_then(|s| s.strip_suffix('}'))
    {
        return !body.is_empty() && !body.contains(['{', '}', '\\']);
    }
    false
}

fn anchored_repeat<'a>(pattern: &'a str, flags: &str) -> Option<(&'a str, Bounds)> {
    if flags.contains('m') {
        return None;
    }
    let inner = pattern.strip_prefix('^')?.strip_suffix('$')?;
    let body = inner.strip_suffix('?').unwrap_or(inner);
    let (atom, quantifier) = body.strip_suffix('}')?.rsplit_once('{')?;
    let (min, max) = match quantifier.split_once(',') {
        Some((lo, "")) => (lo.parse::<usize>().ok()?, None),
        Some((lo, hi)) => {
            let (lo, hi) = (lo.parse::<usize>().ok()?, hi.parse::<usize>().ok()?);
            if lo > hi {
                return None;
            }
            (lo, Some(hi))
        }
        None => {
            let exact = quantifier.parse::<usize>().ok()?;
            (exact, Some(exact))
        }
    };
    single_class(atom).then_some((atom, Bounds { min, max }))
}

#[derive(Clone)]
pub(super) struct Cached {
    pattern: String,
    flags: String,
    regex: Rc<regex::Regex>,
    weight: usize,
    bounds: Option<Bounds>,
}

pub(super) struct Search {
    pub regex: Rc<regex::Regex>,
    pub flags: String,
    pub weight: usize,
    bounds: Option<Bounds>,
    exclude: Option<Rc<regex::Regex>>,
}

impl Search {
    pub fn captures<'a>(
        &self,
        input: &'a str,
        mut start: usize,
        fuel: &mut Range<u64>,
    ) -> Result<Option<regex::Captures<'a>>, Error> {
        if self.bounds.is_some_and(|b| !b.allows(input, start)) {
            return Ok(None);
        }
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
        let (regex, mut weight, bounds) = self.compile_pattern(source, &flags, input, fuel)?;
        let exclude = exclude.map(|(exclude, extra, _)| {
            weight += extra;
            exclude
        });
        Ok(Search {
            regex,
            flags: flags.into(),
            weight,
            bounds,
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
        let object = self.alloc(Kind::Instance(self.prototypes[REGEXP]))?;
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

    fn compile_regex(
        &mut self,
        receiver: &Value,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<(Rc<regex::Regex>, String, Option<Bounds>), Error> {
        let (Value::String(pattern), Value::String(flags)) =
            (self.get(receiver, "source")?, self.get(receiver, "flags")?)
        else {
            return Err(Error::Script("expected regular expression".into()));
        };
        let (regex, _, bounds) = self.compile_pattern(&pattern, &flags, input, fuel)?;
        Ok((regex, flags.into(), bounds))
    }

    fn compile_pattern(
        &mut self,
        pattern: &str,
        flags: &str,
        input: &str,
        fuel: &mut Range<u64>,
    ) -> Result<(Rc<regex::Regex>, usize, Option<Bounds>), Error> {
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
            let (regex, weight, bounds) = (hit.regex.clone(), hit.weight, hit.bounds);
            spend(fuel, pattern, weight, input)?;
            return Ok((regex, weight, bounds));
        }
        let capacity = (self.remaining / RESERVE).min(8);
        self.regexes.truncate(capacity.saturating_sub(1));
        let (raw, bounds) = match anchored_repeat(pattern, flags) {
            Some((atom, bounds)) => (atom, Some(bounds)),
            None => (pattern, None),
        };
        let mut source = String::new();
        if bounds.is_some() {
            source.push_str("^(?:");
        }
        let mut chars = raw.chars().peekable();
        let mut in_class = false;
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some('/') => source.push('/'),
                    Some('0') if !chars.peek().is_some_and(char::is_ascii_digit) => {
                        source.push_str(r"\x00")
                    }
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
        if bounds.is_some() {
            source.push_str(")*$");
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
                bounds,
            });
        }
        spend(fuel, pattern, weight, input)?;
        Ok((regex, weight, bounds))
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
        let (regex, flags, bounds) = self.compile_regex(receiver, &input, fuel)?;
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
        let allowed = units == index && bounds.is_none_or(|b| b.allows(&input, start));
        let captures = (allowed && exec)
            .then(|| regex.captures_at(&input, start))
            .flatten();
        let found = if exec {
            captures.as_ref().and_then(|c| c.get(0))
        } else {
            allowed.then(|| regex.find_at(&input, start)).flatten()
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
