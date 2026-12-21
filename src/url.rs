use super::{Error, Heap, Kind, Value};
use ::url::{Url, form_urlencoded, quirks};

const MAX_BYTES: usize = 64 * 1024;

fn checked(text: String) -> Result<String, Error> {
    if text.len() > MAX_BYTES {
        return Err(Error::HeapLimit);
    }
    Ok(text)
}

fn pairs(text: &str) -> Result<Vec<(String, String)>, Error> {
    let entries: Vec<_> = form_urlencoded::parse(text.as_bytes())
        .into_owned()
        .take(1025)
        .collect();
    if entries.len() > 1024 {
        return Err(Error::HeapLimit);
    }
    Ok(entries)
}

fn encode(entries: &[(String, String)]) -> Result<String, Error> {
    checked(
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs(entries)
            .finish(),
    )
}

impl Heap {
    fn url_text(&self, value: &Value) -> Result<String, Error> {
        if let Value::Ref(id) = value {
            let key = match self.node(*id)?.kind {
                Kind::UrlValue => "href",
                Kind::ParamsValue(_) => "#query",
                _ => return Err(Error::Script("expected URL or string".into())),
            };
            return self.get(value, key)?.text();
        }
        checked(value.text()?)
    }

    fn url_field(&mut self, id: usize, key: &str, value: Value) -> Result<(), Error> {
        if self.node(id)?.frozen {
            return Err(Error::Script("frozen URL".into()));
        }
        self.nodes[id]
            .as_mut()
            .ok_or(Error::InvalidBytecode)?
            .fields
            .swap_remove(key);
        self.put(id, key, value, false)
    }

    fn update_query(&mut self, id: usize, entries: &[(String, String)]) -> Result<(), Error> {
        self.url_field(id, "#query", Value::String(encode(entries)?))?;
        self.url_field(id, "size", Value::Number(entries.len() as f64))
    }

    fn sync_url(&mut self, id: usize, url: &Url) -> Result<(), Error> {
        if url.as_str().len() > MAX_BYTES {
            return Err(Error::HeapLimit);
        }
        let Value::Ref(params) = self.get(&Value::Ref(id), "searchParams")? else {
            return Err(Error::InvalidBytecode);
        };
        if self.node(id)?.frozen {
            return Err(Error::Script("frozen URL".into()));
        }
        self.update_query(params, &pairs(url.query().unwrap_or_default())?)?;
        for (key, text) in [
            ("href", url.as_str()),
            ("protocol", quirks::protocol(url)),
            ("host", quirks::host(url)),
            ("hostname", quirks::hostname(url)),
            ("port", quirks::port(url)),
            ("pathname", url.path()),
            ("search", quirks::search(url)),
            ("hash", quirks::hash(url)),
        ] {
            self.url_field(id, key, Value::String(text.into()))?;
        }
        self.url_field(id, "origin", Value::String(quirks::origin(url)))
    }

    /// Credentials are not stored as fields so spread, `Object.keys` and JSON never expose them.
    pub(super) fn url_credential(&self, id: usize, key: &str) -> Result<Value, Error> {
        let Some((Value::String(href), _)) = self.node(id)?.fields.get("href") else {
            return Err(Error::InvalidBytecode);
        };
        let url = Url::parse(href).map_err(|_| Error::InvalidBytecode)?;
        Ok(Value::String(match key {
            "username" => url.username().into(),
            _ => quirks::password(&url).into(),
        }))
    }

    pub(super) fn url_set(&mut self, id: usize, key: &str, value: &Value) -> Result<(), Error> {
        if !matches!(
            key,
            "href"
                | "protocol"
                | "username"
                | "password"
                | "host"
                | "hostname"
                | "port"
                | "pathname"
                | "search"
                | "hash"
        ) {
            return self.put(id, key, value.clone(), true);
        }
        let mut url =
            Url::parse(&self.url_text(&Value::Ref(id))?).map_err(|_| Error::InvalidBytecode)?;
        let text = self.url_text(value)?;
        match key {
            "href" => quirks::set_href(&mut url, &text)
                .map_err(|_| Error::Script("invalid URL".into()))?,
            "pathname" => quirks::set_pathname(&mut url, &text),
            "search" => quirks::set_search(&mut url, &text),
            "hash" => quirks::set_hash(&mut url, &text),
            "protocol" => {
                let _ = quirks::set_protocol(&mut url, &text);
            }
            "username" => {
                let _ = quirks::set_username(&mut url, &text);
            }
            "password" => {
                let _ = quirks::set_password(&mut url, &text);
            }
            "host" => {
                let _ = quirks::set_host(&mut url, &text);
            }
            "hostname" => {
                let _ = quirks::set_hostname(&mut url, &text);
            }
            "port" => {
                let _ = quirks::set_port(&mut url, &text);
            }
            _ => return Err(Error::InvalidBytecode),
        }
        self.sync_url(id, &url)
    }

    pub(super) fn url(&mut self, args: &[Value]) -> Result<Value, Error> {
        self.url_method("new", &Value::Undefined, args)
    }

