use crate::{
    Error,
    bytecode::{Function, Op, Source},
};
use indexmap::IndexMap;
use oxc_syntax::operator::{BinaryOperator as B, UnaryOperator as U};

const WINDOW: usize = 8;

#[derive(Default)]
pub(crate) struct Draft {
    pub vars: Vec<usize>,
    pub this: Option<usize>,
    pub params: Vec<usize>,
    pub rest: Option<usize>,
    pub arguments: Option<usize>,
    pub name: Option<usize>,
    pub length: usize,
    pub arrow: bool,
    pub is_async: bool,
    pub code: Vec<Op>,
}

#[derive(Default)]
struct Binding {
    mutable: bool,
    declared: Option<usize>,
    captured: bool,
    register: Option<usize>,
    slot: usize,
}

#[derive(Default)]
struct Scope {
    parent: usize,
    function: usize,
    bindings: IndexMap<usize, Binding>,
    registers: usize,
    slots: usize,
}

struct Cursor {
    scope: usize,
    next: usize,
    unwound: Option<usize>,
}

impl Cursor {
    fn new(root: usize) -> Self {
        Self {
            scope: root,
            next: root + 1,
            unwound: None,
        }
    }

    fn step(&mut self, op: &Op, scopes: &[Scope]) -> usize {
        let unwound = self.unwound.take();
        match op {
            Op::Enter(_) => {
                self.scope = self.next;
                self.next += 1;
            }
            Op::Leave => {
                let left = self.scope;
                self.scope = scopes[left].parent;
                return left;
            }
            Op::Unwind => {
                let left = unwound.unwrap_or(self.scope);
                self.unwound = Some(scopes[left].parent);
                return left;
            }
            Op::EndTry => self.unwound = unwound,
            _ => {}
        }
        self.scope
    }
}

fn find(scopes: &[Scope], mut index: usize, name: usize) -> Option<(usize, usize)> {
    let mut depth = 0;
    while index != 0 {
        let scope = &scopes[index];
        if scope.bindings.contains_key(&name) {
            return Some((index, depth));
        }
        depth += usize::from(scope.slots > 0);
        index = scope.parent;
    }
    None
}

pub(crate) fn resolve(
    drafts: Vec<Draft>,
    switch: Option<usize>,
) -> std::result::Result<Vec<Function>, Error> {
    let mut scopes = vec![Scope::default()];
    let mut roots = vec![0; drafts.len()];
    let mut todo = vec![(0, 0)];
    while let Some((function, parent)) = todo.pop() {
        let draft = &drafts[function];
        if function != 0 {
            let mut bindings = IndexMap::new();
            let fixed = draft
                .this
                .iter()
                .chain(&draft.params)
                .chain(&draft.rest)
                .chain(&draft.arguments);
            for (index, name) in fixed.enumerate() {
                bindings.insert(
                    *name,
                    Binding {
                        mutable: Some(*name) != draft.this,
                        register: Some(index),
                        ..Binding::default()
                    },
                );
            }
            for name in &draft.vars {
                bindings.entry(*name).or_insert(Binding {
                    mutable: true,
                    ..Binding::default()
                });
            }
            roots[function] = scopes.len();
            scopes.push(Scope {
                parent,
                function,
                bindings,
                ..Scope::default()
            });
        }
        let mut cursor = Cursor::new(roots[function]);
        for (pc, op) in draft.code.iter().enumerate() {
            if matches!(op, Op::Enter(_)) {
                scopes.push(Scope {
                    parent: cursor.scope,
                    function,
                    ..Scope::default()
                });
            }
            let scope = cursor.step(op, &scopes);
            match op {
                Op::Declare(name, mutable) if scope != 0 => {
                    scopes[scope].bindings.entry(*name).or_insert(Binding {
                        mutable: *mutable,
                        declared: Some(pc),
                        ..Binding::default()
                    });
                }
                Op::Closure(child) => todo.push((*child, scope)),
                _ => {}
            }
        }
        let mut cursor = Cursor::new(roots[function]);
        for op in &draft.code {
            let scope = cursor.step(op, &scopes);
            if let Op::Load(name) | Op::Store(name) | Op::TypeofName(name) = op
                && let Some((owner, _)) = find(&scopes, scope, *name)
                && scopes[owner].function != function
            {
                scopes[owner].bindings[name].captured = true;
            }
        }
    }

    let mut registers = vec![0; drafts.len()];
    for index in 1..scopes.len() {
        let Scope {
            parent, function, ..
        } = scopes[index];
        let draft = &drafts[function];
        let mut end = if roots[function] == index {
            draft.params.len()
                + usize::from(draft.this.is_some())
                + usize::from(draft.rest.is_some())
                + usize::from(draft.arguments.is_some())
        } else {
            scopes[parent].registers
        };
        let scope = &mut scopes[index];
        let checked = scope.bindings.len() > 1
            && switch.is_some_and(|name| scope.bindings.contains_key(&name));
        for (name, binding) in &mut scope.bindings {
            binding.captured |= checked && Some(*name) != switch;
            if binding.captured {
                binding.slot = scope.slots;
                scope.slots += 1;
            } else if binding.register.is_none() {
                binding.register = Some(end);
                end += 1;
            }
        }
        scope.registers = end;
        registers[function] = end.max(registers[function]);
        if end.max(scope.slots) > u16::MAX as usize {
            return Err(Error::Unsupported("program size".into()));
        }
    }

    Ok(drafts
        .into_iter()
        .enumerate()
        .map(|(function, draft)| Function {
            code: fuse(emit(&draft.code, function, roots[function], &scopes)).into(),
            globals: if function == 0 {
                draft.vars
            } else {
                Vec::new()
            },
            params: draft.params.len(),
            registers: registers[function],
            arrow: draft.arrow,
            bind_this: draft.this.is_some(),
            is_async: draft.is_async,
            rest: draft.rest.is_some(),
            arguments: draft.arguments.is_some(),
            name: draft.name,
            length: draft.length,
        })
        .collect())
}

