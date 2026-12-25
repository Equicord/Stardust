use super::{
    ARRAY, DATE, ERROR, Error, FIELD_BYTES, FUNCTION, Heap, Kind, MAP, Name, OBJECT, PROMISE, SET,
    Value, errors,
};

const MAX_DEPTH: usize = 64;

impl Heap {
    fn parent(&self, id: usize) -> Result<Option<usize>, Error> {
        let builtin = match &self.node(id)?.kind {
            Kind::Instance(parent) | Kind::Class(.., parent) => return Ok(Some(*parent)),
            Kind::Array(_) => ARRAY,
            Kind::Promise(_) | Kind::Pending(_) => PROMISE,
            Kind::DateValue(_) => DATE,
            Kind::Map(map) if map.is_set() => SET,
            Kind::Map(_) => MAP,
            Kind::Buffer(_) => return Ok(Some(self.builtin_prototype("ArrayBuffer"))),
            Kind::View(view) => return Ok(Some(self.builtin_prototype(view.name))),
            Kind::WeakMap(_) => return Ok(Some(self.builtin_prototype("WeakMap"))),
            Kind::WeakSet(_) => return Ok(Some(self.builtin_prototype("WeakSet"))),
            Kind::WeakRef(_) => return Ok(Some(self.builtin_prototype("WeakRef"))),
            Kind::FinalizationRegistry(_) => {
                return Ok(Some(self.builtin_prototype("FinalizationRegistry")));
            }
            Kind::Iterator(_) => return Ok(Some(self.iterator_prototype)),
            Kind::Symbol(..) => return Ok(None),
            Kind::UrlValue => return Ok(Some(self.builtin_prototype("URL"))),
            Kind::ParamsValue(_) => return Ok(Some(self.builtin_prototype("URLSearchParams"))),
            Kind::Object | Kind::Global if id != self.prototypes[OBJECT] => OBJECT,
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
            if !name.is_symbol() {
                match (name.text(), &self.node(id)?.kind) {
                    ("prototype", Kind::Class(_, methods, _)) => return Ok(Value::Ref(*methods)),
                    (key @ ("name" | "length"), _)
                        if self.type_of(&Value::Ref(id))? == "function" =>
                    {
                        return self.function_field(id, key);
                    }
                    _ => {}
                }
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
            Kind::Class(_, methods, _) => return Ok(Some(*methods)),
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
        parent: Option<usize>,
    ) -> Result<Value, Error> {
        self.node_mut(methods)?.fields.hide_all();
        if let Some(parent) = parent {
            let Some(prototype) = self.prototype_of(parent)? else {
                return Err(Error::Script("expected a prototype object".into()));
            };
            self.node_mut(methods)?.kind = Kind::Instance(prototype);
        }
        let parent = parent.unwrap_or(self.prototypes[FUNCTION]);
        let class = Value::Ref(self.alloc(Kind::Class(constructor, methods, parent))?);
        self.put(methods, "constructor", class.clone(), true)?;
        self.node_mut(methods)?
            .fields
            .configure("constructor", false, true);
        Ok(class)
    }

    pub(super) fn heritage(&mut self, parent: &Value) -> Result<Value, Error> {
        let Value::Ref(id) = *parent else {
            return Err(Error::Script("expected a class to extend".into()));
        };
        let prototype = self.prototype_of(id)?;
        let constructor = match &self.node(id)?.kind {
            Kind::Class(constructor, ..) => *constructor,
            Kind::Closure(program, index, _)
                if !program.0.functions[*index].arrow && !program.0.functions[*index].is_async =>
            {
                id
            }
            Kind::Native(..)
                if prototype.is_some_and(|id| self.prototypes[ERROR..].contains(&id)) =>
            {
                self.alloc(Kind::Native(errors::init, None))?
            }
            _ if self.type_of(parent)? == "function" => {
                let name = self.function_name(id)?;
                return Err(Error::Script(format!("cannot extend {name}")));
            }
            _ => return Err(Error::Script("expected a class to extend".into())),
        };
        Ok(Value::Ref(constructor))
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
        let id = match value {
            Value::Ref(id) => {
                if matches!(self.node(*id)?.kind, Kind::Symbol(..)) {
                    return Ok(false);
                }
                *id
            }
            Value::Bytes(_) => {
                let bytes = self.builtin_prototype("Uint8Array");
                return Ok(self.prototype_of(class)? == Some(bytes));
            }
            _ => return Ok(false),
        };
        match self.prototype_of(class)? {
            Some(prototype) => self.descends(id, prototype),
            None => Err(Error::Script("expected constructor".into())),
        }
    }

    pub(super) fn descends(&self, mut id: usize, prototype: usize) -> Result<bool, Error> {
        for _ in 0..MAX_DEPTH {
            if let Kind::Proxy(target, _) = self.node(id)?.kind {
                id = target;
                continue;
            }
            match self.parent(id)? {
                Some(parent) if parent == prototype => return Ok(true),
                Some(parent) => id = parent,
                None => return Ok(false),
            }
        }
        Err(Error::Script("prototype chain is too long".into()))
    }
}
