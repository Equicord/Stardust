use super::{Error, Heap, Kind, Native, Value, payload};
use std::ops::Range;

const ENTRY_BYTES: usize = 64;
const MAX_FINALIZERS: usize = 1024;

#[derive(Clone)]
pub(super) struct Entry {
    pub target: usize,
    pub held: Value,
    pub token: Option<usize>,
}

#[derive(Clone)]
pub(super) struct Registry {
    pub callback: usize,
    pub entries: Vec<Entry>,
}

impl Registry {
    pub fn trace(&self, todo: &mut Vec<usize>) -> usize {
        todo.push(self.callback);
        let mut used = size_of::<Self>() + self.entries.capacity() * size_of::<Entry>();
        for entry in &self.entries {
            used += payload(&entry.held);
            if let Value::Ref(id) = entry.held {
                todo.push(id);
            }
        }
        used
    }

    pub fn sweep(&mut self, seen: &[bool], ready: &mut Vec<(usize, Value)>) -> bool {
        let mut changed = false;
        let mut kept = Vec::with_capacity(self.entries.len());
        for mut entry in std::mem::take(&mut self.entries) {
            if !seen[entry.target] {
                changed = true;
                if ready.len() < MAX_FINALIZERS {
                    ready.push((self.callback, entry.held));
                }
            } else {
                if let Some(tok) = entry.token
                    && !seen[tok]
                {
                    entry.token = None;
                    changed = true;
                }
                kept.push(entry);
            }
        }
        self.entries = kept;
        changed
    }
}

pub(super) fn check_object(heap: &Heap, value: &Value) -> Result<Option<usize>, Error> {
    if let Value::Ref(id) = value
        && !matches!(heap.node(*id)?.kind, Kind::Symbol(..))
    {
        return Ok(Some(*id));
    }
    Ok(None)
}

fn weak_set_add(
    heap: &mut Heap,
    receiver: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    };
    if !matches!(heap.node(*id)?.kind, Kind::WeakSet(_)) {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    }
    let Some(target) = check_object(heap, args.first().unwrap_or(&Value::Undefined))? else {
        return Err(Error::Script("WeakSet values must be objects".into()));
    };
    heap.charge(ENTRY_BYTES)?;
    let Kind::WeakSet(entries) = &mut heap.node_mut(*id)?.kind else {
        return Err(Error::InvalidBytecode);
    };
    entries.insert(target);
    Ok(receiver.clone())
}

fn weak_set_has(
    heap: &mut Heap,
    receiver: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    };
    let Kind::WeakSet(entries) = &heap.node(*id)?.kind else {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    };
    let Some(target) = check_object(heap, args.first().unwrap_or(&Value::Undefined))? else {
        return Ok(Value::Bool(false));
    };
    Ok(Value::Bool(entries.contains(&target)))
}

fn weak_set_delete(
    heap: &mut Heap,
    receiver: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    };
    if !matches!(heap.node(*id)?.kind, Kind::WeakSet(_)) {
        return Err(Error::Script("invalid WeakSet receiver".into()));
    }
    let Some(target) = check_object(heap, args.first().unwrap_or(&Value::Undefined))? else {
        return Ok(Value::Bool(false));
    };
    let Kind::WeakSet(entries) = &mut heap.node_mut(*id)?.kind else {
        return Err(Error::InvalidBytecode);
    };
    Ok(Value::Bool(entries.remove(&target)))
}

fn new_weak_ref(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Some(target) = check_object(heap, args.first().unwrap_or(&Value::Undefined))? else {
        return Err(Error::Script("WeakRef target must be an object".into()));
    };
    Ok(Value::Ref(heap.alloc(Kind::WeakRef(Some(target)))?))
}

fn weak_ref_deref(
    heap: &mut Heap,
    receiver: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script("invalid WeakRef receiver".into()));
    };
    let Kind::WeakRef(target) = heap.node(*id)?.kind else {
        return Err(Error::Script("invalid WeakRef receiver".into()));
    };
    Ok(match target {
        Some(target) if heap.nodes.get(target).and_then(Option::as_ref).is_some() => {
            Value::Ref(target)
        }
        _ => Value::Undefined,
    })
}

fn new_registry(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let callback = args.first().unwrap_or(&Value::Undefined);
    let Value::Ref(cb) = *callback else {
        return Err(Error::Script(
            "FinalizationRegistry callback must be a function".into(),
        ));
    };
    if heap.type_of(callback)? != "function" {
        return Err(Error::Script(
            "FinalizationRegistry callback must be a function".into(),
        ));
    }
    let registry = Box::new(Registry {
        callback: cb,
        entries: Vec::new(),
    });
    Ok(Value::Ref(
        heap.alloc(Kind::FinalizationRegistry(registry))?,
    ))
}

