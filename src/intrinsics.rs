use super::{Error, Heap, Kind, Value, json, maps, strings, symbols, weak};

impl Heap {
    pub(super) fn intrinsics(&mut self) -> Result<(), Error> {
        for name in [
            "ArrayBuffer",
            "DataView",
            "Uint8Array",
            "Uint16Array",
            "Uint32Array",
            "Int32Array",
            "Proxy",
            "TextEncoder",
            "TextDecoder",
            "Number",
            "parseInt",
            "String",
            "BigInt",
            "Boolean",
            "JSON",
            "Math",
            "WeakMap",
        ] {
            let id = self.alloc(match name {
                "JSON" | "Math" => Kind::Object,
                "WeakMap" => Kind::Collection("WeakMap"),
                _ => Kind::Builtin(name),
            })?;
            self.put(0, name, Value::Ref(id), false)?;
            let methods: &[&'static str] = match name {
                "Number" => {
                    let proto = self.alloc(Kind::Object)?;
                    self.put(id, "prototype", Value::Ref(proto), false)?;
                    let f = self.alloc(Kind::Builtin("numberToString"))?;
                    self.put(proto, "toString", Value::Ref(f), false)?;
                    let fixed = self.alloc(Kind::Builtin("toFixed"))?;
                    self.put(proto, "toFixed", Value::Ref(fixed), false)?;
                    &["isFinite", "isInteger", "isNaN", "parseInt"]
                }
                "Uint8Array" => &["fromBase64"],
                "JSON" => {
                    for (name, kind) in [
                        ("parse", Kind::Json("parseJson")),
                        ("stringify", Kind::Json("stringifyJson")),
                        ("removeField", Kind::Native(json::remove_field, None)),
                    ] {
                        let f = self.alloc(kind)?;
                        self.put(id, name, Value::Ref(f), false)?;
                    }
                    &[]
                }
                "Math" => &[
                    "floor", "ceil", "abs", "trunc", "round", "min", "max", "sin", "cos", "sqrt",
                    "pow",
                ],
                "String" => {
                    let proto = self.alloc(Kind::Object)?;
                    self.put(id, "prototype", Value::Ref(proto), false)?;
                    for method in strings::METHODS {
                        let f = self.alloc(Kind::StringMethod(method))?;
                        self.put(proto, *method, Value::Ref(f), false)?;
                    }
                    &[]
                }
                "WeakMap" => {
                    let proto = self.alloc(Kind::Object)?;
                    self.put(id, "prototype", Value::Ref(proto), false)?;
                    for (key, op) in [
                        ("get", "weakGet"),
                        ("set", "weakSet"),
                        ("has", "weakHas"),
                        ("delete", "weakDelete"),
                    ] {
                        let f = self.alloc(Kind::Builtin(op))?;
                        self.put(proto, key, Value::Ref(f), false)?;
                    }
                    &[]
                }
                _ => &[],
            };
            for method in methods {
                let f = self.alloc(Kind::Builtin(method))?;
                self.put(id, *method, Value::Ref(f), false)?;
            }
        }
        for (name, methods) in maps::GLOBALS {
            let id = self.alloc(Kind::Collection(name))?;
            self.put(0, *name, Value::Ref(id), false)?;

            let proto = self.alloc(Kind::Object)?;
            self.put(id, "prototype", Value::Ref(proto), false)?;
            for (name, native) in *methods {
                let f = self.alloc(Kind::Native(*native, None))?;
                self.put(proto, *name, Value::Ref(f), false)?;
            }
            if *name == "Map" {
                let f = self.alloc(Kind::Native(maps::next, None))?;
                self.put(0, "nextEntry", Value::Ref(f), false)?;
            }
        }
        self.extra()?;
        self.weak_builtins()?;
        self.symbols()?;
        Ok(())
    }

