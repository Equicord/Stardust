use super::{
    ARRAY, Array, BOOLEAN, BUILTINS, DATE, ERROR, Error, FIELD_BYTES, Heap, Kind, Native, OBJECT,
    REGEXP, STRING, Str, Value, properties,
};
use std::ops::Range;

type Fuel = Range<u64>;

pub(super) fn inherited(key: &str) -> bool {
    matches!(
        key,
        "constructor" | "hasOwnProperty" | "isPrototypeOf" | "toString" | "valueOf"
    )
}

fn object(heap: &mut Heap, _: &Value, args: &[Value], _: &mut Fuel) -> Result<Value, Error> {
    match args.first() {
        None | Some(Value::Undefined | Value::Null) => Ok(Value::Ref(heap.alloc(Kind::Object)?)),
        Some(value @ (Value::Ref(_) | Value::Bytes(_))) => Ok(value.clone()),
        Some(_) => Err(Error::Script(
            "cannot turn a primitive into an object".into(),
        )),
    }
}

fn array(heap: &mut Heap, _: &Value, args: &[Value], _: &mut Fuel) -> Result<Value, Error> {
    let [Value::Number(len)] = args else {
        return heap.new_array(args.iter().cloned().map(Some).collect());
    };
    if len.fract() != 0.0 || !(0.0..=u32::MAX as f64).contains(len) {
        return Err(Error::Script("invalid array length".into()));
    }
    Ok(Value::Ref(heap.alloc(Kind::Array(Array {
        items: Vec::new(),
        len: *len as usize,
    }))?))
}

fn has_own(heap: &mut Heap, this: &Value, args: &[Value], fuel: &mut Fuel) -> Result<Value, Error> {
    let key = args.first().cloned().unwrap_or(Value::Undefined);
    properties::has_own(heap, this, &[this.clone(), key], fuel)
}

fn is_prototype_of(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    _: &mut Fuel,
) -> Result<Value, Error> {
    Ok(Value::Bool(match (this, args.first()) {
        (Value::Ref(prototype), Some(Value::Ref(id))) => heap.descends(*id, *prototype)?,
        _ => false,
    }))
}

fn value_of(_: &mut Heap, this: &Value, _: &[Value], _: &mut Fuel) -> Result<Value, Error> {
    match this {
        Value::Undefined | Value::Null => Err(Error::Script("expected object".into())),
        _ => Ok(this.clone()),
    }
}

fn to_string(heap: &mut Heap, this: &Value, _: &[Value], _: &mut Fuel) -> Result<Value, Error> {
    Ok(Value::String(heap.tagged(this)?))
}

fn text(heap: &mut Heap, this: &Value, _: &[Value], fuel: &mut Fuel) -> Result<Value, Error> {
    Ok(Value::String(heap.string_value(this, fuel)?.into()))
}

impl Heap {
    pub(super) fn object_prototype(&mut self) -> Result<(), Error> {
        let prototype = self.alloc(Kind::Object)?;
        self.prototypes[OBJECT] = prototype;
        for (name, native) in [
            ("hasOwnProperty", has_own as Native),
            ("isPrototypeOf", is_prototype_of),
            ("toString", to_string),
            ("valueOf", value_of),
        ] {
            let id = self.alloc(Kind::Native(native, None))?;
            self.put_hidden(prototype, name, Value::Ref(id))?;
        }
        for (name, native) in [("Object", object as Native), ("Array", array)] {
            let id = self.alloc(Kind::Native(native, None))?;
            self.put(0, name, Value::Ref(id), false)?;
            if name == "Array" {
                let is_array = self.alloc(Kind::Builtin("isArray"))?;
                self.put(id, "isArray", Value::Ref(is_array), false)?;
            }
        }
        Ok(())
    }

    pub(super) fn builtin_prototypes(&mut self) -> Result<(), Error> {
        for (slot, name) in BUILTINS.into_iter().enumerate() {
            let Value::Ref(constructor) = self.property(&Value::Ref(0), name)? else {
                return Err(Error::InvalidBytecode);
            };
            let prototype = match self.prototype_of(constructor)? {
                Some(prototype) => prototype,
                None => {
                    let prototype = match slot {
                        OBJECT => self.prototypes[OBJECT],
                        _ => self.alloc(Kind::Object)?,
                    };
                    self.charge(FIELD_BYTES + "prototype".len())?;
                    let fields = &mut self.node_mut(constructor)?.fields;
                    fields.push("prototype".into(), Value::Ref(prototype), false);
                    prototype
                }
            };
            self.prototypes[slot] = prototype;
            let mut added = vec![("constructor", constructor)];
            if matches!(slot, ARRAY | STRING | DATE | BOOLEAN | REGEXP)
                || name.ends_with("Array") && slot < ERROR
            {
                added.push(("toString", self.alloc(Kind::Native(text, None))?));
            }
            for (name, id) in added {
                if !self.node(prototype)?.fields.contains(name) {
                    self.charge(FIELD_BYTES + name.len())?;
                    let fields = &mut self.node_mut(prototype)?.fields;
                    fields.push(name.into(), Value::Ref(id), true);
                    fields.configure(name, false, true);
                }
            }
        }
        self.node_mut(self.prototypes[OBJECT])?.frozen = true;
        Ok(())
    }

    pub(super) fn builtin_prototype(&self, name: &str) -> usize {
        let slot = BUILTINS.iter().position(|builtin| *builtin == name);
        self.prototypes[slot.unwrap_or(OBJECT)]
    }

    pub(super) fn tagged(&self, value: &Value) -> Result<Str, Error> {
        if let Value::Ref(id) = value
            && let Some(tag) = self.symbol_tag(*id)?
        {
            return Ok(format!("[object {tag}]").into());
        }
        let tag = match value {
            Value::Undefined => "Undefined",
            Value::Null => "Null",
            Value::Bool(_) => "Boolean",
            Value::Number(_) => "Number",
            Value::BigInt(_) => "BigInt",
            Value::String(_) => "String",
            Value::Bytes(_) => "Uint8Array",
            Value::Ref(id) => match &self.node(*id)?.kind {
                Kind::Array(_) => "Array",
                Kind::DateValue(_) => "Date",
                Kind::Map(map) if map.is_set() => "Set",
                Kind::Map(_) => "Map",
                Kind::Promise(_) | Kind::Pending(_) => "Promise",
                Kind::Buffer(_) => "ArrayBuffer",
                Kind::View(view) => view.name,
                Kind::WeakMap(_) => "WeakMap",
                Kind::WeakSet(_) => "WeakSet",
                Kind::WeakRef(_) => "WeakRef",
                Kind::FinalizationRegistry(_) => "FinalizationRegistry",
                Kind::Symbol(..) => "Symbol",
                Kind::Iterator(iter) => iter.tag,
                Kind::UrlValue => "URL",
                Kind::ParamsValue(_) => "URLSearchParams",
                Kind::Instance(parent) if *parent == self.prototypes[REGEXP] => "RegExp",
                Kind::Instance(_) if self.descends(*id, self.prototypes[ERROR])? => "Error",
                _ if self.type_of(value)? == "function" => "Function",
                _ => "Object",
            },
        };
        Ok(format!("[object {tag}]").into())
    }
}
