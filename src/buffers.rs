use super::{Error, Heap, Kind, Value};

#[derive(Clone, Copy)]
pub(super) struct View {
    pub buffer: usize,
    pub start: usize,
    pub bytes: usize,
    pub name: &'static str,
}

fn bounds() -> Error {
    Error::Script("buffer offset or length out of range".into())
}

fn index(value: Option<&Value>, default: usize) -> Result<usize, Error> {
    let Some(value) = value else {
        return Ok(default);
    };
    if matches!(value, Value::Undefined) {
        return Ok(default);
    }
    let n = value.number()?.trunc();
    if n < 0. || n > 9007199254740991. {
        return Err(bounds());
    }
    Ok(n as usize)
}

fn width(name: &str) -> usize {
    if matches!(name, "Uint32Array" | "Int32Array") {
        4
    } else if name == "Uint16Array" {
        2
    } else {
        1
    }
}

impl View {
    pub fn len(self) -> usize {
        self.bytes / width(self.name)
    }

    fn range(self, offset: usize, size: usize) -> Result<std::ops::Range<usize>, Error> {
        if offset > self.bytes || size > self.bytes - offset {
            return Err(bounds());
        }
        let start = self.start + offset;
        Ok(start..start + size)
    }

    pub fn read(self, heap: &Heap, i: usize) -> Result<Value, Error> {
        if i >= self.len() {
            return Ok(Value::Undefined);
        }
        let w = width(self.name);
        let b = &heap.buffer(self.buffer)?[self.range(i * w, w)?];
        Ok(Value::Number(if w == 1 {
            b[0] as f64
        } else if w == 2 {
            u16::from_le_bytes([b[0], b[1]]) as f64
        } else {
            let n = u32::from_le_bytes(b.try_into().map_err(|_| bounds())?);
            if self.name == "Int32Array" {
                n as i32 as f64
            } else {
                n as f64
            }
        }))
    }

    pub fn write(
        self,
        heap: &mut Heap,
        offset: usize,
        w: usize,
        little: bool,
        v: &Value,
    ) -> Result<(), Error> {
        let range = self.range(offset, w)?;
        let n = (v.number()?.trunc() % 4294967296.) as i64 as u32;
        let Kind::Buffer(bytes) = &mut heap.node_mut(self.buffer)?.kind else {
            return Err(Error::InvalidBytecode);
        };
        if little {
            bytes[range].copy_from_slice(&n.to_le_bytes()[..w])
        } else {
            bytes[range].copy_from_slice(&n.to_be_bytes()[4 - w..])
        }
        Ok(())
    }

    pub fn set(self, heap: &mut Heap, i: usize, value: &Value) -> Result<(), Error> {
        let w = width(self.name);
        if i < self.len() {
            self.write(heap, i * w, w, true, value)?
        }
        Ok(())
    }
}

impl Heap {
    pub(super) fn buffer(&self, id: usize) -> Result<&[u8], Error> {
        let Kind::Buffer(bytes) = &self.node(id)?.kind else {
            return Err(Error::Script("expected ArrayBuffer".into()));
        };
        Ok(bytes)
    }

    pub(super) fn byte_slice(&self, id: usize) -> Result<&[u8], Error> {
        if let Kind::View(view) = self.node(id)?.kind {
            return Ok(&self.buffer(view.buffer)?[view.range(0, view.bytes)?]);
        }
        self.buffer(id)
    }

    pub(super) fn bytes(&mut self, bytes: Vec<u8>) -> Result<Value, Error> {
        self.charge(bytes.capacity())?;
        let len = bytes.len();
        let buffer = self.alloc(Kind::Buffer(bytes))?;
        self.view(View {
            buffer,
            start: 0,
            bytes: len,
            name: "Uint8Array",
        })
    }

    fn view(&mut self, view: View) -> Result<Value, Error> {
        let id = self.alloc(Kind::View(view))?;
        let methods: &[&'static str] = if view.name == "DataView" {
            &[
                "getUint8",
                "getUint16",
                "getUint32",
                "setUint8",
                "setUint16",
                "setUint32",
            ]
        } else if view.name == "Uint8Array" {
            &["set", "subarray", "fill", "toBase64"]
        } else {
            &["set", "subarray", "fill"]
        };
        for method in methods {
            let f = self.alloc(Kind::Builtin(method))?;
            self.put(id, *method, Value::Ref(f), false)?;
        }
        self.hide_fields(id)?;
        Ok(Value::Ref(id))
    }

