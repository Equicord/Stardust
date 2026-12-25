use super::{Error, Heap, Kind, MAP_BYTES, Str, Value, array_index, collections::spend, payload};
use std::io::{self, Write};
use std::ops::Range;

const DEPTH: usize = 64;

enum Stop {
    Callbacks,
    Error(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

struct Output<'a> {
    text: Vec<u8>,
    limit: usize,
    budget: usize,
    gap: &'a str,
    parents: Vec<usize>,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.text.len() {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        self.text.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Output<'_> {
    fn spend(&mut self, bytes: usize) -> Result<(), Error> {
        self.budget = self.budget.checked_sub(bytes).ok_or(Error::HeapLimit)?;
        Ok(())
    }

    fn put(&mut self, text: &str) -> Result<(), Error> {
        self.write_all(text.as_bytes())
            .map_err(|_| Error::HeapLimit)
    }

    fn quote(&mut self, text: &str) -> Result<(), Error> {
        serde_json::to_writer(&mut *self, text).map_err(|_| Error::HeapLimit)
    }

    fn line(&mut self) -> Result<(), Error> {
        if !self.gap.is_empty() {
            self.put("\n")?;
            for _ in 0..self.parents.len() {
                self.put(self.gap)?;
            }
        }
        Ok(())
    }

    fn entry(&mut self, first: bool) -> Result<(), Error> {
        if !first {
            self.put(",")?;
        }
        self.line()
    }

    fn name(&mut self, key: &str) -> Result<(), Error> {
        self.quote(key)?;
        self.put(if self.gap.is_empty() { ":" } else { ": " })
    }
}

impl Heap {
    pub(super) fn json(
        &mut self,
        helper: &str,
        args: &mut Vec<Value>,
        fuel: &mut Range<u64>,
    ) -> Result<Option<Value>, Error> {
        args.resize(3, Value::Undefined);
        let callback = self.type_of(&args[1])? == "function";
        if helper == "parseJson" {
            let text = match &args[0] {
                Value::Ref(_) | Value::Bytes(_) => match self.string_value(&args[0], fuel) {
                    Err(Error::Unsupported(_)) => {
                        return Err(Error::Script("expected JSON text".into()));
                    }
                    text => text?.into(),
                },
                value => value.text()?,
            };
            let value = match self.parse_json(&text) {
                Err(Error::StackLimit) => {
                    return Err(Error::Script("JSON is nested too deeply".into()));
                }
                value => value?,
            };
            if callback {
                args[0] = value;
                return Ok(None);
            }
            return Ok(Some(value));
        }

        let gap: Str = match &args[2] {
            Value::Number(n) => " ".repeat(n.clamp(0.0, 10.0) as usize).into(),
            Value::String(text) => {
                let mut units = 0;
                text.chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 10
                    })
                    .collect::<String>()
                    .into()
            }
            _ => "".into(),
        };
        if !callback
            && !matches!(&args[1], Value::Ref(id) if matches!(self.node(*id)?.kind, Kind::Array(_) | Kind::Proxy(..)))
        {
            let mut out = Output {
                text: Vec::new(),
                limit: self.remaining,
                budget: self.remaining,
                gap: &gap,
                parents: Vec::new(),
            };
            match self.write_json(&args[0], &mut out) {
                Ok(true) => {
                    let text = String::from_utf8(out.text).map_err(|_| Error::InvalidBytecode)?;
                    return Ok(Some(Value::String(text.into())));
                }
                Ok(false) => return Ok(Some(Value::Undefined)),
                Err(Stop::Error(error)) => return Err(error),
                Err(Stop::Callbacks) => {}
            }
        }
        args[2] = Value::String(gap);
        Ok(None)
    }

    fn callable(&self, value: &Value) -> Result<bool, Error> {
        Ok(self.type_of(value)? == "function"
            || matches!(value, Value::Ref(id) if matches!(self.node(*id)?.kind, Kind::Getter(..))))
    }

