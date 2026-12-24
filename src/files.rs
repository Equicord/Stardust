use crate::{Error, Sandbox, Value};
use std::sync::mpsc::{SyncSender, TrySendError};

#[derive(Default, Clone, Copy)]
pub struct Permissions {
    pub pick_text: bool,
    pub pick_files: bool,
    pub save_text: bool,
    pub save_bytes: bool,
}

#[derive(Debug, PartialEq)]
pub enum Request {
    PickText {
        id: u32,
    },
    PickFiles {
        id: u32,
        extensions: Vec<String>,
        multiple: bool,
    },
    SaveText {
        id: u32,
        suggested_name: String,
        text: String,
    },
    SaveBytes {
        id: u32,
        suggested_name: String,
        bytes: Vec<u8>,
    },
}

fn request_id(id: f64) -> Result<u32, Error> {
    if id.fract() != 0.0 || !(1.0..=u32::MAX as f64).contains(&id) {
        return Err(Error::Host("invalid file request ID".into()));
    }
    Ok(id as u32)
}

fn submit(queue: &SyncSender<Request>, request: Request) -> Result<Value, Error> {
    queue.try_send(request).map_err(|err| match err {
        TrySendError::Full(_) => Error::Host("file request queue full".into()),
        TrySendError::Disconnected(_) => Error::Host("file service unavailable".into()),
    })?;
    Ok(Value::Undefined)
}

fn suggestion(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > 255
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                || r#"\/:*?"<>|"#.contains(c)
        })
    {
        return Err(Error::Host("invalid file name".into()));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        stem.strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT")),
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    ) {
        return Err(Error::Host("reserved file name".into()));
    }
    Ok(name.to_owned())
}

pub fn install(
    vm: &mut Sandbox,
    permissions: Permissions,
    max_save_bytes: usize,
    queue: SyncSender<Request>,
) -> Result<(), Error> {
    if permissions.pick_text {
        let tx = queue.clone();
        vm.register("host.pickFile", move |args: &[Value]| {
            let [Value::Number(id)] = args else {
                return Err(Error::Host("expected pickFile(id)".into()));
            };
            submit(
                &tx,
                Request::PickText {
                    id: request_id(*id)?,
                },
            )
        })?;
    }
    if permissions.pick_files {
        let tx = queue.clone();
        vm.register("host.pickFiles", move |args: &[Value]| {
            let [
                Value::Number(id),
                Value::String(accept),
                Value::Bool(multiple),
            ] = args
            else {
                return Err(Error::Host(
                    "expected pickFiles(id, accept, multiple)".into(),
                ));
            };
            if accept.len() > 1024 {
                return Err(Error::Host("file filter too long".into()));
            }
            let extensions = accept
                .split(',')
                .filter_map(|s| s.trim().strip_prefix('.'))
                .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric()))
                .map(str::to_ascii_lowercase)
                .collect();
            submit(
                &tx,
                Request::PickFiles {
                    id: request_id(*id)?,
                    extensions,
                    multiple: *multiple,
                },
            )
        })?;
    }
    if permissions.save_text {
        let tx = queue.clone();
        vm.register("host.saveFile", move |args: &[Value]| {
            let [Value::Number(id), Value::String(name), Value::String(text)] = args else {
                return Err(Error::Host("expected saveFile(id, name, text)".into()));
            };
            if text.len() > max_save_bytes {
                return Err(Error::Host("file too large".into()));
            }
            submit(
                &tx,
                Request::SaveText {
                    id: request_id(*id)?,
                    suggested_name: suggestion(name)?,
                    text: text.to_string(),
                },
            )
        })?;
    }
    if permissions.save_bytes {
        vm.register("host.saveBytes", move |args: &[Value]| {
            let [Value::Number(id), Value::String(name), Value::Bytes(bytes)] = args else {
                return Err(Error::Host("expected saveBytes(id, name, bytes)".into()));
            };
            if bytes.len() > max_save_bytes {
                return Err(Error::Host("file too large".into()));
            }
            submit(
                &queue,
                Request::SaveBytes {
                    id: request_id(*id)?,
                    suggested_name: suggestion(name)?,
                    bytes: bytes.to_vec(),
                },
            )
        })?;
    }
    Ok(())
}
