use stardust::{
    Limits, Sandbox, Storage,
    files::{self, Permissions, Request},
};
use std::sync::mpsc::sync_channel;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut vm = Sandbox::new(Limits::default())?;
    let storage = Storage::install(&mut vm, r#"{"copies":1}"#.into(), 1024)?;
    let (tx, rx) = sync_channel(1);
    files::install(
        &mut vm,
        Permissions {
            save_text: true,
            ..Default::default()
        },
        1024,
        tx,
    )?;
    vm.eval("host.saveFile(1, 'backup.json', host.readStorage())")?;
    assert_eq!(
        rx.try_recv()?,
        Request::SaveText {
            id: 1,
            suggested_name: "backup.json".into(),
            text: storage.snapshot()
        }
    );
    Ok(())
}
