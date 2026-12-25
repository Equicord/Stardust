use crate::{
    Error, Limits, Program, Str, Value,
    bytecode::{Function, Loop, Op, Source},
};

use oxc_syntax::operator::{BinaryOperator, UnaryOperator};
use serde_json::Value as Json;

use std::cell::Cell;
use std::rc::Rc;
#[path = "accessors.rs"]
mod accessors;
#[path = "arrays.rs"]
mod arrays;
#[path = "buffers.rs"]
mod buffers;
#[path = "collections.rs"]
mod collections;
#[path = "date.rs"]
mod date;
#[path = "extra.rs"]
mod extra;
#[path = "fields.rs"]
mod fields;
#[path = "globals.rs"]
mod globals;
#[path = "import.rs"]
mod import;
#[path = "intrinsics.rs"]
mod intrinsics;
#[path = "jobs.rs"]
mod jobs;
#[path = "json.rs"]
mod json;
#[path = "loops.rs"]
mod loops;
#[path = "maps.rs"]
mod maps;
#[path = "properties.rs"]
mod properties;
#[path = "proxy.rs"]
mod proxy;
#[path = "regexp.rs"]
mod regexp;
#[path = "remove.rs"]
mod remove;
#[path = "rest.rs"]
mod rest;
#[path = "strings.rs"]
mod strings;
#[path = "timers.rs"]
mod timers;
#[path = "url.rs"]
mod url;
use fields::{Fields, Name};
use jobs::{Handler, Job, Queue};
use std::time::{Duration, Instant};

type JsonHost = Rc<dyn Fn(&[Json]) -> Result<Json, Error>>;
type Host = Rc<dyn Fn(&[Value]) -> Result<Value, Error>>;
type Native = fn(&mut Heap, &Value, &[Value], &mut std::ops::Range<u64>) -> Result<Value, Error>;
const FIELD_BYTES: usize = 128;
const ITEM_BYTES: usize = 32;
const SPARSE_GAP: usize = 1024;
const MAP_BYTES: usize = 512;
const CHECK_STEPS: u64 = 512;
const CHECK_BYTES: usize = 64 << 10;
const LARGE_TEXT: usize = 1024;
const BUILTINS: [&str; 7] = ["Array", "String", "Number", "Promise", "Date", "Map", "Set"];
const ARRAY: usize = 0;
const STRING: usize = 1;
const NUMBER: usize = 2;
const PROMISE: usize = 3;
const DATE: usize = 4;
const MAP: usize = 5;
const SET: usize = 6;
const SETTINGS: u8 = 1;
const HOOKS: u8 = 2;

