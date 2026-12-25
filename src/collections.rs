use super::{Error, Heap, ITEM_BYTES, Kind, Value, symbols};
use std::ops::Range;

pub(super) fn spend(fuel: &mut Range<u64>, count: usize) -> Result<(), Error> {
    if count as u64 > fuel.end - fuel.start {
        return Err(Error::InstructionLimit);
    }
    fuel.start += count as u64;
    Ok(())
}

impl Heap {
    pub(super) fn append(&mut self, target: &Value, value: &Value) -> Result<(), Error> {
        let Value::Ref(id) = target else {
            return Err(Error::InvalidBytecode);
        };
        let len = self.array(*id)?.len;
        if len >= u32::MAX as usize {
            return Err(Error::Script("invalid array length".into()));
        }
        self.put_item(*id, len, value.clone())
    }

    pub(super) fn spread_array(
        &mut self,
        target: &Value,
        source: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        match source {
            Value::Ref(id)
                if matches!(
                    self.node(*id)?.kind,
                    Kind::Array(_)
                        | Kind::View(super::buffers::View {
                            name: "Uint8Array" | "Uint16Array" | "Uint32Array" | "Int32Array",
                            ..
                        })
                ) =>
            {
                let len = self.length(source)?;
                spend(fuel, len)?;
                if len > self.remaining / ITEM_BYTES {
                    return Err(Error::HeapLimit);
                }
                for i in 0..len {
                    let item = self.item(source, i)?;
                    self.append(target, &item)?;
                }
            }
            Value::Bytes(bytes) => {
                spend(fuel, bytes.len())?;
                for byte in bytes.iter() {
                    self.append(target, &Value::Number((*byte).into()))?;
                }
            }
            Value::String(text) => {
                for ch in text.chars() {
                    spend(fuel, 1)?;
                    self.append(target, &Value::String(ch.to_string().into()))?;
                }
            }
            _ => return Err(Error::Script("value is not iterable".into())),
        }
        Ok(())
    }

    pub(super) fn spread_object(
        &mut self,
        target: &Value,
        source: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        let Value::Ref(target) = target else {
            return Err(Error::InvalidBytecode);
        };
        match source {
            Value::Ref(id) => {
                let node = self.node(*id)?;
                if let Kind::View(view) = node.kind {
                    if view.name != "DataView" {
                        spend(fuel, view.len())?;
                        for i in 0..view.len() {
                            self.put(*target, i.to_string().as_str(), view.read(self, i)?, true)?
                        }
                    }
                    return Ok(());
                }
                spend(fuel, node.fields.len())?;
                let keys: Vec<_> = node
                    .fields
                    .iter()
                    .filter(|field| field.enumerable)
                    .map(|field| (field.key.clone(), field.symbol))
                    .collect();
                if let Kind::Array(array) = &node.kind {
                    let count = array.items.len();
                    spend(fuel, count)?;
                    for i in 0..count {
                        if let Some(Some(value)) = self.array(*id)?.items.get(i).cloned() {
                            self.put(*target, i.to_string().as_str(), value, true)?;
                        }
                    }
                }
                for (key, symbol) in keys {
                    if symbol {
                        let sym = symbols::SymbolKey(key);
                        let value = self.inherited(*id, &sym)?;
                        self.put_field(*target, &sym, value, true)?;
                    } else {
                        let value = self.get(source, &key)?;
                        self.member(&super::Op::Define(true), *target, &key, value)?;
                    }
                }
            }
            Value::Bytes(bytes) => {
                spend(fuel, bytes.len())?;
                for (i, byte) in bytes.iter().enumerate() {
                    self.put(
                        *target,
                        i.to_string().as_str(),
                        Value::Number((*byte).into()),
                        true,
                    )?;
                }
            }
            Value::String(text) => {
                for (i, ch) in text.chars().enumerate() {
                    spend(fuel, 1)?;
                    if ch.len_utf16() != 1 {
                        return Err(Error::Unsupported("surrogate property".into()));
                    }
                    self.put(
                        *target,
                        i.to_string().as_str(),
                        Value::String(ch.to_string().into()),
                        true,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
