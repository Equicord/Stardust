use crate::{
    Error,
    bytecode::{Function, Op},
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Expression as E, Statement as S};
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::operator::{
    BinaryOperator as B, LogicalOperator as L, UnaryOperator as U, UpdateOperator,
};
use std::collections::{BTreeSet, HashMap};

type Result<T> = std::result::Result<T, Error>;

fn unsupported(feature: &str) -> Error {
    Error::Unsupported(feature.into())
}

/// Bound on the nesting measured by [`check_nesting`]. The compiler rejects
/// far shallower trees; this only keeps oxc's recursive descent bounded.
const MAX_NESTING: usize = 256;
/// Simultaneous lexer readings kept while a `/` is ambiguous.
const MAX_READINGS: usize = 64;
/// Stack for the parse and compile thread. Bounded nesting needs far less;
/// the slack covers oxc's frame sizes in debug builds.
const COMPILER_STACK: usize = 64 << 20;

pub(crate) fn compile(source: &str) -> Result<Vec<Function>> {
    check_nesting(source)?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("stardust-compiler".into())
            .stack_size(COMPILER_STACK)
            .spawn_scoped(scope, || compile_program(source))
            .map_err(|e| Error::Host(format!("cannot start compiler thread: {e}")))?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn compile_program(source: &str) -> Result<Vec<Function>> {
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(Error::Syntax(error.to_string()));
    }
    let mut c = Compiler::default();
    c.functions.push(Function {
        vars: vec![],
        params: vec![],
        arrow: false,
        rest: None,
        is_async: false,
        code: vec![],
    });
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
            d.expression
                .value
                .as_str()
                .ok_or_else(|| unsupported("unpaired surrogate"))?
                .to_string(),
        ));
    } else {
        c.code.push(Op::Undefined);
    }
    c.code.push(Op::Return);
    c.functions[0].code = c.code;
    c.functions[0].vars = c.vars.into_iter().collect();
    Ok(c.functions)
}

#[derive(Default)]
struct Compiler {
    vars: BTreeSet<String>,
    var_binding: bool,
    functions: Vec<Function>,
    code: Vec<Op>,
    depth: usize,
    loops: Vec<Loop>,
    catches: usize,
    cleanups: Vec<Cleanup>,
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

    fn patch(&mut self, index: usize) -> Result<()> {
        let end = self.code.len();
        match self.code.get_mut(index) {
            Some(
                Op::Next(x)
                | Op::Try(x)
                | Op::Jump(x)
                | Op::JumpFalse(x)
                | Op::JumpTrue(x)
                | Op::JumpNotNullish(x),
            ) => {
                *x = end;
                Ok(())
            }
            _ => Err(Error::InvalidBytecode),
        }
    }

    fn logical_rhs(&mut self, op: L, rhs: &E<'_>) -> Result<usize> {
        self.code.push(Op::Dup(0));
        let skip = self.jump(match op {
            L::And => Op::JumpFalse(0),
            L::Or => Op::JumpTrue(0),
            L::Coalesce => Op::JumpNotNullish(0),
        });
        self.code.push(Op::Pop);
        self.expr(rhs)?;
        Ok(skip)
    }

    fn default_value(&mut self, expr: &E<'_>) -> Result<()> {
        self.code
            .extend([Op::Dup(0), Op::Undefined, Op::Binary(B::StrictEquality)]);
        let defined = self.jump(Op::JumpFalse(0));
        self.code.push(Op::Pop);
        self.expr(expr)?;
        self.patch(defined)?;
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
                self.code.extend([Op::Store(name), Op::Pop]);
            }
            BindingIdentifier(id) => self.code.push(Op::Declare(id.name.to_string(), mutable)),
            AssignmentPattern(p) => {
                self.default_value(&p.right)?;
                self.binding(&p.left, mutable)?;
            }
            ObjectPattern(pattern) => {
                if pattern.properties.is_empty() && pattern.rest.is_none() {
                    self.code
                        .extend([Op::Dup(0), Op::String(String::new()), Op::Get, Op::Pop]);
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
                            key.as_str()
                                .ok_or_else(|| unsupported("unpaired surrogate"))?
                                .to_owned(),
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
                    self.patch(exhausted)?;
                    self.code.push(Op::Undefined);
                    self.patch(bind)?;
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
                self.expr(v)?;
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
                self.code.push(Op::Declare(id.name.to_string(), true));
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
            self.patch(branch)?;
        }
        Ok(block.breaks)
    }

