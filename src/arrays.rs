use super::{
    Error, Heap, ITEM_BYTES, Kind, Native, Value, array_index, collections::spend, payload,
};
use crate::Str;
use std::ops::Range;

const NESTED: usize = 1024;

pub(super) const METHODS: &[(&str, Native)] = &[
    ("push", push),
    ("pop", pop),
    ("slice", slice),
    ("splice", splice),
    ("concat", concat),
    ("includes", includes),
    ("join", join),
    ("indexOf", index_of),
    ("lastIndexOf", last_index_of),
    ("shift", shift),
    ("unshift", unshift),
    ("reverse", reverse),
    ("flat", flat),
];
pub(super) const HELPERS: &[(&str, Native)] = &[
    ("sortable", sortable),
    ("insertItem", insert),
    ("replaceItems", replace),
];

fn receiver(heap: &Heap, value: &Value) -> Result<usize, Error> {
    match value {
        Value::Ref(id) if matches!(heap.node(*id)?.kind, Kind::Array(_)) => Ok(*id),
        _ => Err(Error::Script("expected an array".into())),
    }
}

fn dense(heap: &mut Heap, value: &Value, fuel: &mut Range<u64>) -> Result<usize, Error> {
    let id = receiver(heap, value)?;
    let (node, array) = (heap.node(id)?, heap.array(id)?);
    let missing = array.len - array.items.len();
    if missing == 0 && node.fields.is_empty() {
        return Ok(id);
    }
    spend(fuel, missing + node.fields.len())?;
    let named: Vec<_> = node
        .fields
        .iter()
        .filter_map(|field| Some((array_index(&field.key)?, field.value.clone())))
        .collect();
    if missing == 0 && named.is_empty() {
        return Ok(id);
    }
    heap.charge(missing * ITEM_BYTES)?;
    let array = heap.array_mut(id)?;
    array.items.resize(array.len, None);
    for (index, value) in named {
        array.items[index] = Some(value);
    }
    heap.node_mut(id)?
        .fields
        .retain(|field| array_index(&field.key).is_none());
    Ok(id)
}

fn position(value: Option<&Value>, len: usize) -> Result<usize, Error> {
    let index = value.map_or(Ok(0.0), Value::number)?.trunc();
    Ok(if index < 0.0 {
        (len as f64 + index).max(0.0) as usize
    } else {
        (index as usize).min(len)
    })
}

fn push(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = receiver(heap, this)?;
    spend(fuel, args.len())?;
    for value in args {
        heap.append(this, value)?;
    }
    Ok(Value::Number(heap.array(id)?.len as f64))
}

fn pop(heap: &mut Heap, this: &Value, _: &[Value], fuel: &mut Range<u64>) -> Result<Value, Error> {
    let id = receiver(heap, this)?;
    let Some(last) = heap.array(id)?.len.checked_sub(1) else {
        return Ok(Value::Undefined);
    };
    let value = heap.item(this, last)?;
    let node = heap.node_mut(id)?;
    if node.frozen {
        return Err(Error::Script("cannot assign to length".into()));
    }
    if !node.fields.is_empty() {
        spend(fuel, node.fields.len())?;
        node.fields
            .retain(|field| array_index(&field.key) != Some(last));
    }
    let array = heap.array_mut(id)?;
    array.items.truncate(last);
    array.len = last;
    Ok(value)
}

fn slice(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.len;
    let first = position(args.first(), len)?;
    let last = match args.get(1) {
        None | Some(Value::Undefined) => len,
        end => position(end, len)?.max(first),
    };
    spend(fuel, last - first)?;
    if last - first > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    let items = heap.array(id)?.items[first..last].to_vec();
    heap.new_array(items)
}

