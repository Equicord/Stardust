use super::{Error, FIELD_BYTES, Heap, Kind, Str, Value, array_index, freed, payload};
use std::ops::Range;

type Accessor = (Option<usize>, Option<usize>);

pub(super) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
        }
        _ => a == b,
    }
}

impl Heap {
    pub(super) fn accessor(&self, value: &Value) -> Result<Option<Accessor>, Error> {
        if let Value::Ref(id) = value
            && let Kind::Getter(get, set) = self.node(*id)?.kind
        {
            return Ok(Some((get, set)));
        }
        Ok(None)
    }

    pub(super) fn setter(&self, id: usize, key: &Str) -> Result<Option<usize>, Error> {
        let fields = &self.node(id)?.fields;
        let field = match fields.find(key) {
            Some(index) => fields.at(index),
            None => self.inherited_field(id, key)?,
        };
        match field {
            Some(field) if !field.mutable => {
                Ok(self.accessor(&field.value)?.and_then(|(_, set)| set))
            }
            _ => Ok(None),
        }
    }

    fn function(&self, value: Option<Value>, name: &str) -> Result<Option<Option<usize>>, Error> {
        match value {
            None => Ok(None),
            Some(Value::Undefined) => Ok(Some(None)),
            Some(Value::Ref(id)) if self.type_of(&Value::Ref(id))? == "function" => {
                Ok(Some(Some(id)))
            }
            _ => Err(Error::Script(format!("{name} must be a function"))),
        }
    }
}

pub(super) fn define(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let [Value::Ref(id), key, Value::Ref(descriptor), quiet @ ..] = args else {
        return Err(Error::Script("expected object".into()));
    };
    let id = *id;
    let key = key.text()?;
    let given = &heap.node(*descriptor)?.fields;
    let flag = |name: &str| given.get(name).map(Value::truthy);
    let (enumerable, configurable, writable) =
        (flag("enumerable"), flag("configurable"), flag("writable"));
    let value = given.get("value").cloned();
    let get = heap.function(given.get("get").cloned(), "get")?;
    let set = heap.function(given.get("set").cloned(), "set")?;
    let accessor = get.is_some() || set.is_some();
    let data = value.is_some() || writable.is_some();
    if accessor && data {
        return Err(Error::Script(
            "a property cannot have both accessors and a value".into(),
        ));
    }

    let node = heap.node(id)?;
    match node.kind {
        Kind::Proxy(..) | Kind::View(_) | Kind::UrlValue => {
            return Err(Error::Script(format!("cannot define {key} on this object")));
        }
        Kind::Array(_) if key == "length" => {
            return Err(Error::Script("cannot define array length".into()));
        }
        Kind::Array(_) if let Some(index) = array_index(&key) => {
            let exists = heap.has(id, &key)?;
            if accessor
                || ![enumerable, configurable, writable]
                    .iter()
                    .all(|flag| flag.unwrap_or(exists))
            {
                return Err(Error::Script(
                    "array elements must be writable, enumerable and configurable values".into(),
                ));
            }
            if value.is_some() || !exists {
                heap.put_item(id, index, value.unwrap_or(Value::Undefined))?;
            }
            return Ok(args[0].clone());
        }
        _ => {}
    }

    let old = node
        .fields
        .find(&key)
        .and_then(|index| node.fields.at(index));
    let current = match old {
        Some(field) => heap.accessor(&field.value)?,
        None => None,
    };
    let allowed = match old {
        None => !node.frozen,
        Some(field) if field.configurable && !node.frozen => true,
        Some(field) => {
            configurable != Some(true)
                && enumerable.is_none_or(|flag| flag == field.enumerable)
                && match current {
                    Some((getter, setter)) => {
                        !data
                            && get.is_none_or(|get| get == getter)
                            && set.is_none_or(|set| set == setter)
                    }
                    None => {
                        !accessor
                            && ((field.mutable && !node.frozen)
                                || (writable != Some(true)
                                    && value.as_ref().is_none_or(|v| same(v, &field.value))))
                    }
                }
        }
    };
    if !allowed && !quiet.is_empty() {
        return Ok(Value::Bool(false));
    }
    if !allowed {
        return Err(Error::Script(format!("cannot define {key}")));
    }

    let enumerable = enumerable.unwrap_or(old.is_some_and(|field| field.enumerable));
    let configurable = configurable.unwrap_or(old.is_some_and(|field| field.configurable));
    let cost = if old.is_some() {
        0
    } else {
        FIELD_BYTES + key.len()
    };
    let refund = old.map_or(0, |field| freed(&field.value));
    let (value, mutable) = if accessor || (current.is_some() && !data) {
        let (getter, setter) = current.unwrap_or_default();
        let kind = Kind::Getter(get.unwrap_or(getter), set.unwrap_or(setter));
        (Value::Ref(heap.alloc(kind)?), false)
    } else {
        let kept = old.filter(|_| current.is_none());
        (
            value
                .or_else(|| kept.map(|field| field.value.clone()))
                .unwrap_or(Value::Undefined),
            writable.unwrap_or(kept.is_some_and(|field| field.mutable)),
        )
    };
    heap.charge(cost + payload(&value))?;
    heap.remaining += refund;
    let fields = &mut heap.node_mut(id)?.fields;
    fields.insert(key.clone(), value, mutable);
    fields.configure(&key, enumerable, configurable);
    Ok(args[0].clone())
}

pub(super) fn has_own(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let source = args.first().unwrap_or(&Value::Undefined);
    if matches!(source, Value::Undefined | Value::Null) {
        return Err(Error::Script("expected object".into()));
    }
    let key: Str = args.get(1).unwrap_or(&Value::Undefined).text()?;
    let below = |len: usize| array_index(&key).is_some_and(|index| index < len);
    Ok(Value::Bool(match source {
        Value::Ref(id) => {
            let mut id = *id;
            while let Kind::Proxy(target, _) = heap.node(id)?.kind {
                fuel.next().ok_or(Error::InstructionLimit)?;
                id = target;
            }
            match heap.node(id)?.kind {
                Kind::View(view) => view.name != "DataView" && below(view.len()),
                _ => heap.has(id, &key)?,
            }
        }
        Value::String(text) => key == "length" || below(text.units()),
        Value::Bytes(bytes) => below(bytes.len()),
        _ => false,
    }))
}