    fn next_iteration(&mut self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        self.code.extend(names.iter().cloned().map(Op::Load));
        self.code.extend([Op::Leave, Op::Enter]);
        self.code.extend(
            names
                .iter()
                .rev()
                .map(|name| Op::Declare(name.clone(), true)),
        );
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
                Op::Store(cleanup.tag.clone()),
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
            self.code.extend((0..block.handlers).map(|_| Op::EndTry));
            self.code.extend((0..block.scopes).map(|_| Op::Leave));
            if i != target {
                self.code.push(Op::Leave);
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
                self.code.push(Op::Declare(id.name.to_string(), true));
            }
            S::EmptyStatement(_) => {}
            S::BlockStatement(s) => {
                self.code.push(Op::Enter);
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
                    self.patch(fail)?;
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
                    self.patch(end)?;
                }
            }
            S::WhileStatement(s) => {
                let start = self.code.len();
                self.expr(&s.test)?;
                let end = self.jump(Op::JumpFalse(0));
                let breaks = self.loop_body(&s.body)?;
                self.code.push(Op::Jump(start));
                self.patch(end)?;
                for branch in breaks {
                    self.patch(branch)?;
                }
            }
            S::DoWhileStatement(s) => {
                let start = self.code.len();
                let breaks = self.loop_body(&s.body)?;
                self.expr(&s.test)?;
                self.code.push(Op::JumpTrue(start));
                for branch in breaks {
                    self.patch(branch)?;
                }
            }
            S::ForStatement(s) => {
                self.code.push(Op::Enter);
                let mut names = Vec::new();
                if let Some(init) = &s.init {
                    if let ast::ForStatementInit::VariableDeclaration(d) = init {
                        self.variables(d)?;
                        if d.kind == ast::VariableDeclarationKind::Let {
                            for item in &d.declarations {
                                for id in item.id.get_binding_identifiers() {
                                    names.push(id.name.to_string());
                                }
                            }
                            self.next_iteration(&names);
                        }
                    } else {
                        self.expr(
                            init.as_expression()
                                .ok_or_else(|| unsupported("for initializer"))?,
                        )?;
                        self.code.push(Op::Pop);
                    }
                }
                let start = self.code.len();
                let end = if let Some(e) = &s.test {
                    self.expr(e)?;
                    Some(self.jump(Op::JumpFalse(0)))
                } else {
                    None
                };
                let breaks = self.loop_body(&s.body)?;
                self.next_iteration(&names);
                if let Some(e) = &s.update {
                    self.expr(e)?;
                    self.code.push(Op::Pop);
                }
                self.code.push(Op::Jump(start));
                if let Some(end) = end {
                    self.patch(end)?;
                }
                for branch in breaks {
                    self.patch(branch)?;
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
                    self.code
                        .extend([Op::Enter, Op::Undefined, Op::Declare(tag, true)]);
                    self.jump(Op::Try(0))
                });
                let catch = s.handler.as_ref().map(|_| self.jump(Op::Try(0)));
                let count = usize::from(catch.is_some());
                self.catches += count;
                self.code.push(Op::Enter);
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
                    self.patch(catch)?;
                    self.code.push(Op::Enter);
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
                    self.patch(end)?;
                }
                if let (Some(finalizer), Some(entry)) = (&s.finalizer, cleanup) {
                    let cleanup = self.cleanups.pop().ok_or(Error::InvalidBytecode)?;
                    self.code
                        .extend([Op::EndTry, Op::Null, Op::Store(cleanup.tag.clone())]);
                    self.patch(entry)?;
                    self.code
                        .extend([Op::Declare("@completion".into(), false), Op::Enter]);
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
                            Op::Load(cleanup.tag.clone()),
                            Op::Number(exit as u8 as f64),
                            Op::Binary(B::StrictEquality),
                        ]);
                        let skip = self.jump(Op::JumpFalse(0));
                        if exit == Exit::Return {
                            self.code.push(Op::Load("@completion".into()));
                        }
                        self.exit(exit)?;
                        self.patch(skip)?;
                    }
                    self.code.extend([
                        Op::Load(cleanup.tag),
                        Op::Undefined,
                        Op::Binary(B::StrictEquality),
                    ]);
                    let normal = self.jump(Op::JumpFalse(0));
                    self.code
                        .extend([Op::Load("@completion".into()), Op::Throw]);
                    self.patch(normal)?;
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
                    self.code.push(Op::Keys);
                } else {
                    self.code.push(Op::Iterate);
                }
                self.code.push(Op::Number(0.0));
                let start = self.jump(Op::Next(0));
                self.code.push(Op::Enter);
                self.var_binding = decl.kind.is_var();
                self.binding(&decl.declarations[0].id, !decl.kind.is_const())?;
                self.var_binding = false;
                let breaks = self.loop_body(body)?;
                self.code.extend([Op::Leave, Op::Jump(start)]);
                for branch in breaks {
                    self.patch(branch)?;
                }
                self.code.push(Op::Leave);
                self.patch(start)?;
                self.code.extend([Op::Pop, Op::Pop]);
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
                self.code
                    .extend([Op::Enter, Op::Declare("@switch".into(), false)]);
                self.loops.push(Loop {
                    is_switch: true,
                    ..Loop::default()
                });
                let mut matches = Vec::new();
                for case in &s.cases {
                    if let Some(test) = &case.test {
                        self.code.push(Op::Load("@switch".into()));
                        self.expr(test)?;
                        self.code.push(Op::Binary(B::StrictEquality));
                        matches.push(self.jump(Op::JumpTrue(0)));
                    }
                }
                let fallback = self.jump(Op::Jump(0));
                let mut matches = matches.into_iter();
                for case in &s.cases {
                    if case.test.is_some() {
                        self.patch(matches.next().ok_or(Error::InvalidBytecode)?)?;
                    } else {
                        self.patch(fallback)?;
                    }
                    self.statements(&case.consequent)?;
                }
                if !s.cases.iter().any(|case| case.test.is_none()) {
                    self.patch(fallback)?;
                }
                for branch in self.loops.pop().ok_or(Error::InvalidBytecode)?.breaks {
                    self.patch(branch)?;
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
        )
    }

    fn class(&mut self, class: &ast::Class<'_>) -> Result<()> {
        use ast::{ClassElement as Element, MethodDefinitionKind as Method};
        let error = match class.heritage.as_ref().map(|h| &h.expression) {
            None => false,
            Some(E::Identifier(id)) if id.name == "Error" => true,
            _ => return Err(unsupported("class inheritance")),
        };
        let mut constructor = None;
        let mut keys = Vec::new();
        for member in &class.body.body {
            match member {
                Element::MethodDefinition(m)
                    if !m.r#static && !m.key.is_computed() && m.kind == Method::Constructor =>
                {
                    constructor = Some(&m.value);
                }
                Element::MethodDefinition(m)
                    if !m.r#static && !m.key.is_computed() && m.kind == Method::Method =>
                {
                    keys.push(
                        m.key
                            .static_name()
                            .and_then(|s| s.as_str().map(str::to_owned))
                            .ok_or_else(|| unsupported("method name"))?,
                    );
                    self.function(&m.value)?;
                }
                Element::PropertyDefinition(field)
                    if !field.r#static && !field.key.is_computed() => {}
                _ => return Err(unsupported("class member")),
            }
        }
        self.code.push(Op::Object(keys));
        let body = constructor
            .and_then(|f| f.body.as_ref())
            .map_or(&[][..], |b| b.statements.as_slice());
        self.closure(
            constructor.map(|f| &*f.params),
            body,
            None,
            false,
            false,
            Some(class),
        )?;
        self.code.push(Op::Class(error));
        Ok(())
    }

    fn closure(
        &mut self,
        parameters: Option<&ast::FormalParameters<'_>>,
        mut body: &[S<'_>],
        expression: Option<&E<'_>>,
        arrow: bool,
        is_async: bool,
        class: Option<&ast::Class<'_>>,
    ) -> Result<()> {
        if self.depth >= 64 {
            return Err(unsupported("nesting depth"));
        }
        self.depth += 1;
        let outer = std::mem::take(&mut self.code);
        let vars = std::mem::take(&mut self.vars);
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
            self.code.push(Op::Load(arg.clone()));
            params.push(arg);
            if let Some(expr) = &p.initializer {
                self.default_value(expr)?;
            }
            self.binding(&p.pattern, true)?;
        }
        let rest = if let Some(param) = parameters.and_then(|p| p.rest.as_ref()) {
            let name = "@rest".to_owned();
            self.code.push(Op::Load(name.clone()));
            self.binding(&param.rest.argument, true)?;
            Some(name)
        } else {
            None
        };
        if let Some(class) = class {
            if class.heritage.is_some() {
                let Some((S::ExpressionStatement(stmt), tail)) = body.split_first() else {
                    return Err(unsupported("Error constructor"));
                };
                let E::CallExpression(call) = &stmt.expression else {
                    return Err(unsupported("super call"));
                };
                if !matches!(call.callee, E::Super(_)) || call.arguments.len() > 1 {
                    return Err(unsupported("super call"));
                }
                self.code.extend([
                    Op::Load("this".into()),
                    Op::String("name".into()),
                    Op::String("Error".into()),
                    Op::Set,
                    Op::Pop,
                ]);
                self.code
                    .extend([Op::Load("this".into()), Op::String("message".into())]);
                if let Some(arg) = call.arguments.first() {
                    self.expr(
                        arg.as_expression()
                            .ok_or_else(|| unsupported("super argument"))?,
                    )?
                } else {
                    self.code.push(Op::String(String::new()))
                }
                self.code.extend([Op::Set, Op::Pop]);
                body = tail;
            }
            for member in &class.body.body {
                let ast::ClassElement::PropertyDefinition(field) = member else {
                    continue;
                };
                let key = field
                    .key
                    .static_name()
                    .and_then(|s| s.as_str().map(str::to_owned))
                    .ok_or_else(|| unsupported("field name"))?;
                self.code.extend([Op::Load("this".into()), Op::String(key)]);
                if let Some(value) = &field.value {
                    self.expr(value)?
                } else {
                    self.code.push(Op::Undefined)
                }
                self.code.extend([Op::Set, Op::Pop]);
            }
            self.statements(body)?;
            self.code.push(Op::Load("this".into()));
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
        let code = std::mem::replace(&mut self.code, outer);
        self.code.push(Op::Closure(self.functions.len()));
        self.functions.push(Function {
            vars: std::mem::replace(&mut self.vars, vars)
                .into_iter()
                .collect(),
            params,
            arrow,
            is_async,
            rest,
            code,
        });
        self.depth -= 1;
        Ok(())
    }

    fn optional_guard(&mut self, exits: &mut Vec<usize>, method: bool) -> Result<()> {
        self.code.push(Op::Dup(0));
        let read = self.jump(Op::JumpNotNullish(0));
        self.code.push(Op::Pop);
        if method {
            self.code.push(Op::Pop);
        }
        self.code.push(Op::Undefined);
        exits.push(self.jump(Op::Jump(0)));
        self.patch(read)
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
            self.access(member.object(), false, exits)?;
            if member.optional() {
                self.optional_guard(exits, false)?;
            }
            match member {
                ast::MemberExpression::StaticMemberExpression(m) => {
                    self.code.push(Op::String(m.property.name.to_string()));
                }
                ast::MemberExpression::ComputedMemberExpression(m) => self.expr(&m.expression)?,
                _ => return Err(unsupported("private field")),
            }
            self.code.push(if as_callee {
                Op::PrepareMethod
            } else {
                Op::Get
            });
            as_callee
        } else if let Some(call) = call {
            let bound = self.access(&call.callee, true, exits)?;
            if call.optional {
                self.optional_guard(exits, bound)?;
            }
            let op = self.arguments(&call.arguments, bound)?;
            self.code.push(op);
            false
        } else if let E::ParenthesizedExpression(group) = expr {
            self.access(&group.expression, as_callee, exits)?
        } else if matches!(expr, E::ChainExpression(_)) {
            return Err(unsupported("chain element"));
        } else {
            self.expr(expr)?;
            false
        };
        if matches!(expr, E::ChainExpression(_)) {
            let done = method.then(|| self.jump(Op::Jump(0)));
            for end in exits.drain(first_exit..) {
                self.patch(end)?;
            }
            if let Some(done) = done {
                self.code.push(Op::Undefined);
                self.patch(done)?;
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
            E::BigIntLiteral(v) => Op::BigInt(
                v.value
                    .parse()
                    .map_err(|_| unsupported("BigInt outside i128"))?,
            ),
            E::NumericLiteral(v) => Op::Number(v.value),
            E::StringLiteral(v) => Op::String(
                v.value
                    .as_str()
                    .ok_or_else(|| unsupported("unpaired surrogate"))?
                    .to_string(),
            ),
            E::Identifier(id) => Op::Load(id.name.to_string()),
            E::ThisExpression(_) => Op::Load("this".into()),
            E::UnaryExpression(v) => {
                if v.operator == U::Typeof
                    && let E::Identifier(id) = &v.argument
                {
                    Op::TypeofName(id.name.to_string())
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
                    if let ast::ArrayExpressionElement::SpreadElement(spread) = item {
                        if !spreading {
                            self.code.push(Op::Array(i));
                            spreading = true;
                        }
                        self.expr(&spread.argument)?;
                        self.code.extend([Op::Iterate, Op::SpreadArray]);
                    } else {
                        self.expr(
                            item.as_expression()
                                .ok_or_else(|| unsupported("array hole"))?,
                        )?;
                        if spreading {
                            self.code.push(Op::Append);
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
                        p.key.is_computed() || p.kind == ast::PropertyKind::Get
                    }
                });
                if dynamic {
                    self.code.push(Op::Object(vec![]));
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
                    if p.kind == ast::PropertyKind::Set {
                        return Err(unsupported("accessor"));
                    }
                    if dynamic {
                        self.code.push(Op::Dup(0));
                    }
                    if p.key.is_computed() {
                        self.expr(
                            p.key
                                .as_expression()
                                .ok_or_else(|| unsupported("computed key"))?,
                        )?;
                    } else {
                        let key = p
                            .key
                            .static_name()
                            .ok_or_else(|| unsupported("computed property"))?
                            .as_str()
                            .ok_or_else(|| unsupported("unpaired surrogate"))?
                            .to_string();
                        if dynamic {
                            self.code.push(Op::String(key));
                        } else {
                            keys.push(key);
                        }
                    }
                    self.expr(&p.value)?;
                    if dynamic {
                        self.code.extend([
                            if p.kind == ast::PropertyKind::Get {
                                Op::Getter
                            } else {
                                Op::Set
                            },
                            Op::Pop,
                        ]);
                    }
                }
                if dynamic {
                    self.depth -= 1;
                    return Ok(());
                }
                Op::Object(keys)
            }
            E::NewExpression(c) => {
                let supported = match &c.callee {
                    E::Identifier(i) => matches!(
                        i.name.as_str(),
                        "ArrayBuffer"
                            | "DataView"
                            | "Int32Array"
                            | "Uint32Array"
                            | "Uint8Array"
                            | "Promise"
                            | "Proxy"
                            | "TextEncoder"
                            | "TextDecoder"
                            | "Set"
                            | "Map"
                            | "WeakMap"
                            | "URL"
                            | "URLSearchParams"
                            | "Date"
                            | "RegExp"
                            | "Error"
                    ),
                    E::StaticMemberExpression(m) => {
                        let intl = match &m.object {
                            E::Identifier(id) => id.name == "Intl",
                            E::StaticMemberExpression(parent) => {
                                matches!(&parent.object,E::Identifier(id) if id.name=="globalThis")
                                    && parent.property.name == "Intl"
                            }
                            _ => false,
                        };
                        intl && matches!(
                            m.property.name.as_str(),
                            "DateTimeFormat" | "NumberFormat" | "Segmenter"
                        )
                    }
                    _ => false,
                };
                self.expr(&c.callee)?;
                self.code.push(Op::Construct(supported));
                self.arguments(&c.arguments, true)?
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
                                Op::Store(id.name.to_string())
                            }
                            Target::ComputedMemberExpression(m) => {
                                self.expr(&m.object)?;
                                self.expr(&m.expression)?;
                                Op::Set
                            }
                            Target::StaticMemberExpression(m) => {
                                self.expr(&m.object)?;
                                self.code.push(Op::String(m.property.name.to_string()));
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
                let name = match &v.left {
                    A::AssignmentTargetIdentifier(id) => Some(id.name.to_string()),
                    A::StaticMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.code.push(Op::String(m.property.name.to_string()));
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
                        self.code.push(Op::Load(n.clone()));
                    } else {
                        self.code.extend([Op::Dup2, Op::Get]);
                    }
                }
                let store = name.map_or(Op::Set, Op::Store);
                if let Some(logical) = v.operator.to_logical_operator() {
                    let skip = self.logical_rhs(logical, &v.right)?;
                    let member = matches!(store, Op::Set);
                    self.code.push(store);
                    if member {
                        let end = self.jump(Op::Jump(0));
                        self.patch(skip)?;
                        self.code.push(Op::DropReference);
                        self.patch(end)?;
                    } else {
                        self.patch(skip)?;
                    }
                    self.depth -= 1;
                    return Ok(());
                }
                self.expr(&v.right)?;
                if let Some(op) = v.operator.to_binary_operator() {
                    self.code.push(Op::Binary(op));
                }
                store
            }
            E::UpdateExpression(v) => {
                use ast::SimpleAssignmentTarget as Target;
                let store = match &v.argument {
                    Target::AssignmentTargetIdentifier(id) => {
                        self.code.push(Op::Load(id.name.to_string()));
                        Op::Store(id.name.to_string())
                    }
                    Target::StaticMemberExpression(m) => {
                        self.expr(&m.object)?;
                        self.code.push(Op::String(m.property.name.to_string()));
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
                                    Some(text) => Op::String(text.to_owned()),
                                    None => Op::Undefined,
                                },
                            );
                        }
                        self.code.extend([
                            Op::Array(template.quasis.len()),
                            Op::Dup(0),
                            Op::String("raw".into()),
                        ]);
                        for part in &template.quasis {
                            self.code.push(Op::String(part.value.raw.to_string()));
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
                            self.code.push(Op::String(text.to_owned()));
                            if i > 0 {
                                self.code.push(Op::Binary(B::Addition));
                            }
                        }
                    }
                    E::ClassExpression(class) => self.class(class)?,
                    E::FunctionExpression(f) => self.function(f)?,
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
                    E::ParenthesizedExpression(v) => self.expr(&v.expression)?,
                    E::LogicalExpression(v) => {
                        self.expr(&v.left)?;
                        let end = self.logical_rhs(v.operator, &v.right)?;
                        self.patch(end)?;
                    }
                    E::ConditionalExpression(v) => {
                        self.expr(&v.test)?;
                        let fail = self.jump(Op::JumpFalse(0));
                        self.expr(&v.consequent)?;
                        let end = self.jump(Op::Jump(0));
                        self.patch(fail)?;
                        self.expr(&v.alternate)?;
                        self.patch(end)?;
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
                            Op::Load("RegExp".into()),
                            Op::String(pattern.into()),
                            Op::String(flags.into()),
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

/// Rejects sources whose nesting would drive oxc's recursive descent deep
/// into the native stack. One linear pass tracks brackets, template
/// substitutions, prefix-operator runs, right-associative chains (assignment,
/// conditional, arrow, `**`) and statement prefixes (`if`, `else`, loops,
/// labels). Strings, template text, comments and regular expressions are
/// skipped. Where `/` could start either a regular expression or a division
/// (after `}` or a contextual keyword), both readings are kept so that brackets
/// cannot be hidden from the count; readings that reach a lexical error are
/// dropped because the parser stops at that error.
fn check_nesting(source: &str) -> Result<()> {
    let chars: Vec<char> = source.chars().collect();
    let mut first = Reading::default();
    if source.starts_with("#!") {
        first.mode = Mode::LineComment;
    }
    let mut readings = vec![first];
    for index in 0..chars.len() {
        let mut next = Vec::with_capacity(readings.len());
        for mut reading in readings {
            match reading.step(&chars, index)? {
                Step::Keep => next.push(reading),
                Step::Drop => {}
                Step::Fork(other) => {
                    next.push(reading);
                    next.push(*other);
                }
            }
        }
        let mut i = 1;
        while i < next.len() {
            if next[..i].contains(&next[i]) {
                next.swap_remove(i);
            } else {
                i += 1;
            }
        }
        if next.is_empty() {
            return Ok(());
        }
        if next.len() > MAX_READINGS {
            return Err(unsupported("ambiguous regular expression syntax"));
        }
        readings = next;
    }
    Ok(())
}

enum Step {
    Keep,
    Drop,
    Fork(Box<Reading>),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Code,
    String(char),
    Template,
    Regex { class: bool },
    Flags,
    LineComment,
    BlockComment,
}

#[derive(Clone, Copy, PartialEq)]
enum Prev {
    Start,
    Operator,
    Operand,
    Brace,
    Ambiguous,
    Dot,
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Root,
    Paren,
    Bracket,
    Brace,
    Substitution,
}

#[derive(Clone, PartialEq)]
struct Frame {
    open: Open,
    control: bool,
    statements: usize,
    chain: usize,
    prefix: usize,
    conditionals: usize,
    cases: usize,
    statement_ended: bool,
}

impl Frame {
    fn new(open: Open, control: bool) -> Self {
        Self {
            open,
            control,
            statements: 0,
            chain: 0,
            prefix: 0,
            conditionals: 0,
            cases: 0,
            statement_ended: false,
        }
    }
}

#[derive(Clone, PartialEq)]
struct Reading {
    mode: Mode,
    prev: Prev,
    skip: usize,
    newline: bool,
    control: bool,
    total: usize,
    frames: Vec<Frame>,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            mode: Mode::Code,
            prev: Prev::Start,
            skip: 0,
            newline: true,
            control: false,
            total: 0,
            frames: vec![Frame::new(Open::Root, false)],
        }
    }
}

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_space(c: char) -> bool {
    (c.is_whitespace() || c == '\u{feff}') && !is_line_terminator(c)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '$' | '\\' | '#')
        || (!c.is_ascii() && !is_space(c) && !is_line_terminator(c))
}

