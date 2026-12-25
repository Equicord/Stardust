use super::{
    ARRAY, Error, FIELD_BYTES, Heap, Kind, MAP, Name, SET, STRING, Str, Value, buffers::View,
    collections::spend, maps, symbols, url, weak,
};
use std::{ops::Range, rc::Rc};

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Keys,
    Values,
    Entries,
}

#[derive(Clone)]
pub(super) enum Source {
    Map {
        id: usize,
        next: u64,
        mode: Mode,
    },
    Array {
        id: usize,
        index: usize,
        mode: Mode,
    },
    String {
        text: Str,
        offset: usize,
    },
    Bytes {
        bytes: Rc<Vec<u8>>,
        index: usize,
        mode: Mode,
    },
    Params {
        entries: Vec<(Str, Str)>,
        index: usize,
        mode: Mode,
    },
    Done,
}

#[derive(Clone)]
pub(super) struct Cursor {
    pub tag: &'static str,
    pub source: Source,
}

impl Cursor {
    pub fn trace(&self, todo: &mut Vec<usize>) -> usize {
        size_of::<Self>()
            + match &self.source {
                Source::Map { id, .. } | Source::Array { id, .. } => {
                    todo.push(*id);
                    0
                }
                Source::String { text, .. } => text.capacity(),
                Source::Bytes { bytes, .. } => bytes.len(),
                Source::Params { entries, .. } => {
                    entries.capacity() * size_of::<(Str, Str)>()
                        + entries
                            .iter()
                            .map(|(k, v)| k.capacity() + v.capacity())
                            .sum::<usize>()
                }
                Source::Done => 0,
            }
    }
}

fn identity(_: &mut Heap, this: &Value, _: &[Value], _: &mut Range<u64>) -> Result<Value, Error> {
    Ok(this.clone())
}

fn iterator_next(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = *this else {
        return Err(Error::Script("expected an iterator".into()));
    };
    if !matches!(heap.node(id)?.kind, Kind::Iterator(_)) {
        return Err(Error::Script("expected an iterator".into()));
    }
    let item = heap.step_iterator(id, fuel)?;
    let out = heap.alloc(Kind::Object)?;
    match item {
        Some(value) => {
            heap.put(out, "value", value, true)?;
            heap.put(out, "done", Value::Bool(false), true)?;
        }
        None => {
            heap.put(out, "value", Value::Undefined, true)?;
            heap.put(out, "done", Value::Bool(true), true)?;
        }
    }
    Ok(Value::Ref(out))
}

fn array_iter<const MODE: u8>(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let mode = match MODE {
        0 => Mode::Keys,
        1 => Mode::Values,
        _ => Mode::Entries,
    };
    let cursor = match this {
        Value::Ref(id) => match &heap.node(*id)?.kind {
            Kind::Array(_) => Cursor {
                tag: "Array Iterator",
                source: Source::Array {
                    id: *id,
                    index: 0,
                    mode,
                },
            },
            Kind::View(View { name, .. }) if *name != "DataView" => Cursor {
                tag: "Array Iterator",
                source: Source::Array {
                    id: *id,
                    index: 0,
                    mode,
                },
            },
            _ => return Err(Error::Script("expected an array".into())),
        },
        Value::Bytes(bytes) => Cursor {
            tag: "Array Iterator",
            source: Source::Bytes {
                bytes: bytes.clone(),
                index: 0,
                mode,
            },
        },
        _ => return Err(Error::Script("expected an array".into())),
    };
    Ok(Value::Ref(heap.alloc(Kind::Iterator(Box::new(cursor)))?))
}

fn map_iter<const MODE: u8>(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = *this else {
        return Err(Error::Script("expected a Map or Set".into()));
    };
    let Kind::Map(map) = &heap.node(id)?.kind else {
        return Err(Error::Script("expected a Map or Set".into()));
    };
    let tag = if map.is_set() {
        "Set Iterator"
    } else {
        "Map Iterator"
    };
    let mode = match MODE {
        0 => Mode::Keys,
        1 => Mode::Values,
        _ => Mode::Entries,
    };
    let cursor = Cursor {
        tag,
        source: Source::Map { id, next: 0, mode },
    };
    Ok(Value::Ref(heap.alloc(Kind::Iterator(Box::new(cursor)))?))
}

fn string_iter(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    fuel: &mut Range<u64>,
) -> Result<Value, Error> {
    if matches!(this, Value::Null | Value::Undefined) {
        return Err(Error::Script(
            "cannot convert undefined or null to object".into(),
        ));
    }
    let text: Str = match this {
        Value::String(text) => text.clone(),
        _ => heap.string_value(this, fuel)?.into(),
    };
    let cursor = Cursor {
        tag: "String Iterator",
        source: Source::String { text, offset: 0 },
    };
    Ok(Value::Ref(heap.alloc(Kind::Iterator(Box::new(cursor)))?))
}

