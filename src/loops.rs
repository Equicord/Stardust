use super::{Array, Error, Heap, ITEM_BYTES, Kind, Value, arrays, collections::spend, payload};
use crate::{
    Program,
    bytecode::{Bytecode, Function, Loop, Op},
};
use oxc_syntax::operator::BinaryOperator;
use std::ops::Range;

const RUN: usize = 64;
const STEP_FUEL: usize = 4;
const STATE: usize = 6;
const SORT_STATE: usize = 8;

pub(super) const METHODS: &[(&str, Loop)] = &[
    ("sort", Loop::Sort),
    ("findIndex", Loop::FindIndex),
    ("map", Loop::Map),
    ("filter", Loop::Filter),
    ("reduce", Loop::Reduce),
    ("forEach", Loop::ForEach),
    ("find", Loop::Find),
    ("findLast", Loop::FindLast),
    ("some", Loop::Some),
    ("every", Loop::Every),
];

pub(super) fn program(kind: Loop) -> Program {
    let count = match kind {
        Loop::Sort => 2,
        Loop::Reduce => 4,
        _ => 3,
    };
    let function = Function {
        globals: Vec::new(),
        params: 0,
        registers: 0,
        arrow: true,
        bind_this: false,
        is_async: false,
        rest: false,
        arguments: false,
        name: None,
        length: 0,
        code: vec![Op::Step(kind), Op::Call(count), Op::Step(kind), Op::Return].into(),
    };
    let code = Bytecode {
        functions: Box::new([function]),
        strings: Box::new([]),
        objects: Box::new([]),
    };
    Program(code.into(), 0)
}

impl Heap {
    pub(super) fn start_loop(
        &mut self,
        kind: Loop,
        this: Value,
        args: &[Value],
        stack: &mut Vec<Value>,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        let callback = args.first().cloned().unwrap_or(Value::Undefined);
        let zero = Value::Number(0.0);
        if kind == Loop::Sort {
            let source = arrays::sortable(self, &this, &callback, fuel)?;
            let len = self.length(&source)?;
            let merged = if callback == Value::Undefined { len } else { 0 };
            let mut items = Vec::new();
            if merged == 0 && len > RUN {
                self.charge(len * ITEM_BYTES)?;
                items.reserve_exact(len);
            }
            let target = Value::Ref(self.alloc(Kind::Array(Array { items, len }))?);
            let width = Value::Number(merged as f64);
            stack.extend([this, callback, source, target, width]);
            stack.extend([zero.clone(), zero.clone(), zero]);
            return Ok(());
        }
        let len = self.length(&this)?;
        let (kept, at) = match (kind, args.get(1)) {
            (Loop::Map | Loop::Filter, _) => (self.new_array(Vec::new())?, zero),
            (Loop::Reduce, Some(seed)) => (seed.clone(), zero),
            (Loop::Reduce, None) => (self.item(&this, 0)?, Value::Number(1.0)),
            _ => (Value::Undefined, zero),
        };
        let end = Value::Number(len as f64);
        stack.extend([this, callback, kept, Value::Undefined, at, end]);
        Ok(())
    }

    pub(super) fn step_loop(
        &mut self,
        kind: Loop,
        stack: &mut Vec<Value>,
        base: usize,
        fuel: &mut Range<u64>,
    ) -> Result<Option<Value>, Error> {
        spend(fuel, STEP_FUEL)?;
        if kind == Loop::Sort {
            return self.step_sort(stack, base, fuel);
        }
        let result = if stack.len() > base + STATE {
            stack.pop()
        } else {
            None
        };
        let [
            this,
            callback,
            kept,
            value,
            Value::Number(at),
            Value::Number(end),
        ] = &mut stack[base..]
        else {
            return Err(Error::InvalidBytecode);
        };
        if let Some(result) = result {
            match kind {
                Loop::Map => {
                    let id = arrays::receiver(self, kept)?;
                    self.put_item(id, *at as usize, result)?;
                }
                Loop::Reduce => *kept = result,
                Loop::Filter if result.truthy() => self.append(kept, value)?,
                Loop::Find | Loop::FindLast if result.truthy() => return Ok(Some(value.clone())),
                Loop::FindIndex if result.truthy() => return Ok(Some(Value::Number(*at))),
                Loop::Some if result.truthy() => return Ok(Some(Value::Bool(true))),
                Loop::Every if !result.truthy() => return Ok(Some(Value::Bool(false))),
                _ => {}
            }
            *at += 1.0;
        }
        if *at >= *end {
            return Ok(Some(match kind {
                Loop::FindIndex => Value::Number(-1.0),
                Loop::Some => Value::Bool(false),
                Loop::Every => Value::Bool(true),
                _ => kept.clone(),
            }));
        }
        let index = if kind == Loop::FindLast {
            *end - 1.0 - *at
        } else {
            *at
        };
        let item = self.item(this, index as usize)?;
        if matches!(kind, Loop::Filter | Loop::Find | Loop::FindLast) {
            *value = item.clone();
        }
        let (callback, this) = (callback.clone(), this.clone());
        if kind == Loop::Reduce {
            let total = std::mem::replace(kept, Value::Undefined);
            stack.extend([callback, total, item, Value::Number(index), this]);
        } else {
            stack.extend([callback, item, Value::Number(index), this]);
        }
        Ok(None)
    }

