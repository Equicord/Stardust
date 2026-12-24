use super::{Error, Heap, Kind, Value};
use std::ops::Range;

fn spend(fuel: &mut Range<u64>, count: usize) -> Result<(), Error> {
    if count as u64 > fuel.end - fuel.start {
        return Err(Error::InstructionLimit);
    }
    fuel.start += count as u64;
    Ok(())
}

impl Heap {
    pub(super) fn append(&mut self, target: &Value, value: &Value) -> Result<(), Error> {
        let (Value::Ref(id), Value::Number(len)) = (target, self.get(target, "length")?) else {
            return Err(Error::InvalidBytecode);
        };
        if len >= u32::MAX as f64 {
            return Err(Error::Script("invalid array length".into()));
        }
        self.put(*id, &(len as u32).to_string(), value.clone(), true)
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
                    Kind::Array
                        | Kind::View(super::buffers::View {
                            name: "Uint8Array" | "Uint32Array" | "Int32Array",
                            ..
                        })
                ) =>
            {
                let Value::Number(len) = self.get(source, "length")? else {
                    return Err(Error::InvalidBytecode);
                };
                let len = len as usize;
                spend(fuel, len)?;
                if len > self.remaining / 128 {
                    return Err(Error::HeapLimit);
                }
                for i in 0..len {
                    let item = self.get(source, &i.to_string())?;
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
                            self.put(*target, &i.to_string(), view.read(self, i)?, true)?
                        }
                    }
                    return Ok(());
                }
                spend(fuel, node.fields.len())?;
                let array = matches!(node.kind, Kind::Array);
                let keys: Vec<_> = node
                    .fields
                    .keys()
                    .filter(|k| !array || k.as_ref() != "length")
                    .cloned()
                    .collect();
                for key in keys {
                    self.put_key(*target, key.clone(), self.get(source, &key)?, true)?;
                }
            }
            Value::Bytes(bytes) => {
                spend(fuel, bytes.len())?;
                for (i, byte) in bytes.iter().enumerate() {
                    self.put(*target, &i.to_string(), Value::Number((*byte).into()), true)?;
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
                        &i.to_string(),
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
