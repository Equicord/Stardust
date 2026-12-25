use super::{Error, FIELD_BYTES, Heap, Kind, Str, Value, array_index, collections::spend, freed};
use super::{Native, properties};
use std::ops::Range;

pub(super) const HELPERS: &[(&str, Native)] = &[
    ("proxyParts", parts),
    ("refuse", refuse),
    ("removeField", remove),
];

impl Heap {
    pub(super) fn is_proxy(&self, value: &Value) -> Result<bool, Error> {
        Ok(matches!(value, Value::Ref(id) if matches!(self.node(*id)?.kind, Kind::Proxy(..))))
    }

    pub(super) fn remove(
        &mut self,
        source: &Value,
        key: &Str,
        fuel: &mut Range<u64>,
    ) -> Result<bool, Error> {
        let args = [source.clone(), Value::String(key.clone())];
        if properties::has_own(self, &Value::Undefined, &args, fuel)? == Value::Bool(false) {
            return Ok(true);
        }
        let Value::Ref(id) = *source else {
            return Ok(false);
        };
        let node = self.node(id)?;
        match &node.kind {
            _ if node.frozen => return Ok(false),
            Kind::View(_) | Kind::UrlValue | Kind::ParamsValue(_) => return Ok(false),
            Kind::Closure(..) if key == "prototype" => return Ok(false),
            Kind::Array(_) if key == "length" => return Ok(false),
            Kind::Array(array) => {
                if let Some(index) = array_index(key)
                    && let Some(Some(value)) = array.items.get(index)
                {
                    self.remaining += freed(value);
                    self.array_mut(id)?.items[index] = None;
                    return Ok(true);
                }
            }
            _ => {}
        }
        let index = node.fields.find(key).ok_or(Error::InvalidBytecode)?;
        let field = node.fields.at(index).ok_or(Error::InvalidBytecode)?;
        if !field.configurable {
            return Ok(false);
        }
        let refund = FIELD_BYTES + key.len() + freed(&field.value);
        spend(fuel, node.fields.len())?;
        self.node_mut(id)?.fields.remove(index);
        self.remaining += refund;
        Ok(true)
    }

    pub(super) fn next_key(
        &self,
        stack: &mut [Value],
        fuel: &mut Range<u64>,
    ) -> Result<Option<Value>, Error> {
        let [.., source, Value::Ref(keys), Value::Number(index)] = stack else {
            return Err(Error::InvalidBytecode);
        };
        let keys = &self.array(*keys)?.items;
        while let Some(Some(Value::String(key))) = keys.get(*index as usize) {
            *index += 1.0;
            let present = match &*source {
                Value::Ref(id) => self.is_proxy(source)? || self.has(*id, key)?,
                _ => true,
            };
            if present {
                return Ok(Some(Value::String(key.clone())));
            }
            spend(fuel, 1)?;
        }
        Ok(None)
    }
}

fn remove(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let [source, key] = args else {
        return Err(Error::InvalidBytecode);
    };
    Ok(Value::Bool(heap.remove(source, &key.text()?, fuel)?))
}

fn parts(heap: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    if let [Value::Ref(id)] = args
        && let Kind::Proxy(target, handler) = heap.node(*id)?.kind
    {
        return heap.new_array(vec![Some(Value::Ref(target)), Some(Value::Ref(handler))]);
    }
    Ok(Value::Undefined)
}

fn refuse(_: &mut Heap, _: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    let message = args.first().ok_or(Error::InvalidBytecode)?.text()?;
    Err(Error::Script(message.to_string()))
}
