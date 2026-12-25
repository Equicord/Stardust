use super::{Error, FUNCTION, Heap, Kind, Native, Str, Value, buffers::View, payload};
use std::{collections::HashMap, ops::Range};

const MAX_DEPTH: usize = 64;

fn arity(method: bool, key: &str) -> Option<usize> {
    Some(match (method, key) {
        (true, "set" | "then" | "slice" | "splice" | "replace" | "replaceAll" | "split")
        | (true, "substring" | "substr" | "padStart" | "padEnd" | "apply" | "register")
        | (false, "parseInt" | "min" | "max" | "pow" | "hasOwn" | "Proxy" | "RegExp") => 2,
        (false, "defineProperty" | "stringify") => 3,
        (false, "Date" | "UTC") => 7,
        (true, "trim" | "trimStart" | "trimEnd" | "toLowerCase" | "toUpperCase" | "toString")
        | (true, "keys" | "values" | "entries" | "pop" | "shift" | "reverse" | "clear" | "flat")
        | (true, "valueOf" | "toISOString" | "getTime" | "getTimezoneOffset" | "deref" | "next")
        | (false, "now" | "Map" | "Set" | "WeakMap" | "WeakSet" | "Symbol") => 0,
        (true, key) if key.starts_with("getUTC") => 0,
        (true, "getFullYear" | "getMonth" | "getDate" | "getDay" | "getHours") => 0,
        (true, "getMinutes" | "getSeconds" | "getMilliseconds") => 0,
        (false, "from" | "raw") => 1,
        _ => return None,
    })
}

pub(super) fn to_string(
    heap: &mut Heap,
    receiver: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    match receiver {
        Value::Ref(id) if heap.type_of(receiver)? == "function" => {
            let name = heap.function_name(*id)?;
            Ok(Value::String(
                format!("function {name}() {{ [native code] }}").into(),
            ))
        }
        _ => Err(Error::Script("toString requires a function".into())),
    }
}

impl Heap {
    pub(super) fn function_prototype(&mut self) -> Result<(), Error> {
        let constructor = self.alloc(Kind::Builtin("Function"))?;
        self.put(0, "Function", Value::Ref(constructor), false)?;
        let prototype = self.alloc(Kind::Object)?;
        self.prototypes[FUNCTION] = prototype;
        self.put(constructor, "prototype", Value::Ref(prototype), false)?;
        for (name, kind) in [
            ("bind", Kind::Bind),
            ("call", Kind::Forward(false)),
            ("apply", Kind::Forward(true)),
            ("toString", Kind::Native(to_string as Native, None)),
        ] {
            let id = self.alloc(kind)?;
            self.put(prototype, name, Value::Ref(id), true)?;
            self.node_mut(prototype)?
                .fields
                .configure(name, false, true);
        }
        Ok(())
    }

    pub(super) fn name_natives(&mut self) -> Result<(), Error> {
        let mut names = HashMap::new();
        let mut todo = std::collections::VecDeque::from([(0, false, 0)]);
        while let Some((id, method, depth)) = todo.pop_front() {
            for field in &self.node(id)?.fields {
                let Value::Ref(child) = field.value else {
                    continue;
                };
                if child == 0 || names.contains_key(&child) {
                    continue;
                }
                if self.type_of(&field.value)? == "function" {
                    let length = match &self.node(child)?.kind {
                        Kind::Closure(program, index, _) => program.0.functions[*index].length,
                        _ => 1,
                    };
                    let length = arity(method, &field.key).unwrap_or(length);
                    names.insert(child, (field.key.clone(), length));
                }
                if depth < 3 {
                    todo.push_back((child, field.key == *"prototype", depth + 1));
                }
            }
        }
        self.names = names.into();
        Ok(())
    }

    pub(super) fn function_name(&self, id: usize) -> Result<Str, Error> {
        match self.function_field(id, "name")? {
            Value::String(name) => Ok(name),
            _ => Ok("".into()),
        }
    }

    pub(super) fn function_field(&self, mut id: usize, key: &str) -> Result<Value, Error> {
        let mut prefix = 0;
        let mut bound_name = String::new();
        for _ in 0..MAX_DEPTH {
            let node = self.node(id)?;
            let (name, length) = match (node.fields.get(key), self.names.get(&id), &node.kind) {
                (Some(Value::String(name)), ..) => (name.clone(), 0),
                (Some(Value::Number(length)), ..) => ("".into(), length.max(0.0) as usize),
                (Some(_), ..) => ("".into(), 0),
                (_, Some((name, length)), _) => (name.clone(), *length),
                (.., Kind::Bound(bound)) => {
                    prefix += bound.2.len();
                    bound_name.push_str("bound ");
                    id = bound.0;
                    continue;
                }
                (.., Kind::Class(constructor, ..)) => {
                    id = *constructor;
                    continue;
                }
                (.., Kind::Closure(program, index, _)) => {
                    let function = &program.0.functions[*index];
                    let name = function.name.map(|name| program.0.strings[name].clone());
                    (name.unwrap_or_else(|| "".into()), function.length)
                }
                (.., Kind::UrlMethod(name) | Kind::DateMethod(name)) => {
                    ((*name).into(), arity(true, name).unwrap_or(1))
                }
                (.., Kind::Settle(..)) => ("".into(), 1),
                _ => ("".into(), 0),
            };
            return Ok(if key == "length" {
                Value::Number(length.saturating_sub(prefix) as f64)
            } else {
                Value::String((bound_name + name.as_str()).into())
            });
        }
        Err(Error::Script("too many nested bound functions".into()))
    }

