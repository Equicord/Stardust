use serde_json::{Value, json};
use stardust::{Error, Limits, Plugin, Program, Sandbox, worker::MAX_FRAME};
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[cfg(windows)]
mod limits;
#[cfg(target_os = "linux")]
#[path = "limits/linux.rs"]
mod limits;
#[cfg(target_os = "macos")]
#[path = "limits/macos.rs"]
mod limits;

const TIMER_REST: u32 = 4;
const COMPILE_STACK: usize = if cfg!(windows) { usize::MAX } else { 16 << 20 };

fn publish_settings(plugin: &mut Plugin, previous: &mut Option<Value>) -> io::Result<()> {
    let Some(old) = previous else { return Ok(()) };
    let Some(current) = plugin.take_settings_change().map_err(io::Error::other)? else {
        return Ok(());
    };
    if *old == current {
        return Ok(());
    }
    let (Some(before), Some(after)) = (old.as_object(), current.as_object()) else {
        return Err(io::Error::other("expected settings object"));
    };
    let changed: serde_json::Map<_, _> = after
        .iter()
        .filter(|(key, v)| before.get(*key) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let removed: Vec<_> = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .collect();
    let mut output = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer(&mut output, &json!({"settings":changed,"removed":removed}))?;
    writeln!(output)?;
    output.flush()?;
    *old = current;
    Ok(())
}

fn publish_rejections(
    plugin: &mut Plugin,
    watch: bool,
    queued: &mut Vec<String>,
) -> io::Result<()> {
    let reasons = plugin.take_unhandled_rejections();
    if reasons.is_empty() {
        return Ok(());
    }
    if watch {
        let mut output = io::BufWriter::new(io::stdout().lock());
        for reason in reasons {
            serde_json::to_writer(&mut output, &json!({"rejection": reason}))?;
            writeln!(output)?;
        }
        output.flush()?;
    } else {
        for reason in reasons {
            if queued.len() >= 64 {
                break;
            }
            queued.push(reason);
        }
    }
    Ok(())
}

fn read_frame() -> Option<Vec<u8>> {
    let mut line = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_FRAME as u64 + 1)
        .read_until(b'\n', &mut line)
        .ok()?;
    (line.last() == Some(&b'\n') && line.len() <= MAX_FRAME).then_some(line)
}

#[derive(Default)]
struct Requests(RefCell<Option<mpsc::Receiver<Vec<u8>>>>);

impl Requests {
    fn recv(&self) -> Option<Vec<u8>> {
        match self.0.borrow().as_ref() {
            Some(rx) => rx.recv().ok(),
            None => read_frame(),
        }
    }
}

