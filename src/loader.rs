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

impl Backend {
    fn stop(self, timeout: Duration) -> Result<Value, Error> {
        let start = Instant::now();
        if timeout.is_zero() {
            return Err(Error::Timeout);
        }
        let settings = match self {
            Self::Local(mut plugin) => {
                plugin
                    .sandbox
                    .call(timeout, plugin.receiver.clone(), "stop", &[])?;
                plugin.settings()?
            }
            Self::Worker(worker) => worker.stop(timeout)?,
        };
        if start.elapsed() >= timeout {
            return Err(Error::Timeout);
        }
        Ok(settings)
    }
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
        let start = Instant::now();
        let backend = self
            .running
            .shift_remove(name)
            .ok_or_else(|| Error::Host(format!("{name} is not running")))?;
        backend.stop(
            crate::Limits::default()
                .timeout
                .saturating_sub(start.elapsed()),
        )
    }

    /// Remove all plugins under one deadline, returning successful settings
    /// snapshots. Skipped stop hooks are reported as timeouts.
    pub fn stop_all(
        &mut self,
        timeout: Duration,
        mut on_error: impl FnMut(&str, Error),
    ) -> IndexMap<String, Value> {
        let start = Instant::now();
        let mut settings = IndexMap::new();
        for (name, backend) in std::mem::take(&mut self.running) {
            match backend.stop(timeout.saturating_sub(start.elapsed())) {
                Ok(value) => {
                    settings.insert(name, value);
                }
                Err(error) => on_error(&name, error),
            }
        }
        settings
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
            let current = match &verdict {
                Verdict::Pass => data,
                Verdict::Replace(value) => value,
                Verdict::Drop => return true,
            };
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                on_error(name, Error::Timeout);
                return true;
            }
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
        self.after_with_timeout(event, data, crate::Limits::default().timeout, &mut on_error)
    }

    pub fn after_with_timeout(
        &mut self,
        event: &str,
        data: &Value,
        timeout: Duration,
        mut on_error: impl FnMut(&str, Error),
    ) {
        let start = Instant::now();
        self.running.retain(|name, plugin| {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                on_error(name, Error::Timeout);
                return true;
            }
            let result = match plugin {
                Backend::Local(plugin) => plugin
                    .sandbox
                    .dispatch(&plugin.receiver, "gateway", event, data, remaining)
                    .map(|_| ()),
                Backend::Worker(worker) => worker.after(event, data, remaining),
            };
            if let Err(error) = result {
                on_error(name, error);
                return false;
            }
            true
        });
    }
}