fn registry_register(
    heap: &mut Heap,
    receiver: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script(
            "invalid FinalizationRegistry receiver".into(),
        ));
    };
    if !matches!(heap.node(*id)?.kind, Kind::FinalizationRegistry(_)) {
        return Err(Error::Script(
            "invalid FinalizationRegistry receiver".into(),
        ));
    }
    let target_val = args.first().unwrap_or(&Value::Undefined);
    let Some(target) = check_object(heap, target_val)? else {
        return Err(Error::Script("target must be an object".into()));
    };
    let held = args.get(1).cloned().unwrap_or(Value::Undefined);
    if held == Value::Ref(target) {
        return Err(Error::Script(
            "target and held value cannot be the same".into(),
        ));
    }
    let token = match args.get(2) {
        None | Some(Value::Undefined) => None,
        Some(value) => match check_object(heap, value)? {
            Some(tok) => Some(tok),
            None => return Err(Error::Script("unregister token must be an object".into())),
        },
    };
    heap.charge(ENTRY_BYTES + payload(&held))?;
    let Kind::FinalizationRegistry(reg) = &mut heap.node_mut(*id)?.kind else {
        return Err(Error::InvalidBytecode);
    };
    reg.entries.push(Entry {
        target,
        held,
        token,
    });
    Ok(Value::Undefined)
}

fn registry_unregister(
    heap: &mut Heap,
    receiver: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = receiver else {
        return Err(Error::Script(
            "invalid FinalizationRegistry receiver".into(),
        ));
    };
    if !matches!(heap.node(*id)?.kind, Kind::FinalizationRegistry(_)) {
        return Err(Error::Script(
            "invalid FinalizationRegistry receiver".into(),
        ));
    }
    let Some(token) = check_object(heap, args.first().unwrap_or(&Value::Undefined))? else {
        return Err(Error::Script("unregister token must be an object".into()));
    };
    let len = match &heap.node(*id)?.kind {
        Kind::FinalizationRegistry(reg) => reg.entries.len(),
        _ => return Err(Error::InvalidBytecode),
    };
    super::collections::spend(fuel, len)?;
    let Kind::FinalizationRegistry(reg) = &mut heap.node_mut(*id)?.kind else {
        return Err(Error::InvalidBytecode);
    };
    let before = reg.entries.len();
    reg.entries.retain(|entry| entry.token != Some(token));
    Ok(Value::Bool(reg.entries.len() != before))
}

impl Heap {
    pub(super) fn weak_builtins(&mut self) -> Result<(), Error> {
        let weak_set = self.alloc(Kind::Collection("WeakSet"))?;
        self.put(0, "WeakSet", Value::Ref(weak_set), false)?;
        let ws_proto = self.alloc(Kind::Object)?;
        self.put(weak_set, "prototype", Value::Ref(ws_proto), false)?;
        for (name, native) in [
            ("add", weak_set_add as Native),
            ("has", weak_set_has as Native),
            ("delete", weak_set_delete as Native),
        ] {
            let f = self.alloc(Kind::Native(native, None))?;
            self.put_hidden(ws_proto, name, Value::Ref(f))?;
        }

        let weak_ref = self.alloc(Kind::Native(new_weak_ref, None))?;
        self.put(0, "WeakRef", Value::Ref(weak_ref), false)?;
        let wr_proto = self.alloc(Kind::Object)?;
        self.put(weak_ref, "prototype", Value::Ref(wr_proto), false)?;
        let deref = self.alloc(Kind::Native(weak_ref_deref, None))?;
        self.put_hidden(wr_proto, "deref", Value::Ref(deref))?;

        let registry = self.alloc(Kind::Native(new_registry, None))?;
        self.put(0, "FinalizationRegistry", Value::Ref(registry), false)?;
        let reg_proto = self.alloc(Kind::Object)?;
        self.put(registry, "prototype", Value::Ref(reg_proto), false)?;
        for (name, native) in [
            ("register", registry_register as Native),
            ("unregister", registry_unregister as Native),
        ] {
            let f = self.alloc(Kind::Native(native, None))?;
            self.put_hidden(reg_proto, name, Value::Ref(f))?;
        }
        Ok(())
    }
}