#[derive(Clone)]
enum Kind {
    Global,
    Env(usize, Vec<Option<Value>>),
    Object,
    Class(usize, usize, bool),
    Instance(usize),
    Array(Array),
    Closure(Program, usize, usize),
    Host(Host),
    Timer(Option<bool>),
    JsonHost(JsonHost),
    Json(&'static str),
    Pending(Vec<Job>),
    Promise(Result<Value, Value>),
    NewPromise,
    Settle(usize, bool),
    Url,
    UrlValue,
    ParamsValue(Option<usize>),
    SearchParams,
    UrlMethod(&'static str),
    Date,
    DateValue(f64),
    DateMethod(&'static str),
    RegExp,
    RegexTest,
    RegexExec,
    Getter(Option<usize>, Option<usize>),
    Bound(Box<(usize, Value, Vec<Value>)>),
    Bind,
    StringMethod(&'static str),
    Builtin(&'static str),
    Native(Native, Option<usize>),
    Loop(Program, Loop, Option<usize>),
    Map(Box<maps::Map>),
    Proxy(usize, usize),
    DefinePlugin,
    Freeze,
    Keys,
    Buffer(Vec<u8>),
    WeakMap(std::collections::HashMap<usize, Value>),
    View(buffers::View),
}

#[derive(Clone, Default)]
struct Heap {
    clean: Cell<u8>,
    settings_bytes: usize,
    nodes: Vec<Option<Node>>,
    free: Vec<usize>,
    tenured: Vec<bool>,
    young: Vec<usize>,
    tenured_bytes: usize,
    collect_below: usize,
    remaining: usize,
    bind: usize,
    engine: usize,
    prototypes: [usize; BUILTINS.len()],
    timers: timers::Timers,
    regexes: std::collections::VecDeque<regexp::Cached>,
    keys: Vec<Str>,
}

#[derive(Clone)]
struct Node {
    watched: Cell<u8>,
    frozen: bool,
    kind: Kind,
    fields: Fields,
}

impl Node {
    fn watch(&self, flag: u8) {
        self.watched.set(self.watched.get() | flag);
    }
}

#[derive(Clone, Default)]
struct Array {
    items: Vec<Option<Value>>,
    len: usize,
}

fn array_index(key: &str) -> Option<usize> {
    let digits = key.as_bytes();
    if !digits.first().is_some_and(u8::is_ascii_digit)
        || digits.len() > 10
        || (digits[0] == b'0' && digits.len() > 1)
    {
        return None;
    }
    let index = key.parse::<u32>().ok()?;
    (index < u32::MAX).then_some(index as usize)
}

fn unshared(value: &Value) -> bool {
    match value {
        Value::String(s) => s.is_unique(),
        Value::Bytes(b) => Rc::strong_count(b) == 1,
        _ => true,
    }
}

fn freed(value: &Value) -> usize {
    if unshared(value) { payload(value) } else { 0 }
}

fn payload(value: &Value) -> usize {
    match value {
        Value::String(s) => s.capacity(),
        Value::Bytes(b) => b.len(),
        _ => 0,
    }
}

impl Heap {
    fn string_value(
        &self,
        value: &Value,
        fuel: &mut std::ops::Range<u64>,
    ) -> Result<String, Error> {
        let mut out = String::new();
        let mut parents = Vec::new();
        self.append_string(value, &mut out, &mut parents, fuel)?;
        Ok(out)
    }

    fn append_string(
        &self,
        value: &Value,
        out: &mut String,
        parents: &mut Vec<usize>,
        fuel: &mut std::ops::Range<u64>,
    ) -> Result<(), Error> {
        fuel.next().ok_or(Error::InstructionLimit)?;
        let text = if let Value::Ref(id) = value {
            match self.node(*id)?.kind {
                Kind::UrlValue => self.get(value, "href")?.text()?,
                Kind::ParamsValue(_) => self.get(value, "#query")?.text()?,
                Kind::Array(_) => {
                    if parents.contains(id) {
                        return Ok(());
                    }
                    if parents.len() >= 32 {
                        return Err(Error::StackLimit);
                    }
                    parents.push(*id);
                    let len = self.array(*id)?.len;
                    if len > self.remaining {
                        return Err(Error::HeapLimit);
                    }
                    for i in 0..len {
                        fuel.next().ok_or(Error::InstructionLimit)?;
                        if i > 0 {
                            if out.len() >= self.remaining {
                                return Err(Error::HeapLimit);
                            }
                            out.push(',');
                        }
                        let item = self.item(value, i)?;
                        if !matches!(item, Value::Undefined | Value::Null) {
                            self.append_string(&item, out, parents, fuel)?
                        }
                    }
                    parents.pop();
                    return Ok(());
                }
                Kind::Object | Kind::Map(_) if !self.node(*id)?.fields.contains("toString") => {
                    "[object Object]".into()
                }
                _ => value.text()?,
            }
        } else {
            value.text()?
        };
        if out.len().saturating_add(text.len()) > self.remaining {
            return Err(Error::HeapLimit);
        }
        out.push_str(&text);
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Error::HeapLimit)?;
        if self.regexes.len() * regexp::RESERVE > self.remaining {
            self.regexes.truncate(self.remaining / regexp::RESERVE);
        }
        Ok(())
    }

    fn alloc(&mut self, kind: Kind) -> Result<usize, Error> {
        self.charge(size_of::<Node>() + 32)?;
        let node = Some(Node {
            watched: Cell::new(0),
            frozen: false,
            kind,
            fields: Fields::default(),
        });
        let index = if let Some(index) = self.free.pop() {
            self.nodes[index] = node;
            index
        } else {
            self.nodes.push(node);
            self.nodes.len() - 1
        };
        if !self.tenured.is_empty() {
            self.young.push(index);
        }
        Ok(index)
    }

    fn node(&self, id: usize) -> Result<&Node, Error> {
        self.nodes
            .get(id)
            .and_then(Option::as_ref)
            .ok_or(Error::InvalidBytecode)
    }

    fn node_mut(&mut self, id: usize) -> Result<&mut Node, Error> {
        if self.tenured.get(id) == Some(&true) {
            self.tenured.clear();
        }
        let node = self
            .nodes
            .get_mut(id)
            .and_then(Option::as_mut)
            .ok_or(Error::InvalidBytecode)?;
        *self.clean.get_mut() &= !node.watched.get();
        Ok(node)
    }

    fn put<N: Name + ?Sized>(
        &mut self,
        id: usize,
        key: &N,
        value: Value,
        mutable: bool,
    ) -> Result<(), Error> {
        let node = self.node(id)?;
        if matches!(node.kind, Kind::Array(_))
            && let Some(index) = array_index(key.text())
        {
            return self.put_item(id, index, value);
        }
        self.put_field(id, key, value, mutable)
    }

    fn put_field<N: Name + ?Sized>(
        &mut self,
        id: usize,
        key: &N,
        value: Value,
        mutable: bool,
    ) -> Result<(), Error> {
        let node = self.node(id)?;
        let position = node.fields.find(key);
        let existing = position.and_then(|position| node.fields.at(position));
        if node.frozen || existing.is_some_and(|field| !field.mutable) {
            return Err(Error::Script(format!("cannot assign to {}", key.text())));
        }
        let refund = existing.map_or(0, |field| freed(&field.value));
        let cost = if existing.is_some() {
            0
        } else {
            FIELD_BYTES + key.text().len()
        };
        self.charge(cost + payload(&value))?;
        self.remaining += refund;
        let fields = &mut self.node_mut(id)?.fields;
        if let Some(field) = position.and_then(|position| fields.at_mut(position)) {
            field.value = value;
            field.mutable = mutable;
        } else {
            fields.push(key.owned(), value, mutable);
        }
        Ok(())
    }

    fn put_item(&mut self, id: usize, index: usize, value: Value) -> Result<(), Error> {
        let array = self.array(id)?;
        let node = self.node(id)?;
        if node.frozen {
            return Err(Error::Script(format!("cannot assign to {index}")));
        }
        if index > array.items.len() + SPARSE_GAP
            || (!node.fields.is_empty() && node.fields.contains(index.to_string().as_str()))
        {
            self.put_field(id, index.to_string().as_str(), value, true)?;
            let array = self.array_mut(id)?;
            array.len = array.len.max(index + 1);
            return Ok(());
        }
        let refund = array
            .items
            .get(index)
            .and_then(Option::as_ref)
            .map_or(0, freed);
        let added = (index + 1).saturating_sub(array.items.len());
        self.charge(added * ITEM_BYTES + payload(&value))?;
        self.remaining += refund;
        let array = self.array_mut(id)?;
        if added > 1 {
            array.items.resize(index, None);
        }
        if added > 0 {
            array.items.push(Some(value));
            array.len = array.len.max(index + 1);
        } else {
            array.items[index] = Some(value);
        }
        Ok(())
    }

    fn array(&self, id: usize) -> Result<&Array, Error> {
        match &self.node(id)?.kind {
            Kind::Array(array) => Ok(array),
            _ => Err(Error::InvalidBytecode),
        }
    }

    fn array_mut(&mut self, id: usize) -> Result<&mut Array, Error> {
        match &mut self.node_mut(id)?.kind {
            Kind::Array(array) => Ok(array),
            _ => Err(Error::InvalidBytecode),
        }
    }

    fn new_array(&mut self, items: Vec<Option<Value>>) -> Result<Value, Error> {
        let bytes = items.iter().flatten().map(payload).sum::<usize>();
        self.charge(items.len() * ITEM_BYTES + bytes)?;
        let len = items.len();
        Ok(Value::Ref(self.alloc(Kind::Array(Array { items, len }))?))
    }

    fn item(&self, source: &Value, index: usize) -> Result<Value, Error> {
        if let Value::Ref(id) = source
            && let Kind::Array(array) = &self.node(*id)?.kind
            && let Some(Some(value)) = array.items.get(index)
        {
            return Ok(value.clone());
        }
        self.get(source, index.to_string().as_str())
    }

    fn element(&self, source: &Value, index: f64) -> Result<Option<Value>, Error> {
        let at = index as usize;
        if at as f64 != index {
            return Ok(None);
        }
        Ok(match source {
            Value::Ref(id) => match &self.node(*id)?.kind {
                Kind::Array(array) => array.items.get(at).cloned().flatten(),
                Kind::View(view) if view.name != "DataView" => Some(view.read(self, at)?),
                _ => None,
            },
            Value::String(text) => text.byte(at).map(|b| Value::String(Str::ascii(b))),
            _ => None,
        })
    }

    #[inline(always)]
    fn field(&self, source: &Value, key: &Str) -> Result<Option<Value>, Error> {
        let id = match source {
            Value::Ref(id) => id,
            Value::String(text) if text.len() <= LARGE_TEXT && *key == "length" => {
                return Ok(Some(Value::Number(text.units() as f64)));
            }
            _ => return Ok(None),
        };
        let node = self.node(*id)?;
        let value = match &node.kind {
            Kind::Object => node.fields.get(key).or(Some(&Value::Undefined)),
            Kind::Array(array) if *key == "length" => {
                return Ok(Some(Value::Number(array.len as f64)));
            }
            _ => None,
        };
        Ok(match value {
            Some(Value::Ref(id)) if matches!(self.node(*id)?.kind, Kind::Getter(..)) => None,
            value => value.cloned(),
        })
    }

    fn length(&self, source: &Value) -> Result<usize, Error> {
        if let Value::Ref(id) = source
            && let Kind::Array(array) = &self.node(*id)?.kind
        {
            return Ok(array.len);
        }
        match self.get(source, "length")? {
            Value::Number(len) => Ok(len as usize),
            _ => Err(Error::InvalidBytecode),
        }
    }

    fn has<N: Name + ?Sized>(&self, id: usize, key: &N) -> Result<bool, Error> {
        let node = self.node(id)?;
        if let Kind::Array(array) = &node.kind {
            if let Some(index) = array_index(key.text())
                && matches!(array.items.get(index), Some(Some(_)))
            {
                return Ok(true);
            }
            if key.text() == "length" {
                return Ok(true);
            }
        }
        Ok(node.fields.contains(key))
    }

    fn scope(&self, mut id: usize, depth: u16) -> Result<usize, Error> {
        for _ in 0..depth {
            let Kind::Env(parent, _) = self.node(id)?.kind else {
                return Err(Error::InvalidBytecode);
            };
            id = parent;
        }
        Ok(id)
    }

    fn hide_fields(&mut self, id: usize) -> Result<(), Error> {
        self.node_mut(id)?.fields.hide();
        Ok(())
    }

    fn slot(&mut self, id: usize, slot: usize) -> Result<&mut Option<Value>, Error> {
        let Kind::Env(_, slots) = &mut self.node_mut(id)?.kind else {
            return Err(Error::InvalidBytecode);
        };
        slots.get_mut(slot).ok_or(Error::InvalidBytecode)
    }

    fn property<N: Name + ?Sized>(&self, parent: &Value, key: &N) -> Result<Value, Error> {
        let Value::Ref(id) = parent else {
            return Ok(Value::Undefined);
        };
        Ok(self
            .node(*id)?
            .fields
            .get(key)
            .cloned()
            .unwrap_or(Value::Undefined))
    }

    fn prototype(&self, builtin: usize) -> Value {
        Value::Ref(self.prototypes[builtin])
    }

    fn keys(&mut self, obj: usize, hidden: bool) -> Result<Value, Error> {
        let node = self.node(obj)?;
        let mut keys = Vec::with_capacity(node.fields.len());
        if let Kind::View(view) = &node.kind
            && view.name != "DataView"
        {
            if view.len() > self.remaining / (ITEM_BYTES + Str::OVERHEAD) {
                return Err(Error::HeapLimit);
            }
            keys.extend((0..view.len()).map(|i| Str::from(i.to_string())));
        }
        if let Kind::Array(array) = &node.kind {
            if array.items.len() > self.remaining / (ITEM_BYTES + Str::OVERHEAD) {
                return Err(Error::HeapLimit);
            }
            keys.extend(
                (0..array.items.len())
                    .filter(|i| array.items[*i].is_some())
                    .map(|i| Str::from(i.to_string())),
            );
            if hidden {
                keys.push("length".into());
            }
        }
        let named = keys.len();
        keys.extend(
            node.fields
                .iter()
                .filter(|field| hidden || field.enumerable)
                .map(|field| field.key.clone()),
        );
        if keys[named..].iter().any(|key| array_index(key).is_some()) {
            keys.sort_by_key(|key| array_index(key).unwrap_or(usize::MAX));
        }
        self.new_array(
            keys.into_iter()
                .map(|key| Some(Value::String(key)))
                .collect(),
        )
    }

    fn get<N: Name + ?Sized>(&self, receiver: &Value, name: &N) -> Result<Value, Error> {
        let key = name.text();
        if key == "bind" && self.type_of(receiver)? == "function" {
            return Ok(Value::Ref(self.bind));
        }
        if let Value::Ref(id) = receiver {
            match self.node(*id)?.kind {
                Kind::Buffer(ref b) if key == "byteLength" => {
                    return Ok(Value::Number(b.len() as f64));
                }
                Kind::View(view) => match key {
                    "buffer" => return Ok(Value::Ref(view.buffer)),
                    "byteLength" => return Ok(Value::Number(view.bytes as f64)),
                    "byteOffset" => return Ok(Value::Number(view.start as f64)),
                    "length" if view.name != "DataView" => {
                        return Ok(Value::Number(view.len() as f64));
                    }
                    _ if view.name != "DataView" => {
                        if let Ok(i) = key.parse::<usize>()
                            && i.to_string() == key
                        {
                            return view.read(self, i);
                        }
                    }
                    _ => {}
                },
                Kind::Array(ref array) => {
                    if key == "length" {
                        return Ok(Value::Number(array.len as f64));
                    }
                    if let Some(index) = array_index(key)
                        && let Some(Some(value)) = array.items.get(index)
                    {
                        return Ok(value.clone());
                    }
                    if let Some(value) = self.node(*id)?.fields.get(name) {
                        return Ok(value.clone());
                    }
                    return self.property(&self.prototype(ARRAY), name);
                }
                _ => {}
            }
        }
        match receiver {
            Value::Ref(id)
                if matches!(self.node(*id)?.kind, Kind::Instance(_))
                    && !self.node(*id)?.fields.contains(name) =>
            {
                let Kind::Instance(class) = self.node(*id)?.kind else {
                    return Err(Error::InvalidBytecode);
                };
                let methods = match self.node(class)?.kind {
                    Kind::Class(_, methods, _) => Value::Ref(methods),
                    Kind::Closure(..) => self.property(&Value::Ref(class), "prototype")?,
                    _ => return Err(Error::InvalidBytecode),
                };
                self.property(&methods, name)
            }
            Value::Ref(id)
                if matches!(self.node(*id)?.kind, Kind::Promise(_) | Kind::Pending(_))
                    && matches!(key, "then" | "catch") =>
            {
                let proto = self.prototype(PROMISE);
                self.property(&proto, name)
            }
            Value::Ref(id)
                if matches!(self.node(*id)?.kind, Kind::DateValue(_))
                    && !self.node(*id)?.fields.contains(name) =>
            {
                let prototype = self.prototype(DATE);
                self.property(&prototype, name)
            }

            Value::Ref(id) if let Kind::Map(map) = &self.node(*id)?.kind => {
                if key == "size" {
                    return Ok(Value::Number(map.len() as f64));
                }
                let own = self.property(receiver, name)?;
                if own != Value::Undefined {
                    return Ok(own);
                }
                let proto = self.prototype(if map.is_set() { SET } else { MAP });
                self.property(&proto, name)
            }
            Value::Ref(_) => self.property(receiver, name),
            Value::String(s) if key == "length" => Ok(Value::Number(s.units() as f64)),
            Value::String(s) => {
                if let Some(index) = array_index(key) {
                    let unit = if s.is_ascii() {
                        s.as_bytes().get(index).map(|b| u16::from(*b))
                    } else {
                        s.encode_utf16().nth(index)
                    };
                    return match unit {
                        Some(unit) if unit < 128 => Ok(Value::String(Str::ascii(unit as u8))),
                        Some(unit) => Ok(Value::String(
                            String::from_utf16(&[unit])
                                .map_err(|_| Error::Unsupported("unpaired surrogate".into()))?
                                .into(),
                        )),
                        None => Ok(Value::Undefined),
                    };
                }
                let proto = self.prototype(STRING);
                self.property(&proto, name)
            }
            Value::Number(_) => {
                let proto = self.prototype(NUMBER);
                self.property(&proto, name)
            }
            Value::Bytes(b) if key == "length" => Ok(Value::Number(b.len() as f64)),
            Value::Bytes(b) => Ok(key
                .parse::<usize>()
                .ok()
                .and_then(|i| b.get(i))
                .map_or(Value::Undefined, |n| Value::Number(*n as f64))),
            Value::Null | Value::Undefined => Err(Error::Script(format!("cannot read {key}"))),
            _ => Ok(Value::Undefined),
        }
    }

    fn type_of(&self, value: &Value) -> Result<&'static str, Error> {
        Ok(match value {
            Value::Ref(id)
                if matches!(
                    self.node(*id)?.kind,
                    Kind::Host(_)
                        | Kind::Timer(_)
                        | Kind::JsonHost(_)
                        | Kind::Json(_)
                        | Kind::Closure(..)
                        | Kind::Class(..)
                        | Kind::NewPromise
                        | Kind::Settle(..)
                        | Kind::Bind
                        | Kind::Bound(_)
                        | Kind::Date
                        | Kind::DateMethod(_)
                        | Kind::RegExp
                        | Kind::RegexTest
                        | Kind::RegexExec
                        | Kind::Url
                        | Kind::SearchParams
                        | Kind::UrlMethod(_)
                        | Kind::StringMethod(_)
                        | Kind::Builtin(_)
                        | Kind::Native(..)
                        | Kind::Loop(..)
                        | Kind::DefinePlugin
                        | Kind::Freeze
                        | Kind::Keys
                ) =>
            {
                "function"
            }
            Value::Ref(id) if matches!(self.node(*id)?.kind, Kind::Proxy(..)) => {
                return self.proxy_type_of(*id);
            }
            Value::Ref(_) | Value::Bytes(_) | Value::Null => "object",
            Value::Undefined => "undefined",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::BigInt(_) => "bigint",
            Value::String(_) => "string",
        })
    }

    fn key(&mut self, text: &str) -> Str {
        let &[first, .., last] = text.as_bytes() else {
            return text.into();
        };
        if text.len() > 32 {
            return text.into();
        }
        let index = text.len() * 37 + usize::from(first) * 5 + usize::from(last);
        let cached = &mut self.keys[index % 256];
        if *cached != *text {
            *cached = text.into();
        }
        cached.clone()
    }

    fn import(&mut self, value: &Json, depth: usize) -> Result<Value, Error> {
        if depth > 64 {
            return Err(Error::StackLimit);
        }
        Ok(match value {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::Number(n) => Value::Number(
                n.as_f64()
                    .ok_or_else(|| Error::Script("invalid number".into()))?,
            ),
            Json::String(s) => Value::String(s.as_str().into()),
            Json::Array(items) => {
                if items.len() > self.remaining / ITEM_BYTES {
                    return Err(Error::HeapLimit);
                }
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(Some(self.import(item, depth + 1)?));
                }
                self.new_array(values)?
            }
            Json::Object(items) => {
                let id = self.alloc(Kind::Object)?;
                self.charge(items.len().saturating_mul(FIELD_BYTES))?;
                let mut fields = Fields::with_capacity(items.len());
                for (key, item) in items {
                    let v = self.import(item, depth + 1)?;
                    self.charge(key.len() + payload(&v))?;
                    fields.push(self.key(key), v, true);
                }
                self.node_mut(id)?.fields = fields;
                Value::Ref(id)
            }
        })
    }

    fn export(&self, value: &Value, depth: usize, budget: &mut usize) -> Result<Json, Error> {
        self.export_value::<false>(value, depth, budget)
    }

    fn export_value<const WATCH: bool>(
        &self,
        value: &Value,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Json, Error> {
        if depth > 64 {
            return Err(Error::StackLimit);
        }
        *budget = budget
            .checked_sub(64 + payload(value))
            .ok_or(Error::HeapLimit)?;
        Ok(match value {
            Value::Null | Value::Undefined => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Number(n) if n.fract() == 0.0 && n.abs() <= 9007199254740991.0 => {
                Json::from(*n as i64)
            }
            Value::Number(n) => Json::from(*n),
            Value::String(s) => Json::String(s.to_string()),
            Value::Ref(id) => {
                let node = self.node(*id)?;
                if WATCH {
                    node.watch(SETTINGS);
                }
                match &node.kind {
                    Kind::Object => {
                        if !node.fields.is_empty() {
                            *budget = budget.checked_sub(MAP_BYTES).ok_or(Error::HeapLimit)?;
                        }
                        let mut map = serde_json::Map::new();
                        for field in node.fields.listed() {
                            let (key, item) = (&field.key, &field.value);
                            if matches!(item, Value::Undefined) {
                                continue;
                            }
                            *budget = budget.checked_sub(key.len()).ok_or(Error::HeapLimit)?;
                            map.insert(
                                key.to_string(),
                                self.export_value::<WATCH>(item, depth + 1, budget)?,
                            );
                        }
                        Json::Object(map)
                    }
                    Kind::Array(array) => {
                        let len = array.len;
                        if len > *budget / 64 {
                            return Err(Error::HeapLimit);
                        }
                        let mut items = Vec::with_capacity(len);
                        for i in 0..len {
                            let inherited;
                            let item = if let Some(Some(v)) = array.items.get(i) {
                                v
                            } else {
                                if WATCH {
                                    self.clean.set(self.clean.get() & !SETTINGS);
                                }
                                inherited = self.get(value, i.to_string().as_str())?;
                                &inherited
                            };
                            items.push(self.export_value::<WATCH>(item, depth + 1, budget)?);
                        }
                        Json::Array(items)
                    }
                    _ => return Err(Error::Script("expected JSON data".into())),
                }
            }
            _ => return Err(Error::Script("expected JSON data".into())),
        })
    }

    fn collect(
        &mut self,
        plugin: Option<usize>,
        result: &Value,
        limit: usize,
    ) -> Result<(), Error> {
        let mut promote = self.timers.next().is_none()
            && !matches!(result, Value::Ref(id) if Some(*id) != plugin && *id != 0 && *id != self.bind);
        if promote
            && !self.tenured.is_empty()
            && plugin.is_none_or(|id| self.tenured.get(id) == Some(&true))
        {
            for id in self.young.drain(..) {
                if self.nodes[id].take().is_some() {
                    self.free.push(id);
                }
            }
            self.remaining = limit
                .checked_sub(self.tenured_bytes)
                .ok_or(Error::HeapLimit)?;
            self.regexes.truncate(self.remaining / regexp::RESERVE);
            return Ok(());
        }
        if self.remaining > self.collect_below {
            return Ok(());
        }
        self.young.clear();
        let mut seen = std::mem::take(&mut self.tenured);
        seen.clear();
        seen.resize(self.nodes.len(), false);
        let mut todo = vec![0, self.bind, self.engine];
        todo.extend(self.prototypes);
        todo.extend(plugin);
        if let Value::Ref(id) = result {
            todo.push(*id);
        }
        let mut programs = std::collections::HashSet::new();
        let mut last_program = None;
        let mut weak = std::collections::HashMap::<usize, Vec<usize>>::new();
        let mut used = self.timers.trace(&mut todo);
        while let Some(id) = todo.pop() {
            let node = self.node(id)?;
            if std::mem::replace(&mut seen[id], true) {
                continue;
            }
            used += size_of::<Node>() + 32;
            if !weak.is_empty()
                && let Some(values) = weak.remove(&id)
            {
                todo.extend(values)
            }
            if let Kind::WeakMap(entries) = &node.kind {
                used += entries.capacity() * (size_of::<Value>() + 32);
                for (&key, value) in entries {
                    used += payload(value);
                    if let Value::Ref(target) = value {
                        if seen[key] {
                            todo.push(*target)
                        } else {
                            weak.entry(key).or_default().push(*target)
                        }
                    }
                }
            }
            if let Kind::Closure(program, ..) = &node.kind
                && last_program.replace(program.0.functions.as_ptr())
                    != Some(program.0.functions.as_ptr())
                && programs.insert(program.0.functions.as_ptr())
            {
                used += program.1;
            }
            if let Kind::Buffer(bytes) = &node.kind {
                used += bytes.capacity();
            }
            if let Kind::View(view) = node.kind {
                todo.push(view.buffer);
            }
            if let Kind::Proxy(target, traps) = node.kind {
                todo.extend([target, traps]);
            }
            if let Kind::Instance(class) = node.kind {
                todo.push(class)
            }
            if let Kind::Class(ctor, methods, _) = node.kind {
                todo.extend([ctor, methods])
            }
            if let Kind::Native(_, Some(id)) | Kind::Loop(_, _, Some(id)) = node.kind {
                todo.push(id);
            }
            if let Kind::Getter(get, set) = node.kind {
                todo.extend(get);
                todo.extend(set);
            }
            if let Kind::Map(map) = &node.kind {
                used += map.trace(&mut todo);
            }
            if let Kind::Bound(bound) = &node.kind {
                todo.push(bound.0);
                for v in std::iter::once(&bound.1).chain(&bound.2) {
                    used += size_of::<Value>() + payload(v);
                    if let Value::Ref(id) = v {
                        todo.push(*id);
                    }
                }
            }
            if let Kind::Pending(waiting) = &node.kind {
                used += waiting.capacity() * size_of::<Job>();
                for job in waiting {
                    todo.push(job.frame.scope);
                    todo.extend(job.frame.promise);
                    todo.extend(job.handlers.iter().map(|h| h.1));
                    used += job.handlers.capacity() * size_of::<Handler>()
                        + job.stack.capacity() * size_of::<Value>();
                    if programs.insert(job.frame.program.0.functions.as_ptr()) {
                        used += job.frame.program.1;
                    }
                    for value in &job.stack {
                        used += payload(value);
                        if let Value::Ref(id) = value {
                            todo.push(*id);
                        }
                    }
                }
            }
            if let Kind::Promise(Ok(value) | Err(value)) = &node.kind {
                used += payload(value);
                if let Value::Ref(i) = value {
                    todo.push(*i);
                }
            }
            if let Kind::Env(parent, _)
            | Kind::Settle(parent, _)
            | Kind::ParamsValue(Some(parent))
            | Kind::Closure(_, _, parent) = node.kind
            {
                todo.push(parent);
            }
            if let Kind::Env(_, slots) = &node.kind {
                used += slots.len() * size_of::<Value>();
                for value in slots.iter().flatten() {
                    used += payload(value);
                    if let Value::Ref(i) = value {
                        todo.push(*i);
                    }
                }
            }
            if let Kind::Array(array) = &node.kind {
                used += array.items.len() * ITEM_BYTES;
                for value in array.items.iter().flatten() {
                    used += payload(value);
                    if let Value::Ref(i) = value {
                        todo.push(*i);
                    }
                }
            }
            for field in &node.fields {
                used += FIELD_BYTES + field.key.len() + payload(&field.value);
                if let Value::Ref(i) = field.value {
                    todo.push(i);
                }
            }
        }
        self.free.clear();
        for (i, slot) in self.nodes.iter_mut().enumerate() {
            if !seen[i] {
                *slot = None;
                self.free.push(i);
            } else if let Some(Node {
                kind: Kind::WeakMap(entries),
                ..
            }) = slot
            {
                let before = entries.len();
                entries.retain(|key, _| seen[*key]);
                promote &= entries.len() == before;
            }
        }
        if promote {
            self.tenured = seen;
            self.tenured_bytes = used;
        }
        self.remaining = limit.checked_sub(used).ok_or(Error::HeapLimit)?;
        self.collect_below = self.remaining.saturating_sub(limit / 256).max(limit / 2);
        self.regexes.truncate(self.remaining / regexp::RESERVE);
        Ok(())
    }
}

#[derive(Clone)]
struct Frame {
    promise: Option<usize>,
    program: Program,
    function: usize,
    pc: usize,
    scope: usize,
    base: usize,
}

#[derive(Default)]
struct Scratch {
    stack: Vec<Value>,
    handlers: Vec<Handler>,
    callers: Vec<Frame>,
    args: Vec<Value>,
}

pub struct Sandbox {
    scratch: Scratch,
    pub(crate) limits: Limits,
    heap: Heap,
    plugin: Option<usize>,
    prelude: Option<Program>,
    registration_instructions: u64,
    wildcards: Vec<(String, Option<String>)>,
    closed: bool,
}

impl super::Plugin {
    pub fn call_json(&mut self, method: &str, args: &[Json]) -> Result<Json, Error> {
        let vm = &mut self.sandbox;
        if vm.closed {
            return Err(Error::Closed);
        }
        if args.len() > vm.limits.stack_bytes / size_of::<Value>() {
            return Err(Error::StackLimit);
        }
        let start = Instant::now();
        vm.closed = true;
        let args = args
            .iter()
            .map(|arg| vm.heap.import(arg, 0))
            .collect::<Result<Vec<_>, _>>()?;
        let value = vm.invoke(self.receiver.clone(), method, &args, start)?;
        let mut budget = vm.heap.remaining;
        vm.heap.export(&value, 0, &mut budget)
    }

    pub fn call_bytes(&mut self, method: &str, input: Vec<u8>) -> Result<Vec<u8>, Error> {
        let vm = &mut self.sandbox;
        if vm.closed {
            return Err(Error::Closed);
        }
        let start = Instant::now();
        vm.closed = true;
        let bytes = vm.heap.bytes(input)?;
        let value = vm.invoke(self.receiver.clone(), method, &[bytes], start)?;
        let Value::Ref(id) = value else {
            return Err(Error::Script("expected binary result".into()));
        };
        let result = vm.heap.byte_slice(id)?;
        if result.len() > vm.heap.remaining {
            return Err(Error::HeapLimit);
        }
        Ok(result.to_vec())
    }

    pub fn take_settings_change(&mut self) -> Result<Option<Json>, Error> {
        let heap = &mut self.sandbox.heap;
        if heap.clean.get() & SETTINGS != 0 && heap.remaining >= heap.settings_bytes {
            return Ok(None);
        }
        let settings = Value::Ref(heap.private("pluginSettings")?);
        let current = heap.get(&settings, "current")?;
        let mut budget = heap.remaining;
        *heap.clean.get_mut() |= SETTINGS;
        match heap.export_value::<true>(&current, 0, &mut budget) {
            Ok(value) => {
                heap.settings_bytes = heap.remaining - budget;
                Ok(Some(value))
            }
            Err(error) => {
                *heap.clean.get_mut() &= !SETTINGS;
                Err(error)
            }
        }
    }

    pub fn refresh_subscriptions(
        &mut self,
        before: &mut Vec<String>,
        after: &mut Vec<String>,
    ) -> Result<bool, Error> {
        if self.sandbox.closed {
            return Err(Error::Closed);
        }
        if self.sandbox.heap.clean.get() & HOOKS != 0 {
            return Ok(false);
        }
        let changed = self.refresh_event_names("gatewayBefore", before)?;
        let other = self.refresh_event_names("gateway", after)?;
        *self.sandbox.heap.clean.get_mut() |= HOOKS;
        Ok(changed || other)
    }
}

impl Function {
    fn enter(&self, stack: &mut Vec<Value>, base: usize, target: usize) {
        let first = base + usize::from(self.bind_this);
        if self.bind_this && base == target {
            stack[base] = Value::Undefined;
        }
        let given = self.params.min(stack.len() - target - 1);
        for index in 0..given {
            stack.swap(first + index, target + 1 + index);
        }
        stack.truncate(first + given);
        stack.resize(base + self.registers, Value::Undefined);
    }
}

impl Sandbox {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        if limits.timeout.is_zero()
            || limits.stack_bytes == 0
            || limits.heap_bytes == 0
            || limits.instructions == 0
        {
            return Err(Error::InvalidLimits);
        }
        thread_local! {
            static SNAPSHOT: std::cell::OnceCell<Heap> = const { std::cell::OnceCell::new() };
            static WARM: Cell<bool> = const { Cell::new(false) };
        }
        let heap = if let Some(heap) = SNAPSHOT.with(|s| s.get().cloned()) {
            heap
        } else {
            let heap = Self::initialize()?;
            if WARM.replace(true) {
                SNAPSHOT.with(|s| {
                    s.get_or_init(|| heap.clone());
                });
            }
            heap
        };
        let mut vm = Self::from_heap(heap, limits);
        let baseline = Limits::default().heap_bytes - vm.heap.remaining;
        vm.limits.heap_bytes = limits
            .heap_bytes
            .checked_add(baseline)
            .ok_or(Error::InvalidLimits)?;
        vm.heap.collect_below = usize::MAX;
        vm.heap
            .collect(None, &Value::Undefined, vm.limits.heap_bytes)?;
        Ok(vm)
    }

    fn initialize() -> Result<Heap, Error> {
        let mut heap = Heap {
            remaining: Limits::default().heap_bytes,
            collect_below: usize::MAX,
            keys: vec!["".into(); 256],
            ..Heap::default()
        };
        let global = heap.alloc(Kind::Global)?;
        heap.bind = heap.alloc(Kind::Bind)?;
        let object = heap.alloc(Kind::Object)?;
        let freeze = heap.alloc(Kind::Freeze)?;
        heap.put(global, "Object", Value::Ref(object), false)?;
        heap.put(object, "freeze", Value::Ref(freeze), false)?;
        let keys = heap.alloc(Kind::Keys)?;
        heap.put(object, "keys", Value::Ref(keys), false)?;
        let func = heap.alloc(Kind::Native(properties::define, None))?;
        heap.put(global, "defineField", Value::Ref(func), false)?;
        for (name, native) in accessors::HELPERS
            .iter()
            .chain(remove::HELPERS)
            .chain(proxy::HELPERS)
        {
            let func = heap.alloc(Kind::Native(*native, None))?;
            heap.put(global, *name, Value::Ref(func), false)?;
        }
        let date = heap.alloc(Kind::Date)?;
        heap.put(global, "Date", Value::Ref(date), false)?;
        for name in ["now", "parse", "UTC"] {
            let func = heap.alloc(Kind::DateMethod(name))?;
            heap.put(date, name, Value::Ref(func), false)?;
        }
        let regex = heap.alloc(Kind::RegExp)?;
        heap.put(global, "RegExp", Value::Ref(regex), false)?;
        for (key, kind) in [("URL", Kind::Url), ("URLSearchParams", Kind::SearchParams)] {
            let constructor = heap.alloc(kind)?;
            heap.put(global, key, Value::Ref(constructor), false)?;
            if key == "URL" {
                for name in ["parse", "canParse"] {
                    let method = heap.alloc(Kind::UrlMethod(name))?;
                    heap.put(constructor, name, Value::Ref(method), false)?;
                }
            }
        }

        let promise = heap.alloc(Kind::NewPromise)?;
        for (name, value) in [
            ("Promise", Value::Ref(promise)),
            ("globalThis", Value::Ref(global)),
            ("this", Value::Ref(global)),
            ("undefined", Value::Undefined),
            ("NaN", Value::Number(f64::NAN)),
            ("Infinity", Value::Number(f64::INFINITY)),
        ] {
            heap.put(global, name, value, false)?;
        }
        heap.intrinsics()?;
        for (name, repeat) in [
            ("setTimeout", Some(false)),
            ("setInterval", Some(true)),
            ("clearTimeout", None),
            ("clearInterval", None),
        ] {
            let id = heap.alloc(Kind::Timer(repeat))?;
            heap.put(global, name, Value::Ref(id), false)?;
        }
        let mut vm = Self::from_heap(heap, Limits::default());
        thread_local! {
            static PROGRAM: Result<Program,Error> = Program::compile(concat!(include_str!("builtins.js"),"\n",include_str!("objects.js"),"\n",include_str!("intl.js")));
        }
        PROGRAM.with(|p| vm.execute(p.as_ref().map_err(Clone::clone)?))?;
        for (slot, name) in BUILTINS.into_iter().enumerate() {
            let constructor = vm.heap.get(&Value::Ref(0), name)?;
            if let Value::Ref(proto) = vm.heap.get(&constructor, "prototype")? {
                vm.heap.prototypes[slot] = proto;
            }
        }
        let proto = vm.heap.prototypes[ARRAY];
        let natives = arrays::METHODS
            .iter()
            .chain(extra::ARRAY)
            .map(|(name, native)| (*name, Kind::Native(*native, None)));
        let loops = loops::METHODS
            .iter()
            .map(|(name, kind)| (*name, Kind::Loop(loops::program(*kind), *kind, None)));
        for (name, mut kind) in natives.chain(loops) {
            if let Some(Value::Ref(id)) = vm.heap.node(proto)?.fields.get(name)
                && let Kind::Native(_, fallback) | Kind::Loop(_, _, fallback) = &mut kind
            {
                *fallback = Some(*id);
            }
            let id = vm.heap.alloc(kind)?;
            let fields = &mut vm.heap.node_mut(proto)?.fields;
            fields.insert(name.into(), Value::Ref(id), false);
        }
        vm.heap.attach_array_fallbacks()?;
        vm.heap.seal()?;
        Ok(vm.heap)
    }

    fn from_heap(heap: Heap, limits: Limits) -> Self {
        Self {
            limits,
            heap,
            plugin: None,
            prelude: None,
            registration_instructions: limits.instructions,
            wildcards: Vec::new(),
            scratch: Scratch::default(),
            closed: false,
        }
    }

    pub fn register(
        &mut self,
        path: &str,
        callback: impl Fn(&[Value]) -> Result<Value, Error> + 'static,
    ) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.install(path, Kind::Host(Rc::new(callback)))
    }

    pub fn register_json(
        &mut self,
        path: &str,
        callback: impl Fn(&[Json]) -> Result<Json, Error> + 'static,
    ) -> Result<(), Error> {
        self.install(path, Kind::JsonHost(Rc::new(callback)))
    }

    fn install(&mut self, path: &str, kind: Kind) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let mut parent = 0;
        let mut parts = path.split('.').peekable();
        while let Some(key) = parts.next() {
            if key.is_empty() {
                return Err(Error::Host("empty host name".into()));
            }
            if parts.peek().is_none() {
                let id = self.heap.alloc(kind)?;
                return self.heap.put(parent, key, Value::Ref(id), false);
            }
            parent = match self.heap.get(&Value::Ref(parent), key)? {
                Value::Undefined => {
                    let id = self.heap.alloc(Kind::Object)?;
                    self.heap.put(parent, key, Value::Ref(id), false)?;
                    id
                }
                Value::Ref(id) => id,
                _ => return Err(Error::Host("invalid host namespace".into())),
            };
        }
        Err(Error::Host("invalid host name".into()))
    }

