use super::{Error, Heap, Kind, Sandbox, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const MAX_TIMERS: usize = 1024;
const MAX_BATCH: usize = 64;

#[derive(Clone)]
struct Timer {
    due: Instant,
    period: Option<Duration>,
    callback: usize,
    args: usize,
}

#[derive(Clone, Default)]
pub(super) struct Timers {
    entries: BTreeMap<u32, Timer>,
    next_id: u32,
    now: Option<Instant>,
}

impl Timers {
    pub(super) fn next(&self) -> Option<(Instant, u32)> {
        self.entries
            .iter()
            .map(|(&id, timer)| (timer.due, id))
            .min()
    }

    pub(super) fn take(&mut self, id: u32, now: Instant) -> Result<Option<[Value; 2]>, Error> {
        let Some(timer) = self.entries.get_mut(&id) else {
            return Ok(None);
        };
        let args = [Value::Ref(timer.callback), Value::Ref(timer.args)];
        if let Some(period) = timer.period {
            timer.due = now.checked_add(period).ok_or(Error::InvalidLimits)?;
        } else {
            self.entries.remove(&id);
        }
        Ok(Some(args))
    }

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
        let delay = args
            .get(1)
            .unwrap_or(&Value::Undefined)
            .number()?
            .max(if repeat { 10. } else { 0. })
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
        self.heap.timers.next().map(|(due, _)| due)
    }

    pub fn poll_timers(&mut self, now: Instant, timeout: Duration) -> Result<usize, Error> {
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
        let mut fuel = 0..self.limits.instructions;
        let mut count = 0;
        for (_, id) in due.into_iter().take(MAX_BATCH) {
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            let Some(args) = self.heap.timers.take(id, now)? else {
                continue;
            };
            self.closed = true;
            let frame = self.frame(run, Value::Undefined, &args, 0)?;
            self.closed = false;
            self.heap.timers.now = Some(now);
            let result = self.run_with_fuel(
                frame,
                timeout.saturating_sub(start.elapsed()),
                &mut fuel,
                false,
            );
            self.heap.timers.now = None;
            result?;
            count += 1;
        }
        Ok(count)
    }
}
