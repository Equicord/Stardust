use super::{Error, Heap, Kind, Native, Value, collections::spend, freed, payload};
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
    ("entries", entries),
    ("keys", keys),
    ("values", values),
];
const SET: &[(&str, Native)] = &[
    ("has", has),
    ("add", add),
    ("delete", delete),
    ("clear", clear),
    ("entries", entries),
    ("keys", keys),
    ("values", keys),
];
type Methods = &'static [(&'static str, Native)];
pub(super) const GLOBALS: &[(&str, Native, Methods)] =
    &[("Map", new_map, MAP), ("Set", new_set, SET)];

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
    pub fn is_set(&self) -> bool {
        self.set
    }

    pub fn len(&self) -> usize {
        self.entries.len()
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

fn list(
    heap: &mut Heap,
    this: &Value,
    fuel: &mut Range<u64>,
    read: impl Fn(&Key, &Value) -> Value,
) -> Result<Vec<Option<Value>>, Error> {
    let map = map(heap, this)?;
    spend(fuel, map.len())?;
    if map.len() > heap.remaining / super::ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    Ok(map
        .order
        .values()
        .map(|key| {
            let value = map.entries.get(key).map(|entry| &entry.1);
            Some(read(key, value.unwrap_or(&Value::Undefined)))
        })
        .collect())
}

fn keys(heap: &mut Heap, this: &Value, _: &[Value], fuel: &mut Range<u64>) -> Result<Value, Error> {
    let items = list(heap, this, fuel, |key, _| key.0.clone())?;
    heap.new_array(items)
}

fn values(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let items = list(heap, this, fuel, |_, value| value.clone())?;
    heap.new_array(items)
}

fn entries(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let keys = list(heap, this, fuel, |key, _| key.0.clone())?;
    let second = if map(heap, this)?.set {
        keys.clone()
    } else {
        list(heap, this, fuel, |_, value| value.clone())?
    };
    let mut pairs = Vec::with_capacity(keys.len());
    for (key, value) in keys.into_iter().zip(second) {
        pairs.push(Some(heap.new_array(vec![key, value])?));
    }
    heap.new_array(pairs)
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
    let Some((at, key)) = map.order.range(*from as u64..).next() else {
        return Ok(Value::Undefined);
    };
    let value = match map.entries.get(key) {
        Some((_, value)) if !map.set => value.clone(),
        _ => key.0.clone(),
    };
    let entry = [key.0.clone(), value, Value::Number((at + 1) as f64)];
    heap.new_array(entry.map(Some).into())
}

pub(super) fn iterate(
    heap: &mut Heap,
    source: &Value,
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    if map(heap, source)?.set {
        keys(heap, source, &[], fuel)
    } else {
        entries(heap, source, &[], fuel)
    }
}

fn create(
    heap: &mut Heap,
    args: &[Value],
    fuel: &mut Range<u64>,
    set: bool,
) -> Result<Value, Error> {
    let this = Value::Ref(heap.alloc(Kind::Map(Box::new(Map {
        set,
        ..Map::default()
    })))?);
    let source = match args.first() {
        None | Some(Value::Undefined | Value::Null) => return Ok(this),
        Some(source) if map(heap, source).is_ok() => iterate(heap, source, fuel)?,
        Some(source) => {
            let items = heap.new_array(Vec::new())?;
            heap.spread_array(&items, source, fuel)?;
            items
        }
    };
    for i in 0..heap.length(&source)? {
        spend(fuel, 1)?;
        let item = heap.item(&source, i)?;
        if set {
            insert(heap, &this, key(&[item]), Value::Undefined)?;
        } else {
            let (first, value) = (heap.item(&item, 0)?, heap.item(&item, 1)?);
            insert(heap, &this, key(&[first]), value)?;
        }
    }
    Ok(this)
}

fn new_map(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    create(heap, args, fuel, false)
}

fn new_set(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    create(heap, args, fuel, true)
}