    pub fn eval(&mut self, source: &str) -> Result<Value, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if source.len() > self.heap.remaining {
            return Err(Error::HeapLimit);
        }
        self.execute(&Program::compile(source)?)
    }

    pub fn execute(&mut self, program: &Program) -> Result<Value, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.heap.charge(program.1)?;
        let main = &program.0.functions[0];
        for index in &main.globals {
            let name = &program.0.strings[*index];
            if !self.heap.node(0)?.fields.contains(name) {
                self.heap.put(0, name, Value::Undefined, true)?;
            }
        }
        let mut stack = std::mem::take(&mut self.scratch.stack);
        stack.resize(main.registers, Value::Undefined);
        self.run(
            Frame {
                promise: None,
                program: program.clone(),
                function: 0,
                pc: 0,
                scope: 0,
                base: 0,
            },
            stack,
            self.limits.timeout,
        )
    }

    pub fn with_registration_budget(mut self, instructions: u64) -> Self {
        self.registration_instructions = instructions;
        self
    }

    pub fn with_prelude(mut self, prelude: &Program) -> Self {
        self.prelude = Some(prelude.clone());
        self
    }

    pub(crate) fn load_plugin(
        &mut self,
        program: &Program,
        current: &Json,
        legacy: &Json,
    ) -> Result<Value, Error> {
        let settings = self.heap.alloc(Kind::Object)?;
        for (key, values) in [("current", current), ("legacy", legacy)] {
            let data = self.heap.import(values, 0)?;
            self.heap.put(settings, key, data, false)?;
        }
        self.heap.provide("pluginSettings", Value::Ref(settings))?;
        let id = self.heap.alloc(Kind::DefinePlugin)?;
        self.heap.provide("definePlugin", Value::Ref(id))?;
        if let Some(prelude) = self.prelude.take() {
            self.execute(&prelude)?;
            if let Value::Ref(id) = self.heap.property(&Value::Ref(0), "eventWildcards")? {
                for field in &self.heap.node(id)?.fields {
                    let target = match &field.value {
                        Value::String(name) => Some(name.clone()),
                        Value::Null => None,
                        _ => return Err(Error::Host("invalid event wildcard".into())),
                    };
                    self.wildcards
                        .push((field.key.to_string(), target.map(Into::into)));
                }
            }
        }
        let previous = std::mem::replace(
            &mut self.limits.instructions,
            self.registration_instructions,
        );
        let result = self.execute(program);
        self.limits.instructions = previous;
        result?;
        self.plugin.map(Value::Ref).ok_or(Error::MissingPlugin)
    }

    pub(crate) fn settings(&self, field: &str) -> Result<Json, Error> {
        let settings = Value::Ref(self.heap.private("pluginSettings")?);
        let current = self.heap.get(&settings, field)?;
        let mut budget = self.heap.remaining;
        self.heap.export(&current, 0, &mut budget)
    }

    pub(crate) fn refresh_event_names(
        &self,
        receiver: &Value,
        group: &str,
        names: &mut Vec<String>,
    ) -> Result<bool, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if !matches!(group, "gatewayBefore" | "gateway") {
            return Err(Error::Host("invalid event group".into()));
        }
        let extra = self.heap.property(&Value::Ref(0), "extraHooks")?;
        self.heap.node(0)?.watch(HOOKS);
        let mut primary = None;
        let mut count = 0;
        let mut changed = false;
        for (index, owner) in [receiver, &extra].into_iter().enumerate() {
            if let Value::Ref(id) = owner {
                self.heap.node(*id)?.watch(HOOKS);
            }
            if let Value::Ref(id) = self.heap.property(owner, group)? {
                let node = self.heap.node(id)?;
                node.watch(HOOKS);
                let fields = &node.fields;
                for field in fields {
                    let key = &field.key;
                    if matches!(field.value, Value::Undefined) {
                        continue;
                    }
                    if let Some(node) = primary
                        && self
                            .heap
                            .node(node)?
                            .fields
                            .get(key)
                            .is_some_and(|v| !matches!(v, Value::Undefined))
                    {
                        continue;
                    }
                    if let Some(old) = names.get_mut(count) {
                        if old != key.as_str() {
                            key.as_str().clone_into(old);
                            changed = true;
                        }
                    } else {
                        names.push(key.to_string());
                        changed = true;
                    }
                    count += 1;
                }
                if index == 0 {
                    primary = Some(id);
                }
            }
        }
        changed |= names.len() != count;
        names.truncate(count);
        Ok(changed)
    }

    pub(crate) fn dispatch(
        &mut self,
        receiver: &Value,
        group: &str,
        event: &str,
        data: &Json,
        timeout: Duration,
    ) -> Result<Option<Json>, Error> {
        self.dispatch_with(receiver, group, event, timeout, |heap| heap.import(data, 0))
    }

    fn dispatch_with(
        &mut self,
        receiver: &Value,
        group: &str,
        event: &str,
        timeout: Duration,
        mut import: impl FnMut(&mut Heap) -> Result<Value, Error>,
    ) -> Result<Option<Json>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let start = Instant::now();
        let timeout = timeout.min(self.limits.timeout);
        if timeout.is_zero() {
            return Err(Error::Timeout);
        }
        let wildcard = self
            .wildcards
            .iter()
            .filter(|(prefix, _)| event.starts_with(prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map_or_else(|| Some("*".to_owned()), |(_, target)| target.clone());
        let end = start.checked_add(timeout).ok_or(Error::InvalidLimits)?;
        let mut answer = None;
        for key in std::iter::once(event).chain(wildcard.as_deref().filter(|key| *key != event)) {
            for shared in [false, true] {
                let owner = if shared {
                    self.heap.property(&Value::Ref(0), "extraHooks")?
                } else {
                    receiver.clone()
                };
                let hooks = self.heap.property(&owner, group)?;
                let Value::Ref(id) = self.heap.property(&hooks, key)? else {
                    continue;
                };
                self.closed = true;
                let input = match &answer {
                    Some(data) => self.heap.import(data, 0)?,
                    None => import(&mut self.heap)?,
                };
                let mut stack = std::mem::take(&mut self.scratch.stack);
                let frame = self.frame(
                    id,
                    receiver.clone(),
                    &[input, Value::String(event.into())],
                    &mut stack,
                )?;
                let result =
                    self.run_jobs(frame, stack, end, &mut (0..self.limits.instructions), false)?;
                if group == "gatewayBefore" && !matches!(result, Value::Undefined) {
                    let mut budget = self.heap.remaining;
                    let mut data = self.heap.export(&result, 0, &mut budget);
                    if matches!(data, Err(Error::HeapLimit)) {
                        self.heap.collect_below = usize::MAX;
                        self.heap
                            .collect(self.plugin, &result, self.limits.heap_bytes)?;
                        budget = self.heap.remaining;
                        data = self.heap.export(&result, 0, &mut budget);
                    }
                    answer = Some(data?);
                }
                self.heap
                    .collect(self.plugin, &Value::Undefined, self.limits.heap_bytes)?;
                if start.elapsed() >= timeout {
                    return Err(Error::Timeout);
                }
                self.closed = false;
                if answer == Some(Json::Bool(false)) {
                    return Ok(answer);
                }
            }
        }
        Ok(answer)
    }

    pub(crate) fn call(
        &mut self,
        timeout: Duration,
        receiver: Value,
        method: &str,
        args: &[Value],
    ) -> Result<Option<Value>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if timeout.is_zero() {
            return Err(Error::Timeout);
        }
        if args.iter().any(|v| matches!(v, Value::Ref(_))) {
            return Err(Error::Host("cannot import object references".into()));
        }
        let id = match self.heap.get(&receiver, method)? {
            Value::Ref(id) => id,
            Value::Undefined => return Ok(None),
            _ => return Err(Error::Script(format!("{method} is not a function"))),
        };
        self.closed = true;
        let mut stack = std::mem::take(&mut self.scratch.stack);
        let frame = self.frame(id, receiver, args, &mut stack)?;
        self.closed = false;
        self.run(frame, stack, timeout.min(self.limits.timeout))
            .map(Some)
    }

    fn invoke(
        &mut self,
        receiver: Value,
        method: &str,
        args: &[Value],
        start: Instant,
    ) -> Result<Value, Error> {
        let Value::Ref(id) = self.heap.property(&receiver, method)? else {
            return Err(Error::Script(format!("missing method {method}")));
        };
        let mut stack = std::mem::take(&mut self.scratch.stack);
        let frame = self.frame(id, receiver, args, &mut stack)?;
        self.closed = false;
        self.run_with_fuel(
            frame,
            stack,
            self.limits.timeout.saturating_sub(start.elapsed()),
            &mut (0..self.limits.instructions),
            true,
        )
    }

    fn frame(
        &mut self,
        id: usize,
        receiver: Value,
        args: &[Value],
        stack: &mut Vec<Value>,
    ) -> Result<Frame, Error> {
        let Kind::Closure(program, function, scope) = &self.heap.node(id)?.kind else {
            return Err(Error::Script("not a function".into()));
        };
        let (program, function, scope) = (program.clone(), *function, *scope);
        let f = &program.0.functions[function];
        let base = stack.len();
        self.heap.charge(args.iter().map(payload).sum())?;
        if f.bind_this {
            stack.push(receiver);
        }
        let given = args.len().min(f.params);
        stack.extend_from_slice(&args[..given]);
        if f.rest {
            stack.resize(stack.len() + f.params - given, Value::Undefined);
            stack.push(
                self.heap
                    .new_array(args[given..].iter().cloned().map(Some).collect())?,
            );
        }
        stack.resize(base + f.registers, Value::Undefined);
        let promise = if f.is_async {
            Some(self.heap.alloc(Kind::Pending(Vec::new()))?)
        } else {
            None
        };
        Ok(Frame {
            promise,
            program,
            function,
            pc: 0,
            scope,
            base,
        })
    }

    fn helper(
        &mut self,
        name: &str,
        args: &[Value],
        stack: &mut Vec<Value>,
    ) -> Result<Frame, Error> {
        let id = self.heap.private(name)?;
        self.frame(id, Value::Undefined, args, stack)
    }

    fn getter(
        &mut self,
        get: Option<usize>,
        receiver: Value,
        stack: &mut Vec<Value>,
    ) -> Result<Frame, Error> {
        if let Some(id) = get
            && matches!(self.heap.node(id)?.kind, Kind::Closure(..))
        {
            return self.frame(id, receiver, &[], stack);
        }
        let get = get.map_or(Value::Undefined, Value::Ref);
        self.helper("applyGetter", &[get, receiver], stack)
    }

    fn run(&mut self, frame: Frame, stack: Vec<Value>, timeout: Duration) -> Result<Value, Error> {
        self.run_with_fuel(
            frame,
            stack,
            timeout,
            &mut (0..self.limits.instructions),
            false,
        )
    }

    fn run_with_fuel(
        &mut self,
        frame: Frame,
        stack: Vec<Value>,
        timeout: Duration,
        fuel: &mut std::ops::Range<u64>,
        await_timers: bool,
    ) -> Result<Value, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let end = Instant::now()
            .checked_add(timeout)
            .ok_or(Error::InvalidLimits)?;
        self.closed = true;
        let value = self.run_jobs(frame, stack, end, fuel, await_timers)?;
        self.heap
            .collect(self.plugin, &value, self.limits.heap_bytes)?;
        if Instant::now() >= end {
            return Err(Error::Timeout);
        }
        self.closed = false;
        Ok(value)
    }

    fn run_jobs(
        &mut self,
        frame: Frame,
        stack: Vec<Value>,
        end: Instant,
        fuel: &mut std::ops::Range<u64>,
        await_timers: bool,
    ) -> Result<Value, Error> {
        let mut queue = Queue::default();
        let first = Job {
            frame,
            stack,
            handlers: std::mem::take(&mut self.scratch.handlers),
            awaited: Value::Undefined,
        };
        let result = self.run_job(first, &mut queue, fuel, end)?;
        loop {
            while let Some(job) = queue.ready.pop_front() {
                self.run_job(job, &mut queue, fuel, end)?;
            }
            if !await_timers
                || !queue.rejected.is_empty()
                || !matches!(result, Value::Ref(id) if matches!(self.heap.node(id)?.kind, Kind::Pending(_)))
            {
                break;
            }
            let Some((due, id)) = self.heap.timers.next() else {
                break;
            };
            if due >= end || Instant::now() >= end {
                return Err(Error::Timeout);
            }
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let run = self.heap.private("fireTimer")?;
            let args = self
                .heap
                .timers
                .take(id, Instant::now())?
                .ok_or(Error::InvalidBytecode)?;
            let mut stack = Vec::new();
            let frame = self.frame(run, Value::Undefined, &args, &mut stack)?;
            self.run_job(
                Job {
                    frame,
                    stack,
                    handlers: Vec::new(),
                    awaited: Value::Undefined,
                },
                &mut queue,
                fuel,
                end,
            )?;
        }
        let value = if let Value::Ref(id) = result {
            match &self.heap.node(id)?.kind {
                Kind::Promise(Ok(v)) => v.clone(),
                Kind::Promise(Err(v)) => {
                    return Err(Error::Script(
                        v.text()
                            .unwrap_or_else(|_| "promise rejected".into())
                            .into(),
                    ));
                }
                Kind::Pending(_) => return Err(Error::Script("unresolved promise".into())),
                _ => result,
            }
        } else {
            result
        };
        if !queue.rejected.is_empty() {
            return Err(Error::Script("unhandled promise rejection".into()));
        }
        Ok(value)
    }

    fn run_job(
        &mut self,
        job: Job,
        queue: &mut Queue,
        fuel: &mut std::ops::Range<u64>,
        end: Instant,
    ) -> Result<Value, Error> {
        let Job {
            mut frame,
            mut stack,
            mut handlers,
            awaited,
        } = job;
        let mut callers = std::mem::take(&mut self.scratch.callers);
        let mut args = std::mem::take(&mut self.scratch.args);
        let mut rejection = None;
        if frame.pc != 0 {
            let value = if let Value::Ref(id) = awaited
                && let Kind::Promise(state) = &self.heap.node(id)?.kind
            {
                state.clone()
            } else {
                Ok(awaited)
            };
            match value {
                Ok(v) => {
                    self.heap.charge(payload(&v))?;
                    stack.push(v);
                }
                Err(v) => rejection = Some(v),
            }
        }
        let mut thrown = None;
        'execute: loop {
            let outcome = (|| {
                if let Some(value) = rejection.take() {
                    thrown = Some(value);
                    return Err(Error::Script("promise rejected".into()));
                }
                let mut check_at = 0;
                let mut check_bytes = self.heap.remaining;
                'frame: loop {
                    let program = &frame.program;
                    let code: &[Op] = &program.0.functions[frame.function].code;
                    let mut pc = frame.pc;
                    let capacity = self
                        .limits
                        .stack_bytes
                        .checked_sub(
                            handlers.len() * size_of::<[usize; 4]>()
                                + (callers.len() + 1) * size_of::<Frame>(),
                        )
                        .ok_or(Error::StackLimit)?
                        / size_of::<Value>();
                    if stack.len() > capacity {
                        return Err(Error::StackLimit);
                    }
                    loop {
                        if fuel.start >= check_at {
                            if fuel.is_empty() {
                                return Err(Error::InstructionLimit);
                            }
                            if stack.len() > capacity {
                                return Err(Error::StackLimit);
                            }
                            if Instant::now() >= end {
                                return Err(Error::Timeout);
                            }
                            check_at = fuel.end.min(fuel.start + CHECK_STEPS);
                            check_bytes = self.heap.remaining.saturating_sub(CHECK_BYTES);
                        }
                        fuel.start += 1;
                        let op = code.get(pc).ok_or(Error::InvalidBytecode)?;
                        pc += 1;
                        let pop =
                            |stack: &mut Vec<Value>| stack.pop().ok_or(Error::InvalidBytecode);
                        let result = match op {
                            Op::Undefined => Value::Undefined,
                            Op::Null => Value::Null,
                            Op::Number(n) => Value::Number(*n),
                            Op::String(s) => {
                                stack.push(Value::String(program.0.strings[*s].clone()));
                                continue;
                            }
                            Op::Bool(b) => Value::Bool(*b),
                            Op::Pop => {
                                pop(&mut stack)?;
                                continue;
                            }
                            Op::Dup(distance) => {
                                let index = stack
                                    .len()
                                    .checked_sub(distance + 1)
                                    .ok_or(Error::InvalidBytecode)?;
                                stack.push(stack[index].clone());
                                continue;
                            }
                            Op::SaveOld => {
                                let start =
                                    stack.len().checked_sub(3).ok_or(Error::InvalidBytecode)?;
                                let old = stack.last().ok_or(Error::InvalidBytecode)?.clone();
                                stack.insert(start, old);
                                continue;
                            }
                            Op::Dup2 => {
                                let i = stack.len().checked_sub(2).ok_or(Error::InvalidBytecode)?;

                                stack.extend_from_within(i..);
                                continue;
                            }
                            Op::BigInt(n) => Value::BigInt(n.clone()),
                            Op::LoadLocal(slot) => {
                                let value = stack[frame.base + slot].clone();
                                stack.push(value);
                                continue;
                            }
                            Op::StoreLocal(slot) => {
                                stack[frame.base + slot] =
                                    stack.last().ok_or(Error::InvalidBytecode)?.clone();
                                continue;
                            }
                            Op::InitLocal(slot) => {
                                fuel.start += 1;
                                stack[frame.base + slot] = pop(&mut stack)?;
                                continue;
                            }
                            Op::TypeofLocal(slot) => Value::String(Str::common(
                                self.heap.type_of(&stack[frame.base + slot])?,
                            )),
                            Op::BranchLocal(slot, when, to) => {
                                fuel.start += 1;
                                if stack[frame.base + usize::from(*slot)].truthy() == *when {
                                    pc = *to as usize;
                                }
                                continue;
                            }
                            Op::Increment(slot, up) => {
                                fuel.start += 5;
                                let value = &mut stack[frame.base + slot];
                                if let Value::Number(n) = value {
                                    *n += if *up { 1.0 } else { -1.0 };
                                    continue;
                                }
                                if payload(value) > LARGE_TEXT {
                                    check_at = 0;
                                }
                                *value = value.clone().unary(UnaryOperator::UnaryPlus)?.binary(
                                    if *up {
                                        BinaryOperator::Addition
                                    } else {
                                        BinaryOperator::Subtraction
                                    },
                                    Value::Number(1.0),
                                )?;
                                continue;
                            }
                            Op::IncrementScope(depth, slot, key, up) => {
                                fuel.start += 7;
                                let id = self.heap.scope(frame.scope, *depth)?;
                                let Some(value) = self.heap.slot(id, usize::from(*slot))? else {
                                    let key = &program.0.strings[*key as usize];
                                    return Err(Error::Script(format!("{key} is not defined")));
                                };
                                if payload(value) > LARGE_TEXT {
                                    check_at = 0;
                                }
                                *value = value.clone().unary(UnaryOperator::UnaryPlus)?.binary(
                                    if *up {
                                        BinaryOperator::Addition
                                    } else {
                                        BinaryOperator::Subtraction
                                    },
                                    Value::Number(1.0),
                                )?;
                                continue;
                            }
                            Op::LoadScope(depth, slot, key) => {
                                let id = self.heap.scope(frame.scope, *depth)?;
                                let Kind::Env(_, slots) = &self.heap.node(id)?.kind else {
                                    return Err(Error::InvalidBytecode);
                                };
                                let Some(value) = &slots[usize::from(*slot)] else {
                                    let key = &program.0.strings[*key as usize];
                                    return Err(Error::Script(format!("{key} is not defined")));
                                };
                                stack.push(value.clone());
                                continue;
                            }
                            Op::StoreScope(depth, slot, key) => {
                                let value = stack.last().ok_or(Error::InvalidBytecode)?;
                                self.heap.charge(payload(value))?;
                                let id = self.heap.scope(frame.scope, *depth)?;
                                let target = self.heap.slot(id, usize::from(*slot))?;
                                if target.is_none() {
                                    let key = &program.0.strings[*key as usize];
                                    return Err(Error::Script(format!("{key} is not defined")));
                                }
                                *target = Some(value.clone());
                                continue;
                            }
                            Op::InitScope(slot) => {
                                let value = pop(&mut stack)?;
                                self.heap.charge(payload(&value))?;
                                *self.heap.slot(frame.scope, *slot)? = Some(value);
                                continue;
                            }
                            Op::Undeclared(key) => {
                                let key = &program.0.strings[*key];
                                return Err(Error::Script(format!("{key} is not defined")));
                            }
                            Op::Constant(key) => {
                                let key = &program.0.strings[*key];
                                return Err(Error::Script(format!("cannot assign to {key}")));
                            }
                            Op::Load(key) => {
                                let key = &program.0.strings[*key];
                                let value =
                                    self.heap.node(0)?.fields.get(key).ok_or_else(|| {
                                        Error::Script(format!("{key} is not defined"))
                                    })?;
                                if let Value::Ref(id) = value
                                    && let Kind::Getter(get, _) = self.heap.node(*id)?.kind
                                {
                                    let next = self.getter(get, Value::Ref(0), &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                stack.push(value.clone());
                                continue;
                            }
                            Op::Builtin(key) => {
                                let key = &program.0.strings[*key];
                                let fields = &self.heap.node(self.heap.engine)?.fields;
                                fields.get(key).cloned().ok_or(Error::InvalidBytecode)?
                            }
                            Op::TypeofName(key) => {
                                let key = &program.0.strings[*key];
                                let value = self.heap.node(0)?.fields.get(key);
                                if let Some(Value::Ref(id)) = value
                                    && matches!(self.heap.node(*id)?.kind, Kind::Getter(..))
                                {
                                    let name = Value::String(key.clone());
                                    let next = self.helper("typeofGlobal", &[name], &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                Value::String(Str::common(
                                    self.heap.type_of(value.unwrap_or(&Value::Undefined))?,
                                ))
                            }
                            Op::Declare(key, mutable) => {
                                let key = &program.0.strings[*key];
                                let v = pop(&mut stack)?;
                                self.heap.declare(key, v, *mutable)?;
                                continue;
                            }
                            Op::Store(key) => {
                                let key = &program.0.strings[*key];
                                if !self.heap.node(0)?.fields.contains(key) {
                                    return Err(Error::Script(format!("{key} is not defined")));
                                }
                                let value = stack.last().ok_or(Error::InvalidBytecode)?.clone();
                                if let Err(error) = self.heap.put(0, key, value, true) {
                                    let Some(set) = self.heap.setter(0, key)? else {
                                        return Err(error);
                                    };
                                    let value = pop(&mut stack)?;
                                    let next = self.helper(
                                        "applySetter",
                                        &[Value::Ref(set), Value::Ref(0), value],
                                        &mut stack,
                                    )?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                continue;
                            }
                            Op::Enter(count) => {
                                self.heap.charge(count * size_of::<Value>())?;
                                frame.scope = self
                                    .heap
                                    .alloc(Kind::Env(frame.scope, vec![None; *count]))?;
                                continue;
                            }
                            Op::Copy => {
                                let kind = self.heap.node(frame.scope)?.kind.clone();
                                if let Kind::Env(_, slots) = &kind {
                                    let bytes = slots.iter().flatten().map(payload).sum::<usize>();
                                    self.heap.charge(bytes + slots.len() * size_of::<Value>())?;
                                }
                                frame.scope = self.heap.alloc(kind)?;
                                continue;
                            }
                            Op::Leave => {
                                frame.scope = self.heap.scope(frame.scope, 1)?;
                                continue;
                            }
                            Op::Compute(operator, left, right, _)
                            | Op::Branch(operator, left, right, ..) => {
                                let number = |source: &Source, depth: usize| match source {
                                    Source::Integer(n) => Some(f64::from(*n)),
                                    Source::Local(slot) => {
                                        match stack[frame.base + usize::from(*slot)] {
                                            Value::Number(n) => Some(n),
                                            _ => None,
                                        }
                                    }
                                    Source::Stack => match stack.iter().nth_back(depth) {
                                        Some(Value::Number(n)) => Some(*n),
                                        _ => None,
                                    },
                                };
                                let above = usize::from(matches!(right, Source::Stack));
                                let used = above + usize::from(matches!(left, Source::Stack));
                                fuel.start += 2 - used as u64;
                                let numbers = number(left, above).zip(number(right, 0));
                                if numbers.is_some() {
                                    for _ in 0..used {
                                        stack.pop();
                                    }
                                }
                                if let Some((x, y)) = numbers
                                    && let Op::Branch(.., when, to) = op
                                    && let Some(result) = Value::compare(*operator, x, y)
                                {
                                    fuel.start += 1;
                                    if result == *when {
                                        pc = *to as usize;
                                    }
                                    continue;
                                }
                                if let Some((x, y)) = numbers
                                    && let Op::Compute(.., slot) = op
                                    && let Some(result) = Value::arithmetic(*operator, x, y)
                                {
                                    let Some(slot) = slot else {
                                        stack.push(Value::Number(result));
                                        continue;
                                    };
                                    fuel.start += 2;
                                    match &mut stack[frame.base + usize::from(*slot)] {
                                        Value::Number(old) => *old = result,
                                        old => *old = Value::Number(result),
                                    }
                                    continue;
                                }
                                let result = if let Some((x, y)) = numbers {
                                    Value::Number(x).binary(*operator, Value::Number(y))?
                                } else {
                                    let mut take = |source: &Source| match source {
                                        Source::Integer(n) => Ok(Value::Number(f64::from(*n))),
                                        Source::Local(slot) => {
                                            Ok(stack[frame.base + usize::from(*slot)].clone())
                                        }
                                        Source::Stack => pop(&mut stack),
                                    };
                                    let right = take(right)?;
                                    let left = take(left)?;
                                    if *operator == BinaryOperator::Addition
                                        && (matches!(left, Value::Ref(_))
                                            || matches!(right, Value::Ref(_)))
                                    {
                                        let mut text = self.heap.string_value(&left, fuel)?;
                                        self.heap.append_string(
                                            &right,
                                            &mut text,
                                            &mut Vec::new(),
                                            fuel,
                                        )?;
                                        Value::String(text.into())
                                    } else {
                                        if payload(&left) + payload(&right) > LARGE_TEXT {
                                            check_at = 0;
                                        }
                                        if let Value::String(text) = &left
                                            && *operator == BinaryOperator::Addition
                                        {
                                            if let Op::Compute(.., Some(slot)) = op
                                                && let old =
                                                    &mut stack[frame.base + usize::from(*slot)]
                                                && matches!(old, Value::String(s) if s.same(text))
                                            {
                                                *old = Value::Undefined;
                                            }
                                            if text.is_unique() {
                                                self.heap.remaining += text.capacity();
                                            }
                                        }
                                        left.binary(*operator, right)?
                                    }
                                };
                                match op {
                                    Op::Branch(.., when, to) => {
                                        fuel.start += 1;
                                        if result.truthy() == *when {
                                            pc = *to as usize;
                                        }
                                        continue;
                                    }
                                    Op::Compute(.., Some(slot)) => {
                                        fuel.start += 2;
                                        self.heap.charge(payload(&result))?;
                                        stack[frame.base + usize::from(*slot)] = result;
                                        if self.heap.remaining <= check_bytes {
                                            check_at = 0;
                                        }
                                        continue;
                                    }
                                    _ => result,
                                }
                            }
                            Op::Unwind => return Err(Error::InvalidBytecode),
                            Op::Binary(op) => {
                                let right = pop(&mut stack)?;
                                let left = pop(&mut stack)?;
                                if *op == BinaryOperator::In {
                                    let Value::Ref(id) = right else {
                                        return Err(Error::Script(
                                            "expected an object after in".into(),
                                        ));
                                    };
                                    let key = left.into_text()?;
                                    if matches!(self.heap.node(id)?.kind, Kind::Proxy(..)) {
                                        let next = self.helper(
                                            "proxyHas",
                                            &[right, Value::String(key)],
                                            &mut stack,
                                        )?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Value::Bool(
                                        self.heap.has(id, &key)?
                                            || !matches!(
                                                self.heap.get(&right, &key)?,
                                                Value::Undefined
                                            ),
                                    )
                                } else if *op == BinaryOperator::Instanceof {
                                    let Value::Ref(class) = right else {
                                        return Err(Error::Script("expected constructor".into()));
                                    };
                                    let mut result = false;
                                    if let Value::Ref(id) = left
                                        && let Kind::Instance(actual) = self.heap.node(id)?.kind
                                    {
                                        result = actual == class
                                            || (matches!(
                                                self.heap.node(actual)?.kind,
                                                Kind::Class(_, _, true)
                                            ) && self
                                                .heap
                                                .get(&Value::Ref(self.heap.engine), "Error")?
                                                == right);
                                    }
                                    Value::Bool(result)
                                } else {
                                    return Err(Error::InvalidBytecode);
                                }
                            }
                            Op::Unary(op) => {
                                let value = pop(&mut stack)?;
                                if op.is_typeof() {
                                    Value::String(Str::common(self.heap.type_of(&value)?))
                                } else {
                                    if payload(&value) > LARGE_TEXT {
                                        check_at = 0;
                                    }
                                    value.unary(*op)?
                                }
                            }
                            Op::Keys => match pop(&mut stack)? {
                                Value::Ref(id)
                                    if matches!(self.heap.node(id)?.kind, Kind::Proxy(..)) =>
                                {
                                    let next =
                                        self.helper("proxyKeys", &[Value::Ref(id)], &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                Value::Ref(id) => self.heap.keys(id, false)?,
                                Value::Null | Value::Undefined => {
                                    let empty = self.heap.alloc(Kind::Object)?;
                                    self.heap.keys(empty, false)?
                                }
                                _ => {
                                    return Err(Error::Unsupported("primitive enumeration".into()));
                                }
                            },
                            Op::Iterate => {
                                let source = pop(&mut stack)?;
                                if self.heap.is_proxy(&source)? {
                                    let next = self.helper("proxyValues", &[source], &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                if let Value::Ref(id) = source
                                    && matches!(self.heap.node(id)?.kind, Kind::Map(_))
                                {
                                    maps::iterate(&mut self.heap, &source, fuel)?
                                } else if matches!(source, Value::String(_)) {
                                    let array = self.heap.import(&serde_json::json!([]), 0)?;
                                    self.heap.spread_array(&array, &source, fuel)?;
                                    array
                                } else {
                                    source
                                }
                            }
                            Op::Next(end) => {
                                let [.., source, Value::Number(index)] = stack.as_mut_slice()
                                else {
                                    return Err(Error::InvalidBytecode);
                                };
                                if !matches!(source, Value::Bytes(_))
                                    && !matches!(source, Value::Ref(i) if matches!(self.heap.node(*i)?.kind,Kind::Array(_)|Kind::View(buffers::View{name:"Uint8Array"|"Uint32Array"|"Int32Array",..})))
                                {
                                    return Err(Error::Unsupported("non-array iteration".into()));
                                }
                                let len = self.heap.length(source)?;
                                let at = *index as usize;
                                if at >= len {
                                    pc = *end;
                                    continue;
                                }
                                let value = self.heap.item(source, at)?;
                                *index += 1.0;
                                value
                            }
                            Op::NextKey(end) => {
                                let Some(key) = self.heap.next_key(&mut stack, fuel)? else {
                                    pc = *end;
                                    continue;
                                };
                                key
                            }
                            Op::Jump(to) => {
                                pc = *to;
                                continue;
                            }
                            Op::JumpFalse(to) | Op::JumpTrue(to) => {
                                let v = pop(&mut stack)?;
                                if v.truthy() == matches!(op, Op::JumpTrue(_)) {
                                    pc = *to;
                                }
                                continue;
                            }
                            Op::ShortCircuit(operator, to) => {
                                use oxc_syntax::operator::LogicalOperator;
                                let v = stack.last().ok_or(Error::InvalidBytecode)?;
                                fuel.next().ok_or(Error::InstructionLimit)?;
                                if stack.len() >= capacity {
                                    return Err(Error::StackLimit);
                                }
                                let jump = match operator {
                                    LogicalOperator::And => !v.truthy(),
                                    LogicalOperator::Or => v.truthy(),
                                    LogicalOperator::Coalesce => {
                                        !matches!(v, Value::Null | Value::Undefined)
                                    }
                                };
                                if jump {
                                    pc = *to;
                                } else {
                                    fuel.next().ok_or(Error::InstructionLimit)?;
                                    stack.pop();
                                }
                                continue;
                            }
                            Op::Class(error) => {
                                let (Value::Ref(ctor), Value::Ref(methods)) =
                                    (pop(&mut stack)?, pop(&mut stack)?)
                                else {
                                    return Err(Error::InvalidBytecode);
                                };
                                Value::Ref(self.heap.alloc(Kind::Class(ctor, methods, *error))?)
                            }
                            Op::FinishNew => {
                                let returned = pop(&mut stack)?;
                                let receiver = pop(&mut stack)?;
                                if matches!(returned, Value::Ref(_))
                                    || matches!(receiver, Value::Undefined)
                                {
                                    returned
                                } else {
                                    receiver
                                }
                            }
                            Op::Construct(builtin) => {
                                let Value::Ref(id) = pop(&mut stack)? else {
                                    return Err(Error::Script("expected constructor".into()));
                                };
                                if let Kind::Class(ctor, ..) = self.heap.node(id)?.kind {
                                    let instance = Value::Ref(self.heap.alloc(Kind::Instance(id))?);
                                    stack.extend([instance.clone(), instance]);
                                    Value::Ref(ctor)
                                } else if let Kind::Closure(p, index, _) = &self.heap.node(id)?.kind
                                    && !p.0.functions[*index].arrow
                                    && !p.0.functions[*index].is_async
                                {
                                    let instance = Value::Ref(self.heap.alloc(Kind::Instance(id))?);
                                    stack.extend([instance.clone(), instance]);
                                    Value::Ref(id)
                                } else if *builtin
                                    || matches!(
                                        self.heap.node(id)?.kind,
                                        Kind::Builtin(
                                            "Uint8Array"
                                                | "Uint16Array"
                                                | "Uint32Array"
                                                | "Int32Array"
                                                | "DataView"
                                                | "ArrayBuffer"
                                        )
                                    )
                                {
                                    stack.extend([Value::Undefined, Value::Undefined]);
                                    Value::Ref(id)
                                } else {
                                    return Err(Error::Unsupported("constructor".into()));
                                }
                            }
                            Op::Closure(index) => Value::Ref(self.heap.alloc(Kind::Closure(
                                program.clone(),
                                *index,
                                frame.scope,
                            ))?),
                            Op::Object(keys) => {
                                let keys = &program.0.objects[*keys];
                                let id = self.heap.alloc(Kind::Object)?;
                                let start = stack
                                    .len()
                                    .checked_sub(keys.len())
                                    .ok_or(Error::InvalidBytecode)?;
                                for (k, v) in keys.iter().zip(stack.drain(start..)) {
                                    self.heap.put(id, &program.0.strings[*k], v, true)?;
                                }
                                Value::Ref(id)
                            }
                            Op::Array(len) => {
                                let start = stack
                                    .len()
                                    .checked_sub(*len)
                                    .ok_or(Error::InvalidBytecode)?;
                                self.heap
                                    .new_array(stack.drain(start..).map(Some).collect())?
                            }
                            Op::DropReference => {
                                let value = pop(&mut stack)?;
                                pop(&mut stack)?;
                                pop(&mut stack)?;
                                value
                            }
                            Op::Get
                            | Op::PrepareMethod
                            | Op::GetNamed(_)
                            | Op::PrepareNamed(_)
                            | Op::GetLocal(..)
                            | Op::GetElement(..) => {
                                match op {
                                    Op::GetNamed(key) => {
                                        let source =
                                            stack.last_mut().ok_or(Error::InvalidBytecode)?;
                                        let key = &program.0.strings[*key];
                                        if let Some(value) = self.heap.field(source, key)? {
                                            fuel.start += 1;
                                            *source = value;
                                            continue;
                                        }
                                    }
                                    Op::GetLocal(slot, key) => {
                                        fuel.start += 1;
                                        let source = &stack[frame.base + usize::from(*slot)];
                                        let key = &program.0.strings[*key as usize];
                                        if let Some(value) = self.heap.field(source, key)? {
                                            fuel.start += 1;
                                            stack.push(value);
                                            continue;
                                        }
                                        stack.push(source.clone());
                                    }
                                    Op::GetElement(source, index) => {
                                        fuel.start += 2;
                                        let source = &stack[frame.base + usize::from(*source)];
                                        let index = &stack[frame.base + usize::from(*index)];
                                        if let Value::Number(index) = index
                                            && let Some(value) =
                                                self.heap.element(source, *index)?
                                        {
                                            stack.push(value);
                                            continue;
                                        }
                                        let pair = [source.clone(), index.clone()];
                                        stack.extend(pair);
                                    }
                                    _ => {}
                                }
                                if matches!(op, Op::Get)
                                    && let [.., receiver, Value::Number(index)] = stack.as_slice()
                                    && let Some(value) = self.heap.element(receiver, *index)?
                                {
                                    stack.pop();
                                    *stack.last_mut().ok_or(Error::InvalidBytecode)? = value;
                                    continue;
                                }
                                let popped;
                                let key = match op {
                                    Op::GetNamed(index) | Op::PrepareNamed(index) => {
                                        fuel.next().ok_or(Error::InstructionLimit)?;
                                        &program.0.strings[*index]
                                    }
                                    Op::GetLocal(_, index) => {
                                        fuel.next().ok_or(Error::InstructionLimit)?;
                                        &program.0.strings[*index as usize]
                                    }
                                    _ => {
                                        popped = pop(&mut stack)?.into_text()?;
                                        &popped
                                    }
                                };
                                let owned;
                                let receiver =
                                    if matches!(op, Op::PrepareMethod | Op::PrepareNamed(_)) {
                                        stack.last().ok_or(Error::InvalidBytecode)?
                                    } else {
                                        owned = pop(&mut stack)?;
                                        &owned
                                    };
                                if payload(receiver) > LARGE_TEXT {
                                    check_at = 0;
                                }
                                if key == "prototype"
                                    && let Value::Ref(id) = *receiver
                                    && let Kind::Closure(p, index, _) = &self.heap.node(id)?.kind
                                    && !p.0.functions[*index].arrow
                                    && !p.0.functions[*index].is_async
                                    && !self.heap.node(id)?.fields.contains(key)
                                {
                                    let proto = self.heap.alloc(Kind::Object)?;
                                    self.heap.put(id, key, Value::Ref(proto), true)?;
                                }

                                if self.heap.is_proxy(receiver)? {
                                    let next = self.helper(
                                        "proxyGet",
                                        &[
                                            receiver.clone(),
                                            Value::String(key.clone()),
                                            receiver.clone(),
                                        ],
                                        &mut stack,
                                    )?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                let value = self.heap.get(receiver, key)?;
                                if let Value::Ref(id) = value
                                    && let Kind::Getter(get, _) = self.heap.node(id)?.kind
                                {
                                    let next = self.getter(get, receiver.clone(), &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                value
                            }
                            Op::Set => {
                                if let [.., Value::Ref(id), Value::Number(index), value] =
                                    stack.as_slice()
                                    && *index as u32 as f64 == *index
                                    && *index < u32::MAX as f64
                                    && matches!(self.heap.node(*id)?.kind, Kind::Array(_))
                                {
                                    self.heap.put_item(*id, *index as usize, value.clone())?;
                                    let value = pop(&mut stack)?;
                                    stack.pop();
                                    *stack.last_mut().ok_or(Error::InvalidBytecode)? = value;
                                    continue;
                                }
                                if let [.., Value::Ref(id), Value::String(key), value] =
                                    stack.as_slice()
                                    && matches!(self.heap.node(*id)?.kind, Kind::Object)
                                {
                                    let result = self.heap.put_field(*id, key, value.clone(), true);
                                    if result.is_ok() || self.heap.setter(*id, key)?.is_none() {
                                        result?;
                                        let value = pop(&mut stack)?;
                                        stack.pop();
                                        *stack.last_mut().ok_or(Error::InvalidBytecode)? = value;
                                        continue;
                                    }
                                }
                                let value = pop(&mut stack)?;
                                let key = pop(&mut stack)?.into_text()?;
                                let Value::Ref(id) = pop(&mut stack)? else {
                                    return Err(Error::Script("expected object".into()));
                                };
                                if matches!(self.heap.node(id)?.kind, Kind::Proxy(..)) {
                                    let next = self.helper(
                                        "applySet",
                                        &[Value::Ref(id), Value::String(key), value],
                                        &mut stack,
                                    )?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                if key == "length"
                                    && matches!(self.heap.node(id)?.kind, Kind::Array(_))
                                {
                                    let len = value.number()?;
                                    if len.fract() != 0. || !(0.0..=u32::MAX as f64).contains(&len)
                                    {
                                        return Err(Error::Script("invalid array length".into()));
                                    }
                                    if self.heap.node(id)?.frozen {
                                        return Err(Error::Script(
                                            "cannot assign to length".into(),
                                        ));
                                    }
                                    let len = len as usize;
                                    let node = self.heap.node_mut(id)?;
                                    if fuel.nth(node.fields.len()).is_none() {
                                        return Err(Error::InstructionLimit);
                                    }
                                    if !node.fields.is_empty() {
                                        node.fields.retain(|field| {
                                            array_index(&field.key).is_none_or(|i| i < len)
                                        });
                                    }
                                    let array = self.heap.array_mut(id)?;
                                    if fuel.nth(array.items.len().saturating_sub(len)).is_none() {
                                        return Err(Error::InstructionLimit);
                                    }
                                    array.items.truncate(len);
                                    array.len = len;
                                } else if let Kind::View(view) = self.heap.node(id)?.kind {
                                    if view.name == "DataView" {
                                        return Err(Error::Script("invalid view property".into()));
                                    }
                                    let i = key
                                        .parse::<usize>()
                                        .map_err(|_| Error::Script("invalid array index".into()))?;
                                    view.set(&mut self.heap, i, &value)?;
                                } else if matches!(self.heap.node(id)?.kind, Kind::UrlValue) {
                                    self.heap.url_set(id, &key, &value)?;
                                } else if let Err(error) = self.heap.assign(id, &key, value.clone())
                                {
                                    let Some(set) = self.heap.setter(id, &key)? else {
                                        return Err(error);
                                    };
                                    let next = self.helper(
                                        "applySetter",
                                        &[Value::Ref(set), Value::Ref(id), value],
                                        &mut stack,
                                    )?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                value
                            }

                            Op::Define(_) | Op::Getter(_) | Op::Setter(_) => {
                                let value = pop(&mut stack)?;
                                let key = pop(&mut stack)?.into_text()?;
                                let Value::Ref(id) = pop(&mut stack)? else {
                                    return Err(Error::InvalidBytecode);
                                };
                                self.heap.member(op, id, &key, value)?;
                                continue;
                            }
                            Op::Delete => {
                                let key = pop(&mut stack)?.into_text()?;
                                let source = pop(&mut stack)?;
                                if self.heap.is_proxy(&source)? {
                                    let args = [source, Value::String(key)];
                                    let next = self.helper("applyDelete", &args, &mut stack)?;
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                if !self.heap.remove(&source, &key, fuel)? {
                                    return Err(Error::Script(format!("cannot delete {key}")));
                                }
                                Value::Bool(true)
                            }
                            Op::ArrayHole => {
                                let Some(Value::Ref(id)) = stack.last() else {
                                    return Err(Error::InvalidBytecode);
                                };
                                let array = self.heap.array_mut(*id)?;
                                if array.len >= u32::MAX as usize {
                                    return Err(Error::Script("invalid array length".into()));
                                }
                                array.len += 1;
                                continue;
                            }
                            Op::SpreadObject | Op::SpreadArray | Op::Append => {
                                let source = pop(&mut stack)?;
                                if matches!(op, Op::SpreadObject)
                                    && self.heap.has_accessors(&source, fuel)?
                                {
                                    let next =
                                        self.helper("copyProperties", &[source], &mut stack)?;
                                    frame.pc = pc - 1;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                let target = stack.last().ok_or(Error::InvalidBytecode)?;
                                match op {
                                    Op::SpreadObject => {
                                        self.heap.spread_object(target, &source, fuel)?
                                    }
                                    Op::SpreadArray => {
                                        self.heap.spread_array(target, &source, fuel)?
                                    }
                                    _ => self.heap.append(target, &source)?,
                                }
                                check_at = 0;
                                continue;
                            }
                            Op::KeepKey | Op::ObjectRest(_) | Op::ArrayRest => {
                                if let Op::ObjectRest(count) = op
                                    && let Some(source) = stack.last()
                                    && self.heap.has_accessors(source, fuel)?
                                {
                                    let source = pop(&mut stack)?;
                                    let start = stack
                                        .len()
                                        .checked_sub(*count)
                                        .ok_or(Error::InvalidBytecode)?;
                                    let known = stack[start..].iter().cloned().map(Some);
                                    let known = self.heap.new_array(known.collect())?;
                                    let next = self.helper(
                                        "copyProperties",
                                        &[source, known],
                                        &mut stack,
                                    )?;
                                    frame.pc = pc - 1;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                self.heap.rest(op, &mut stack, fuel)?;
                                check_at = 0;
                                continue;
                            }
                            Op::Call(_) | Op::Invoke(_) | Op::CallSpread(_) => {
                                if let Op::Call(count) | Op::Invoke(count) = *op
                                    && let Some(target) = stack.len().checked_sub(count + 1)
                                    && let Value::Ref(id) = stack[target]
                                    && let Kind::Closure(callee, index, parent) =
                                        &self.heap.node(id)?.kind
                                    && let function = &callee.0.functions[*index]
                                    && !function.is_async
                                    && !function.rest
                                {
                                    let base = target
                                        .checked_sub(usize::from(matches!(op, Op::Invoke(_))))
                                        .ok_or(Error::InvalidBytecode)?;
                                    if base + function.registers
                                        > self.limits.stack_bytes / size_of::<Value>()
                                    {
                                        return Err(Error::StackLimit);
                                    }
                                    function.enter(&mut stack, base, target);
                                    let next = Frame {
                                        promise: None,
                                        program: callee.clone(),
                                        function: *index,
                                        pc: 0,
                                        scope: *parent,
                                        base,
                                    };
                                    frame.pc = pc;
                                    callers.push(std::mem::replace(&mut frame, next));
                                    continue 'frame;
                                }
                                self.heap.arguments(op, &mut stack, &mut args, fuel)?;
                                if args.len() > self.limits.stack_bytes / size_of::<Value>() {
                                    return Err(Error::StackLimit);
                                }
                                let target = pop(&mut stack)?;
                                let (callee, mut receiver) =
                                    if matches!(op, Op::Invoke(_) | Op::CallSpread(true)) {
                                        (target, pop(&mut stack)?)
                                    } else {
                                        (target, Value::Undefined)
                                    };
                                let Value::Ref(mut id) = callee else {
                                    return Err(Error::Script("not a function".into()));
                                };
                                while let Kind::Bound(bound) = &self.heap.node(id)?.kind {
                                    if fuel.nth(args.len()).is_none() {
                                        return Err(Error::InstructionLimit);
                                    }
                                    if (args.len() + bound.2.len()) * size_of::<Value>()
                                        > self.limits.stack_bytes
                                    {
                                        return Err(Error::StackLimit);
                                    }
                                    let (target, context, mut prefix) = *bound.clone();
                                    self.heap.charge(
                                        payload(&context)
                                            + prefix
                                                .iter()
                                                .map(|v| payload(v) + size_of::<Value>())
                                                .sum::<usize>(),
                                    )?;
                                    prefix.append(&mut args);
                                    args = prefix;
                                    receiver = context;
                                    id = target;
                                }
                                if payload(&receiver) + args.iter().map(payload).sum::<usize>()
                                    > LARGE_TEXT
                                    || matches!(args.first(), Some(Value::Ref(_)))
                                {
                                    check_at = 0;
                                }
                                match &self.heap.node(id)?.kind {
                                    Kind::Timer(repeat) => self.heap.timer(*repeat, &args)?,
                                    Kind::Bind => {
                                        let Value::Ref(target) = receiver else {
                                            return Err(Error::Script(
                                                "bind requires a function".into(),
                                            ));
                                        };
                                        let mut args = std::mem::take(&mut args).into_iter();
                                        let context = args.next().unwrap_or(Value::Undefined);
                                        let prefix: Vec<_> = args.collect();
                                        self.heap.charge(prefix.len() * size_of::<Value>())?;
                                        Value::Ref(self.heap.alloc(Kind::Bound(Box::new((
                                            target, context, prefix,
                                        ))))?)
                                    }
                                    Kind::Url => self.heap.url(&args)?,
                                    Kind::SearchParams => self.heap.search_params(&args)?,
                                    Kind::UrlMethod(method) => {
                                        self.heap.url_method(method, &receiver, &args)?
                                    }
                                    Kind::Date => {
                                        if !self.heap.node(id)?.fields.contains("prototype") {
                                            let prototype = self.heap.date_prototype()?;
                                            self.heap.prototypes[DATE] = prototype;
                                            self.heap.put(
                                                id,
                                                "prototype",
                                                Value::Ref(prototype),
                                                false,
                                            )?;
                                        }
                                        self.heap.date(&args)?
                                    }
                                    Kind::DateMethod(method) => {
                                        self.heap.date_method(method, &receiver, &args)?
                                    }
                                    Kind::RegExp => self.heap.regexp(&args)?,
                                    Kind::RegexTest | Kind::RegexExec => self.heap.regex_match(
                                        &receiver,
                                        &args,
                                        fuel,
                                        matches!(self.heap.node(id)?.kind, Kind::RegexExec),
                                    )?,
                                    Kind::JsonHost(callback) => {
                                        let mut budget = self.heap.remaining;
                                        let input = args
                                            .iter()
                                            .map(|v| self.heap.export(v, 0, &mut budget))
                                            .collect::<Result<Vec<_>, _>>()?;
                                        if Instant::now() >= end {
                                            return Err(Error::Timeout);
                                        }
                                        let output = callback(&input);
                                        if Instant::now() >= end {
                                            return Err(Error::Timeout);
                                        }
                                        let output = output?;
                                        self.heap.import(&output, 0)?
                                    }
                                    Kind::StringMethod(method) => {
                                        let replace = matches!(*method, "replace" | "replaceAll");
                                        let result = self
                                            .heap
                                            .string_method(method, &receiver, &args, fuel)?;
                                        if replace && matches!(result, Value::Ref(_)) {
                                            let next = self.helper(
                                                "applyReplacements",
                                                &[result, args[1].clone()],
                                                &mut stack,
                                            )?;
                                            frame.pc = pc;
                                            callers.push(std::mem::replace(&mut frame, next));
                                            continue 'frame;
                                        }
                                        result
                                    }
                                    Kind::Json(helper) => {
                                        let helper = *helper;
                                        match self.heap.json(helper, &mut args, fuel)? {
                                            Some(value) => value,
                                            None => {
                                                let next =
                                                    self.helper(helper, &args, &mut stack)?;
                                                frame.pc = pc;
                                                callers.push(std::mem::replace(&mut frame, next));
                                                continue 'frame;
                                            }
                                        }
                                    }
                                    Kind::Builtin(method)
                                        if matches!(
                                            *method,
                                            "Uint8Array"
                                                | "Uint16Array"
                                                | "Uint32Array"
                                                | "Int32Array"
                                        ) && let Some(arg) = args.first()
                                            && self.heap.is_proxy(arg)? =>
                                    {
                                        let next = self.helper(
                                            "proxyTyped",
                                            &[Value::Ref(id), arg.clone()],
                                            &mut stack,
                                        )?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Builtin(method) => {
                                        self.heap.builtin(method, &receiver, &args, fuel)?
                                    }
                                    Kind::Native(native, Some(fallback))
                                        if !matches!(&receiver, Value::Ref(target) if matches!(self.heap.node(*target)?.kind, Kind::Array(_)))
                                            || self
                                                .heap
                                                .needs_proxy_fallback(*native, &args)? =>
                                    {
                                        let next =
                                            self.frame(*fallback, receiver, &args, &mut stack)?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Loop(_, _, Some(fallback)) if !matches!(&receiver, Value::Ref(target) if matches!(&self.heap.node(*target)?.kind, Kind::Array(array) if array.len > 0)) =>
                                    {
                                        let next =
                                            self.frame(*fallback, receiver, &args, &mut stack)?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Loop(program, kind, _) => {
                                        let next = Frame {
                                            promise: None,
                                            program: program.clone(),
                                            function: 0,
                                            pc: 0,
                                            scope: 0,
                                            base: stack.len(),
                                        };
                                        let kind = *kind;
                                        self.heap
                                            .start_loop(kind, receiver, &args, &mut stack, fuel)?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Native(native, fallback) => {
                                        let (native, fallback) = (*native, *fallback);
                                        if let Some(helper) =
                                            self.heap.proxy_native(native, &args)?
                                        {
                                            let next = self.helper(
                                                helper,
                                                &[args[0].clone()],
                                                &mut stack,
                                            )?;
                                            frame.pc = pc;
                                            callers.push(std::mem::replace(&mut frame, next));
                                            continue 'frame;
                                        }
                                        let result =
                                            native(&mut self.heap, &receiver, &args, fuel)?;
                                        if let Some(fallback) = fallback
                                            && result == Value::Undefined
                                            && std::ptr::fn_addr_eq(native, arrays::flat as Native)
                                        {
                                            let next =
                                                self.frame(fallback, receiver, &args, &mut stack)?;
                                            frame.pc = pc;
                                            callers.push(std::mem::replace(&mut frame, next));
                                            continue 'frame;
                                        }
                                        result
                                    }
                                    Kind::Host(callback) => {
                                        let mut remaining = self.heap.remaining;
                                        for arg in &mut args {
                                            if let Value::Ref(id) = arg
                                                && matches!(
                                                    self.heap.node(*id)?.kind,
                                                    Kind::View(buffers::View {
                                                        name: "Uint8Array",
                                                        ..
                                                    })
                                                )
                                            {
                                                let data = self.heap.byte_slice(*id)?;
                                                remaining = remaining
                                                    .checked_sub(data.len())
                                                    .ok_or(Error::HeapLimit)?;
                                                *arg = Value::Bytes(data.to_vec().into());
                                            }
                                        }
                                        if Instant::now() >= end {
                                            return Err(Error::Timeout);
                                        }
                                        let value = callback(&args);
                                        if Instant::now() >= end {
                                            return Err(Error::Timeout);
                                        }
                                        let value = value?;
                                        args.clear();
                                        if matches!(value, Value::Ref(_)) {
                                            return Err(Error::Host(
                                                "cannot import object references".into(),
                                            ));
                                        }
                                        value
                                    }
                                    Kind::Keys => {
                                        let Some(Value::Ref(obj)) = args.first() else {
                                            return Err(Error::Script("expected object".into()));
                                        };
                                        if matches!(self.heap.node(*obj)?.kind, Kind::Proxy(..)) {
                                            let next = self.helper(
                                                "proxyKeys",
                                                &[Value::Ref(*obj)],
                                                &mut stack,
                                            )?;
                                            frame.pc = pc;
                                            callers.push(std::mem::replace(&mut frame, next));
                                            continue 'frame;
                                        }
                                        self.heap.keys(*obj, false)?
                                    }
                                    Kind::Freeze => {
                                        if let Some(Value::Ref(id)) = args.first() {
                                            self.heap.node_mut(*id)?.frozen = true;
                                        }
                                        args.drain(..).next().unwrap_or(Value::Undefined)
                                    }
                                    Kind::NewPromise => {
                                        let Some(executor) = args.first() else {
                                            return Err(Error::Script(
                                                "expected a promise executor".into(),
                                            ));
                                        };
                                        if self.heap.type_of(executor)? != "function" {
                                            return Err(Error::Script(
                                                "expected a promise executor".into(),
                                            ));
                                        }
                                        let pending = self.heap.alloc(Kind::Pending(Vec::new()))?;
                                        let fulfill =
                                            self.heap.alloc(Kind::Settle(pending, true))?;
                                        let reject =
                                            self.heap.alloc(Kind::Settle(pending, false))?;
                                        let next = self.helper(
                                            "runExecutor",
                                            &[
                                                executor.clone(),
                                                Value::Ref(pending),
                                                Value::Ref(fulfill),
                                                Value::Ref(reject),
                                            ],
                                            &mut stack,
                                        )?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Settle(pending, success) => {
                                        let pending = *pending;
                                        if matches!(self.heap.node(pending)?.kind, Kind::Pending(_))
                                        {
                                            let value =
                                                args.drain(..).next().unwrap_or(Value::Undefined);
                                            let result =
                                                if *success { Ok(value) } else { Err(value) };
                                            queue.settle(&mut self.heap, pending, result)?;
                                        }
                                        Value::Undefined
                                    }
                                    Kind::DefinePlugin => {
                                        let [Value::Ref(object)] = args.as_slice() else {
                                            return Err(Error::Script(
                                                "expected plugin object".into(),
                                            ));
                                        };
                                        if self.plugin.is_some()
                                            || !matches!(
                                                self.heap.node(*object)?.kind,
                                                Kind::Object
                                            )
                                        {
                                            return Err(Error::Script(
                                                "invalid plugin registration".into(),
                                            ));
                                        }
                                        self.plugin = Some(*object);
                                        Value::Ref(*object)
                                    }
                                    Kind::Proxy(..) if self.heap.proxy_callable(id, fuel)? => {
                                        let list = self
                                            .heap
                                            .new_array(args.drain(..).map(Some).collect())?;
                                        let next = self.helper(
                                            "proxyApply",
                                            &[Value::Ref(id), receiver, list],
                                            &mut stack,
                                        )?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }
                                    Kind::Closure(..) => {
                                        let next = self.frame(id, receiver, &args, &mut stack)?;
                                        frame.pc = pc;
                                        callers.push(std::mem::replace(&mut frame, next));
                                        continue 'frame;
                                    }

                                    _ => return Err(Error::Script("not a function".into())),
                                }
                            }
                            Op::Step(kind) => {
                                let done =
                                    self.heap.step_loop(*kind, &mut stack, frame.base, fuel)?;
                                let Some(value) = done else {
                                    pc = 1;
                                    continue;
                                };
                                pc = 3;
                                value
                            }
                            Op::Try(to) => {
                                handlers.push((callers.len(), frame.scope, stack.len(), *to));
                                frame.pc = pc;
                                continue 'frame;
                            }
                            Op::EndTry => {
                                handlers.pop().ok_or(Error::InvalidBytecode)?;
                                frame.pc = pc;
                                continue 'frame;
                            }
                            Op::Throw => {
                                let value = pop(&mut stack)?;
                                let message =
                                    value.text().unwrap_or_else(|_| "uncaught exception".into());
                                thrown = Some(value);
                                return Err(Error::Script(message.into()));
                            }
                            Op::Await | Op::Return => {
                                let mut result = pop(&mut stack)?;
                                let depth = callers.len();
                                let start = handlers.partition_point(|h| h.0 < depth);
                                if let Some(promise) = frame.promise {
                                    let adopting = matches!(op, Op::Return)
                                        && matches!(&result,Value::Ref(id) if matches!(self.heap.node(*id)?.kind,Kind::Promise(_) | Kind::Pending(_)));
                                    if adopting && result == Value::Ref(promise) {
                                        return Err(Error::Script(
                                            "promise cannot resolve to itself".into(),
                                        ));
                                    }
                                    if matches!(op, Op::Await) || adopting {
                                        let mut saved = frame.clone();
                                        saved.pc = pc;
                                        if adopting {
                                            saved.pc -= 1;
                                            handlers.truncate(start);
                                        }
                                        let mut catches = handlers.split_off(start);
                                        for h in &mut catches {
                                            h.0 = 0;
                                            h.2 -= frame.base;
                                        }
                                        saved.base = 0;
                                        let job = Job {
                                            frame: saved,
                                            stack: stack.split_off(frame.base),
                                            handlers: catches,
                                            awaited: result,
                                        };
                                        queue.suspend(&mut self.heap, job)?;
                                        result = Value::Ref(promise);
                                    } else {
                                        result =
                                            queue.settle(&mut self.heap, promise, Ok(result))?;
                                    }
                                } else if matches!(op, Op::Await) {
                                    return Err(Error::Unsupported(
                                        "await outside async function".into(),
                                    ));
                                }
                                stack.truncate(frame.base);
                                handlers.truncate(start);
                                if frame.promise.is_none()
                                    && let Some(outer) = callers.last()
                                    && let Some(Op::Step(kind)) =
                                        outer.program.0.functions[outer.function].code.get(outer.pc)
                                    && let Some(Value::Ref(id)) = stack.get(outer.base + 1)
                                    && let Kind::Closure(_, _, parent) = self.heap.node(*id)?.kind
                                    && let function = &program.0.functions[frame.function]
                                    && !function.rest
                                {
                                    self.heap.charge(payload(&result))?;
                                    stack.push(result);
                                    let Some(value) =
                                        self.heap.step_loop(*kind, &mut stack, outer.base, fuel)?
                                    else {
                                        function.enter(&mut stack, frame.base, frame.base);
                                        frame.scope = parent;
                                        pc = 0;
                                        continue;
                                    };
                                    result = value;
                                    stack.truncate(outer.base);
                                    callers.pop();
                                }
                                let Some(previous) = callers.pop() else {
                                    return Ok(result);
                                };
                                frame = previous;
                                self.heap.charge(payload(&result))?;
                                stack.push(result);
                                continue 'frame;
                            }
                        };
                        let bytes = payload(&result);
                        stack.push(result);
                        if bytes > 0 {
                            self.heap.charge(bytes)?;
                        }
                        if self.heap.remaining <= check_bytes {
                            check_at = 0;
                        }
                    }
                }
            })();
            let Err(Error::Script(message)) = outcome else {
                let cap = (self.limits.stack_bytes / 4).min(8192);
                fn recycle<T>(slot: &mut Vec<T>, mut buffer: Vec<T>, cap: usize) {
                    if buffer.capacity() > slot.capacity()
                        && buffer.capacity() <= cap / size_of::<T>()
                    {
                        buffer.clear();
                        *slot = buffer;
                    }
                }
                recycle(&mut self.scratch.stack, stack, cap);
                recycle(&mut self.scratch.handlers, handlers, cap);
                recycle(&mut self.scratch.callers, callers, cap);
                recycle(&mut self.scratch.args, args, cap);
                return outcome;
            };
            while handlers.last().is_none_or(|h| h.0 < callers.len()) {
                if let Some(id) = frame.promise {
                    let reason = thrown
                        .take()
                        .unwrap_or_else(|| Value::String(message.as_str().into()));
                    let promise = queue.settle(&mut self.heap, id, Err(reason))?;
                    stack.truncate(frame.base);
                    let Some(previous) = callers.pop() else {
                        return Ok(promise);
                    };
                    frame = previous;
                    stack.push(promise);
                    continue 'execute;
                }
                let Some(previous) = callers.pop() else {
                    return Err(Error::Script(message));
                };
                frame = previous;
            }
            let Some((depth, scope, base, pc)) = handlers.pop() else {
                return Err(Error::Script(message));
            };
            while callers.len() > depth {
                frame = callers.pop().ok_or(Error::InvalidBytecode)?;
            }
            frame.scope = scope;
            frame.pc = pc;
            stack.truncate(base);
            let reason = thrown
                .take()
                .unwrap_or_else(|| Value::String(message.into()));
            self.heap.charge(payload(&reason))?;
            stack.push(reason);
        }
    }
}