    pub(super) fn typed(
        &mut self,
        name: &'static str,
        args: &[Value],
        fuel: &mut std::ops::Range<u64>,
    ) -> Result<Value, Error> {
        let w = width(name);
        if let Some(Value::Ref(id)) = args.first()
            && let Kind::Buffer(data) = &self.node(*id)?.kind
            && name != "ArrayBuffer"
        {
            let start = index(args.get(1), 0)?;
            let remaining = data.len().checked_sub(start).ok_or_else(bounds)?;
            let count = index(args.get(2), remaining / w)?;
            if !start.is_multiple_of(w)
                || count > remaining / w
                || (matches!(args.get(2), None | Some(Value::Undefined))
                    && !remaining.is_multiple_of(w))
            {
                return Err(bounds());
            }
            return self.view(View {
                buffer: *id,
                start,
                bytes: count * w,
                name,
            });
        }
        if name == "DataView" {
            return Err(Error::Script("expected ArrayBuffer".into()));
        }
        let source = args
            .first()
            .filter(|v| matches!(v, Value::Ref(_) | Value::Bytes(_)));
        let count = if let Some(v) = source {
            index(Some(&self.get(v, "length")?), 0)?
        } else {
            index(args.first(), 0)?
        };
        let bytes = count.checked_mul(w).ok_or(Error::HeapLimit)?;
        self.charge(bytes)?;
        if source.is_some() && count > 0 && fuel.nth(count - 1).is_none() {
            return Err(Error::InstructionLimit);
        }
        let buffer = self.alloc(Kind::Buffer(vec![0; bytes]))?;
        if name == "ArrayBuffer" {
            return Ok(Value::Ref(buffer));
        }
        let view = View {
            buffer,
            start: 0,
            bytes,
            name,
        };
        if let Some(source) = source {
            for i in 0..count {
                let item = self.item(source, i)?;
                view.set(self, i, &item)?;
            }
        }
        self.view(view)
    }

    pub(super) fn view_method(
        &mut self,
        method: &str,
        receiver: &Value,
        args: &[Value],
        fuel: &mut std::ops::Range<u64>,
    ) -> Result<Value, Error> {
        let Value::Ref(id) = receiver else {
            return Err(bounds());
        };
        let Kind::View(view) = self.node(*id)?.kind else {
            return Err(bounds());
        };
        if matches!(method, "subarray" | "fill") {
            let relative = |arg: Option<&Value>, default: usize| -> Result<usize, Error> {
                let Some(v) = arg.filter(|v| !matches!(v, Value::Undefined)) else {
                    return Ok(default);
                };
                let n = v
                    .number()
                    .map_err(|_| Error::Script("expected a number".into()))?
                    .trunc() as isize;
                Ok(if n < 0 {
                    view.len().saturating_sub(n.unsigned_abs())
                } else {
                    (n as usize).min(view.len())
                })
            };
            let at = usize::from(method == "fill");
            let start = relative(args.get(at), 0)?;
            let end = relative(args.get(at + 1), view.len())?;
            if method == "fill" {
                let value = args.first().unwrap_or(&Value::Undefined);
                let value = value
                    .number()
                    .map_err(|_| Error::Script("expected a number".into()))?;
                super::collections::spend(fuel, end.saturating_sub(start))?;
                for i in start..end {
                    view.set(self, i, &Value::Number(value))?
                }
                return Ok(receiver.clone());
            }
            let w = width(view.name);
            return self.view(View {
                start: view.start + start * w,
                bytes: end.saturating_sub(start) * w,
                ..view
            });
        }
        if method == "set" {
            let src = args.first().ok_or_else(bounds)?;
            let start = index(args.get(1), 0)?;
            let len = index(Some(&self.get(src, "length")?), 0)?;
            if start > view.len() || len > view.len() - start {
                return Err(bounds());
            }
            if len > 0 && fuel.nth(len - 1).is_none() {
                return Err(Error::InstructionLimit);
            }
            self.charge(len.checked_mul(8).ok_or(Error::HeapLimit)?)?;
            let values = (0..len)
                .map(|i| self.item(src, i)?.number())
                .collect::<Result<Vec<_>, Error>>()?;
            for (i, v) in values.into_iter().enumerate() {
                view.set(self, start + i, &Value::Number(v))?
            }
            return Ok(Value::Undefined);
        }
        let offset = index(args.first(), 0)?;
        let size = if method.ends_with("32") {
            4
        } else if method.ends_with("16") {
            2
        } else {
            1
        };
        let write = method.starts_with("set");
        let little = args
            .get(if write { 2 } else { 1 })
            .is_some_and(Value::truthy);
        if write {
            view.write(
                self,
                offset,
                size,
                little,
                args.get(1).unwrap_or(&Value::Undefined),
            )?;
            return Ok(Value::Undefined);
        }
        let data = &self.buffer(view.buffer)?[view.range(offset, size)?];
        let mut bytes = [0; 4];
        let n = if little {
            bytes[..size].copy_from_slice(data);
            u32::from_le_bytes(bytes)
        } else {
            bytes[4 - size..].copy_from_slice(data);
            u32::from_be_bytes(bytes)
        };
        Ok(Value::Number(n as f64))
    }
}
