use super::{Error, Heap, Kind, Op, Value};
use std::{collections::HashSet, ops::Range};

impl Heap {
    pub(super) fn iteration_length(&self, source: &Value) -> Result<f64, Error> {
        let Value::Number(length) = self.get(source, "length")? else {
            return Err(Error::Script("TypeError: value is not iterable".into()));
        };
        Ok(if length.is_nan() {
            0.0
        } else {
            length.trunc().clamp(0.0, 9_007_199_254_740_991.0)
        })
    }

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
                    let length = self.iteration_length(&source)?;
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
        fuel: &mut Range<u64>,
    ) -> Result<Vec<Value>, Error> {
        match op {
            Op::Call(count) | Op::Invoke(count) => {
                let start = stack
                    .len()
                    .checked_sub(*count)
                    .ok_or(Error::InvalidBytecode)?;
                Ok(stack.split_off(start))
            }
            Op::CallSpread(_) => {
                let Some(Value::Ref(id)) = stack.pop() else {
                    return Err(Error::InvalidBytecode);
                };
                let node = self.node(id)?;
                if !matches!(node.kind, Kind::Array) {
                    return Err(Error::InvalidBytecode);
                }
                let mut args = Vec::new();
                let mut remaining = self.remaining;
                for (key, (value, _)) in &node.fields {
                    if key == "length" {
                        continue;
                    }
                    fuel.next().ok_or(Error::InstructionLimit)?;
                    remaining = remaining
                        .checked_sub(super::payload(value))
                        .ok_or(Error::HeapLimit)?;
                    args.push(value.clone());
                }
                self.remaining = remaining;
                Ok(args)
            }
            _ => Err(Error::InvalidBytecode),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_rest_rejects_nonnumeric_length_as_script_error() {
        let mut heap = Heap {
            remaining: 4096,
            ..Heap::default()
        };
        let id = heap.alloc(Kind::Object).unwrap();
        heap.put(id, "length", Value::String("bad".into()), true)
            .unwrap();
        let mut stack = vec![Value::Ref(id), Value::Number(1.)];
        assert!(matches!(
            heap.rest(&Op::ArrayRest, &mut stack, &mut (0..10)),
            Err(Error::Script(message)) if message.starts_with("TypeError")
        ));
        heap.put(id, "length", Value::Number(2.9), true).unwrap();
        let mut stack = vec![Value::Ref(id), Value::Number(1.)];
        heap.rest(&Op::ArrayRest, &mut stack, &mut (0..10)).unwrap();
        assert_eq!(heap.get(&stack[0], "length").unwrap(), Value::Number(1.));
    }

    #[test]
    fn spread_keeps_the_source_alive_until_collection() {
        let mut heap = Heap {
            remaining: 4096,
            ..Heap::default()
        };
        heap.alloc(Kind::Scope(None)).unwrap();
        let id = heap.alloc(Kind::Array).unwrap();
        heap.put(id, "0", Value::Number(42.), true).unwrap();
        let source = Value::Ref(id);
        let args = heap
            .arguments(
                &Op::CallSpread(false),
                &mut vec![source.clone()],
                &mut (0..10),
            )
            .unwrap();
        assert_eq!(args, [Value::Number(42.)]);
        assert_eq!(heap.get(&source, "0").unwrap(), Value::Number(42.));
        heap.collect(None, &Value::Undefined, 4096).unwrap();
        assert!(matches!(heap.node(id), Err(Error::InvalidBytecode)));
    }
}
