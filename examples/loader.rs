use serde_json::Value;
use stardust::{
    loader::{Loader, Verdict},
    worker::Worker,
};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    time::Duration,
};

/// Matches the source size limit enforced by `Program::compile`.
const MAX_SOURCE: u64 = 1 << 20;

fn read_source(path: &std::path::Path) -> Result<String, Box<dyn std::error::Error>> {
    if fs::metadata(path)?.len() > MAX_SOURCE {
        return Err(format!("{} exceeds {MAX_SOURCE} bytes", path.display()).into());
    }
    let source = fs::read_to_string(path)?;
    if source.len() as u64 > MAX_SOURCE {
        return Err(format!("{} exceeds {MAX_SOURCE} bytes", path.display()).into());
    }
    Ok(source)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut loader = Loader::default();
    let mut names = Vec::new();
    let mut paths = std::env::args_os().skip(1).map(PathBuf::from);
    let executable = paths.next().ok_or("pass the Stardust worker executable")?;
    let prelude = read_source(&paths.next().ok_or("pass the host prelude")?)?;
    for (index, path) in paths.enumerate() {
        // The argument position makes the identity unique even when two bundles share a stem.
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("invalid plugin name")?;
        let name = format!("{index}-{stem}");
        let name = name.as_str();
        let worker = Worker::start_with_host(
            &executable,
            &read_source(&path)?,
            &serde_json::json!({}),
            Duration::from_secs(5),
            &prelude,
            &[],
            |_, _| Err("host access denied".into()),
        )?;
        loader.attach(name, worker)?;
        names.push(name.to_owned());
    }
    if names.is_empty() {
        return Err("pass one or more plugin bundles".into());
    }

    let mut output = io::stdout().lock();
    let mut failed = |name: &str, error| {
        names.retain(|running| running != name);
        eprintln!("{name} stopped: {error}");
    };
    for line in io::stdin().lock().lines() {
        let mut packet: Value = serde_json::from_str(&line?)?;
        let event = packet["t"]
            .as_str()
            .ok_or("expected event name in t")?
            .to_owned();
        let data = packet.get_mut("d").ok_or("expected payload in d")?;
        match loader.before(&event, data, Duration::from_millis(100), &mut failed) {
            Verdict::Drop => {
                writeln!(output, "null")?;
                output.flush()?;
                continue;
            }
            Verdict::Replace(value) => *data = value,
            Verdict::Pass => {}
        }
        loader.after(&event, data, &mut failed);
        writeln!(output, "{packet}")?;
        output.flush()?;
    }
    for name in names {
        loader.stop(&name)?;
    }
    Ok(())
}
