use super::{Array, Error, Heap, Kind, Op, Value, symbols};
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
                let top = stack.last().ok_or(Error::InvalidBytecode)?.clone();
                let start = stack.len().checked_sub(3).ok_or(Error::InvalidBytecode)?;
                if self.is_symbol(&top)? {
                    stack.insert(start, top);
                } else {
                    let key = top.text()?;
                    self.charge(key.len())?;
                    stack.insert(start, Value::String(key));
                }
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
                let mut excluded_symbols = HashSet::new();
                for _ in 0..*count {
                    match stack.pop().ok_or(Error::InvalidBytecode)? {
                        Value::String(key) => {
                            excluded.insert(String::from(key));
                        }
                        val if let Some(sym_id) = self.symbol_id(&val)? => {
                            excluded_symbols.insert(String::from(symbols::key(sym_id).0));
                        }
                        _ => return Err(Error::InvalidBytecode),
                    }
                }
                self.node_mut(id)?.fields.retain(|field| {
                    if field.symbol {
                        !excluded_symbols.contains(field.key.as_str())
                    } else {
                        !excluded.contains(field.key.as_str())
                    }
                });
                stack.push(result);
            }
            Op::ArrayRest => {
                let Some(Value::Number(index)) = stack.pop() else {
                    return Err(Error::InvalidBytecode);
                };
                let source = stack.pop().ok_or(Error::InvalidBytecode)?;
                let id = self.alloc(Kind::Array(Array::default()))?;
                let result = Value::Ref(id);
                if let Value::Ref(iter_id) = source
                    && matches!(self.node(iter_id)?.kind, Kind::Iterator(_))
                {
                    while let Some(item) = self.step_iterator(iter_id, fuel)? {
                        self.append(&result, &item)?;
                    }
                } else if index == 0.0 {
                    self.spread_array(&result, &source, fuel)?;
                } else {
                    for i in index as usize..self.length(&source)? {
                        fuel.next().ok_or(Error::InstructionLimit)?;
                        self.append(&result, &self.item(&source, i)?)?;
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
                let Kind::Array(array) = node.kind else {
                    return Err(Error::InvalidBytecode);
                };
                for value in array.items {
                    fuel.next().ok_or(Error::InstructionLimit)?;
                    args.push(value.unwrap_or(Value::Undefined));
                }
                Ok(())
            }
            _ => Err(Error::InvalidBytecode),
        }
    }
}