fn word_len(chars: &[char], start: usize) -> usize {
    let number = chars[start].is_ascii_digit() || chars[start] == '.';
    let mut end = start;
    while let Some(&c) = chars.get(end) {
        if c == '\\' && chars.get(end + 1) == Some(&'u') && chars.get(end + 2) == Some(&'{') {
            end += 3;
            while chars.get(end).is_some_and(|&c| c != '}') {
                end += 1;
            }
        } else if !(is_word_char(c) || (number && c == '.')) {
            break;
        }
        end += 1;
    }
    end.min(chars.len()) - start
}

impl Reading {
    fn top(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("root frame")
    }

    fn count(&mut self, field: fn(&mut Frame) -> &mut usize) -> Result<()> {
        *field(self.top()) += 1;
        self.total += 1;
        if self.total > MAX_NESTING {
            return Err(unsupported("nesting depth"));
        }
        Ok(())
    }

    fn operand(&mut self) {
        let prefix = std::mem::take(&mut self.top().prefix);
        self.total -= prefix;
        self.prev = Prev::Operand;
    }

    fn end_expression(&mut self) {
        let frame = self.top();
        let ended = frame.chain + frame.prefix;
        frame.chain = 0;
        frame.prefix = 0;
        frame.conditionals = 0;
        self.total -= ended;
    }

