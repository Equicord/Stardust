use super::{
    ARRAY, DATE, Error, FIELD_BYTES, FUNCTION, Heap, Kind, MAP, Name, PROMISE, SET, Value,
};

const MAX_DEPTH: usize = 64;

impl Heap {
    fn parent(&self, id: usize) -> Result<Option<usize>, Error> {
        let builtin = match &self.node(id)?.kind {
            Kind::Instance(prototype) => return Ok(Some(*prototype)),
            Kind::Array(_) => ARRAY,
            Kind::Promise(_) | Kind::Pending(_) => PROMISE,
            Kind::DateValue(_) => DATE,
            Kind::Map(map) if map.is_set() => SET,
            Kind::Map(_) => MAP,
            _ if self.type_of(&Value::Ref(id))? == "function" => FUNCTION,
            _ => return Ok(None),
        };
        Ok(Some(self.prototypes[builtin]))
    }

    pub(super) fn inherited<N: Name + ?Sized>(
        &self,
        mut id: usize,
        name: &N,
    ) -> Result<Value, Error> {
        for _ in 0..MAX_DEPTH {
            if let Some(value) = self.node(id)?.fields.get(name) {
                return Ok(value.clone());
            }
            match (name.text(), &self.node(id)?.kind) {
                ("prototype", Kind::Class(_, methods)) => return Ok(Value::Ref(*methods)),
                (key @ ("name" | "length"), _) if self.type_of(&Value::Ref(id))? == "function" => {
                    return self.function_field(id, key);
                }
                _ => {}
            }
            let Some(parent) = self.parent(id)? else {
                return Ok(Value::Undefined);
            };
            id = parent;
        }
        Err(Error::Script("prototype chain is too long".into()))
    }

    pub(super) fn prototype_of(&mut self, id: usize) -> Result<Option<usize>, Error> {
        let node = self.node(id)?;
        if let Some(prototype) = node.fields.get("prototype") {
            return Ok(match prototype {
                Value::Ref(id) => Some(*id),
                _ => None,
            });
        }
        let prototype = match &node.kind {
            Kind::Class(_, methods) => return Ok(Some(*methods)),
            Kind::Date => {
                let prototype = self.date_prototype()?;
                self.prototypes[DATE] = prototype;
                prototype
            }
            Kind::Closure(program, index, _)
                if !program.0.functions[*index].arrow && !program.0.functions[*index].is_async =>
            {
                let prototype = self.alloc(Kind::Object)?;
                self.put(prototype, "constructor", Value::Ref(id), true)?;
                self.node_mut(prototype)?
                    .fields
                    .configure("constructor", false, true);
                prototype
            }
            _ => return Ok(None),
        };
        self.charge(FIELD_BYTES + "prototype".len())?;
        let mutable = matches!(self.node(id)?.kind, Kind::Closure(..));
        let fields = &mut self.node_mut(id)?.fields;
        fields.push("prototype".into(), Value::Ref(prototype), mutable);
        fields.configure("prototype", false, false);
        Ok(Some(prototype))
    }

    pub(super) fn class(
        &mut self,
        constructor: usize,
        methods: usize,
        error: bool,
    ) -> Result<Value, Error> {
        let names: Vec<_> = self
            .node(methods)?
            .fields
            .iter()
            .map(|field| field.key.clone())
            .collect();
        for name in names {
            self.node_mut(methods)?.fields.configure(&name, false, true);
        }
        if error
            && let Value::Ref(parent) = self.get(&Value::Ref(0), "Error")?
            && let Some(parent) = self.prototype_of(parent)?
        {
            self.node_mut(methods)?.kind = Kind::Instance(parent);
        }
        let class = Value::Ref(self.alloc(Kind::Class(constructor, methods))?);
        self.put(methods, "constructor", class.clone(), true)?;
        self.node_mut(methods)?
            .fields
            .configure("constructor", false, true);
        Ok(class)
    }

    pub(super) fn instance_of(&mut self, value: &Value, class: &Value) -> Result<bool, Error> {
        let Value::Ref(mut class) = *class else {
            return Err(Error::Script("expected constructor".into()));
        };
        for _ in 0..MAX_DEPTH {
            let Kind::Bound(bound) = &self.node(class)?.kind else {
                break;
            };
            class = bound.0;
        }
        if self.type_of(&Value::Ref(class))? != "function" {
            return Err(Error::Script("expected constructor".into()));
        }
        let (Some(prototype), Value::Ref(id)) = (self.prototype_of(class)?, value) else {
            return Ok(false);
        };
        let mut id = *id;
        for _ in 0..MAX_DEPTH {
            match self.parent(id)? {
                Some(parent) if parent == prototype => return Ok(true),
                Some(parent) => id = parent,
                None => return Ok(false),
            }
        }
        Err(Error::Script("prototype chain is too long".into()))
    }
}
