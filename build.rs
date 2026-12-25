#[allow(dead_code)]
#[path = "src/bytecode.rs"]
mod bytecode;
#[path = "src/compiler.rs"]
mod compiler;
#[path = "src/resolve.rs"]
mod resolve;
#[allow(dead_code)]
#[path = "src/text.rs"]
mod text;

use bytecode::Op;
use std::{env, fmt::Write, fs, path::PathBuf};

#[derive(Debug)]
enum Error {
    Syntax(String),
    Unsupported(String),
    InvalidBytecode,
}

fn main() {
    println!("cargo:rerun-if-env-changed=STARDUST_PRECOMPILE");
    let mut sources = vec![
        concat!(
            include_str!("src/builtins.js"),
            "\n",
            include_str!("src/objects.js"),
            "\n",
            include_str!("src/intl.js")
        )
        .to_owned(),
    ];
    if let Some(paths) = env::var_os("STARDUST_PRECOMPILE").filter(|s| !s.is_empty()) {
        for path in env::split_paths(&paths) {
            println!("cargo:rerun-if-changed={}", path.display());
            let source = fs::read_to_string(&path).unwrap();
            assert!(source.len() <= 1024 * 1024);
            sources.push(source);
        }
    }
    let mut generated =
        String::from("pub(super) fn precompiled(source: &str) -> Option<Bytecode> {\n");
    for (index, source) in sources.iter().enumerate() {
        let mut code = match compiler::compile(source, usize::MAX) {
            Ok(code) => code,
            Err(Error::Syntax(reason) | Error::Unsupported(reason)) => panic!("{reason}"),
            Err(Error::InvalidBytecode) => panic!("invalid bytecode"),
        };
        if index == 0 {
            code.seal();
        }
        writeln!(
            generated,
            "if source == {source:?} {{ return Some(Bytecode {{"
        )
        .unwrap();
        writeln!(generated, "strings: names(&{:?}),", code.strings).unwrap();
        generated.push_str("objects: Box::new([");
        for keys in code.objects.iter() {
            writeln!(generated, "Box::from({keys:?}),").unwrap();
        }
        generated.push_str("]), functions: Box::new([\n");
        for f in code.functions.iter() {
            let owned = f.code.iter().any(|op| matches!(op, Op::BigInt(_)));
            let start = if owned {
                "vec!["
            } else {
                "static OPS: &[Op] = &["
            };
            writeln!(
                generated,
                "Function {{ globals: vec!{:?}, params: {}, registers: {}, arrow: {},
                bind_this: {}, is_async: {}, rest: {}, arguments: {}, name: {:?}, length: {},
                code: {{{start}",
                f.globals,
                f.params,
                f.registers,
                f.arrow,
                f.bind_this,
                f.is_async,
                f.rest,
                f.arguments,
                f.name,
                f.length
            )
            .unwrap();
            for op in f.code.iter() {
                match op {
                    Op::Binary(b) => writeln!(generated, "Op::Binary(BinaryOperator::{b:?}),"),
                    Op::Compute(b, left, right, to) => writeln!(
                        generated,
                        "Op::Compute(BinaryOperator::{b:?},Source::{left:?},Source::{right:?},{to:?}),"
                    ),
                    Op::Branch(b, left, right, when, to) => writeln!(
                        generated,
                        "Op::Branch(BinaryOperator::{b:?},Source::{left:?},Source::{right:?},{when},{to}),"
                    ),
                    Op::Unary(u) => writeln!(generated, "Op::Unary(UnaryOperator::{u:?}),"),
                    Op::ShortCircuit(l, pc) => {
                        writeln!(generated, "Op::ShortCircuit(LogicalOperator::{l:?},{pc}),")
                    }
                    Op::BigInt(n) => writeln!(generated, "Op::BigInt(Box::new({n})),"),
                    Op::Number(n) => {
                        writeln!(generated, "Op::Number(f64::from_bits({})),", n.to_bits())
                    }
                    _ => writeln!(generated, "Op::{op:?},"),
                }
                .unwrap();
            }
            generated.push_str(if owned {
                "].into() } },\n"
            } else {
                "]; std::borrow::Cow::Borrowed(OPS) } },\n"
            });
        }
        generated.push_str("]) }); }\n");
    }
    generated.push_str("None }\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("compiled.rs"),
        generated,
    )
    .unwrap();
}