fn splice(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.len;
    let first = position(args.first(), len)?;
    let count = match args {
        [] => 0,
        [_] => len - first,
        [_, count, ..] => (count.number()?.max(0.0) as usize).min(len - first),
    };
    let insert = args.get(2..).unwrap_or_default();
    if heap.node(id)?.frozen {
        return Err(Error::Script("cannot assign to length".into()));
    }
    spend(fuel, count + insert.len() + (len - first) / 16)?;
    if count > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    heap.charge(
        insert.len().saturating_sub(count) * ITEM_BYTES + insert.iter().map(payload).sum::<usize>(),
    )?;
    let array = heap.array_mut(id)?;
    let removed = array
        .items
        .splice(first..first + count, insert.iter().cloned().map(Some))
        .collect();
    array.len = array.items.len();
    heap.new_array(removed)
}

fn concat(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    receiver(heap, this)?;
    let mut items = Vec::new();
    for value in std::iter::once(this).chain(args) {
        if receiver(heap, value).is_err() {
            items.push(Some(value.clone()));
            continue;
        }
        let id = dense(heap, value, fuel)?;
        let source = &heap.array(id)?.items;
        spend(fuel, source.len())?;
        if items.len() + source.len() > heap.remaining / ITEM_BYTES {
            return Err(Error::HeapLimit);
        }
        items.extend_from_slice(source);
    }
    heap.new_array(items)
}

