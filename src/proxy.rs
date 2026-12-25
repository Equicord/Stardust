use super::{Error, Heap, Kind, Native, Value, arrays, collections::spend, maps, properties};
use std::{collections::HashSet, ops::Range};

const PROXY_DEPTH: usize = 1024;

pub(super) const HELPERS: &[(&str, Native)] = &[
    ("hasOwnField", properties::has_own),
    ("proxyIterable", iterable),
    ("proxyTargetValues", target_values),
    ("stringifyPlain", stringify_plain),
    ("unwrapProxy", unwrap),
];

impl Heap {
    pub(super) fn unwrap_proxy(
        &self,
        mut id: usize,
        fuel: &mut Range<u64>,
    ) -> Result<usize, Error> {
        while let Kind::Proxy(target, _) = self.node(id)?.kind {
            fuel.next().ok_or(Error::InstructionLimit)?;
            id = target;
        }
        Ok(id)
    }

    pub(super) fn is_array(&self, value: &Value, fuel: &mut Range<u64>) -> Result<bool, Error> {
        let Value::Ref(id) = value else {
            return Ok(false);
        };
        let id = self.unwrap_proxy(*id, fuel)?;
        Ok(matches!(self.node(id)?.kind, Kind::Array(_)))
    }

    pub(super) fn proxy_type_of(&self, mut id: usize) -> Result<&'static str, Error> {
        for _ in 0..PROXY_DEPTH {
            let Kind::Proxy(target, _) = self.node(id)?.kind else {
                return self.type_of(&Value::Ref(id));
            };
            id = target;
        }
        Err(Error::StackLimit)
    }

    pub(super) fn proxy_callable(&self, id: usize, fuel: &mut Range<u64>) -> Result<bool, Error> {
        let target = self.unwrap_proxy(id, fuel)?;
        Ok(self.type_of(&Value::Ref(target))? == "function")
    }

    pub(super) fn contains_proxy(
        &self,
        value: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<bool, Error> {
        let Value::Ref(start) = value else {
            return Ok(false);
        };
        let mut seen = HashSet::new();
        let mut todo = vec![*start];
        while let Some(id) = todo.pop() {
            fuel.next().ok_or(Error::InstructionLimit)?;
            if !seen.insert(id) {
                continue;
            }
            let node = self.node(id)?;
            match &node.kind {
                Kind::Proxy(..) => return Ok(true),
                Kind::Object => {
                    spend(fuel, node.fields.len() / 8)?;
                    for field in &node.fields {
                        if field.enumerable
                            && let Value::Ref(child) = field.value
                        {
                            if todo.len() >= self.remaining / size_of::<usize>() {
                                return Err(Error::HeapLimit);
                            }
                            todo.push(child);
                        }
                    }
                }
                Kind::Array(array) => {
                    spend(fuel, array.items.len() / 8)?;
                    for item in array.items.iter().flatten() {
                        if let Value::Ref(child) = item {
                            if todo.len() >= self.remaining / size_of::<usize>() {
                                return Err(Error::HeapLimit);
                            }
                            todo.push(*child);
                        }
                    }
                    for field in &node.fields {
                        if field.enumerable
                            && let Value::Ref(child) = field.value
                        {
                            if todo.len() >= self.remaining / size_of::<usize>() {
                                return Err(Error::HeapLimit);
                            }
                            todo.push(child);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }

    pub(super) fn attach_array_fallbacks(&mut self) -> Result<(), Error> {
        let Value::Ref(fallbacks) = self.get(&Value::Ref(0), "arrayFallbacks")? else {
            return Err(Error::InvalidBytecode);
        };
        let proto = self.prototypes[super::ARRAY];
        let pairs: Vec<_> = self
            .node(fallbacks)?
            .fields
            .iter()
            .filter_map(|field| {
                let Value::Ref(fn_id) = field.value else {
                    return None;
                };
                let Value::Ref(method_id) = self.node(proto).ok()?.fields.get(&field.key)? else {
                    return None;
                };
                Some((*method_id, fn_id))
            })
            .collect();
        for (method_id, fn_id) in pairs {
            match &mut self.node_mut(method_id)?.kind {
                Kind::Native(_, slot) | Kind::Loop(_, _, slot) if slot.is_none() => {
                    *slot = Some(fn_id);
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn needs_proxy_fallback(
        &self,
        native: Native,
        args: &[Value],
    ) -> Result<bool, Error> {
        if std::ptr::fn_addr_eq(native, arrays::concat as Native) {
            for arg in args {
                if self.is_proxy(arg)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn proxy_native(
        &self,
        native: Native,
        args: &[Value],
    ) -> Result<Option<&'static str>, Error> {
        let Some(first) = args.first() else {
            return Ok(None);
        };
        if !self.is_proxy(first)? {
            return Ok(None);
        }
        if std::ptr::fn_addr_eq(native, maps::GLOBALS[0].1) {
            return Ok(Some("proxyMap"));
        }
        if std::ptr::fn_addr_eq(native, maps::GLOBALS[1].1) {
            return Ok(Some("proxySetCollection"));
        }
        Ok(None)
    }
}

fn iterable(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Some(Value::Ref(id)) = args.first() else {
        return Ok(Value::Bool(false));
    };
    let target = heap.unwrap_proxy(*id, fuel)?;
    Ok(match &heap.node(target)?.kind {
        Kind::Array(_)
        | Kind::View(super::buffers::View {
            name: "Uint8Array" | "Uint32Array" | "Int32Array",
            ..
        }) => Value::String("array".into()),
        Kind::Map(_) => Value::String("map".into()),
        _ => Value::Bool(false),
    })
}

fn target_values(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Some(Value::Ref(id)) = args.first() else {
        return Err(Error::InvalidBytecode);
    };
    let target = heap.unwrap_proxy(*id, fuel)?;
    maps::iterate(heap, &Value::Ref(target), fuel)
}

fn unwrap(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Some(Value::Ref(id)) = args.first() else {
        return Ok(args.first().cloned().unwrap_or(Value::Undefined));
    };
    Ok(Value::Ref(heap.unwrap_proxy(*id, fuel)?))
}

fn stringify_plain(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let arg = args.first().unwrap_or(&Value::Undefined);
    if matches!(arg, Value::Undefined) {
        return Ok(Value::Undefined);
    }
    let mut budget = heap.remaining;
    let data = heap.export(arg, 0, &mut budget)?;
    Ok(Value::String(data.to_string().into()))
}