    fn step_sort(
        &mut self,
        stack: &mut Vec<Value>,
        base: usize,
        fuel: &mut Range<u64>,
    ) -> Result<Option<Value>, Error> {
        let order = if stack.len() > base + SORT_STATE {
            stack.pop()
        } else {
            None
        };
        let less = match order {
            None => None,
            Some(Value::Number(order)) => Some(order < 0.0),
            Some(order) => {
                spend(fuel, payload(&order) / 64)?;
                let less = order.binary(BinaryOperator::LessThan, Value::Number(0.0))?;
                Some(less.truthy())
            }
        };
        let [
            this,
            compare,
            Value::Ref(source),
            Value::Ref(target),
            Value::Number(width),
            Value::Number(at),
            Value::Number(low),
            Value::Number(high),
        ] = &mut stack[base..]
        else {
            return Err(Error::InvalidBytecode);
        };
        let len = self.array(*source)?.len;
        let (mut size, mut next) = (*width as usize, *at as usize);
        let (mut left, mut right) = (*low as usize, *high as usize);
        if size == 0 {
            if let Some(less) = less {
                let middle = (left + right) / 2;
                if less {
                    right = middle;
                } else {
                    left = middle + 1;
                }
            }
            while left == right && next < len {
                spend(fuel, (next - left) / 16)?;
                self.array_mut(*source)?.items[left..=next].rotate_right(1);
                next += 1;
                (left, right) = (next - next % RUN, next);
            }
            if next == len {
                (size, next, left, right) = (RUN, 0, 0, RUN);
            }
        } else if let Some(less) = less {
            let taken = if less { &mut right } else { &mut left };
            let item = self.array_mut(*source)?.items[*taken].take();
            self.array_mut(*target)?.items.push(item);
            *taken += 1;
            next += 1;
        }
        let (a, b) = loop {
            if size == 0 {
                break (next, (left + right) / 2);
            }
            if size >= len {
                return arrays::replace(self, this, &Value::Ref(*source), fuel).map(Some);
            }
            let middle = (next - next % (2 * size) + size).min(len);
            let end = (middle + size).min(len);
            if left < middle && right < end {
                break (right, left);
            }
            spend(fuel, end - next)?;
            let mut items = std::mem::take(&mut self.array_mut(*source)?.items);
            for rest in [left..middle, right..end] {
                let moved = items[rest].iter_mut().map(Option::take);
                self.array_mut(*target)?.items.extend(moved);
            }
            next = end;
            if next == len {
                items.clear();
                (size, next) = (size * 2, 0);
            }
            self.array_mut(*source)?.items = items;
            if next == 0 {
                std::mem::swap(source, target);
            }
            (left, right) = (next, (next + size).min(len));
        };
        (*width, *at) = (size as f64, next as f64);
        (*low, *high) = (left as f64, right as f64);
        let items = &self.array(*source)?.items;
        let (Some(a), Some(b)) = (&items[a], &items[b]) else {
            return Err(Error::InvalidBytecode);
        };
        let args = [compare.clone(), a.clone(), b.clone()];
        stack.extend(args);
        Ok(None)
    }
}