    fn end_statement(&mut self) {
        self.end_expression();
        let ended = std::mem::take(&mut self.top().statements);
        self.top().statement_ended = false;
        self.total -= ended;
    }

    fn open(&mut self, open: Open, control: bool) -> Result<()> {
        self.frames.push(Frame::new(open, control));
        self.total += 1;
        if self.total > MAX_NESTING {
            return Err(unsupported("nesting depth"));
        }
        Ok(())
    }

    fn close(&mut self, c: char) -> Step {
        let Some(frame) = self.frames.pop_if(|frame| frame.open != Open::Root) else {
            return Step::Drop;
        };
        let matches = match c {
            ')' => frame.open == Open::Paren,
            ']' => frame.open == Open::Bracket,
            _ => matches!(frame.open, Open::Brace | Open::Substitution),
        };
        if !matches {
            return Step::Drop;
        }
        self.total -= 1 + frame.statements + frame.chain + frame.prefix;
        match frame.open {
            Open::Substitution => self.mode = Mode::Template,
            Open::Paren if frame.control => self.prev = Prev::Start,
            Open::Brace => {
                self.operand();
                self.prev = Prev::Brace;
            }
            _ => self.operand(),
        }
        Step::Keep
    }

    fn regex(&mut self) {
        self.operand();
        self.mode = Mode::Regex { class: false };
    }

