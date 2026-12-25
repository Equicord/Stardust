use super::{ERROR, Error, Heap, Kind, Native, Str, Value, symbols};
use std::ops::Range;

const TYPE: usize = 1;
const RANGE: usize = 2;
const SYNTAX: usize = 3;
const REFERENCE: usize = 4;
const AGGREGATE: usize = 7;

const CLASSES: [(&str, Native); 8] = [
    ("Error", create::<0>),
    ("TypeError", create::<TYPE>),
    ("RangeError", create::<RANGE>),
    ("SyntaxError", create::<SYNTAX>),
    ("ReferenceError", create::<REFERENCE>),
    ("EvalError", create::<5>),
    ("URIError", create::<6>),
    ("AggregateError", create::<AGGREGATE>),
];

fn create<const CLASS: usize>(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = heap.alloc(Kind::Instance(heap.prototypes[ERROR + CLASS]))?;
    init(heap, &Value::Ref(id), args, fuel)
}

pub(super) fn init(
    heap: &mut Heap,
    receiver: &Value,
    mut args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = *receiver else {
        return Err(Error::Script("expected an error object".into()));
    };
    if heap.descends(id, heap.prototypes[ERROR + AGGREGATE])? {
        let list = heap.new_array(Vec::new())?;
        if !heap.spread_native(&list, args.first().unwrap_or(&Value::Undefined), fuel)? {
            return Err(Error::Script("value is not iterable".into()));
        }
        heap.put_hidden(id, "errors", list)?;
        args = args.get(1..).unwrap_or_default();
    }
    if let Some(message) = args.first()
        && *message != Value::Undefined
    {
        let message = heap.string_value(message, fuel)?;
        heap.put_hidden(id, "message", Value::String(message.into()))?;
    }
    if let Some(options @ Value::Ref(source)) = args.get(1)
        && heap.has(*source, "cause")?
    {
        let cause = heap.get(options, "cause")?;
        if let Value::Ref(id) = cause
            && matches!(heap.node(id)?.kind, Kind::Getter(..))
        {
            return Err(Error::Script("expected a plain cause".into()));
        }
        heap.put_hidden(id, "cause", cause)?;
    }
    heap.put_hidden(id, "stack", Value::String("".into()))?;
    Ok(receiver.clone())
}

fn to_string(
    heap: &mut Heap,
    receiver: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = *receiver else {
        return Err(Error::Script("expected an error object".into()));
    };
    let mut text = String::new();
    heap.append_error(id, &mut text, &mut Vec::new(), fuel)?;
    Ok(Value::String(text.into()))
}

fn class(error: &Error) -> usize {
    let message = match error {
        Error::StackLimit => return RANGE,
        Error::Unsupported(what) if what == "regular expression syntax" => return SYNTAX,
        Error::Unsupported(_) => return TYPE,
        Error::Script(message) => message,
        _ => return 0,
    };
    let starts = |words: &[&str]| words.iter().any(|word| message.starts_with(word));
    if message.ends_with(" is not defined") {
        REFERENCE
    } else if starts(&["invalid regular", "duplicate or", "incomplete regex"])
        || starts(&["invalid BigInt"])
        || message.contains(" at line ")
    {
        SYNTAX
    } else if starts(&[
        "invalid array",
        "invalid time",
        "invalid repeat",
        "BigInt out",
    ]) || starts(&["radix must", "digits must", "buffer offset", "too many"])
        || message == "prototype chain is too long"
    {
        RANGE
    } else if starts(&["cannot ", "expected ", "not a ", "invalid ", "missing "])
        || message.contains(" must be ")
        || message.contains(" cannot ")
        || message.contains(" requires a ")
        || message.ends_with(" is not a function")
        || message.ends_with(" is not iterable")
    {
        TYPE
    } else {
        0
    }
}

impl Heap {
    pub(super) fn errors(&mut self) -> Result<(), Error> {
        for (index, (name, native)) in CLASSES.into_iter().enumerate() {
            let prototype = self.alloc(match index {
                0 => Kind::Object,
                _ => Kind::Instance(self.prototypes[ERROR]),
            })?;
            self.prototypes[ERROR + index] = prototype;
            let constructor = self.alloc(Kind::Native(native, None))?;
            self.put(0, name, Value::Ref(constructor), true)?;
            self.put(constructor, "prototype", Value::Ref(prototype), false)?;
            self.put_hidden(prototype, "constructor", Value::Ref(constructor))?;
            self.put_hidden(prototype, "name", Value::String(name.into()))?;
            self.put_hidden(prototype, "message", Value::String("".into()))?;
        }
        let text = self.alloc(Kind::Native(to_string, None))?;
        self.put_hidden(self.prototypes[ERROR], "toString", Value::Ref(text))
    }

    pub(super) fn put_hidden(&mut self, id: usize, key: &str, value: Value) -> Result<(), Error> {
        self.put(id, key, value, true)?;
        self.node_mut(id)?.fields.configure(key, false, true);
        Ok(())
    }

    pub(super) fn append_error(
        &self,
        id: usize,
        out: &mut String,
        parents: &mut Vec<usize>,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        if parents.len() >= 32 {
            return Err(Error::StackLimit);
        }
        parents.push(id);
        let error = Value::Ref(id);
        let start = out.len();
        match self.get(&error, "name")? {
            Value::Undefined => out.push_str("Error"),
            name => self.append_string(&name, out, parents, fuel)?,
        }
        let named = out.len();
        if named > start {
            out.push_str(": ");
        }
        let empty = out.len();
        match self.get(&error, "message")? {
            Value::Undefined => {}
            message => self.append_string(&message, out, parents, fuel)?,
        }
        if out.len() == empty {
            out.truncate(named);
        }
        parents.pop();
        Ok(())
    }

    pub(super) fn caught(&mut self, error: &Error) -> Result<Value, Error> {
        let id = self.alloc(Kind::Instance(self.prototypes[ERROR + class(error)]))?;
        let text = error.to_string();
        let message = Value::String(text.as_str().into());
        let value = init(self, &Value::Ref(id), &[message], &mut (0..16))?;
        if matches!(
            text.as_str(),
            "btoa takes Latin-1 text only" | "atob got invalid base64"
        ) {
            self.put_hidden(id, "name", Value::String("InvalidCharacterError".into()))?;
        }
        Ok(value)
    }

    pub(super) fn thrown_text(&self, value: &Value, fallback: &str) -> Str {
        match value {
            Value::Ref(id)
                if let Ok(node) = self.node(*id)
                    && let Kind::Symbol(_, desc) = &node.kind =>
            {
                symbols::format(desc.as_ref())
            }
            Value::Ref(id) if matches!(self.descends(*id, self.prototypes[ERROR]), Ok(true)) => {
                self.string_value(value, &mut (0..64))
                    .map_or_else(|_| fallback.into(), Str::from)
            }
            _ => value.text().unwrap_or_else(|_| fallback.into()),
        }
    }
}