    pub(super) fn builtin(
        &mut self,
        method: &'static str,
        receiver: &Value,
        args: &[Value],
        fuel: &mut std::ops::Range<u64>,
    ) -> Result<Value, Error> {
        let arg = args.first().unwrap_or(&Value::Undefined);
        Ok(match method {
            "Symbol" => self.symbol_call(args, fuel)?,
            "weakGet" | "weakSet" | "weakHas" | "weakDelete" => {
                let Value::Ref(id) = receiver else {
                    return Err(Error::Script("invalid WeakMap receiver".into()));
                };
                if !matches!(self.node(*id)?.kind, Kind::WeakMap(_)) {
                    return Err(Error::Script("invalid WeakMap receiver".into()));
                }
                let Some(key) = weak::check_object(self, arg)? else {
                    return match method {
                        "weakGet" => Ok(Value::Undefined),
                        "weakSet" => Err(Error::Script("WeakMap keys must be objects".into())),
                        _ => Ok(Value::Bool(false)),
                    };
                };
                let value = args.get(1).unwrap_or(&Value::Undefined);
                if method == "weakSet" {
                    self.charge(128 + super::payload(value))?
                }
                let Kind::WeakMap(entries) = &mut self.node_mut(*id)?.kind else {
                    return Err(Error::Script("invalid WeakMap receiver".into()));
                };
                match method {
                    "weakGet" => entries.get(&key).cloned().unwrap_or(Value::Undefined),
                    "weakSet" => {
                        entries.insert(key, value.clone());
                        receiver.clone()
                    }
                    "weakHas" => Value::Bool(entries.contains_key(&key)),
                    _ => Value::Bool(entries.remove(&key).is_some()),
                }
            }
            "ArrayBuffer" | "DataView" | "Uint8Array" | "Uint16Array" | "Uint32Array"
            | "Int32Array" => self.typed(method, args, fuel)?,
            "getUint8" | "getUint16" | "getUint32" | "setUint8" | "setUint16" | "setUint32"
            | "set" | "subarray" | "fill" => self.view_method(method, receiver, args, fuel)?,
            "min" | "max" => {
                let mut result = if method == "min" {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                };
                for v in args {
                    let n = v.number()?;
                    if n.is_nan() {
                        return Ok(Value::Number(n));
                    }
                    result = if method == "min" {
                        result.min(n)
                    } else {
                        result.max(n)
                    };
                }
                Value::Number(result)
            }
            "floor" | "ceil" | "abs" | "trunc" | "round" | "sin" | "cos" | "sqrt" | "pow" => {
                let n = arg.number()?;
                Value::Number(match method {
                    "floor" => n.floor(),
                    "ceil" => n.ceil(),
                    "abs" => n.abs(),
                    "trunc" => n.trunc(),
                    "round" => {
                        if n - n.floor() < 0.5 {
                            n.floor()
                        } else {
                            n.ceil()
                        }
                    }
                    "sin" => n.sin(),
                    "cos" => n.cos(),
                    "sqrt" => n.sqrt(),
                    _ => n.powf(args.get(1).unwrap_or(&Value::Undefined).number()?),
                })
            }
            "Proxy" => {
                let [Value::Ref(target), Value::Ref(handler)] = args else {
                    return Err(Error::Script("expected target and handler".into()));
                };
                Value::Ref(self.alloc(Kind::Proxy(*target, *handler))?)
            }
            "TextDecoder" | "TextEncoder" => {
                if method == "TextDecoder"
                    && !matches!(arg, Value::Undefined)
                    && !matches!(arg,Value::String(s) if matches!(s.to_ascii_lowercase().as_str(),"utf8"|"utf-8"))
                {
                    return Err(Error::Unsupported("text encoding".into()));
                }
                let id = self.alloc(Kind::Object)?;
                let name = if method == "TextEncoder" {
                    "encode"
                } else {
                    "decode"
                };
                let f = self.alloc(Kind::Builtin(name))?;
                self.put(id, name, Value::Ref(f), false)?;
                self.put(id, "encoding", Value::String("utf-8".into()), false)?;
                self.hide_fields(id)?;
                Value::Ref(id)
            }
            "fromBase64" => {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let Value::String(encoded) = arg else {
                    return Err(Error::Script("expected a base64 string".into()));
                };
                if base64::decoded_len_estimate(encoded.len()) > self.remaining {
                    return Err(Error::HeapLimit);
                }
                if fuel.nth(encoded.len() / 16).is_none() {
                    return Err(Error::InstructionLimit);
                }
                self.bytes(
                    STANDARD
                        .decode(encoded.as_bytes())
                        .map_err(|_| Error::Script("invalid base64".into()))?,
                )?
            }
            "toBase64" => {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let Value::Ref(id) = receiver else {
                    return Err(Error::Script("expected Uint8Array".into()));
                };
                let bytes = self.byte_slice(*id)?;
                if base64::encoded_len(bytes.len(), true).is_none_or(|size| size > self.remaining) {
                    return Err(Error::HeapLimit);
                }
                if fuel.nth(bytes.len() / 16).is_none() {
                    return Err(Error::InstructionLimit);
                }
                Value::String(STANDARD.encode(bytes).into())
            }
            "encode" => self.bytes(if matches!(arg, Value::Undefined) {
                Vec::new()
            } else {
                arg.text()?.as_bytes().to_vec()
            })?,
            "decode" => match arg {
                Value::Ref(id) => {
                    let b = self.byte_slice(*id)?;
                    Value::String(
                        String::from_utf8_lossy(b.strip_prefix(&[239, 187, 191]).unwrap_or(b))
                            .into(),
                    )
                }
                Value::Bytes(b) => Value::String(
                    String::from_utf8_lossy(b.strip_prefix(&[239, 187, 191]).unwrap_or(b)).into(),
                ),
                Value::Undefined => Value::String("".into()),
                _ => return Err(Error::Script("expected byte array".into())),
            },
            "toFixed" => {
                let Value::Number(n) = receiver else {
                    return Err(Error::Script("expected a number".into()));
                };
                let digits = arg.number()?.trunc();
                if !digits.is_nan() && !(0.0..=100.0).contains(&digits) {
                    return Err(Error::Script("digits must be between 0 and 100".into()));
                }
                if !n.is_finite() || n.abs() >= 1e21 {
                    return Ok(Value::String(receiver.text()?));
                }
                let digits = digits as usize;
                let mut text = format!("{:.*}", digits, if *n == 0.0 { 0.0 } else { *n });
                let bits = n.abs().to_bits();
                let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
                let zeros = significand.trailing_zeros();
                let exponent = (bits >> 52) as i32 - 1023 - 52 + zeros as i32;
                let halfway = exponent == -(digits as i32) - 1;
                if halfway && (significand >> zeros) & 3 == 1 {
                    let digit = text.pop().ok_or(Error::InvalidBytecode)?;
                    text.push((digit as u8 + 1) as char);
                }
                Value::String(text.into())
            }
            "numberToString" => {
                let Value::Number(n) = receiver else {
                    return Err(Error::Script("expected a number".into()));
                };
                let radix = if matches!(arg, Value::Undefined) {
                    10
                } else {
                    arg.number()? as u32
                };
                if !(2..=36).contains(&radix) {
                    return Err(Error::Script("radix must be between 2 and 36".into()));
                }
                if radix == 10 || !n.is_finite() || *n == 0.0 {
                    return Ok(Value::String(receiver.text()?));
                }
                if n.fract() != 0.0 || n.abs() >= u128::MAX as f64 {
                    return Err(Error::Unsupported("non-decimal number conversion".into()));
                }
                let mut magnitude = n.abs() as u128;
                let mut digits = Vec::new();
                while magnitude > 0 {
                    digits.push(
                        char::from_digit((magnitude % radix as u128) as u32, radix)
                            .ok_or(Error::InvalidBytecode)?,
                    );
                    magnitude /= radix as u128;
                }
                if *n < 0.0 {
                    digits.push('-');
                }
                Value::String(digits.into_iter().rev().collect::<String>().into())
            }
            "parseInt" => {
                let input = arg.text()?;
                let input = input.trim_start_matches(|ch: char| {
                    ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
                });
                let negative = input.starts_with('-');
                let mut digits = input.strip_prefix(['+', '-']).unwrap_or(input);
                let radix = args.get(1).unwrap_or(&Value::Undefined).number()?;
                let mut radix = (radix.trunc() % 4294967296.) as i64 as u32;
                if matches!(radix, 0 | 16)
                    && let Some(hex) = digits
                        .strip_prefix("0x")
                        .or_else(|| digits.strip_prefix("0X"))
                {
                    digits = hex;
                    radix = 16;
                }
                if radix == 0 {
                    radix = 10
                }
                if !(2..=36).contains(&radix) {
                    return Ok(Value::Number(f64::NAN));
                }
                let mut n = 0.;
                let mut any = false;
                for ch in digits.chars() {
                    let Some(digit) = ch.to_digit(radix) else {
                        break;
                    };
                    fuel.next().ok_or(Error::InstructionLimit)?;
                    any = true;
                    n = n * radix as f64 + digit as f64;
                }
                Value::Number(if !any {
                    f64::NAN
                } else if negative {
                    -n
                } else {
                    n
                })
            }
            "Number" => Value::Number(match arg {
                Value::BigInt(n) => **n as f64,
                _ if args.is_empty() => 0.0,
                _ => arg.number()?,
            }),
            "String" => Value::String(if args.is_empty() {
                "".into()
            } else if let Value::Ref(id) = arg
                && let Kind::Symbol(_, desc) = &self.node(*id)?.kind
            {
                symbols::format(desc.as_ref())
            } else {
                self.string_value(arg, fuel)?.into()
            }),
            "Boolean" => Value::Bool(arg.truthy()),
            "Function" => {
                return Err(Error::Script(
                    "functions cannot be created from text".into(),
                ));
            }
            "BigInt" => Value::BigInt(match arg {
                Value::BigInt(n) => n.clone(),
                Value::Bool(b) => i128::from(*b).into(),
                Value::Number(n)
                    if n.fract() == 0.0 && *n >= i128::MIN as f64 && *n < i128::MAX as f64 =>
                {
                    (*n as i128).into()
                }
                Value::String(s) => s
                    .trim()
                    .parse::<i128>()
                    .map_err(|_| Error::Script("invalid BigInt".into()))?
                    .into(),
                _ => return Err(Error::Script("invalid BigInt".into())),
            }),
            "isArray" => Value::Bool(self.is_array(arg, fuel)?),
            "isInteger" => Value::Bool(matches!(arg,Value::Number(n) if n.fract()==0.0)),
            "isFinite" => Value::Bool(matches!(arg,Value::Number(n) if n.is_finite())),
            "isNaN" => Value::Bool(matches!(arg,Value::Number(n) if n.is_nan())),
            _ => return Err(Error::InvalidBytecode),
        })
    }
}
