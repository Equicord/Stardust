use super::{Error, FIELD_BYTES, Heap, Kind, Name, Native, Str, Value};
use std::ops::Range;

pub(super) const ITERATOR: u64 = 0;
pub(super) const TO_STRING_TAG: u64 = 1;
pub(super) const WELL_KNOWN: [(u64, &str); 8] = [
    (ITERATOR, "iterator"),
    (TO_STRING_TAG, "toStringTag"),
    (2, "asyncIterator"),
    (3, "hasInstance"),
    (4, "toPrimitive"),
    (5, "species"),
    (6, "isConcatSpreadable"),
    (7, "unscopables"),
];

pub(super) struct SymbolKey(pub Str);

pub(super) fn key(id: u64) -> SymbolKey {
    SymbolKey(format!("\0sym:{id}").into())
}

pub(super) fn format(desc: Option<&Str>) -> Str {
    match desc {
        Some(text) => format!("Symbol({text})").into(),
        None => "Symbol()".into(),
    }
}

impl Name for SymbolKey {
    fn text(&self) -> &str {
        &self.0
    }

    fn hash(&self) -> u32 {
        self.0.cached_hash()
    }

    fn same(&self, field: &super::fields::Field) -> bool {
        field.symbol && Str::same(&self.0, &field.key)
    }

    fn names(&self, field: &super::fields::Field) -> bool {
        field.symbol && field.key == self.0
    }

    fn owned(&self) -> Str {
        self.0.clone()
    }

    fn is_symbol(&self) -> bool {
        true
    }
}

fn to_string(
    heap: &mut Heap,
    receiver: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("expected a Symbol".into()));
    };
    let Kind::Symbol(_, desc) = &heap.node(*id)?.kind else {
        return Err(Error::Script("expected a Symbol".into()));
    };
    Ok(Value::String(format(desc.as_ref())))
}

fn value_of(
    heap: &mut Heap,
    receiver: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("expected a Symbol".into()));
    };
    if !matches!(heap.node(*id)?.kind, Kind::Symbol(..)) {
        return Err(Error::Script("expected a Symbol".into()));
    }
    Ok(receiver.clone())
}

fn symbol_for(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let arg = args.first().unwrap_or(&Value::Undefined);
    let text: Str = heap.string_value(arg, fuel)?.into();
    if let Some(&id) = heap.symbol_registry.get(&text) {
        return Ok(Value::Ref(id));
    }
    heap.charge(FIELD_BYTES + text.len())?;
    let id = heap.new_symbol(Some(text.clone()))?;
    heap.symbol_registry.insert(text, id);
    Ok(Value::Ref(id))
}

fn key_for(heap: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    let Some(Value::Ref(target)) = args.first() else {
        return Err(Error::Script("expected a Symbol".into()));
    };
    if !matches!(heap.node(*target)?.kind, Kind::Symbol(..)) {
        return Err(Error::Script("expected a Symbol".into()));
    }
    for (key, &id) in &heap.symbol_registry {
        if id == *target {
            return Ok(Value::String(key.clone()));
        }
    }
    Ok(Value::Undefined)
}

impl Heap {
    pub(super) fn symbols(&mut self) -> Result<(), Error> {
        let ctor = self.alloc(Kind::Builtin("Symbol"))?;
        self.put(0, "Symbol", Value::Ref(ctor), false)?;
        let proto = self.alloc(Kind::Object)?;
        self.put(ctor, "prototype", Value::Ref(proto), false)?;
        for (name, native) in [
            ("toString", to_string as Native),
            ("valueOf", value_of as Native),
        ] {
            let f = self.alloc(Kind::Native(native, None))?;
            self.put_hidden(proto, name, Value::Ref(f))?;
        }
        for (name, native) in [("for", symbol_for as Native), ("keyFor", key_for as Native)] {
            let f = self.alloc(Kind::Native(native, None))?;
            self.put_hidden(ctor, name, Value::Ref(f))?;
        }
        self.next_symbol = WELL_KNOWN.len() as u64;
        for (sym_id, name) in WELL_KNOWN {
            let desc = Str::from(format!("Symbol.{name}"));
            let id = self.alloc(Kind::Symbol(sym_id, Some(desc)))?;
            self.put(ctor, name, Value::Ref(id), false)?;
            self.node_mut(ctor)?.fields.configure(name, false, false);
        }
        Ok(())
    }

    pub(super) fn new_symbol(&mut self, desc: Option<Str>) -> Result<usize, Error> {
        let sym_id = self.next_symbol;
        self.next_symbol = self
            .next_symbol
            .checked_add(1)
            .ok_or_else(|| Error::Script("too many symbols".into()))?;
        if let Some(text) = &desc {
            self.charge(text.capacity())?;
        }
        self.alloc(Kind::Symbol(sym_id, desc))
    }

    pub(super) fn symbol_call(
        &mut self,
        args: &[Value],
        fuel: &mut Range<u64>,
    ) -> Result<Value, Error> {
        let desc = match args.first() {
            None | Some(Value::Undefined) => None,
            Some(value) => Some(self.string_value(value, fuel)?.into()),
        };
        Ok(Value::Ref(self.new_symbol(desc)?))
    }

    pub(super) fn symbol_id(&self, value: &Value) -> Result<Option<u64>, Error> {
        if let Value::Ref(id) = value
            && let Kind::Symbol(sym_id, _) = self.node(*id)?.kind
        {
            return Ok(Some(sym_id));
        }
        Ok(None)
    }

    pub(super) fn is_symbol(&self, value: &Value) -> Result<bool, Error> {
        Ok(self.symbol_id(value)?.is_some())
    }

    pub(super) fn get_symbol(&self, receiver: &Value, sym_id: u64) -> Result<Value, Error> {
        let sym = key(sym_id);
        match receiver {
            Value::Ref(id) => match &self.node(*id)?.kind {
                Kind::Symbol(..) => self.inherited(self.builtin_prototype("Symbol"), &sym),
                _ => self.inherited(*id, &sym),
            },
            Value::String(_) => self.inherited(self.prototypes[super::STRING], &sym),
            Value::Number(_) => self.inherited(self.prototypes[super::NUMBER], &sym),
            Value::Bool(_) => self.inherited(self.prototypes[super::BOOLEAN], &sym),
            Value::Bytes(_) => self.inherited(self.builtin_prototype("Uint8Array"), &sym),
            Value::Null | Value::Undefined => Err(Error::Script("cannot read symbol".into())),
            _ => Ok(Value::Undefined),
        }
    }

    pub(super) fn symbol_tag(&self, id: usize) -> Result<Option<Str>, Error> {
        let sym = key(TO_STRING_TAG);
        match self.inherited(id, &sym)? {
            Value::String(tag) => Ok(Some(tag)),
            _ => Ok(None),
        }
    }

    pub(super) fn symbol_to_string_tag(&mut self) -> Result<(), Error> {
        for name in [
            "Map",
            "Set",
            "WeakMap",
            "WeakSet",
            "WeakRef",
            "FinalizationRegistry",
            "Promise",
            "Symbol",
        ] {
            let proto = self.builtin_prototype(name);
            let sym = key(TO_STRING_TAG);
            if !self.node(proto)?.fields.contains(&sym) {
                self.charge(FIELD_BYTES + sym.0.len())?;
                let fields = &mut self.node_mut(proto)?.fields;
                fields.push_symbol(sym.0.clone(), Value::String(name.into()), false);
                fields.configure(&sym, false, true);
            }
        }
        Ok(())
    }
}