    pub(super) fn redirect(
        &mut self,
        mut id: usize,
        receiver: &mut Value,
        args: &mut Vec<Value>,
        max_args: usize,
        fuel: &mut Range<u64>,
    ) -> Result<usize, Error> {
        loop {
            match &self.node(id)?.kind {
                Kind::Bound(bound) => {
                    if fuel.nth(args.len()).is_none() {
                        return Err(Error::InstructionLimit);
                    }
                    if args.len() + bound.2.len() > max_args {
                        return Err(Error::Script("too many arguments".into()));
                    }
                    let (target, context, mut prefix) = *bound.clone();
                    self.charge(
                        payload(&context)
                            + prefix
                                .iter()
                                .map(|v| payload(v) + size_of::<Value>())
                                .sum::<usize>(),
                    )?;
                    prefix.append(args);
                    *args = prefix;
                    *receiver = context;
                    id = target;
                }
                Kind::Forward(apply) => {
                    let apply = *apply;
                    if fuel.nth(args.len()).is_none() {
                        return Err(Error::InstructionLimit);
                    }
                    let Value::Ref(target) = *receiver else {
                        return Err(Error::Script("not a function".into()));
                    };
                    if self.type_of(receiver)? != "function" {
                        return Err(Error::Script("not a function".into()));
                    }
                    id = target;
                    *receiver = if args.is_empty() {
                        Value::Undefined
                    } else {
                        args.remove(0)
                    };
                    if apply {
                        let list = args.drain(..).next().unwrap_or(Value::Undefined);
                        self.list_arguments(&list, args, max_args, fuel)?;
                    }
                }
                _ => return Ok(id),
            }
        }
    }

    fn list_arguments(
        &mut self,
        list: &Value,
        args: &mut Vec<Value>,
        max_args: usize,
        fuel: &mut Range<u64>,
    ) -> Result<(), Error> {
        let len = match list {
            Value::Undefined | Value::Null => return Ok(()),
            Value::Bytes(bytes) => bytes.len(),
            Value::Ref(id) => match &self.node(*id)?.kind {
                Kind::Array(array) => array.len,
                Kind::View(View { name, .. }) if *name != "DataView" => self.length(list)?,
                Kind::Object => match self.get(list, "length")? {
                    Value::Ref(_) => {
                        return Err(Error::Script("expected a list of arguments".into()));
                    }
                    len => len.number()?.max(0.0) as usize,
                },
                _ => return Err(Error::Script("expected a list of arguments".into())),
            },
            _ => return Err(Error::Script("expected a list of arguments".into())),
        };
        if len > max_args {
            return Err(Error::Script("too many arguments".into()));
        }
        if fuel.nth(len).is_none() {
            return Err(Error::InstructionLimit);
        }
        for index in 0..len {
            let value = self.item(list, index)?;
            if let Value::Ref(id) = value
                && matches!(self.node(id)?.kind, Kind::Getter(..))
            {
                return Err(Error::Script("expected a list of plain arguments".into()));
            }
            self.charge(payload(&value))?;
            args.push(value);
        }
        Ok(())
    }

    pub(super) fn construct(
        &mut self,
        id: usize,
        max_args: usize,
        fuel: &mut Range<u64>,
    ) -> Result<(usize, Value), Error> {
        let mut target = id;
        let mut prefix = Vec::new();
        while let Kind::Bound(bound) = &self.node(target)?.kind {
            if prefix.len() + bound.2.len() > max_args {
                return Err(Error::Script("too many arguments".into()));
            }
            if fuel.nth(prefix.len() + bound.2.len()).is_none() {
                return Err(Error::InstructionLimit);
            }
            target = bound.0;
            prefix.splice(0..0, bound.2.iter().cloned());
        }
        let node = self.node(target)?;
        let (constructor, instance) = match &node.kind {
            Kind::Class(constructor, ..) => (*constructor, true),
            Kind::Closure(program, index, _)
                if !program.0.functions[*index].arrow && !program.0.functions[*index].is_async =>
            {
                (target, true)
            }
            Kind::Url | Kind::SearchParams | Kind::Date | Kind::RegExp | Kind::NewPromise => {
                (target, false)
            }
            Kind::Builtin(
                "Uint8Array" | "Uint16Array" | "Uint32Array" | "Int32Array" | "DataView"
                | "ArrayBuffer" | "Function" | "Proxy" | "TextEncoder" | "TextDecoder",
            )
            | Kind::Collection(_) => (target, false),
            Kind::Native(..) if node.fields.contains("prototype") => (target, false),
            _ => return Err(Error::Script("not a constructor".into())),
        };
        let receiver = if instance {
            let kind = self
                .prototype_of(target)?
                .map_or(Kind::Object, Kind::Instance);
            Value::Ref(self.alloc(kind)?)
        } else {
            Value::Undefined
        };
        if target == id {
            return Ok((constructor, receiver));
        }
        self.charge(
            prefix
                .iter()
                .map(|v| payload(v) + size_of::<Value>())
                .sum::<usize>(),
        )?;
        let bound = Kind::Bound(Box::new((constructor, receiver.clone(), prefix)));
        Ok((self.alloc(bound)?, receiver))
    }
}
