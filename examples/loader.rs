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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut loader = Loader::default();
    let mut names = Vec::new();
    let mut paths = std::env::args_os().skip(1).map(PathBuf::from);
    let executable = paths.next().ok_or("pass the Stardust worker executable")?;
    let prelude = fs::read_to_string(paths.next().ok_or("pass the host prelude")?)?;
    for path in paths {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("invalid plugin name")?;
        let worker = Worker::start_with_host(
            &executable,
            &fs::read_to_string(&path)?,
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
