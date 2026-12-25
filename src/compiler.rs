use crate::text::Str;
use crate::{
    Error,
    bytecode::{Bytecode, Function, Op},
    resolve::{Draft, resolve},
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Expression as E, Statement as S};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::SourceType;
use oxc_syntax::operator::{
    BinaryOperator as B, LogicalOperator as L, UnaryOperator as U, UpdateOperator,
};
use std::collections::{BTreeSet, HashMap};

type Result<T> = std::result::Result<T, Error>;

fn unsupported(feature: &str) -> Error {
    Error::Unsupported(feature.into())
}

pub(crate) fn compile(source: &str, max_stack: usize) -> Result<Bytecode> {
    // Oxc recurses without a limit and needs up to 5 KiB of stack per source byte.
    let stack = source
        .len()
        .saturating_mul(16 << 10)
        .saturating_add(4 << 20)
        .min(max_stack);
    let (functions, strings, objects) = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn_scoped(scope, || compile_source(source))
            .map_err(|_| unsupported("source size"))?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })?;
    Ok(Bytecode {
        functions: functions.into(),
        strings: strings.0.iter().map(|s| Str::from(&**s)).collect(),
        objects: objects.into(),
    })
}

type Parts = (Vec<Function>, Strings, Vec<Box<[usize]>>);

fn compile_source(source: &str) -> Result<Parts> {
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script())
        .with_options(ParseOptions {
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(Error::Syntax(error.to_string()));
    }
    let mut c = Compiler::default();
    c.functions.push(Draft::default());
    let mut body = &parsed.program.body[..];
    let last = if let Some((S::ExpressionStatement(stmt), rest)) = body.split_last() {
        body = rest;
        Some(&stmt.expression)
    } else {
        None
    };
    c.statements(body)?;
    if let Some(expr) = last {
        c.expr(expr)?;
    } else if body.is_empty()
        && let Some(d) = parsed.program.directives.last()
    {
        c.code.push(Op::String(
            c.strings.intern(
                d.expression
                    .value
                    .as_str()
                    .ok_or_else(|| unsupported("unpaired surrogate"))?,
            ),
        ));
    } else {
        c.code.push(Op::Undefined);
    }
    c.code.push(Op::Return);
    c.functions[0].code = c.code;
    c.functions[0].vars = c.vars.into_iter().map(|s| c.strings.intern(s)).collect();
    let functions = resolve(c.functions, c.strings.0.get_index_of("@switch"))?;
    Ok((functions, c.strings, c.objects))
}

#[derive(Default)]
struct Strings(indexmap::IndexSet<Box<str>>);

impl Strings {
    fn intern(&mut self, text: impl AsRef<str>) -> usize {
        let text = text.as_ref();
        self.0
            .get_index_of(text)
            .unwrap_or_else(|| self.0.insert_full(text.into()).0)
    }
}

#[derive(Default)]
struct Compiler {
    strings: Strings,
    objects: Vec<Box<[usize]>>,
    vars: BTreeSet<String>,
    var_binding: bool,
    uses_this: bool,
    uses_arguments: bool,
    home: Option<Home>,
    member: Option<Home>,
    functions: Vec<Draft>,
    code: Vec<Op>,
    depth: usize,
    loops: Vec<Loop>,
    catches: usize,
    cleanups: Vec<Cleanup>,
    unwinds: usize,
}

#[derive(Clone, Copy)]
struct Home {
    fields: bool,
    constructor: bool,
}

#[derive(Clone, Copy)]
enum Body<'a> {
    Base(&'a ast::Class<'a>),
    Static(&'a ast::Class<'a>),
    Derived,
    Forwarding,
}

#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Return,
    Break,
    Continue,
}

struct Cleanup {
    tag: String,
    catches: usize,
    loops: usize,
    exits: Vec<Exit>,
}

#[derive(Default)]
struct Loop {
    is_switch: bool,
    breaks: Vec<usize>,
    continues: Vec<usize>,
    scopes: usize,
    handlers: usize,
}

impl Compiler {
    fn jump(&mut self, op: Op) -> usize {
        let index = self.code.len();
        self.code.push(op);
        index
    }

    fn patch(&mut self, index: usize) {
        let end = self.code.len();
        match &mut self.code[index] {
            Op::Next(x)
            | Op::NextKey(x)
            | Op::Try(x)
            | Op::Jump(x)
            | Op::JumpFalse(x)
            | Op::JumpTrue(x)
            | Op::ShortCircuit(_, x) => *x = end,
            _ => unreachable!(),
        }
    }

    fn logical_rhs(&mut self, op: L, rhs: &E<'_>) -> Result<usize> {
        let skip = self.jump(Op::ShortCircuit(op, 0));
        self.expr(rhs)?;
        Ok(skip)
    }

    fn named(&mut self, expr: &E<'_>, name: usize) -> Result<()> {
        self.expr(expr)?;
        let anonymous = match expr {
            E::ArrowFunctionExpression(_) => true,
            E::FunctionExpression(f) => f.id.is_none(),
            E::ClassExpression(class) => class.id.is_none(),
            _ => false,
        };
        if anonymous {
            self.name_function(name);
        }
        Ok(())
    }

    fn name_function(&mut self, name: usize) {
        if let Some(function) = self.functions.last_mut() {
            function.name = Some(name);
        }
    }

    fn default_value(&mut self, expr: &E<'_>, target: &ast::BindingPattern<'_>) -> Result<()> {
        self.code
            .extend([Op::Dup(0), Op::Undefined, Op::Binary(B::StrictEquality)]);
        let defined = self.jump(Op::JumpFalse(0));
        self.code.push(Op::Pop);
        match target {
            ast::BindingPattern::BindingIdentifier(id) => {
                let name = self.strings.intern(id.name.as_str());
                self.named(expr, name)?
            }
            _ => self.expr(expr)?,
        }
        self.patch(defined);
        Ok(())
    }