    fn division(&mut self, assign: bool) -> Result<()> {
        self.prev = Prev::Operator;
        if assign {
            self.skip = 1;
            self.count(|f| &mut f.chain)?;
        }
        Ok(())
    }

    fn step(&mut self, chars: &[char], index: usize) -> Result<Step> {
        if self.skip > 0 {
            self.skip -= 1;
            return Ok(Step::Keep);
        }
        let c = chars[index];
        let at = |offset: usize| chars.get(index + offset).copied();
        match self.mode {
            Mode::Code => return self.code(chars, index),
            Mode::LineComment => {
                if is_line_terminator(c) {
                    self.mode = Mode::Code;
                    self.newline = true;
                }
            }
            Mode::BlockComment => {
                if c == '*' && at(1) == Some('/') {
                    self.mode = Mode::Code;
                    self.skip = 1;
                } else if is_line_terminator(c) {
                    self.newline = true;
                }
            }
            Mode::String(quote) => {
                if c == quote {
                    self.mode = Mode::Code;
                } else if c == '\\' {
                    self.skip = if at(1) == Some('\r') && at(2) == Some('\n') {
                        2
                    } else {
                        1
                    };
                } else if c == '\n' || c == '\r' {
                    return Ok(Step::Drop);
                }
            }
            Mode::Template => {
                if c == '\u{60}' {
                    self.mode = Mode::Code;
                    self.prev = Prev::Operand;
                } else if c == '\\' {
                    self.skip = 1;
                } else if c == '$' && at(1) == Some('{') {
                    self.skip = 1;
                    self.mode = Mode::Code;
                    self.prev = Prev::Start;
                    self.open(Open::Substitution, false)?;
                }
            }
            Mode::Regex { class } => {
                if is_line_terminator(c) {
                    return Ok(Step::Drop);
                }
                match c {
                    '\\' => {
                        if at(1).is_none_or(is_line_terminator) {
                            return Ok(Step::Drop);
                        }
                        self.skip = 1;
                    }
                    '[' => self.mode = Mode::Regex { class: true },
                    ']' => self.mode = Mode::Regex { class: false },
                    '/' if !class => self.mode = Mode::Flags,
                    _ => {}
                }
            }
            Mode::Flags => {
                if !is_word_char(c) {
                    self.mode = Mode::Code;
                    return self.code(chars, index);
                }
            }
        }
        Ok(Step::Keep)
    }

