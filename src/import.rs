use super::{Error, FIELD_BYTES, Heap, IndexMap, Json, Kind, Str, Value, payload};
use serde::de::{DeserializeSeed, Deserializer, Error as DeError, MapAccess, SeqAccess, Visitor};

impl crate::Plugin {
    pub fn dispatch_raw(
        &mut self,
        event: &str,
        data: &[u8],
        before: bool,
    ) -> Result<Option<Json>, Error> {
        let mut parsed = false;
        let result = self.sandbox.dispatch_with(
            &self.receiver,
            if before { "gatewayBefore" } else { "gateway" },
            event,
            self.sandbox.limits.timeout,
            |heap| {
                let mut error = Error::Closed;
                parsed = true;
                let mut parser = serde_json::Deserializer::from_slice(data);
                let value = Input {
                    heap,
                    depth: 0,
                    error: &mut error,
                }
                .deserialize(&mut parser)
                .map_err(|_| error)?;
                parser.end().map_err(|_| Error::Closed)?;
                Ok(value)
            },
        )?;
        if !parsed {
            serde_json::from_slice::<Json>(data).map_err(|_| Error::Closed)?;
        }
        Ok(result)
    }
}

impl Heap {
    pub(super) fn parse_json(&mut self, text: &str) -> Result<Value, Error> {
        let mut error = Error::Closed;
        let mut parser = serde_json::Deserializer::from_str(text);
        let input = Input {
            heap: self,
            depth: 0,
            error: &mut error,
        };
        input
            .deserialize(&mut parser)
            .and_then(|value| parser.end().map(|_| value))
            .map_err(|e| match error {
                Error::Closed => Error::Script(e.to_string()),
                error => error,
            })
    }
}

struct Input<'a> {
    heap: &'a mut Heap,
    depth: usize,
    error: &'a mut Error,
}

impl Input<'_> {
    fn child(&mut self) -> Input<'_> {
        Input {
            heap: self.heap,
            depth: self.depth + 1,
            error: self.error,
        }
    }

    fn fail<E: DeError>(&mut self, error: Error) -> E {
        *self.error = error;
        E::custom(&self.error)
    }
}

impl<'de> DeserializeSeed<'de> for Input<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(mut self, deserializer: D) -> Result<Value, D::Error> {
        if self.depth > 64 {
            return Err(self.fail(Error::StackLimit));
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Input<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, b: bool) -> Result<Value, E> {
        Ok(Value::Bool(b))
    }

    fn visit_i64<E>(self, n: i64) -> Result<Value, E> {
        Ok(Value::Number(n as f64))
    }

    fn visit_u64<E>(self, n: u64) -> Result<Value, E> {
        Ok(Value::Number(n as f64))
    }

    fn visit_f64<E>(self, n: f64) -> Result<Value, E> {
        Ok(Value::Number(n))
    }

    fn visit_str<E>(self, s: &str) -> Result<Value, E> {
        Ok(Value::String(s.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Value, A::Error> {
        let id = self.heap.alloc(Kind::Array).map_err(|e| self.fail(e))?;
        let mut fields = IndexMap::new();
        while let Some(value) = seq.next_element_seed(self.child())? {
            let key = fields.len().to_string();
            self.heap
                .charge(FIELD_BYTES + key.len() + payload(&value))
                .map_err(|e| self.fail(e))?;
            fields.insert(key.into(), (value, true));
        }
        let len = fields.len();
        self.heap.node_mut(id).map_err(DeError::custom)?.fields = fields;
        self.heap
            .put(id, "length", Value::Number(len as f64), false)
            .map_err(|e| self.fail(e))?;
        Ok(Value::Ref(id))
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let id = self.heap.alloc(Kind::Object).map_err(|e| self.fail(e))?;
        let mut fields = IndexMap::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value_seed(self.child())?;
            self.heap
                .charge(FIELD_BYTES + key.len() + payload(&value))
                .map_err(|e| self.fail(e))?;
            fields.insert(key.into(), (value, true));
        }
        fields.sort_unstable_by(|a: &Str, _, b, _| a.as_str().cmp(b.as_str()));
        self.heap.node_mut(id).map_err(DeError::custom)?.fields = fields;
        Ok(Value::Ref(id))
    }
}
