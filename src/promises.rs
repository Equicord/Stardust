use super::{Error, Heap, Kind, Value};
use std::{collections::HashMap, ops::Range};

const MAX_REJECTIONS: usize = 64;
const MAX_REASON_BYTES: usize = 1024;
const MAX_PROXY_DEPTH: usize = 64;

pub(super) fn is_promise(
    heap: &mut Heap,
    _: &Value,
    args: &[Value],
    _: &mut Range<u64>,
) -> Result<Value, Error> {
    Ok(Value::Bool(matches!(
        args.first(),
        Some(Value::Ref(id)) if matches!(heap.node(*id)?.kind, Kind::Promise(_) | Kind::Pending(_))
    )))
}

impl Heap {
    pub(super) fn maybe_thenable(&self, mut id: usize) -> Result<bool, Error> {
        for _ in 0..MAX_PROXY_DEPTH {
            let node = self.node(id)?;
            match &node.kind {
                Kind::Promise(_) | Kind::Pending(_) => return Ok(false),
                Kind::Object => return Ok(node.fields.contains("then")),
                Kind::Proxy(target, traps) => {
                    if self.inherited(*traps, "get")? != Value::Undefined {
                        return Ok(true);
                    }
                    id = *target;
                }
                _ => return Ok(self.inherited(id, "then")? != Value::Undefined),
            }
        }
        Err(Error::Script("proxy chain is too long".into()))
    }

    pub(super) fn record_rejections(
        &self,
        rejected: &mut HashMap<usize, u64>,
        out: &mut Vec<String>,
    ) -> Result<(), Error> {
        if rejected.is_empty() {
            return Ok(());
        }
        let mut items: Vec<(u64, usize)> = rejected.drain().map(|(id, seq)| (seq, id)).collect();
        items.sort_unstable_by_key(|(seq, _)| *seq);
        for (_, id) in items {
            if out.len() >= MAX_REJECTIONS {
                break;
            }
            if let Kind::Promise(Err(reason)) = &self.node(id)?.kind {
                let text = self.thrown_text(reason, "unknown error");
                let mut reason = text.as_str();
                if reason.len() > MAX_REASON_BYTES {
                    let mut end = MAX_REASON_BYTES;
                    while !reason.is_char_boundary(end) {
                        end -= 1;
                    }
                    reason = &reason[..end];
                }
                out.push(reason.to_owned());
            }
        }
        Ok(())
    }
}
