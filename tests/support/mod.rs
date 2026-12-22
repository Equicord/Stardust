use stardust::{Limits, Program, Sandbox};

pub fn equicord_sandbox() -> Sandbox {
    let root = std::env::var_os("EQUICORD_DIR").unwrap_or_else(|| "../Equicord-2".into());
    let path = std::path::PathBuf::from(root).join("crates/equicord-loader/src/bridge/stardust");
    let source = std::fs::read_to_string(path.join("fetch.js")).unwrap()
        + "\n"
        + &std::fs::read_to_string(path.join("prelude.js")).unwrap()
        + "\n"
        + &std::fs::read_to_string(path.join("optional.js")).unwrap();
    let prelude = Program::compile(&source).unwrap();
    Sandbox::new(Limits::default())
        .unwrap()
        .with_prelude(&prelude)
}
