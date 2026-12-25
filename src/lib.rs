#![forbid(unsafe_code)]

mod bytecode;
mod compiler;
pub mod files;
pub mod loader;
mod resolve;
mod storage;
mod text;
mod value;
mod vm;
pub mod worker;

pub use storage::Storage;
pub use text::Str;
pub use value::Value;
pub use vm::Sandbox;

use bytecode::{Function, Op};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

mod cache {
    use crate::bytecode::{Bytecode, Function, Op, Source};
    use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

    fn names(input: &[&str]) -> Box<[crate::Str]> {
        input.iter().map(|s| crate::Str::from(*s)).collect()
    }

    include!(concat!(env!("OUT_DIR"), "/compiled.rs"));

    #[test]
    fn embedded_programs_match_the_compiler() {
        let builtins = concat!(
            include_str!("builtins.js"),
            "\n",
            include_str!("objects.js"),
            "\n",
            include_str!("intl.js")
        );
        let mut sources = vec![builtins.to_owned()];
        if let Some(paths) = option_env!("STARDUST_PRECOMPILE").filter(|s| !s.is_empty()) {
            sources
                .extend(std::env::split_paths(paths).map(|p| std::fs::read_to_string(p).unwrap()));
        }
        for (index, source) in sources.into_iter().enumerate() {
            let cached = precompiled(&source).unwrap();
            let mut compiled = crate::compiler::compile(&source, usize::MAX).unwrap();
            if index == 0 {
                compiled.seal();
            }
            assert_eq!(format!("{cached:?}"), format!("{compiled:?}"));
        }
        assert!(precompiled(&format!("{builtins}\n")).is_none());
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub heap_bytes: usize,
    pub stack_bytes: usize,
    pub instructions: u64,
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            heap_bytes: 32 << 20,
            stack_bytes: 512 << 10,
            instructions: 1_000_000,
            timeout: Duration::from_secs(2),
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid runtime limits")]
    InvalidLimits,
    #[error("JavaScript deadline exceeded")]
    Timeout,
    #[error("instruction limit exceeded")]
    InstructionLimit,
    #[error("heap limit exceeded")]
    HeapLimit,
    #[error("stack limit exceeded")]
    StackLimit,
    #[error("plugin did not call definePlugin")]
    MissingPlugin,
    #[error("sandbox closed")]
    Closed,
    #[error("syntax error: {0}")]
    Syntax(String),
    #[error("unsupported JavaScript: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Script(String),
    #[error("{0}")]
    Host(String),
    #[error("invalid bytecode")]
    InvalidBytecode,
}

#[derive(Clone, Debug)]
pub struct Program(Rc<bytecode::Bytecode>, usize);

impl Program {
    pub fn compile(source: &str) -> Result<Self, Error> {
        Self::compile_with_stack(source, usize::MAX)
    }

    pub fn compile_with_stack(source: &str, max_stack: usize) -> Result<Self, Error> {
        if source.len() > 1024 * 1024 {
            return Err(Error::HeapLimit);
        }
        let code = match cache::precompiled(source) {
            Some(code) => code,
            None => compiler::compile(source, max_stack)?,
        };
        let functions = &code.functions;
        let mut bytes = functions.len() * size_of::<Function>();
        bytes += size_of::<bytecode::Bytecode>();
        bytes += code
            .strings
            .iter()
            .map(|s| size_of::<Str>() + Str::OVERHEAD + s.len())
            .sum::<usize>();
        bytes += code
            .objects
            .iter()
            .map(|keys| size_of::<Box<[usize]>>() + size_of_val(&**keys))
            .sum::<usize>();
        for function in functions {
            let instructions = match &function.code {
                std::borrow::Cow::Borrowed(code) => code.len(),
                std::borrow::Cow::Owned(code) => code.capacity(),
            };
            bytes +=
                instructions * size_of::<Op>() + function.globals.capacity() * size_of::<usize>();
            for op in function.code.iter() {
                if matches!(op, Op::BigInt(_)) {
                    bytes += size_of::<i128>();
                }
            }
        }
        Ok(Self(code.into(), bytes))
    }
}

pub struct Plugin {
    sandbox: Sandbox,
    receiver: Value,
}

impl Plugin {
    pub fn load(sandbox: Sandbox, bundle: &Program) -> Result<Self, Error> {
        Self::load_with_settings(
            sandbox,
            bundle,
            &serde_json::json!({}),
            &serde_json::json!({}),
        )
    }

    pub fn load_with_settings(
        mut sandbox: Sandbox,
        bundle: &Program,
        current: &serde_json::Value,
        legacy: &serde_json::Value,
    ) -> Result<Self, Error> {
        if !current.is_object() || !legacy.is_object() {
            return Err(Error::Host("settings must be objects".into()));
        }
        let receiver = sandbox.load_plugin(bundle, current, legacy)?;
        Ok(Self { sandbox, receiver })
    }

    pub fn settings(&self) -> Result<serde_json::Value, Error> {
        self.sandbox.settings("current")
    }

    pub fn settings_defaults(&self) -> Result<serde_json::Value, Error> {
        self.sandbox.settings("defaults")
    }

    pub fn next_timer(&self) -> Option<Instant> {
        self.sandbox.next_timer()
    }

    pub fn take_unhandled_rejections(&mut self) -> Vec<String> {
        self.sandbox.take_unhandled_rejections()
    }

    pub fn event_names(&self, group: &str) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        self.refresh_event_names(group, &mut names)?;
        Ok(names)
    }

    pub fn refresh_event_names(&self, group: &str, names: &mut Vec<String>) -> Result<bool, Error> {
        self.sandbox
            .refresh_event_names(&self.receiver, group, names)
    }

    pub fn poll_timers(&mut self, now: Instant, timeout: Duration) -> Result<usize, Error> {
        self.sandbox.poll_timers(now, timeout)
    }

    pub fn before(
        &mut self,
        event: &str,
        data: &serde_json::Value,
        timeout: Duration,
    ) -> Result<Option<serde_json::Value>, Error> {
        self.sandbox
            .dispatch(&self.receiver, "gatewayBefore", event, data, timeout)
    }

    pub fn after(&mut self, event: &str, data: &serde_json::Value) -> Result<(), Error> {
        self.sandbox.dispatch(
            &self.receiver,
            "gateway",
            event,
            data,
            self.sandbox.limits.timeout,
        )?;
        Ok(())
    }

    pub fn call(&mut self, method: &str, args: &[Value]) -> Result<Value, Error> {
        self.call_with_timeout(self.sandbox.limits.timeout, method, args)
    }

    pub fn call_optional(&mut self, method: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        self.sandbox.call(
            self.sandbox.limits.timeout,
            self.receiver.clone(),
            method,
            args,
        )
    }

    pub fn call_with_timeout(
        &mut self,
        timeout: Duration,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        self.sandbox
            .call(timeout, self.receiver.clone(), method, args)?
            .ok_or_else(|| Error::Script(format!("missing method {method}")))
    }
}
