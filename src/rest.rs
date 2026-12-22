use super::{Error, Heap, Kind, Op, Value};
use std::{collections::HashSet, ops::Range};

impl Heap {
    pub(super) fn rest(
        &mut self,
        op: &Op,
        stack: &mut Vec<Value>,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        match op {
            Op::KeepKey => {
                let key = stack.last().ok_or(Error::InvalidBytecode)?.text()?;
                self.charge(key.len())?;
                let start = stack.len().checked_sub(3).ok_or(Error::InvalidBytecode)?;
                stack.insert(start, Value::String(key));
            }
            Op::ObjectRest(count) => {
                let source = stack.pop().ok_or(Error::InvalidBytecode)?;
                if matches!(source, Value::Null | Value::Undefined) {
                    return Err(Error::Script("cannot destructure null or undefined".into()));
                }
                let id = self.alloc(Kind::Object)?;
                let result = Value::Ref(id);
                self.spread_object(&result, &source, fuel)?;
                let mut excluded = HashSet::new();
                for _ in 0..*count {
                    let Some(Value::String(key)) = stack.pop() else {
                        return Err(Error::InvalidBytecode);
                    };
                    excluded.insert(key);
                }
                self.nodes[id]
                    .as_mut()
                    .ok_or(Error::InvalidBytecode)?
                    .fields
                    .retain(|key, _| !excluded.contains(key));
                stack.push(result);
            }
            Op::ArrayRest => {
                let Some(Value::Number(index)) = stack.pop() else {
                    return Err(Error::InvalidBytecode);
                };
                let source = stack.pop().ok_or(Error::InvalidBytecode)?;
                let id = self.alloc(Kind::Array)?;
                self.put(id, "length", Value::Number(0.), false)?;
                let result = Value::Ref(id);
                if index == 0.0 {
                    self.spread_array(&result, &source, fuel)?;
                } else {
                    let Value::Number(length) = self.get(&source, "length")? else {
                        return Err(Error::InvalidBytecode);
                    };
                    for i in index as usize..length as usize {
                        fuel.next().ok_or(Error::InstructionLimit)?;
                        self.append(&result, &self.get(&source, &i.to_string())?)?;
                    }
                }
                stack.push(result);
            }
            _ => return Err(Error::InvalidBytecode),
        }
        Ok(())
    }

    pub(super) fn arguments(
        &mut self,
        op: &Op,
        stack: &mut Vec<Value>,
        args: &mut Vec<Value>,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        args.clear();
        match op {
            Op::Call(count) | Op::Invoke(count) => {
                let start = stack
                    .len()
                    .checked_sub(*count)
                    .ok_or(Error::InvalidBytecode)?;
                args.extend(stack.drain(start..));
                Ok(())
            }
            Op::CallSpread(_) => {
                let Some(Value::Ref(id)) = stack.pop() else {
                    return Err(Error::InvalidBytecode);
                };
                let node = self.nodes[id].take().ok_or(Error::InvalidBytecode)?;
                self.free.push(id);
                if !matches!(node.kind, Kind::Array) {
                    return Err(Error::InvalidBytecode);
                }
                for (key, (value, _)) in node.fields {
                    if key == "length" {
                        continue;
                    }
                    fuel.next().ok_or(Error::InstructionLimit)?;
                    args.push(value);
                }
                Ok(())
            }
            _ => Err(Error::InvalidBytecode),
        }
    }
}
