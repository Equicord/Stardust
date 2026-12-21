use serde_json::{Value, json};
use stardust::{Error, Limits, Plugin, Program, Sandbox, worker::MAX_FRAME};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use std::{cell::Cell, rc::Rc};

#[cfg(any(unix, windows))]
mod limits;

// Charge elapsed time (including GC and host waits), a conservative bound
// on single-threaded VM CPU. Coalesce small charges to bound history.
const TIMER_BUDGET: Duration = Duration::from_millis(100);
const WINDOW: Duration = Duration::from_secs(1);

#[derive(Default)]
struct TimerBudget(VecDeque<(Instant, Duration)>);

impl TimerBudget {
    fn charge(&mut self, start: Instant) {
        let end = Instant::now();
        if let Some((at, used)) = self.0.back_mut()
            && *used < Duration::from_millis(5)
        {
            *at = end;
            *used += end - start;
        } else {
            self.0.push_back((end, end - start));
        }
    }

    fn schedule(&mut self, due: Instant, now: Instant) -> (Instant, Duration) {
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
        {
            self.0.pop_front();
        }
        let used = self.0.iter().map(|(_, time)| *time).sum();
        let left = TIMER_BUDGET.saturating_sub(used);
        if left < Duration::from_millis(1)
            && let Some((at, _)) = self.0.front()
        {
            return (due.max(*at + WINDOW), Duration::ZERO);
        }
        (due, left)
    }
}

fn main() -> io::Result<()> {
    #[cfg(windows)]
    limits::install()?;
    let (tx, requests) = mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("stardust-input".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut line = Vec::new();
                if input
                    .by_ref()
                    .take(MAX_FRAME as u64 + 1)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || line.last() != Some(&b'\n')
                    || line.len() > MAX_FRAME
                    || tx.send(line).is_err()
                {
                    return;
                }
            }
        })?;
    // Linux counts threads against RLIMIT_NPROC. Start the input thread
    // first, but install limits before receiving or parsing any request.
    #[cfg(unix)]
    limits::install()?;
    let requests = Rc::new(requests);
    let pending = Rc::new(Cell::new(None));
    let mut plugin: Option<Plugin> = None;
    let mut subscriptions = Value::Null;
    let mut budget = TimerBudget::default();
    let mut sequence = 0u64;
    loop {
        let line = if let Some(line) = pending.take() {
            line
        } else if let Some(p) = plugin.as_mut()
            && let Some(due) = p.next_timer()
        {
            let now = Instant::now();
            let (due, left) = budget.schedule(due, now);
            match requests.recv_timeout(due.saturating_duration_since(now)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    if !left.is_zero() {
                        let start = Instant::now();
                        if let Err(error) = p.poll_worker_timer(start, left) {
                            let mut out = io::stdout().lock();
                            let reason: String = error.to_string().chars().take(1024).collect();
                            serde_json::to_writer(&mut out, &json!({"timer_error":reason}))?;
                            writeln!(out)?;
                            out.flush()?;
                        }
                        budget.charge(start);
                    }
                    continue;
                }
            }
        } else {
            let Ok(line) = requests.recv() else {
                return Ok(());
            };
            line
        };
        let args: Vec<Value> = serde_json::from_slice(&line)?;
        sequence += 1;
        if args.first().and_then(Value::as_u64) != Some(sequence) {
            return Err(io::Error::other("unexpected request id"));
        }
        let args = &args[1..];
        let result = (|| -> Result<Option<Value>, Error> {
            match (args, plugin.as_mut()) {
                (
                    [
                        Value::String(cmd),
                        Value::String(source),
                        Value::Array(config),
                    ],
                    None,
                ) if cmd == "load" => {
                    let [settings, Value::Array(grants), Value::String(prelude)] =
                        config.as_slice()
                    else {
                        return Err(Error::Closed);
                    };
                    let mut sandbox = Sandbox::new(Limits::default())?;
                    if !prelude.is_empty() {
                        sandbox = sandbox.with_prelude(&Program::compile(prelude)?);
                    }
                    let calls = Rc::new(Cell::new(0u64));
                    for grant in grants {
                        let calls = calls.clone();
                        let method = grant.as_str().ok_or(Error::Closed)?.to_owned();
                        let requests = requests.clone();
                        let pending = pending.clone();
                        sandbox.register_json(&method.clone(), move |args| {
                            let id = calls.get() + 1;
                            calls.set(id);
                            {
                                let mut out = io::stdout().lock();
                                serde_json::to_writer(
                                    &mut out,
                                    &json!({"call":method,"args":args,"call_id":id}),
                                )
                                .map_err(|_| Error::Closed)?;
                                writeln!(out)
                                    .and_then(|_| out.flush())
                                    .map_err(|_| Error::Closed)?;
                            }
                            let start = Instant::now();
                            loop {
                                let left =
                                    Limits::default().timeout.saturating_sub(start.elapsed());
                                let line = requests.recv_timeout(left).map_err(|e| match e {
                                    RecvTimeoutError::Timeout => Error::Timeout,
                                    RecvTimeoutError::Disconnected => Error::Closed,
                                })?;
                                let reply: Vec<Value> =
                                    serde_json::from_slice(&line).map_err(|_| Error::Closed)?;
                                match reply.as_slice() {
                                    [Value::String(tag), seq, Value::Bool(ok), value]
                                        if tag == "reply" && seq.as_u64() == Some(id) =>
                                    {
                                        return if *ok {
                                            Ok(value.clone())
                                        } else {
                                            Err(Error::Host(
                                                value
                                                    .as_str()
                                                    .unwrap_or("host call failed")
                                                    .to_owned(),
                                            ))
                                        };
                                    }
                                    [Value::Number(_), ..]
                                        if pending.replace(Some(line)).is_none() => {}
                                    _ => {
                                        return Err(Error::Closed);
                                    }
                                }
                            }
                        })?;
                    }
                    let mut loaded = Plugin::load_with_settings(
                        sandbox,
                        &Program::compile(source)?,
                        settings,
                        &json!({}),
                    )?;
                    loaded.call_optional("start", &[])?;
                    plugin = Some(loaded);
                    Ok(None)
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
        let done = result.is_err() || args.len() == 1;
        let mut reply = match result {
            Ok(Some(value)) => json!({"value":value}),
            Ok(None) => json!({}),
            Err(e) => json!({"error":e.to_string()}),
        };
        reply["id"] = json!(sequence);
        if !done && let Some(p) = &plugin {
            let hooks = json!({"before":p.event_names("gatewayBefore").map_err(io::Error::other)?,"after":p.event_names("gateway").map_err(io::Error::other)?});
            if hooks != subscriptions {
                subscriptions = hooks;
                reply["hooks"] = subscriptions.clone();
            }
        }
        let mut output = io::stdout().lock();
        serde_json::to_writer(&mut output, &reply)?;
        writeln!(output)?;
        output.flush()?;
        if done {
            return Ok(());
        }
    }
}