    pub(super) fn search_params(&mut self, args: &[Value]) -> Result<Value, Error> {
        let entries = match args.first() {
            None | Some(Value::Undefined | Value::Null) => Vec::new(),
            Some(Value::Ref(id)) if matches!(self.node(*id)?.kind, Kind::Object | Kind::Array) => {
                let node = self.node(*id)?;
                if node.fields.len() > 1025 {
                    return Err(Error::HeapLimit);
                }
                let mut entries = Vec::new();
                let mut bytes = 0;
                for (key, (value, _)) in &node.fields {
                    let (k, v) = if matches!(node.kind, Kind::Array) {
                        if key == "length" {
                            continue;
                        }
                        if self.get(value, "length")? != Value::Number(2.) {
                            return Err(Error::Script("expected key and value".into()));
                        }
                        (self.get(value, "0")?.text()?, self.get(value, "1")?.text()?)
                    } else {
                        (key.clone(), value.text()?)
                    };
                    bytes += k.len() + v.len();
                    if bytes > MAX_BYTES {
                        return Err(Error::HeapLimit);
                    }
                    entries.push((k, v));
                }
                entries
            }
            Some(value) => {
                let text = self.url_text(value)?;
                pairs(text.strip_prefix('?').unwrap_or(&text))?
            }
        };
        let id = self.alloc(Kind::ParamsValue(None))?;
        self.update_query(id, &entries)?;
        for name in [
            "get", "getAll", "set", "append", "delete", "has", "sort", "toString",
        ] {
            let method = self.alloc(Kind::UrlMethod(name))?;
            self.put(id, name, Value::Ref(method), false)?;
        }
        Ok(Value::Ref(id))
    }

    pub(super) fn url_method(
        &mut self,
        method: &str,
        receiver: &Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        if matches!(method, "new" | "parse" | "canParse") {
            let source = self.url_text(
                args.first()
                    .ok_or_else(|| Error::Script("missing URL".into()))?,
            )?;
            let parsed = match args.get(1) {
                None | Some(Value::Undefined) => Url::parse(&source),
                Some(value) => {
                    Url::parse(&self.url_text(value)?).and_then(|base| base.join(&source))
                }
            };
            if method == "canParse" {
                return Ok(Value::Bool(parsed.is_ok()));
            }
            let Ok(url) = parsed else {
                if method == "parse" {
                    return Ok(Value::Null);
                }
                return Err(Error::Script("invalid URL".into()));
            };
            let id = self.alloc(Kind::UrlValue)?;
            let Value::Ref(params) = self.search_params(&[])? else {
                return Err(Error::InvalidBytecode);
            };
            self.nodes[params]
                .as_mut()
                .ok_or(Error::InvalidBytecode)?
                .kind = Kind::ParamsValue(Some(id));
            self.put(id, "searchParams", Value::Ref(params), false)?;
            let stringify = self.alloc(Kind::UrlMethod("toString"))?;
            self.put(id, "toString", Value::Ref(stringify), false)?;
            self.put(id, "toJSON", Value::Ref(stringify), false)?;
            self.sync_url(id, &url)?;
            return Ok(Value::Ref(id));
        }
        let text = self.url_text(receiver)?;
        if method == "toString" {
            return Ok(Value::String(text));
        }
        let Value::Ref(id) = receiver else {
            return Err(Error::Script("expected URLSearchParams".into()));
        };
        let Kind::ParamsValue(parent) = self.node(*id)?.kind else {
            return Err(Error::Script("expected URLSearchParams".into()));
        };
        let mut entries = pairs(&text)?;
        let key = if method == "sort" {
            String::new()
        } else {
            self.url_text(
                args.first()
                    .ok_or_else(|| Error::Script("missing parameter name".into()))?,
            )?
        };
        match method {
            "get" => {
                return Ok(entries
                    .into_iter()
                    .find(|(k, _)| k == &key)
                    .map_or(Value::Null, |(_, v)| Value::String(v)));
            }
            "getAll" => {
                let array = self.alloc(Kind::Array)?;
                let mut len = 0;
                for (k, v) in entries {
                    if k == key {
                        self.put(array, &len.to_string(), Value::String(v), true)?;
                        len += 1;
                    }
                }
                self.put(array, "length", Value::Number(len as f64), false)?;
                return Ok(Value::Ref(array));
            }
            "has" | "delete" => {
                let value = args
                    .get(1)
                    .filter(|v| **v != Value::Undefined)
                    .map(|v| self.url_text(v))
                    .transpose()?;
                let old_len = entries.len();
                entries.retain(|(k, v)| k != &key || value.as_ref().is_some_and(|x| x != v));
                if method == "has" {
                    return Ok(Value::Bool(old_len != entries.len()));
                }
            }
            "set" | "append" => {
                let value = self.url_text(
                    args.get(1)
                        .ok_or_else(|| Error::Script("missing parameter value".into()))?,
                )?;
                let mut found = false;
                if method == "set" {
                    entries.retain_mut(|(k, v)| {
                        if k != &key {
                            return true;
                        }
                        if found {
                            return false;
                        }
                        *v = value.clone();
                        found = true;
                        true
                    });
                }
                if !found {
                    entries.push((key, value));
                }
            }
            "sort" => entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16())),
            _ => return Err(Error::InvalidBytecode),
        }
        if entries.len() > 1024 {
            return Err(Error::HeapLimit);
        }
        if let Some(parent) = parent {
            self.url_set(parent, "search", &Value::String(encode(&entries)?))?
        } else {
            self.update_query(*id, &entries)?
        }
        Ok(Value::Undefined)
    }
}