    fn binding(&mut self, pattern: &ast::BindingPattern<'_>, mutable: bool) -> Result<()> {
        use ast::BindingPattern::*;
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        match pattern {
            BindingIdentifier(id) if self.var_binding => {
                let name = id.name.to_string();
                self.vars.insert(name.clone());
                self.code
                    .extend([Op::Store(self.strings.intern(name)), Op::Pop]);
            }
            BindingIdentifier(id) => self
                .code
                .push(Op::Declare(self.strings.intern(id.name.as_str()), mutable)),
            AssignmentPattern(p) => {
                self.default_value(&p.right, &p.left)?;
                self.binding(&p.left, mutable)?;
            }
            ObjectPattern(pattern) => {
                if pattern.properties.is_empty() && pattern.rest.is_none() {
                    self.code.extend([
                        Op::Dup(0),
                        Op::String(self.strings.intern("")),
                        Op::Get,
                        Op::Pop,
                    ]);
                }
                for property in &pattern.properties {
                    self.code.push(Op::Dup(0));
                    if property.key.is_computed() {
                        self.expr(
                            property
                                .key
                                .as_expression()
                                .ok_or_else(|| unsupported("computed binding"))?,
                        )?;
                    } else {
                        let key = property
                            .key
                            .static_name()
                            .ok_or_else(|| unsupported("binding key"))?;
                        self.code.push(Op::String(
                            self.strings.intern(
                                key.as_str()
                                    .ok_or_else(|| unsupported("unpaired surrogate"))?,
                            ),
                        ));
                    }
                    if pattern.rest.is_some() {
                        self.code.push(Op::KeepKey);
                    }
                    self.code.push(Op::Get);
                    self.binding(&property.value, mutable)?;
                }
                if let Some(rest) = &pattern.rest {
                    self.code.push(Op::ObjectRest(pattern.properties.len()));
                    self.binding(&rest.argument, mutable)?;
                } else {
                    self.code.push(Op::Pop);
                }
            }
            ArrayPattern(pattern) => {
                self.code.push(Op::Iterate);
                self.code.push(Op::Number(0.0));
                for element in &pattern.elements {
                    let exhausted = self.jump(Op::Next(0));
                    let bind = self.jump(Op::Jump(0));
                    self.patch(exhausted);
                    self.code.push(Op::Undefined);
                    self.patch(bind);
                    if let Some(p) = element {
                        self.binding(p, mutable)?;
                    } else {
                        self.code.push(Op::Pop);
                    }
                }
                if let Some(rest) = &pattern.rest {
                    self.code.push(Op::ArrayRest);
                    self.binding(&rest.argument, mutable)?;
                } else {
                    self.code.extend([Op::Pop, Op::Pop]);
                }
            }
        }
        self.depth -= 1;
        Ok(())
    }

    fn variables(&mut self, decl: &ast::VariableDeclaration<'_>) -> Result<()> {
        for d in &decl.declarations {
            if let Some(v) = &d.init {
                match &d.id {
                    ast::BindingPattern::BindingIdentifier(id) => {
                        let name = self.strings.intern(id.name.as_str());
                        self.named(v, name)?
                    }
                    _ => self.expr(v)?,
                }
            } else if decl.kind.is_var() {
                let ast::BindingPattern::BindingIdentifier(id) = &d.id else {
                    return Err(Error::Syntax("missing initializer".into()));
                };
                self.vars.insert(id.name.to_string());
                continue;
            } else {
                self.code.push(Op::Undefined);
            }

            self.var_binding = decl.kind.is_var();
            self.binding(&d.id, !decl.kind.is_const())?;
            self.var_binding = false;
        }
        Ok(())
    }