fn params_iter<const MODE: u8>(
    heap: &mut Heap,
    this: &Value,
    _: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let Value::Ref(id) = *this else {
        return Err(Error::Script("expected URLSearchParams".into()));
    };
    let entries = url::params_entries(heap, id)?;
    let mode = match MODE {
        0 => Mode::Keys,
        1 => Mode::Values,
        _ => Mode::Entries,
    };
    let cursor = Cursor {
        tag: "URLSearchParams Iterator",
        source: Source::Params {
            entries,
            index: 0,
            mode,
        },
    };
    Ok(Value::Ref(heap.alloc(Kind::Iterator(Box::new(cursor)))?))
}

pub(super) fn wrap_iterator(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    let [Value::Ref(iter), Value::Ref(next)] = args else {
        return Err(Error::InvalidBytecode);
    };
    Ok(Value::Ref(heap.alloc(Kind::UserIterator(*iter, *next))?))
}

impl Heap {
    fn install_method<N: Name + ?Sized>(
        &mut self,
        proto: usize,
        key: &N,
        id: usize,
    ) -> Result<(), Error> {
        self.charge(FIELD_BYTES + key.text().len())?;
        let fields = &mut self.node_mut(proto)?.fields;
        fields.insert_key(key, Value::Ref(id), true);
        fields.configure(key, false, true);
        Ok(())
    }

    pub(super) fn install_iterators(&mut self) -> Result<(), Error> {
        let proto = self.alloc(Kind::Object)?;
        self.iterator_prototype = proto;
        let next = self.alloc(Kind::Native(iterator_next, None))?;
        self.install_method(proto, "next", next)?;
        let self_iter = self.alloc(Kind::Native(identity, None))?;
        let iter_sym = symbols::key(symbols::ITERATOR);
        self.install_method(proto, &iter_sym, self_iter)?;

        let arr_keys = self.alloc(Kind::Native(array_iter::<0>, None))?;
        let arr_values = self.alloc(Kind::Native(array_iter::<1>, None))?;
        let arr_entries = self.alloc(Kind::Native(array_iter::<2>, None))?;
        for proto in [
            self.prototypes[ARRAY],
            self.builtin_prototype("Uint8Array"),
            self.builtin_prototype("Uint16Array"),
            self.builtin_prototype("Uint32Array"),
            self.builtin_prototype("Int32Array"),
        ] {
            self.install_method(proto, "keys", arr_keys)?;
            self.install_method(proto, "values", arr_values)?;
            self.install_method(proto, "entries", arr_entries)?;
            self.install_method(proto, &iter_sym, arr_values)?;
        }

        let map_keys = self.alloc(Kind::Native(map_iter::<0>, None))?;
        let map_values = self.alloc(Kind::Native(map_iter::<1>, None))?;
        let map_entries = self.alloc(Kind::Native(map_iter::<2>, None))?;
        let map_proto = self.prototypes[MAP];
        self.install_method(map_proto, "keys", map_keys)?;
        self.install_method(map_proto, "values", map_values)?;
        self.install_method(map_proto, "entries", map_entries)?;
        self.install_method(map_proto, &iter_sym, map_entries)?;

        let set_proto = self.prototypes[SET];
        self.install_method(set_proto, "keys", map_values)?;
        self.install_method(set_proto, "values", map_values)?;
        self.install_method(set_proto, "entries", map_entries)?;
        self.install_method(set_proto, &iter_sym, map_values)?;

        let str_iter = self.alloc(Kind::Native(string_iter, None))?;
        self.install_method(self.prototypes[STRING], &iter_sym, str_iter)?;

        let p_keys = self.alloc(Kind::Native(params_iter::<0>, None))?;
        let p_values = self.alloc(Kind::Native(params_iter::<1>, None))?;
        let p_entries = self.alloc(Kind::Native(params_iter::<2>, None))?;
        let params_proto = self.builtin_prototype("URLSearchParams");
        self.install_method(params_proto, "keys", p_keys)?;
        self.install_method(params_proto, "values", p_values)?;
        self.install_method(params_proto, "entries", p_entries)?;
        self.install_method(params_proto, &iter_sym, p_entries)?;
        Ok(())
    }

