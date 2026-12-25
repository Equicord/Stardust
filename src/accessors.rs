use super::{Error, FIELD_BYTES, Heap, Kind, Native, Op, Str, Value, array_index, freed, payload};
use super::{collections::spend, fields::Field, properties};
use std::ops::Range;

pub(super) const HELPERS: &[(&str, Native)] = &[
    ("accessorOf", accessor_of),
    ("canWrite", can_write),
    ("describeField", describe),
    ("fieldNames", names),
];

impl Heap {
    pub(super) fn member(
        &mut self,
        op: &Op,
        id: usize,
        key: &Str,
        value: Value,
    ) -> Result<(), Error> {
        let node = self.node(id)?;
        let field = node
            .fields
            .find(key)
            .and_then(|index| node.fields.at(index));
        if node.frozen || field.is_some_and(|field| !field.configurable) {
            return Err(Error::Script(format!("cannot define {key}")));
        }
        let added = field.is_none();
        let refund = field.map_or(0, |field| FIELD_BYTES + key.len() + freed(&field.value));
        let (get, set) = match field {
            Some(field) => self.accessor(&field.value)?.unwrap_or_default(),
            None => (None, None),
        };
        let (value, visible) = match (op, value) {
            (Op::Define(visible), value) => (value, *visible),
            (Op::Getter(visible), Value::Ref(get)) => (
                Value::Ref(self.alloc(Kind::Getter(Some(get), set))?),
                *visible,
            ),
            (Op::Setter(visible), Value::Ref(set)) => (
                Value::Ref(self.alloc(Kind::Getter(get, Some(set)))?),
                *visible,
            ),
            _ => return Err(Error::InvalidBytecode),
        };
        self.charge(FIELD_BYTES + key.len() + payload(&value))?;
        self.remaining += refund;
        let mutable = matches!(op, Op::Define(_));
        let fields = &mut self.node_mut(id)?.fields;
        if added {
            fields.push(key.clone(), value, mutable);
            if visible && mutable {
                return Ok(());
            }
        } else {
            fields.insert(key.clone(), value, mutable);
        }
        fields.configure(key, visible, true);
        Ok(())
    }

    pub(super) fn inherited(&self, id: usize, key: &Str) -> Result<Option<&Field>, Error> {
        let node = self.node(id)?;
        let Kind::Instance(class) = node.kind else {
            return Ok(None);
        };
        let class = self.node(class)?;
        let methods = match (&class.kind, class.fields.get("prototype")) {
            (Kind::Class(_, methods, _), _) => *methods,
            (_, Some(Value::Ref(prototype))) => *prototype,
            _ => return Ok(None),
        };
        let fields = &self.node(methods)?.fields;
        let field = fields.find(key).and_then(|index| fields.at(index));
        if field.is_some_and(|field| !field.mutable) && node.fields.contains(key) {
            return Ok(None);
        }
        Ok(field)
    }

    pub(super) fn assign(&mut self, id: usize, key: &Str, value: Value) -> Result<(), Error> {
        if self.inherited(id, key)?.is_some_and(|field| !field.mutable) {
            return Err(Error::Script(format!("cannot assign to {key}")));
        }
        self.put(id, key, value, true)
    }

    pub(super) fn has_accessors(
        &self,
        source: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<bool, Error> {
        let Value::Ref(id) = source else {
            return Ok(false);
        };
        let node = self.node(*id)?;
        if matches!(node.kind, Kind::Proxy(..)) {
            return Ok(true);
        }
        let fields = &node.fields;
        spend(fuel, fields.len() / 8)?;
        for field in fields {
            if !field.mutable && field.enumerable && self.accessor(&field.value)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn object(args: &[Value]) -> Result<usize, Error> {
    match args.first() {
        Some(Value::Ref(id)) => Ok(*id),
        _ => Err(Error::Script("expected object".into())),
    }
}

fn key(args: &[Value]) -> Result<Str, Error> {
    args.get(1).unwrap_or(&Value::Undefined).text()
}

fn accessor_of(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let (id, key) = (object(args)?, key(args)?);
    let fields = &heap.node(id)?.fields;
    let field = match fields.find(&key) {
        Some(index) => fields.at(index),
        None => heap.inherited(id, &key)?,
    };
    let Some(field) = field else {
        return Ok(Value::Undefined);
    };
    match heap.accessor(&field.value)? {
        Some((get, set)) => heap.new_array(
            [get, set]
                .map(|id| Some(id.map_or(Value::Undefined, Value::Ref)))
                .to_vec(),
        ),
        None => Ok(Value::Undefined),
    }
}

fn can_write(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let (id, key) = (object(args)?, key(args)?);
    let node = heap.node(id)?;
    let field = match node.fields.find(&key) {
        Some(index) => node.fields.at(index),
        None => heap.inherited(id, &key)?,
    };
    Ok(Value::Bool(
        !node.frozen && field.is_none_or(|field| field.mutable),
    ))
}

fn describe(
    heap: &mut Heap,
    this: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let (id, key) = (object(args)?, key(args)?);
    if properties::has_own(heap, this, args, fuel)? == Value::Bool(false) {
        return Ok(Value::Undefined);
    }
    let node = heap.node(id)?;
    let own = node
        .fields
        .find(&key)
        .and_then(|index| node.fields.at(index));
    let (writable, enumerable, configurable) = match (&node.kind, own) {
        (Kind::Array(_), _) if key == "length" => (true, false, false),
        (_, Some(field)) => (field.mutable, field.enumerable, field.configurable),
        (Kind::Array(_) | Kind::View(_), _) if array_index(&key).is_some() => (true, true, true),
        _ => (true, false, false),
    };
    let open = !node.frozen;
    let accessor = match own {
        Some(field) => heap.accessor(&field.value)?,
        None => None,
    };
    let mut fields = Vec::with_capacity(4);
    if let Some((get, set)) = accessor {
        for (name, id) in [("get", get), ("set", set)] {
            fields.push((name, id.map_or(Value::Undefined, Value::Ref)));
        }
    } else {
        fields.push(("value", heap.get(&args[0], &key)?));
        fields.push(("writable", Value::Bool(writable && open)));
    }
    fields.push(("enumerable", Value::Bool(enumerable)));
    fields.push(("configurable", Value::Bool(configurable && open)));
    let result = heap.alloc(Kind::Object)?;
    for (name, value) in fields {
        heap.put(result, name, value, true)?;
    }
    Ok(Value::Ref(result))
}

fn names(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let id = object(args)?;
    spend(fuel, heap.node(id)?.fields.len())?;
    heap.keys(id, true)
}