    fn statements(&mut self, stmts: &[S<'_>]) -> Result<()> {
        let mut declared = HashMap::new();
        for s in stmts {
            if let S::VariableDeclaration(decl) = s {
                for d in &decl.declarations {
                    for id in d.id.get_binding_identifiers() {
                        let lexical = decl.kind.is_lexical();
                        if let Some(previous) = declared.insert(id.name.as_str(), lexical)
                            && (previous || lexical)
                        {
                            return Err(Error::Syntax(format!("duplicate binding {}", id.name)));
                        }
                    }
                }
            }
            if let S::FunctionDeclaration(f) = s {
                let id =
                    f.id.as_ref()
                        .ok_or_else(|| unsupported("unnamed declaration"))?;
                self.function(f)?;
                self.code
                    .push(Op::Declare(self.strings.intern(id.name.as_str()), true));
            }
        }
        for s in stmts {
            if !matches!(s, S::FunctionDeclaration(_)) {
                self.stmt(s)?;
            }
        }
        Ok(())
    }

    fn loop_body(&mut self, body: &S<'_>) -> Result<Vec<usize>> {
        self.loops.push(Loop::default());
        self.stmt(body)?;
        let block = self.loops.pop().ok_or(Error::InvalidBytecode)?;
        for branch in block.continues {
            self.patch(branch);
        }
        Ok(block.breaks)
    }

    fn exit(&mut self, exit: Exit) -> Result<()> {
        let target = match exit {
            Exit::Return => None,
            Exit::Break | Exit::Continue => Some(
                self.loops
                    .iter()
                    .rposition(|block| exit == Exit::Break || !block.is_switch)
                    .ok_or_else(|| unsupported("invalid loop control"))?,
            ),
        };
        if let Some(cleanup) = self.cleanups.last_mut()
            && target.is_none_or(|index| index < cleanup.loops)
        {
            if !cleanup.exits.contains(&exit) {
                cleanup.exits.push(exit);
            }
            self.code
                .extend((cleanup.catches..self.catches).map(|_| Op::EndTry));
            if exit != Exit::Return {
                self.code.push(Op::Undefined);
            }
            self.code.extend([
                Op::Number(exit as u8 as f64),
                Op::Store(self.strings.intern(cleanup.tag.as_str())),
                Op::Pop,
                Op::Throw,
            ]);
            return Ok(());
        }
        let Some(target) = target else {
            self.code.push(Op::Return);
            return Ok(());
        };
        for (i, block) in self.loops.iter_mut().enumerate().skip(target).rev() {
            self.unwinds += block.handlers + block.scopes;
            if self.unwinds > 1 << 20 {
                return Err(unsupported("program size"));
            }
            self.code.extend((0..block.handlers).map(|_| Op::EndTry));
            self.code.extend((0..block.scopes).map(|_| Op::Unwind));
            if i != target {
                self.code.push(Op::Unwind);
            } else if exit == Exit::Break {
                block.breaks.push(self.code.len());
            } else {
                block.continues.push(self.code.len());
            }
        }
        self.code.push(Op::Jump(0));
        Ok(())
    }

    fn stmt(&mut self, stmt: &S<'_>) -> Result<()> {
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        match stmt {
            S::ClassDeclaration(class) => {
                let id = class
                    .id
                    .as_ref()
                    .ok_or_else(|| unsupported("anonymous class declaration"))?;
                self.class(class)?;
                self.code
                    .push(Op::Declare(self.strings.intern(id.name.as_str()), true));
            }
            S::EmptyStatement(_) => {}
            S::BlockStatement(s)
                if !s.body.iter().any(|stmt| match stmt {
                    S::VariableDeclaration(d) => d.kind.is_lexical(),
                    S::ClassDeclaration(_) | S::FunctionDeclaration(_) => true,
                    _ => false,
                }) =>
            {
                self.statements(&s.body)?
            }
            S::BlockStatement(s) => {
                self.code.push(Op::Enter(0));
                if let Some(l) = self.loops.last_mut() {
                    l.scopes += 1;
                }
                self.statements(&s.body)?;
                if let Some(l) = self.loops.last_mut() {
                    l.scopes -= 1;
                }
                self.code.push(Op::Leave);
            }
            S::VariableDeclaration(s) => self.variables(s)?,
            S::ExpressionStatement(s) => {
                self.expr(&s.expression)?;
                self.code.push(Op::Pop);
            }
            S::ReturnStatement(s) => {
                if let Some(e) = &s.argument {
                    self.expr(e)?;
                } else {
                    self.code.push(Op::Undefined);
                }
                self.exit(Exit::Return)?;
            }
            S::ThrowStatement(s) => {
                self.expr(&s.argument)?;
                self.code.push(Op::Throw);
            }
            S::IfStatement(s) => {
                let mut branch = s;
                let mut ends = Vec::new();
                loop {
                    self.expr(&branch.test)?;
                    let fail = self.jump(Op::JumpFalse(0));
                    self.stmt(&branch.consequent)?;
                    if branch.alternate.is_some() {
                        ends.push(self.jump(Op::Jump(0)));
                    }
                    self.patch(fail);
                    match &branch.alternate {
                        Some(S::IfStatement(next)) => branch = next,
                        Some(other) => {
                            self.stmt(other)?;
                            break;
                        }
                        None => break,
                    }
                }
                for end in ends {
                    self.patch(end);
                }
            }
            S::WhileStatement(s) => {
                let start = self.code.len();
                self.expr(&s.test)?;
                let end = self.jump(Op::JumpFalse(0));
                let breaks = self.loop_body(&s.body)?;
                self.code.push(Op::Jump(start));
                self.patch(end);
                for branch in breaks {
                    self.patch(branch);
                }
            }
            S::DoWhileStatement(s) => {
                let start = self.code.len();
                let breaks = self.loop_body(&s.body)?;
                self.expr(&s.test)?;
                self.code.push(Op::JumpTrue(start));
                for branch in breaks {
                    self.patch(branch);
                }
            }
            S::ForStatement(s) => {
                self.code.push(Op::Enter(0));
                let mut per_iteration = false;
                if let Some(init) = &s.init {
                    if let ast::ForStatementInit::VariableDeclaration(d) = init {
                        self.variables(d)?;
                        per_iteration = d.kind == ast::VariableDeclarationKind::Let;
                    } else {
                        self.expr(
                            init.as_expression()
                                .ok_or_else(|| unsupported("for initializer"))?,
                        )?;
                        self.code.push(Op::Pop);
                    }
                }
                if per_iteration {
                    self.code.push(Op::Copy);
                }
                let start = self.code.len();
                let end = if let Some(e) = &s.test {
                    self.expr(e)?;
                    Some(self.jump(Op::JumpFalse(0)))
                } else {
                    None
                };
                let breaks = self.loop_body(&s.body)?;
                if per_iteration {
                    self.code.push(Op::Copy);
                }
                if let Some(e) = &s.update {
                    self.expr(e)?;
                    self.code.push(Op::Pop);
                }
                self.code.push(Op::Jump(start));
                if let Some(end) = end {
                    self.patch(end);
                }
                for branch in breaks {
                    self.patch(branch);
                }
                self.code.push(Op::Leave);
            }
            S::TryStatement(s) => {
                let cleanup = s.finalizer.as_ref().map(|_| {
                    let tag = format!("@finally{}", self.code.len());
                    self.cleanups.push(Cleanup {
                        tag: tag.clone(),
                        catches: self.catches,
                        loops: self.loops.len(),
                        exits: Vec::new(),
                    });
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes += 1;
                    }
                    self.code.extend([
                        Op::Enter(0),
                        Op::Undefined,
                        Op::Declare(self.strings.intern(tag), true),
                    ]);
                    self.jump(Op::Try(0))
                });
                let catch = s.handler.as_ref().map(|_| self.jump(Op::Try(0)));
                let count = usize::from(catch.is_some());
                self.catches += count;
                self.code.push(Op::Enter(0));
                if let Some(l) = self.loops.last_mut() {
                    l.handlers += count;
                    l.scopes += 1;
                }
                self.statements(&s.block.body)?;
                if let Some(l) = self.loops.last_mut() {
                    l.handlers -= count;
                    l.scopes -= 1;
                }
                self.catches -= count;
                self.code.push(Op::Leave);
                if let (Some(handler), Some(catch)) = (&s.handler, catch) {
                    self.code.push(Op::EndTry);
                    let end = self.jump(Op::Jump(0));
                    self.patch(catch);
                    self.code.push(Op::Enter(0));
                    if let Some(param) = &handler.param {
                        self.binding(&param.pattern, true)?;
                    } else {
                        self.code.push(Op::Pop);
                    }
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes += 1;
                    }
                    self.statements(&handler.body.body)?;
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes -= 1;
                    }
                    self.code.push(Op::Leave);
                    self.patch(end);
                }
                if let (Some(finalizer), Some(entry)) = (&s.finalizer, cleanup) {
                    let cleanup = self.cleanups.pop().ok_or(Error::InvalidBytecode)?;
                    self.code.extend([
                        Op::EndTry,
                        Op::Null,
                        Op::Store(self.strings.intern(cleanup.tag.as_str())),
                    ]);
                    self.patch(entry);
                    self.code.extend([
                        Op::Declare(self.strings.intern("@completion"), false),
                        Op::Enter(0),
                    ]);
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes += 1;
                    }
                    self.statements(&finalizer.body)?;
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes -= 1;
                    }
                    self.code.push(Op::Leave);
                    for exit in cleanup.exits {
                        self.code.extend([
                            Op::Load(self.strings.intern(cleanup.tag.as_str())),
                            Op::Number(exit as u8 as f64),
                            Op::Binary(B::StrictEquality),
                        ]);
                        let skip = self.jump(Op::JumpFalse(0));
                        if exit == Exit::Return {
                            self.code.push(Op::Load(self.strings.intern("@completion")));
                        }
                        self.exit(exit)?;
                        self.patch(skip);
                    }
                    self.code.extend([
                        Op::Load(self.strings.intern(cleanup.tag)),
                        Op::Undefined,
                        Op::Binary(B::StrictEquality),
                    ]);
                    let normal = self.jump(Op::JumpFalse(0));
                    self.code
                        .extend([Op::Load(self.strings.intern("@completion")), Op::Throw]);
                    self.patch(normal);
                    self.code.push(Op::Leave);
                    if let Some(l) = self.loops.last_mut() {
                        l.scopes -= 1;
                    }
                }
            }
            S::ForOfStatement(_) | S::ForInStatement(_) => {
                let (left, right, body, keys) = match stmt {
                    S::ForOfStatement(s) if !s.r#await => (&s.left, &s.right, &s.body, false),
                    S::ForInStatement(s) => (&s.left, &s.right, &s.body, true),
                    _ => return Err(unsupported("for await")),
                };
                let ast::ForStatementLeft::VariableDeclaration(decl) = left else {
                    return Err(unsupported("for of target"));
                };
                if decl.declarations.len() != 1 {
                    return Err(unsupported("for of declaration"));
                }
                self.expr(right)?;
                if keys {
                    self.code.extend([Op::Dup(0), Op::Keys]);
                } else {
                    self.code.push(Op::Iterate);
                }
                self.code.push(Op::Number(0.0));
                let start = self.jump(if keys { Op::NextKey(0) } else { Op::Next(0) });
                self.code.push(Op::Enter(0));
                self.var_binding = decl.kind.is_var();
                self.binding(&decl.declarations[0].id, !decl.kind.is_const())?;
                self.var_binding = false;
                let breaks = self.loop_body(body)?;
                self.code.extend([Op::Unwind, Op::Jump(start)]);
                for branch in breaks {
                    self.patch(branch);
                }
                self.code.push(Op::Leave);
                self.patch(start);
                self.code.extend([Op::Pop, Op::Pop]);
                if keys {
                    self.code.push(Op::Pop);
                }
            }
            S::BreakStatement(_) | S::ContinueStatement(_) => {
                if matches!(stmt, S::BreakStatement(s) if s.label.is_some())
                    || matches!(stmt,S::ContinueStatement(s) if s.label.is_some())
                {
                    return Err(unsupported("label"));
                }
                self.exit(if matches!(stmt, S::BreakStatement(_)) {
                    Exit::Break
                } else {
                    Exit::Continue
                })?;
            }
            S::SwitchStatement(s) => {
                self.expr(&s.discriminant)?;
                self.code.extend([
                    Op::Enter(0),
                    Op::Declare(self.strings.intern("@switch"), false),
                ]);
                self.loops.push(Loop {
                    is_switch: true,
                    ..Loop::default()
                });
                let mut matches = Vec::new();
                for case in &s.cases {
                    if let Some(test) = &case.test {
                        self.code.push(Op::Load(self.strings.intern("@switch")));
                        self.expr(test)?;
                        self.code.push(Op::Binary(B::StrictEquality));
                        matches.push(self.jump(Op::JumpTrue(0)));
                    }
                }
                let fallback = self.jump(Op::Jump(0));
                let mut matches = matches.into_iter();
                for case in &s.cases {
                    if case.test.is_some() {
                        self.patch(matches.next().ok_or(Error::InvalidBytecode)?);
                    } else {
                        self.patch(fallback);
                    }
                    self.statements(&case.consequent)?;
                }
                if !s.cases.iter().any(|case| case.test.is_none()) {
                    self.patch(fallback);
                }
                for branch in self.loops.pop().ok_or(Error::InvalidBytecode)?.breaks {
                    self.patch(branch);
                }
                self.code.push(Op::Leave);
            }
            _ => return Err(unsupported("statement")),
        }
        self.depth -= 1;
        Ok(())
    }

    fn function(&mut self, f: &ast::Function<'_>) -> Result<()> {
        if f.generator {
            return Err(unsupported("generator function"));
        }
        let body = f
            .body
            .as_ref()
            .ok_or_else(|| unsupported("missing function body"))?;
        self.closure(
            Some(&f.params),
            &body.statements,
            None,
            false,
            f.r#async,
            None,
        )?;
        if let Some(id) = &f.id {
            let name = self.strings.intern(id.name.as_str());
            self.name_function(name);
        }
        Ok(())
    }

    fn class(&mut self, class: &ast::Class<'_>) -> Result<()> {
        use ast::{ClassElement as Element, MethodDefinitionKind as Method};
        let home = class.heritage.as_ref().map(|_| Home {
            fields: class
                .body
                .body
                .iter()
                .any(|member| matches!(member, Element::PropertyDefinition(f) if !f.r#static)),
            constructor: false,
        });
        let initialized = class.body.body.iter().any(|member| match member {
            Element::PropertyDefinition(field) => field.r#static,
            Element::StaticBlock(_) => true,
            _ => false,
        });
        let name = class
            .id
            .as_ref()
            .filter(|_| initialized || !class.is_declaration());
        if let Some(heritage) = &class.heritage {
            self.expr(&heritage.expression)?;
            self.code.extend([
                Op::Heritage,
                Op::Enter(0),
                Op::Declare(self.strings.intern("@super"), false),
                Op::Declare(self.strings.intern("@parent"), false),
            ]);
        } else if name.is_some() {
            self.code.push(Op::Enter(0));
        }
        let dynamic = class.body.body.iter().any(|member| {
            matches!(member, Element::MethodDefinition(m) if !m.r#static
                && (m.key.is_computed() || matches!(m.kind, Method::Get | Method::Set)))
        });
        if dynamic {
            self.objects.push(Box::default());
            self.code.push(Op::Object(self.objects.len() - 1));
        }
        let mut constructor = None;
        let mut keys = Vec::new();
        for member in &class.body.body {
            match member {
                Element::MethodDefinition(m) if m.kind == Method::Constructor => {
                    constructor = Some(&m.value);
                }
                Element::MethodDefinition(m) if m.r#static => {}
                Element::MethodDefinition(m) if dynamic => {
                    self.member = home;
                    self.method(m)?;
                }
                Element::MethodDefinition(m) => {
                    let key = self.static_key(&m.key)?;
                    keys.push(key);
                    self.member = home;
                    self.function(&m.value)?;
                    self.name_function(key);
                }
                Element::PropertyDefinition(field)
                    if field.r#static || !field.key.is_computed() => {}
                Element::StaticBlock(_) => {}
                _ => return Err(unsupported("class member")),
            }
        }
        if !dynamic {
            self.objects.push(keys.into());
            self.code.push(Op::Object(self.objects.len() - 1));
        }
        if home.is_some_and(|home| home.fields) {
            self.member = home;
            self.closure(None, &[], None, false, false, Some(Body::Base(class)))?;
            self.code
                .push(Op::Declare(self.strings.intern("@fields"), false));
        }
        self.member = home.map(|home| Home {
            constructor: true,
            ..home
        });
        let body = constructor
            .and_then(|f| f.body.as_ref())
            .map_or(&[][..], |b| b.statements.as_slice());
        self.closure(
            constructor.map(|f| &*f.params),
            body,
            None,
            false,
            false,
            Some(match (home, constructor) {
                (None, _) => Body::Base(class),
                (_, Some(_)) => Body::Derived,
                _ => Body::Forwarding,
            }),
        )?;
        if let Some(id) = &class.id {
            let name = self.strings.intern(id.name.as_str());
            self.name_function(name);
        }
        if home.is_some() {
            self.code.push(Op::Load(self.strings.intern("@parent")));
        }
        self.code.push(Op::Class(home.is_some()));
        if let Some(id) = name {
            let name = self.strings.intern(id.name.as_str());
            self.code.extend([Op::Dup(0), Op::Declare(name, false)]);
        }
        for member in &class.body.body {
            if let Element::MethodDefinition(m) = member
                && m.r#static
            {
                self.method(m)?;
            }
        }
        if initialized {
            self.code.push(Op::Dup(0));
            self.closure(None, &[], None, false, false, Some(Body::Static(class)))?;
            self.code.extend([Op::Invoke(0), Op::Pop]);
        }
        if home.is_some() || name.is_some() {
            self.code.push(Op::Leave);
        }
        Ok(())
    }

    fn method(&mut self, method: &ast::MethodDefinition<'_>) -> Result<()> {
        self.code.push(Op::Dup(0));
        self.member_key(&method.key)?;
        self.function(&method.value)?;
        if !method.key.is_computed() {
            let key = self.static_key(&method.key)?;
            self.name_function(key);
        }
        self.code.push(match method.kind {
            ast::MethodDefinitionKind::Get => Op::Getter(false),
            ast::MethodDefinitionKind::Set => Op::Setter(false),
            _ => Op::Define(false),
        });
        Ok(())
    }

    fn static_key(&mut self, key: &ast::PropertyKey<'_>) -> Result<usize> {
        let name = key
            .static_name()
            .ok_or_else(|| unsupported("computed property"))?;
        let name = name
            .as_str()
            .ok_or_else(|| unsupported("unpaired surrogate"))?;
        Ok(self.strings.intern(name))
    }

    fn member_key(&mut self, key: &ast::PropertyKey<'_>) -> Result<()> {
        if key.is_computed() {
            return self.expr(
                key.as_expression()
                    .ok_or_else(|| unsupported("computed key"))?,
            );
        }
        let key = self.static_key(key)?;
        self.code.push(Op::String(key));
        Ok(())
    }

    fn finish_super(&mut self, home: Home) {
        let this = self.strings.intern("this");
        self.code.extend([Op::FinishNew, Op::Store(this)]);
        if home.fields {
            self.code.extend([
                Op::Load(this),
                Op::Load(self.strings.intern("@fields")),
                Op::Invoke(0),
                Op::Pop,
            ]);
        }
    }

    fn closure(
        &mut self,
        parameters: Option<&ast::FormalParameters<'_>>,
        body: &[S<'_>],
        expression: Option<&E<'_>>,
        arrow: bool,
        is_async: bool,
        class: Option<Body<'_>>,
    ) -> Result<()> {
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        let outer = std::mem::take(&mut self.code);
        let vars = std::mem::take(&mut self.vars);
        let outer_this = std::mem::replace(&mut self.uses_this, class.is_some());
        let outer_arguments = std::mem::take(&mut self.uses_arguments);
        let member = self.member.take();
        let home = self.home;
        if !arrow {
            self.home = member;
        }
        let var_binding = std::mem::take(&mut self.var_binding);
        let loops = std::mem::take(&mut self.loops);
        let catches = std::mem::take(&mut self.catches);
        let cleanups = std::mem::take(&mut self.cleanups);
        let mut params = vec![];
        for (index, p) in parameters
            .into_iter()
            .flat_map(|p| p.items.iter())
            .enumerate()
        {
            if p.initializer.is_none()
                && let ast::BindingPattern::BindingIdentifier(id) = &p.pattern
            {
                params.push(id.name.to_string());
                continue;
            }
            let arg = format!("@arg{index}");
            self.code.push(Op::Load(self.strings.intern(arg.as_str())));
            params.push(arg);
            if let Some(expr) = &p.initializer {
                self.default_value(expr, &p.pattern)?;
            }
            self.binding(&p.pattern, true)?;
        }
        let rest = if let Some(param) = parameters.and_then(|p| p.rest.as_ref()) {
            let name = "@rest".to_owned();
            self.code.push(Op::Load(self.strings.intern(name.as_str())));
            self.binding(&param.rest.argument, true)?;
            Some(name)
        } else {
            matches!(class, Some(Body::Forwarding)).then(|| "@rest".to_owned())
        };
        if !self.code.is_empty() {
            self.code.push(Op::Enter(0));
        }
        if let Some(class) = class {
            if let (Body::Forwarding, Some(home)) = (class, self.home) {
                let this = self.strings.intern("this");
                self.code.extend([
                    Op::Load(this),
                    Op::Load(this),
                    Op::Load(self.strings.intern("@super")),
                    Op::Load(self.strings.intern("@rest")),
                    Op::CallSpread(true),
                ]);
                self.finish_super(home);
                self.code.push(Op::Pop);
            }
            let (members, statics) = match class {
                Body::Base(class) => (class.body.body.as_slice(), false),
                Body::Static(class) => (class.body.body.as_slice(), true),
                _ => (&[][..], false),
            };
            for member in members {
                let field = match member {
                    ast::ClassElement::PropertyDefinition(field) if field.r#static == statics => {
                        field
                    }
                    ast::ClassElement::StaticBlock(block) if statics => {
                        self.code.push(Op::Enter(0));
                        self.statements(&block.body)?;
                        self.code.push(Op::Leave);
                        continue;
                    }
                    _ => continue,
                };
                self.code.push(Op::Load(self.strings.intern("this")));
                self.member_key(&field.key)?;
                if let Some(value) = &field.value {
                    if !field.key.is_computed() {
                        let key = self.static_key(&field.key)?;
                        self.named(value, key)?;
                    } else {
                        self.expr(value)?;
                    }
                } else {
                    self.code.push(Op::Undefined)
                }
                self.code.push(Op::Define(true));
            }
            self.statements(body)?;
            self.code.push(Op::Load(self.strings.intern("this")));
        } else if let Some(e) = expression {
            self.expr(e)?;
        } else {
            self.statements(body)?;
            self.code.push(Op::Undefined);
        }
        self.code.push(Op::Return);
        self.loops = loops;
        self.catches = catches;
        self.cleanups = cleanups;
        self.var_binding = var_binding;
        let bind_this = !arrow && self.uses_this;
        self.uses_this = outer_this || (arrow && self.uses_this);
        let arguments = !arrow && self.uses_arguments && !params.iter().any(|p| p == "arguments");
        self.uses_arguments = outer_arguments || (arrow && self.uses_arguments);
        self.home = home;
        let rest = rest.or_else(|| arguments.then(|| "@rest".to_owned()));
        let length = parameters.map_or(0, |p| {
            p.items
                .iter()
                .take_while(|p| p.initializer.is_none())
                .count()
        });
        let code = std::mem::replace(&mut self.code, outer);
        let vars = std::mem::replace(&mut self.vars, vars);
        self.code.push(Op::Closure(self.functions.len()));
        self.functions.push(Draft {
            vars: vars.into_iter().map(|s| self.strings.intern(s)).collect(),
            this: bind_this.then(|| self.strings.intern("this")),
            params: params.into_iter().map(|s| self.strings.intern(s)).collect(),
            rest: rest.map(|s| self.strings.intern(s)),
            arguments: arguments.then(|| self.strings.intern("arguments")),
            name: None,
            length,
            arrow,
            is_async,
            code,
        });
        self.depth -= 1;
        Ok(())
    }

    fn optional_guard(&mut self, exits: &mut Vec<usize>, method: bool) {
        let read = self.jump(Op::ShortCircuit(L::Coalesce, 0));
        if method {
            self.code.push(Op::Pop);
        }
        self.code.push(Op::Undefined);
        exits.push(self.jump(Op::Jump(0)));
        self.patch(read);
    }

    fn access(&mut self, expr: &E<'_>, as_callee: bool, exits: &mut Vec<usize>) -> Result<bool> {
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        let first_exit = exits.len();
        let (member, call) = match expr {
            E::ChainExpression(chain) => match &chain.expression {
                ast::ChainElement::CallExpression(c) => (None, Some(c)),
                other => (other.as_member_expression(), None),
            },
            E::CallExpression(c) => (None, Some(c)),
            other => (other.as_member_expression(), None),
        };
        let method = if let Some(member) = member {
            if matches!(member.object(), E::Super(_)) {
                if self.home.is_none() {
                    return Err(unsupported("super outside a derived class"));
                }
                if as_callee {
                    self.uses_this = true;
                    self.code.push(Op::Load(self.strings.intern("this")));
                }
                self.code.extend([
                    Op::Load(self.strings.intern("@parent")),
                    Op::GetNamed(self.strings.intern("prototype")),
                ]);
            } else {
                self.access(member.object(), false, exits)?;
            }
            if member.optional() {
                self.optional_guard(exits, false);
            }
            match member {
                ast::MemberExpression::StaticMemberExpression(m) => {
                    let key = self.strings.intern(m.property.name.as_str());
                    self.code
                        .push(if as_callee && !matches!(m.object, E::Super(_)) {
                            Op::PrepareNamed(key)
                        } else {
                            Op::GetNamed(key)
                        });
                }
                ast::MemberExpression::ComputedMemberExpression(m) => {
                    self.expr(&m.expression)?;
                    self.code
                        .push(if as_callee && !matches!(m.object, E::Super(_)) {
                            Op::PrepareMethod
                        } else {
                            Op::Get
                        });
                }
                _ => return Err(unsupported("private field")),
            }
            as_callee
        } else if let Some(call) = call
            && matches!(call.callee, E::Super(_))
        {
            let Some(home) = self.home.filter(|home| home.constructor) else {
                return Err(unsupported("super call outside a derived constructor"));
            };
            self.uses_this = true;
            let this = self.strings.intern("this");
            self.code.extend([
                Op::Load(this),
                Op::Load(this),
                Op::Load(self.strings.intern("@super")),
            ]);
            let op = self.arguments(&call.arguments, true)?;
            self.code.push(op);
            self.finish_super(home);
            false
        } else if let Some(call) = call {
            let bound = self.access(&call.callee, true, exits)?;
            if call.optional {
                self.optional_guard(exits, bound);
            }
            let op = self.arguments(&call.arguments, bound)?;
            self.code.push(op);
            false
        } else if matches!(expr, E::ChainExpression(_)) {
            return Err(unsupported("chain element"));
        } else {
            self.expr(expr)?;
            false
        };
        if matches!(expr, E::ChainExpression(_)) {
            let done = method.then(|| self.jump(Op::Jump(0)));
            for end in exits.drain(first_exit..) {
                self.patch(end);
            }
            if let Some(done) = done {
                self.code.push(Op::Undefined);
                self.patch(done);
            }
        }
        self.depth -= 1;
        Ok(method)
    }

    fn arguments(&mut self, args: &[ast::Argument<'_>], bound: bool) -> Result<Op> {
        let spread = args
            .iter()
            .any(|a| matches!(a, ast::Argument::SpreadElement(_)));
        if spread {
            self.code.push(Op::Array(0));
        }
        for arg in args {
            if let ast::Argument::SpreadElement(item) = arg {
                self.expr(&item.argument)?;
                self.code.extend([Op::Iterate, Op::SpreadArray]);
            } else {
                self.expr(arg.as_expression().ok_or_else(|| unsupported("argument"))?)?;
                if spread {
                    self.code.push(Op::Append);
                }
            }
        }
        Ok(if spread {
            Op::CallSpread(bound)
        } else if bound {
            Op::Invoke(args.len())
        } else {
            Op::Call(args.len())
        })
    }

    fn expr(&mut self, expr: &E<'_>) -> Result<()> {
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        let op = match expr {
            E::AwaitExpression(expr) => {
                self.expr(&expr.argument)?;
                Op::Await
            }
            E::NullLiteral(_) => Op::Null,
            E::BooleanLiteral(v) => Op::Bool(v.value),
            E::BigIntLiteral(v) => Op::BigInt(Box::new(
                v.value
                    .parse()
                    .map_err(|_| unsupported("BigInt outside i128"))?,
            )),
            E::NumericLiteral(v) => Op::Number(v.value),
            E::StringLiteral(v) => Op::String(
                self.strings.intern(
                    v.value
                        .as_str()
                        .ok_or_else(|| unsupported("unpaired surrogate"))?,
                ),
            ),
            E::Identifier(id) => {
                self.uses_arguments |= id.name == "arguments";
                Op::Load(self.strings.intern(id.name.as_str()))
            }
            E::ThisExpression(_) => {
                self.uses_this = true;
                Op::Load(self.strings.intern("this"))
            }
            E::UnaryExpression(v) if v.operator == U::Delete => {
                let target = match &v.argument {
                    E::Identifier(_) => return Err(unsupported("delete of a variable")),
                    E::ChainExpression(chain) => chain.expression.as_member_expression(),
                    other => other.as_member_expression(),
                };
                if let Some(member) = target {
                    let mut exits = Vec::new();
                    self.access(member.object(), false, &mut exits)?;
                    if member.optional() {
                        self.optional_guard(&mut exits, false);
                    }
                    match member {
                        ast::MemberExpression::StaticMemberExpression(m) => self
                            .code
                            .push(Op::String(self.strings.intern(m.property.name.as_str()))),
                        ast::MemberExpression::ComputedMemberExpression(m) => {
                            self.expr(&m.expression)?
                        }
                        _ => return Err(unsupported("private field")),
                    }
                    self.code.push(Op::Delete);
                    if !exits.is_empty() {
                        let done = self.jump(Op::Jump(0));
                        for exit in exits {
                            self.patch(exit);
                        }
                        self.code.extend([Op::Pop, Op::Bool(true)]);
                        self.patch(done);
                    }
                    self.depth -= 1;
                    return Ok(());
                }
                self.expr(&v.argument)?;
                self.code.push(Op::Pop);
                Op::Bool(true)
            }
            E::UnaryExpression(v) => {
                if v.operator == U::Typeof
                    && let E::Identifier(id) = &v.argument
                {
                    self.uses_arguments |= id.name == "arguments";
                    Op::TypeofName(self.strings.intern(id.name.as_str()))
                } else {
                    self.expr(&v.argument)?;
                    Op::Unary(v.operator)
                }
            }
            E::BinaryExpression(v) => {
                self.expr(&v.left)?;
                self.expr(&v.right)?;
                Op::Binary(v.operator)
            }
            E::StaticMemberExpression(_)
            | E::ComputedMemberExpression(_)
            | E::CallExpression(_)
            | E::ChainExpression(_) => {
                self.access(expr, false, &mut Vec::new())?;
                self.depth -= 1;
                return Ok(());
            }
            E::ArrayExpression(v) => {
                let mut spreading = false;
                for (i, item) in v.elements.iter().enumerate() {
                    if let Some(expr) = item.as_expression() {
                        self.expr(expr)?;
                        if spreading {
                            self.code.push(Op::Append);
                        }
                    } else {
                        if !spreading {
                            self.code.push(Op::Array(i));
                            spreading = true;
                        }
                        if let ast::ArrayExpressionElement::SpreadElement(spread) = item {
                            self.expr(&spread.argument)?;
                            self.code.extend([Op::Iterate, Op::SpreadArray]);
                        } else {
                            self.code.push(Op::ArrayHole);
                        }
                    }
                }
                if spreading {
                    self.depth -= 1;
                    return Ok(());
                }
                Op::Array(v.elements.len())
            }
            E::ObjectExpression(v) => {
                let mut keys = vec![];
                let dynamic = v.properties.iter().any(|item| match item {
                    ast::ObjectPropertyKind::SpreadProperty(_) => true,
                    ast::ObjectPropertyKind::ObjectProperty(p) => {
                        p.key.is_computed() || p.kind != ast::PropertyKind::Init
                    }
                });
                if dynamic {
                    self.objects.push(Box::default());
                    self.code.push(Op::Object(self.objects.len() - 1));
                }
                for item in &v.properties {
                    let p = match item {
                        ast::ObjectPropertyKind::SpreadProperty(spread) => {
                            self.expr(&spread.argument)?;
                            self.code.push(Op::SpreadObject);
                            continue;
                        }
                        ast::ObjectPropertyKind::ObjectProperty(p) => p,
                    };
                    if dynamic {
                        self.code.push(Op::Dup(0));
                        self.member_key(&p.key)?;
                    } else {
                        keys.push(self.static_key(&p.key)?);
                    }
                    match p.key.static_name().filter(|_| !p.key.is_computed()) {
                        Some(key) => {
                            let name = self.strings.intern(key.as_str().unwrap_or_default());
                            self.named(&p.value, name)?
                        }
                        None => self.expr(&p.value)?,
                    }
                    if dynamic {
                        self.code.push(match p.kind {
                            ast::PropertyKind::Get => Op::Getter(true),
                            ast::PropertyKind::Set => Op::Setter(true),
                            ast::PropertyKind::Init => Op::Define(true),
                        });
                    }
                }
                if dynamic {
                    self.depth -= 1;
                    return Ok(());
                }
                self.objects.push(keys.into());
                Op::Object(self.objects.len() - 1)
            }
            E::NewExpression(c) => {
                self.expr(&c.callee)?;
                self.code.push(Op::Construct);
                let call = self.arguments(&c.arguments, true)?;
                self.code.push(call);
                Op::FinishNew
            }
            E::AssignmentExpression(v) => {
                use ast::AssignmentTarget as A;
                if let A::ArrayAssignmentTarget(pattern) = &v.left {
                    use ast::AssignmentTargetMaybeDefault as Target;
                    if !v.operator.is_assign() || pattern.rest.is_some() {
                        return Err(unsupported("array assignment"));
                    }
                    self.expr(&v.right)?;
                    for (i, item) in pattern.elements.iter().enumerate() {
                        let Some(item) = item else { continue };
                        let store = match item {
                            Target::AssignmentTargetIdentifier(id) => {
                                Op::Store(self.strings.intern(id.name.as_str()))
                            }
                            Target::ComputedMemberExpression(m) => {
                                self.expr(&m.object)?;
                                self.expr(&m.expression)?;
                                Op::Set
                            }
                            Target::StaticMemberExpression(m) => {
                                self.expr(&m.object)?;
                                self.code.push(Op::String(
                                    self.strings.intern(m.property.name.as_str()),
                                ));
                                Op::Set
                            }
                            _ => return Err(unsupported("array assignment target")),
                        };
                        let depth = if matches!(store, Op::Set) { 2 } else { 0 };
                        self.code.extend([
                            Op::Dup(depth),
                            Op::Number(i as f64),
                            Op::Get,
                            store,
                            Op::Pop,
                        ]);
                    }
                    self.depth -= 1;
                    return Ok(());
                }
                if let A::ObjectAssignmentTarget(pattern) = &v.left {
                    use ast::AssignmentTargetMaybeDefault as Target;
                    if !v.operator.is_assign() || pattern.rest.is_some() {
                        return Err(unsupported("object assignment"));
                    }
                    self.expr(&v.right)?;
                    if pattern.properties.is_empty() {
                        self.code.extend([
                            Op::Dup(0),
                            Op::String(self.strings.intern("")),
                            Op::Get,
                            Op::Pop,
                        ]);
                    }
                    for prop in &pattern.properties {
                        match prop {
                            ast::AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(
                                p,
                            ) => {
                                let key = self.strings.intern(p.binding.name.as_str());
                                self.code.extend([Op::Dup(0), Op::String(key), Op::Get]);
                                if let Some(init) = &p.init {
                                    self.code.extend([
                                        Op::Dup(0),
                                        Op::Undefined,
                                        Op::Binary(B::StrictEquality),
                                    ]);
                                    let defined = self.jump(Op::JumpFalse(0));
                                    self.code.push(Op::Pop);
                                    self.named(init, key)?;
                                    self.patch(defined);
                                }
                                self.code.extend([Op::Store(key), Op::Pop]);
                            }
                            ast::AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                                let (store, default, named_key) = match &p.binding {
                                    Target::AssignmentTargetIdentifier(id) => {
                                        let key = self.strings.intern(id.name.as_str());
                                        (Op::Store(key), None, Some(key))
                                    }
                                    Target::ComputedMemberExpression(m) => {
                                        self.expr(&m.object)?;
                                        self.expr(&m.expression)?;
                                        (Op::Set, None, None)
                                    }
                                    Target::StaticMemberExpression(m) => {
                                        self.expr(&m.object)?;
                                        self.code.push(Op::String(
                                            self.strings.intern(m.property.name.as_str()),
                                        ));
                                        (Op::Set, None, None)
                                    }
                                    Target::AssignmentTargetWithDefault(d) => match &d.binding {
                                        A::AssignmentTargetIdentifier(id) => {
                                            let key = self.strings.intern(id.name.as_str());
                                            (Op::Store(key), Some(&d.init), Some(key))
                                        }
                                        A::ComputedMemberExpression(m) => {
                                            self.expr(&m.object)?;
                                            self.expr(&m.expression)?;
                                            (Op::Set, Some(&d.init), None)
                                        }
                                        A::StaticMemberExpression(m) => {
                                            self.expr(&m.object)?;
                                            self.code.push(Op::String(
                                                self.strings.intern(m.property.name.as_str()),
                                            ));
                                            (Op::Set, Some(&d.init), None)
                                        }
                                        _ => return Err(unsupported("object assignment target")),
                                    },
                                    _ => return Err(unsupported("object assignment target")),
                                };
                                let depth = if matches!(store, Op::Set) { 2 } else { 0 };
                                self.code.push(Op::Dup(depth));
                                self.member_key(&p.name)?;
                                self.code.push(Op::Get);
                                if let Some(init) = default {
                                    self.code.extend([
                                        Op::Dup(0),
                                        Op::Undefined,
                                        Op::Binary(B::StrictEquality),
                                    ]);
                                    let defined = self.jump(Op::JumpFalse(0));
                                    self.code.push(Op::Pop);
                                    if let Some(key) = named_key {
                                        self.named(init, key)?;
                                    } else {
                                        self.expr(init)?;
                                    }
                                    self.patch(defined);
                                }
                                self.code.extend([store, Op::Pop]);
                            }
                        }
                    }
                    self.depth -= 1;
                    return Ok(());
                }
                let name = match &v.left {
                    A::AssignmentTargetIdentifier(id) => Some(id.name.to_string()),
                    A::StaticMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.code
                            .push(Op::String(self.strings.intern(m.property.name.as_str())));
                        None
                    }
                    A::ComputedMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.expr(&m.expression)?;
                        None
                    }
                    _ => return Err(unsupported("assignment target")),
                };
                if !v.operator.is_assign() {
                    if let Some(n) = &name {
                        self.code.push(Op::Load(self.strings.intern(n.as_str())));
                    } else {
                        self.code.extend([Op::Dup2, Op::Get]);
                    }
                }
                let store = name.map_or(Op::Set, |s| Op::Store(self.strings.intern(s)));
                if let Some(logical) = v.operator.to_logical_operator() {
                    let skip = self.logical_rhs(logical, &v.right)?;
                    let member = matches!(store, Op::Set);
                    self.code.push(store);
                    if member {
                        let end = self.jump(Op::Jump(0));
                        self.patch(skip);
                        self.code.push(Op::DropReference);
                        self.patch(end);
                    } else {
                        self.patch(skip);
                    }
                    self.depth -= 1;
                    return Ok(());
                }
                match store {
                    Op::Store(name) if v.operator.is_assign() => self.named(&v.right, name)?,
                    _ => self.expr(&v.right)?,
                }
                if let Some(op) = v.operator.to_binary_operator() {
                    self.code.push(Op::Binary(op));
                }
                store
            }
            E::UpdateExpression(v) => {
                use ast::SimpleAssignmentTarget as Target;
                let store = match &v.argument {
                    Target::AssignmentTargetIdentifier(id) => {
                        self.code
                            .push(Op::Load(self.strings.intern(id.name.as_str())));
                        Op::Store(self.strings.intern(id.name.as_str()))
                    }
                    Target::StaticMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.code
                            .push(Op::String(self.strings.intern(m.property.name.as_str())));
                        Op::Set
                    }
                    Target::ComputedMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.expr(&m.expression)?;
                        Op::Set
                    }
                    _ => return Err(unsupported("update target")),
                };
                if matches!(store, Op::Set) {
                    self.code.extend([Op::Dup2, Op::Get]);
                }
                self.code.push(Op::Unary(U::UnaryPlus));
                if !v.prefix {
                    self.code.push(if matches!(store, Op::Set) {
                        Op::SaveOld
                    } else {
                        Op::Dup(0)
                    });
                }
                self.code.extend([
                    Op::Number(1.0),
                    Op::Binary(if v.operator == UpdateOperator::Increment {
                        B::Addition
                    } else {
                        B::Subtraction
                    }),
                ]);
                if v.prefix {
                    store
                } else {
                    self.code.push(store);
                    Op::Pop
                }
            }
            other => {
                match other {
                    E::TaggedTemplateExpression(tagged) => {
                        let bound = self.access(&tagged.tag, true, &mut Vec::new())?;
                        let template = &tagged.quasi;
                        for part in &template.quasis {
                            self.code.push(
                                match part.value.cooked.and_then(|text| text.as_str()) {
                                    Some(text) => Op::String(self.strings.intern(text)),
                                    None => Op::Undefined,
                                },
                            );
                        }
                        self.code.extend([
                            Op::Array(template.quasis.len()),
                            Op::Dup(0),
                            Op::String(self.strings.intern("raw")),
                        ]);
                        for part in &template.quasis {
                            self.code
                                .push(Op::String(self.strings.intern(part.value.raw.as_str())));
                        }
                        self.code
                            .extend([Op::Array(template.quasis.len()), Op::Set, Op::Pop]);
                        for expression in &template.expressions {
                            self.expr(expression)?;
                        }
                        let count = template.expressions.len() + 1;
                        self.code.push(if bound {
                            Op::Invoke(count)
                        } else {
                            Op::Call(count)
                        });
                    }
                    E::TemplateLiteral(t) => {
                        for (i, part) in t.quasis.iter().enumerate() {
                            let text = part
                                .value
                                .cooked
                                .and_then(|s| s.as_str())
                                .ok_or_else(|| unsupported("template escape"))?;
                            if i > 0 {
                                self.expr(&t.expressions[i - 1])?;
                                self.code.push(Op::Binary(B::Addition));
                                if text.is_empty() {
                                    continue;
                                }
                            }
                            self.code.push(Op::String(self.strings.intern(text)));
                            if i > 0 {
                                self.code.push(Op::Binary(B::Addition));
                            }
                        }
                    }
                    E::ClassExpression(class) => self.class(class)?,
                    E::FunctionExpression(f) => match &f.id {
                        Some(id) => {
                            let name = self.strings.intern(id.name.as_str());
                            self.code.push(Op::Enter(0));
                            self.function(f)?;
                            self.code
                                .extend([Op::Declare(name, false), Op::Load(name), Op::Leave]);
                        }
                        None => self.function(f)?,
                    },
                    E::ArrowFunctionExpression(f) => match &f.body {
                        ast::ArrowFunctionBody::FunctionBody(b) => self.closure(
                            Some(&f.params),
                            &b.statements,
                            None,
                            true,
                            f.r#async,
                            None,
                        )?,
                        body => self.closure(
                            Some(&f.params),
                            &[],
                            body.as_expression(),
                            true,
                            f.r#async,
                            None,
                        )?,
                    },
                    E::LogicalExpression(v) => {
                        self.expr(&v.left)?;
                        let end = self.logical_rhs(v.operator, &v.right)?;
                        self.patch(end);
                    }
                    E::ConditionalExpression(v) => {
                        self.expr(&v.test)?;
                        let fail = self.jump(Op::JumpFalse(0));
                        self.expr(&v.consequent)?;
                        let end = self.jump(Op::Jump(0));
                        self.patch(fail);
                        self.expr(&v.alternate)?;
                        self.patch(end);
                    }
                    E::SequenceExpression(v) => {
                        for (i, e) in v.expressions.iter().enumerate() {
                            if i != 0 {
                                self.code.push(Op::Pop);
                            }
                            self.expr(e)?;
                        }
                    }
                    E::RegExpLiteral(re) => {
                        let raw = re.raw.ok_or_else(|| unsupported("regular expression"))?;
                        let (pattern, flags) = raw
                            .strip_prefix('/')
                            .and_then(|s| s.rsplit_once('/'))
                            .ok_or_else(|| unsupported("regular expression"))?;
                        self.code.extend([
                            Op::Builtin(self.strings.intern("RegExp")),
                            Op::String(self.strings.intern(pattern)),
                            Op::String(self.strings.intern(flags)),
                            Op::Call(2),
                        ]);
                    }
                    _ => return Err(unsupported("expression")),
                }
                self.depth -= 1;
                return Ok(());
            }
        };
        self.code.push(op);
        self.depth -= 1;
        Ok(())
    }
}