    pub(super) fn step_iterator(
        &mut self,
        id: usize,
        fuel: &mut Range<u64>,
    ) -> Result<Option<Value>, Error> {
        spend(fuel, 1)?;
        let step = {
            let Kind::Iterator(cursor) = &self.node(id)?.kind else {
                return Err(Error::InvalidBytecode);
            };
            match &cursor.source {
                Source::Done => return Ok(None),
                Source::Map {
                    id: target,
                    next,
                    mode,
                } => {
                    let Kind::Map(map) = &self.node(*target)?.kind else {
                        return Err(Error::InvalidBytecode);
                    };
                    match map.step(*next) {
                        Some((next_at, k, v)) => {
                            let is_set = map.is_set();
                            let value = match (*mode, is_set) {
                                (Mode::Keys, _) => Ok(k),
                                (Mode::Values, true) => Ok(k),
                                (Mode::Values, false) => Ok(v),
                                (Mode::Entries, true) => Err((k.clone(), k)),
                                (Mode::Entries, false) => Err((k, v)),
                            };
                            Some((Some(next_at), value))
                        }
                        None => None,
                    }
                }
                Source::Array {
                    id: target,
                    index,
                    mode,
                } => {
                    let len = self.length(&Value::Ref(*target))?;
                    if *index >= len {
                        None
                    } else {
                        let at = *index;
                        let value = match *mode {
                            Mode::Keys => Ok(Value::Number(at as f64)),
                            Mode::Values => Ok(self.item(&Value::Ref(*target), at)?),
                            Mode::Entries => Err((
                                Value::Number(at as f64),
                                self.item(&Value::Ref(*target), at)?,
                            )),
                        };
                        Some((Some((at + 1) as u64), value))
                    }
                }
                Source::Bytes { bytes, index, mode } => {
                    if *index >= bytes.len() {
                        None
                    } else {
                        let at = *index;
                        let byte = Value::Number(f64::from(bytes[at]));
                        let value = match *mode {
                            Mode::Keys => Ok(Value::Number(at as f64)),
                            Mode::Values => Ok(byte),
                            Mode::Entries => Err((Value::Number(at as f64), byte)),
                        };
                        Some((Some((at + 1) as u64), value))
                    }
                }
                Source::String { text, offset } => match text[*offset..].chars().next() {
                    Some(ch) => {
                        let next_off = *offset + ch.len_utf8();
                        let s = if ch.is_ascii() {
                            Str::ascii(ch as u8)
                        } else {
                            ch.to_string().into()
                        };
                        Some((Some(next_off as u64), Ok(Value::String(s))))
                    }
                    None => None,
                },
                Source::Params {
                    entries,
                    index,
                    mode,
                } => match entries.get(*index) {
                    Some((k, v)) => {
                        let value = match *mode {
                            Mode::Keys => Ok(Value::String(k.clone())),
                            Mode::Values => Ok(Value::String(v.clone())),
                            Mode::Entries => {
                                Err((Value::String(k.clone()), Value::String(v.clone())))
                            }
                        };
                        Some((Some((*index + 1) as u64), value))
                    }
                    None => None,
                },
            }
        };
        let Some((advance, value)) = step else {
            if let Kind::Iterator(cursor) = &mut self.node_mut(id)?.kind {
                cursor.source = Source::Done;
            }
            return Ok(None);
        };
        if let Some(next_pos) = advance
            && let Kind::Iterator(cursor) = &mut self.node_mut(id)?.kind
        {
            match &mut cursor.source {
                Source::Map { next, .. } => *next = next_pos,
                Source::Array { index, .. }
                | Source::Bytes { index, .. }
                | Source::Params { index, .. } => *index = next_pos as usize,
                Source::String { offset, .. } => *offset = next_pos as usize,
                Source::Done => {}
            }
        }
        let item = match value {
            Ok(v) => v,
            Err((a, b)) => self.new_array(vec![Some(a), Some(b)])?,
        };
        Ok(Some(item))
    }

    pub(super) fn has_custom_iterator(&self, id: usize) -> Result<bool, Error> {
        let sym = symbols::key(symbols::ITERATOR);
        Ok(self.node(id)?.fields.contains(&sym))
    }