    fn code(&mut self, chars: &[char], index: usize) -> Result<Step> {
        let c = chars[index];
        let at = |offset: usize| chars.get(index + offset).copied();
        let starts = |text: &str| text.chars().enumerate().all(|(i, t)| at(i) == Some(t));
        if is_line_terminator(c) {
            self.newline = true;
            return Ok(Step::Keep);
        }
        if is_space(c) {
            return Ok(Step::Keep);
        }
        if starts("//") || starts("<!--") || (self.newline && starts("-->")) {
            self.mode = Mode::LineComment;
            return Ok(Step::Keep);
        }
        if starts("/*") {
            self.mode = Mode::BlockComment;
            self.skip = 1;
            return Ok(Step::Keep);
        }
        let newline = std::mem::take(&mut self.newline);
        let control = std::mem::take(&mut self.control);
        let word = if is_word_char(c) || (c == '.' && at(1).is_some_and(|c| c.is_ascii_digit())) {
            let len = word_len(chars, index);
            self.skip = len - 1;
            Some(if len <= 10 {
                chars[index..index + len].iter().collect()
            } else {
                String::new()
            })
        } else {
            None
        };
        if std::mem::take(&mut self.top().statement_ended) && word.as_deref() != Some("else") {
            self.end_statement();
        }
        if let Some(word) = word {
            self.word(&word, control)?;
            return Ok(Step::Keep);
        }
        let operand = self.prev == Prev::Operand;
        match c {
            '(' => {
                self.open(Open::Paren, control)?;
                self.prev = Prev::Operator;
            }
            '[' => {
                self.open(Open::Bracket, false)?;
                self.prev = Prev::Operator;
            }
            '{' => {
                self.open(Open::Brace, false)?;
                self.prev = Prev::Start;
            }
            ')' | ']' | '}' => return Ok(self.close(c)),
            '"' | '\'' => {
                self.operand();
                self.mode = Mode::String(c);
            }
            '\u{60}' => {
                self.operand();
                self.mode = Mode::Template;
            }
            '/' => {
                let assign = at(1) == Some('=');
                match self.prev {
                    Prev::Operand | Prev::Dot => self.division(assign)?,
                    Prev::Start | Prev::Operator => self.regex(),
                    Prev::Brace | Prev::Ambiguous => {
                        let mut other = self.clone();
                        other.regex();
                        self.division(assign)?;
                        return Ok(Step::Fork(Box::new(other)));
                    }
                }
            }
            '.' => {
                if starts("...") {
                    self.skip = 2;
                    self.count(|f| &mut f.prefix)?;
                    self.prev = Prev::Operator;
                } else {
                    self.prev = Prev::Dot;
                }
            }
            '?' => {
                self.prev = Prev::Operator;
                if at(1) == Some('?') {
                    self.skip = 1;
                    if at(2) == Some('=') {
                        self.skip = 2;
                        self.count(|f| &mut f.chain)?;
                    }
                } else if at(1) == Some('.') && !at(2).is_some_and(|c| c.is_ascii_digit()) {
                    self.skip = 1;
                    self.prev = Prev::Dot;
                } else {
                    self.top().conditionals += 1;
                    self.count(|f| &mut f.chain)?;
                }
            }
            ':' => {
                let frame = self.top();
                if frame.conditionals > 0 {
                    frame.conditionals -= 1;
                } else if frame.cases > 0 {
                    frame.cases -= 1;
                } else {
                    self.count(|f| &mut f.chain)?;
                }
                self.prev = Prev::Operator;
            }
            ',' => {
                self.end_expression();
                self.prev = Prev::Operator;
            }
            ';' => {
                self.end_expression();
                self.top().statement_ended = true;
                self.prev = Prev::Start;
            }
            '=' => {
                self.prev = Prev::Operator;
                if at(1) == Some('>') {
                    self.skip = 1;
                    self.count(|f| &mut f.chain)?;
                } else if at(1) == Some('=') {
                    self.skip = if at(2) == Some('=') { 2 } else { 1 };
                } else {
                    self.count(|f| &mut f.chain)?;
                }
            }
            '!' => {
                self.prev = Prev::Operator;
                if at(1) == Some('=') {
                    self.skip = if at(2) == Some('=') { 2 } else { 1 };
                } else {
                    self.count(|f| &mut f.prefix)?;
                }
            }
            '~' => {
                self.prev = Prev::Operator;
                self.count(|f| &mut f.prefix)?;
            }
            '+' | '-' => {
                if at(1) == Some(c) {
                    self.skip = 1;
                    if operand && !newline {
                        return Ok(Step::Keep);
                    }
                    self.count(|f| &mut f.prefix)?;
                } else if at(1) == Some('=') {
                    self.skip = 1;
                    self.count(|f| &mut f.chain)?;
                } else if !operand {
                    self.count(|f| &mut f.prefix)?;
                }
                self.prev = Prev::Operator;
            }
            '*' | '%' | '^' | '&' | '|' | '<' | '>' => {
                let run = if c == '>' {
                    3
                } else if matches!(c, '*' | '&' | '|' | '<') {
                    2
                } else {
                    1
                };
                let mut len = 1;
                while len < run && at(len) == Some(c) {
                    len += 1;
                }
                let assign = at(len) == Some('=');
                self.skip = len - 1 + usize::from(assign);
                let chain = c == '*' && len == 2;
                if chain || (assign && (len > 1 || !matches!(c, '<' | '>'))) {
                    self.count(|f| &mut f.chain)?;
                }
                self.prev = Prev::Operator;
            }
            _ => self.prev = Prev::Operator,
        }
        Ok(Step::Keep)
    }

