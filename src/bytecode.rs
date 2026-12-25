use crate::text::Str;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

#[derive(Debug)]
pub(crate) struct Bytecode {
    pub functions: Box<[Function]>,
    pub strings: Box<[Str]>,
    pub objects: Box<[Box<[usize]>]>,
}

impl Bytecode {
    #[allow(dead_code)]
    pub fn seal(&mut self) {
        for function in &mut self.functions {
            for op in function.code.to_mut() {
                if let Op::Load(name) = *op {
                    *op = Op::Builtin(name);
                }
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Function {
    pub globals: Vec<usize>,
    pub params: usize,
    pub registers: usize,
    pub arrow: bool,
    pub bind_this: bool,
    pub is_async: bool,
    pub rest: bool,
    pub arguments: bool,
    pub name: Option<usize>,
    pub length: usize,
    pub code: std::borrow::Cow<'static, [Op]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Source {
    Stack,
    Local(u16),
    Integer(i16),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Loop {
    Every,
    Filter,
    Find,
    FindIndex,
    FindLast,
    ForEach,
    Map,
    Reduce,
    Some,
    Sort,
}

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(usize),
    Pop,
    Dup(usize),
    Dup2,
    SaveOld,
    DropReference,
    Await,
    PrepareMethod,
    PrepareNamed(usize),
    Invoke(usize),
    CallSpread(bool),
    KeepKey,
    ObjectRest(usize),
    ArrayRest,
    SpreadObject,
    SpreadArray,
    Append,
    ArrayHole,
    BigInt(Box<i128>),
    Load(usize),
    Builtin(usize),
    LoadLocal(usize),
    LoadScope(u16, u16, u32),
    StoreLocal(usize),
    StoreScope(u16, u16, u32),
    InitLocal(usize),
    InitScope(usize),
    TypeofLocal(usize),
    TypeofName(usize),
    Declare(usize, bool),
    Store(usize),
    Undeclared(usize),
    Constant(usize),
    Enter(usize),
    Leave,
    Unwind,
    Copy,
    Binary(BinaryOperator),
    Compute(BinaryOperator, Source, Source, Option<u16>),
    Branch(BinaryOperator, Source, Source, bool, u32),
    BranchLocal(u16, bool, u32),
    Increment(usize, bool),
    IncrementScope(u16, u16, u32, bool),
    Unary(UnaryOperator),
    Keys,
    Iterate,
    Next(usize),
    NextKey(usize),
    Jump(usize),
    JumpFalse(usize),
    JumpTrue(usize),
    ShortCircuit(LogicalOperator, usize),
    Closure(usize),
    Heritage,
    Class(bool),
    Construct,
    FinishNew,
    Call(usize),
    Step(Loop),
    Object(usize),
    Array(usize),
    Get,
    GetNamed(usize),
    GetLocal(u16, u32),
    GetElement(u16, u16),
    Set,
    Define(bool),
    Getter(bool),
    Setter(bool),
    Delete,
    Return,
    Try(usize),
    EndTry,
    Throw,
}