    fn write_json(&self, value: &Value, out: &mut Output) -> Result<bool, Stop> {
        out.spend(64 + payload(value))?;
        let id = match value {
            Value::Undefined => return Ok(false),
            Value::Null => {
                out.put("null")?;
                return Ok(true);
            }
            Value::Number(n) if !n.is_finite() => {
                out.put("null")?;
                return Ok(true);
            }
            Value::Number(n) if n.fract() == 0.0 && n.abs() <= 9007199254740991.0 => {
                serde_json::to_writer(out, &(*n as i64)).map_err(|_| Error::HeapLimit)?;
                return Ok(true);
            }
            Value::Bool(_) | Value::Number(_) => {
                out.put(&value.text()?)?;
                return Ok(true);
            }
            Value::String(text) => {
                out.quote(text)?;
                return Ok(true);
            }
            Value::BigInt(_) => {
                return Err(Error::Script("cannot convert BigInt to JSON".into()).into());
            }
            Value::Bytes(bytes) => {
                return self.write_items(bytes.len(), out, |i| Ok(Value::Number(bytes[i].into())));
            }
            Value::Ref(id) => *id,
        };
        if out.parents.contains(&id) {
            return Err(Error::Script("cannot convert a circular object to JSON".into()).into());
        }
        if out.parents.len() > DEPTH {
            return Err(Error::Script("JSON is nested too deeply".into()).into());
        }
        let node = self.node(id)?;
        match &node.kind {
            Kind::Object => {}
            Kind::Array(array) => {
                if array.len > out.budget / 64 {
                    return Err(Error::HeapLimit.into());
                }
                if let Some(hook) = node.fields.get("toJSON")
                    && self.callable(hook)?
                {
                    return Err(Stop::Callbacks);
                }
                out.put("[")?;
                out.parents.push(id);
                for i in 0..array.len {
                    out.entry(i == 0)?;
                    let written = match array.items.get(i) {
                        Some(Some(item)) => self.write_json(item, out)?,
                        _ => self.write_json(&self.get(value, i.to_string().as_str())?, out)?,
                    };
                    if !written {
                        out.put("null")?;
                    }
                }
                out.parents.pop();
                if array.len > 0 {
                    out.line()?;
                }
                out.put("]")?;
                return Ok(true);
            }
            Kind::Getter(..) | Kind::Proxy(..) => return Err(Stop::Callbacks),
            Kind::DateValue(_) if !node.fields.contains("toJSON") => {
                match self.date_method("toJSON", value, &[])? {
                    Value::String(text) => out.quote(&text)?,
                    _ => out.put("null")?,
                }
                return Ok(true);
            }
            _ => {
                if self.callable(&self.get(value, "toJSON")?)? {
                    return Err(Stop::Callbacks);
                }
                if self.type_of(value)? == "function" {
                    return Ok(false);
                }
                if let Kind::View(view) = &node.kind
                    && view.name != "DataView"
                {
                    return self.write_items(view.len(), out, |i| view.read(self, i));
                }
            }
        }

        if !node.fields.is_empty() {
            out.spend(MAP_BYTES)?;
        }
        out.put("{")?;
        out.parents.push(id);
        let mut first = true;
        let mut indexed = Vec::new();
        for field in &node.fields {
            if field.key == *"toJSON" && self.callable(&field.value)? {
                return Err(Stop::Callbacks);
            }
            if field.enumerable
                && let Some(index) = array_index(&field.key)
            {
                indexed.push((index, field));
            }
        }
        indexed.sort_unstable_by_key(|(index, _)| *index);
        let named = node
            .fields
            .iter()
            .filter(|field| field.enumerable && array_index(&field.key).is_none());
        for field in indexed.into_iter().map(|(_, field)| field).chain(named) {
            if matches!(field.value, Value::Undefined) {
                continue;
            }
            out.spend(field.key.len())?;
            let start = out.text.len();
            out.entry(first)?;
            out.name(&field.key)?;
            if self.write_json(&field.value, out)? {
                first = false;
            } else {
                out.text.truncate(start);
            }
        }
        out.parents.pop();
        if !first {
            out.line()?;
        }
        out.put("}")?;
        Ok(true)
    }

    fn write_items(
        &self,
        len: usize,
        out: &mut Output,
        item: impl Fn(usize) -> Result<Value, Error>,
    ) -> Result<bool, Stop> {
        out.put("{")?;
        out.parents.push(0);
        for i in 0..len {
            out.entry(i == 0)?;
            out.name(&i.to_string())?;
            self.write_json(&item(i)?, out)?;
        }
        out.parents.pop();
        if len > 0 {
            out.line()?;
        }
        out.put("}")?;
        Ok(true)
    }
}

pub(super) fn remove_field(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let [Value::Ref(id), key] = args else {
        return Err(Error::Script("expected object".into()));
    };
    let key = key.text()?;
    let node = heap.node(*id)?;
    if !matches!(node.kind, Kind::Object | Kind::Array(_) | Kind::Instance(_)) {
        return Err(Error::Script(format!("cannot delete {key}")));
    }
    if node.frozen {
        return Ok(Value::Undefined);
    }
    spend(fuel, node.fields.len() / 8)?;
    let node = heap.node_mut(*id)?;
    if let Kind::Array(array) = &mut node.kind
        && let Some(index) = array_index(&key)
        && let Some(item) = array.items.get_mut(index)
    {
        *item = None;
    }
    if node.fields.contains(&key) {
        node.fields
            .retain(|field| field.key != key || !field.configurable);
    }
    Ok(Value::Undefined)
}