fn includes(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let len = heap.array(receiver(heap, this)?)?.len;
    let wanted = args.first().unwrap_or(&Value::Undefined);
    let nan = matches!(wanted, Value::Number(n) if n.is_nan());
    for i in position(args.get(1), len)?..len {
        let value = heap.item(this, i)?;
        spend(fuel, 1 + payload(&value).min(payload(wanted)) / 64)?;
        if value == *wanted || (nan && matches!(value, Value::Number(n) if n.is_nan())) {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn search(
    heap: &Heap,
    id: usize,
    wanted: Option<&Value>,
    indices: impl Iterator<Item = usize>,
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let wanted = wanted.unwrap_or(&Value::Undefined);
    let items = &heap.array(id)?.items;
    for i in indices {
        let value = items[i].as_ref();
        spend(fuel, 1 + value.map_or(0, payload).min(payload(wanted)) / 64)?;
        if value == Some(wanted) {
            return Ok(Value::Number(i as f64));
        }
    }
    Ok(Value::Number(-1.0))
}

fn index_of(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.items.len();
    let first = position(args.get(1), len)?;
    search(heap, id, args.first(), first..len, fuel)
}

fn last_index_of(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    let len = heap.array(id)?.items.len();
    let end = match args.get(1) {
        None => len,
        Some(from) => match from.number()?.trunc() {
            from if from < 0.0 => (len as f64 + from + 1.0).max(0.0) as usize,
            from => (from as usize).saturating_add(1).min(len),
        },
    };
    search(heap, id, args.first(), (0..end).rev(), fuel)
}

fn shift(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    if heap.node(id)?.frozen {
        return Err(Error::Script("cannot assign to length".into()));
    }
    let len = heap.array(id)?.len;
    if len == 0 {
        return Ok(Value::Undefined);
    }
    spend(fuel, len / 16)?;
    let array = heap.array_mut(id)?;
    array.len -= 1;
    Ok(array.items.remove(0).unwrap_or(Value::Undefined))
}

fn unshift(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    if heap.node(id)?.frozen {
        return Err(Error::Script("cannot assign to length".into()));
    }
    spend(fuel, args.len() + heap.array(id)?.len / 16)?;
    heap.charge(args.len() * ITEM_BYTES + args.iter().map(payload).sum::<usize>())?;
    let array = heap.array_mut(id)?;
    array.items.splice(..0, args.iter().cloned().map(Some));
    array.len = array.items.len();
    Ok(Value::Number(array.len as f64))
}

fn reverse(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = dense(heap, this, fuel)?;
    if heap.node(id)?.frozen {
        return Err(Error::Script("cannot assign to 0".into()));
    }
    spend(fuel, heap.array(id)?.len / 16)?;
    heap.array_mut(id)?.items.reverse();
    Ok(this.clone())
}

fn flat(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let depth = match args.first() {
        None | Some(Value::Undefined) => 1.0,
        Some(depth) => depth.number()?.trunc(),
    };
    let mut open = vec![(dense(heap, this, fuel)?, 0)];
    let mut out = Vec::new();
    while let Some((id, next)) = open.last_mut() {
        let Some(item) = heap.array(*id)?.items.get(*next) else {
            open.pop();
            continue;
        };
        *next += 1;
        spend(fuel, 1)?;
        let Some(value) = item.clone() else {
            continue;
        };
        if open.len() as f64 <= depth && receiver(heap, &value).is_ok() {
            if open.len() == NESTED {
                return Err(Error::StackLimit);
            }
            open.push((dense(heap, &value, fuel)?, 0));
            continue;
        }
        if out.len() >= heap.remaining / ITEM_BYTES {
            return Err(Error::HeapLimit);
        }
        out.push(Some(value));
    }
    heap.new_array(out)
}

fn join(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = receiver(heap, this)?;
    let separator = match args.first() {
        None | Some(Value::Undefined) => ",".into(),
        Some(value) => heap.string_value(value, fuel)?,
    };
    let mut out = String::new();
    let mut parents = vec![id];
    for i in 0..heap.array(id)?.len {
        spend(fuel, 1)?;
        if i > 0 {
            if out.len() + separator.len() > heap.remaining {
                return Err(Error::HeapLimit);
            }
            out.push_str(&separator);
        }
        let item = heap.item(this, i)?;
        if !matches!(item, Value::Undefined | Value::Null) {
            heap.append_string(&item, &mut out, &mut parents, fuel)?;
        }
    }
    Ok(Value::String(out.into()))
}

fn sortable(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let [source, compare] = args else {
        return Err(Error::InvalidBytecode);
    };
    if *compare != Value::Undefined && heap.type_of(compare)? != "function" {
        return Err(Error::Script("expected a comparator".into()));
    }
    let id = dense(heap, source, fuel)?;
    let len = heap.array(id)?.len;
    spend(fuel, len)?;
    if len > heap.remaining / ITEM_BYTES {
        return Err(Error::HeapLimit);
    }
    let mut items = heap.array(id)?.items.clone();
    items.retain(|item| !matches!(item, None | Some(Value::Undefined)));
    if *compare == Value::Undefined {
        let (mut text, mut copied) = (0, 0);
        let mut keyed: Vec<(Str, _)> = Vec::with_capacity(items.len());
        for item in items {
            let key = match &item {
                Some(Value::String(key)) => key.clone(),
                Some(value) => {
                    let key = heap.string_value(value, fuel)?;
                    copied += key.len() + Str::OVERHEAD;
                    key.into()
                }
                None => return Err(Error::InvalidBytecode),
            };
            if copied > heap.remaining {
                return Err(Error::HeapLimit);
            }
            text += key.len();
            keyed.push((key, item));
        }
        let rounds = keyed.len().max(1).ilog2() as usize;
        spend(fuel, rounds * (keyed.len() + text / 64))?;
        keyed.sort_by(|(a, _), (b, _)| {
            if a.is_ascii() && b.is_ascii() {
                a.as_str().cmp(b)
            } else {
                a.encode_utf16().cmp(b.encode_utf16())
            }
        });
        items = keyed.into_iter().map(|entry| entry.1).collect();
    }
    heap.new_array(items)
}

fn insert(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let [target, at, value] = args else {
        return Err(Error::InvalidBytecode);
    };
    let id = dense(heap, target, fuel)?;
    let len = heap.array(id)?.len;
    let at = position(Some(at), len)?;
    spend(fuel, (len - at) / 16)?;
    heap.charge(ITEM_BYTES + payload(value))?;
    let array = heap.array_mut(id)?;
    array.items.insert(at, Some(value.clone()));
    array.len += 1;
    Ok(Value::Undefined)
}

fn replace(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let [target, source] = args else {
        return Err(Error::InvalidBytecode);
    };
    let id = receiver(heap, target)?;
    let len = heap.array(id)?.len;
    spend(fuel, len)?;
    for i in 0..len {
        let value = heap.item(source, i)?;
        heap.put_item(id, i, value)?;
    }
    Ok(target.clone())
}
