use super::{Error, Heap, Kind, Native, Value, freed, payload};
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

const BUCKET_BYTES: usize = 48;
const ORDER_BYTES: usize = 64;

const MAP: &[(&str, Native)] = &[
    ("has", has),
    ("get", get),
    ("set", set),
    ("delete", delete),
    ("clear", clear),
];
const SET: &[(&str, Native)] = &[
    ("has", has),
    ("add", add),
    ("delete", delete),
    ("clear", clear),
];
type Methods = &'static [(&'static str, Native)];
pub(super) const GLOBALS: &[(&str, Methods)] = &[("Map", MAP), ("Set", SET)];

#[derive(Clone)]
struct Key(Value);

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Value::Number(a), Value::Number(b)) => a == b || (a.is_nan() && b.is_nan()),
            (Value::Bytes(a), Value::Bytes(b)) => Rc::ptr_eq(a, b),
            (a, b) => a == b,
        }
    }
}

impl Eq for Key {}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.0).hash(state);
        match &self.0 {
            Value::Undefined | Value::Null => {}
            Value::Bool(value) => value.hash(state),
            Value::Number(n) if n.is_nan() => f64::NAN.to_bits().hash(state),
            Value::Number(n) => (n + 0.0).to_bits().hash(state),
            Value::BigInt(n) => n.hash(state),
            Value::String(text) => text.hash(state),
            Value::Bytes(bytes) => Rc::as_ptr(bytes).hash(state),
            Value::Ref(id) => id.hash(state),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Map {
    set: bool,
    next: u64,
    entries: HashMap<Key, (u64, Value)>,
    order: BTreeMap<u64, Key>,
}

impl Map {
    pub fn new_set() -> Self {
        Self {
            set: true,
            ..Self::default()
        }
    }

    pub fn is_set(&self) -> bool {
        self.set
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn step(&self, from: u64) -> Option<(u64, Value, Value)> {
        let (at, key) = self.order.range(from..).next()?;
        let value = match self.entries.get(key) {
            Some((_, value)) if !self.set => value.clone(),
            _ => key.0.clone(),
        };
        Some((at + 1, key.0.clone(), value))
    }

    pub fn trace(&self, todo: &mut Vec<usize>) -> usize {
        let mut used = self.entries.capacity() * BUCKET_BYTES + self.order.len() * ORDER_BYTES;
        for (key, (_, value)) in &self.entries {
            for value in [&key.0, value] {
                used += payload(value);
                if let Value::Ref(id) = value {
                    todo.push(*id);
                }
            }
        }
        used
    }
}

fn map<'a>(heap: &'a Heap, value: &Value) -> Result<&'a Map, Error> {
    match value {
        Value::Ref(id) if let Kind::Map(map) = &heap.node(*id)?.kind => Ok(map),
        _ => Err(Error::Script("expected a Map or Set".into())),
    }
}

fn map_mut<'a>(heap: &'a mut Heap, value: &Value) -> Result<&'a mut Map, Error> {
    match value {
        Value::Ref(id) if let Kind::Map(map) = &mut heap.node_mut(*id)?.kind => Ok(map),
        _ => Err(Error::Script("expected a Map or Set".into())),
    }
}

fn key(args: &[Value]) -> Key {
    Key(match args.first() {
        None => Value::Undefined,
        Some(Value::Number(n)) => Value::Number(n + 0.0),
        Some(value) => value.clone(),
    })
}

fn insert(heap: &mut Heap, this: &Value, key: Key, value: Value) -> Result<Value, Error> {
    let old = map(heap, this)?.entries.get(&key);
    let refund = old.map_or(0, |entry| freed(&entry.1));
    let cost = match old {
        Some(_) => 0,
        None => 2 * BUCKET_BYTES + ORDER_BYTES + payload(&key.0),
    };
    heap.charge(cost + payload(&value))?;
    heap.remaining += refund;
    let map = map_mut(heap, this)?;
    match map.entries.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut entry) => entry.get_mut().1 = value,
        std::collections::hash_map::Entry::Vacant(entry) => {
            map.order.insert(map.next, entry.key().clone());
            entry.insert((map.next, value));
            map.next += 1;
        }
    }
    Ok(this.clone())
}

fn has(heap: &mut Heap, this: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    Ok(Value::Bool(
        map(heap, this)?.entries.contains_key(&key(args)),
    ))
}

fn get(heap: &mut Heap, this: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    Ok(map(heap, this)?
        .entries
        .get(&key(args))
        .map_or(Value::Undefined, |entry| entry.1.clone()))
}

fn set(heap: &mut Heap, this: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    let value = args.get(1).cloned().unwrap_or(Value::Undefined);
    insert(heap, this, key(args), value)
}

fn add(heap: &mut Heap, this: &Value, args: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    insert(heap, this, key(args), Value::Undefined)
}

fn delete(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let map = map_mut(heap, this)?;
    let Some((at, value)) = map.entries.remove(&key(args)) else {
        return Ok(Value::Bool(false));
    };
    let key = map.order.remove(&at).ok_or(Error::InvalidBytecode)?;
    heap.remaining += ORDER_BYTES + freed(&key.0) + freed(&value);
    Ok(Value::Bool(true))
}

fn clear(heap: &mut Heap, this: &Value, _: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    let map = map_mut(heap, this)?;
    map.entries = HashMap::new();
    map.order.clear();
    Ok(Value::Undefined)
}

pub(super) fn next(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let [this, Value::Number(from)] = args else {
        return Err(Error::InvalidBytecode);
    };
    let map = map(heap, this)?;
    let Some((next, k, v)) = map.step(*from as u64) else {
        return Ok(Value::Undefined);
    };
    let entry = [k, v, Value::Number(next as f64)];
    heap.new_array(entry.map(Some).into())
}

pub(super) fn add_item(heap: &mut Heap, this: &Value, item: Value) -> Result<(), Error> {
    insert(heap, this, key(&[item]), Value::Undefined)?;
    Ok(())
}

pub(super) fn set_item(heap: &mut Heap, this: &Value, k: Value, v: Value) -> Result<(), Error> {
    insert(heap, this, key(&[k]), v)?;
    Ok(())
}