    fn word(&mut self, word: &str, control: bool) -> Result<()> {
        if self.prev == Prev::Dot {
            self.operand();
            return Ok(());
        }
        if matches!(self.prev, Prev::Operand | Prev::Brace)
            && !matches!(
                word,
                "in" | "instanceof" | "of" | "else" | "catch" | "finally" | "extends"
            )
        {
            self.end_statement();
        }
        self.prev = Prev::Operator;
        match word {
            "if" | "while" | "for" | "with" => {
                self.control = true;
                self.count(|f| &mut f.statements)?;
            }
            "else" | "do" => self.count(|f| &mut f.statements)?,
            "typeof" | "void" | "delete" | "new" => self.count(|f| &mut f.prefix)?,
            "await" | "yield" => {
                self.control = control && word == "await";
                self.prev = Prev::Ambiguous;
                self.count(|f| &mut f.prefix)?;
            }
            "of" | "let" | "async" => self.prev = Prev::Ambiguous,
            "case" | "default" => self.top().cases += 1,
            "return" | "throw" | "in" | "instanceof" | "extends" | "function" | "class" | "var"
            | "const" | "switch" | "try" | "catch" | "finally" | "break" | "continue"
            | "debugger" | "import" | "export" => {}
            _ => self.operand(),
        }
        Ok(())
    }
}
