use super::Error;
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub const MAX_FRAME: usize = 8 << 20;
const CALLS_PER_SECOND: usize = 128;
const MAX_REPLY: usize = 1 << 20;
const MAX_NODES: usize = 32_768;

// Bound expansion before allocating a Value tree. Each container introduces
// at most one first child; commas and colons introduce siblings and values.
// Empty containers conservatively cost one extra node.
fn within_node_limit(line: &[u8]) -> bool {
    let mut nodes = 1;
    let mut quoted = false;
    let mut bytes = line.iter();
    while let Some(&byte) = bytes.next() {
        match byte {
            b'\\' if quoted => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b'[' | b'{' | b',' | b':' if !quoted => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

struct WorkingDir(PathBuf);

impl WorkingDir {
    fn create() -> std::io::Result<Self> {
        use std::hash::{BuildHasher, RandomState};
        let nonce = RandomState::new().hash_one(std::process::id());
        let path = std::env::temp_dir().join(format!("stardust-{nonce:016x}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for WorkingDir {
    fn drop(&mut self) {
        // Never traverse or recursively delete worker-controlled contents.
        let _ = std::fs::remove_dir(&self.0);
    }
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

pub struct Worker {
    pub before_events: Vec<String>,
    pub after_events: Vec<String>,
    pub subscriptions_changed: bool,
    child: Arc<Mutex<Child>>,
    sequence: u64,
    outstanding: Arc<AtomicU64>,
    _directory: WorkingDir,
    send: Option<SyncSender<Vec<u8>>>,
    replies: Receiver<Value>,
    timer_errors: Receiver<String>,
}

impl Worker {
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

    /// Granted callbacks must be non-blocking and must not wait on locks
    /// held by a Worker caller. A timeout closes the worker but cannot
    /// cancel Rust code: an in-flight callback may outlive this handle.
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
        let directory = WorkingDir::create().map_err(|e| Error::Host(e.to_string()))?;
        let mut child = cmd
            .current_dir(&directory.0)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::Host(e.to_string()))?;
        let (send, requests) = mpsc::sync_channel::<Vec<u8>>(2);
        let reply = send.clone();
        let (out, replies) = mpsc::sync_channel(1);
        let (errors, timer_errors) = mpsc::sync_channel(16);
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let child = Arc::new(Mutex::new(child));
        let outstanding = Arc::new(AtomicU64::new(0));
        let mut worker = Self {
            before_events: Vec::new(),
            after_events: Vec::new(),
            subscriptions_changed: false,
            child: child.clone(),
            sequence: 0,
            outstanding: outstanding.clone(),
            _directory: directory,
            send: Some(send),
            replies,
            timer_errors,
        };
        // Detach both pipe threads. The reader also owns a writer sender,
        // so joining even just the writer could stall shutdown.
        std::thread::Builder::new()
            .name("stardust-io".into())
            .spawn(move || {
                for message in requests {
                    if input.write_all(&message).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| Error::Host(e.to_string()))?;
        let allowed: Vec<_> = grants.iter().map(|s| s.to_string()).collect();
        let (invoke, jobs) = mpsc::sync_channel::<Value>(1);
        let (finish, results) = mpsc::sync_channel(1);
        if !allowed.is_empty() {
            std::thread::Builder::new()
                .name("stardust-host".into())
                .spawn(move || {
                    for job in jobs {
                        let (Some(method), Some(args)) =
                            (job["call"].as_str(), job["args"].as_array())
                        else {
                            break;
                        };
                        if finish.send(call(method, args)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| Error::Host(e.to_string()))?;
        }
        std::thread::Builder::new()
            .name("stardust-replies".into())
            .spawn(move || {
                let mut calls = VecDeque::new();
                let mut call_id = 0u64;
                loop {
                    let mut line = Vec::new();
                    if output
                        .by_ref()
                        .take(MAX_REPLY as u64 + 1)
                        .read_until(b'\n', &mut line)
                        .is_err()
                        || line.last() != Some(&b'\n')
                        || line.len() > MAX_REPLY
                        || !within_node_limit(&line)
                    {
                        break;
                    }
                    let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                        break;
                    };
                    if let Some(reason) = message.get("timer_error").and_then(Value::as_str) {
                        if reason.len() > 4096 || message.as_object().is_none_or(|m| m.len() != 1) {
                            break;
                        }
                        let _ = errors.try_send(reason.to_owned());
                    } else if let Some(method) = message.get("call").and_then(Value::as_str) {
                        call_id += 1;
                        if message.as_object().is_none_or(|m| m.len() != 3)
                            || message["call_id"].as_u64() != Some(call_id)
                            || !allowed.iter().any(|name| name == method)
                        {
                            break;
                        }
                        let now = Instant::now();
                        while calls
                            .front()
                            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(1))
                        {
                            calls.pop_front();
                        }
                        if calls.len() >= CALLS_PER_SECOND {
                            break;
                        }
                        calls.push_back(now);
                        let mut frame = Frame::default();
                        if invoke.try_send(message).is_err() {
                            break;
                        }
                        let Ok(result) = results.recv_timeout(crate::Limits::default().timeout)
                        else {
                            break;
                        };
                        let status = match result {
                            Ok(v) => {
                                serde_json::to_writer(&mut frame, &("reply", call_id, true, v))
                            }
                            Err(e) => {
                                serde_json::to_writer(&mut frame, &("reply", call_id, false, e))
                            }
                        };
                        if status.is_err() {
                            break;
                        }
                        frame.0.push(b'\n');
                        if reply.try_send(frame.0).is_err() {
                            break;
                        }
                    } else {
                        let Some(id) = message.get("id").and_then(Value::as_u64) else {
                            break;
                        };
                        if id == 0
                            || outstanding
                                .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire)
                                .is_err()
                            || message.as_object().is_none_or(|m| {
                                m.keys().any(|k| {
                                    !matches!(k.as_str(), "id" | "value" | "hooks" | "error")
                                })
                            })
                            || out.try_send(message).is_err()
                        {
                            break;
                        }
                    }
                }
                if let Ok(mut process) = child.lock() {
                    let _ = process.kill();
                    let _ = process.wait();
                }
            })
            .map_err(|e| Error::Host(e.to_string()))?;
        worker.request(
            "load",
            Some((source, &serde_json::json!([settings, grants, prelude]))),
            timeout.saturating_sub(start.elapsed()),
        )?;
        if !worker.subscriptions_changed {
            return Err(Error::Closed);
        }
        Ok(worker)
    }

    fn request(
        &mut self,
        command: &str,
        args: Option<(&str, &Value)>,
        timeout: Duration,
    ) -> Result<Option<Value>, Error> {
        let send = self.send.as_ref().ok_or(Error::Closed)?;
        let start = Instant::now();
        let result = (|| {
            let mut frame = Frame::default();
            self.sequence = self.sequence.checked_add(1).ok_or(Error::Closed)?;
            match args {
                Some((name, value)) => {
                    serde_json::to_writer(&mut frame, &(self.sequence, command, name, value))
                }
                None => serde_json::to_writer(&mut frame, &(self.sequence, command)),
            }
            .map_err(|_| Error::HeapLimit)?;
            let mut data = frame.0;
            data.push(b'\n');
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(Error::Timeout);
            }
            self.outstanding.store(self.sequence, Ordering::Release);
            send.try_send(data).map_err(|_| Error::Closed)?;
            let response = self.replies.recv_timeout(left).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => Error::Timeout,
                mpsc::RecvTimeoutError::Disconnected => Error::Closed,
            })?;
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            let Value::Object(mut result) = response else {
                return Err(Error::Closed);
            };
            if let Some(Value::String(reason)) = result.remove("error") {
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

    /// Take the oldest pending timer diagnostic without blocking. The first
    /// 16 unread errors are retained; further errors are dropped until drained.
    pub fn try_timer_error(&self) -> Option<String> {
        self.timer_errors.try_recv().ok()
    }

    pub fn before(
        &mut self,
        event: &str,
        data: &Value,
        timeout: Duration,
    ) -> Result<Option<Value>, Error> {
        self.request("before", Some((event, data)), timeout)
    }

    pub fn after(&mut self, event: &str, data: &Value, timeout: Duration) -> Result<(), Error> {
        self.request("after", Some((event, data)), timeout)?;
        Ok(())
    }

    pub fn stop(mut self, timeout: Duration) -> Result<Value, Error> {
        self.request("stop", None, timeout)?.ok_or(Error::Closed)
    }

    fn terminate(&mut self) {
        if self.send.take().is_none() {
            return;
        }
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.terminate()
    }
}
