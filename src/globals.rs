use super::{Error, FIELD_BYTES, Heap, Kind, Str, Value};

const PRIVATE: &[&str] = &[
    "__isPromise",
    "__wrapIterator",
    "accessorOf",
    "applyDelete",
    "applyGetter",
    "applyReplacements",
    "applySet",
    "applySetter",
    "arrayFallbacks",
    "arrayFrom",
    "canWrite",
    "checkLocale",
    "checkOptions",
    "completeDescriptor",
    "copyProperties",
    "dateFormat",
    "dateTime",
    "defineField",
    "defineKey",
    "deleteKey",
    "describeField",
    "digitOption",
    "drainInto",
    "drainIterator",
    "fieldNames",
    "fillCollection",
    "fireFinalizer",
    "fireTimer",
    "formatDate",
    "getIterator",
    "hasOwnField",
    "isObject",
    "nextEntry",
    "numberFormat",
    "parseJson",
    "proxyApply",
    "proxyDescribe",
    "proxyGet",
    "proxyHas",
    "proxyIterable",
    "proxyKeys",
    "proxyOwnKeys",
    "proxyParts",
    "proxySet",
    "proxyTargetValues",
    "proxyTrap",
    "proxyTyped",
    "proxyValues",
    "readDescriptor",
    "refuse",
    "removeField",
    "resolvePromise",
    "resolveThenable",
    "runExecutor",
    "setKey",
    "stepIterator",
    "stringifyJson",
    "toIndex",
    "toLen",
    "typeofGlobal",
    "unwrapProxy",
];

impl Heap {
    pub(super) fn seal(&mut self) -> Result<(), Error> {
        let fields = self.node(0)?.fields.clone();
        self.charge(fields.len() * FIELD_BYTES)?;
        self.engine = self.alloc(Kind::Object)?;
        self.node_mut(self.engine)?.fields = fields;
        let globals = &mut self.node_mut(0)?.fields;
        globals.retain(|field| !PRIVATE.contains(&field.key.as_str()));
        for index in 0..globals.len() {
            let Some(field) = globals.at_mut(index) else {
                return Err(Error::InvalidBytecode);
            };
            field.enumerable = false;
            if !matches!(
                field.key.as_str(),
                "this" | "undefined" | "NaN" | "Infinity"
            ) {
                field.mutable = true;
                field.configurable = true;
            }
        }
        Ok(())
    }

    pub(super) fn private(&self, name: &str) -> Result<usize, Error> {
        match self.node(self.engine)?.fields.get(name) {
            Some(Value::Ref(id)) => Ok(*id),
            _ => Err(Error::InvalidBytecode),
        }
    }

    pub(super) fn provide(&mut self, name: &str, value: Value) -> Result<(), Error> {
        self.put(self.engine, name, value.clone(), false)?;
        self.put(0, name, value, true)?;
        self.node_mut(0)?.fields.configure(name, false, true);
        Ok(())
    }

    pub(super) fn declare(&mut self, key: &Str, value: Value, mutable: bool) -> Result<(), Error> {
        let node = self.node(0)?;
        if !node.frozen
            && let Some(index) = node.fields.find(key)
            && node
                .fields
                .at(index)
                .is_some_and(|field| field.configurable && !field.mutable)
            && let Some(field) = self.node_mut(0)?.fields.at_mut(index)
        {
            field.mutable = true;
        }
        self.put(0, key, value, mutable)?;
        if !mutable {
            self.node_mut(0)?.fields.configure(key, true, false);
        }
        Ok(())
    }
}
