use crate::{Error, Plugin, worker::Worker};
use indexmap::IndexMap;
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Pass,
    Drop,
    Replace(Value),
}

enum Backend {
    Local(Plugin),
    Worker(Worker),
}

#[derive(Default)]
pub struct Loader {
    running: IndexMap<String, Backend>,
}

impl Loader {
    pub fn start(&mut self, name: &str, mut plugin: Plugin) -> Result<(), Error> {
        if self.running.contains_key(name) {
            return Err(Error::Host(format!("{name} is already running")));
        }
        plugin.call_optional("start", &[])?;
        self.running.insert(name.to_owned(), Backend::Local(plugin));
        Ok(())
    }

    pub fn attach(&mut self, name: &str, worker: Worker) -> Result<(), Error> {
        if self.running.contains_key(name) {
            return Err(Error::Host(format!("{name} is already running")));
        }
        self.running
            .insert(name.to_owned(), Backend::Worker(worker));
        Ok(())
    }

    pub fn stop(&mut self, name: &str) -> Result<Value, Error> {
        match self.running.shift_remove(name) {
            Some(Backend::Local(mut plugin)) => {
                plugin.call_optional("stop", &[])?;
                plugin.settings()
            }
            Some(Backend::Worker(worker)) => worker.stop(crate::Limits::default().timeout),
            None => Err(Error::Host(format!("{name} is not running"))),
        }
    }

    pub fn next_timer(&self) -> Option<Instant> {
        self.running
            .values()
            .filter_map(|backend| match backend {
                Backend::Local(plugin) => plugin.next_timer(),
                Backend::Worker(_) => None,
            })
            .min()
    }

    pub fn poll_timers(
        &mut self,
        now: Instant,
        timeout: Duration,
        mut on_error: impl FnMut(&str, Error),
    ) -> usize {
        let start = Instant::now();
        let mut fired = 0;
        self.running.retain(|name, backend| {
            let Backend::Local(plugin) = backend else {
                return true;
            };
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() || plugin.next_timer().is_none_or(|due| due > now) {
                return true;
            }
            match plugin.poll_timers(now, remaining) {
                Ok(n) => {
                    fired += n;
                    true
                }
                Err(err) => {
                    on_error(name, err);
                    false
                }
            }
        });
        fired
    }

    pub fn before(
        &mut self,
        event: &str,
        data: &Value,
        timeout: Duration,
        mut on_error: impl FnMut(&str, Error),
    ) -> Verdict {
        let start = Instant::now();
        let mut verdict = Verdict::Pass;
        self.running.retain(|name, plugin| {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return true;
            }
            let current = match &verdict {
                Verdict::Pass => data,
                Verdict::Replace(value) => value,
                Verdict::Drop => return true,
            };
            let result = match plugin {
                Backend::Local(plugin) => plugin.before(event, current, remaining),
                Backend::Worker(worker) => worker.before(event, current, remaining),
            };
            match result {
                Ok(None) => {}
                Ok(Some(Value::Bool(false))) => verdict = Verdict::Drop,
                Ok(Some(value)) => verdict = Verdict::Replace(value),
                Err(error) => {
                    on_error(name, error);
                    return false;
                }
            }
            true
        });
        verdict
    }

    pub fn after(&mut self, event: &str, data: &Value, mut on_error: impl FnMut(&str, Error)) {
        self.running.retain(|name, plugin| {
            let result = match plugin {
                Backend::Local(plugin) => plugin.after(event, data),
                Backend::Worker(worker) => {
                    worker.after(event, data, crate::Limits::default().timeout)
                }
            };
            if let Err(error) = result {
                on_error(name, error);
                return false;
            }
            true
        });
    }
}