    pub(super) fn iterate_native(&mut self, source: &Value) -> Result<Option<Value>, Error> {
        match source {
            Value::Bytes(_) => Ok(Some(source.clone())),
            Value::String(text) => {
                let cursor = Cursor {
                    tag: "String Iterator",
                    source: Source::String {
                        text: text.clone(),
                        offset: 0,
                    },
                };
                Ok(Some(Value::Ref(
                    self.alloc(Kind::Iterator(Box::new(cursor)))?,
                )))
            }
            Value::Ref(id) => {
                if self.has_custom_iterator(*id)? {
                    return Ok(None);
                }
                match &self.node(*id)?.kind {
                    Kind::Array(_) => Ok(Some(source.clone())),
                    Kind::View(View { name, .. }) if *name != "DataView" => {
                        Ok(Some(source.clone()))
                    }
                    Kind::Iterator(_) => {
                        if self.node(*id)?.fields.contains("next") {
                            return Ok(None);
                        }
                        Ok(Some(source.clone()))
                    }
                    Kind::Map(map) => {
                        let (tag, mode) = if map.is_set() {
                            ("Set Iterator", Mode::Values)
                        } else {
                            ("Map Iterator", Mode::Entries)
                        };
                        let cursor = Cursor {
                            tag,
                            source: Source::Map {
                                id: *id,
                                next: 0,
                                mode,
                            },
                        };
                        Ok(Some(Value::Ref(
                            self.alloc(Kind::Iterator(Box::new(cursor)))?,
                        )))
                    }
                    Kind::ParamsValue(_) => {
                        let entries = url::params_entries(self, *id)?;
                        let cursor = Cursor {
                            tag: "URLSearchParams Iterator",
                            source: Source::Params {
                                entries,
                                index: 0,
                                mode: Mode::Entries,
                            },
                        };
                        Ok(Some(Value::Ref(
                            self.alloc(Kind::Iterator(Box::new(cursor)))?,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    pub(super) fn spread_native(
        &mut self,
        target: &Value,
        source: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<bool, Error> {
        match source {
            Value::Bytes(_) | Value::String(_) => {
                self.spread_array(target, source, fuel)?;
                Ok(true)
            }
            Value::Ref(id) => {
                if self.has_custom_iterator(*id)? {
                    return Ok(false);
                }
                match &self.node(*id)?.kind {
                    Kind::Array(_) => {
                        self.spread_array(target, source, fuel)?;
                        Ok(true)
                    }
                    Kind::View(View { name, .. }) if *name != "DataView" => {
                        self.spread_array(target, source, fuel)?;
                        Ok(true)
                    }
                    Kind::Iterator(_) => {
                        if self.node(*id)?.fields.contains("next") {
                            return Ok(false);
                        }
                        while let Some(item) = self.step_iterator(*id, fuel)? {
                            self.append(target, &item)?;
                        }
                        Ok(true)
                    }
                    Kind::Map(_) | Kind::ParamsValue(_) => {
                        let Some(Value::Ref(iter_id)) = self.iterate_native(source)? else {
                            return Ok(false);
                        };
                        while let Some(item) = self.step_iterator(iter_id, fuel)? {
                            self.append(target, &item)?;
                        }
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            }
            _ => Err(Error::Script("value is not iterable".into())),
        }
    }

    pub(super) fn new_collection(&mut self, kind: &'static str) -> Result<Value, Error> {
        let node = match kind {
            "Map" => Kind::Map(Box::default()),
            "Set" => Kind::Map(Box::new(maps::Map::new_set())),
            "WeakMap" => Kind::WeakMap(Default::default()),
            "WeakSet" => Kind::WeakSet(Default::default()),
            _ => return Err(Error::InvalidBytecode),
        };
        Ok(Value::Ref(self.alloc(node)?))
    }

    pub(super) fn fill_collection_native(
        &mut self,
        kind: &'static str,
        target: &Value,
        source: &Value,
        fuel: &mut Range<u64>,
    ) -> Result<bool, Error> {
        let items = self.new_array(Vec::new())?;
        if !self.spread_native(&items, source, fuel)? {
            return Ok(false);
        }
        let Value::Ref(target_id) = *target else {
            return Err(Error::InvalidBytecode);
        };
        for i in 0..self.length(&items)? {
            spend(fuel, 1)?;
            let item = self.item(&items, i)?;
            match kind {
                "Set" => maps::add_item(self, target, item)?,
                "Map" => {
                    if !matches!(item, Value::Ref(_)) {
                        return Err(Error::Script(
                            "iterator value is not an entry object".into(),
                        ));
                    }
                    let (k, v) = (self.item(&item, 0)?, self.item(&item, 1)?);
                    maps::set_item(self, target, k, v)?;
                }
                "WeakSet" => {
                    let Some(obj) = weak::check_object(self, &item)? else {
                        return Err(Error::Script("WeakSet values must be objects".into()));
                    };
                    self.charge(64)?;
                    let Kind::WeakSet(entries) = &mut self.node_mut(target_id)?.kind else {
                        return Err(Error::InvalidBytecode);
                    };
                    entries.insert(obj);
                }
                "WeakMap" => {
                    if !matches!(item, Value::Ref(_)) {
                        return Err(Error::Script(
                            "iterator value is not an entry object".into(),
                        ));
                    }
                    let (k, v) = (self.item(&item, 0)?, self.item(&item, 1)?);
                    let Some(obj) = weak::check_object(self, &k)? else {
                        return Err(Error::Script("WeakMap keys must be objects".into()));
                    };
                    self.charge(128 + super::payload(&v))?;
                    let Kind::WeakMap(entries) = &mut self.node_mut(target_id)?.kind else {
                        return Err(Error::InvalidBytecode);
                    };
                    entries.insert(obj, v);
                }
                _ => return Err(Error::InvalidBytecode),
            }
        }
        Ok(true)
    }
}