fn emit(code: &[Op], function: usize, root: usize, scopes: &[Scope]) -> Vec<Op> {
    let mut out = Vec::with_capacity(code.len());
    if scopes[root].slots > 0 {
        out.push(Op::Enter(scopes[root].slots));
        for binding in scopes[root].bindings.values().filter(|b| b.captured) {
            if let Some(register) = binding.register {
                out.extend([Op::LoadLocal(register), Op::InitScope(binding.slot)]);
            } else if binding.declared.is_none() {
                out.extend([Op::Undefined, Op::InitScope(binding.slot)]);
            }
        }
    }
    let mut starts = Vec::with_capacity(code.len() + 1);
    let mut cursor = Cursor::new(root);
    for (pc, op) in code.iter().enumerate() {
        starts.push(out.len());
        let scope = cursor.step(op, scopes);
        let slots = scopes[scope].slots;
        match op {
            Op::Enter(_) | Op::Leave | Op::Unwind | Op::Copy if slots == 0 => {}
            Op::Enter(_) => out.push(Op::Enter(slots)),
            Op::Unwind => out.push(Op::Leave),
            Op::Declare(name, _) if scope != 0 => {
                let binding = &scopes[scope].bindings[name];
                out.push(match binding.register {
                    Some(register) if !binding.captured => Op::InitLocal(register),
                    _ => Op::InitScope(binding.slot),
                });
            }
            Op::Load(name) | Op::Store(name) | Op::TypeofName(name) => {
                let Some((owner, depth)) = find(scopes, scope, *name) else {
                    out.push(op.clone());
                    continue;
                };
                let binding = &scopes[owner].bindings[name];
                let early = scopes[owner].function == function
                    && binding.declared.is_some_and(|declared| pc < declared);
                let (depth, slot, key) = (depth as u16, binding.slot as u16, *name as u32);
                out.push(match (op, binding.register) {
                    _ if early => Op::Undeclared(*name),
                    (Op::Store(_), _) if !binding.mutable => Op::Constant(*name),
                    (Op::Store(_), Some(register)) if !binding.captured => Op::StoreLocal(register),
                    (Op::Store(_), _) => Op::StoreScope(depth, slot, key),
                    (Op::TypeofName(_), Some(register)) if !binding.captured => {
                        Op::TypeofLocal(register)
                    }
                    (_, Some(register)) if !binding.captured => Op::LoadLocal(register),
                    _ => Op::LoadScope(depth, slot, key),
                });
                if binding.captured && matches!(op, Op::TypeofName(_)) {
                    out.push(Op::Unary(U::Typeof));
                }
            }
            _ => out.push(op.clone()),
        }
    }
    starts.push(out.len());
    retarget(&mut out, &starts);
    out
}

fn retarget(code: &mut [Op], starts: &[usize]) {
    for op in code {
        match op {
            Op::Next(to)
            | Op::NextKey(to)
            | Op::Try(to)
            | Op::Jump(to)
            | Op::JumpFalse(to)
            | Op::JumpTrue(to)
            | Op::ShortCircuit(_, to) => *to = starts[*to],
            Op::Branch(_, _, _, _, to) | Op::BranchLocal(_, _, to) => {
                *to = starts[*to as usize] as u32
            }
            _ => {}
        }
    }
}

fn source(op: Option<&Op>) -> Source {
    match op {
        Some(Op::LoadLocal(slot)) => Source::Local(*slot as u16),
        Some(Op::Number(n)) if f64::from(*n as i16).to_bits() == n.to_bits() => {
            Source::Integer(*n as i16)
        }
        _ => Source::Stack,
    }
}

