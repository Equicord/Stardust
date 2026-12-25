use super::Error;
use serde_json::Value;
use std::{
    borrow::Cow,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

pub const MAX_FRAME: usize = 8 << 20;

enum Payload<'a> {
    Value(&'a Value),
    Args(&'a [Value]),
    Bytes(&'a [u8]),
}

#[derive(Default)]
struct Frame(Vec<u8>);

impl Write for Frame {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if data.len() >= MAX_FRAME - self.0.len() {
            return Err(std::io::Error::other("worker frame too large"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct EventFrame<'a> {
    name: &'a str,
    command: &'static str,
    data: Cow<'a, Value>,
    encoded: Option<Arc<Vec<u8>>>,
}

impl<'a> EventFrame<'a> {
    pub fn new(name: &'a str, data: Cow<'a, Value>, before: bool) -> Self {
        Self {
            name,
            command: if before { "before" } else { "after" },
            data,
            encoded: None,
        }
    }

    pub fn replace(&mut self, data: Value) {
        self.data = Cow::Owned(data);
        self.encoded = None;
    }

    pub fn data(&self) -> &Value {
        &self.data
    }

    pub fn into_data(self) -> Value {
        self.data.into_owned()
    }
}

#[derive(Clone)]
pub struct CancellationHandle {
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    wake: Weak<SyncSender<Value>>,
}

impl CancellationHandle {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(wake) = self.wake.upgrade() {
            let _ = wake.try_send(Value::Null);
        }
        let mut slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Default)]
struct Rejections(Vec<String>);

pub struct Worker {
    pub before_events: Vec<String>,
    pub after_events: Vec<String>,
    pub subscriptions_changed: bool,
    pub startup_result: Option<Value>,
    unhandled_rejections: Option<Box<Rejections>>,
    cancellation: CancellationHandle,
    send: Option<SyncSender<Arc<Vec<u8>>>>,
    replies: Receiver<Value>,
    io: Option<std::thread::JoinHandle<()>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

type SettingsListener = Box<dyn FnMut(&serde_json::Map<String, Value>, &[Value]) + Send>;
type RejectionListener = Box<dyn FnMut(&str) + Send>;

pub struct PendingWorker {
    pub on_settings: Option<SettingsListener>,
    pub on_rejection: Option<RejectionListener>,
    child: Option<Child>,
    elapsed: Duration,
    pub initial_before: Option<(String, Value)>,
}

impl Drop for PendingWorker {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl PendingWorker {
    pub fn spawn(executable: &Path) -> Result<Self, Error> {
        let start = Instant::now();
        let executable = executable
            .canonicalize()
            .map_err(|e| Error::Host(e.to_string()))?;
        let mut cmd = Command::new(executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let child = cmd
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::Host(e.to_string()))?;
        Ok(Self {
            child: Some(child),
            initial_before: None,
            on_settings: None,
            on_rejection: None,
            elapsed: start.elapsed(),
        })
    }

    pub fn start_with_host(
        mut self,
        source: &str,
        settings: &Value,
        timeout: Duration,
        prelude: &str,
        grants: &[&str],
        call: impl Fn(&str, &[Value]) -> Result<Value, String> + Send + 'static,
    ) -> Result<Worker, Error> {
        if source.len() > 1024 * 1024 {
            return Err(Error::HeapLimit);
        }
        let timeout = timeout.checked_sub(self.elapsed).ok_or(Error::Timeout)?;
        let start = Instant::now();
        let mut child = self.child.take().ok_or(Error::Closed)?;
        let (send, requests) = mpsc::sync_channel::<Arc<Vec<u8>>>(2);
        let reply = send.clone();
        let (out, replies) = mpsc::sync_channel(1);
        let out = Arc::new(out);
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut worker = Worker {
            before_events: Vec::new(),
            after_events: Vec::new(),
            subscriptions_changed: false,
            startup_result: None,
            unhandled_rejections: None,
            cancellation: CancellationHandle {
                cancelled: cancelled.clone(),
                child: Arc::new(Mutex::new(Some(child))),
                wake: Arc::downgrade(&out),
            },
            send: Some(send),
            replies,
            io: None,
            reader: None,
        };
        worker.io = Some(
            std::thread::Builder::new()
                .name("stardust-io".into())
                .spawn(move || {
                    for message in requests {
                        if input.write_all(&message).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| Error::Host(e.to_string()))?,
        );
        let allowed: Vec<_> = grants.iter().map(|s| s.to_string()).collect();
        let mut listener = self.on_settings.take();
        let mut rejection_listener = self.on_rejection.take();
        let load = match (listener.is_some(), rejection_listener.is_some()) {
            (false, false) => "load",
            (true, false) => "loadWatchingSettings",
            (false, true) => "loadWatchingRejections",
            (true, true) => "loadWatchingSettingsAndRejections",
        };
        worker.reader = Some(
            std::thread::Builder::new()
                .name("stardust-replies".into())
                .spawn(move || {
                    loop {
                        let mut line = Vec::new();
                        if output
                            .by_ref()
                            .take(MAX_FRAME as u64 + 1)
                            .read_until(b'\n', &mut line)
                            .is_err()
                            || line.last() != Some(&b'\n')
                            || line.len() > MAX_FRAME
                        {
                            break;
                        }
                        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                            break;
                        };
                        if let Some(changes) = message.get("settings") {
                            let (Some(listener), Some(values), Some(removed)) = (
                                listener.as_mut(),
                                changes.as_object(),
                                message["removed"].as_array(),
                            ) else {
                                break;
                            };
                            if cancelled.load(Ordering::Acquire) {
                                break;
                            }
                            listener(values, removed);
                        } else if let Some(reason) =
                            message.get("rejection").and_then(Value::as_str)
                        {
                            if cancelled.load(Ordering::Acquire) {
                                break;
                            }
                            if let Some(listener) = rejection_listener.as_mut() {
                                listener(reason);
                            }
                        } else if let Some(method) = message.get("call").and_then(Value::as_str) {
                            let Some(args) = message.get("args").and_then(Value::as_array) else {
                                break;
                            };
                            if cancelled.load(Ordering::Acquire)
                                || !allowed.iter().any(|name| name == method)
                            {
                                break;
                            }
                            let mut frame = Frame::default();
                            let status = match call(method, args) {
                                Ok(v) => serde_json::to_writer(&mut frame, &("reply", true, v)),
                                Err(e) => serde_json::to_writer(&mut frame, &("reply", false, e)),
                            };
                            if status.is_err() {
                                break;
                            }
                            frame.0.push(b'\n');
                            if cancelled.load(Ordering::Acquire)
                                || reply.try_send(Arc::new(frame.0)).is_err()
                            {
                                break;
                            }
                        } else if out.try_send(message).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| Error::Host(e.to_string()))?,
        );
        let config = match self.initial_before.take() {
            Some((event, data)) => serde_json::json!([settings, grants, prelude, event, data]),
            None => serde_json::json!([settings, grants, prelude]),
        };
        worker.startup_result = worker.request(
            load,
            Some((source, Payload::Value(&config))),
            timeout.saturating_sub(start.elapsed()),
        )?;
        if !worker.subscriptions_changed {
            return Err(Error::Closed);
        }
        Ok(worker)
    }
}

impl Worker {
    pub fn cancellation_handle(&self) -> CancellationHandle {
        self.cancellation.clone()
    }

    pub fn take_unhandled_rejections(&mut self) -> Vec<String> {
        self.unhandled_rejections
            .take()
            .map(|items| items.0)
            .unwrap_or_default()
    }

    pub fn start(
        executable: &Path,
        source: &str,
        settings: &Value,
        timeout: Duration,
    ) -> Result<Self, Error> {
        Self::start_with_host(executable, source, settings, timeout, "", &[], |_, _| {
            Err("host access denied".into())
        })
    }

    pub fn start_with_host(
        executable: &Path,
        source: &str,
        settings: &Value,
        timeout: Duration,
        prelude: &str,
        grants: &[&str],
        call: impl Fn(&str, &[Value]) -> Result<Value, String> + Send + 'static,
    ) -> Result<Self, Error> {
        if source.len() > 1024 * 1024 {
            return Err(Error::HeapLimit);
        }
        if timeout.is_zero() {
            return Err(Error::Timeout);
        }
        PendingWorker::spawn(executable)?
            .start_with_host(source, settings, timeout, prelude, grants, call)
    }

    fn request(
        &mut self,
        command: &str,
        args: Option<(&str, Payload<'_>)>,
        timeout: Duration,
    ) -> Result<Option<Value>, Error> {
        self.exchange(timeout, || {
            let mut frame = Frame::default();
            match args {
                Some((name, Payload::Value(value))) => {
                    serde_json::to_writer(&mut frame, &(command, name, value))
                }
                Some((name, Payload::Args(args))) => {
                    serde_json::to_writer(&mut frame, &(command, name, args))
                }
                Some((name, Payload::Bytes(bytes))) => {
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    if bytes.len() > MAX_FRAME / 4 * 3 {
                        return Err(Error::HeapLimit);
                    }
                    serde_json::to_writer(&mut frame, &(command, name, STANDARD.encode(bytes)))
                }
                None => serde_json::to_writer(&mut frame, &[command]),
            }
            .map_err(|_| Error::HeapLimit)?;
            let mut data = frame.0;
            data.push(b'\n');
            Ok(Arc::new(data))
        })
    }

    pub fn dispatch(
        &mut self,
        event: &mut EventFrame<'_>,
        timeout: Duration,
    ) -> Result<Option<Value>, Error> {
        self.exchange(timeout, || {
            if let Some(data) = &event.encoded {
                return Ok(Arc::clone(data));
            }
            let mut frame = Frame::default();
            serde_json::to_writer(&mut frame, &(event.command, event.name, event.data()))
                .map_err(|_| Error::HeapLimit)?;
            frame.0.push(b'\n');
            let data = Arc::new(frame.0);
            event.encoded = Some(Arc::clone(&data));
            Ok(data)
        })
        .map(|result| {
            if event.command == "before" {
                result
            } else {
                None
            }
        })
    }

    fn exchange(
        &mut self,
        timeout: Duration,
        encode: impl FnOnce() -> Result<Arc<Vec<u8>>, Error>,
    ) -> Result<Option<Value>, Error> {
        let send = self.send.as_ref().ok_or(Error::Closed)?;
        if self.cancellation.cancelled.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        let start = Instant::now();
        let result = (|| {
            let data = encode()?;
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(Error::Timeout);
            }
            send.try_send(data).map_err(|_| Error::Closed)?;
            let response = self.replies.recv_timeout(left).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => Error::Timeout,
                mpsc::RecvTimeoutError::Disconnected => Error::Closed,
            })?;
            if self.cancellation.cancelled.load(Ordering::Acquire) {
                return Err(Error::Closed);
            }
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            let Value::Object(mut result) = response else {
                return Err(Error::Closed);
            };
            if let Some(Value::Array(items)) = result.remove("rejections") {
                let list = &mut self
                    .unhandled_rejections
                    .get_or_insert_with(Default::default)
                    .0;
                for item in items {
                    if let Value::String(reason) = item
                        && list.len() < 64
                    {
                        list.push(reason);
                    }
                }
            }
            if let Some(Value::String(reason)) = result.remove("error") {
                if result.get("timeout") == Some(&Value::Bool(true)) {
                    return Err(Error::Timeout);
                }
                return Err(Error::Script(reason));
            }
            self.subscriptions_changed = false;
            if let Some(Value::Object(mut hooks)) = result.remove("hooks") {
                for (key, list) in [
                    ("before", &mut self.before_events),
                    ("after", &mut self.after_events),
                ] {
                    *list = serde_json::from_value(hooks.remove(key).ok_or(Error::Closed)?)
                        .map_err(|_| Error::Closed)?;
                    if list.len() > 1024
                        || list.iter().any(|event| {
                            event.is_empty() || event.len() > 256 || event.contains('\0')
                        })
                    {
                        return Err(Error::Closed);
                    }
                }
                self.subscriptions_changed = true;
            }
            Ok(result.remove("value"))
        })();
        if result.is_err() {
            self.terminate()
        }
        result
    }

    pub fn call(
        &mut self,
        method: &str,
        args: &[Value],
        timeout: Duration,
    ) -> Result<Value, Error> {
        self.request("call", Some((method, Payload::Args(args))), timeout)?
            .ok_or(Error::Closed)
    }

    pub fn call_bytes(
        &mut self,
        method: &str,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let value = self.request("callBytes", Some((method, Payload::Bytes(input))), timeout)?;
        let Some(Value::String(encoded)) = value else {
            return Err(Error::Closed);
        };
        STANDARD.decode(encoded).map_err(|_| Error::Closed)
    }

    pub fn before(
        &mut self,
        event: &str,
        data: &Value,
        timeout: Duration,
    ) -> Result<Option<Value>, Error> {
        self.request("before", Some((event, Payload::Value(data))), timeout)
    }

    pub fn after(&mut self, event: &str, data: &Value, timeout: Duration) -> Result<(), Error> {
        self.request("after", Some((event, Payload::Value(data))), timeout)?;
        Ok(())
    }

    pub fn stop(mut self, timeout: Duration) -> Result<Value, Error> {
        self.request("stop", None, timeout)?.ok_or(Error::Closed)
    }

    fn terminate(&mut self) {
        if self.send.take().is_some() {
            self.cancellation.cancel();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.terminate();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(io) = self.io.take() {
            let _ = io.join();
        }
    }
}