fn main() -> io::Result<()> {
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    // black_box keeps both builds the same shape, or LLVM rejects the profile.
    if !std::hint::black_box(cfg!(profiling)) {
        limits::install()?;
    }
    let requests = Rc::new(Requests::default());
    let pending = Rc::new(Cell::new(None));
    let waited = Rc::new(Cell::new(Duration::ZERO));
    let mut rested = Instant::now();
    let mut plugin: Option<Plugin> = None;
    let mut subscriptions = None;
    let mut previous = None;
    let mut watch_rejections = false;
    let mut pending_rejections = Vec::new();
    let mut output = io::BufWriter::new(io::stdout());
    loop {
        if let Some(p) = plugin.as_mut()
            && p.next_timer()
                .is_some_and(|due| due.max(rested) <= Instant::now())
        {
            let start = Instant::now();
            waited.set(Duration::ZERO);
            p.poll_timers(start, Limits::default().timeout)
                .map_err(io::Error::other)?;
            publish_settings(p, &mut previous)?;
            publish_rejections(p, watch_rejections, &mut pending_rejections)?;
            let busy = start.elapsed().saturating_sub(waited.get());
            rested = Instant::now() + busy * TIMER_REST;
        }
        let line = if let Some(line) = pending.take() {
            line
        } else if let Some(p) = plugin.as_mut()
            && let Some(due) = p.next_timer()
        {
            let mut input = requests.0.borrow_mut();
            let rx = if let Some(rx) = input.as_ref() {
                rx
            } else {
                let (tx, rx) = mpsc::sync_channel(0);
                std::thread::Builder::new()
                    .name("stardust-input".into())
                    .spawn(move || {
                        while let Some(line) = read_frame() {
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                    })?;
                input.insert(rx)
            };
            match rx.recv_timeout(due.max(rested).saturating_duration_since(Instant::now())) {
                Ok(line) => line,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => continue,
            }
        } else {
            let Some(line) = requests.recv() else {
                return Ok(());
            };
            line
        };
        let raw = line.strip_suffix(b"]\n").and_then(|frame| {
            let (before, tail) = match frame.strip_prefix(br#"["before","#) {
                Some(tail) => (true, tail),
                None => (false, frame.strip_prefix(br#"["after","#)?),
            };
            let mut names = serde_json::Deserializer::from_slice(tail).into_iter::<String>();
            let name = names.next()?.ok()?;
            let data = tail[names.byte_offset()..].strip_prefix(b",")?;
            Some((before, name, data))
        });
        let args: Vec<Value> = if raw.is_some() {
            Vec::new()
        } else {
            serde_json::from_slice(&line)?
        };
        let result = (|| -> Result<Option<Value>, Error> {
            if let (Some((before, event, data)), Some(p)) = (raw, plugin.as_mut()) {
                return p.dispatch_raw(&event, data, before);
            }
            match (args.as_slice(), plugin.as_mut()) {
                (
                    [
                        Value::String(cmd),
                        Value::String(source),
                        Value::Array(config),
                    ],
                    None,
                ) if matches!(
                    cmd.as_str(),
                    "load"
                        | "loadWatchingSettings"
                        | "loadWatchingRejections"
                        | "loadWatchingSettingsAndRejections"
                ) =>
                {
                    let watch_settings = matches!(
                        cmd.as_str(),
                        "loadWatchingSettings" | "loadWatchingSettingsAndRejections"
                    );
                    watch_rejections = matches!(
                        cmd.as_str(),
                        "loadWatchingRejections" | "loadWatchingSettingsAndRejections"
                    );
                    let [
                        settings,
                        Value::Array(grants),
                        Value::String(prelude),
                        initial @ ..,
                    ] = config.as_slice()
                    else {
                        return Err(Error::Closed);
                    };
                    let mut sandbox =
                        Sandbox::new(Limits::default())?.with_registration_budget(4_000_000);
                    if !prelude.is_empty() {
                        sandbox = sandbox
                            .with_prelude(&Program::compile_with_stack(prelude, COMPILE_STACK)?);
                    }
                    for grant in grants {
                        let method = grant.as_str().ok_or(Error::Closed)?;
                        let prefix = format!(r#"{{"call":{grant},"args":"#);
                        let requests = requests.clone();
                        let pending = pending.clone();
                        let waited = waited.clone();
                        sandbox.register_json(method, move |args| {
                            {
                                let mut out = io::BufWriter::new(io::stdout().lock());
                                out.write_all(prefix.as_bytes())
                                    .map_err(|_| Error::Closed)?;
                                serde_json::to_writer(&mut out, args).map_err(|_| Error::Closed)?;
                                writeln!(out, "}}")
                                    .and_then(|_| out.flush())
                                    .map_err(|_| Error::Closed)?;
                            }
                            loop {
                                let start = Instant::now();
                                let line = requests.recv().ok_or(Error::Closed)?;
                                waited.set(waited.get() + start.elapsed());
                                let mut reply: Vec<Value> =
                                    serde_json::from_slice(&line).map_err(|_| Error::Closed)?;
                                match reply.as_mut_slice() {
                                    [Value::String(tag), Value::Bool(ok), value]
                                        if tag == "reply" =>
                                    {
                                        return if *ok {
                                            Ok(value.take())
                                        } else {
                                            Err(Error::Host(
                                                value
                                                    .as_str()
                                                    .unwrap_or("host call failed")
                                                    .to_owned(),
                                            ))
                                        };
                                    }
                                    _ if pending.replace(Some(line)).is_some() => {
                                        return Err(Error::Closed);
                                    }
                                    _ => {}
                                }
                            }
                        })?;
                    }
                    let program = Program::compile_with_stack(source, COMPILE_STACK)?;
                    let mut loaded =
                        Plugin::load_with_settings(sandbox, &program, settings, &json!({}))?;
                    if watch_settings {
                        let mut baseline = loaded.settings_defaults()?;
                        if let (Some(defaults), Some(current)) =
                            (baseline.as_object_mut(), settings.as_object())
                        {
                            defaults.extend(current.clone());
                        } else {
                            baseline = settings.clone();
                        }
                        previous = Some(baseline);
                    }
                    loaded.call_optional("start", &[])?;
                    let result = match initial {
                        [] => None,
                        [Value::String(event), data] => {
                            loaded.before(event, data, Limits::default().timeout)?
                        }
                        _ => return Err(Error::Closed),
                    };
                    plugin = Some(loaded);
                    Ok(result)
                }
                (
                    [
                        Value::String(cmd),
                        Value::String(method),
                        Value::Array(args),
                    ],
                    Some(p),
                ) if cmd == "call" => p.call_json(method, args).map(Some),
                (
                    [
                        Value::String(cmd),
                        Value::String(method),
                        Value::String(data),
                    ],
                    Some(p),
                ) if cmd == "callBytes" => {
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    let input = STANDARD.decode(data).map_err(|_| Error::Closed)?;
                    let bytes = p.call_bytes(method, input)?;
                    if bytes.len() > MAX_FRAME / 4 * 3 {
                        return Err(Error::HeapLimit);
                    }
                    Ok(Some(Value::String(STANDARD.encode(bytes))))
                }
                ([Value::String(cmd), Value::String(event), data], Some(p)) if cmd == "before" => {
                    p.before(event, data, Limits::default().timeout)
                }
                ([Value::String(cmd), Value::String(event), data], Some(p)) if cmd == "after" => {
                    p.after(event, data)?;
                    Ok(None)
                }
                ([Value::String(cmd)], Some(p)) if cmd == "stop" => {
                    p.call_optional("stop", &[])?;
                    p.settings().map(Some)
                }
                _ => Err(Error::Host("invalid worker request".into())),
            }
        })();
        if result.is_ok()
            && let Some(p) = &mut plugin
        {
            publish_settings(p, &mut previous)?;
            publish_rejections(p, watch_rejections, &mut pending_rejections)?;
        }
        let done = result.is_err() || args.len() == 1;
        let mut reply = json!({});
        match result {
            Ok(Some(value)) => reply["value"] = value,
            Ok(None) => {}
            Err(Error::Timeout) => {
                reply = json!({"error":Error::Timeout.to_string(), "timeout": true})
            }
            Err(e) => reply["error"] = Value::String(e.to_string()),
        }
        if !watch_rejections && !pending_rejections.is_empty() {
            reply["rejections"] = json!(std::mem::take(&mut pending_rejections));
        }
        if !done && let Some(p) = &mut plugin {
            let initial = subscriptions.is_none();
            let (before, after) = subscriptions.get_or_insert_with(|| (Vec::new(), Vec::new()));
            let changed = p
                .refresh_subscriptions(before, after)
                .map_err(io::Error::other)?;
            if initial || changed {
                reply["hooks"] = json!({"before":before,"after":after});
            }
        }
        serde_json::to_writer(&mut output, &reply)?;
        writeln!(output)?;
        output.flush()?;
        if done {
            return Ok(());
        }
    }
}