fn fuse(code: Vec<Op>) -> Vec<Op> {
    let mut targets = vec![false; code.len() + 1];
    for op in &code {
        if let Op::Next(to)
        | Op::NextKey(to)
        | Op::Try(to)
        | Op::Jump(to)
        | Op::JumpFalse(to)
        | Op::JumpTrue(to)
        | Op::ShortCircuit(_, to) = op
        {
            targets[*to] = true;
        }
    }
    let mut out = Vec::with_capacity(code.len());
    let mut starts = vec![0; code.len() + 1];
    let mut previous = 0;
    let mut pc = 0;
    while pc < code.len() {
        starts[pc] = out.len();
        let len = WINDOW.min(code.len() - pc);
        let len = (1..len).find(|i| targets[pc + i]).unwrap_or(len);
        let window = &code[pc..pc + len];
        let operator = window
            .iter()
            .take(3)
            .position(|op| matches!(op, Op::Binary(op) if !matches!(op, B::In | B::Instanceof)));
        let (mut op, used) = match window {
            [
                Op::LoadScope(depth, slot, key),
                Op::Unary(U::UnaryPlus),
                Op::Dup(0),
                Op::Number(1.0),
                Op::Binary(operator @ (B::Addition | B::Subtraction)),
                Op::StoreScope(to_depth, to_slot, _),
                Op::Pop,
                Op::Pop,
            ] if (depth, slot) == (to_depth, to_slot) => (
                Op::IncrementScope(*depth, *slot, *key, *operator == B::Addition),
                8,
            ),
            [
                Op::LoadLocal(from),
                Op::Unary(U::UnaryPlus),
                Op::Dup(0),
                Op::Number(1.0),
                Op::Binary(operator @ (B::Addition | B::Subtraction)),
                Op::StoreLocal(to),
                Op::Pop,
                Op::Pop,
            ] if from == to => (Op::Increment(*to, *operator == B::Addition), 8),
            [
                Op::LoadLocal(from),
                Op::Unary(U::UnaryPlus),
                Op::Number(1.0),
                Op::Binary(operator @ (B::Addition | B::Subtraction)),
                Op::StoreLocal(to),
                Op::Pop,
                ..,
            ] if from == to => (Op::Increment(*to, *operator == B::Addition), 6),
            _ if let Some(at) = operator
                && let Op::Binary(operator) = window[at]
                && window[..at]
                    .iter()
                    .all(|op| !matches!(source(Some(op)), Source::Stack)) =>
            {
                let left = source(at.checked_sub(2).map(|i| &window[i]));
                let right = source(at.checked_sub(1).map(|i| &window[i]));
                match &window[at + 1..] {
                    [Op::JumpFalse(to), ..] => {
                        (Op::Branch(operator, left, right, false, *to as u32), at + 2)
                    }
                    [Op::JumpTrue(to), ..] => {
                        (Op::Branch(operator, left, right, true, *to as u32), at + 2)
                    }
                    [Op::StoreLocal(slot), Op::Pop, ..] => (
                        Op::Compute(operator, left, right, Some(*slot as u16)),
                        at + 3,
                    ),
                    [Op::InitLocal(slot), ..] => (
                        Op::Compute(operator, left, right, Some(*slot as u16)),
                        at + 2,
                    ),
                    _ => (Op::Compute(operator, left, right, None), at + 1),
                }
            }
            [Op::StoreLocal(slot), Op::Pop, ..] => (Op::InitLocal(*slot), 2),
            [Op::LoadLocal(slot), Op::GetNamed(key), ..] => {
                (Op::GetLocal(*slot as u16, *key as u32), 2)
            }
            [Op::LoadLocal(array), Op::LoadLocal(index), Op::Get, ..] => {
                (Op::GetElement(*array as u16, *index as u16), 3)
            }
            [Op::LoadLocal(slot), Op::JumpFalse(to), ..] => {
                (Op::BranchLocal(*slot as u16, false, *to as u32), 2)
            }
            [Op::LoadLocal(slot), Op::JumpTrue(to), ..] => {
                (Op::BranchLocal(*slot as u16, true, *to as u32), 2)
            }
            [Op::Unary(U::LogicalNot), Op::JumpFalse(to), ..] => (Op::JumpTrue(*to), 2),
            [Op::Unary(U::LogicalNot), Op::JumpTrue(to), ..] => (Op::JumpFalse(*to), 2),
            _ => (window[0].clone(), 1),
        };
        if let Op::Compute(_, left @ Source::Stack, Source::Stack, _)
        | Op::Branch(_, left @ Source::Stack, Source::Stack, ..) = &mut op
            && let [
                ..,
                Op::LoadLocal(slot),
                Op::GetLocal(..) | Op::GetElement(..),
            ] = out[..]
            && !targets[previous]
            && !targets[pc]
        {
            *left = Source::Local(slot as u16);
            out.remove(out.len() - 2);
        }
        out.push(op);
        previous = pc;
        pc += used;
    }
    starts[code.len()] = out.len();
    retarget(&mut out, &starts);
    out
}
