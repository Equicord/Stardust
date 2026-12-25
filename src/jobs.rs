use super::{Error, Frame, Heap, Kind, Value, payload};
use std::collections::{HashMap, VecDeque};

pub(super) type Handler = (usize, usize, usize, usize);

#[derive(Clone)]
pub(super) struct Job {
    pub frame: Frame,
    pub stack: Vec<Value>,
    pub handlers: Vec<Handler>,
    pub awaited: Value,
}

#[derive(Default)]
pub(super) struct Queue {
    pub ready: VecDeque<Job>,
    pub rejected: HashMap<usize, u64>,
    next_rejection: u64,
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
            if let Kind::Pending(waiting) = &mut heap.node_mut(id)?.kind {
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
        let waiting_empty = {
            let node = heap.node(id)?;
            let Kind::Pending(waiting) = &node.kind else {
                return Err(Error::InvalidBytecode);
            };
            waiting.is_empty()
        };
        if result.is_err() && waiting_empty {
            heap.charge(size_of::<(usize, u64)>() + 16)?;
            self.rejected.insert(id, self.next_rejection);
            self.next_rejection += 1;
        }
        let node = heap.node_mut(id)?;
        let Kind::Pending(waiting) = &mut node.kind else {
            return Err(Error::InvalidBytecode);
        };
        self.ready.extend(std::mem::take(waiting));
        node.kind = Kind::Promise(result);
        Ok(Value::Ref(id))
    }
}
