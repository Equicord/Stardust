use super::{Error, Frame, Heap, Kind, Value, payload};
use std::collections::{HashSet, VecDeque};

pub(super) type Handler = (usize, usize, usize, usize);

pub(super) struct Job {
    pub frame: Frame,
    pub stack: Vec<Value>,
    pub handlers: Vec<Handler>,
    pub awaited: Value,
}

#[derive(Default)]
pub(super) struct Queue {
    pub ready: VecDeque<Job>,
    pub rejected: HashSet<usize>,
}

impl Queue {
    pub fn suspend(&mut self, heap: &mut Heap, job: Job) -> Result<(), Error> {
        heap.charge(
            size_of::<Job>()
                + job.stack.len() * size_of::<Value>()
                + job.handlers.len() * size_of::<Handler>(),
        )?;
        if let Value::Ref(id) = job.awaited {
            self.rejected.remove(&id);
            if let Kind::Pending(waiting) =
                &mut heap.nodes[id].as_mut().ok_or(Error::InvalidBytecode)?.kind
            {
                waiting.push(job);
                return Ok(());
            }
        }
        self.ready.push_back(job);
        Ok(())
    }

    pub fn settle(
        &mut self,
        heap: &mut Heap,
        id: usize,
        result: Result<Value, Value>,
    ) -> Result<Value, Error> {
        heap.charge(payload(result.as_ref().unwrap_or_else(|v| v)))?;
        let node = heap.nodes[id].as_mut().ok_or(Error::InvalidBytecode)?;
        let Kind::Pending(waiting) = &mut node.kind else {
            return Err(Error::InvalidBytecode);
        };
        if result.is_err() && waiting.is_empty() {
            self.rejected.insert(id);
        }
        self.ready.extend(std::mem::take(waiting));
        node.kind = Kind::Promise(result);
        Ok(Value::Ref(id))
    }
}
