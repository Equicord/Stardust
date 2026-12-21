use super::{Error, Heap, Kind, Sandbox, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const MAX_TIMERS: usize = 1024;
const MAX_BATCH: usize = 64;

struct Timer {
    nesting: u8,
    due: Instant,
    period: Option<Duration>,
    callback: usize,
    args: usize,
}

#[derive(Default)]
pub(super) struct Timers {
    entries: BTreeMap<u32, Timer>,
    next_id: u32,
    now: Option<Instant>,
    nesting: u8,
}

impl Timers {
    pub(super) fn trace(&self, roots: &mut Vec<usize>) -> usize {
        for timer in self.entries.values() {
            roots.extend([timer.callback, timer.args]);
        }
        self.entries.len() * 128
    }
}

impl Heap {
    pub(super) fn timer(&mut self, repeat: Option<bool>, args: &[Value]) -> Result<Value, Error> {
        let Some(repeat) = repeat else {
            if let Some(Value::Number(id)) = args.first()
                && id.fract() == 0.0
                && *id > 0.0
                && *id <= u32::MAX as f64
            {
                self.timers.entries.remove(&(*id as u32));
            }
            return Ok(Value::Undefined);
        };
        let Some(Value::Ref(callback)) = args.first() else {
            return Err(Error::Script("expected a timer callback".into()));
        };
        if self.type_of(&args[0])? != Value::String("function".into()) {
            return Err(Error::Script("expected a timer callback".into()));
        }
        if self.timers.entries.len() >= MAX_TIMERS {
            return Err(Error::Script("timer limit exceeded".into()));
        }
        let minimum = if repeat {
            10.
        } else if self.timers.nesting >= 5 {
            4.
        } else {
            0.
        };
        let delay = args
            .get(1)
            .unwrap_or(&Value::Undefined)
            .number()?
            .max(minimum)
            .min(i32::MAX as f64);
        let delay = Duration::from_millis(delay as u64);
        let due = self
            .timers
            .now
            .unwrap_or_else(Instant::now)
            .checked_add(delay)
            .ok_or(Error::InvalidLimits)?;
        self.charge(128)?;
        let array = self.alloc(Kind::Array)?;
        let extra = args.get(2..).unwrap_or_default();
        self.put(array, "length", Value::Number(extra.len() as f64), false)?;
        for (i, v) in extra.iter().enumerate() {
            self.put(array, &i.to_string(), v.clone(), true)?
        }
        let id = self
            .timers
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error::Script("timer IDs exhausted".into()))?;
        self.timers.next_id = id;
        self.timers.entries.insert(
            id,
            Timer {
                nesting: self.timers.nesting.saturating_add(1),
                due,
                period: repeat.then_some(delay),
                callback: *callback,
                args: array,
            },
        );
        Ok(Value::Number(id as f64))
    }
}

impl Sandbox {
    pub fn next_timer(&self) -> Option<Instant> {
        if self.closed {
            return None;
        }
        self.heap.timers.entries.values().map(|t| t.due).min()
    }

    pub fn poll_timers(&mut self, now: Instant, timeout: Duration) -> Result<usize, Error> {
        self.poll_batch(now, timeout, MAX_BATCH)
    }

    fn poll_batch(
        &mut self,
        now: Instant,
        timeout: Duration,
        batch: usize,
    ) -> Result<usize, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let start = Instant::now();
        let timeout = timeout.min(self.limits.timeout);
        let mut due: Vec<_> = self
            .heap
            .timers
            .entries
            .iter()
            .filter(|(_, t)| t.due <= now)
            .map(|(id, t)| (t.due, *id))
            .collect();
        if due.is_empty() {
            return Ok(0);
        }
        due.sort_unstable();
        let Value::Ref(run) = self.heap.get(&Value::Ref(0), "fireTimer")? else {
            return Err(Error::InvalidBytecode);
        };
        let mut count = 0;
        for (_, id) in due.into_iter().take(batch) {
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            let Some(timer) = self.heap.timers.entries.get_mut(&id) else {
                continue;
            };
            let args = [Value::Ref(timer.callback), Value::Ref(timer.args)];
            let nesting = timer.nesting;
            if let Some(period) = timer.period {
                timer.due = now.checked_add(period).ok_or(Error::InvalidLimits)?;
            } else {
                self.heap.timers.entries.remove(&id);
            }
            self.closed = true;
            let frame = self.frame(run, Value::Undefined, &args, 0)?;
            self.closed = false;
            self.heap.timers.now = Some(now);
            self.heap.timers.nesting = nesting;
            let result = self.run(frame, timeout.saturating_sub(start.elapsed()));
            self.heap.timers.now = None;
            self.heap.timers.nesting = 0;
            result?;
            count += 1;
        }
        Ok(count)
    }
}

impl crate::Plugin {
    /// Run at most one callback so the worker can service IPC between timers.
    #[doc(hidden)]
    pub fn poll_worker_timer(&mut self, now: Instant, timeout: Duration) -> Result<usize, Error> {
        let vm = &mut self.sandbox;
        let result = vm.poll_batch(now, timeout, 1);
        // The failed job and its ready queue are gone. Revalidate live roots
        // and restore heap accounting before accepting another turn.
        if matches!(
            result,
            Err(Error::Script(_)
                | Error::Host(_)
                | Error::InstructionLimit
                | Error::Timeout
                | Error::StackLimit
                | Error::HeapLimit)
        ) {
            vm.heap
                .collect(vm.plugin, &Value::Undefined, vm.limits.heap_bytes)?;
            vm.closed = false;
        }
        result
    }
}
